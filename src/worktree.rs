//! Per-chat working contexts. Git worktrees and their metadata outlive windows:
//! neither Drop nor Remove Project may erase a user's chat edits.
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static ALLOCATION: AtomicU64 = AtomicU64::new(0);

pub(crate) struct WorkingContext {
    pub path: PathBuf,
    pub isolated: bool,
}

impl WorkingContext {
    /// Called once by New Chat, off the UI thread, never by Send. A nested
    /// project keeps its repository-relative directory in the new worktree.
    pub fn create(project: &Path, state_dir: &Path) -> Result<Self, &'static str> {
        if !project.is_absolute() || !project.is_dir() {
            return Err(
                "Working folder unavailable. Open New Chat in an existing project folder. Your draft is unchanged.",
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
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    return Err(
                        "Could not inspect this project's Git metadata. Open New Chat after checking folder permissions. No prompt was sent.",
                    );
                }
                Ok(_) => {
                    repository = Some(ancestor);
                    break;
                }
            }
        }
        let Some(repository) = repository else {
            return Ok(Self {
                path: project,
                isolated: false,
            });
        };
        Self::isolate(&project, repository, state_dir).map_err(|error| {
            eprintln!("simple-pi-ide: chat isolation failed for {project:?}: {error}");
            // Never render subprocess stderr (paths/config/filter errors can
            // contain private data), nor silently run in the source/app cwd.
            "Could not prepare or save this chat's Git worktree. No prompt was sent and the original working copy was not changed. Check Git and app-state permissions, then open New Chat. Any created worktree is preserved in app state."
        })
    }

    fn isolate(project: &Path, repository: &Path, state_dir: &Path) -> Result<Self, String> {
        let root = git(project, &["rev-parse", "--show-toplevel"])?;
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
        let commit = git(&root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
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
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        };
        let path = allocation.join("worktree");
        let path_str = path.to_str().ok_or("Worktree path is not UTF-8")?;
        git(
            &root,
            &["worktree", "add", "--quiet", "--detach", path_str, commit],
        )?;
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
        })
    }
}

/// Argument-vector process API, no shell interpolation. Bound Git execution
/// and reap our own child on timeout. These commands produce only small commit
/// output (checkout is quiet); raw stderr is intentionally discarded.
fn git(project: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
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
        .stderr(Stdio::null());
    // Inherited Git routing/config overrides must not redirect this operation
    // to the IDE's own index, working copy, or another repository.
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Git did not complete: {result:?}"));
            }
        }
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!("Git exited with {}", output.status));
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}
