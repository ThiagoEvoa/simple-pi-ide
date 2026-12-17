//! SPI-005 development probe — verify Pi run isolation, event coverage,
//! and cancellation against the actual installed Pi (dev-only spike).
//!
//! This module exists solely to validate, on real macOS with the actual
//! installed Pi, the spec contracts C3.1–C3.4:
//!
//! - **C3.1 event coverage:** capture the documented event types (from the
//!   installed Pi's `docs/json.md`) and compare the user-visible detail the
//!   RPC stream exposes with the same prompt run through the CLI
//!   (`pi --mode json`): tool arguments, output, errors, status, and
//!   exposed progress.
//! - **C3.2 run isolation:** start two harmless long runs as two RPC
//!   sessions, stop one with `abort`, and observe that it retains partial
//!   output and terminates while the other continues.
//! - **C3.4 stop confirmation:** establish how cancellation and process
//!   termination are confirmed (`abort` response + `agent_settled` with
//!   `aborted: true`; process exit after stdin close / SIGTERM) and simulate
//!   an unconfirmed stop (idle abort, dead process) that the probe must
//!   distinguish from a completed stop.
//!
//! Nothing here is wired into the production app (`src/main.rs`); it is a
//! spike, not a product feature. See issue #5 (SPI-005). The plumbing
//! patterns (discovery, JSONL process spawning, bounded waits, disposable
//! fixtures) are reused from the SPI-003 probe in [`crate::pi_probe`] and
//! the SPI-004 probe in [`crate::session_probe`].

// Dev-only probe (strict-lint policy: see the [lints] table in Cargo.toml):
// probe scenarios are deliberately single long functions.
#![allow(clippy::too_many_lines)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::pi_probe;

/// Marker expected in the event-coverage prompt's response.
pub const EVENTS_MARKER: &str = "SPI-005 EVENTS OK";
/// Prompt prefix used for the long runs of the isolation and stop-confirmation
/// scenarios (harmless: a `sleep` + `echo` bash call, or a numbered list).
pub const LONG_RUN_MARKER_PREFIX: &str = "SPI-005 LONG RUN";

/// Session event / record types documented by the installed Pi (`docs/json.md`
/// of `@earendil-works/pi-coding-agent` 1.8.0).
///
/// `session` is the stream header; `bash_execution_update` and
/// `extension_error` are RPC-only; `response` is the RPC command-response
/// record (not a session event, but part of the RPC wire protocol).
pub const DOCUMENTED_RPC_RECORDS: &[&str] = &[
    "session",
    "agent_start",
    "agent_end",
    "agent_settled",
    "turn_start",
    "turn_end",
    "message_start",
    "message_update",
    "message_end",
    "tool_execution_start",
    "tool_execution_update",
    "tool_execution_end",
    "queue_update",
    "entry_appended",
    "session_info_changed",
    "thinking_level_changed",
    "compaction_start",
    "compaction_end",
    "auto_retry_start",
    "auto_retry_end",
    "summarization_retry_scheduled",
    "summarization_retry_attempt_start",
    "summarization_retry_finished",
    "bash_execution_update",
    "extension_error",
    // RPC wire-protocol record (command responses), not a session event.
    "response",
    // Extension UI subprotocol record (docs/rpc-extension-ui.md): emitted on
    // stdout by extensions (e.g. the built-in MCP extension). A separate
    // subprotocol, not an AgentSessionEvent session event.
    "extension_ui_request",
];

/// Nested `assistantMessageEvent` types documented inside `message_update`
/// records (installed Pi `docs/json.md`).
pub const DOCUMENTED_NESTED_EVENTS: &[&str] = &[
    "start",
    "text_start",
    "text_delta",
    "text_end",
    "thinking_start",
    "thinking_delta",
    "thinking_end",
    "toolcall_start",
    "toolcall_delta",
    "toolcall_end",
    "done",
    "error",
];

// ---------------------------------------------------------------------------
// Checks and scenario reports
// ---------------------------------------------------------------------------

