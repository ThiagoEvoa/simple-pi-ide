//! SPI-007 development probe — decide the CLI-to-IDE session handoff
//! (dev-only spike).
//!
//! This module exists solely to answer, on real macOS with the actual
//! installed Pi, one question the IDE must settle before it can safely
//! reopen a chat: **does the supported Pi interface provide a trustworthy
//! indication that another Pi process already owns a session?**
//!
//! Two scenarios provide the evidence:
//!
//! - `owner-detection`: leave one Pi process (the "owner") holding a
//!   session open, then attempt to resume the same session through a
//!   second Pi process **without appending a competing turn** (the second
//!   process only reads `get_state`). The scenario records whether any
//!   ownership signal exists — a lock/marker file in the session store, an
//!   ownership rejection from the second open, or an owner/pid/lock field
//!   in `get_state` — and whether the read-only second open left the
//!   session file unchanged.
//! - `handoff`: exercise the documented **close-one-before-opening**
//!   handoff. One process records a turn, is closed through its orderly
//!   stdin shutdown, and a successor resumes the same session. The scenario
//!   verifies the successor reports the same session identity, the prior
//!   history is intact, a new sequential turn succeeds, and the on-disk
//!   session file stays intact and valid.
//!
//! # What this probe deliberately does NOT do
//!
//! It never writes to a session from two processes at once. In
//! `owner-detection` the second process is read-only (`get_state` only, no
//! `prompt`); in `handoff` the owner is fully closed before the successor
//! writes. **Concurrent writing is not claimed safe.** The absence of owner
//! detection is precisely why the IDE must serialize ownership with the
//! close-one-before-opening handoff rather than rely on Pi to reject a
//! competing open.
//!
//! Nothing here is wired into the production app (`src/main.rs`); it is a
//! spike, not a product feature. See issue #6 (SPI-007). The plumbing
//! patterns (discovery, RPC session driver, JSONL fixtures) are reused from
//! the SPI-003 probe ([`crate::pi_probe`]) and the SPI-004 probe
//! ([`crate::session_probe`]).

// Dev-only probe (strict-lint policy: see the [lints] table in Cargo.toml):
// probe scenarios are deliberately single long functions.
#![allow(clippy::too_many_lines)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::session_probe::{self, RpcCommand, RpcSession};

/// Prefix of the harmless prompts sent by this probe's turns.
pub const TURN_PROMPT_PREFIX: &str = "SPI-007";

// ---------------------------------------------------------------------------
// Checks and scenario reports (local to this probe, SPI-003/004/006 pattern)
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
    /// Scenario name ("owner-detection", "handoff").
    pub name: String,
    /// Ordered checks with their evidence.
    pub checks: Vec<Check>,
    /// Free-form observations (raw response shapes, store layout, ...).
    pub notes: Vec<String>,
    /// True when the scenario could not be fully exercised because of the
    /// environment (no Pi models, ...) rather than a product behaviour
    /// failure.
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
// Disposable fixtures and small helpers
// ---------------------------------------------------------------------------

/// Builds the harmless prompt for turn `n` (marker: `SPI-007 TURN <n> OK`).
#[must_use]
pub fn turn_prompt(n: u32) -> String {
    format!("Reply with exactly this line and nothing else: {TURN_PROMPT_PREFIX} TURN {n} OK")
}

/// Creates a disposable probe root under the system temp dir named
/// `spi-007-<pid>-<nanos>`.
///
/// # Errors
/// Creating the probe directory fails.
pub fn create_probe_root() -> std::io::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("spi-007-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Lists every entry name directly inside `dir` (including hidden entries
/// and subdirectories), sorted for deterministic reporting.
fn list_entry_names(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    Ok(names)
}

/// Counts the non-empty lines (JSONL entries) in a session file.
fn count_jsonl_lines(path: &Path) -> std::io::Result<usize> {
    let content = std::fs::read_to_string(path)?;
    Ok(content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count())
}

/// Counts the models offered by a `get_available_models` response (tolerates
/// a bare array or an object wrapping the list under `models`).
fn model_count(models_response: &Value) -> usize {
    match models_response.get("data") {
        Some(Value::Array(items)) => items.len(),
        Some(Value::Object(map)) => map
            .get("models")
            .and_then(Value::as_array)
            .map_or(0, std::vec::Vec::len),
        _ => 0,
    }
}

/// Returns the keys of a `get_state` `data` object that look like an
/// ownership/locking indicator (`owner`, `pid`, `lock`, `holder`,
/// `process`, `owned`). An empty result means `get_state` exposes no
/// ownership field.
fn owner_like_fields(state: &Value) -> Vec<String> {
    match state.as_object() {
        None => Vec::new(),
        Some(map) => map
            .keys()
            .filter(|key| {
                let lower = key.to_lowercase();
                lower.contains("owner")
                    || lower.contains("pid")
                    || lower.contains("lock")
                    || lower.contains("holder")
                    || lower.contains("process")
                    || lower.contains("owned")
            })
            .cloned()
            .collect(),
    }
}

/// Truncates `text` to `limit` characters for report details.
fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        let truncated: String = text.chars().take(limit).collect();
        format!("{truncated}…")
    }
}

