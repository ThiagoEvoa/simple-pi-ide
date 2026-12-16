//! Production Pi RPC boundary (SPI-014/015).
//!
//! Pi owns configuration, available models, and trust. Each chat retains one
//! persistent RPC conversation; discovery previews remain memory-only.
//! App-owned session associations never modify Pi history.
//! Never inspect auth files or surface raw diagnostics as UI/log text.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::session_association::SessionIdentity;

mod catalog;
mod children;
pub(crate) use children::PiChecks;
use children::PiProcess;
mod fork;
mod resume;
mod tree;
pub(crate) use catalog::{CATALOG_FAILURE, SavedSession};
pub(crate) use fork::{ForkFailure, ForkMessage, ForkResult};
#[cfg(test)]
pub(crate) use resume::HistoryOnly;
pub(crate) use resume::ResumeOutcome;
#[cfg(test)]
pub(crate) use resume::ResumedSession;
pub(crate) use tree::{SessionTree, TreeFailure};

/// SPI-044: the IDE's internal navigation extension, bundled with the app.
/// Pi's RPC surface has no tree-navigation command; the supported operation
/// (`ctx.navigateTree`) exists only through the extension API, so the IDE
/// ships this one command and loads it at every Pi launch. It never touches
/// session history files.
pub(crate) const TREE_EXTENSION: &str = include_str!("../extensions/ide-tree-navigate.js");

/// The absolute path the bundled extension is loaded from. Written atomically
/// so concurrent launches never observe a partial copy. Returns `None` when
/// the file cannot be prepared; the tree selector then reports the missing
/// supported operation honestly instead of emulating it.
fn tree_extension_path() -> Option<PathBuf> {
    let directory = std::env::temp_dir().join("simple-pi-ide-extensions");
    std::fs::create_dir_all(&directory).ok()?;
    let path = directory.join("ide-tree-navigate.js");
    // Launches run concurrently within one process. A PID-only staging path
    // lets one launch rename another's file and silently lose its extension.
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let temporary = directory.join(format!(
        "ide-tree-navigate-{}-{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&temporary, TREE_EXTENSION).ok()?;
    std::fs::rename(&temporary, &path).ok()?;
    Some(path)
}

/// How the Pi child inherits its environment. Normal app launches inherit all
/// configuration unchanged. Isolated launches let integration tests supply a
/// disposable HOME/agent directory without changing process-global environment.
/// The same environment is used for Git context preparation in that window.
#[derive(Clone, Default)]
pub struct PiLaunch {
    environment: Option<Vec<(OsString, OsString)>>,
}

impl PiLaunch {
    /// A completely isolated environment, with no inherited credentials.
    pub fn isolated(environment: Vec<(OsString, OsString)>) -> Self {
        Self {
            environment: Some(environment),
        }
    }

    /// Apply the window's child environment to project tools as well as Pi.
    /// Tests can isolate Git/Pi PATH and config without global env mutations.
    pub(crate) fn configure_command(&self, command: &mut Command) {
        if let Some(environment) = &self.environment {
            command.env_clear().envs(environment.iter().cloned());
        }
    }

    pub(crate) fn search_path(&self) -> Option<OsString> {
        match &self.environment {
            Some(env) => env
                .iter()
                .find(|(key, _)| key == "PATH")
                .map(|(_, value)| value.clone()),
            None => std::env::var_os("PATH"),
        }
    }

    fn executable(&self) -> Option<PathBuf> {
        self.find_executable("pi")
    }

    fn find_executable(&self, name: &str) -> Option<PathBuf> {
        let path = self.search_path()?;
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find_map(|candidate| {
                let metadata = candidate.metadata().ok()?;
                #[cfg(unix)]
                let executable = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let executable = true;
                (metadata.is_file() && executable)
                    .then(|| candidate.canonicalize().ok())
                    .flatten()
            })
    }

    /// Prepare exactly one captured Send. All readiness RPCs share a deadline;
    /// the UI may change its next-model intent while this snapshot is checked.
    pub(crate) fn prepare(
        &self,
        run: &PiRun,
        existing: Option<PiSession>,
        model: Option<&PiModel>,
        thinking: Option<&str>,
    ) -> Result<PiSession, Box<PreparationFailure>> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let had_session = existing.is_some();
        let mut session = match existing {
            Some(session) => session,
            None => self
                .open(&run.cwd, &run.checks, true)
                .map_err(PreparationFailure::without_catalog)?,
        };
        session.selections = Some(match session.read_selections(deadline) {
            Ok(selections) => selections,
            Err(error) => {
                session.close();
                return Err(PreparationFailure::without_catalog(error));
            }
        });
        let applied = (|| {
            if let Some(model) = model {
                session.select_model(model, deadline)?;
            }
            if let Some(thinking) = thinking {
                session.select_thinking(thinking, deadline)?;
            }
            Ok(())
        })();
        if let Err(error) = applied {
            // Rejection preserves the validated alternatives and an existing
            // conversation, but never submits this prompt with a substitute.
            let selections = session.selections.clone();
            let retained = if had_session
                && matches!(
                    error,
                    Readiness::ProviderUnavailable | Readiness::ThinkingUnavailable
                ) {
                Some(Box::new(session))
            } else {
                session.close();
                None
            };
            return Err(Box::new(PreparationFailure {
                session: retained,
                selections,
                error,
            }));
        }
        Ok(session)
    }

    /// Read-only new-chat discovery. It never prompts, mutates Pi settings or
    /// reserves a writer slot. The temporary, window-owned child is reaped on
    /// return; Send opens and validates its own actual conversation again.
    pub(crate) fn inspect(&self, cwd: &Path, checks: &PiChecks) -> Result<PiSelections, Readiness> {
        let mut session = self.open(cwd, checks, false)?;
        let result = session.read_selections(Instant::now() + Duration::from_secs(15));
        session.close();
        result
    }

    /// Discover thinking support for a future model in a disposable child,
    /// never the active conversation. RPC set_model does not persist defaults.
    pub(crate) fn inspect_model(
        &self,
        cwd: &Path,
        checks: &PiChecks,
        model: &PiModel,
    ) -> Result<PiSelections, Readiness> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut session = self.open(cwd, checks, false)?;
        let result = (|| {
            session.selections = Some(session.read_selections(deadline)?);
            session.select_model(model, deadline)?;
            Ok(session.selections().clone())
        })();
        session.close();
        result
    }

    fn open(
        &self,
        cwd: &Path,
        checks: &PiChecks,
        persistent: bool,
    ) -> Result<PiSession, Readiness> {
        self.open_inner(cwd, checks, persistent, None)
    }

    fn open_inner(
        &self,
        cwd: &Path,
        checks: &PiChecks,
        persistent: bool,
        saved: Option<&SavedSession>,
    ) -> Result<PiSession, Readiness> {
        // A restored history uses its original cwd; New Chat prepares isolation.
        // A restored relative path must never resolve against the app's cwd.
        if !cwd.is_absolute() || !cwd.is_dir() {
            return Err(Readiness::WorkingFolderUnavailable);
        }
        let directory = cwd
            .metadata()
            .map_err(|_| Readiness::WorkingFolderUnavailable)?;
        let Some(executable) = self.executable() else {
            return Err(Readiness::MissingPi);
        };
        let mut command = Command::new(executable);
        command
            .current_dir(cwd)
            .args(["--mode", "rpc"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Raw startup diagnostics may include secrets. Do not retain them.
            .stderr(Stdio::null());
        if !persistent {
            command.arg("--no-session");
        }
        if let Some(saved) = saved {
            command.arg("--session").arg(&saved.launch_path);
            // Explicit saved intent prevents Pi's automatic unavailable-model
            // fallback from silently changing the next resumed turn.
            if let Some(model) = &saved.saved_model {
                command.args(["--provider", &model.provider, "--model", &model.id]);
            }
            if let Some(level) = &saved.saved_thinking {
                command.args(["--thinking", level]);
            }
        }
        // SPI-044: load the bundled internal extension so the documented
        // supported tree-navigation operation is available to this launch.
        if let Some(extension) = tree_extension_path() {
            command.arg("--extension").arg(extension);
        }
        self.configure_command(&mut command);
        let (process, stdin, stdout) =
            checks.spawn(&mut command, cwd, persistent).map_err(|_| {
                if checks.is_closed() {
                    Readiness::CheckFailed
                } else {
                    Readiness::CannotLaunchPi
                }
            })?;
        let stdin = stdin.ok_or(Readiness::CheckFailed)?;
        let stdout = stdout.ok_or(Readiness::CheckFailed)?;
        let session = PiSession {
            stdin,
            stdout,
            pending: Vec::new(),
            next_request: 0,
            cwd: cwd.to_path_buf(),
            directory,
            selections: None,
            identity: None,
            history_key: None,
            session_name: None,
            resumed: false,
            process,
        };
        if set_nonblocking(&session.stdout).is_err() || set_nonblocking(&session.stdin).is_err() {
            session.close();
            return Err(Readiness::CheckFailed);
        }
        Ok(session)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Readiness {
    WorkingFolderUnavailable,
    MissingPi,
    CannotLaunchPi,
    ProviderUnavailable,
    CheckFailed,
    TimedOut,
    ThinkingUnavailable,
    AssociationUnavailable,
}

impl Readiness {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::WorkingFolderUnavailable => {
                "Working folder unavailable. Choose an existing absolute project folder; the app never falls back to its own working directory. Your draft is unchanged."
            }
            Self::MissingPi => {
                "Pi executable not found. Install Pi and make `pi --version` work on the PATH used to launch this app, then retry Send. Your draft is unchanged."
            }
            Self::CannotLaunchPi => {
                "Pi could not start. Check that `pi --version` works and repair the Pi installation or executable permissions, then retry Send. Your draft is unchanged."
            }
            Self::ProviderUnavailable => {
                "Pi has no usable configured provider/model. Open Pi in this working folder, configure a provider or sign in there, and select an available model with /model. Retry Send here afterward. Your draft is unchanged."
            }
            Self::CheckFailed => {
                "Pi readiness check failed. Open Pi in this working folder and resolve startup, configuration, or provider errors there. If project resources are needed, review /trust in Pi; the IDE never approves them for you. Then retry Send. Your draft is unchanged."
            }
            Self::TimedOut => {
                "Pi readiness check timed out. Open Pi in this working folder and resolve startup or extension problems there, then retry Send. Your draft is unchanged."
            }
            Self::AssociationUnavailable => {
                "Could not save this Pi session’s project association. No prompt was sent; your draft is unchanged. Check app-state storage permissions/free space and retry. Existing associations are never overwritten."
            }
            Self::ThinkingUnavailable => {
                "Pi's selected thinking level is unavailable. Choose an offered next-prompt thinking level, then retry Send. No replacement was selected by the IDE. Your draft is unchanged."
            }
        }
    }
}

/// Pi may allocate a history lazily beneath a symlinked custom store. Resolve
/// the existing ancestor even before the file/parent exists, off the UI thread,
/// so discovery's canonical path and an active chat share the same writer key.
fn history_file_key(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(canonical) = ancestor.canonicalize() {
            let suffix = path.strip_prefix(ancestor).unwrap_or(path);
            // Joining an empty suffix adds a slash: metadata then treats a
            // saved history file as a directory on macOS.
            return if suffix.as_os_str().is_empty() {
                canonical
            } else {
                canonical.join(suffix)
            };
        }
    }
    path.to_path_buf()
}

/// The pipe fields drop before the process guard, requesting EOF before reap.
/// Kept in the chat between sends; all RPC I/O runs on the background executor.
pub(crate) struct PiSession {
    stdin: std::process::ChildStdin,
    stdout: std::process::ChildStdout,
    pending: Vec<u8>,
    next_request: u64,
    cwd: PathBuf,
    directory: std::fs::Metadata,
    process: PiProcess,
    identity: Option<SessionIdentity>,
    pub(crate) history_key: Option<(String, PathBuf)>,
    resumed: bool,
    pub(crate) session_name: Option<String>,
    selections: Option<PiSelections>,
}

/// Keep single-line labels bounded and compatible with Pi's trimmed names.
pub(crate) fn valid_session_name(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty() && name.len() <= 1024 && !name.chars().any(char::is_control)).then_some(name)
}

