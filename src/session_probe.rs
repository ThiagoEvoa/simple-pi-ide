//! SPI-004 development probe — verify session and settings round trips
//! against the actual installed Pi (dev-only spike).
//!
//! This module exists solely to validate, on real macOS with the actual
//! installed Pi, that session state and settings (model, thinking level,
//! session name) survive restarts and are observable through the
//! externally visible surfaces the IDE would use: the RPC commands
//! (`get_state`, `get_messages`, `set_model`, `set_thinking_level`,
//! `set_session_name`, `switch_session`, `new_session`), the CLI flags
//! (`--session-dir`, `--session`, `--continue`, `--agent-dir`), and the
//! on-disk session store (flat `<session-dir>/<timestamp>_<uuid>.jsonl`
//! files with `session`/`model_change`/`thinking_level_change`/
//! `session_info` entries).
//!
//! Nothing here is wired into the production app (`src/main.rs`); it is a
//! spike, not a product feature. See issue #2 (SPI-004). The plumbing
//! patterns (discovery, JSONL process spawning, bounded waits) are reused
//! from the SPI-003 probe in [`crate::pi_probe`].

// Dev-only probe (strict-lint policy: see the [lints] table in Cargo.toml):
// probe scenarios are deliberately single long functions.
#![allow(clippy::too_many_lines)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::pi_probe;

/// Prefix of the harmless prompts sent by this probe's turns.
pub const TURN_PROMPT_PREFIX: &str = "SPI-004 TURN";
/// Session name used by the probe when naming sessions.
pub const PROBE_SESSION_NAME: &str = "SPI-004 probe session";

// ---------------------------------------------------------------------------
// Checks and scenario reports
// ---------------------------------------------------------------------------

/// One externally observable assertion with its evidence detail.
pub struct Check {
    /// Stable check name shown in the report.
    pub name: String,
    /// Whether the assertion held.
    pub passed: bool,
    /// Human-readable evidence (observed values, file names, ...).
    pub detail: String,
}

impl Check {
    fn new(name: &str, passed: bool, detail: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            passed,
            detail: detail.into(),
        }
    }
}

/// Externally observable results of one probe scenario.
pub struct ScenarioReport {
    /// Scenario name ("settings", "roundtrip", "isolation").
    pub name: String,
    /// Ordered checks with their evidence.
    pub checks: Vec<Check>,
    /// Free-form observations (raw response shapes, store layout, ...).
    pub notes: Vec<String>,
    /// True when the scenario could not be fully exercised because of the
    /// environment (no Pi models, no git repository, ...) rather than a
    /// product behaviour failure.
    pub environment_blocked: bool,
}

impl ScenarioReport {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            checks: Vec::new(),
            notes: Vec::new(),
            environment_blocked: false,
        }
    }

    /// Records a check and returns it for chaining.
    fn check(&mut self, name: &str, passed: bool, detail: impl Into<String>) -> &Self {
        self.checks.push(Check::new(name, passed, detail));
        self
    }

    /// True when every check passed and the scenario was not blocked.
    #[must_use]
    pub fn passed(&self) -> bool {
        !self.environment_blocked && self.checks.iter().all(|check| check.passed)
    }
}

// ---------------------------------------------------------------------------
// Disposable fixtures
// ---------------------------------------------------------------------------

/// Creates a disposable probe root directory under the system temp dir,
/// named `spi-004-<prefix>-<pid>-<nanos>`. Callers create their own working
/// directories and session stores beneath it.
///
/// # Errors
/// Creating the probe directory fails.
pub fn create_probe_root(prefix: &str) -> std::io::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("spi-004-{prefix}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Reads a JSONL file into one [`Value`] per non-empty line.
///
/// # Errors
/// Reading the file or parsing a non-empty JSON line fails.
pub fn read_jsonl_entries(path: &Path) -> std::io::Result<Vec<Value>> {
    let content = std::fs::read_to_string(path)?;
    let mut entries = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        entries.push(serde_json::from_str(trimmed)?);
    }
    Ok(entries)
}

/// Lists the `*.jsonl` files directly inside `dir` (flat store layout),
/// sorted by file name for deterministic reporting.
///
/// # Errors
/// Opening the directory fails; individual unreadable entries are skipped.
pub fn list_flat_session_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
        .collect();
    files.sort();
    Ok(files)
}

/// True when `name` matches the observed flat session file naming scheme
/// `<timestamp>_<uuid>.jsonl` (a `<uuid>.jsonl` suffix after any prefix).
#[must_use]
pub fn looks_like_session_file_name(name: &str) -> bool {
    let stem = name.strip_suffix(".jsonl").unwrap_or(name);
    let Some((_, tail)) = stem.split_once('_') else {
        return false;
    };
    tail.len() == 36 && tail.chars().filter(|c| *c == '-').count() == 4
}

/// Builds the harmless prompt for turn `n` (marker: `SPI-004 TURN <n> OK`).
#[must_use]
pub fn turn_prompt(n: u32) -> String {
    format!("Reply with exactly this line and nothing else: SPI-004 TURN {n} OK")
}

// ---------------------------------------------------------------------------
// RPC session driver
// ---------------------------------------------------------------------------

/// One RPC command to send over the probe's stdin stream.
pub struct RpcCommand {
    /// Unique command id echoed back on the response.
    pub id: String,
    /// RPC command type (e.g. `get_state`, `set_model`).
    pub kind: &'static str,
    /// Optional command fields merged into the request object (e.g.
    /// `{"provider": "...", "modelId": "..."}`).
    pub fields: Option<Value>,
}

impl RpcCommand {
    /// A command with no extra fields.
    #[must_use]
    pub fn new(id: &str, kind: &'static str) -> Self {
        Self {
            id: id.to_string(),
            kind,
            fields: None,
        }
    }

    /// A command carrying extra JSON fields.
    #[must_use]
    pub fn with_fields(id: &str, kind: &'static str, fields: Value) -> Self {
        Self {
            id: id.to_string(),
            kind,
            fields: Some(fields),
        }
    }
}

/// A spawned RPC-mode Pi process driven command-by-command with bounded waits.
///
/// Each [`RpcSession::send`] call writes one command, then reads records until
/// the matching response arrives (and, for `prompt`, until `agent_settled`).
/// All waits are bounded by the per-command timeout.
pub struct RpcSession {
    process: pi_probe::JsonlProcess,
    command_timeout: Duration,
    /// Actionable error notes captured while sending (failed responses,
    /// assistant errors, retries). Never contains credentials.
    pub error_notes: Vec<String>,
    /// True once an `agent_settled` record has been observed.
    pub settled: bool,
}