/// One externally observable assertion with its evidence detail.
pub struct Check {
    /// Stable check name shown in the report.
    pub name: String,
    /// Whether the assertion held.
    pub passed: bool,
    /// Human-readable evidence (observed values, labels, ...).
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
    /// Scenario name ("events", "isolation", "stop-confirm").
    pub name: String,
    /// Ordered checks with their evidence.
    pub checks: Vec<Check>,
    /// Free-form observations (raw event traces, response shapes, ...).
    pub notes: Vec<String>,
    /// True when the scenario could not be fully exercised because of the
    /// environment (no Pi models, model refused tools, ...) rather than a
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
/// named `spi-005-<prefix>-<pid>-<nanos>`.
///
/// # Errors
/// Creating the probe directory fails.
pub fn create_probe_root(prefix: &str) -> std::io::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("spi-005-{prefix}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Builds the harmless prompt for one long run (isolation / stop-confirm).
///
/// It asks for a `sleep`-backed bash call so the run stays active long enough
/// to be stopped, with a text-list fallback if the model does not use tools.
#[must_use]
pub fn long_run_prompt(marker: &str) -> String {
    format!(
        "Use the bash tool to run exactly this command: sleep 30 && echo {marker}. \
         If the bash tool is unavailable or fails, instead reply with a numbered \
         list from 1 to 100, one item per line, each line exactly '{marker} line N'. \
         When done, reply with exactly this line and nothing else: {marker}"
    )
}

/// Builds the harmless prompt for the event-coverage scenario: one bash tool
/// call plus a final marker line.
#[must_use]
pub fn events_prompt() -> String {
    format!(
        "Use the bash tool to run exactly this command: echo {EVENTS_MARKER}. \
         After the tool finishes, reply with exactly this line and nothing else: \
         {EVENTS_MARKER}"
    )
}

// ---------------------------------------------------------------------------
// RPC run driver
// ---------------------------------------------------------------------------

/// A spawned RPC-mode Pi process driven by JSONL commands, with bounded waits
/// and continuous event collection.
///
/// Reuses [`pi_probe::spawn_jsonl`] so stdout/stderr pipes are drained by
/// reader threads and cannot stall Pi.
pub struct RunDriver {
    process: pi_probe::JsonlProcess,
    /// Ordered observed record labels (top-level `type`, plus the nested
    /// `assistantMessageEvent` type for `message_update`).
    pub event_labels: Vec<String>,
    /// Parsed records, bounded to the most recent 1000.
    pub records: Vec<Value>,
    /// Assistant text accumulated from `message_update` `text_delta` records.
    pub streamed_text: String,
    /// `tool_execution_start` / `tool_execution_update` / `tool_execution_end`
    /// records, bounded to the most recent 50.
    pub tool_records: Vec<Value>,
    /// `aborted` flag of the observed `agent_settled`, when seen.
    pub settled_aborted: Option<bool>,
    /// Wall-clock moment `agent_settled` was observed.
    pub settled_at: Option<Instant>,
    /// Number of `agent_settled` records observed so far. A confirmed
    /// cancellation emits a new settle; an idle abort does not (observed
    /// Pi 1.8.0 behaviour, docs/rpc-commands.md "abort").
    pub settled_count: usize,
    /// Responses to `abort` commands (observed in arrival order).
    pub abort_responses: Vec<Value>,
    /// Responses to `prompt` commands.
    pub prompt_responses: Vec<Value>,
    /// Authoritative final assistant text (from `message_end`), if any.
    pub final_text: Option<String>,
    /// Actionable error notes captured while driving. Never credentials.
    pub error_notes: Vec<String>,
}

impl RunDriver {
    /// Spawns `pi` in RPC mode inside `cwd` with the given launch arguments
    /// (e.g. `--no-session`; tools stay enabled so tool events are exposed).
    ///
    /// # Errors
    /// Starting the Pi process or setting up its pipes fails.
    pub fn spawn(pi_bin: &Path, cwd: &Path, launch_args: &[String]) -> std::io::Result<Self> {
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
            event_labels: Vec::new(),
            records: Vec::new(),
            streamed_text: String::new(),
            tool_records: Vec::new(),
            settled_aborted: None,
            settled_at: None,
            settled_count: 0,
            abort_responses: Vec::new(),
            prompt_responses: Vec::new(),
            final_text: None,
            error_notes: Vec::new(),
        })
    }

    /// Writes one JSON command record to the process stdin.
    ///
    /// # Errors
    /// The stdin pipe is closed, or writing or flushing the command fails.
    pub fn send(&mut self, request: &Value) -> std::io::Result<()> {
        if let Some(stdin) = self.process.child.stdin.as_mut() {
            writeln!(stdin, "{request}")?;
            stdin.flush()?;
            Ok(())
        } else {
            Err(std::io::Error::other(
                "pi stdin is no longer open (process may have exited)",
            ))
        }
    }

    /// Sends a `prompt` command.
    ///
    /// # Errors
    /// The command cannot be written to Pi stdin.
    pub fn send_prompt(&mut self, id: &str, message: &str) -> std::io::Result<()> {
        self.send(&json!({"id": id, "type": "prompt", "message": message}))
    }

    /// Sends an `abort` command (docs/rpc-commands.md: aborts the current
    /// operation and waits for the session to become idle before responding).
    ///
    /// # Errors
    /// The command cannot be written to Pi stdin.
    pub fn send_abort(&mut self, id: &str) -> std::io::Result<()> {
        self.send(&json!({"id": id, "type": "abort"}))
    }