#[derive(Clone, Copy)]
pub(crate) enum RenameFailure {
    Rejected,
    // The write may have reached Pi. Never retry implicitly or keep using an
    // unverified conversation after losing its acknowledgement/state response.
    Unconfirmed,
}

/// SPI-043: the verified `/session` command result (RPC `get_session_stats`).
/// Read-only session statistics; the graphical view maps these fields and
/// never changes the session through them.
pub(crate) struct SessionInfo {
    pub session_file: Option<String>,
    pub session_id: String,
    pub user_messages: u64,
    pub assistant_messages: u64,
    pub tool_calls: u64,
    pub tool_results: u64,
    pub total_messages: u64,
    pub token_input: u64,
    pub token_output: u64,
    pub token_cache_read: u64,
    pub token_cache_write: u64,
    pub token_total: u64,
    pub cost: f64,
}

#[derive(Clone, Copy)]
pub(crate) enum SessionInfoFailure {
    // Pi did not answer the read-only statistics request, or its answer was
    // not a usable session-statistics result. Nothing about the session changed.
    Unavailable,
}

const MAX_RECORD: usize = 4 * 1024 * 1024;
const MAX_TRANSCRIPT_TURN: usize = 8 * 1024 * 1024;

impl PiSession {
    /// Explicit background-only close barrier for uncertain operations/deletion.
    /// Drop alone schedules safe cleanup and never stalls the foreground.
    pub(crate) fn close(self) {
        let completion = self.process.completion_handle();
        drop(self);
        completion.wait();
    }

    /// The idle conversation is exclusively owned by this background task.
    /// A successful RPC alone is insufficient: use Pi's confirmed state and
    /// identity, never an optimistic local title or a direct JSONL rewrite.
    pub(crate) fn rename(&mut self, name: &str) -> Result<String, RenameFailure> {
        let name = valid_session_name(name).ok_or(RenameFailure::Rejected)?;
        if !self.working_folder_is_current()
            || !self
                .history_key
                .as_ref()
                .is_some_and(|(_, path)| path.is_file())
        {
            return Err(RenameFailure::Rejected);
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        self.name_command("set_session_name", json!({"name":name}), deadline)?;
        let state = self.name_command("get_state", json!({}), deadline)?;
        let key = state
            .get("sessionId")
            .and_then(Value::as_str)
            .zip(state.get("sessionFile").and_then(Value::as_str))
            .filter(|(_, file)| Path::new(file).is_absolute())
            .map(|(id, file)| (id.to_owned(), history_file_key(Path::new(file))));
        let confirmed = state
            .get("sessionName")
            .and_then(Value::as_str)
            .filter(|confirmed| *confirmed == name)
            .ok_or(RenameFailure::Unconfirmed)?;
        if key != self.history_key {
            return Err(RenameFailure::Unconfirmed);
        }
        self.session_name = Some(confirmed.to_owned());
        Ok(confirmed.to_owned())
    }

    fn name_command(
        &mut self,
        command: &str,
        mut payload: Value,
        deadline: Instant,
    ) -> Result<Value, RenameFailure> {
        let id = format!("ide-name-{}", self.next_request);
        self.next_request += 1;
        payload["id"] = json!(id);
        payload["type"] = json!(command);
        self.write(payload, deadline)
            .map_err(|_| RenameFailure::Unconfirmed)?;
        loop {
            let response = self
                .read(deadline)
                .map_err(|_| RenameFailure::Unconfirmed)?;
            if response.get("id").and_then(Value::as_str) != Some(&id) {
                continue;
            }
            if response["type"] != "response" || response["command"] != command {
                return Err(RenameFailure::Unconfirmed);
            }
            return match response.get("success").and_then(Value::as_bool) {
                Some(true) => Ok(response.get("data").cloned().unwrap_or(Value::Null)),
                Some(false) if command == "set_session_name" => Err(RenameFailure::Rejected),
                _ => Err(RenameFailure::Unconfirmed),
            };
        }
    }

    /// SPI-043: read the verified `/session` result. This RPC is read-only;
    /// a failed or malformed answer never changes the session or its history.
    pub(crate) fn session_info(&mut self) -> Result<SessionInfo, SessionInfoFailure> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let data = self.info_command("get_session_stats", json!({}), deadline)?;
        let count = |key: &str| {
            data.get(key)
                .and_then(Value::as_u64)
                .ok_or(SessionInfoFailure::Unavailable)
        };
        let tokens = data.get("tokens").ok_or(SessionInfoFailure::Unavailable)?;
        let token = |key: &str| {
            tokens
                .get(key)
                .and_then(Value::as_u64)
                .ok_or(SessionInfoFailure::Unavailable)
        };
        Ok(SessionInfo {
            // Pi reports `undefined` for an unsaved session; the view shows the
            // same honest "In-memory" mapping as the CLI instead of guessing.
            session_file: data
                .get("sessionFile")
                .and_then(Value::as_str)
                .map(str::to_owned),
            session_id: data
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or(SessionInfoFailure::Unavailable)?
                .to_owned(),
            user_messages: count("userMessages")?,
            assistant_messages: count("assistantMessages")?,
            tool_calls: count("toolCalls")?,
            tool_results: count("toolResults")?,
            total_messages: count("totalMessages")?,
            token_input: token("input")?,
            token_output: token("output")?,
            token_cache_read: token("cacheRead")?,
            token_cache_write: token("cacheWrite")?,
            token_total: token("total")?,
            cost: data
                .get("cost")
                .and_then(Value::as_f64)
                .ok_or(SessionInfoFailure::Unavailable)?,
        })
    }