impl RpcSession {
    /// Spawns `pi` in RPC mode inside `cwd` with the given launch arguments
    /// (e.g. `--mode rpc --no-tools --session-dir <dir>`; `--mode rpc` is
    /// added automatically when absent).
    ///
    /// # Errors
    /// Starting the Pi process or setting up its pipes fails.
    pub fn spawn(
        pi_bin: &Path,
        cwd: &Path,
        launch_args: &[String],
        command_timeout: Duration,
    ) -> std::io::Result<Self> {
        let mut args: Vec<String> = vec!["--mode".into(), "rpc".into()];
        for arg in launch_args {
            if arg != "--mode" {
                args.push(arg.clone());
            }
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let process = pi_probe::spawn_jsonl(pi_bin, cwd, &arg_refs, false)?;
        Ok(Self {
            process,
            command_timeout,
            error_notes: Vec::new(),
            settled: false,
        })
    }

    /// Sends one command and returns its response [`Value`] (with `success`,
    /// `data`, and on failure `error`). For `prompt` commands, keeps reading
    /// until `agent_settled` (bounded) before returning.
    ///
    /// # Errors
    /// Writing to stdin fails, the pipe is closed, or the response/settlement wait fails.
    pub fn send(&mut self, cmd: &RpcCommand) -> std::io::Result<Value> {
        let mut request = json!({"id": cmd.id, "type": cmd.kind});
        if let Some(Value::Object(fields)) = &cmd.fields
            && let Some(target) = request.as_object_mut()
        {
            for (key, value) in fields {
                target.insert(key.clone(), value.clone());
            }
        }
        if let Some(stdin) = self.process.child.stdin.as_mut() {
            writeln!(stdin, "{request}")?;
            stdin.flush()?;
        } else {
            return Err(std::io::Error::other("pi stdin is no longer open"));
        }

        let response = self.read_until_response(&cmd.id)?;
        if cmd.kind == "prompt" {
            self.read_until_settled()?;
        }
        Ok(response)
    }

    /// Reads records until the response for `id` arrives (bounded). Captures
    /// error notes from failed responses and assistant error records seen
    /// along the way.
    fn read_until_response(&mut self, id: &str) -> std::io::Result<Value> {
        let deadline = Instant::now() + self.command_timeout;
        loop {
            let line = self.recv_line(deadline)?;
            let value: Value = match serde_json::from_str(&line) {
                Ok(value) => value,
                Err(_) => {
                    self.error_notes.push(format!("unparseable record: {line}"));
                    continue;
                }
            };
            match value.get("type").and_then(Value::as_str) {
                Some("response") if value.get("id").and_then(Value::as_str) == Some(id) => {
                    if value.get("success") == Some(&Value::Bool(false)) {
                        self.error_notes.push(format!(
                            "command {} rejected: {}",
                            id,
                            value
                                .get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("<no error>")
                        ));
                    }
                    return Ok(value);
                }
                Some("message_update") => {
                    let nested = value
                        .get("assistantMessageEvent")
                        .and_then(|update| update.get("type"))
                        .and_then(Value::as_str)
                        .unwrap_or("<missing>");
                    if nested == "error" {
                        self.error_notes.push(format!(
                            "assistant message_update error: {}",
                            value
                                .get("assistantMessageEvent")
                                .and_then(|update| update.get("error"))
                                .and_then(Value::as_str)
                                .unwrap_or("<none>")
                        ));
                    }
                }
                Some("message_end") => {
                    if let Some(message) = value.get("message")
                        && message.get("stopReason").and_then(Value::as_str) == Some("error")
                    {
                        let fallback = pi_probe::message_text(message);
                        let detail = message
                            .get("errorMessage")
                            .and_then(Value::as_str)
                            .map(String::from)
                            .or(fallback)
                            .unwrap_or_else(|| "<no error detail>".to_string());
                        self.error_notes
                            .push(format!("assistant message ended with error: {detail}"));
                    }
                }
                Some("auto_retry_start") => {
                    if let Some(error) = value.get("errorMessage").and_then(Value::as_str) {
                        self.error_notes
                            .push(format!("auto retry after error: {error}"));
                    }
                }
                Some("auto_retry_end") => {
                    if value.get("success") == Some(&Value::Bool(false)) {
                        self.error_notes.push(format!(
                            "auto retry exhausted: {}",
                            value
                                .get("finalError")
                                .and_then(Value::as_str)
                                .unwrap_or("<no final error>")
                        ));
                    }
                }
                _ => {}
            }
        }
    }

    /// After a prompt response, reads until `agent_settled` (bounded).
    fn read_until_settled(&mut self) -> std::io::Result<()> {
        let deadline = Instant::now() + self.command_timeout;
        loop {
            let line = self.recv_line(deadline)?;
            let value: Value = match serde_json::from_str(&line) {
                Ok(value) => value,
                Err(_) => continue,
            };
            if value.get("type").and_then(Value::as_str) == Some("agent_settled") {
                self.settled = true;
                return Ok(());
            }
        }
    }

    /// Reads one stdout line, respecting the deadline. Returns an IO error
    /// (and records a note) when the deadline expires first.
    fn recv_line(&mut self, deadline: Instant) -> std::io::Result<String> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.error_notes
                .push("bounded wait expired while reading pi stdout".into());
            return Err(std::io::Error::other("timeout waiting for pi stdout"));
        }
        match self.process.stdout_lines.recv_timeout(remaining) {
            Ok(line) => Ok(line),
            Err(_) => {
                self.error_notes
                    .push("bounded wait expired while reading pi stdout".into());
                Err(std::io::Error::other("timeout waiting for pi stdout"))
            }
        }
    }

    /// Orderly shutdown: closes stdin (requests Pi's orderly shutdown per
    /// docs/rpc.md), waits up to 30s for exit, then collects a bounded
    /// stderr tail.
    ///
    /// # Errors
    /// Waiting for or terminating the Pi child process fails.
    pub fn shutdown(mut self) -> std::io::Result<ShutdownOutcome> {
        drop(self.process.child.stdin.take());
        let status =
            pi_probe::wait_child_with_timeout(&mut self.process.child, Duration::from_secs(30))?;
        let mut stderr_tail = Vec::new();
        while let Ok(line) = self.process.stderr_lines.try_recv() {
            stderr_tail.push(line);
            if stderr_tail.len() >= 20 {
                break;
            }
        }
        Ok(ShutdownOutcome {
            exit_code: status.code(),
            stderr_tail,
            error_notes: self.error_notes,
        })
    }
}

