//! Per-chat working contexts. Git worktrees and their metadata outlive windows:
//! neither Drop nor Remove Project may erase a user's chat edits.
use crate::pi::{PiLaunch, set_nonblocking};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static ALLOCATION: AtomicU64 = AtomicU64::new(0);

pub struct WorkingContext {
    pub path: PathBuf,
    pub isolated: bool,
    /// SPI-032: the saved working folder no longer exists. History stays
    /// inspectable from the surviving file, Send stays disabled, and the IDE
    /// never recreates the folder or falls back to the project root.
    pub missing: bool,
    pub shared_reason: Option<&'static str>,
}

impl WorkingContext {
    /// Called by New Chat or an explicit context retry, off the UI thread. A nested
    /// project keeps its repository-relative directory in the new worktree.
    pub fn create(project: &Path, state_dir: &Path, launch: &PiLaunch) -> Result<Self, String> {
        if !project.is_absolute() || !project.is_dir() {
            return Err(
                "Working folder unavailable. Open New Chat in an existing project folder. Your draft is unchanged.".into(),
            );
        }
        let project = project.canonicalize().map_err(|_| {
            "Working folder unavailable. Open New Chat in an existing project folder. Your draft is unchanged."
        })?;
        // Discover the enclosing checkout, including linked worktrees (.git
        // file). A missing .git in the selected subfolder is not Shared.
        let mut repository = None;
        for ancestor in project.ancestors() {
            match std::fs::symlink_metadata(ancestor.join(".git")) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!(
                        "Could not inspect this project's Git metadata. No prompt was sent; your draft is unchanged. Check folder permissions and retry working context.\n{error}"
                    ));
                }
                Ok(_) => {
                    repository = Some(ancestor);
                    break;
                }
            }
        }
        let Some(repository) = repository else {
            return Ok(Self::shared(
                project,
                "This folder is not in a Git working copy. This chat runs directly in the selected folder.",
            ));
        };
        let git = Git::for_project(&project, launch).map_err(Self::setup_error)?;
        let root = match git.run(&project, &["rev-parse", "--show-toplevel"]) {
            Ok(root) => root,
            Err(GitError::Missing) => {
                return Ok(Self::shared(
                    project,
                    "Git executable not found on PATH. This chat runs directly in the selected folder; Git isolation is unavailable.",
                ));
            }
            Err(error) => return Err(Self::setup_error(error)),
        };
        Self::isolate(&project, repository, state_dir, &git, &root).map_err(Self::setup_error)
    }

    const fn shared(path: PathBuf, reason: &'static str) -> Self {
        Self {
            path,
            isolated: false,
            missing: false,
            shared_reason: Some(reason),
        }
    }

    fn setup_error(error: impl std::fmt::Display) -> String {
        // Local Git diagnostics are part of the requested recovery UI. Never
        // log them (or Pi diagnostics); keep them only in this chat's UI state.
        format!(
            "Could not prepare or save this chat's Git worktree. No prompt was sent. Your draft is unchanged. Fix the error and retry working context; any partial worktree is preserved.\n{error}"
        )
    }

    // Worktree isolation sequence (root, state, Git steps) kept whole. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    // `HEAD^{commit}` is Git revision syntax, not a Rust formatting placeholder.
    #[allow(clippy::literal_string_with_formatting_args)]
    fn isolate(
        project: &Path,
        repository: &Path,
        state_dir: &Path,
        git: &Git<'_>,
        root: &str,
    ) -> Result<Self, String> {
        let root = Path::new(
            root.strip_suffix('\n')
                .ok_or("Git root output is incomplete")?,
        )
        .canonicalize()
        .map_err(|e| e.to_string())?;
        if root != repository {
            return Err("Git root does not match the discovered checkout".into());
        }
        let relative = project.strip_prefix(&root).map_err(|e| e.to_string())?;
        // strip_prefix is component-aware. Explicitly forbid absolute paths,
        // parent traversal and other non-normal components before joining.
        if relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err("Project directory is not safely relative to its Git root".into());
        }
        // Resolve once to an immutable commit before any checkout. No index,
        // stash, file copy, branch switch, or source worktree mutation occurs.
        let commit = match git.run(&root, &["rev-parse", "--verify", "HEAD^{commit}"]) {
            Ok(commit) => commit,
            Err(error) => {
                // A failed HEAD lookup alone is NOT an unborn repo: malformed
                // refs, broken objects and permission failures must fail closed.
                // Only a symbolic HEAD whose branch genuinely does not exist
                // establishes the expected no-first-commit case.
                if let Ok(reference) = git.run(&root, &["symbolic-ref", "--quiet", "HEAD"])
                    && reference.trim().starts_with("refs/heads/")
                    && matches!(
                        git.run(
                            &root,
                            &["show-ref", "--verify", "--quiet", reference.trim()]
                        ),
                        Err(GitError::Exit { code: Some(1), .. })
                    )
                {
                    return Ok(Self::shared(
                        project.to_path_buf(),
                        "This Git repository has no first commit. This chat runs directly in the selected folder until a commit is available for isolation.",
                    ));
                }
                return Err(error.to_string());
            }
        };
        let commit = commit.trim();
        if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("Git returned an invalid commit ID".into());
        }
        let state_dir = state_dir.canonicalize().map_err(|e| e.to_string())?;
        if state_dir.starts_with(&root) {
            return Err("Worktree storage must be outside the original working copy".into());
        }
        let storage = state_dir.join("worktrees");
        std::fs::create_dir_all(&storage).map_err(|e| e.to_string())?;
        let storage = storage.canonicalize().map_err(|e| e.to_string())?;
        if storage.starts_with(&root) {
            return Err("Worktree storage must be outside the original working copy".into());
        }
        // Atomic directory allocation, not an exists-then-create race. Each
        // process/relaunch/chat has a separate durable context namespace.
        let allocation = loop {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = storage.join(format!(
                "chat-{}-{nonce}-{}",
                std::process::id(),
                ALLOCATION.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.to_string()),
            }
        };
        let path = allocation.join("worktree");
        let path_str = path.to_str().ok_or("Worktree path is not UTF-8")?;
        git.run(
            &root,
            &["worktree", "add", "--quiet", "--detach", path_str, commit],
        )
        .map_err(|error| error.to_string())?;
        // Check every directory before descending so no committed symlink can
        // route Pi into another directory (even one that happens to exist).
        // Missing/dirty-only directories and files are setup failures, never
        // grounds for falling back to the checkout root or the source folder.
        let worktree = path.canonicalize().map_err(|e| e.to_string())?;
        let mut path = worktree.clone();
        for component in relative.components() {
            path.push(component.as_os_str());
            let metadata = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(
                    "Project directory is absent or symlinked in the committed worktree".into(),
                );
            }
        }
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        if !path.starts_with(&worktree) {
            return Err("Project directory escapes the committed worktree".into());
        }
        let record = serde_json::json!({
            "project_path": project,
            "effective_path": path,
            "state": "Isolated",
            "commit": commit,
        });
        // Persist before making Send available. Failure preserves the worktree
        // and blocks sending; no rollback may delete potentially edited files.
        let temporary = allocation.join("context.json.tmp");
        std::fs::write(
            &temporary,
            serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?,
        )
        .and_then(|()| std::fs::rename(temporary, allocation.join("context.json")))
        .map_err(|e| e.to_string())?;
        Ok(Self {
            path,
            isolated: true,
            missing: false,
            shared_reason: None,
        })
    }
}