    /// Reads one record, updating the driver state. Returns `Ok(None)` when
    /// the stdout channel disconnects (process exited / pipe closed), and an
    /// IO error when the deadline expires first.
    ///
    /// # Errors
    /// The deadline expires before a record arrives. A disconnected channel returns `Ok(None)`.
    pub fn recv(&mut self, deadline: Instant) -> std::io::Result<Option<Value>> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::other(
                "bounded wait expired while reading pi stdout",
            ));
        }
        let line = match self.process.stdout_lines.recv_timeout(remaining) {
            Ok(line) => line,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                return Err(std::io::Error::other(
                    "bounded wait expired while reading pi stdout",
                ));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
        };
        Ok(Some(self.consume_line(line)))
    }

    /// Parses one raw stdout line into driver state (parse + observe),
    /// returning the record value (or `Null` when unparseable). Shared by
    /// [`Self::recv`] and [`Self::drain_quiet`].
    fn consume_line(&mut self, line: String) -> Value {
        match serde_json::from_str(&line) {
            Ok(value) => {
                self.observe(&value);
                value
            }
            Err(_) => {
                self.error_notes.push(format!("unparseable record: {line}"));
                Value::Null
            }
        }
    }

    /// Drains buffered stdout records until the channel stays quiet for
    /// `quiet_duration` or the process exits (channel disconnects). Each
    /// received record resets the quiet window, so this is a true sliding
    /// window: it returns only after a gap of at least `quiet_duration` with
    /// no record in flight. Used to establish a post-abort barrier: once this
    /// returns, any record read afterwards was emitted after the barrier began
    /// — so growth across the barrier counts post-barrier emissions, not
    /// pre-abort buffered records. Returns true when the channel disconnected
    /// (process exited) during the drain.
    ///
    /// # Errors
    /// This method currently returns no errors; the result type is retained for its existing callers.
    pub fn drain_quiet(&mut self, quiet_duration: Duration) -> std::io::Result<bool> {
        let mut deadline = Instant::now() + quiet_duration;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            match self.process.stdout_lines.recv_timeout(remaining) {
                Ok(line) => {
                    self.consume_line(line);
                    deadline = Instant::now() + quiet_duration;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return Ok(false),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(true),
            }
        }
    }

    /// Updates internal state from one observed record.
    fn observe(&mut self, value: &Value) {
        let record_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("<missing>")
            .to_string();

        if self.records.len() < 1000 {
            self.records.push(value.clone());
        }

        match record_type.as_str() {
            "message_update" => {
                let nested = value
                    .get("assistantMessageEvent")
                    .and_then(|update| update.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("<missing>");
                if nested == "text_delta"
                    && let Some(delta) = value
                        .get("assistantMessageEvent")
                        .and_then(|update| update.get("delta"))
                        .and_then(Value::as_str)
                {
                    self.streamed_text.push_str(delta);
                }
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
                self.event_labels.push(format!("message_update/{nested}"));
            }
            "message_end" => {
                let message = value.get("message");
                if message.and_then(|m| m.get("role")).and_then(Value::as_str) == Some("assistant")
                {
                    self.final_text = message.and_then(pi_probe::message_text);
                    if message
                        .and_then(|m| m.get("stopReason"))
                        .and_then(Value::as_str)
                        == Some("error")
                    {
                        self.error_notes.push(format!(
                            "assistant message ended with error stopReason: {}",
                            self.final_text.as_deref().unwrap_or("<no error detail>")
                        ));
                    }
                }
                self.event_labels.push(record_type);
            }
            "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
                if self.tool_records.len() < 50 {
                    self.tool_records.push(value.clone());
                }
                self.event_labels.push(record_type);
            }
            "agent_settled" => {
                self.settled_aborted = value.get("aborted").and_then(Value::as_bool);
                self.settled_at = Some(Instant::now());
                self.settled_count += 1;
                self.event_labels.push(record_type);
            }
            "response" => {
                let command = value
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or("<missing>");
                match command {
                    "abort" => self.abort_responses.push(value.clone()),
                    "prompt" => self.prompt_responses.push(value.clone()),
                    _ => {}
                }
                if value.get("success") == Some(&Value::Bool(false)) {
                    self.error_notes.push(format!(
                        "response failure ({command}): {}",
                        value
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("<none>")
                    ));
                }
                self.event_labels.push(record_type);
            }
            "auto_retry_start" | "auto_retry_end" => {
                self.event_labels.push(record_type);
            }
            other => self.event_labels.push(other.to_string()),
        }
    }

    /// Reads records until `predicate` holds or the deadline expires.
    /// Returns true when the predicate held, false when the stdout channel
    /// disconnected first (process exited). Propagates deadline expiry.
    ///
    /// # Errors
    /// The record wait reaches its deadline before the predicate holds.
    pub fn wait_until<F>(&mut self, deadline: Instant, mut predicate: F) -> std::io::Result<bool>
    where
        F: FnMut(&Self) -> bool,
    {
        loop {
            if predicate(self) {
                return Ok(true);
            }
            match self.recv(deadline)? {
                Some(_) => {}
                None => return Ok(predicate(self)),
            }
        }
    }

    /// True once an `agent_settled` record has been observed.
    #[must_use]
    pub const fn settled(&self) -> bool {
        self.settled_at.is_some()
    }

    /// True when user-visible detail of the run was observed: accumulated
    /// streamed text or tool execution records. Unlike [`Self::activity_observed`]
    /// this excludes a bare `message_start`, so a stop requested after this
    /// predicate holds is guaranteed to have partial output to retain.
    #[must_use]
    pub const fn user_output(&self) -> bool {
        !self.streamed_text.is_empty() || !self.tool_records.is_empty()
    }

    /// True when the first activity of the run was observed (streamed text,
    /// tool activity, or any assistant message).
    #[must_use]
    pub fn activity_observed(&self) -> bool {
        !self.streamed_text.is_empty()
            || !self.tool_records.is_empty()
            || self
                .event_labels
                .iter()
                .any(|label| label.starts_with("message_start"))
    }

    /// Orderly shutdown: closes stdin (docs/rpc.md: requests an orderly
    /// shutdown), waits up to 30s for exit, then collects a bounded stderr
    /// tail. If the process does not exit, it is killed (bounded probe).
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
            terminated_by_signal: cfg!(unix).then(|| signal_of(&status)),
            stderr_tail,
            error_notes: self.error_notes,
        })
    }

    /// The OS process id of the spawned Pi process.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.process.child.id()
    }

    /// Sends SIGKILL to the process (simulates a crashed/unreachable Pi for
    /// the unconfirmed-stop scenario). The stdout channel disconnects, which
    /// the driver reports as `recv -> Ok(None)`.
    ///
    /// # Errors
    /// Sending the kill request to the child process fails.
    pub fn kill(&mut self) -> std::io::Result<()> {
        self.process.child.kill()?;
        Ok(())
    }
}

/// Externally observable result of shutting an [`RunDriver`] down.
pub struct ShutdownOutcome {
    /// Exit code of the `pi` process after shutdown, if it exited normally.
    pub exit_code: Option<i32>,
    /// Signal that terminated the process (Unix), if any.
    pub terminated_by_signal: Option<Option<i32>>,
    /// Tail of stderr diagnostics.
    pub stderr_tail: Vec<String>,
    /// Error notes accumulated during the run.
    pub error_notes: Vec<String>,
}