/// Externally observable result of shutting an [`RpcSession`] down.
pub struct ShutdownOutcome {
    /// Exit code of the `pi` process after stdin close, if observed.
    pub exit_code: Option<i32>,
    /// Tail of stderr diagnostics.
    pub stderr_tail: Vec<String>,
    /// Error notes accumulated during the run.
    pub error_notes: Vec<String>,
}

// ---------------------------------------------------------------------------
// Model / thinking-level selection from get_available_* responses
// ---------------------------------------------------------------------------

/// Extracts the candidate list from a `get_available_models` or
/// `get_available_thinking_levels` response `data` (tolerates a bare array
/// or an object wrapping the list under a well-known key).
fn candidates_from_data(data: Option<&Value>) -> Vec<Value> {
    match data {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(map)) => {
            for key in ["models", "levels", "thinkingLevels", "items"] {
                if let Some(Value::Array(items)) = map.get(key) {
                    return items.clone();
                }
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// Extracts the `data` field from an RPC response (`get_state` and friends
/// nest their observable fields under `data`).
fn response_data(response: &Value) -> Option<&Value> {
    response.get("data")
}

/// Picks a `(provider, modelId)` pair from a `get_available_models`
/// response, preferring a model different from the one in `state` when the
/// state names one. Model entries are read tolerantly (`id` or `modelId`).
pub fn pick_model(models_response: &Value, state: Option<&Value>) -> Option<(String, String)> {
    let candidates = candidates_from_data(models_response.get("data"));
    if candidates.is_empty() {
        return None;
    }
    let current = state.and_then(|state| state.get("model"));
    let current_provider = current
        .and_then(|m| m.get("provider"))
        .and_then(Value::as_str);
    let current_id = current.and_then(|m| m.get("id")).and_then(Value::as_str);

    let extract = |candidate: &Value| -> Option<(String, String)> {
        let provider = candidate.get("provider").and_then(Value::as_str)?;
        let id = candidate
            .get("id")
            .or_else(|| candidate.get("modelId"))
            .and_then(Value::as_str)?;
        Some((provider.to_string(), id.to_string()))
    };

    if let (Some(cp), Some(ci)) = (current_provider, current_id)
        && let Some(pair) = candidates
            .iter()
            .filter_map(extract)
            .find(|(provider, id)| !(provider == cp && id == ci))
    {
        return Some(pair);
    }
    candidates.iter().filter_map(extract).next()
}

/// Picks a thinking level from a `get_available_thinking_levels` response,
/// preferring one different from `current` when the state names one.
///
/// Level entries are read tolerantly (bare strings or objects keyed by `level`,
/// `value`, `id`, or `name`).
#[must_use]
pub fn pick_thinking_level(levels_response: &Value, current: Option<&str>) -> Option<String> {
    let candidates = candidates_from_data(levels_response.get("data"));
    if candidates.is_empty() {
        return None;
    }
    let extract = |candidate: &Value| -> Option<String> {
        if let Some(level) = candidate.as_str() {
            return Some(level.to_string());
        }
        for key in ["level", "value", "id", "name"] {
            if let Some(level) = candidate.get(key).and_then(Value::as_str) {
                return Some(level.to_string());
            }
        }
        None
    };
    let levels: Vec<String> = candidates.iter().filter_map(extract).collect();
    if let Some(current) = current
        && let Some(level) = levels.iter().find(|level| level.as_str() != current)
    {
        return Some(level.clone());
    }
    levels.into_iter().next()
}

// ---------------------------------------------------------------------------
// Scenario: settings round trip
// ---------------------------------------------------------------------------

/// Runs the `settings` scenario: in one RPC session inside a disposable working
/// directory with `--session-dir`,
///
/// list the available models and thinking levels, change model + thinking level
/// + session name, then assert the changes are visible in `get_state` and in
/// the flat JSONL session entries (`model_change`, `thinking_level_change`,
/// `session_info`).
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded command wait fails.
pub fn run_settings_scenario(
    pi_bin: &Path,
    root: &Path,
    command_timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("settings");
    let work = root.join("settings-work");
    let sessions = root.join("settings-sessions");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&sessions)?;

    let launch = vec![
        "--no-tools".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
    ];
    let mut session = RpcSession::spawn(pi_bin, &work, &launch, command_timeout)?;

    let models = session.send(&RpcCommand::new("models", "get_available_models"))?;
    let levels = session.send(&RpcCommand::new("levels", "get_available_thinking_levels"))?;
    let state0_resp = session.send(&RpcCommand::new("state-0", "get_state"))?;
    let state0 = response_data(&state0_resp).cloned().unwrap_or(Value::Null);

    report.notes.push(format!(
        "get_available_models data: {}",
        truncate(&models.to_string(), 2000)
    ));
    report.notes.push(format!(
        "get_available_thinking_levels data: {}",
        truncate(&levels.to_string(), 2000)
    ));
    report.notes.push(format!(
        "initial get_state: {}",
        truncate(&state0_resp.to_string(), 2000)
    ));

    let model_count = candidates_from_data(models.get("data")).len();
    report.check(
        "models available",
        models.get("success") == Some(&Value::Bool(true)) && model_count > 0,
        format!("{model_count} model(s) offered"),
    );
    let level_count = candidates_from_data(levels.get("data")).len();
    report.check(
        "thinking levels available",
        levels.get("success") == Some(&Value::Bool(true)) && level_count > 0,
        format!("{level_count} thinking level(s) offered"),
    );

    if model_count == 0 || level_count == 0 {
        report.environment_blocked = true;
        report.notes.push(
            "environment blocked: no models or thinking levels to set; \
             settings changes cannot be exercised"
                .into(),
        );
        let outcome = session.shutdown()?;
        report.notes.push(format!(
            "shutdown exit code: {:?}, stderr tail: {:?}",
            outcome.exit_code, outcome.stderr_tail
        ));
        return Ok(report);
    }

    let chosen_model = pick_model(&models, Some(&state0));
    let Some((provider, model_id)) = chosen_model else {
        report.environment_blocked = true;
        report
            .notes
            .push("environment blocked: could not read a (provider, modelId) pair from the offered models".into());
        let outcome = session.shutdown()?;
        report
            .notes
            .push(format!("shutdown exit code: {:?}", outcome.exit_code));
        return Ok(report);
    };
    let current_level = state0.get("thinkingLevel").and_then(Value::as_str);
    let Some(level) = pick_thinking_level(&levels, current_level) else {
        report.environment_blocked = true;
        report.notes.push(
            "environment blocked: could not read a thinking level from the offered levels".into(),
        );
        let outcome = session.shutdown()?;
        report
            .notes
            .push(format!("shutdown exit code: {:?}", outcome.exit_code));
        return Ok(report);
    };
    let name = format!("{PROBE_SESSION_NAME} (settings)");

    // Run one harmless turn on the default model first: observed Pi only
    // writes the session JSONL once the session gains content, so the
    // on-disk entry checks below require a recorded turn.
    let turn = session.send(&RpcCommand::with_fields(
        "prompt-turn",
        "prompt",
        json!({"message": turn_prompt(1)}),
    ))?;
    report.check(
        "probe turn recorded before settings changes",
        turn.get("success") == Some(&Value::Bool(true)) && session.settled,
        format!("prompt success = {:?}", turn.get("success")),
    );

    let set_model = session.send(&RpcCommand::with_fields(
        "set-model",
        "set_model",
        json!({"provider": provider, "modelId": model_id}),
    ))?;
    report.check(
        "set_model accepted",
        set_model.get("success") == Some(&Value::Bool(true)),
        format!(
            "set_model({provider}, {model_id}) -> {:?}",
            set_model.get("success")
        ),
    );

    let set_level = session.send(&RpcCommand::with_fields(
        "set-level",
        "set_thinking_level",
        json!({"level": level}),
    ))?;
    report.check(
        "set_thinking_level accepted",
        set_level.get("success") == Some(&Value::Bool(true)),
        format!(
            "set_thinking_level({level}) -> {:?}",
            set_level.get("success")
        ),
    );

    let set_name = session.send(&RpcCommand::with_fields(
        "set-name",
        "set_session_name",
        json!({"name": name}),
    ))?;
    report.check(
        "set_session_name accepted",
        set_name.get("success") == Some(&Value::Bool(true)),
        format!(
            "set_session_name({name:?}) -> {:?}",
            set_name.get("success")
        ),
    );

    let state1_resp = session.send(&RpcCommand::new("state-1", "get_state"))?;
    let state1 = response_data(&state1_resp).cloned().unwrap_or(Value::Null);
    report.notes.push(format!(
        "final get_state: {}",
        truncate(&state1_resp.to_string(), 2000)
    ));

    let observed_model = state1.get("model");
    let observed_provider = observed_model
        .and_then(|m| m.get("provider"))
        .and_then(Value::as_str);
    let observed_id = observed_model
        .and_then(|m| m.get("id"))
        .and_then(Value::as_str);
    report.check(
        "get_state reflects set model",
        observed_provider == Some(provider.as_str()) && observed_id == Some(model_id.as_str()),
        format!("get_state model = {observed_provider:?} {observed_id:?} (set {provider:?} {model_id:?})"),
    );

    let observed_level = state1.get("thinkingLevel").and_then(Value::as_str);
    report.check(
        "get_state reflects set thinking level",
        observed_level == Some(level.as_str()),
        format!("get_state thinkingLevel = {observed_level:?} (set {level:?})"),
    );

    let observed_name = state1.get("sessionName").and_then(Value::as_str);
    report.check(
        "get_state reflects set session name",
        observed_name == Some(name.as_str()),
        format!("get_state sessionName = {observed_name:?} (set {name:?})"),
    );

    let outcome = session.shutdown()?;
    report.notes.push(format!(
        "shutdown exit code: {:?}, stderr tail: {:?}",
        outcome.exit_code, outcome.stderr_tail
    ));

    // On-disk evidence: flat session file in --session-dir with the change
    // entries.
    let files = list_flat_session_files(&sessions)?;
    let file_names: Vec<String> = files
        .iter()
        .filter_map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
        })
        .collect();
    let naming_ok = files.len() == 1
        && file_names
            .first()
            .is_some_and(|name| looks_like_session_file_name(name));
    report.check(
        "flat session file stored in --session-dir",
        naming_ok,
        format!("{} session file(s): {file_names:?}", files.len()),
    );
    if files.len() == 1 {
        let entries = read_jsonl_entries(&files[0])?;
        let types: Vec<String> = entries
            .iter()
            .filter_map(|entry| entry.get("type").and_then(Value::as_str))
            .map(String::from)
            .collect();
        report.notes.push(format!("jsonl entry types: {types:?}"));
        // The session may hold an initial model_change for the default
        // model; the set value is the latest matching entry.
        let model_change = entries
            .iter()
            .rev()
            .find(|entry| entry.get("type").and_then(Value::as_str) == Some("model_change"));
        report.check(
            "jsonl records model_change",
            model_change.is_some_and(|entry| {
                entry.get("provider").and_then(Value::as_str) == Some(provider.as_str())
                    && entry
                        .get("modelId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| id == model_id)
            }),
            format!(
                "model_change entry: {}",
                truncate(&model_change.map_or_default(Value::to_string), 300)
            ),
        );
        let level_change = entries.iter().rev().find(|entry| {
            entry.get("type").and_then(Value::as_str) == Some("thinking_level_change")
        });
        report.check(
            "jsonl records thinking_level_change",
            level_change.is_some_and(|entry| {
                entry
                    .get("thinkingLevel")
                    .and_then(Value::as_str)
                    .is_some_and(|observed| observed == level)
            }),
            format!(
                "thinking_level_change entry: {}",
                truncate(&level_change.map_or_default(Value::to_string), 300)
            ),
        );
        // Read the LAST session_info entry, consistent with the adjacent
        // model/thinking checks: a future Pi that writes a creation-time
        // session_info would otherwise make this a false FAIL.
        let session_info = entries
            .iter()
            .rev()
            .find(|entry| entry.get("type").and_then(Value::as_str) == Some("session_info"));
        report.check(
            "jsonl records session_info name",
            session_info.is_some_and(|entry| {
                entry.get("name").and_then(Value::as_str) == Some(name.as_str())
            }),
            format!(
                "session_info entry: {}",
                truncate(&session_info.map_or_default(Value::to_string), 300)
            ),
        );
    }

    Ok(report)
}

// ---------------------------------------------------------------------------
// Scenario: session/settings round trip across restarts
// ---------------------------------------------------------------------------

/// Runs the `roundtrip` scenario: create a session with model/thinking/name
/// changes and one probe turn, resume it in a second RPC process,
///
/// assert persistence via `get_state`, add a second turn, then reopen through
/// the user-facing CLI (`--mode json --continue`) and assert the same session
/// continues.
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded command wait fails.
pub fn run_roundtrip_scenario(
    pi_bin: &Path,
    root: &Path,
    command_timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("roundtrip");
    let work = root.join("roundtrip-work");
    let sessions = root.join("roundtrip-sessions");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&sessions)?;

    let launch = vec![
        "--no-tools".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
    ];

    // Run 1: create the session, change settings, send turn 1.
    let mut first = RpcSession::spawn(pi_bin, &work, &launch, command_timeout)?;
    let models = first.send(&RpcCommand::new("models", "get_available_models"))?;
    let state0_resp = first.send(&RpcCommand::new("state-0", "get_state"))?;
    let state0 = response_data(&state0_resp).cloned().unwrap_or(Value::Null);
    report.notes.push(format!(
        "run 1 initial get_state: {}",
        truncate(&state0_resp.to_string(), 2000)
    ));
    let session_file = state0
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let session_id = state0
        .get("sessionId")
        .and_then(Value::as_str)
        .map(String::from);
    report.check(
        "run 1: session created with sessionFile under --session-dir",
        session_file
            .as_ref()
            .is_some_and(|path| path.starts_with(&sessions)),
        format!("sessionFile = {session_file:?}, sessionId = {session_id:?}"),
    );

    // Run turn 1 on the default model first: the observed Pi only writes the
    // session JSONL once the session gains content, and switching to another
    // provider's model before the turn would make the turn depend on that
    // provider's credentials.
    let turn1 = first.send(&RpcCommand::with_fields(
        "prompt-1",
        "prompt",
        json!({"message": turn_prompt(1)}),
    ))?;
    report.check(
        "run 1: prompt turn 1 accepted and settled",
        turn1.get("success") == Some(&Value::Bool(true)) && first.settled,
        format!("prompt-1 success = {:?}", turn1.get("success")),
    );

    let name = format!("{PROBE_SESSION_NAME} (roundtrip)");
    if let Some((provider, model_id)) = pick_model(&models, Some(&state0)) {
        let set_model = first.send(&RpcCommand::with_fields(
            "set-model",
            "set_model",
            json!({"provider": provider, "modelId": model_id}),
        ))?;
        let levels = first.send(&RpcCommand::new("levels", "get_available_thinking_levels"))?;
        let level =
            pick_thinking_level(&levels, state0.get("thinkingLevel").and_then(Value::as_str));
        let set_level = match &level {
            Some(level) => Some(first.send(&RpcCommand::with_fields(
                "set-level",
                "set_thinking_level",
                json!({"level": level}),
            ))?),
            None => None,
        };
        let set_name = first.send(&RpcCommand::with_fields(
            "set-name",
            "set_session_name",
            json!({"name": name}),
        ))?;
        report.check(
            "run 1: settings changes accepted",
            set_model.get("success") == Some(&Value::Bool(true))
                && set_name.get("success") == Some(&Value::Bool(true))
                && set_level
                    .as_ref()
                    .is_some_and(|response| response.get("success") == Some(&Value::Bool(true))),
            format!(
                "set_model({provider}, {model_id}), set_thinking_level({level:?}), set_session_name({name:?})"
            ),
        );
    } else {
        report.environment_blocked = true;
        report.notes.push(
            "environment blocked: no usable model offered; cannot round-trip a model change".into(),
        );
    }

    let state1_resp = first.send(&RpcCommand::new("state-1", "get_state"))?;
    let state1 = response_data(&state1_resp).cloned().unwrap_or(Value::Null);
    report.notes.push(format!(
        "run 1 final get_state: {}",
        truncate(&state1_resp.to_string(), 2000)
    ));
    let message_count_1 = state1.get("messageCount").and_then(Value::as_i64);
    report.check(
        "run 1: messageCount recorded after turn 1",
        message_count_1.is_some_and(|count| count > 0),
        format!("messageCount = {message_count_1:?}"),
    );
    let model_after = state1.get("model").cloned();
    let level_after = state1
        .get("thinkingLevel")
        .and_then(Value::as_str)
        .map(String::from);
    let outcome1 = first.shutdown()?;
    report.notes.push(format!(
        "run 1 shutdown exit code: {:?}, stderr tail: {:?}",
        outcome1.exit_code, outcome1.stderr_tail
    ));

    // Run 2: resume by session path and assert persistence.
    let Some(session_file) = session_file else {
        report
            .notes
            .push("resume checks skipped: run 1 produced no sessionFile".into());
        return Ok(report);
    };
    let resume_launch = vec![
        "--no-tools".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
        "--session".into(),
        session_file.display().to_string(),
    ];
    let mut second = RpcSession::spawn(pi_bin, &work, &resume_launch, command_timeout)?;
    let state_r_resp = second.send(&RpcCommand::new("state-r", "get_state"))?;
    let state_r = response_data(&state_r_resp).cloned().unwrap_or(Value::Null);
    report.notes.push(format!(
        "resumed get_state: {}",
        truncate(&state_r_resp.to_string(), 2000)
    ));
    report.check(
        "run 2: resumed sessionId matches run 1",
        state_r.get("sessionId").and_then(Value::as_str) == session_id.as_deref(),
        format!(
            "resumed sessionId = {:?} (run 1: {session_id:?})",
            state_r.get("sessionId").and_then(Value::as_str)
        ),
    );
    report.check(
        "run 2: resumed sessionFile matches run 1",
        state_r.get("sessionFile").and_then(Value::as_str) == session_file.to_str(),
        format!(
            "resumed sessionFile = {:?}",
            state_r.get("sessionFile").and_then(Value::as_str)
        ),
    );
    report.check(
        "run 2: model persisted across restart",
        model_after
            .as_ref()
            .is_some_and(|expected| state_r.get("model") == Some(expected)),
        format!(
            "run 1 model = {model_after:?}; resumed model = {:?}",
            state_r.get("model")
        ),
    );
    report.check(
        "run 2: thinking level persisted across restart",
        level_after.as_ref().is_some_and(|expected| {
            state_r.get("thinkingLevel").and_then(Value::as_str) == Some(expected.as_str())
        }),
        format!(
            "run 1 level = {level_after:?}; resumed level = {:?}",
            state_r.get("thinkingLevel")
        ),
    );
    report.check(
        "run 2: session name persisted across restart",
        state_r.get("sessionName").and_then(Value::as_str) == Some(name.as_str()),
        format!("resumed sessionName = {:?}", state_r.get("sessionName")),
    );
    report.check(
        "run 2: messageCount persisted across restart",
        state_r.get("messageCount").and_then(Value::as_i64) == message_count_1,
        format!(
            "resumed messageCount = {:?} (run 1: {message_count_1:?})",
            state_r.get("messageCount").and_then(Value::as_i64)
        ),
    );

    // Switch back to the session's original (locally runnable) model so the
    // resumed turn does not depend on another provider's credentials.
    let original = state0.get("model");
    if let (Some(provider), Some(model_id)) = (
        original
            .and_then(|m| m.get("provider"))
            .and_then(Value::as_str),
        original.and_then(|m| m.get("id")).and_then(Value::as_str),
    ) {
        let restore = second.send(&RpcCommand::with_fields(
            "restore-model",
            "set_model",
            json!({"provider": provider, "modelId": model_id}),
        ))?;
        report.notes.push(format!(
            "restored original model ({provider}, {model_id}) before the resumed turn: success = {:?}",
            restore.get("success")
        ));
    }

    let turn2 = second.send(&RpcCommand::with_fields(
        "prompt-2",
        "prompt",
        json!({"message": turn_prompt(2)}),
    ))?;
    report.check(
        "run 2: resumed prompt turn 2 accepted and settled",
        turn2.get("success") == Some(&Value::Bool(true)) && second.settled,
        format!("prompt-2 success = {:?}", turn2.get("success")),
    );
    let state_2_resp = second.send(&RpcCommand::new("state-2", "get_state"))?;
    let state_2 = response_data(&state_2_resp).cloned().unwrap_or(Value::Null);
    report.notes.push(format!(
        "run 2 post-turn get_state: {}",
        truncate(&state_2_resp.to_string(), 2000)
    ));
    let message_count_2 = state_2.get("messageCount").and_then(Value::as_i64);
    report.check(
        "run 2: messageCount grew after resumed turn",
        message_count_2
            .zip(message_count_1)
            .is_some_and(|(after, before)| after > before),
        format!("messageCount after turn 2 = {message_count_2:?} (before: {message_count_1:?})"),
    );
    let outcome2 = second.shutdown()?;
    report.notes.push(format!(
        "run 2 shutdown exit code: {:?}, stderr tail: {:?}",
        outcome2.exit_code, outcome2.stderr_tail
    ));

    // Run 3: reopen through the user-facing CLI with --continue.
    let cli = run_json_cli_once(
        pi_bin,
        &work,
        &[
            "--no-tools".into(),
            "--session-dir".into(),
            sessions.display().to_string(),
            "--continue".into(),
        ],
        &turn_prompt(3),
        command_timeout,
    )?;
    let cli_session_id = cli
        .session_header
        .as_ref()
        .and_then(|header| header.get("id"))
        .and_then(Value::as_str);
    report.check(
        "run 3: CLI --continue reopened the same session",
        cli_session_id.is_some() && cli_session_id == session_id.as_deref(),
        format!("CLI session header id = {cli_session_id:?} (probe session: {session_id:?})",),
    );
    let cli_final = cli.final_text.clone().unwrap_or_default();
    report.check(
        "run 3: CLI turn 3 completed with the probe marker",
        cli_final.contains("SPI-004 TURN 3 OK"),
        format!("CLI final text: {:?}", truncate(&cli_final, 200)),
    );
    report.notes.push(format!(
        "run 3 exit code: {:?}, stderr tail: {:?}",
        cli.exit_code, cli.stderr_tail
    ));

    // On-disk evidence: the single flat session file holds all turns and the
    // naming.
    let files = list_flat_session_files(&sessions)?;
    report.check(
        "store holds exactly one flat session file after the run",
        files.len() == 1,
        format!(
            "{} file(s): {:?}",
            files.len(),
            files
                .iter()
                .map(|path| path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string()))
                .collect::<Vec<_>>()
        ),
    );
    if files.len() == 1 {
        let content = std::fs::read_to_string(&files[0])?;
        report.check(
            "jsonl contains all three probe turns on disk",
            content.contains("SPI-004 TURN 1 OK")
                && content.contains("SPI-004 TURN 2 OK")
                && content.contains("SPI-004 TURN 3 OK"),
            "searched session jsonl for turn 1, turn 2, and turn 3 (CLI run) \
             prompt text"
                .to_string(),
        );
    }

    Ok(report)
}