// ---------------------------------------------------------------------------
// Scenario: owner detection (is there a trustworthy "already open" signal?)
// ---------------------------------------------------------------------------

/// Runs the `owner-detection` scenario. One Pi process (the owner) holds a
/// session open after recording one harmless turn. While the owner is open,
/// the scenario records:
///
/// 1. whether any lock/ownership marker file appears in the session store;
/// 2. whether a second Pi process can resume the same session through
///    `--session` **without an ownership rejection** (it only reads
///    `get_state`; no competing turn is appended);
/// 3. whether `get_state` exposes an owner/pid/lock field; and
/// 4. whether the read-only second open left the session file unchanged.
///
/// Together these answer whether the supported Pi interface gives the IDE a
/// trustworthy indication that another process owns the session.
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded command wait fails.
pub fn run_owner_detection_scenario(
    pi_bin: &Path,
    root: &Path,
    command_timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("owner-detection");
    let work = root.join("owner-work");
    let sessions = root.join("owner-sessions");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&sessions)?;

    let launch = vec![
        "--no-tools".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
    ];
    let mut owner = RpcSession::spawn(pi_bin, &work, &launch, command_timeout)?;

    // A turn requires a working model; block honestly when none is offered.
    let models = owner.send(&RpcCommand::new("models", "get_available_models"))?;
    let models_available = model_count(&models);
    if models_available == 0 {
        report.environment_blocked = true;
        report.notes.push(
            "environment blocked: no models offered; cannot record a turn to create a session \
             file"
                .into(),
        );
        let outcome = owner.shutdown()?;
        report.notes.push(format!(
            "owner shutdown exit code: {:?}, stderr tail: {:?}",
            outcome.exit_code, outcome.stderr_tail
        ));
        return Ok(report);
    }

    // Record one harmless turn so the session JSONL is written on disk.
    let turn = owner.send(&RpcCommand::with_fields(
        "prompt-1",
        "prompt",
        json!({"message": turn_prompt(1)}),
    ))?;
    let turn_ok = turn.get("success") == Some(&Value::Bool(true)) && owner.settled;
    report.check(
        "owner recorded a turn so the session file exists",
        turn_ok,
        format!(
            "prompt success = {:?}, settled = {}",
            turn.get("success"),
            owner.settled
        ),
    );
    if !turn_ok {
        report.environment_blocked = true;
        report.notes.push(format!(
            "environment blocked: the owner's probe turn did not settle (error notes: {:?}); \
             the handoff scenario cannot be exercised",
            owner.error_notes
        ));
        let outcome = owner.shutdown()?;
        report.notes.push(format!(
            "owner shutdown exit code: {:?}, stderr tail: {:?}",
            outcome.exit_code, outcome.stderr_tail
        ));
        return Ok(report);
    }

    let state_resp = owner.send(&RpcCommand::new("state-1", "get_state"))?;
    let state = state_resp.get("data").cloned().unwrap_or(Value::Null);
    let session_file = state
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let session_id = state
        .get("sessionId")
        .and_then(Value::as_str)
        .map(String::from);
    report.notes.push(format!(
        "owner get_state: {}",
        truncate(&state_resp.to_string(), 1500)
    ));
    let Some(session_file) = session_file else {
        report.environment_blocked = true;
        report
            .notes
            .push("environment blocked: the owner's get_state reported no sessionFile".into());
        let outcome = owner.shutdown()?;
        report.notes.push(format!(
            "owner shutdown exit code: {:?}, stderr tail: {:?}",
            outcome.exit_code, outcome.stderr_tail
        ));
        return Ok(report);
    };

    // (1) Lock/ownership marker files in the session store while open.
    let entries = list_entry_names(&sessions)?;
    let session_names: Vec<String> = entries
        .iter()
        .filter(|name| session_probe::looks_like_session_file_name(name))
        .cloned()
        .collect();
    let other_names: Vec<String> = entries
        .iter()
        .filter(|name| !session_probe::looks_like_session_file_name(name))
        .cloned()
        .collect();
    report.notes.push(format!(
        "session store entries while the owner is open: {entries:?}"
    ));
    report.check(
        "owner-open: no lock or ownership marker file in the session store",
        other_names.is_empty(),
        format!("non-session entries: {other_names:?} (session files: {session_names:?})"),
    );

    // (3) owner/pid/lock fields exposed by get_state.
    let owner_fields = owner_like_fields(&state);
    let state_keys: Vec<String> = state
        .as_object()
        .map_or_default(|map| map.keys().cloned().collect());
    report.check(
        "owner-open: get_state exposes no owner/pid/lock field",
        owner_fields.is_empty(),
        format!("get_state keys: {state_keys:?}; owner-like keys: {owner_fields:?}"),
    );

    // (2)+(4) A second process resumes the same session read-only while the
    // owner is still open. No prompt is sent, so no competing turn is
    // appended; the session file line count is compared before/after.
    let lines_before = count_jsonl_lines(&session_file)?;
    let resume_launch = vec![
        "--no-tools".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
        "--session".into(),
        session_file.display().to_string(),
    ];
    let mut second = match RpcSession::spawn(pi_bin, &work, &resume_launch, command_timeout) {
        Ok(session) => session,
        Err(err) => {
            report.check(
                "owner-open: second Pi process could be spawned",
                false,
                format!("spawn failed: {err}"),
            );
            let outcome = owner.shutdown()?;
            report.notes.push(format!(
                "owner shutdown exit code: {:?}, stderr tail: {:?}",
                outcome.exit_code, outcome.stderr_tail
            ));
            return Ok(report);
        }
    };
    let second_resp = second.send(&RpcCommand::new("state-2", "get_state"))?;
    let second_success = second_resp.get("success") == Some(&Value::Bool(true));
    let second_session_id = second_resp
        .get("data")
        .and_then(|data| data.get("sessionId"))
        .and_then(Value::as_str);
    report.notes.push(format!(
        "second get_state: {}",
        truncate(&second_resp.to_string(), 1500)
    ));
    if !second.error_notes.is_empty() {
        report.notes.push(format!(
            "second process error notes: {:?}",
            second.error_notes
        ));
    }
    report.check(
        "owner-open: second Pi process resumed the same session without an ownership rejection",
        second_success && second_session_id == session_id.as_deref(),
        format!(
            "second success = {:?}, second sessionId = {second_session_id:?} \
             (owner sessionId = {session_id:?})",
            second_resp.get("success")
        ),
    );

    let lines_after = count_jsonl_lines(&session_file)?;
    report.check(
        "owner-open: read-only second open left the session file unchanged",
        lines_after == lines_before,
        format!(
            "session file lines before second open: {lines_before}, after: {lines_after} \
             (second process sent only get_state, no prompt)"
        ),
    );

    // Orderly shutdown of the second process, then the owner.
    let second_outcome = second.shutdown()?;
    report.notes.push(format!(
        "second shutdown exit code: {:?}, stderr tail: {:?}",
        second_outcome.exit_code, second_outcome.stderr_tail
    ));
    let owner_outcome = owner.shutdown()?;
    report.notes.push(format!(
        "owner shutdown exit code: {:?}, stderr tail: {:?}",
        owner_outcome.exit_code, owner_outcome.stderr_tail
    ));

    report.notes.push(
        "conclusion basis: an empty non-session entry list, a successful second open, an \
         empty owner-like field list, and an unchanged file together show the supported \
         interface offers no trustworthy 'already open' signal. This probe never wrote to \
         the session from two processes at once; concurrent writing is NOT claimed safe."
            .into(),
    );
    Ok(report)
}

