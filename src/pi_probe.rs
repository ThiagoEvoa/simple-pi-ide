//! SPI-003 development probe — verify installed Pi discovery and basic
//! streaming (dev-only spike).
//!
//! This module exists solely to validate, on real macOS with the actual
//! installed Pi, that a Rust process can: discover the `pi` executable,
//! launch it in RPC mode (`pi --mode rpc`) inside a disposable working
//! directory, send one harmless prompt, and stream the session events to
//! completion. It also runs the same prompt through the one-shot JSON CLI
//! (`pi --mode json`) so the probe's visible response can be compared with
//! the Pi CLI.
//!
//! Nothing here is wired into the production app (`src/main.rs`); it is a
//! spike, not a product feature. See issue #4 (SPI-003).

// Dev-only probe (strict-lint policy: see the [lints] table in Cargo.toml):
// probe scenarios are deliberately single long functions.
#![allow(clippy::too_many_lines)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

/// Marker expected in the harmless probe prompt's response.
pub const PROMPT_MARKER: &str = "SPI-003 PROBE OK";
/// The harmless default prompt sent by the probe (and by the CLI comparison).
pub const DEFAULT_PROMPT: &str = "Reply with exactly this line and nothing else: SPI-003 PROBE OK";

/// Command ID used for the probe's `get_state` command.
const STATE_COMMAND_ID: &str = "probe-state-1";
/// Command ID used for the probe's `prompt` command.
const PROMPT_COMMAND_ID: &str = "probe-prompt-1";

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// Discover the `pi` executable by scanning `PATH` for the first file named
/// `pi` that is both a regular file and has the executable bit set.
///
/// Returns `None` when Pi is unavailable — the same externally observable
/// condition the IDE would face.
#[must_use]
pub fn discover_pi() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("pi"))
        .find(|candidate| {
            candidate
                .metadata()
                .is_ok_and(|m| m.is_file() && is_executable(&m))
        })
}

/// Returns true when the file metadata indicates the executable bit is set
/// (Unix) or the file is a regular file (non-Unix fallback).
#[cfg(unix)]
fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    true
}