// ---------------------------------------------------------------------------
// Scenario: worktree / session-dir isolation
// ---------------------------------------------------------------------------

/// Runs the `isolation` scenario: verify the default session store
/// (`~/.pi/agent/sessions`) is keyed by the working folder through `--<encoded-
/// cwd>--` directories.
///
/// Part A runs in a disposable working folder; part B runs in a disposable git
/// worktree of the current repository. Each part records one harmless turn
/// (observed Pi only writes the session JSONL once the session gains content),
/// asserts the session header's `cwd` is the canonicalized working folder, and
/// then removes the probe-created encoded directory when it did not exist in a
/// baseline listing taken before the run.
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded command wait fails.
pub fn run_isolation_scenario(
    pi_bin: &Path,
    root: &Path,
    command_timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("isolation");

    let Some(home) = std::env::var_os("HOME") else {
        report.environment_blocked = true;
        report.notes.push(
            "environment blocked: HOME is not set; cannot locate the default session store".into(),
        );
        return Ok(report);
    };
    let store = Path::new(&home).join(".pi").join("agent").join("sessions");
    if !store.is_dir() {
        report.environment_blocked = true;
        report.notes.push(format!(
            "environment blocked: default session store {} does not exist",
            store.display()
        ));
        return Ok(report);
    }

    // Part A: disposable working folder, default store.
    let work = root.join("isolation-work");
    std::fs::create_dir_all(&work)?;
    let baseline = list_store_subdirs(&store);
    report.notes.push(format!(
        "baseline store subdirs: {} total under {}",
        baseline.len(),
        store.display()
    ));

    let mut first = RpcSession::spawn(pi_bin, &work, &["--no-tools".to_string()], command_timeout)?;
    let state_resp = first.send(&RpcCommand::new("state", "get_state"))?;
    let state = response_data(&state_resp).cloned().unwrap_or(Value::Null);
    report.notes.push(format!(
        "part A get_state: {}",
        truncate(&state_resp.to_string(), 1000)
    ));
    let session_file = state
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    report.check(
        "A: session stored in the default store",
        session_file
            .as_ref()
            .is_some_and(|path| path.starts_with(&store)),
        format!(
            "sessionFile = {session_file:?}, store = {}",
            store.display()
        ),
    );
    let encoded_name = session_file
        .as_ref()
        .and_then(|path| path.parent())
        .and_then(|dir| dir.file_name())
        .map(|name| name.to_string_lossy().to_string());
    report.check(
        "A: default store uses --<encoded-cwd>-- directory naming",
        encoded_name
            .as_deref()
            .is_some_and(|name| name.starts_with("--") && name.ends_with("--")),
        format!(
            "encoded store dir = {encoded_name:?} (working folder {})",
            work.display()
        ),
    );
    let turn = first.send(&RpcCommand::with_fields(
        "prompt-turn",
        "prompt",
        json!({"message": turn_prompt(1)}),
    ))?;
    report.check(
        "A: probe turn recorded so the session file is written",
        turn.get("success") == Some(&Value::Bool(true)) && first.settled,
        format!("prompt success = {:?}", turn.get("success")),
    );
    let outcome = first.shutdown()?;
    report.notes.push(format!(
        "part A shutdown exit code: {:?}, stderr tail: {:?}",
        outcome.exit_code, outcome.stderr_tail
    ));

    if let Some(session_file) = &session_file {
        if session_file.is_file() {
            let entries = read_jsonl_entries(session_file)?;
            let header_cwd = entries
                .iter()
                .find(|entry| entry.get("type").and_then(Value::as_str) == Some("session"))
                .and_then(|entry| entry.get("cwd").and_then(Value::as_str));
            let canonical_work = work.canonicalize().ok();
            report.check(
                "A: session header cwd is the canonicalized working folder",
                header_cwd
                    .zip(canonical_work.as_ref())
                    .is_some_and(|(cwd, canonical)| Path::new(cwd) == canonical.as_path()),
                format!("header cwd = {header_cwd:?}; canonical work = {canonical_work:?}"),
            );
        } else {
            report.notes.push(format!(
                "A: session file {} was not written",
                session_file.display()
            ));
        }
    }

    // Cleanup: remove the probe-created encoded directory when the baseline
    // did not contain it.
    cleanup_encoded_dir(&store, encoded_name.as_deref(), &baseline, &mut report);

    // Part B: disposable git worktree, default store.
    let repo_root = std::env::current_dir()?;
    let git_ok = Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(&repo_root)
        .output()
        .is_ok_and(|output| output.status.success());
    if !git_ok {
        report.environment_blocked = true;
        report.notes.push(
            "environment blocked: current directory is not a git repository; worktree check skipped".into(),
        );
        return Ok(report);
    }
    let worktree = root.join("isolation-worktree");
    let add = Command::new("git")
        .args(["worktree", "add", "--detach"])
        .arg(&worktree)
        .arg("HEAD")
        .current_dir(&repo_root)
        .output()?;
    if !add.status.success() {
        report.environment_blocked = true;
        report.notes.push(format!(
            "environment blocked: git worktree add failed: {}",
            String::from_utf8_lossy(&add.stderr).trim()
        ));
        return Ok(report);
    }
    report.notes.push(format!(
        "git worktree add --detach {} HEAD: {}",
        worktree.display(),
        String::from_utf8_lossy(&add.stdout).trim()
    ));

    let mut second = RpcSession::spawn(
        pi_bin,
        &worktree,
        &["--no-tools".to_string()],
        command_timeout,
    )?;
    let state_wt_resp = second.send(&RpcCommand::new("state", "get_state"))?;
    let state_wt = response_data(&state_wt_resp)
        .cloned()
        .unwrap_or(Value::Null);
    report.notes.push(format!(
        "part B get_state: {}",
        truncate(&state_wt_resp.to_string(), 1000)
    ));
    let session_file_wt = state_wt
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let encoded_wt = session_file_wt
        .as_ref()
        .and_then(|path| path.parent())
        .and_then(|dir| dir.file_name())
        .map(|name| name.to_string_lossy().to_string());
    report.check(
        "B: worktree run stores its session in the default store",
        session_file_wt
            .as_ref()
            .is_some_and(|path| path.starts_with(&store)),
        format!("sessionFile = {session_file_wt:?}"),
    );
    report.check(
        "B: worktree gets its own --<encoded-cwd>-- store directory, distinct from the shared folder",
        encoded_wt
            .as_deref()
            .is_some_and(|name| {
                name.starts_with("--")
                    && name.ends_with("--")
                    && Some(name) != encoded_name.as_deref()
            }),
        format!(
            "worktree store dir = {encoded_wt:?}; shared-folder store dir = {encoded_name:?}"
        ),
    );
    let turn_wt = second.send(&RpcCommand::with_fields(
        "prompt-turn-wt",
        "prompt",
        json!({"message": turn_prompt(2)}),
    ))?;
    report.check(
        "B: probe turn recorded so the session file is written",
        turn_wt.get("success") == Some(&Value::Bool(true)) && second.settled,
        format!("prompt success = {:?}", turn_wt.get("success")),
    );
    let outcome_wt = second.shutdown()?;
    report.notes.push(format!(
        "part B shutdown exit code: {:?}, stderr tail: {:?}",
        outcome_wt.exit_code, outcome_wt.stderr_tail
    ));

    if let Some(session_file_wt) = &session_file_wt {
        if session_file_wt.is_file() {
            let entries = read_jsonl_entries(session_file_wt)?;
            let header_cwd = entries
                .iter()
                .find(|entry| entry.get("type").and_then(Value::as_str) == Some("session"))
                .and_then(|entry| entry.get("cwd").and_then(Value::as_str));
            let canonical_worktree = worktree.canonicalize().ok();
            report.check(
                "B: worktree session header cwd is the canonicalized worktree",
                header_cwd
                    .zip(canonical_worktree.as_ref())
                    .is_some_and(|(cwd, canonical)| Path::new(cwd) == canonical.as_path()),
                format!("header cwd = {header_cwd:?}; canonical worktree = {canonical_worktree:?}"),
            );
        } else {
            report.notes.push(format!(
                "B: session file {} was not written",
                session_file_wt.display()
            ));
        }
    }

    cleanup_encoded_dir(&store, encoded_wt.as_deref(), &baseline, &mut report);

    // Best-effort cleanup of the disposable worktree.
    let remove = Command::new("git")
        .args(["worktree", "remove", "--force"])
        .arg(&worktree)
        .current_dir(&repo_root)
        .output();
    report.notes.push(format!(
        "git worktree remove --force: {}",
        match &remove {
            Ok(output) if output.status.success() => "ok".to_string(),
            Ok(output) => format!("failed: {}", String::from_utf8_lossy(&output.stderr).trim()),
            Err(err) => format!("failed: {err}"),
        }
    ));

    Ok(report)
}