#[derive(Debug)]
enum GitError {
    Missing,
    Exit {
        code: Option<i32>,
        diagnostic: String,
    },
    Other(String),
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => write!(f, "Git executable not found on PATH"),
            Self::Exit { code, diagnostic } => {
                write!(f, "Git failed (exit {code:?}):\n{diagnostic}")
            }
            Self::Other(message) => f.write_str(message),
        }
    }
}

/// Keep relative/empty PATH entries anchored to the selected source project,
/// even when subsequent Git commands run at its enclosing repository root.
/// Never resolve tools relative to the app cwd or a newly allocated worktree.
struct Git<'a> {
    launch: &'a PiLaunch,
    path: Option<OsString>,
}

impl<'a> Git<'a> {
    fn for_project(project: &Path, launch: &'a PiLaunch) -> Result<Self, GitError> {
        let path = launch
            .search_path()
            .map(|path| {
                std::env::join_paths(std::env::split_paths(&path).map(|dir| project.join(dir)))
                    .map_err(|error| GitError::Other(error.to_string()))
            })
            .transpose()?;
        Ok(Self { launch, path })
    }

    /// Only a failed native lookup with a definitively empty search establishes
    /// missing Git. An existing (even dangling) candidate, inaccessible entry,
    /// broken interpreter or unknown native default must fail closed instead.
    fn launch_error(&self, error: &std::io::Error) -> GitError {
        if error.kind() == std::io::ErrorKind::NotFound
            && let Some(path) = &self.path
            && std::env::split_paths(path).all(|dir| {
                matches!(std::fs::symlink_metadata(dir.join("git")),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound)
            })
        {
            return GitError::Missing;
        }
        GitError::Other(error.to_string())
    }