// ---------------------------------------------------------------------------
// Scenario: close-one-before-opening handoff
// ---------------------------------------------------------------------------

/// Runs the `handoff` scenario: the documented **close-one-before-opening**
/// handoff.
///
/// The owner records one turn and is closed through its orderly stdin shutdown;
/// a successor then resumes the same session. The scenario verifies the
/// successor reports the same session identity, the prior history is intact, a
/// new sequential turn succeeds, and the on-disk session file stays intact and
/// valid. The owner is fully closed before the successor writes, so this is a
/// sequential handoff, never a concurrent write.
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded command wait fails.
pub fn run_handoff_scenario(
    pi_bin: &Path,
    root: &Path,
    command_timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("handoff");
    let work = root.join("handoff-work");
    let sessions = root.join("handoff-sessions");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&sessions)?;

    let launch = vec![
        "--no-tools".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
    ];
    let mut owner = RpcSession::spawn(pi_bin, &work, &launch, command_timeout)?;

    let models = owner.send(&RpcCommand::new("models", "get_available_models"))?;
    if model_count(&models) == 0 {
        report.environment_blocked = true;
        report
            .notes
            .push("environment blocked: no models offered; cannot record a turn".into());
        let outcome = owner.shutdown()?;
        report.notes.push(format!(
            "owner shutdown exit code: {:?}, stderr tail: {:?}",
            outcome.exit_code, outcome.stderr_tail
        ));
        return Ok(report);
    }

    // The owner records turn 1 and reports its session identity.
    let turn1 = owner.send(&RpcCommand::with_fields(
        "prompt-1",
        "prompt",
        json!({"message": turn_prompt(1)}),
    ))?;
    report.check(
        "handoff: owner recorded turn 1",
        turn1.get("success") == Some(&Value::Bool(true)) && owner.settled,
        format!("prompt-1 success = {:?}", turn1.get("success")),
    );
    let state1_resp = owner.send(&RpcCommand::new("state-1", "get_state"))?;
    let state1 = state1_resp.get("data").cloned().unwrap_or(Value::Null);
    let session_file = state1
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let session_id = state1
        .get("sessionId")
        .and_then(Value::as_str)
        .map(String::from);
    let message_count_1 = state1.get("messageCount").and_then(Value::as_i64);
    report.notes.push(format!(
        "owner get_state: {}",
        truncate(&state1_resp.to_string(), 1500)
    ));
    let Some(session_file) = session_file else {
        report.environment_blocked = true;
        report
            .notes
            .push("environment blocked: the owner's get_state reported no sessionFile".into());
        let outcome = owner.shutdown()?;
        report.notes.push(format!(
            "owner shutdown exit code: {:?}, stderr tail: {:?}",
            outcome.exit_code, outcome.stderr_tail
        ));
        return Ok(report);
    };

    // Close the owner through its orderly stdin shutdown and confirm exit.
    let owner_outcome = owner.shutdown()?;
    report.check(
        "handoff: owner exited after the orderly stdin close",
        owner_outcome.exit_code.is_some(),
        format!(
            "owner exit code = {:?}, stderr tail: {:?}",
            owner_outcome.exit_code, owner_outcome.stderr_tail
        ),
    );

    // The successor resumes the same session (previous process already closed).
    let resume_launch = vec![
        "--no-tools".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
        "--session".into(),
        session_file.display().to_string(),
    ];
    let mut successor = RpcSession::spawn(pi_bin, &work, &resume_launch, command_timeout)?;
    let state_r_resp = successor.send(&RpcCommand::new("state-r", "get_state"))?;
    let state_r = state_r_resp.get("data").cloned().unwrap_or(Value::Null);
    report.notes.push(format!(
        "successor get_state: {}",
        truncate(&state_r_resp.to_string(), 1500)
    ));
    report.check(
        "handoff: successor reports the same sessionId",
        state_r.get("sessionId").and_then(Value::as_str) == session_id.as_deref(),
        format!(
            "successor sessionId = {:?} (owner: {session_id:?})",
            state_r.get("sessionId")
        ),
    );
    report.check(
        "handoff: successor reports the same sessionFile",
        state_r.get("sessionFile").and_then(Value::as_str)
            == Some(session_file.to_str().unwrap_or("")),
        format!("successor sessionFile = {:?}", state_r.get("sessionFile")),
    );
    report.check(
        "handoff: successor reports the same messageCount as before the handoff",
        state_r.get("messageCount").and_then(Value::as_i64) == message_count_1,
        format!(
            "successor messageCount = {:?} (owner: {message_count_1:?})",
            state_r.get("messageCount")
        ),
    );

    // The prior history is observable through get_messages.
    let messages_resp = successor.send(&RpcCommand::new("messages", "get_messages"))?;
    let messages_text = messages_resp.to_string();
    report.check(
        "handoff: prior history (turn 1) is present in get_messages after the handoff",
        messages_resp.get("success") == Some(&Value::Bool(true))
            && messages_text.contains("SPI-007 TURN 1 OK"),
        format!(
            "get_messages success = {:?}, contains turn 1 marker = {}",
            messages_resp.get("success"),
            messages_text.contains("SPI-007 TURN 1 OK")
        ),
    );

    // A new sequential turn succeeds now that the owner is closed.
    let turn2 = successor.send(&RpcCommand::with_fields(
        "prompt-2",
        "prompt",
        json!({"message": turn_prompt(2)}),
    ))?;
    report.check(
        "handoff: successor appended turn 2 and settled",
        turn2.get("success") == Some(&Value::Bool(true)) && successor.settled,
        format!("prompt-2 success = {:?}", turn2.get("success")),
    );
    let state_r2_resp = successor.send(&RpcCommand::new("state-r2", "get_state"))?;
    let message_count_2 = state_r2_resp
        .get("data")
        .and_then(|data| data.get("messageCount"))
        .and_then(Value::as_i64);
    report.check(
        "handoff: messageCount grew after the successor's turn",
        message_count_2
            .zip(message_count_1)
            .is_some_and(|(after, before)| after > before),
        format!("messageCount after turn 2 = {message_count_2:?} (before: {message_count_1:?})"),
    );
    let successor_outcome = successor.shutdown()?;
    report.notes.push(format!(
        "successor shutdown exit code: {:?}, stderr tail: {:?}",
        successor_outcome.exit_code, successor_outcome.stderr_tail
    ));

    // On-disk evidence: one flat session file holding both turns, valid JSONL.
    let files = session_probe::list_flat_session_files(&sessions)?;
    let file_names: Vec<String> = files
        .iter()
        .filter_map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
        })
        .collect();
    report.check(
        "handoff: store holds exactly one flat session file after the run",
        files.len() == 1,
        format!("{} session file(s): {file_names:?}", files.len()),
    );
    if files.len() == 1 {
        let content = std::fs::read_to_string(&files[0])?;
        report.check(
            "handoff: session file on disk holds both turns",
            content.contains("SPI-007 TURN 1 OK") && content.contains("SPI-007 TURN 2 OK"),
            "searched the session jsonl for the turn 1 and turn 2 prompt markers".to_string(),
        );
        let entries = session_probe::read_jsonl_entries(&files[0])?;
        let types: Vec<String> = entries
            .iter()
            .filter_map(|entry| entry.get("type").and_then(Value::as_str))
            .map(String::from)
            .collect();
        report.notes.push(format!("jsonl entry types: {types:?}"));
        report.check(
            "handoff: session file parses as valid JSONL",
            !entries.is_empty(),
            format!("{} parsed entries", entries.len()),
        );
    }

    report.notes.push(
        "conclusion basis: closing the owner before the successor resumes kept the session \
         identity, prior history, and on-disk file intact, and allowed a new sequential turn. \
         The owner was fully closed before the successor wrote; this is a sequential handoff, \
         NOT a concurrent write."
            .into(),
    );
    Ok(report)
}