    /// SPI-048: ask Pi for the /copy target, not a reconstruction of the
    /// rendered transcript. Pi chooses the last eligible assistant reply,
    /// concatenates text blocks (not thinking/tools) and trims the result.
    pub(crate) fn last_assistant_text(&mut self) -> Result<Option<String>, SessionInfoFailure> {
        let data = self.info_command(
            "get_last_assistant_text",
            json!({}),
            Instant::now() + Duration::from_secs(15),
        )?;
        let data = data.as_object().ok_or(SessionInfoFailure::Unavailable)?;
        match data.get("text") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            _ => Err(SessionInfoFailure::Unavailable),
        }
    }

    fn info_command(
        &mut self,
        command: &str,
        mut payload: Value,
        deadline: Instant,
    ) -> Result<Value, SessionInfoFailure> {
        let id = format!("ide-info-{}", self.next_request);
        self.next_request += 1;
        payload["id"] = json!(id);
        payload["type"] = json!(command);
        self.write(payload, deadline)
            .map_err(|_| SessionInfoFailure::Unavailable)?;
        loop {
            let response = self
                .read(deadline)
                .map_err(|_| SessionInfoFailure::Unavailable)?;
            if response.get("id").and_then(Value::as_str) != Some(&id) {
                continue;
            }
            if response["type"] != "response" || response["command"] != command {
                return Err(SessionInfoFailure::Unavailable);
            }
            return match response.get("success").and_then(Value::as_bool) {
                Some(true) => Ok(response.get("data").cloned().unwrap_or(Value::Null)),
                _ => Err(SessionInfoFailure::Unavailable),
            };
        }
    }

    /// SPI-044: read the validated session tree and the live current
    /// position. This RPC is read-only; a failed or malformed answer never
    /// changes the session or its history.
    pub(crate) fn tree(&mut self) -> Result<SessionTree, TreeFailure> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let data = self.tree_command("get_tree", json!({}), deadline)?;
        tree::parse_tree(&data).map_err(|_| TreeFailure::Unavailable)
    }

    /// SPI-044: confirm a tree selection through Pi's supported operation.
    ///
    /// Pi's RPC surface has no tree-navigation command; the documented
    /// supported route is the internal extension command dispatched through
    /// `prompt` (`get_commands`: run a command by prefixing its name with
    /// `/`), which calls Pi's `ctx.navigateTree`. The guard verifies the
    /// command is registered before dispatching, so the command text can
    /// never reach the model as an ordinary prompt. The move is verified
    /// against Pi's own `get_entries` data; the IDE never edits session
    /// history files to emulate navigation.
    pub(crate) fn navigate_tree(&mut self, target: &str) -> Result<SessionTree, TreeFailure> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let commands = self.tree_command("get_commands", json!({}), deadline)?;
        let registered = commands
            .get("commands")
            .and_then(Value::as_array)
            .is_some_and(|list| {
                list.iter().any(|command| {
                    command.get("name").and_then(Value::as_str) == Some("ide-tree-navigate")
                        && command.get("source").and_then(Value::as_str) == Some("extension")
                })
            });
        if !registered {
            return Err(TreeFailure::Unsupported);
        }
        let response = self.tree_command(
            "prompt",
            json!({"message": format!("/ide-tree-navigate {target}")}),
            deadline,
        )?;
        if response.get("disposition").and_then(Value::as_str) != Some("handled") {
            // The command text was not executed as an extension command.
            return Err(TreeFailure::Unsupported);
        }
        let entries = self.tree_command("get_entries", json!({}), deadline)?;
        if entries.get("leafId").and_then(Value::as_str) != Some(target) {
            return Err(TreeFailure::Rejected);
        }
        self.tree()
    }

    fn tree_command(
        &mut self,
        command: &str,
        mut payload: Value,
        deadline: Instant,
    ) -> Result<Value, TreeFailure> {
        let id = format!("ide-tree-{}", self.next_request);
        self.next_request += 1;
        payload["id"] = json!(id);
        payload["type"] = json!(command);
        self.write(payload, deadline)
            .map_err(|_| TreeFailure::Unavailable)?;
        loop {
            let response = self.read(deadline).map_err(|_| TreeFailure::Unavailable)?;
            if response.get("id").and_then(Value::as_str) != Some(&id) {
                continue;
            }
            if response["type"] != "response" || response["command"] != command {
                return Err(TreeFailure::Unavailable);
            }
            return match response.get("success").and_then(Value::as_bool) {
                Some(true) => Ok(response.get("data").cloned().unwrap_or(Value::Null)),
                _ => Err(TreeFailure::Unavailable),
            };
        }
    }

    /// Manual compaction is a long-running Pi mutation, never a slash prompt.
    /// An absent/malformed response is uncertain: callers must close this stream.
    pub(crate) fn compact(
        &mut self,
        instructions: &str,
    ) -> Result<(String, u64), (bool, &'static str)> {
        let uncertain = (
            true,
            "The IDE could not confirm compaction. Pi may have saved a result. Close the IDE and reopen this session in Pi to verify before retrying.",
        );
        if !self.working_folder_is_current() {
            return Err((
                false,
                "Pi could not compact: the working folder is unavailable.",
            ));
        }
        let deadline = Instant::now() + Duration::from_secs(300);
        let id = format!("ide-compact-{}", self.next_request);
        self.next_request += 1;
        let mut payload = json!({"type":"compact", "id":id});
        if !instructions.trim().is_empty() {
            payload["customInstructions"] = json!(instructions);
        }
        self.write(payload, deadline).map_err(|_| uncertain)?;
        loop {
            let response = self.read(deadline).map_err(|_| uncertain)?;
            if response.get("id").and_then(Value::as_str) != Some(&id) {
                continue;
            }
            if response["type"] != "response" || response["command"] != "compact" {
                return Err(uncertain);
            }
            match response.get("success").and_then(Value::as_bool) {
                Some(false) => {
                    // Do not surface arbitrary provider/extension diagnostics. A
                    // post-save extension can throw too: never promise no change.
                    let message = match response.get("error").and_then(Value::as_str) {
                        Some("Nothing to compact (session too small)") => {
                            "Pi could not compact: nothing to compact (session too small)."
                        }
                        Some("Already compacted") => {
                            "Pi could not compact: this session is already compacted."
                        }
                        Some("Compaction cancelled") => {
                            "Pi could not compact: compaction was cancelled."
                        }
                        _ => {
                            "Pi could not compact. No success was confirmed. Inspect this session in Pi before retrying."
                        }
                    };
                    return Err((false, message));
                }
                Some(true) => {
                    let data = &response["data"];
                    let summary = data
                        .get("summary")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .ok_or(uncertain)?;
                    data.get("firstKeptEntryId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or(uncertain)?;
                    let tokens = data
                        .get("tokensBefore")
                        .and_then(Value::as_u64)
                        .ok_or(uncertain)?;
                    return Ok((summary.to_owned(), tokens));
                }
                _ => return Err(uncertain),
            }
        }
    }

    /// SPI-045: read the user turns Pi offers as fork points. This RPC is
    /// read-only; a failed or malformed answer never changes the session.
    pub(crate) fn fork_messages(&mut self) -> Result<Vec<ForkMessage>, ForkFailure> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let data = self.fork_command("get_fork_messages", json!({}), deadline)?;
        fork::parse_fork_messages(&data)
    }

    /// SPI-045: confirm a fork point through Pi's supported `fork` operation.
    ///
    /// Pi forks "before" the selected user message and reports whether the
    /// user canceled at the `session_before_fork` prompt. A canceled fork
    /// changes nothing; a confirmed fork creates a distinct session that keeps
    /// this effective cwd while leaving the source session file untouched. The
    /// IDE never edits session history files to emulate a fork.
    pub(crate) fn fork(&mut self, entry_id: &str) -> Result<ForkResult, ForkFailure> {
        if !self.working_folder_is_current() {
            return Err(ForkFailure::Unavailable);
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let data = self.fork_command("fork", json!({"entryId": entry_id}), deadline)?;
        fork::parse_fork_result(&data).map_err(|_| ForkFailure::Unconfirmed)
    }

    /// SPI-046: Pi duplicates the saved session at its current history position.
    /// Never copy JSONL ourselves: Pi owns clone/cancellation/runtime switching.
    pub(crate) fn clone_session(&mut self) -> Result<ForkResult, ForkFailure> {
        if !self.working_folder_is_current() {
            return Err(ForkFailure::Unavailable);
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let data = self.fork_command("clone", json!({}), deadline)?;
        fork::parse_fork_result(&data).map_err(|_| ForkFailure::Unconfirmed)
    }

    /// A fork replaces Pi's runtime. Refresh its distinct identity, effective
    /// model/thinking and visible transcript together, never displaying the
    /// source's later turns as if they belonged to the fork.
    pub(crate) fn refresh_forked_identity(
        &mut self,
    ) -> Result<Vec<(String, TranscriptEntry)>, ForkFailure> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let state = self
            .fork_command("get_state", json!({}), deadline)
            .map_err(|_| ForkFailure::Unconfirmed)?;
        let identity = SessionIdentity::from_state(&state).ok_or(ForkFailure::Unconfirmed)?;
        let key = state
            .get("sessionId")
            .and_then(Value::as_str)
            .zip(state.get("sessionFile").and_then(Value::as_str))
            .map(|(id, path)| (id.to_owned(), history_file_key(Path::new(path))))
            .ok_or(ForkFailure::Unconfirmed)?;
        if self
            .history_key
            .as_ref()
            .is_some_and(|(id, path)| id == &key.0 || path == &key.1)
        {
            return Err(ForkFailure::Unconfirmed);
        }
        // read_selections validates a resumed runtime against its cached key.
        // Adopt the verified new key first; any subsequent failure closes this
        // connection instead of returning a partially refreshed chat.
        self.history_key = Some(key);
        self.identity = Some(identity);
        let selections = self
            .read_selections(deadline)
            .map_err(|_| ForkFailure::Unconfirmed)?;
        let history = self
            .resume_messages(deadline)
            .map_err(|_| ForkFailure::Unconfirmed)?;
        // Identity/history validation can outlive a folder move. Never bind a
        // newly forked runtime to a replacement at the advertised effective cwd.
        if !self.working_folder_is_current() {
            return Err(ForkFailure::Unconfirmed);
        }
        self.selections = Some(selections);
        self.session_name = state
            .get("sessionName")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned);
        Ok(history)
    }

    fn fork_command(
        &mut self,
        command: &str,
        mut payload: Value,
        deadline: Instant,
    ) -> Result<Value, ForkFailure> {
        let id = format!("ide-fork-{}", self.next_request);
        self.next_request += 1;
        payload["id"] = json!(id);
        payload["type"] = json!(command);
        // A partial write or a lost/malformed answer to a mutating fork is
        // ambiguous. Do not retain an apparently unchanged source.
        let uncertain = if matches!(command, "fork" | "clone") {
            ForkFailure::Unconfirmed
        } else {
            ForkFailure::Unavailable
        };
        self.write(payload, deadline).map_err(|_| uncertain)?;
        loop {
            let response = self.read(deadline).map_err(|_| uncertain)?;
            if response.get("id").and_then(Value::as_str) != Some(&id) {
                continue;
            }
            if response["type"] != "response" || response["command"] != command {
                return Err(uncertain);
            }
            return match response.get("success").and_then(Value::as_bool) {
                Some(true) => Ok(response.get("data").cloned().unwrap_or(Value::Null)),
                // A failed post-fork extension/runtime replacement can
                // report success:false after creating the new session.
                Some(false) | None => Err(uncertain),
            };
        }
    }

    /// A failed save keeps the conversation idle for retry, never sends first
    /// and attempts to repair ownership afterward.
    pub(crate) fn bind(&self, state_dir: &Path, project: &Path) -> Result<(), Readiness> {
        // Custom CLI IDs have no UUID-only IDE binding. Their cwd ownership
        // was revalidated by discovery; the open chat still retains its key.
        if self.resumed && self.identity.is_none() {
            return Ok(());
        }
        self.identity
            .as_ref()
            .ok_or(Readiness::AssociationUnavailable)?
            .bind(state_dir, project, &self.cwd)
            .map_err(|_| Readiness::AssociationUnavailable)
    }

    /// A long-lived child must not keep running in a moved/replaced directory
    /// while the UI advertises the old path. This is cwd identity, not a sandbox.
    fn working_folder_is_current(&self) -> bool {
        let Ok(current) = self.cwd.metadata() else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            current.is_dir()
                && current.dev() == self.directory.dev()
                && current.ino() == self.directory.ino()
        }
        #[cfg(not(unix))]
        {
            current.is_dir()
        }
    }

    fn write(&mut self, value: Value, deadline: Instant) -> Result<(), TurnError> {
        let mut bytes = serde_json::to_vec(&value).map_err(|_| TurnError::Failed)?;
        bytes.push(b'\n');
        let mut written = 0;
        while written < bytes.len() {
            self.check_deadline(deadline)?;
            match self.stdin.write(&bytes[written..]) {
                Ok(0) => return Err(TurnError::Failed),
                Ok(count) => written += count,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(TurnError::Failed),
            }
        }
        Ok(())
    }

    fn check_deadline(&self, deadline: Instant) -> Result<(), TurnError> {
        if self.process.checks.is_closed() {
            return Err(TurnError::Failed);
        }
        if Instant::now() >= deadline {
            return Err(TurnError::TimedOut);
        }
        Ok(())
    }

    fn read(&mut self, deadline: Instant) -> Result<Value, TurnError> {
        self.read_inner(deadline, |_| Ok(()))
    }

    /// Reads one record while a run is active. Between polls, drains pending
    /// stop requests so an `abort` reaches Pi promptly even while the agent is
    /// silent (SPI-024).
    fn read_inner(
        &mut self,
        deadline: Instant,
        mut poll: impl FnMut(&mut Self) -> Result<(), TurnError>,
    ) -> Result<Value, TurnError> {
        let mut buffer = [0; 8192];
        loop {
            self.check_deadline(deadline)?;
            poll(self)?;
            if let Some(newline) = self.pending.iter().position(|byte| *byte == b'\n') {
                if newline > MAX_RECORD {
                    return Err(TurnError::TranscriptLimit);
                }
                let line: Vec<u8> = self.pending.drain(..=newline).collect();
                return serde_json::from_slice(&line).map_err(|_| TurnError::Failed);
            }
            if self.pending.len() > MAX_RECORD {
                return Err(TurnError::TranscriptLimit);
            }
            match self.stdout.read(&mut buffer) {
                Ok(0) => return Err(TurnError::Failed),
                Ok(count) => self.pending.extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(TurnError::Failed),
            }
        }
    }

    /// Writes one `abort` per pending stop request (SPI-024). Idempotent per
    /// request: the attempt counter advances only after a successful write, so
    /// a retry writes a fresh command instead of reusing a stale one.
    fn drain_stop_request(
        &mut self,
        stop: &StopControl,
        deadline: Instant,
    ) -> Result<Option<String>, TurnError> {
        if !stop.pending_request() {
            return Ok(None);
        }
        let request = stop.requests();
        let id = format!("ide-abort-{}", self.next_request);
        self.next_request += 1;
        self.write(json!({"id": id, "type": "abort"}), deadline)?;
        stop.begin_attempt(request);
        Ok(Some(id))
    }

    pub(crate) fn selections(&self) -> &PiSelections {
        self.selections
            .as_ref()
            .expect("validated session selections")
    }

    /// Called only at the idle Send boundary, with that click's model snapshot.
    /// Never issue set_model while run() owns this session's stream.
    fn select_model(&mut self, model: &PiModel, deadline: Instant) -> Result<(), Readiness> {
        let current = self.selections();
        if !current.models.contains(model) {
            return Err(Readiness::ProviderUnavailable);
        }
        if current.model.as_ref() != Some(model) {
            let id = format!("ide-set-model-{}", self.next_request);
            self.next_request += 1;
            self.write(
                json!({"id":id,"type":"set_model","provider":model.provider,"modelId":model.id}),
                deadline,
            )
            .map_err(readiness_error)?;
            loop {
                let record = self.read(deadline).map_err(readiness_error)?;
                if record.get("id").and_then(Value::as_str) != Some(&id) {
                    continue;
                }
                if record.get("type").and_then(Value::as_str) != Some("response")
                    || record.get("command").and_then(Value::as_str) != Some("set_model")
                    || record.get("success").and_then(Value::as_bool) != Some(true)
                    || record.get("data").and_then(PiModel::parse).as_ref() != Some(model)
                {
                    return Err(Readiness::ProviderUnavailable);
                }
                break;
            }
        } else {
            return Ok(());
        }
        // Pi may adjust thinking support with the model. Read its effective
        // values rather than invent a level or carry stale availability.
        let selections = self.read_selections(deadline)?;
        let applied = selections.model.as_ref() == Some(model);
        self.selections = Some(selections);
        if !applied {
            return Err(Readiness::ProviderUnavailable);
        }
        Ok(())
    }

    /// Apply only the captured Send intent. Pi can report success while
    /// clamping a level, so support and effective state both must agree.
    fn select_thinking(&mut self, thinking: &str, deadline: Instant) -> Result<(), Readiness> {
        let current = self.selections();
        if !current.levels.iter().any(|level| level == thinking) {
            return Err(Readiness::ThinkingUnavailable);
        }
        if current.thinking.as_deref() == Some(thinking) {
            return Ok(());
        }
        let model = current.model.clone();
        let id = format!("ide-set-thinking-{}", self.next_request);
        self.next_request += 1;
        self.write(
            json!({"id": id, "type": "set_thinking_level", "level": thinking}),
            deadline,
        )
        .map_err(readiness_error)?;
        loop {
            let record = self.read(deadline).map_err(readiness_error)?;
            if record.get("id").and_then(Value::as_str) != Some(&id) {
                continue;
            }
            if record.get("type").and_then(Value::as_str) != Some("response")
                || record.get("command").and_then(Value::as_str) != Some("set_thinking_level")
                || record.get("success").and_then(Value::as_bool) != Some(true)
            {
                return Err(Readiness::ThinkingUnavailable);
            }
            break;
        }
        self.selections = Some(self.read_selections(deadline)?);
        let applied = self.selections();
        if applied.model != model
            || applied.thinking.as_deref() != Some(thinking)
            || !applied.thinking_available()
        {
            return Err(Readiness::ThinkingUnavailable);
        }
        Ok(())
    }

    fn read_selections(&mut self, deadline: Instant) -> Result<PiSelections, Readiness> {
        for (id, command) in [
            ("ide-state", "get_state"),
            ("ide-models", "get_available_models"),
            ("ide-levels", "get_available_thinking_levels"),
        ] {
            self.write(json!({"id":id,"type":command}), deadline)
                .map_err(readiness_error)?;
        }
        let mut state = None;
        let mut models = None;
        let mut virtual_models = Vec::new();
        let mut levels = None;
        loop {
            let record = self.read(deadline).map_err(readiness_error)?;
            if record.get("type").and_then(Value::as_str) != Some("response") {
                continue;
            }
            let id = record.get("id").and_then(Value::as_str);
            let expected = match id {
                Some("ide-state") => "get_state",
                Some("ide-models") => "get_available_models",
                Some("ide-levels") => "get_available_thinking_levels",
                _ => continue,
            };
            if record.get("command").and_then(Value::as_str) != Some(expected)
                || record.get("success").and_then(Value::as_bool) != Some(true)
            {
                return Err(Readiness::CheckFailed);
            }
            match id {
                Some("ide-state") => {
                    state = Some(
                        record
                            .get("data")
                            .filter(|d| d.is_object())
                            .cloned()
                            .ok_or(Readiness::CheckFailed)?,
                    );
                }
                Some("ide-models") => {
                    virtual_models = record
                        .pointer("/data/models")
                        .and_then(Value::as_array)
                        .ok_or(Readiness::CheckFailed)?
                        .iter()
                        .filter(|model| model["api"] == "pi-virtual")
                        .map(PiModel::parse)
                        .collect::<Option<Vec<_>>>()
                        .ok_or(Readiness::CheckFailed)?;
                    models = Some(
                        record
                            .pointer("/data/models")
                            .and_then(Value::as_array)
                            .ok_or(Readiness::CheckFailed)?
                            .iter()
                            .map(PiModel::parse)
                            .collect::<Option<Vec<_>>>()
                            .ok_or(Readiness::CheckFailed)?,
                    );
                }
                Some("ide-levels") => {
                    levels = Some(
                        record
                            .pointer("/data/levels")
                            .and_then(Value::as_array)
                            .ok_or(Readiness::CheckFailed)?
                            .iter()
                            .map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_owned))
                            .collect::<Option<Vec<_>>>()
                            .ok_or(Readiness::CheckFailed)?,
                    );
                }
                _ => unreachable!(),
            }
            if let (Some(state), Some(models), Some(levels)) = (&state, &models, &levels) {
                let key = state
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .zip(state.get("sessionFile").and_then(Value::as_str))
                    .filter(|(_, path)| Path::new(path).is_absolute())
                    .map(|(id, path)| (id.to_owned(), history_file_key(Path::new(path))));
                if self.resumed && self.history_key.is_some() && self.history_key != key {
                    return Err(Readiness::AssociationUnavailable);
                }
                let identity = SessionIdentity::from_state(state);
                if self.identity.is_some() && self.identity != identity {
                    return Err(Readiness::AssociationUnavailable);
                }
                self.history_key = if identity.is_some() || self.resumed {
                    key
                } else {
                    None
                };
                self.identity = identity;
                self.session_name = state
                    .get("sessionName")
                    .and_then(Value::as_str)
                    .filter(|name| !name.trim().is_empty())
                    .map(str::to_owned);
                let model = match state.get("model").filter(|v| !v.is_null()) {
                    Some(value) => Some(PiModel::parse(value).ok_or(Readiness::CheckFailed)?),
                    None => None,
                };
                let thinking = state
                    .get("thinkingLevel")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                return Ok(PiSelections {
                    model,
                    thinking,
                    models: models.clone(),
                    virtual_models,
                    levels: levels.clone(),
                });
            }
        }
    }

    pub(crate) fn run(
        &mut self,
        prompt: &str,
        run: &PiRun,
        stop: Option<&StopControl>,
        mut progress: impl FnMut(&[TranscriptEntry]),
    ) -> TurnResult {
        let mut result = TurnResult {
            messages: Vec::new(),
            error: None,
            accepted: false,
            usable: true,
            stopped: false,
        };
        // Retained conversations must use the same guard as first launches.
        // Future resume/fork/clone callers cannot run without a cwd claim.
        let guarded = self.cwd == run.cwd && self.process.checks.same_window(&run.checks);
        if let Err(error) = if guarded {
            self.run_inner(prompt, &mut result, stop, &mut progress)
        } else {
            Err(TurnError::WorkingFolderChanged)
        } {
            result.usable = !matches!(
                error,
                TurnError::Failed
                    | TurnError::TimedOut
                    | TurnError::WorkingFolderChanged
                    | TurnError::TranscriptLimit
            );
            result.error = Some(error);
            result.finish_incomplete_tools();
            progress(&result.messages);
        }
        result
    }

    fn run_inner(
        &mut self,
        prompt: &str,
        result: &mut TurnResult,
        stop: Option<&StopControl>,
        progress: &mut impl FnMut(&[TranscriptEntry]),
    ) -> Result<(), TurnError> {
        if !self.working_folder_is_current() {
            return Err(TurnError::WorkingFolderChanged);
        }
        let deadline = Instant::now() + Duration::from_secs(300);
        let id = format!("ide-prompt-{}", self.next_request);
        self.next_request += 1;
        self.write(json!({"id":id,"type":"prompt","message":prompt}), deadline)?;
        let mut settled = false;
        let mut aborted_settled = false;
        let mut last_message_failed = false;
        let mut active_message = None;
        let mut streaming = None;
        let mut tools = HashMap::new();
        let mut abort_ids = Vec::new();
        loop {
            let record = self.read_inner(deadline, |session| {
                if let Some(stop) = stop {
                    if let Some(id) = session.drain_stop_request(stop, deadline)? {
                        abort_ids.push(id);
                        progress(&result.messages);
                    }
                    if stop.expired() {
                        // Poll even while Pi is silent. Both abort acceptance
                        // and settlement must arrive within this window.
                        // Failure leaves the run visible and retryable; a late
                        // confirmation may still settle the current attempt.
                        stop.fail();
                        progress(&result.messages);
                    }
                }
                Ok(())
            })?;
            match record.get("type").and_then(Value::as_str) {
                Some("response") if record.get("id").and_then(Value::as_str) == Some(&id) => {
                    if record.get("command").and_then(Value::as_str) != Some("prompt") {
                        return Err(TurnError::Failed);
                    }
                    match record.get("success").and_then(Value::as_bool) {
                        Some(true) => result.accepted = true,
                        Some(false) => return Err(TurnError::Rejected),
                        None => return Err(TurnError::Failed),
                    }
                    if record.pointer("/data/disposition").and_then(Value::as_str)
                        == Some("handled")
                    {
                        return Ok(()); // no run or agent_settled for handled commands
                    }
                }
                // Stop confirmation (SPI-024): the abort response is observed
                // independently of prompt acceptance and never re-derives it.
                // A rejected or malformed response fails the stop attempt; the
                // run itself stays visible for retry.
                Some("response")
                    if record
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| abort_ids.iter().any(|issued| issued == id)) =>
                {
                    if let Some(stop) = stop {
                        match (
                            record.get("command").and_then(Value::as_str),
                            record.get("success").and_then(Value::as_bool),
                        ) {
                            (Some("abort"), Some(true)) => stop.abort_accepted(),
                            _ if record.get("id").and_then(Value::as_str)
                                == abort_ids.last().map(String::as_str) =>
                            {
                                stop.fail();
                                progress(&result.messages);
                            }
                            _ => {} // A prior failed response cannot fail a retry.
                        }
                    }
                }
                // Pi's events have no prompt ID. Only consume text/settlement after
                // this request's authoritative acceptance; old buffered events and
                // unrelated command responses must not become this turn's output.
                _ if !result.accepted => {}
                Some("message_start")
                    if record.pointer("/message/role").and_then(Value::as_str)
                        == Some("assistant") =>
                {
                    active_message = None;
                    streaming = Some(StreamingText::default());
                }
                Some("message_update") if streaming.is_some() => {
                    // Pi 1.9 wire events are delta-only; older SDK-style records
                    // include cumulative message snapshots. Normalize both once.
                    if let Some(text) = streaming.as_mut().unwrap().update(&record)? {
                        update_turn_text(result, &mut active_message, text, progress)?;
                    }
                }
                Some("message_end")
                    if record.pointer("/message/role").and_then(Value::as_str)
                        == Some("assistant") =>
                {
                    let message = &record["message"];
                    last_message_failed = matches!(
                        message.get("stopReason").and_then(Value::as_str),
                        Some("error" | "aborted")
                    );
                    // Reconcile successful authoritative text into the same row.
                    // On provider error, retain already streamed normal text,
                    // never raw provider diagnostics or error-message content.
                    if !last_message_failed && let Some(text) = assistant_text(message) {
                        update_turn_text(result, &mut active_message, text, progress)?;
                    }
                    active_message = None;
                    streaming = None;
                }
                Some("agent_settled") => {
                    if record.get("aborted").and_then(Value::as_bool) == Some(true) {
                        // Pi 1.9 normally settles before acknowledging abort.
                        // Retain this new settlement independently of the
                        // correlated response, but reject unsolicited aborts.
                        if abort_ids.is_empty() {
                            return Err(TurnError::Provider);
                        }
                        aborted_settled = true;
                    } else {
                        settled = true;
                    }
                }
                Some("tool_execution_start" | "tool_execution_update" | "tool_execution_end") => {
                    result.update_tool(&record, &mut tools)?;
                    progress(&result.messages);
                }
                _ => {} // agent_end does not settle the turn
            }
            if aborted_settled {
                // Both records must belong to this run, in either order. Until
                // then keep reading/polling so Stopping, timeout and retry stay
                // active; normal completion must not unlock draft sending.
                if stop.is_some_and(|stop| stop.accept_abort_settle()) {
                    result.stopped = true;
                    result.finish_incomplete_tools();
                    return Ok(());
                }
                continue;
            }
            if settled && result.accepted {
                if result.messages.iter().any(|entry| matches!(entry, TranscriptEntry::Tool(tool) if tool.status == ToolStatus::Running)) {
                    return Err(TurnError::Failed);
                }
                return if last_message_failed {
                    Err(TurnError::Provider)
                } else {
                    Ok(())
                };
            }
        }
    }
}