    /// Argument-vector process API, no shell interpolation. Drain both pipes
    /// while polling: verbose failures cannot deadlock. Diagnostics stay local.
    fn run(&self, project: &Path, args: &[&str]) -> Result<String, GitError> {
        self.run_with_limit(project, args, 64 * 1024)
    }

    // Collect environment keys before mutating `command`; its iterator borrows the command.
    #[allow(clippy::needless_collect)]
    fn run_with_limit(
        &self,
        project: &Path,
        args: &[&str],
        output_limit: usize,
    ) -> Result<String, GitError> {
        let mut command = Command::new("git");
        self.launch.configure_command(&mut command);
        if let Some(path) = &self.path {
            command.env("PATH", path);
        } else {
            command.env_remove("PATH");
        }
        // With no explicit PATH, preserve native default lookup. Do not invent a
        // missing-Git classification before the OS has even tried to launch it.
        command
            .current_dir(project)
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "submodule.recurse=false",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Routing overrides must not redirect to another repository/index. envs()
        // also includes the isolated environment used by behavior checks.
        for key in command
            .get_envs()
            .map(|(key, _)| key.to_owned())
            .collect::<Vec<_>>()
        {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let mut child = command.spawn().map_err(|error| self.launch_error(&error))?;
        let mut stdout = child.stdout.take().expect("piped stdout");
        let mut stderr = child.stderr.take().expect("piped stderr");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        let result = (|| {
            set_nonblocking(&stdout)
                .and_then(|()| set_nonblocking(&stderr))
                .map_err(|e| GitError::Other(e.to_string()))?;
            loop {
                drain(&mut stdout, &mut out, output_limit)
                    .and_then(|()| drain(&mut stderr, &mut err, 64 * 1024))
                    .map_err(|e| GitError::Other(e.to_string()))?;
                match child.try_wait() {
                    Ok(Some(status)) => {
                        drain(&mut stdout, &mut out, output_limit)
                            .and_then(|()| drain(&mut stderr, &mut err, 64 * 1024))
                            .map_err(|e| GitError::Other(e.to_string()))?;
                        if !status.success() {
                            return Err(GitError::Exit {
                                code: status.code(),
                                diagnostic: String::from_utf8_lossy(&err).into_owned(),
                            });
                        }
                        return String::from_utf8(out).map_err(|e| GitError::Other(e.to_string()));
                    }
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    result => {
                        return Err(GitError::Other(format!(
                            "Git did not complete: {result:?}\n{}",
                            String::from_utf8_lossy(&err)
                        )));
                    }
                }
            }
        })();
        // Also reap after pipe setup/read/timeout errors; only our own Git child.
        let _ = child.kill();
        let _ = child.wait();
        result
    }
}

fn drain(pipe: &mut impl Read, output: &mut Vec<u8>, limit: usize) -> std::io::Result<()> {
    let mut buffer = [0; 8192];
    // Bound each poll as well as storage, even if a subprocess floods output.
    for _ in 0..8 {
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = limit.saturating_sub(output.len());
                output.extend_from_slice(&buffer[..n.min(remaining)]);
                if n > remaining && !output.ends_with(b"\n[Git output truncated]") {
                    output.extend_from_slice(b"\n[Git output truncated]");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// A pinned, applicable commit and its optional file contents. An absent file
/// is new relative to HEAD, including an untracked file or a staged addition.
/// No commit/repository/tool availability must never imply a new file.
pub struct HeadFile {
    pub head: String,
    pub text: Option<String>,
}

/// Read an immutable HEAD blob from the resolved file's own checkout, not the
/// app cwd, the parent project's HEAD, or either index diff.
pub fn head_file(
    path: &Path,
    tools_base: &Path,
    launch: &PiLaunch,
    limit: u64,
) -> Result<Option<HeadFile>, String> {
    let directory = path.parent().ok_or("The file has no parent folder.")?;
    let mut in_checkout = false;
    for ancestor in directory.ancestors() {
        match std::fs::symlink_metadata(ancestor.join(".git")) {
            Ok(_) => {
                in_checkout = true;
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("Cannot inspect Git metadata: {e}")),
        }
    }
    if !in_checkout {
        return Ok(None);
    }
    // Tool discovery keeps the original selected project's PATH anchoring,
    // while Git repository discovery uses the resolved file's own directory.
    let git = Git::for_project(tools_base, launch).map_err(|e| e.to_string())?;
    let head = git
        .run(directory, &["rev-parse", "--verify", "HEAD^{commit}"])
        .map_err(|e| e.to_string())?;
    let head = head.trim();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Git file name is not UTF-8.")?;
    let entry = git
        .run(
            directory,
            &["--literal-pathspecs", "ls-tree", "-z", head, "--", name],
        )
        .map_err(|e| e.to_string())?;
    if entry.is_empty() {
        return Ok(Some(HeadFile {
            head: head.to_owned(),
            text: None,
        }));
    }
    let header = entry
        .split_once('\t')
        .ok_or("Cannot read HEAD tree entry.")?
        .0;
    let mut fields = header.split_whitespace();
    let mode = fields.next();
    if !matches!(mode, Some("100644" | "100755")) || fields.next() != Some("blob") {
        return Err("The HEAD entry is not a regular text file.".into());
    }
    let blob = fields.next().ok_or("Missing HEAD blob.")?;
    let size = git
        .run(directory, &["cat-file", "-s", blob])
        .map_err(|e| e.to_string())?;
    let size: u64 = size
        .trim()
        .parse()
        .map_err(|_| "Cannot read HEAD blob size.")?;
    if size > limit {
        return Err("The HEAD baseline exceeds the read-only pane's 4 MiB limit.".into());
    }
    let output_limit = usize::try_from(limit).map_err(|_| "Cannot represent HEAD blob limit.")?;
    let text = git
        .run_with_limit(directory, &["cat-file", "blob", blob], output_limit)
        .map_err(|e| e.to_string())?;
    if text.len() as u64 != size {
        return Err("Cannot read the complete HEAD baseline.".into());
    }
    if text.contains('\0') {
        return Err("The HEAD baseline contains binary data.".into());
    }
    Ok(Some(HeadFile {
        head: head.to_owned(),
        text: Some(text),
    }))
}