/// Lists the subdirectory names of the session store (best-effort; empty
/// when the store cannot be read).
fn list_store_subdirs(store: &Path) -> Vec<String> {
    std::fs::read_dir(store).map_or_default(|entries| {
        entries
            .filter_map(std::result::Result::ok)
            .filter_map(|entry| {
                entry
                    .file_type()
                    .ok()
                    .filter(std::fs::FileType::is_dir)
                    .map(|_| entry.file_name().to_string_lossy().to_string())
            })
            .collect()
    })
}

/// Removes the probe-created encoded store directory when the baseline
/// listing did not contain it, recording the outcome in the report. A
/// directory that existed before the probe run is left untouched.
fn cleanup_encoded_dir(
    store: &Path,
    encoded_name: Option<&str>,
    baseline: &[String],
    report: &mut ScenarioReport,
) {
    let Some(name) = encoded_name else {
        return;
    };
    if baseline.iter().any(|existing| existing == name) {
        report.notes.push(format!(
            "cleanup: store dir {name} existed in the baseline; left untouched"
        ));
        return;
    }
    let path = store.join(name);
    let removed = std::fs::remove_dir_all(&path).is_ok();
    report.notes.push(format!(
        "cleanup: {} probe-created store dir {}",
        if removed {
            "removed"
        } else {
            "could not remove (left in place)"
        },
        path.display()
    ));
}

