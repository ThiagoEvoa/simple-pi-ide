//! Production Pi RPC boundary (SPI-014/015).
//!
//! Pi owns configuration, available models, and trust. Each chat retains one
//! in-memory RPC conversation; no saved session/worktree integration yet.
//! Never inspect auth files or surface raw diagnostics as UI/log text.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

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
        let path = self.search_path()?;
        std::env::split_paths(&path)
            .map(|dir| dir.join("pi"))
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

    pub(crate) fn start(&self, run: &PiRun) -> Result<PiSession, Readiness> {
        let cwd = &run.cwd;
        let checks = &run.checks;
        // All launch pathways require an atomic effective-cwd claim first.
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
            .args(["--mode", "rpc", "--no-session"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Raw startup diagnostics may include secrets. Do not retain them.
            .stderr(Stdio::null());
        self.configure_command(&mut command);
        // Spawn and register under the same lock as shutdown. Once closing
        // begins, a queued background task cannot start another child.
        let mut state = checks.state();
        if state.closed {
            return Err(Readiness::CheckFailed);
        }
        let Ok(mut child) = command.spawn() else {
            return Err(Readiness::CannotLaunchPi);
        };
        let stdout = child.stdout.take().expect("piped stdout");
        let stdin = child.stdin.take().expect("piped stdin");
        let id = child.id();
        state.children.insert(id, child);
        drop(state);
        let mut session = PiSession {
            stdin,
            stdout,
            pending: Vec::new(),
            next_request: 0,
            cwd: cwd.to_path_buf(),
            directory,
            process: PiProcess {
                checks: checks.clone(),
                id,
            },
        };
        if set_nonblocking(&session.stdout).is_err() || set_nonblocking(&session.stdin).is_err() {
            return Err(Readiness::CheckFailed);
        }
        match session.check() {
            Readiness::Ready => Ok(session),
            error => Err(error),
        }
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
    Ready,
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
            Self::Ready => "Pi configuration is available.",
        }
    }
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
}

const MAX_RECORD: usize = 4 * 1024 * 1024;
const MAX_TRANSCRIPT_TURN: usize = 8 * 1024 * 1024;