/// Pi RPC's text blocks are identified by contentIndex, not update order.
/// Thinking and unvalidated model tool-call deltas are not transcript actions.
#[derive(Default)]
struct StreamingText {
    blocks: BTreeMap<u64, String>,
}

impl StreamingText {
    fn update(&mut self, record: &Value) -> Result<Option<String>, TurnError> {
        if record.pointer("/message/role").and_then(Value::as_str) == Some("assistant")
            && let Some(content) = record.pointer("/message/content").and_then(Value::as_array)
        {
            // Compatibility with cumulative SDK/older RPC records: don't also
            // append assistantMessageEvent.delta from the very same record.
            self.blocks = content
                .iter()
                .enumerate()
                .filter(|(_, block)| block["type"] == "text")
                .filter_map(|(index, block)| {
                    Some((index as u64, block["text"].as_str()?.to_owned()))
                })
                .collect();
        } else {
            let event = &record["assistantMessageEvent"];
            let Some(index) = event.get("contentIndex").and_then(Value::as_u64) else {
                return Ok(None);
            };
            match event.get("type").and_then(Value::as_str) {
                Some("text_delta") => {
                    let Some(delta) = event.get("delta").and_then(Value::as_str) else {
                        return Ok(None);
                    };
                    if delta.is_empty() {
                        return Ok(None);
                    }
                    self.blocks.entry(index).or_default().push_str(delta);
                }
                Some("text_end") => {
                    let Some(text) = event.get("content").and_then(Value::as_str) else {
                        return Ok(None);
                    };
                    self.blocks.insert(index, text.to_owned());
                }
                _ => return Ok(None),
            }
        }
        // Bound bookkeeping too, including a stream of empty text_end records.
        if self.blocks.len() > 4096 {
            return Err(TurnError::Failed);
        }
        Ok(Some(
            self.blocks.values().cloned().collect::<Vec<_>>().join("\n"),
        ))
    }
}