// ---------------------------------------------------------------------------
// One-shot JSON CLI run (reopen through the user-facing action path)
// ---------------------------------------------------------------------------

/// Externally observable results of one `pi --mode json` run.
pub struct JsonCliRun {
    /// The session header record (type "session"), when observed.
    pub session_header: Option<Value>,
    /// Authoritative final assistant text (from `message_end`), if any.
    pub final_text: Option<String>,
    /// Actionable error notes. Never contains credentials.
    pub error_notes: Vec<String>,
    /// Exit code of the `pi` process.
    pub exit_code: Option<i32>,
    /// Tail of stderr diagnostics.
    pub stderr_tail: Vec<String>,
}

/// Runs `pi --mode json` with the given extra launch arguments (e.g.
/// `--session-dir`, `--continue`) and one harmless prompt, reusing the
/// SPI-003 JSONL process plumbing.
///
/// # Errors
/// Starting or waiting for the Pi process fails.
pub fn run_json_cli_once(
    pi_bin: &Path,
    cwd: &Path,
    extra_args: &[String],
    prompt: &str,
    timeout: Duration,
) -> std::io::Result<JsonCliRun> {
    let mut args: Vec<String> = vec!["--mode".into(), "json".into()];
    args.extend(extra_args.iter().cloned());
    args.push("--".into());
    args.push(prompt.into());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();

    let start = Instant::now();
    let mut process = pi_probe::spawn_jsonl(pi_bin, cwd, &arg_refs, true)?;

    let mut session_header = None;
    let mut final_text = None;
    let mut error_notes = Vec::new();

    let deadline = start + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            error_notes.push("bounded wait expired while reading cli stdout".into());
            break;
        }
        let line = match process.stdout_lines.recv_timeout(remaining) {
            Ok(line) => line,
            Err(_) => break,
        };
        let value: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => {
                error_notes.push(format!("unparseable record: {line}"));
                continue;
            }
        };
        match value.get("type").and_then(Value::as_str) {
            Some("session") => session_header = Some(value),
            Some("message_end") => {
                if let Some(message) = value.get("message")
                    && message.get("role").and_then(Value::as_str) == Some("assistant")
                {
                    final_text = pi_probe::message_text(message);
                    if message.get("stopReason").and_then(Value::as_str) == Some("error") {
                        let fallback = pi_probe::message_text(message);
                        let detail = message
                            .get("errorMessage")
                            .and_then(Value::as_str)
                            .map(String::from)
                            .or(fallback)
                            .unwrap_or_else(|| "<no error detail>".to_string());
                        error_notes.push(format!("assistant message ended with error: {detail}"));
                    }
                }
            }
            Some("auto_retry_start") => {
                if let Some(error) = value.get("errorMessage").and_then(Value::as_str) {
                    error_notes.push(format!("auto retry after error: {error}"));
                }
            }
            _ => {}
        }
    }

    let status = pi_probe::wait_child_with_timeout(&mut process.child, Duration::from_secs(30))?;
    let mut stderr_tail = Vec::new();
    while let Ok(line) = process.stderr_lines.try_recv() {
        stderr_tail.push(line);
        if stderr_tail.len() >= 20 {
            break;
        }
    }
    Ok(JsonCliRun {
        session_header,
        final_text,
        error_notes,
        exit_code: status.code(),
        stderr_tail,
    })
}