/// Run `<pi> --version` and return the trimmed version string.
///
/// # Errors
/// Starting or waiting for the Pi process fails.
pub fn pi_version(pi_bin: &Path) -> std::io::Result<String> {
    let output = Command::new(pi_bin).arg("--version").output()?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

// ---------------------------------------------------------------------------
// JSONL process plumbing
// ---------------------------------------------------------------------------

/// A spawned Pi process with its stdout split into LF-terminated JSONL
/// records on one channel and stderr diagnostics on another. Both pipes are
/// drained continuously by reader threads so a full pipe cannot stall Pi.
pub(crate) struct JsonlProcess {
    pub(crate) child: Child,
    pub(crate) stdout_lines: mpsc::Receiver<String>,
    pub(crate) stderr_lines: mpsc::Receiver<String>,
}

/// Spawns `pi` with `args` in `cwd`, wiring piped stdio. `null_stdin` gives
/// the child a closed stdin (used for the one-shot JSON CLI mode).
pub(crate) fn spawn_jsonl(
    pi_bin: &Path,
    cwd: &Path,
    args: &[&str],
    null_stdin: bool,
) -> std::io::Result<JsonlProcess> {
    let mut command = Command::new(pi_bin);
    command
        .current_dir(cwd)
        .args(args)
        .stdin(if null_stdin {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn()?;
    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take().expect("stderr was piped");
    let stdin = child.stdin.take();

    let (stdout_tx, stdout_rx) = mpsc::channel();
    thread::spawn(move || {
        // Strict JSONL framing: split only on LF (docs/json.md).
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = String::from_utf8_lossy(&line)
                        .trim_end_matches('\n')
                        .to_string();
                    if !trimmed.is_empty() && stdout_tx.send(trimmed).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let (stderr_tx, stderr_rx) = mpsc::channel();
    thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if stderr_tx.send(line.trim_end().to_string()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    // Keep stdin alive in the process record; the caller drops it (or it is
    // dropped with the process) to request Pi's orderly shutdown.
    let mut child = child;
    child.stdin = stdin;
    Ok(JsonlProcess {
        child,
        stdout_lines: stdout_rx,
        stderr_lines: stderr_rx,
    })
}

/// Extracts concatenated text content from a session message value
/// (`content` may be a plain string or an array of content blocks).
pub fn message_text(message: &Value) -> Option<String> {
    match message.get("content")? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let mut text = String::new();
            for block in blocks {
                if block.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(part) = block.get("text").and_then(Value::as_str)
                {
                    text.push_str(part);
                }
            }
            Some(text)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// RPC-mode probe
// ---------------------------------------------------------------------------

/// Options for one RPC-mode probe run.
pub struct RpcProbeOptions<'a> {
    /// Path to the discovered `pi` executable.
    pub pi_bin: &'a Path,
    /// Disposable working directory Pi is launched in.
    pub cwd: &'a Path,
    /// The harmless prompt to send.
    pub prompt: &'a str,
    /// Optional isolated Pi agent directory (`--agent-dir`), used to
    /// exercise the unusable-provider fixture.
    pub agent_dir: Option<&'a Path>,
    /// Overall wall-clock budget for the streamed run.
    pub timeout: Duration,
}

/// Externally observable results of one RPC-mode probe run.
pub struct RpcProbeReport {
    /// Launch arguments passed to `pi`.
    pub launch_args: Vec<String>,
    /// Ordered observed record labels (top-level `type`, plus the nested
    /// `assistantMessageEvent` type for `message_update`).
    pub observed_events: Vec<String>,
    /// `success` of the response to the probe's `prompt` command.
    pub prompt_success: Option<bool>,
    /// `data.disposition` of that response ("started", "queued", "handled").
    pub prompt_disposition: Option<String>,
    /// `data` of the `get_state` response (model, thinking level, session).
    pub state: Option<Value>,
    /// Assistant text accumulated from `message_update` `text_delta` records.
    pub streamed_text: String,
    /// Authoritative final assistant message (from `message_end`), if any.
    pub final_message: Option<Value>,
    /// `stopReason` of that final message.
    pub stop_reason: Option<String>,
    /// Actionable error notes captured from failed responses and error
    /// events. Never contains credentials.
    pub error_notes: Vec<String>,
    /// Whether `agent_settled` was observed within the timeout.
    pub settled: bool,
    /// `aborted` flag of `agent_settled`, when observed.
    pub aborted: Option<bool>,
    /// Exit code of the `pi` process after stdin close, if observed.
    pub exit_code: Option<i32>,
    /// Tail of stderr diagnostics.
    pub stderr_tail: Vec<String>,
    /// Wall-clock duration of the run.
    pub elapsed: Duration,
}

/// Launches Pi in RPC mode, sends `get_state` and one `prompt` command, and
/// streams records until `agent_settled` (or the timeout). Closes stdin
/// afterwards to request Pi's orderly shutdown.
///
/// # Errors
/// Starting Pi, writing commands, or waiting for the child process fails.
pub fn run_rpc_probe(opts: &RpcProbeOptions<'_>) -> std::io::Result<RpcProbeReport> {
    let mut launch_args: Vec<String> = vec![
        "--mode".into(),
        "rpc".into(),
        "--no-session".into(),
        "--no-tools".into(),
    ];
    if let Some(agent_dir) = opts.agent_dir {
        launch_args.push("--agent-dir".into());
        launch_args.push(agent_dir.display().to_string());
    }

    let start = Instant::now();
    let arg_refs: Vec<&str> = launch_args.iter().map(String::as_str).collect();
    let mut process = spawn_jsonl(opts.pi_bin, opts.cwd, &arg_refs, false)?;

    // Send the probe commands immediately, keeping stdin open until the run
    // settles. Stdout is buffered by the pipe, so records emitted before the
    // read loop starts are not lost.
    if let Some(stdin) = process.child.stdin.as_mut() {
        writeln!(
            stdin,
            "{{\"id\":\"{STATE_COMMAND_ID}\",\"type\":\"get_state\"}}"
        )?;
        let prompt = serde_json::to_string(&serde_json::json!({
            "id": PROMPT_COMMAND_ID,
            "type": "prompt",
            "message": opts.prompt,
        }))?;
        writeln!(stdin, "{prompt}")?;
        stdin.flush()?;
    }

    let mut report = RpcProbeReport {
        launch_args,
        observed_events: Vec::new(),
        prompt_success: None,
        prompt_disposition: None,
        state: None,
        streamed_text: String::new(),
        final_message: None,
        stop_reason: None,
        error_notes: Vec::new(),
        settled: false,
        aborted: None,
        exit_code: None,
        stderr_tail: Vec::new(),
        elapsed: Duration::ZERO,
    };

    let deadline = start + opts.timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let line = match process.stdout_lines.recv_timeout(remaining) {
            Ok(line) => line,
            Err(_) => break,
        };
        let value: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => {
                report
                    .error_notes
                    .push(format!("unparseable record: {line}"));
                continue;
            }
        };
        let record_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("<missing>")
            .to_string();

        match record_type.as_str() {
            "response" => {
                let command = value.get("command").and_then(Value::as_str);
                let id = value.get("id").and_then(Value::as_str);
                match (command, id) {
                    (Some("prompt"), Some(PROMPT_COMMAND_ID)) => {
                        report.prompt_success = value.get("success").and_then(Value::as_bool);
                        report.prompt_disposition = value
                            .get("data")
                            .and_then(|data| data.get("disposition"))
                            .and_then(Value::as_str)
                            .map(String::from);
                        if report.prompt_success == Some(false) {
                            report.error_notes.push(format!(
                                "prompt command rejected: {}",
                                value
                                    .get("error")
                                    .and_then(Value::as_str)
                                    .unwrap_or("<no error>")
                            ));
                        }
                    }
                    (Some("get_state"), Some(STATE_COMMAND_ID)) => {
                        report.state = value.get("data").cloned();
                    }
                    _ => {
                        if value.get("success") == Some(&Value::Bool(false)) {
                            report.error_notes.push(format!(
                                "response failure ({command:?}): {}",
                                value
                                    .get("error")
                                    .and_then(Value::as_str)
                                    .unwrap_or("<none>")
                            ));
                        }
                    }
                }
            }
            "message_update" => {
                let update = value.get("assistantMessageEvent");
                let nested = update
                    .and_then(|update| update.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("<missing>");
                if nested == "text_delta"
                    && let Some(delta) = update
                        .and_then(|update| update.get("delta"))
                        .and_then(Value::as_str)
                {
                    report.streamed_text.push_str(delta);
                }
                if nested == "error" {
                    report.error_notes.push(format!(
                        "assistant message_update error: {}",
                        update
                            .and_then(|update| update.get("error"))
                            .and_then(Value::as_str)
                            .unwrap_or("<none>")
                    ));
                }
                report
                    .observed_events
                    .push(format!("message_update/{nested}"));
            }
            "message_end" => {
                let message = value.get("message");
                if message.and_then(|m| m.get("role")).and_then(Value::as_str) == Some("assistant")
                {
                    report.final_message = message.cloned();
                    report.stop_reason = message
                        .and_then(|m| m.get("stopReason"))
                        .and_then(Value::as_str)
                        .map(String::from);
                    if report.stop_reason.as_deref() == Some("error") {
                        let detail = message
                            .and_then(|m| m.get("errorMessage"))
                            .and_then(Value::as_str)
                            .map(String::from)
                            .or_else(|| message.and_then(message_text))
                            .unwrap_or_else(|| "<no error detail>".to_string());
                        report.error_notes.push(format!(
                            "assistant message ended with error stopReason: {detail}"
                        ));
                    }
                }
                report.observed_events.push(record_type);
            }
            "auto_retry_start" => {
                if let Some(error) = value.get("errorMessage").and_then(Value::as_str) {
                    report
                        .error_notes
                        .push(format!("auto retry after error: {error}"));
                }
                report.observed_events.push(record_type);
            }
            "auto_retry_end" => {
                if value.get("success") == Some(&Value::Bool(false)) {
                    report.error_notes.push(format!(
                        "auto retry exhausted: {}",
                        value
                            .get("finalError")
                            .and_then(Value::as_str)
                            .unwrap_or("<no final error>")
                    ));
                }
                report.observed_events.push(record_type);
            }
            "agent_settled" => {
                report.aborted = value.get("aborted").and_then(Value::as_bool);
                report.settled = true;
                report.observed_events.push(record_type);
                break;
            }
            other => report.observed_events.push(other.to_string()),
        }
    }

    report.elapsed = start.elapsed();

    // Orderly shutdown: dropping the child's stdin closes it (docs/rpc.md),
    // then wait for the process to exit with a bounded timeout so a hung
    // Pi cannot stall the probe indefinitely.
    drop(process.child.stdin.take());
    let status = wait_child_with_timeout(&mut process.child, Duration::from_secs(30))?;
    report.exit_code = status.code();
    report.stderr_tail = process.stderr_lines.try_collect_tail(20);
    Ok(report)
}

// ---------------------------------------------------------------------------
// JSON CLI comparison
// ---------------------------------------------------------------------------

/// Externally observable results of one `pi --mode json` CLI run.
pub struct JsonCliReport {
    /// Launch arguments passed to `pi`.
    pub launch_args: Vec<String>,
    /// The session header record (type "session"), when observed.
    pub session: Option<Value>,
    /// Ordered observed record labels.
    pub observed_events: Vec<String>,
    /// Authoritative final assistant text (from `message_end`), if any.
    pub final_text: Option<String>,
    /// `stopReason` of that final message.
    pub stop_reason: Option<String>,
    /// Actionable error notes. Never contains credentials.
    pub error_notes: Vec<String>,
    /// Exit code of the `pi` process.
    pub exit_code: Option<i32>,
    /// Tail of stderr diagnostics.
    pub stderr_tail: Vec<String>,
    /// Wall-clock duration of the run.
    pub elapsed: Duration,
}

/// Runs the same harmless prompt through the one-shot JSON CLI mode for
/// comparison with the RPC probe (`pi --mode json -- <prompt>`).
///
/// # Errors
/// Starting or waiting for the Pi process fails.
pub fn run_json_cli(
    pi_bin: &Path,
    cwd: &Path,
    prompt: &str,
    agent_dir: Option<&Path>,
    timeout: Duration,
) -> std::io::Result<JsonCliReport> {
    let mut launch_args: Vec<String> = vec![
        "--mode".into(),
        "json".into(),
        "--no-session".into(),
        "--no-tools".into(),
    ];
    if let Some(agent_dir) = agent_dir {
        launch_args.push("--agent-dir".into());
        launch_args.push(agent_dir.display().to_string());
    }
    launch_args.push("--".into());
    launch_args.push(prompt.into());

    let start = Instant::now();
    let arg_refs: Vec<&str> = launch_args.iter().map(String::as_str).collect();
    let mut process = spawn_jsonl(pi_bin, cwd, &arg_refs, true)?;

    let mut report = JsonCliReport {
        launch_args,
        session: None,
        observed_events: Vec::new(),
        final_text: None,
        stop_reason: None,
        error_notes: Vec::new(),
        exit_code: None,
        stderr_tail: Vec::new(),
        elapsed: Duration::ZERO,
    };

    let deadline = start + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let line = match process.stdout_lines.recv_timeout(remaining) {
            Ok(line) => line,
            // Channel disconnects when the reader thread hits EOF (process
            // exit), which is the normal end of the JSON-mode stream.
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => break,
        };
        let value: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => {
                report
                    .error_notes
                    .push(format!("unparseable record: {line}"));
                continue;
            }
        };
        let record_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("<missing>")
            .to_string();
        match record_type.as_str() {
            "session" => report.session = Some(value),
            "message_update" => {
                let nested = value
                    .get("assistantMessageEvent")
                    .and_then(|update| update.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("<missing>");
                if nested == "error" {
                    report.error_notes.push(format!(
                        "assistant message_update error: {}",
                        value
                            .get("assistantMessageEvent")
                            .and_then(|update| update.get("error"))
                            .and_then(Value::as_str)
                            .unwrap_or("<none>")
                    ));
                }
                report
                    .observed_events
                    .push(format!("message_update/{nested}"));
            }
            "message_end" => {
                let message = value.get("message");
                if message.and_then(|m| m.get("role")).and_then(Value::as_str) == Some("assistant")
                {
                    report.final_text = message.and_then(message_text);
                    report.stop_reason = message
                        .and_then(|m| m.get("stopReason"))
                        .and_then(Value::as_str)
                        .map(String::from);
                    if report.stop_reason.as_deref() == Some("error") {
                        let detail = message
                            .and_then(|m| m.get("errorMessage"))
                            .and_then(Value::as_str)
                            .map(String::from)
                            .or_else(|| message.and_then(message_text))
                            .unwrap_or_else(|| "<no error detail>".to_string());
                        report.error_notes.push(format!(
                            "assistant message ended with error stopReason: {detail}"
                        ));
                    }
                }
                report.observed_events.push(record_type);
            }
            "auto_retry_start" => {
                if let Some(error) = value.get("errorMessage").and_then(Value::as_str) {
                    report
                        .error_notes
                        .push(format!("auto retry after error: {error}"));
                }
                report.observed_events.push(record_type);
            }
            "auto_retry_end" => {
                if value.get("success") == Some(&Value::Bool(false)) {
                    report.error_notes.push(format!(
                        "auto retry exhausted: {}",
                        value
                            .get("finalError")
                            .and_then(Value::as_str)
                            .unwrap_or("<no final error>")
                    ));
                }
                report.observed_events.push(record_type);
            }
            other => report.observed_events.push(other.to_string()),
        }
    }

    report.elapsed = start.elapsed();
    let status = wait_child_with_timeout(&mut process.child, Duration::from_secs(30))?;
    report.exit_code = status.code();
    report.stderr_tail = process.stderr_lines.try_collect_tail(20);
    Ok(report)
}

/// Small helper: drains up to `limit` buffered stderr lines from a receiver
/// that is no longer being listened to (best-effort, non-blocking).
trait TryCollectTail {
    fn try_collect_tail(self, limit: usize) -> Vec<String>;
}

impl TryCollectTail for mpsc::Receiver<String> {
    fn try_collect_tail(self, limit: usize) -> Vec<String> {
        let mut lines = Vec::new();
        while let Ok(line) = self.try_recv() {
            lines.push(line);
            if lines.len() >= limit {
                break;
            }
        }
        lines
    }
}

/// Waits for `child` to exit, polling with a bounded timeout. If the child
/// does not exit within `timeout`, it is killed and its exit status returned.
/// This prevents a hung Pi shutdown from blocking the probe indefinitely.
pub(crate) fn wait_child_with_timeout(
    child: &mut Child,
    timeout: Duration,
) -> std::io::Result<std::process::ExitStatus> {
    let poll_interval = Duration::from_millis(50);
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() >= timeout {
            child.kill()?;
            return child.wait();
        }
        thread::sleep(poll_interval);
    }
}

/// Creates a disposable working directory containing a sentinel file, and
/// returns its path. Used by the probe binary so both Pi runs share one
/// observed working folder.
///
/// # Errors
/// Creating the workspace directory or sentinel file fails.
pub fn create_disposable_workspace() -> std::io::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("spi-003-probe-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("probe-sentinel.txt"),
        "spi-003 disposable probe workspace\n",
    )?;
    Ok(dir)
}