/// Extract only visible assistant text from the installed Pi RPC schema.
fn assistant_text(message: &Value) -> Option<String> {
    Some(
        message
            .get("content")?
            .as_array()?
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Ordered user-facing content only. Opaque result.details, provider errors,
/// thinking and speculative toolcall_delta arguments never enter this model.
#[derive(Clone, PartialEq)]
pub(crate) enum TranscriptEntry {
    Text(String),
    Tool(ToolAction),
}

#[derive(Clone, PartialEq)]
pub(crate) struct ToolAction {
    pub id: String,
    pub name: String,
    pub args: String,
    // Project once at the RPC/history boundary, not by reparsing potentially
    // multi-MiB write arguments on every UI frame. Hidden until success.
    file_target: Option<String>,
    pub status: ToolStatus,
    // Preserve each distinct exposed update: arbitrary tools may emit deltas OR
    // snapshots. Do not concatenate them or invent a summary from private details.
    pub progress: Vec<Vec<String>>,
    pub output: Option<Vec<String>>,
}

impl ToolAction {
    /// Pi's built-in write/edit report an explicit target in execution args.
    /// Only a successful final result confirms the operation, never a model
    /// tool-call delta, progress, shell output, or opaque extension details.
    /// "write" may overwrite, so this is not a claim that the file is new.
    pub(crate) fn reported_file_path(&self) -> Option<&str> {
        (self.status == ToolStatus::Completed)
            .then_some(self.file_target.as_deref())
            .flatten()
    }

    fn file_target(name: &str, args: &Value) -> Option<String> {
        if !matches!(name, "write" | "edit") {
            return None;
        }
        let path = args.get("path")?.as_str()?;
        // Literal paths only. Do not silently misresolve Pi's @/~, URL or
        // Unicode-space normalization syntax as a different local filename.
        if path.is_empty()
            || path.len() > 4096
            || path.starts_with(['~', '@'])
            || path.contains("://")
            || path.chars().any(|c| {
                c.is_control()
                    || matches!(
                        c,
                        '\u{00a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
                    )
            })
        {
            return None;
        }
        Some(path.to_owned())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ToolStatus {
    Running,
    Completed,
    Error,
    Incomplete,
}

impl ToolStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Completed => "Completed",
            Self::Error => "Error",
            Self::Incomplete => "Incomplete (no final tool result)",
        }
    }
}

impl TranscriptEntry {
    fn size(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Tool(tool) => {
                tool.id.len()
                    + tool.name.len()
                    + tool.args.len()
                    + tool.file_target.as_ref().map_or(0, String::len)
                    + tool
                        .progress
                        .iter()
                        .flatten()
                        .map(String::len)
                        .sum::<usize>()
                    + tool.output.iter().flatten().map(String::len).sum::<usize>()
            }
        }
    }
}