// ---------------------------------------------------------------------------
// Handoff decision summary
// ---------------------------------------------------------------------------

/// Prints the handoff decision this spike records, derived from the observed
/// `owner-detection` evidence.
///
/// When every owner-detection check passed, the supported interface offers no
/// trustworthy "already open" signal, so the IDE must use the close-one-before-
/// opening handoff. When a check failed, the observed evidence is printed so
/// the decision can be revisited rather than assumed.
pub fn print_decision(reports: &[ScenarioReport]) {
    println!("\n== SPI-007 handoff decision ==");
    let detection = reports
        .iter()
        .find(|report| report.name == "owner-detection");
    let Some(detection) = detection else {
        println!(
            "decision: UNDETERMINED — the owner-detection scenario did not run; \
             run it to decide the handoff."
        );
        return;
    };
    if detection.environment_blocked {
        println!(
            "decision: UNDETERMINED — the owner-detection scenario was environment-blocked, \
             not a behaviour result."
        );
        return;
    }
    let failed: Vec<&str> = detection
        .checks
        .iter()
        .filter(|check| !check.passed)
        .map(|check| check.name.as_str())
        .collect();
    if failed.is_empty() {
        println!(
            "decision: close-one-before-opening — no trustworthy 'already open' signal was \
             observed (no lock/marker file, no ownership rejection, no owner/pid/lock field). \
             The IDE must close the previous Pi process before reopening a session. \
             Concurrent writing is NOT claimed safe."
        );
    } else {
        println!(
            "decision: REVISIT — owner-detection observed behaviour inconsistent with the \
             no-detection assumption: {failed:?}. Inspect the evidence above before choosing \
             the handoff."
        );
    }
}