/// Truncates `text` to at most `limit` characters for report notes.
fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        format!(
            "{}…",
            text.chars()
                .take(limit.saturating_sub(1))
                .collect::<String>()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_prompt_carries_the_marker() {
        assert_eq!(
            turn_prompt(1),
            "Reply with exactly this line and nothing else: SPI-004 TURN 1 OK"
        );
    }

    #[test]
    fn session_file_naming_recognizes_uuid_suffix() {
        assert!(looks_like_session_file_name(
            "2026-02-14T10-15-30_3f2b1c7a-9d4e-4f5a-8b6c-1d2e3f4a5b6c.jsonl"
        ));
        assert!(!looks_like_session_file_name("notes.jsonl"));
        assert!(!looks_like_session_file_name("no-uuid_1234.jsonl"));
    }

    #[test]
    fn read_jsonl_entries_parses_lines() {
        let dir = create_probe_root("lib-test").expect("temp dir");
        let path = dir.join("store.jsonl");
        std::fs::write(
            &path,
            "{\"type\":\"session\",\"id\":\"abc\"}\n\n{\"type\":\"model_change\"}\n",
        )
        .expect("write");
        let entries = read_jsonl_entries(&path).expect("read");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].get("id").and_then(Value::as_str), Some("abc"));
    }

    #[test]
    fn pick_model_prefers_a_different_model_than_current() {
        let response = json!({"success": true, "data": [
            {"provider": "ollama", "id": "current-model"},
            {"provider": "ollama", "id": "other-model"}
        ]});
        let state = json!({"model": {"provider": "ollama", "id": "current-model"}});
        assert_eq!(
            pick_model(&response, Some(&state)),
            Some(("ollama".into(), "other-model".into()))
        );
    }

    #[test]
    fn pick_thinking_level_prefers_a_different_level_than_current() {
        let response = json!({"success": true, "data": ["low", "medium", "high"]});
        assert_eq!(
            pick_thinking_level(&response, Some("medium")),
            Some("low".to_string())
        );
        assert_eq!(
            pick_thinking_level(&response, Some("low")),
            Some("medium".to_string())
        );
    }
}