fn update_turn_text(
    result: &mut TurnResult,
    active: &mut Option<usize>,
    text: String,
    progress: &mut impl FnMut(&[TranscriptEntry]),
) -> Result<(), TurnError> {
    // Empty/error completions must not erase already visible partial output.
    if text.is_empty() {
        return Ok(());
    }
    let entry = TranscriptEntry::Text(text);
    if active.is_some_and(|index| result.messages[index] == entry) {
        return Ok(());
    }
    let index = active.unwrap_or(result.messages.len());
    result.replace_entry(index, entry)?;
    *active = Some(index);
    progress(&result.messages);
    Ok(())
}

pub(crate) struct TurnResult {
    pub messages: Vec<TranscriptEntry>,
    pub error: Option<TurnError>,
    pub accepted: bool,
    pub usable: bool,
    /// True when a requested stop was confirmed: an accepted `abort` response
    /// plus a new `agent_settled` with `aborted: true` (SPI-024 C3.4).
    pub stopped: bool,
}

impl TurnResult {
    fn replace_entry(&mut self, index: usize, entry: TranscriptEntry) -> Result<(), TurnError> {
        let size = self
            .messages
            .iter()
            .map(TranscriptEntry::size)
            .sum::<usize>()
            - self.messages.get(index).map_or(0, TranscriptEntry::size)
            + entry.size();
        // Fail explicitly instead of silently truncating user-visible content.
        if size > MAX_TRANSCRIPT_TURN || index >= 4096 {
            return Err(TurnError::TranscriptLimit);
        }
        if index == self.messages.len() {
            self.messages.push(entry);
        } else {
            self.messages[index] = entry;
        }
        Ok(())
    }

    fn finish_incomplete_tools(&mut self) {
        for entry in &mut self.messages {
            if let TranscriptEntry::Tool(tool) = entry
                && tool.status == ToolStatus::Running
            {
                tool.status = ToolStatus::Incomplete;
            }
        }
    }