impl PiSession {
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
        let mut buffer = [0; 8192];
        loop {
            self.check_deadline(deadline)?;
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

    fn check(&mut self) -> Readiness {
        let deadline = Instant::now() + Duration::from_secs(15);
        for (id, command) in [
            ("ide-state", "get_state"),
            ("ide-models", "get_available_models"),
        ] {
            if self
                .write(json!({"id":id,"type":command}), deadline)
                .is_err()
            {
                return Readiness::CheckFailed;
            }
        }
        let mut model = None;
        let mut models = None;
        let mut has_state = false;
        loop {
            let record = match self.read(deadline) {
                Ok(record) => record,
                Err(TurnError::TimedOut) => return Readiness::TimedOut,
                Err(_) => return Readiness::CheckFailed,
            };
            if record.get("type").and_then(Value::as_str) != Some("response") {
                continue;
            }
            let id = record.get("id").and_then(Value::as_str);
            let expected = match id {
                Some("ide-state") => "get_state",
                Some("ide-models") => "get_available_models",
                _ => continue,
            };
            if record.get("command").and_then(Value::as_str) != Some(expected)
                || record.get("success").and_then(Value::as_bool) != Some(true)
            {
                return Readiness::CheckFailed;
            }
            if id == Some("ide-state") {
                let Some(data) = record.get("data").filter(|data| data.is_object()) else {
                    return Readiness::CheckFailed;
                };
                has_state = true;
                model = data.get("model").cloned();
            } else {
                let Some(available) = record.pointer("/data/models").and_then(Value::as_array)
                else {
                    return Readiness::CheckFailed;
                };
                models = Some(available.clone());
            }
            if has_state && let Some(models) = &models {
                let selected = model.as_ref().and_then(model_identity);
                return if selected.is_some() && models.iter().any(|m| model_identity(m) == selected)
                {
                    Readiness::Ready
                } else {
                    Readiness::ProviderUnavailable
                };
            }
        }
    }

    pub(crate) fn run(
        &mut self,
        prompt: &str,
        run: &PiRun,
        mut progress: impl FnMut(&[TranscriptEntry]),
    ) -> TurnResult {
        let mut result = TurnResult {
            messages: Vec::new(),
            error: None,
            accepted: false,
            usable: true,
        };
        // Retained conversations must use the same guard as first launches.
        // Future resume/fork/clone callers cannot run without a cwd claim.
        let guarded = self.cwd == run.cwd && Arc::ptr_eq(&self.process.checks.0, &run.checks.0);
        if let Err(error) = if guarded {
            self.run_inner(prompt, &mut result, &mut progress)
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
        let mut last_message_failed = false;
        let mut active_message = None;
        let mut streaming = None;
        let mut tools = HashMap::new();
        loop {
            let record = self.read(deadline)?;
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
                    settled = true;
                    if record.get("aborted").and_then(Value::as_bool) == Some(true) {
                        return Err(TurnError::Provider);
                    }
                }
                Some("tool_execution_start" | "tool_execution_update" | "tool_execution_end") => {
                    result.update_tool(&record, &mut tools)?;
                    progress(&result.messages);
                }
                _ => {} // agent_end does not settle the turn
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
    pub status: ToolStatus,
    // Preserve each distinct exposed update: arbitrary tools may emit deltas OR
    // snapshots. Do not concatenate them or invent a summary from private details.
    pub progress: Vec<Vec<String>>,
    pub output: Option<Vec<String>>,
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

fn model_identity(model: &Value) -> Option<(&str, &str)> {
    Some((model.get("provider")?.as_str()?, model.get("id")?.as_str()?))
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

/// Window-owned Pi children. The lock protects spawn/registration and
/// the complete terminate/wait operation, not RPC I/O. Shutdown thus also waits
/// for any normal cleanup already in progress, without a PID-only kill race.
#[derive(Clone, Default)]
pub(crate) struct PiChecks(Arc<Mutex<CheckState>>);

#[derive(Default)]
struct CheckState {
    closed: bool,
    children: HashMap<u32, Child>,
    // Pending readiness counts as active, before any child can be spawned.
    runs: HashMap<u64, PathBuf>,
    next_run: u64,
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
        self.checks.state().runs.remove(&self.id);
    }
}

impl PiChecks {
    fn state(&self) -> MutexGuard<'_, CheckState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Check and reserve atomically, on the background executor. `None`
    /// requires visible Continue/Cancel; only explicit Continue may override.
    /// Use the effective directory, never a project/repository or isolation flag:
    /// resumed/forked/cloned chats can share even an isolated source worktree.
    pub(crate) fn claim_run(
        &self,
        cwd: &Path,
        allow_concurrent: bool,
    ) -> Result<Option<PiRun>, Readiness> {
        if !cwd.is_absolute() {
            return Err(Readiness::WorkingFolderUnavailable);
        }
        let cwd = cwd
            .canonicalize()
            .ok()
            .filter(|path| path.is_dir())
            .ok_or(Readiness::WorkingFolderUnavailable)?;
        let mut state = self.state();
        if state.closed {
            return Err(Readiness::CheckFailed);
        }
        if !allow_concurrent && state.runs.values().any(|active| active == &cwd) {
            return Ok(None);
        }
        let id = state.next_run;
        state.next_run += 1;
        state.runs.insert(id, cwd.clone());
        Ok(Some(PiRun {
            checks: self.clone(),
            cwd,
            id,
        }))
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.state().closed
    }

    pub(crate) fn shutdown(&self) {
        let mut state = self.state();
        state.closed = true;
        for (_, mut child) in state.children.drain() {
            // Normal close must finish ownership before the platform exits.
            // Kill only our Child handles; never signal a process name/group.
            let _ = child.kill();
            let _ = child.wait();
        }
        state.runs.clear();
    }
}

struct PiProcess {
    checks: PiChecks,
    id: u32,
}

impl Drop for PiProcess {
    fn drop(&mut self) {
        let mut state = self.checks.state();
        let Some(mut child) = state.children.remove(&self.id) else {
            return; // Window shutdown already killed and waited for this child.
        };
        // stdin is dropped by the caller before this guard. Allow Pi's normal
        // EOF shutdown, then forcibly end a stalled startup/check. Keep the
        // lock until wait completes so window shutdown cannot outrun cleanup.
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod run_guard_tests {
    use super::*;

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