/// Returns the terminating signal of `status` on Unix, or `None` when the
/// process exited normally.
#[cfg(unix)]
fn signal_of(status: &std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

/// Non-Unix fallback: signal termination is not observable.
#[cfg(not(unix))]
fn signal_of(_status: &std::process::ExitStatus) -> Option<i32> {
    None
}

/// Truncates a string for note/report display.
fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// True when every observed label is covered by the documented record list.
fn labels_documented(labels: &[String]) -> (bool, Vec<String>) {
    let mut unknown = Vec::new();
    for label in labels {
        let (top, nested) = match label.split_once('/') {
            Some((top, nested)) => (top, Some(nested)),
            None => (label.as_str(), None),
        };
        let top_ok = DOCUMENTED_RPC_RECORDS.contains(&top);
        let nested_ok = nested.map_or(true, |nested| DOCUMENTED_NESTED_EVENTS.contains(&nested));
        if !top_ok || !nested_ok {
            unknown.push(label.clone());
        }
    }
    (unknown.is_empty(), unknown)
}

// ---------------------------------------------------------------------------
// Scenario: event coverage (C3.1)
// ---------------------------------------------------------------------------

/// Runs the `events` scenario: one RPC run with tools enabled exercises a
/// harmless bash tool call and streams to `agent_settled`;
///
/// the same prompt is then run through the one-shot JSON CLI (`pi --mode
/// json`). The probe captures every observed record label, verifies all labels
/// are documented, and compares the user-visible detail (tool arguments,
/// output, errors, status, progress) between the RPC stream and the CLI.
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded record wait fails.
pub fn run_events_scenario(
    pi_bin: &Path,
    root: &Path,
    timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("events");
    let work = root.join("events-work");
    std::fs::create_dir_all(&work)?;

    // RPC run with tools enabled (no --no-tools): tool events are part of
    // the comparison. --no-session keeps the default session store untouched.
    let launch = vec!["--no-session".to_string()];
    let deadline = Instant::now() + timeout;
    let mut rpc = RunDriver::spawn(pi_bin, &work, &launch)?;
    rpc.send_prompt("events-prompt", &events_prompt())?;
    let rpc_active = rpc.wait_until(deadline, RunDriver::settled)?;

    report.notes.push(format!(
        "RPC launch args: --mode rpc {}; elapsed budget {}s",
        launch.join(" "),
        timeout.as_secs()
    ));
    report.notes.push(format!(
        "RPC observed event sequence ({} records): {}",
        rpc.event_labels.len(),
        rpc.event_labels.join(", ")
    ));

    let (rpc_documented, rpc_unknown) = labels_documented(&rpc.event_labels);
    report.check(
        "RPC: every observed record type is documented",
        rpc_documented,
        match rpc_unknown.is_empty() {
            true => format!(
                "all {} labels covered by docs/json.md",
                rpc.event_labels.len()
            ),
            false => format!("undocumented labels: {rpc_unknown:?}"),
        },
    );
    report.check(
        "RPC: run streamed to agent_settled within the budget",
        rpc.settled(),
        format!(
            "settled = {} (aborted: {:?})",
            rpc.settled(),
            rpc.settled_aborted
        ),
    );
    let streamed = !rpc.streamed_text.is_empty();
    report.check(
        "RPC: streaming progress exposed (text_delta accumulation)",
        streamed,
        format!("streamed text: {:?}", truncate(&rpc.streamed_text, 200)),
    );

    // Tool-call detail: arguments, output, errors, status.
    let tool_start = rpc
        .tool_records
        .iter()
        .find(|record| record.get("type").and_then(Value::as_str) == Some("tool_execution_start"));
    let tool_end = rpc
        .tool_records
        .iter()
        .find(|record| record.get("type").and_then(Value::as_str) == Some("tool_execution_end"));
    let tool_update = rpc
        .tool_records
        .iter()
        .find(|record| record.get("type").and_then(Value::as_str) == Some("tool_execution_update"));
    match tool_start {
        Some(start) => {
            let args = start.get("args");
            report.check(
                "RPC: tool arguments exposed in tool_execution_start",
                args.is_some_and(|args| !args.is_null()),
                format!(
                    "toolName = {:?}, args = {}",
                    start.get("toolName").and_then(Value::as_str),
                    truncate(&args.map_or_default(Value::to_string), 300)
                ),
            );
        }
        None => {
            report.environment_blocked = true;
            report.notes.push(
                "environment blocked: no tool_execution_start observed; the configured \
                 model did not exercise a tool call, so tool-argument parity cannot be \
                 compared"
                    .into(),
            );
        }
    }
    if let Some(end) = tool_end {
        let result = end.get("result");
        report.check(
            "RPC: tool output and error status exposed in tool_execution_end",
            result.is_some(),
            format!(
                "isError = {:?}, result = {}",
                end.get("isError"),
                truncate(&result.map_or_default(Value::to_string), 300)
            ),
        );
    }
    if tool_update.is_some() {
        report.notes.push(
            "RPC: partial tool output observed via tool_execution_update \
             (progress during a long tool call)"
                .into(),
        );
    }

    // Capture the RPC label set before shutdown consumes the driver.
    let rpc_labels: std::collections::BTreeSet<String> = rpc.event_labels.iter().cloned().collect();
    let outcome = rpc.shutdown()?;
    report.notes.push(format!(
        "RPC shutdown exit code: {:?}, signal: {:?}, stderr tail: {:?}",
        outcome.exit_code, outcome.terminated_by_signal, outcome.stderr_tail
    ));
    if !rpc_active {
        report
            .notes
            .push("RPC: stdout disconnected before agent_settled".into());
    }

    // CLI comparison: the same prompt through `pi --mode json`.
    let cli_deadline = Instant::now() + timeout;
    let cli = run_cli_collect(pi_bin, &work, &events_prompt(), cli_deadline)?;
    report.notes.push(format!(
        "CLI observed event sequence ({} records): {}",
        cli.event_labels.len(),
        cli.event_labels.join(", ")
    ));
    let (cli_documented, cli_unknown) = labels_documented(&cli.event_labels);
    report.check(
        "CLI: every observed record type is documented",
        cli_documented,
        match cli_unknown.is_empty() {
            true => format!(
                "all {} labels covered by docs/json.md",
                cli.event_labels.len()
            ),
            false => format!("undocumented labels: {cli_unknown:?}"),
        },
    );
    report.check(
        "CLI: run settled with the probe marker",
        cli.final_text
            .as_deref()
            .is_some_and(|text| text.contains(EVENTS_MARKER)),
        format!(
            "CLI final text: {:?}",
            truncate(&cli.final_text.unwrap_or_default(), 200)
        ),
    );
    report.notes.push(format!(
        "CLI exit code: {:?}, stderr tail: {:?}",
        cli.exit_code, cli.stderr_tail
    ));

    // Parity of the user-visible detail between RPC and CLI.
    let cli_labels: std::collections::BTreeSet<String> = cli.event_labels.iter().cloned().collect();
    let only_rpc: Vec<String> = rpc_labels.difference(&cli_labels).cloned().collect();
    let only_cli: Vec<String> = cli_labels.difference(&rpc_labels).cloned().collect();
    report.notes.push(format!(
        "labels only in RPC: {only_rpc:?}; labels only in CLI: {only_cli:?} \
         (response and extension_ui_request records belong to RPC-only wire \
         subprotocols; the CLI emits a `session` header record that the \
         --no-session RPC stream did not)"
    ));
    // Honest parity: every RPC session-event label (excluding the RPC-only
    // wire/subprotocol records) must also be observed in the CLI stream.
    // A blocked environment cannot produce a parity PASS: the check is
    // skipped (note only) when the scenario is environment-blocked, so the
    // report never reads a blocked run as a product pass.
    if report.environment_blocked {
        report.notes.push(
            "parity check skipped (environment blocked): the RPC stream could not \
             be fully exercised, so RPC/CLI session-event coverage cannot be \
             compared — this is NOT a product PASS"
                .into(),
        );
    } else {
        let rpc_session_labels: Vec<String> = rpc_labels
            .iter()
            .filter(|label| !label.starts_with("response"))
            .filter(|label| !label.starts_with("extension_ui"))
            .cloned()
            .collect();
        let missing_in_cli: Vec<String> = rpc_session_labels
            .iter()
            .filter(|label| !cli_labels.contains(label.as_str()))
            .cloned()
            .collect();
        report.check(
            "CLI exposes the same session-event coverage as the RPC stream",
            missing_in_cli.is_empty(),
            format!(
                "RPC session labels not seen in CLI: {missing_in_cli:?} \
                 (RPC session labels: {rpc_session_labels:?})"
            ),
        );
    }

    Ok(report)
}

/// Externally observable results of one `pi --mode json` CLI collection run.
pub struct CliCollectReport {
    /// Ordered observed record labels.
    pub event_labels: Vec<String>,
    /// Tool execution records, bounded.
    pub tool_records: Vec<Value>,
    /// Authoritative final assistant text, if any.
    pub final_text: Option<String>,
    /// Exit code of the CLI process.
    pub exit_code: Option<i32>,
    /// Tail of stderr diagnostics.
    pub stderr_tail: Vec<String>,
}

/// Runs the same prompt through the one-shot JSON CLI with a bounded read
/// deadline, collecting event labels and tool records.
fn run_cli_collect(
    pi_bin: &Path,
    cwd: &Path,
    prompt: &str,
    deadline: Instant,
) -> std::io::Result<CliCollectReport> {
    let args = [
        "--mode".to_string(),
        "json".into(),
        "--no-session".into(),
        "--".into(),
        prompt.into(),
    ];
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut process = pi_probe::spawn_jsonl(pi_bin, cwd, &arg_refs, true)?;

    let mut event_labels = Vec::new();
    let mut tool_records = Vec::new();
    let mut final_text = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let line = match process.stdout_lines.recv_timeout(remaining) {
            Ok(line) => line,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
        };
        let value: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let record_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("<missing>")
            .to_string();
        match record_type.as_str() {
            "message_update" => {
                let nested = value
                    .get("assistantMessageEvent")
                    .and_then(|update| update.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("<missing>");
                event_labels.push(format!("message_update/{nested}"));
            }
            "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
                if tool_records.len() < 50 {
                    tool_records.push(value);
                }
                event_labels.push(record_type);
            }
            "message_end" => {
                let message = value.get("message");
                if message.and_then(|m| m.get("role")).and_then(Value::as_str) == Some("assistant")
                {
                    final_text = message.and_then(pi_probe::message_text);
                }
                event_labels.push(record_type);
            }
            other => event_labels.push(other.to_string()),
        }
        if event_labels.iter().any(|label| label == "agent_settled") {
            break;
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
    Ok(CliCollectReport {
        event_labels,
        tool_records,
        final_text,
        exit_code: status.code(),
        stderr_tail,
    })
}

// ---------------------------------------------------------------------------
// Scenario: run isolation + cancellation (C3.2, part of C3.4)
// ---------------------------------------------------------------------------

/// Runs the `isolation` scenario: start two harmless long runs as two RPC
/// sessions (two Pi processes, each in its own disposable working folder),
///
/// stop one with `abort`, and observe that it retains partial output and
/// terminates while the other continues to completion.
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded record wait fails.
pub fn run_isolation_scenario(
    pi_bin: &Path,
    root: &Path,
    timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("isolation");
    let work_a = root.join("run-a-work");
    let work_b = root.join("run-b-work");
    std::fs::create_dir_all(&work_a)?;
    std::fs::create_dir_all(&work_b)?;

    let launch = vec!["--no-session".to_string()];
    let marker_a = format!("{LONG_RUN_MARKER_PREFIX} A");
    let marker_b = format!("{LONG_RUN_MARKER_PREFIX} B");

    let mut run_a = RunDriver::spawn(pi_bin, &work_a, &launch)?;
    let mut run_b = RunDriver::spawn(pi_bin, &work_b, &launch)?;
    run_a.send_prompt("prompt-a", &long_run_prompt(&marker_a))?;
    run_b.send_prompt("prompt-b", &long_run_prompt(&marker_b))?;

    // Wait for both runs to show user-visible output (bounded).
    // Waiting for streamed text or tool records — not just any activity —
    // guarantees the stop below has partial output to retain.
    let activity_deadline = Instant::now() + timeout.min(Duration::from_secs(120));
    let a_active = run_a.wait_until(activity_deadline, |driver| {
        driver.user_output() || driver.settled()
    })?;
    let b_active = run_b.wait_until(activity_deadline, |driver| {
        driver.user_output() || driver.settled()
    })?;
    let a_blocked = !a_active || (run_a.settled() && !run_a.user_output());
    let b_blocked = !b_active || (run_b.settled() && !run_b.user_output());
    report.check(
        "both runs started and showed user-visible output (text or tool activity)",
        !a_blocked && !b_blocked,
        format!(
            "A output = {a_active} (settled: {}), B output = {b_active} (settled: {})",
            run_a.settled(),
            run_b.settled()
        ),
    );
    if a_blocked || b_blocked {
        report.environment_blocked = true;
        report.notes.push(
            "environment blocked: a run produced no user-visible output within \
             the budget (or settled before any output), so cancellation with \
             partial output cannot be exercised"
                .into(),
        );
        let outcome_a = run_a.shutdown()?;
        let outcome_b = run_b.shutdown()?;
        report.notes.push(format!(
            "shutdowns: A exit {:?}, B exit {:?}",
            outcome_a.exit_code, outcome_b.exit_code
        ));
        return Ok(report);
    }

    // Stop run A while B is still running.
    let abort_sent_at = Instant::now();
    run_a.send_abort("abort-a")?;
    let abort_deadline = abort_sent_at + timeout.min(Duration::from_secs(90));
    let a_confirmed = run_a.wait_until(abort_deadline, |driver| {
        driver.settled() && !driver.abort_responses.is_empty()
    })?;
    // Post-abort barrier: drain B's buffered records so the growth count
    // below counts only records EMITTED after this barrier, not pre-abort
    // records that were merely still buffered. The barrier begins after
    // A's abort was sent, so any record received after a quiet drain was
    // emitted after the stop request.
    let b_disconnected = run_b.drain_quiet(Duration::from_millis(500))?;
    let b_labels_at_barrier = run_b.event_labels.len();

    report.check(
        "A: abort was confirmed (response + agent_settled observed)",
        a_confirmed,
        format!(
            "abort responses = {:?}, settled = {} (aborted: {:?})",
            run_a
                .abort_responses
                .iter()
                .map(|r| r.get("success"))
                .collect::<Vec<_>>(),
            run_a.settled(),
            run_a.settled_aborted
        ),
    );
    report.check(
        "A: cancellation is flagged as aborted in agent_settled",
        run_a.settled_aborted == Some(true),
        format!("agent_settled.aborted = {:?}", run_a.settled_aborted),
    );
    let partial = run_a.user_output();
    report.check(
        "A: partial output retained after the stop",
        partial,
        format!(
            "streamed {:?} chars, {} tool record(s) before the stop",
            run_a.streamed_text.chars().count(),
            run_a.tool_records.len()
        ),
    );
    report.notes.push(format!(
        "A: streamed text at stop: {:?}",
        truncate(&run_a.streamed_text, 300)
    ));
    if let Some(start) = run_a
        .tool_records
        .iter()
        .find(|record| record.get("type").and_then(Value::as_str) == Some("tool_execution_start"))
    {
        report.notes.push(format!(
            "A: tool call observed before the stop: {} args {}",
            start
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("<none>"),
            truncate(
                &start
                    .get("args")
                    .map_or_else(|| "<none>".to_string(), std::string::ToString::to_string),
                300
            )
        ));
    }

    let outcome_a = run_a.shutdown()?;
    // Orderly shutdown requires the child to EXIT with code 0. A signal
    // termination (exit code None + signal Some) is NOT an orderly shutdown:
    // it also covers the probe's own SIGKILL fallback when the 30s shutdown
    // times out, so the check must fail rather than mask that regression.
    let orderly_exit = outcome_a.exit_code == Some(0);
    report.check(
        "A: process terminated after the stop (orderly shutdown exit code 0 observed)",
        orderly_exit,
        format!(
            "exit code: {:?}, signal: {:?} (orderly shutdown requires exit 0; a \
             signal termination — e.g. the probe's SIGKILL after a 30s shutdown \
             timeout — fails this check), stderr tail: {:?}",
            outcome_a.exit_code, outcome_a.terminated_by_signal, outcome_a.stderr_tail
        ),
    );

    // B must have continued: it settles on its own, un-aborted, after A's
    // stop was requested (wall-clock ordering is externally observable).
    let b_deadline = Instant::now() + timeout;
    let b_settled = run_b.wait_until(b_deadline, RunDriver::settled)?;
    // Growth across the post-abort barrier = records emitted after A's stop
    // was requested (pre-abort buffered records were drained into the
    // barrier before counting).
    let b_emitted_after_barrier = run_b.event_labels.len().saturating_sub(b_labels_at_barrier);
    let b_continued = b_emitted_after_barrier > 0;
    report.check(
        "B: continued running after A's stop (events emitted after the post-abort barrier)",
        b_continued,
        format!(
            "B labels drained into the barrier: {b_labels_at_barrier} \
             (channel disconnected during drain: {b_disconnected}), \
             labels emitted after the barrier: {b_emitted_after_barrier} \
             (total: {})",
            run_b.event_labels.len()
        ),
    );
    report.check(
        "B: settled on its own with aborted = false",
        b_settled && run_b.settled_aborted == Some(false),
        format!(
            "settled = {b_settled} (aborted: {:?}), abort responses sent to B: {}",
            run_b.settled_aborted,
            run_b.abort_responses.len()
        ),
    );
    let b_marker = run_b
        .final_text
        .as_deref()
        .or(Some(run_b.streamed_text.as_str()))
        .is_some_and(|text| text.contains(&marker_b));
    report.check(
        "B: completed with its own marker (not truncated by A's stop)",
        b_marker,
        format!(
            "B final text: {:?}",
            truncate(
                run_b.final_text.as_deref().unwrap_or(&run_b.streamed_text),
                200
            )
        ),
    );
    report.notes.push(format!(
        "B settled {:.1}s after A's abort was sent",
        run_b
            .settled_at
            .map_or(-1.0, |at| at.duration_since(abort_sent_at).as_secs_f64())
    ));

    let outcome_b = run_b.shutdown()?;
    report.notes.push(format!(
        "B shutdown exit code: {:?}, signal: {:?}, stderr tail: {:?}",
        outcome_b.exit_code, outcome_b.terminated_by_signal, outcome_b.stderr_tail
    ));

    Ok(report)
}

// ---------------------------------------------------------------------------
// Scenario: stop confirmation and termination (C3.4, C3.3 quit evidence)
// ---------------------------------------------------------------------------

/// Runs the `stop-confirm` scenario: establish how cancellation and process
/// termination are confirmed, and simulate unconfirmed stops that the probe
/// must distinguish from a completed stop:
///
/// 1. confirmed stop: an active run stopped with `abort` yields an abort
///    response and `agent_settled` with `aborted: true`;
/// 2. idle abort: an `abort` on a session with no active run must NOT be
///    reported as a confirmed run cancellation (observed Pi 1.8.0: the idle
///    abort answers with a success response but emits no new `agent_settled`);
/// 3. dead process: a Pi process killed mid-run cannot confirm a stop
///    (transport failure / no response), which the probe distinguishes;
/// 4. termination: SIGTERM on an idle Pi process ends it (orderly shutdown
///    per docs/rpc.md), observed via process exit.
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded record wait fails.
pub fn run_stop_confirm_scenario(
    pi_bin: &Path,
    root: &Path,
    timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("stop-confirm");
    let work = root.join("stop-work");
    std::fs::create_dir_all(&work)?;

    let launch = vec!["--no-session".to_string()];
    let marker = format!("{LONG_RUN_MARKER_PREFIX} C");

    // 1. Confirmed stop of an active run.
    let mut run = RunDriver::spawn(pi_bin, &work, &launch)?;
    run.send_prompt("prompt-c", &long_run_prompt(&marker))?;
    let activity_deadline = Instant::now() + timeout.min(Duration::from_secs(120));
    let active = run.wait_until(activity_deadline, |driver| {
        driver.activity_observed() || driver.settled()
    })?;
    if !active {
        report.environment_blocked = true;
        report.notes.push(
            "environment blocked: no observable run activity; cancellation \
             confirmation cannot be exercised"
                .into(),
        );
        let outcome = run.shutdown()?;
        report
            .notes
            .push(format!("shutdown exit: {:?}", outcome.exit_code));
        return Ok(report);
    }
    run.send_abort("abort-c")?;
    let abort_deadline = Instant::now() + timeout.min(Duration::from_secs(90));
    let confirmed = run.wait_until(abort_deadline, |driver| {
        driver.settled() && !driver.abort_responses.is_empty()
    })?;
    let abort_success = run
        .abort_responses
        .last()
        .and_then(|response| response.get("success"))
        .and_then(Value::as_bool);
    report.check(
        "1. confirmed stop: abort response success + agent_settled(aborted=true)",
        confirmed && abort_success == Some(true) && run.settled_aborted == Some(true),
        format!(
            "abort response success = {abort_success:?}, settled = {} (aborted: {:?})",
            run.settled(),
            run.settled_aborted
        ),
    );
    report.notes.push(format!(
        "1. confirmation ordering: settled observed = {}, abort responses = {}; \
         the abort response arrives only after the session is idle (docs)",
        run.settled(),
        run.abort_responses.len()
    ));

    // 2. Idle abort: no active run, so a stop request cannot be a confirmed
    //    run cancellation. Observed Pi 1.8.0 behaviour (docs/rpc-commands.md
    //    "abort" plus a live experiment): an idle abort answers with a
    //    success response but emits NO new agent_settled record, while a
    //    confirmed cancellation (case 1) always emits a new agent_settled
    //    with aborted=true. The probe distinguishes the two by watching the
    //    settle count across the stop request, not the response alone.
    let settled_before_idle = run.settled_count;
    run.send_abort("abort-idle")?;
    // Bounded collection window: keep reading for the whole window so a late
    // settle — which would mean the idle stop WAS indistinguishable from a
    // cancellation — is still caught.
    let idle_deadline = Instant::now() + Duration::from_secs(15);
    let mut idle_abort_response: Option<Value> = None;
    let mut new_settled_after_idle = false;
    while Instant::now() < idle_deadline && !new_settled_after_idle {
        match run.recv(idle_deadline) {
            Ok(Some(_)) => {
                if run.settled_count > settled_before_idle {
                    new_settled_after_idle = true;
                } else if run
                    .abort_responses
                    .last()
                    .and_then(|response| response.get("id"))
                    .and_then(Value::as_str)
                    == Some("abort-idle")
                {
                    idle_abort_response = run.abort_responses.last().cloned();
                }
            }
            Ok(None) => break,
            Err(_) => break,
        }
    }
    let idle_success = idle_abort_response
        .as_ref()
        .and_then(|response| response.get("success"))
        .and_then(Value::as_bool);
    report.check(
        "2. idle abort is NOT reported as a confirmed run cancellation",
        idle_success == Some(true) && !new_settled_after_idle,
        format!(
            "idle abort response = {} (success = {idle_success:?}); new agent_settled \
             after the idle abort: {new_settled_after_idle} (settled count before = \
             {settled_before_idle}, after = {}); a confirmed cancellation (case 1) \
             emitted a new agent_settled with aborted=true, an idle stop only \
             answers the command",
            truncate(
                &idle_abort_response
                    .map_or_else(|| "<none>".to_string(), |response| response.to_string()),
                200
            ),
            run.settled_count
        ),
    );

    let outcome = run.shutdown()?;
    report.notes.push(format!(
        "1-2. process shutdown after stdin close: exit {:?}, signal {:?}",
        outcome.exit_code, outcome.terminated_by_signal
    ));

    // 3. Dead process: kill Pi mid-run; the stop can no longer be confirmed.
    let mut dying = RunDriver::spawn(pi_bin, &work, &launch)?;
    let marker_d = format!("{LONG_RUN_MARKER_PREFIX} D");
    dying.send_prompt("prompt-d", &long_run_prompt(&marker_d))?;
    let dying_deadline = Instant::now() + timeout.min(Duration::from_secs(120));
    let dying_active = dying.wait_until(dying_deadline, |driver| {
        driver.activity_observed() || driver.settled()
    })?;
    if dying_active {
        dying.kill()?;
        // Give the OS a moment, then attempt the stop: the transport must
        // report failure (write error or disconnect), never a confirmation.
        std::thread::sleep(Duration::from_millis(500));
        let send_result = dying.send_abort("abort-d");
        let mut confirmed_after_death = false;
        if send_result.is_ok() {
            let probe_deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match dying.recv(probe_deadline) {
                    Ok(Some(_)) => {
                        if dying.settled_aborted == Some(true) {
                            confirmed_after_death = true;
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
        report.check(
            "3. dead process: stop is distinguishable as UNCONFIRMED",
            send_result.is_err() || !confirmed_after_death,
            match &send_result {
                Err(err) => format!("abort write failed after process death: {err}"),
                Ok(()) => format!(
                    "abort write accepted but no confirmation observed \
                     (confirmed_after_death = {confirmed_after_death}); the probe \
                     must keep the run visible and allow retry rather than report \
                     a completed stop"
                ),
            },
        );
        let _ = dying.shutdown();
    } else {
        report.environment_blocked = true;
        report.notes.push(
            "environment blocked: dead-process simulation skipped; no observable \
             run activity"
                .into(),
        );
        let _ = dying.shutdown();
    }

    // 4. Termination: SIGTERM on an idle Pi process ends it (docs/rpc.md:
    //    SIGTERM and SIGHUP start an orderly shutdown).
    let mut idle = RunDriver::spawn(pi_bin, &work, &launch)?;
    let pid = idle.pid();
    let term = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .output();
    let term_ok = term.as_ref().is_ok_and(|output| output.status.success());
    let mut exited = false;
    let mut exit_signal = None;
    if term_ok {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            match idle.process.child.try_wait() {
                Ok(Some(status)) => {
                    exited = true;
                    exit_signal = cfg!(unix).then(|| signal_of(&status));
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(err) => {
                    report.notes.push(format!("try_wait error: {err}"));
                    break;
                }
            }
        }
    }
    report.check(
        "4. SIGTERM terminates an idle Pi process (termination confirmed by exit)",
        term_ok && exited,
        format!(
            "kill -TERM {pid}: signal delivery = {term_ok}, process exited = {exited}, \
             terminating signal = {exit_signal:?}"
        ),
    );
    if !exited {
        let _ = idle.shutdown();
    }

    report.notes.push(
        "quit prerequisites/limitations (docs/rpc.md 'Shutdown', observed here): \
         closing stdin, SIGTERM, or SIGHUP starts an orderly shutdown; Pi disposes \
         the active runtime and waits for pending work to finish before exiting; \
         a second signal exits at once; an extension can request shutdown via \
         ctx.shutdown(); clients must still handle unexpected exits. Observed: \
         stdin close and SIGTERM both ended the process within the bounded waits."
            .into(),
    );

    report.notes.push(
        "abort/cancellation semantics observed (Pi 1.8.0, docs/rpc-commands.md \
         'abort' + live runs): abort on an ACTIVE run answers only after the \
         session is idle, with a new agent_settled(aborted=true); abort on an \
         IDLE session answers success:true with no new agent_settled; abort on a \
         DEAD process cannot be answered at all (broken pipe / stdout \
         disconnect). A client confirms a cancellation by the new settle record, \
         not by the response alone."
            .into(),
    );

    Ok(report)
}