    fn update_tool(
        &mut self,
        record: &Value,
        tools: &mut HashMap<String, usize>,
    ) -> Result<(), TurnError> {
        let id = record
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(TurnError::Failed)?;
        let name = record
            .get("toolName")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(TurnError::Failed)?;
        if record["type"] == "tool_execution_start" {
            // Some providers reuse a call ID in a later assistant message.
            // Only overlapping lifecycles are ambiguous; never replace the
            // already completed transcript entry when a new execution starts.
            if tools.get(id).is_some_and(|index| matches!(&self.messages[*index], TranscriptEntry::Tool(tool) if tool.status == ToolStatus::Running)) {
                return Err(TurnError::Failed);
            }
            // Pi emits start before tool-specific validation; use its complete
            // reported args, not model deltas. Validation failures arrive as errors.
            let args = record.get("args").ok_or(TurnError::Failed)?;
            let index = self.messages.len();
            self.replace_entry(
                index,
                TranscriptEntry::Tool(ToolAction {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    args: serde_json::to_string_pretty(args).map_err(|_| TurnError::Failed)?,
                    file_target: ToolAction::file_target(name, args),
                    status: ToolStatus::Running,
                    progress: Vec::new(),
                    output: None,
                }),
            )?;
            tools.insert(id.to_owned(), index);
            return Ok(());
        }
        let index = *tools.get(id).ok_or(TurnError::Failed)?;
        let TranscriptEntry::Tool(previous) = &self.messages[index] else {
            return Err(TurnError::Failed);
        };
        if previous.name != name || previous.status != ToolStatus::Running {
            return Err(TurnError::Failed);
        }
        let mut tool = previous.clone();
        if record["type"] == "tool_execution_update" {
            // Validate identity/arguments before applying any partial content.
            if serde_json::to_string_pretty(record.get("args").ok_or(TurnError::Failed)?)
                .map_err(|_| TurnError::Failed)?
                != tool.args
            {
                return Err(TurnError::Failed);
            }
            let content = tool_content(&record["partialResult"])?;
            if !content.is_empty() && tool.progress.last() != Some(&content) {
                if tool.progress.len() >= 4096 {
                    return Err(TurnError::TranscriptLimit);
                }
                tool.progress.push(content);
            }
        } else {
            let error = record
                .get("isError")
                .and_then(Value::as_bool)
                .ok_or(TurnError::Failed)?;
            tool.output = Some(tool_content(&record["result"])?);
            tool.status = if error {
                ToolStatus::Error
            } else {
                ToolStatus::Completed
            };
        }
        self.replace_entry(index, TranscriptEntry::Tool(tool))
    }
}

/// AgentToolResult.content is the exposed text/image channel. Details and
/// structuredContent are opaque tool metadata, not generic display summaries.
/// Images remain fully inspectable as JSON (including mimeType/data), not a
/// fabricated description. No automatic file reads or remote image loads.
fn tool_content(result: &Value) -> Result<Vec<String>, TurnError> {
    let object = result.as_object().ok_or(TurnError::Failed)?;
    let Some(content) = object.get("content") else {
        return Ok(Vec::new());
    }; // untyped JS tools
    if content.is_null() {
        return Ok(Vec::new()); // Pi normalizes null/absent untyped tool content to []
    }
    let blocks = content.as_array().ok_or(TurnError::Failed)?;
    if blocks.len() > 4096 {
        return Err(TurnError::TranscriptLimit);
    }
    blocks
        .iter()
        .map(|block| match block.get("type").and_then(Value::as_str) {
            Some("text") => block
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or(TurnError::Failed),
            Some("image")
                if block.get("data").is_some_and(Value::is_string)
                    && block.get("mimeType").is_some_and(Value::is_string) =>
            {
                serde_json::to_string_pretty(block).map_err(|_| TurnError::Failed)
            }
            _ => Err(TurnError::Failed),
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(crate) enum TurnError {
    WorkingFolderChanged,
    Rejected,
    Provider,
    Failed,
    TimedOut,
    TranscriptLimit,
}

impl TurnError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::WorkingFolderChanged => {
                "The working folder moved or changed. No prompt was sent. Open New Chat in an existing project folder to retry; your unsent prompt and newer draft edits are retained."
            }
            Self::Rejected => {
                "Pi did not accept the prompt. Review configuration or commands in Pi, then retry. The unsent prompt is retained below; newer draft edits are unchanged."
            }
            Self::Provider => {
                "Pi could not complete the response. Check provider credentials, limits, and configuration in Pi, then retry Send. New draft edits are unchanged."
            }
            Self::Failed => {
                "Pi stopped or returned an invalid response. This chat's connection is closed; open New Chat to retry. New draft edits are unchanged."
            }
            Self::TranscriptLimit => {
                "Pi transcript exceeded the in-memory safety limit (4 MiB record, 8 MiB turn, or 4096 entries/updates/blocks). Earlier content is retained without truncation; this connection is closed. Inspect the remaining output in Pi. New draft edits are unchanged."
            }
            Self::TimedOut => {
                "Pi response timed out after five minutes. This chat's connection is closed; open New Chat to retry. New draft edits are unchanged."
            }
        }
    }
}

fn readiness_error(error: TurnError) -> Readiness {
    if matches!(error, TurnError::TimedOut) {
        Readiness::TimedOut
    } else {
        Readiness::CheckFailed
    }
}

/// Only non-secret identity fields cross into composer state. Pi owns the
/// catalog and level vocabulary; the IDE neither ranks nor invents options.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PiModel {
    pub(crate) provider: String,
    pub(crate) id: String,
}

impl PiModel {
    fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            provider: value
                .get("provider")?
                .as_str()
                .filter(|s| !s.is_empty())?
                .to_owned(),
            id: value
                .get("id")?
                .as_str()
                .filter(|s| !s.is_empty())?
                .to_owned(),
        })
    }

    pub(crate) fn label(&self) -> String {
        format!("{}/{}", self.provider, self.id)
    }
}

/// Readiness and choices are independent: a failed selection must not hide
/// the validated alternatives, including on the very first Send.
pub(crate) struct PreparationFailure {
    pub(crate) session: Option<Box<PiSession>>,
    pub(crate) selections: Option<PiSelections>,
    pub(crate) error: Readiness,
}

impl PreparationFailure {
    fn without_catalog(error: Readiness) -> Box<Self> {
        Box::new(Self {
            session: None,
            selections: None,
            error,
        })
    }
}

#[derive(Clone)]
pub(crate) struct PiSelections {
    pub(crate) model: Option<PiModel>,
    pub(crate) thinking: Option<String>,
    pub(crate) models: Vec<PiModel>,
    pub(crate) virtual_models: Vec<PiModel>,
    pub(crate) levels: Vec<String>,
}

impl PiSelections {
    pub(crate) fn model_available(&self) -> bool {
        self.model
            .as_ref()
            .is_some_and(|model| self.models.contains(model))
    }

    pub(crate) fn thinking_available(&self) -> bool {
        self.thinking
            .as_ref()
            .is_some_and(|level| self.levels.contains(level))
    }

    pub(crate) fn available(&self) -> bool {
        self.model_available() && self.thinking_available()
    }
}

#[cfg(unix)]
pub(crate) fn set_nonblocking(stdout: &impl std::os::fd::AsRawFd) -> std::io::Result<()> {
    let fd = stdout.as_raw_fd();
    // SAFETY: the borrowed pipe owns a live descriptor throughout both fcntl calls.
    // F_GETFL takes no extra argument; F_SETFL takes only the integer flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn set_nonblocking<T>(_: &T) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Pi readiness requires Unix pipes",
    ))
}

/// RAII ownership of one active IDE turn (readiness through agent_settled,
/// or until a failed child's termination/reap). Idle RPC sessions own no claim.
/// Runtime-only: no stale on-disk markers survive app termination.
pub(crate) struct PiRun {
    checks: PiChecks,
    cwd: PathBuf,
    id: u64,
}

impl Drop for PiRun {
    fn drop(&mut self) {
        self.checks.release_run(self.id);
    }
}

/// One active run's shared stop request (SPI-024). The UI raises the request
/// counter (Stop/Esc); the run loop writes the `abort`, observes the
/// validated confirmation — an accepted abort response plus a new
/// `agent_settled` with `aborted: true` — and reports the outcome. A failed
/// attempt (`success: false` or an expired confirmation window) leaves the
/// run visible and retryable. Pipe failure ends the connection unconfirmed.
#[derive(Clone, Default)]
pub(crate) struct StopControl(Arc<StopShared>);

#[derive(Default)]
struct StopShared {
    /// Stop/retry requests raised by the UI.
    requests: AtomicU64,
    /// The last request the run loop wrote an `abort` for.
    attempts: AtomicU64,
    /// Pi accepted an abort issued for this run (`success: true`). Retain
    /// acceptance across retries so a late settlement still confirms it.
    abort_ok: AtomicBool,
    /// When the current attempt was written; bounds the confirmation wait.
    awaiting_since: Mutex<Option<Instant>>,
    failed: AtomicBool,
}

/// User-visible outcome of the current stop attempt.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StopOutcome {
    /// Requested or in flight; no failure declared yet.
    Waiting,
    /// The last attempt could not be confirmed; the run stays visible and
    /// Stop/Esc may retry.
    Failed,
}

/// A confirmation that never arrives fails the attempt instead of holding
/// Stopping for the full turn deadline; a late confirmation still confirms.
const STOP_CONFIRM_WINDOW: Duration = Duration::from_secs(60);

impl StopControl {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Request a stop (or retry); the run loop writes the next `abort`.
    pub(crate) fn request(&self) {
        self.0.failed.store(false, Ordering::SeqCst);
        self.0.requests.fetch_add(1, Ordering::SeqCst);
    }

    /// The outcome the running chat renders while stopping.
    pub(crate) fn outcome(&self) -> StopOutcome {
        if self.0.failed.load(Ordering::SeqCst) {
            StopOutcome::Failed
        } else {
            StopOutcome::Waiting
        }
    }

    fn requests(&self) -> u64 {
        self.0.requests.load(Ordering::SeqCst)
    }

    fn pending_request(&self) -> bool {
        self.requests() > self.0.attempts.load(Ordering::SeqCst)
    }

    fn begin_attempt(&self, request: u64) {
        self.0.attempts.store(request, Ordering::SeqCst);
        self.0.failed.store(false, Ordering::SeqCst);
        *self.0.awaiting_since.lock().unwrap() = Some(Instant::now());
    }

    fn abort_accepted(&self) {
        self.0.abort_ok.store(true, Ordering::SeqCst);
    }

    fn fail(&self) {
        self.0.failed.store(true, Ordering::SeqCst);
    }

    /// True when an aborted settlement can confirm this run's stop: an abort
    /// was written and Pi accepted it.
    fn accept_abort_settle(&self) -> bool {
        self.0.attempts.load(Ordering::SeqCst) > 0 && self.0.abort_ok.load(Ordering::SeqCst)
    }

    /// True while an attempt has been written, nothing has been decided, and
    /// the confirmation window has expired.
    fn expired(&self) -> bool {
        if self.0.failed.load(Ordering::SeqCst) {
            return false;
        }
        let Some(since) = *self.0.awaiting_since.lock().unwrap() else {
            return false;
        };
        since.elapsed() >= STOP_CONFIRM_WINDOW
    }
}

#[cfg(test)]
mod run_guard_tests {
    use super::*;

    #[test]
    fn spi057_slow_eof_does_not_block_foreground_status() {
        let folder = Folder::new();
        let checks = PiChecks::default();
        let mut command = Command::new("/usr/bin/python3");
        command
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi057_child.py"
            ))
            .arg(&folder.0)
            .arg("slow")
            .stdin(Stdio::piped());
        let (process, stdin, _) = checks.spawn(&mut command, &folder.0, true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !folder.0.join("started").exists() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let cleanup = std::thread::spawn(move || {
            drop(stdin);
            drop(process);
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !folder.0.join("eof").exists() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let started = Instant::now();
        assert!(!checks.is_closed());
        let elapsed = started.elapsed();
        std::fs::write(folder.0.join("release"), "").unwrap();
        cleanup.join().unwrap();
        checks.shutdown();
        assert!(
            elapsed < Duration::from_millis(200),
            "foreground status blocked for {elapsed:?}"
        );
    }

    #[test]
    fn spi057_unrelated_chat_streams_while_slow_child_is_reaping() {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new();
        let slow = folder.0.join("slow");
        std::fs::create_dir(&slow).unwrap();
        let bin = folder.0.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let pi = bin.join("pi");
        std::fs::write(&pi, include_str!("../tests/support/spi057_stream.py")).unwrap();
        std::fs::set_permissions(&pi, std::fs::Permissions::from_mode(0o755)).unwrap();
        let checks = PiChecks::default();
        let launch = PiLaunch::isolated(vec![
            ("PATH".into(), bin.into_os_string()),
            ("HOME".into(), folder.0.clone().into_os_string()),
        ]);
        let cwd = folder.0.canonicalize().unwrap();
        let run = checks.claim_run(&cwd, false).ok().unwrap().unwrap();
        let mut session = launch
            .open(&cwd, &checks, true)
            .unwrap_or_else(|_| panic!("open fixture"));
        let mut command = Command::new("/usr/bin/python3");
        command
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi057_child.py"
            ))
            .arg(&slow)
            .arg("slow")
            .stdin(Stdio::piped());
        let (process, stdin, _) = checks.spawn(&mut command, &slow, true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !slow.join("started").exists() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        drop(stdin);
        while !slow.join("eof").exists() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        drop(process);
        let (updates, receiver) = std::sync::mpsc::channel();
        let streaming = std::thread::spawn(move || {
            let result = session.run("local fixture only", &run, None, |entries| {
                updates.send(entries.to_vec()).unwrap();
            });
            session.close();
            result
        });
        // Same status access used in foreground update closures, interleaved
        // with actual production transport snapshots from the unrelated chat.
        let mut observed = Vec::new();
        loop {
            match receiver.recv_timeout(Duration::from_millis(500)) {
                Ok(entries) => {
                    let start = Instant::now();
                    assert!(!checks.is_closed());
                    assert!(start.elapsed() < Duration::from_millis(200));
                    observed = entries;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    checks.shutdown();
                    let _ = streaming.join();
                    panic!("unrelated stream stalled during slow-child cleanup");
                }
            }
        }
        let result = streaming.join().unwrap();
        assert!(result.accepted && result.usable && result.error.is_none());
        assert!(observed.iter().any(|entry| matches!(entry,
            TranscriptEntry::Text(text) if text == "unrelated chat streams")));
        std::fs::write(slow.join("release"), "").unwrap();
        checks.wait_for_cleanup();
        checks.shutdown();
    }

    #[test]
    fn concurrent_pi_launches_all_prepare_the_bundled_tree_extension() {
        let barrier = std::sync::Barrier::new(16);
        let failures = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..16)
                .map(|_| {
                    let barrier = &barrier;
                    scope.spawn(move || {
                        let mut failures = 0;
                        for _ in 0..20 {
                            barrier.wait();
                            match tree_extension_path() {
                                Some(path) => {
                                    if std::fs::read_to_string(path).ok().as_deref()
                                        != Some(TREE_EXTENSION)
                                    {
                                        failures += 1;
                                    }
                                }
                                None => failures += 1,
                            }
                        }
                        failures
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .sum::<usize>()
        });
        assert_eq!(
            failures, 0,
            "every concurrent launch needs the navigation extension"
        );
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "spi019-guard-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn spi019_simultaneous_alias_claims_admit_only_one_without_continue() {
        let folder = Folder::new();
        let alias = folder.0.join("alias");
        std::os::unix::fs::symlink(&folder.0, &alias).unwrap();
        let checks = PiChecks::default();
        let barrier = std::sync::Barrier::new(8);
        let claims = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|index| {
                    let path = if index % 2 == 0 { &alias } else { &folder.0 };
                    let checks = &checks;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        barrier.wait();
                        // Return (and retain) the lease until every contender
                        // has finished, rather than releasing it in the thread.
                        checks.claim_run(path, false).ok().unwrap()
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(claims.iter().filter(|claim| claim.is_some()).count(), 1);
        drop(claims);
        assert!(checks.claim_run(&alias, false).ok().unwrap().is_some());
    }

    #[test]
    fn spi019_continue_owns_an_independent_lease_and_worktrees_do_not_conflict() {
        let folder = Folder::new();
        let isolated = folder.0.join("worktree");
        std::fs::create_dir(&isolated).unwrap();
        let checks = PiChecks::default();
        let first = checks.claim_run(&folder.0, false).ok().unwrap().unwrap();
        assert!(checks.claim_run(&folder.0, false).ok().unwrap().is_none());
        let continued = checks.claim_run(&folder.0, true).ok().unwrap().unwrap();
        let separate = checks.claim_run(&isolated, false).ok().unwrap().unwrap();
        drop(first);
        assert!(checks.claim_run(&folder.0, false).ok().unwrap().is_none());
        assert!(checks.claim_run(&isolated, false).ok().unwrap().is_none());
        drop(continued);
        assert!(checks.claim_run(&folder.0, false).ok().unwrap().is_some());
        drop(separate);
        assert!(checks.claim_run(&isolated, false).ok().unwrap().is_some());
    }

    #[test]
    fn spi019_bad_paths_and_shutdown_never_admit_a_run() {
        let folder = Folder::new();
        let checks = PiChecks::default();
        assert!(checks.claim_run(Path::new("relative"), false).is_err());
        assert!(checks.claim_run(&folder.0.join("absent"), false).is_err());
        let lease = checks.claim_run(&folder.0, false).ok().unwrap().unwrap();
        checks.shutdown();
        assert!(checks.claim_run(&folder.0, true).is_err());
        drop(lease); // idempotent after window-owned children/claims are cleared
    }
}
