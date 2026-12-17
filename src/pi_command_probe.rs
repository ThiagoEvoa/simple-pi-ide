//! SPI-006 development probe — verify all twelve Pi slash commands and
//! choose the integration contract (dev-only spike).
//!
//! This module exists solely to validate, on real macOS with the actual
//! installed Pi, how each of the twelve interactive slash commands
//! (`/model`, `/thinking`, `/new`, `/resume`, `/name`, `/session`, `/tree`,
//! `/fork`, `/clone`, `/compact`, `/copy`, `/quit`) maps onto a supported
//! Pi operation — an RPC method, a CLI flag, or a specified app action —
//! and to record pass/fail evidence for that mapping. Every check asserts
//! externally observable results (RPC responses, `get_state` fields, the
//! on-disk session store, process exit codes), never private helpers.
//!
//! Scenarios:
//! - `commands`: one RPC session exercising model, thinking, name, session
//!   stats, tree reads, copy text, fork, clone, new, resume, persistence
//!   on reopen, and orderly quit (stdin close).
//! - `cancel`: a disposable extension cancels `session_before_switch` and
//!   `session_before_fork`; verifies `new_session`, `switch_session`,
//!   `fork`, and `clone` all report `cancelled: true`.
//! - `compact`: verifies `compact` is wired (honest small-session error)
//!   and succeeds on a sufficiently large session.
//! - `gaps`: sends each of the twelve TUI command names as an RPC `type`
//!   and records which are accepted, documenting the TUI-name vs RPC-name
//!   contract.
//!
//! Nothing here is wired into the production app (`src/main.rs`); it is a
//! spike, not a product feature. See issue #7 (SPI-006). Plumbing patterns
//! are reused from the SPI-003 probe ([`crate::pi_probe`]) and the
//! SPI-004 probe ([`crate::session_probe`]).

// Dev-only probe (strict-lint policy: see the [lints] table in Cargo.toml):
// probe scenarios are deliberately single long functions.
#![allow(clippy::too_many_lines)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::session_probe::{self, RpcCommand, RpcSession};

/// Prefix of the harmless prompts sent by this probe's turns.
pub const TURN_PROMPT_PREFIX: &str = "SPI-006";

// ---------------------------------------------------------------------------
// Checks and scenario reports (local to this probe, SPI-003/004 pattern)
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
    /// Scenario name ("commands", "cancel", "compact", "gaps").
    pub name: String,
    /// Ordered checks with their evidence.
    pub checks: Vec<Check>,
    /// Free-form observations (raw response shapes, store layout, ...).
    pub notes: Vec<String>,
    /// True when the scenario could not be fully exercised because of the
    /// environment (no alternate model, compaction settings, ...) rather
    /// than a product behaviour failure.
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
// The twelve-command integration contract
// ---------------------------------------------------------------------------

/// One row of the twelve-command integration contract.
pub struct CommandContract {
    /// The interactive slash command (e.g. `/model`).
    pub command: &'static str,
    /// The supported Pi operation traced from the command (RPC method,
    /// CLI flag, or specified app action), or the escalation note for a
    /// gap.
    pub operation: &'static str,
    /// `true` when a supported programmatic operation exists; `false` when
    /// the command escalates as a documented gap or app action.
    pub supported: bool,
}

/// The integration contract recorded by this probe.
///
/// Statuses were established empirically against the installed Pi (see the
/// scenario functions for the live evidence behind each row); the minimum
/// tested version is printed by the probe binary at run time.
pub const CONTRACT: &[CommandContract] = &[
    CommandContract {
        command: "/model",
        operation: "RPC get_available_models + set_model{provider,modelId} (cycle_model for cycling); CLI --provider/--model",
        supported: true,
    },
    CommandContract {
        command: "/thinking",
        operation: "RPC get_available_thinking_levels + set_thinking_level{level} (cycle_thinking_level); CLI --thinking",
        supported: true,
    },
    CommandContract {
        command: "/new",
        operation: "RPC new_session (cancellable via session_before_switch extension event)",
        supported: true,
    },
    CommandContract {
        command: "/resume",
        operation: "RPC switch_session{sessionPath} (cancellable via session_before_switch); CLI --session <path|id>, --resume (interactive picker)",
        supported: true,
    },
    CommandContract {
        command: "/name",
        operation: "RPC set_session_name{name}; CLI --name <name>",
        supported: true,
    },
    CommandContract {
        command: "/session",
        operation: "RPC get_session_stats (session information and statistics)",
        supported: true,
    },
    CommandContract {
        command: "/tree",
        operation: "RPC get_tree + get_entries (read-only validated tree and live leafId; the RPC surface has no tree-navigation command type). The documented supported navigation operation is the extension API ctx.navigateTree, dispatched through the prompt command as /ide-tree-navigate <entryId>; verified end-to-end for SPI-044 against live Pi 1.9.0. The IDE never edits session history files to emulate navigation.",
        supported: true,
    },
    CommandContract {
        command: "/fork",
        operation: "RPC get_fork_messages + fork{entryId} (cancellable via session_before_fork); CLI --fork <path|id>",
        supported: true,
    },
    CommandContract {
        command: "/clone",
        operation: "RPC clone (cancellable via session_before_fork); requires a saved session",
        supported: true,
    },
    CommandContract {
        command: "/compact",
        operation: "RPC compact{customInstructions?} (session_before_compact can cancel or customize)",
        supported: true,
    },
    CommandContract {
        command: "/copy",
        operation: "APP ACTION: no RPC command exists; the TUI copies the last assistant message. The IDE maps /copy to RPC get_last_assistant_text plus a client-side clipboard write. Data path verified; the clipboard write itself is app-side.",
        supported: false,
    },
    CommandContract {
        command: "/quit",
        operation: "APP ACTION: no RPC command exists; the IDE maps /quit to closing the RPC child's stdin (orderly shutdown per docs/rpc.md) and reaping the process. Verified via exit code.",
        supported: false,
    },
];

/// The twelve TUI command names paired with the RPC `type` string that a
/// naive client would send. Used by the `gaps` scenario.
const TUI_NAME_PROBES: [(&str, &'static str); 12] = [
    ("/model", "model"),
    ("/thinking", "thinking"),
    ("/new", "new"),
    ("/resume", "resume"),
    ("/name", "name"),
    ("/session", "session"),
    ("/tree", "tree"),
    ("/fork", "fork"),
    ("/clone", "clone"),
    ("/compact", "compact"),
    ("/copy", "copy"),
    ("/quit", "quit"),
];

/// Builds the harmless prompt for turn `n` (marker: `SPI-006 TURN <n> OK`).
#[must_use]
pub fn turn_prompt(n: u32) -> String {
    format!("Reply with exactly this line and nothing else: {TURN_PROMPT_PREFIX} TURN {n} OK")
}

/// Creates a disposable probe root under the system temp dir named
/// `spi-006-<pid>-<nanos>`.
///
/// # Errors
/// Creating the probe directory fails.
pub fn create_probe_root() -> std::io::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("spi-006-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Writes the disposable cancel-everything extension used by the `cancel`
/// scenario. It cancels `session_before_switch` (covers `/new` and
/// `/resume`) and `session_before_fork` (covers `/fork` and `/clone`).
fn write_cancel_extension(root: &Path) -> std::io::Result<PathBuf> {
    let dir = root.join("cancel-ext");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("cancel-all.js");
    std::fs::write(
        &path,
        r#"export default function (pi) {
  pi.on("session_before_switch", async () => ({ cancel: true }));
  pi.on("session_before_fork", async () => ({ cancel: true }));
}
"#,
    )?;
    Ok(path)
}

/// Picks a `(provider, modelId)` different from the current model,
/// preferring the same provider so the choice stays on an authenticated
/// provider when possible (a cross-provider switch could require
/// credentials the disposable environment does not have).
fn pick_alt_model(models_response: &Value, state: Option<&Value>) -> Option<(String, String)> {
    let candidates = match models_response.get("data").and_then(|d| d.get("models")) {
        Some(Value::Array(items)) => items.clone(),
        _ => return None,
    };
    let current = state.and_then(|s| s.get("model"));
    let current_provider = current
        .and_then(|m| m.get("provider"))
        .and_then(Value::as_str);
    let current_id = current.and_then(|m| m.get("id")).and_then(Value::as_str);
    let extract = |candidate: &Value| -> Option<(String, String)> {
        let provider = candidate.get("provider").and_then(Value::as_str)?;
        let id = candidate.get("id").and_then(Value::as_str)?;
        Some((provider.to_string(), id.to_string()))
    };
    let all: Vec<(String, String)> = candidates.iter().filter_map(extract).collect();
    if let (Some(cp), Some(ci)) = (current_provider, current_id)
        && let Some(pair) = all
            .iter()
            .find(|(provider, id)| provider == cp && id != ci)
            .cloned()
    {
        return Some(pair);
    }
    all.first().cloned()
}

/// Picks a thinking level different from `current` when possible.
fn pick_alt_level(levels_response: &Value, current: Option<&str>) -> Option<String> {
    let levels = match levels_response.get("data").and_then(|d| d.get("levels")) {
        Some(Value::Array(items)) => items.clone(),
        _ => return None,
    };
    let names: Vec<String> = levels
        .iter()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect();
    if let Some(current) = current
        && let Some(level) = names.iter().find(|l| l.as_str() != current)
    {
        return Some(level.clone());
    }
    names.into_iter().next()
}

/// True when a JSONL entry is of the given `type`.
fn entry_type(entry: &Value, want: &str) -> bool {
    entry.get("type").and_then(Value::as_str) == Some(want)
}

/// Reads `data.<key>` of a response as an optional string.
fn data_str(response: &Value, key: &str) -> Option<String> {
    response
        .get("data")
        .and_then(|d| d.get(key))
        .and_then(Value::as_str)
        .map(String::from)
}

/// Reads `data.<key>` of a response as an optional bool.
fn data_bool(response: &Value, key: &str) -> Option<bool> {
    response
        .get("data")
        .and_then(|d| d.get(key))
        .and_then(Value::as_bool)
}

/// Truncates `text` to `limit` characters for report details.
fn truncate_opt(text: Option<&str>, limit: usize) -> String {
    match text {
        None => "<none>".to_string(),
        Some(value) => {
            if value.chars().count() <= limit {
                value.to_string()
            } else {
                let truncated: String = value.chars().take(limit).collect();
                format!("{truncated}…")
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Scenario: commands (the main matrix evidence)
// ---------------------------------------------------------------------------

/// Runs the `commands` scenario: one RPC session inside disposable fixtures
/// exercising /model, /thinking, /name, /session, /tree (reads),
///
/// /copy (data path), /fork, /clone, /new, /resume, persistence on reopen, and
/// /quit (orderly stdin close).
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded command wait fails.
pub fn run_commands_scenario(
    pi_bin: &Path,
    root: &Path,
    command_timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("commands");
    let work = root.join("commands-work");
    let sessions = root.join("commands-sessions");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&sessions)?;

    let launch = vec![
        "--no-tools".to_string(),
        "--no-extensions".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
    ];
    let mut session = RpcSession::spawn(pi_bin, &work, &launch, command_timeout)?;

    // /model: list models, switch to a different one, verify in get_state.
    let models = session.send(&RpcCommand::new("models", "get_available_models"))?;
    let state0 = session.send(&RpcCommand::new("state-0", "get_state"))?;
    let state0_data = state0.get("data").cloned().unwrap_or(Value::Null);
    let model_count = models
        .get("data")
        .and_then(|d| d.get("models"))
        .and_then(Value::as_array)
        .map_or(0, std::vec::Vec::len);
    report.check(
        "/model: get_available_models lists models",
        models.get("success") == Some(&Value::Bool(true)) && model_count > 0,
        format!("{model_count} model(s) offered"),
    );
    let Some((provider, model_id)) = pick_alt_model(&models, Some(&state0_data)) else {
        report.environment_blocked = true;
        report
            .notes
            .push("environment blocked: no alternate model to select".into());
        let outcome = session.shutdown()?;
        report
            .notes
            .push(format!("shutdown exit code: {:?}", outcome.exit_code));
        return Ok(report);
    };
    let set_model = session.send(&RpcCommand::with_fields(
        "set-model",
        "set_model",
        json!({"provider": provider, "modelId": model_id}),
    ))?;
    let state1 = session.send(&RpcCommand::new("state-1", "get_state"))?;
    let state1_data = state1.get("data").cloned().unwrap_or(Value::Null);
    let model_now = state1_data
        .get("model")
        .and_then(|m| m.get("id"))
        .and_then(Value::as_str);
    report.check(
        "/model: set_model accepted and visible in get_state",
        set_model.get("success") == Some(&Value::Bool(true))
            && model_now == Some(model_id.as_str()),
        format!("get_state model = {model_now:?} (requested {provider}/{model_id})"),
    );

    // /thinking: list levels, switch to a different one, verify.
    let levels = session.send(&RpcCommand::new("levels", "get_available_thinking_levels"))?;
    let current_level = state1_data.get("thinkingLevel").and_then(Value::as_str);
    let Some(level) = pick_alt_level(&levels, current_level) else {
        report.environment_blocked = true;
        report
            .notes
            .push("environment blocked: no thinking level to select".into());
        let outcome = session.shutdown()?;
        report
            .notes
            .push(format!("shutdown exit code: {:?}", outcome.exit_code));
        return Ok(report);
    };
    let set_level = session.send(&RpcCommand::with_fields(
        "set-level",
        "set_thinking_level",
        json!({"level": level}),
    ))?;
    let state2 = session.send(&RpcCommand::new("state-2", "get_state"))?;
    let level_now = state2
        .get("data")
        .and_then(|d| d.get("thinkingLevel"))
        .and_then(Value::as_str);
    report.check(
        "/thinking: set_thinking_level accepted and visible in get_state",
        set_level.get("success") == Some(&Value::Bool(true)) && level_now == Some(level.as_str()),
        format!("get_state thinkingLevel = {level_now:?} (requested {level})"),
    );

    // /name: name the session before the first recorded turn.
    let name = format!("{TURN_PROMPT_PREFIX} contract session");
    let set_name = session.send(&RpcCommand::with_fields(
        "set-name",
        "set_session_name",
        json!({"name": name}),
    ))?;
    report.check(
        "/name: set_session_name accepted before first turn",
        set_name.get("success") == Some(&Value::Bool(true)),
        format!(
            "set_session_name({name:?}) -> success = {:?}",
            set_name.get("success")
        ),
    );

    // One recorded turn: the session JSONL is only written once the session
    // gains content, and fork/clone require a saved session.
    let turn = session.send(&RpcCommand::with_fields(
        "prompt-turn",
        "prompt",
        json!({"message": turn_prompt(1)}),
    ))?;
    report.check(
        "recorded turn settled before fork/clone checks",
        turn.get("success") == Some(&Value::Bool(true)) && session.settled,
        format!("prompt success = {:?}", turn.get("success")),
    );

    let state3_resp = session.send(&RpcCommand::new("state-3", "get_state"))?;
    let state3 = state3_resp.get("data").cloned().unwrap_or(Value::Null);
    let session_file = state3
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let session_id = state3
        .get("sessionId")
        .and_then(Value::as_str)
        .map(String::from);
    let session_name = state3
        .get("sessionName")
        .and_then(Value::as_str)
        .map(String::from);
    report.check(
        "/name: sessionName visible in get_state after turn",
        session_name.as_deref() == Some(name.as_str()),
        format!("sessionName = {session_name:?}"),
    );

    // /session: session statistics.
    let stats = session.send(&RpcCommand::new("stats", "get_session_stats"))?;
    let user_messages = stats
        .get("data")
        .and_then(|d| d.get("userMessages"))
        .and_then(Value::as_u64);
    report.check(
        "/session: get_session_stats reports the recorded turn",
        stats.get("success") == Some(&Value::Bool(true)) && user_messages.unwrap_or(0) >= 1,
        format!(
            "userMessages = {user_messages:?}, success = {:?}",
            stats.get("success")
        ),
    );

    // /tree: read-only tree and entry-cursor reads.
    let tree = session.send(&RpcCommand::new("tree", "get_tree"))?;
    let tree_roots = tree
        .get("data")
        .and_then(|d| d.get("tree"))
        .and_then(Value::as_array)
        .map_or(0, std::vec::Vec::len);
    let tree_leaf = data_str(&tree, "leafId");
    let entries = session.send(&RpcCommand::new("entries", "get_entries"))?;
    let entry_count = entries
        .get("data")
        .and_then(|d| d.get("entries"))
        .and_then(Value::as_array)
        .map_or(0, std::vec::Vec::len);
    let entries_leaf = data_str(&entries, "leafId");
    report.check(
        "/tree: get_tree + get_entries read the session tree (navigation is the extension API operation, SPI-044)",
        tree.get("success") == Some(&Value::Bool(true))
            && tree_roots > 0
            && entries.get("success") == Some(&Value::Bool(true))
            && entry_count > 0
            && tree_leaf.is_some()
            && tree_leaf == entries_leaf,
        format!(
            "tree roots = {tree_roots}, entries = {entry_count}, leafId agrees = {}",
            tree_leaf == entries_leaf
        ),
    );

    // /copy: the data path the app action would use.
    let last_text = session.send(&RpcCommand::new("last-text", "get_last_assistant_text"))?;
    let last_text_value = data_str(&last_text, "text");
    report.check(
        "/copy: get_last_assistant_text returns the last assistant message (app action data path)",
        last_text.get("success") == Some(&Value::Bool(true))
            && last_text_value
                .as_deref()
                .is_some_and(|text| text.contains(&format!("{TURN_PROMPT_PREFIX} TURN 1 OK"))),
        format!(
            "last assistant text = {}",
            truncate_opt(last_text_value.as_deref(), 80)
        ),
    );

    // /fork: pick the first forkable user message and fork from it.
    let fork_messages = session.send(&RpcCommand::new("fork-messages", "get_fork_messages"))?;
    let first_entry = fork_messages
        .get("data")
        .and_then(|d| d.get("messages"))
        .and_then(Value::as_array)
        .and_then(|messages| messages.first())
        .and_then(|m| m.get("entryId"))
        .and_then(Value::as_str)
        .map(String::from);
    report.check(
        "/fork: get_fork_messages lists the user message",
        fork_messages.get("success") == Some(&Value::Bool(true)) && first_entry.is_some(),
        format!("first forkable entryId = {first_entry:?}"),
    );
    let Some(entry_id) = first_entry else {
        report.environment_blocked = true;
        report
            .notes
            .push("environment blocked: no forkable user message".into());
        let outcome = session.shutdown()?;
        report
            .notes
            .push(format!("shutdown exit code: {:?}", outcome.exit_code));
        return Ok(report);
    };
    let fork = session.send(&RpcCommand::with_fields(
        "fork",
        "fork",
        json!({"entryId": entry_id}),
    ))?;
    let fork_cancelled = data_bool(&fork, "cancelled");
    let fork_text = data_str(&fork, "text");
    report.check(
        "/fork: fork{entryId} succeeds and returns the forked text",
        fork.get("success") == Some(&Value::Bool(true))
            && fork_cancelled == Some(false)
            && fork_text.is_some(),
        format!(
            "cancelled = {fork_cancelled:?}, text = {}",
            truncate_opt(fork_text.as_deref(), 60)
        ),
    );

    // The fork starts a new unsaved session; send a turn so it is saved,
    // which /clone requires.
    let fork_turn = session.send(&RpcCommand::with_fields(
        "prompt-fork-turn",
        "prompt",
        json!({"message": turn_prompt(2)}),
    ))?;
    report.check(
        "forked session recorded a turn (clone requires a saved session)",
        fork_turn.get("success") == Some(&Value::Bool(true)) && session.settled,
        format!("prompt success = {:?}", fork_turn.get("success")),
    );

    // /clone: duplicate the saved session at its current position.
    let files_before_clone = session_probe::list_flat_session_files(&sessions)?;
    let clone = session.send(&RpcCommand::new("clone", "clone"))?;
    let clone_cancelled = data_bool(&clone, "cancelled");
    let files_after_clone = session_probe::list_flat_session_files(&sessions)?;
    report.check(
        "/clone: clone succeeds and a new session file appears in the store",
        clone.get("success") == Some(&Value::Bool(true))
            && clone_cancelled == Some(false)
            && files_after_clone.len() > files_before_clone.len(),
        format!(
            "cancelled = {clone_cancelled:?}, store files {} -> {}",
            files_before_clone.len(),
            files_after_clone.len()
        ),
    );

    // /new: start a fresh session.
    let new_session = session.send(&RpcCommand::new("new", "new_session"))?;
    let new_cancelled = data_bool(&new_session, "cancelled");
    let state_new = session.send(&RpcCommand::new("state-new", "get_state"))?;
    let state_new_data = state_new.get("data").cloned().unwrap_or(Value::Null);
    let new_id = state_new_data.get("sessionId").and_then(Value::as_str);
    let new_message_count = state_new_data.get("messageCount").and_then(Value::as_u64);
    report.check(
        "/new: new_session starts a fresh empty session",
        new_session.get("success") == Some(&Value::Bool(true))
            && new_cancelled == Some(false)
            && new_id.is_some()
            && new_id != session_id.as_deref()
            && new_message_count == Some(0),
        format!(
            "cancelled = {new_cancelled:?}, sessionId changed = {}, messageCount = {new_message_count:?}",
            new_id.is_some() && new_id != session_id.as_deref()
        ),
    );

    // /resume: switch back to the original session file.
    let Some(ref original_file) = session_file else {
        report.environment_blocked = true;
        report
            .notes
            .push("environment blocked: get_state did not report a sessionFile".into());
        let outcome = session.shutdown()?;
        report
            .notes
            .push(format!("shutdown exit code: {:?}", outcome.exit_code));
        return Ok(report);
    };
    let switch = session.send(&RpcCommand::with_fields(
        "switch",
        "switch_session",
        json!({"sessionPath": original_file.display().to_string()}),
    ))?;
    let switch_cancelled = data_bool(&switch, "cancelled");
    let state_resumed = session.send(&RpcCommand::new("state-resumed", "get_state"))?;
    let state_resumed_data = state_resumed.get("data").cloned().unwrap_or(Value::Null);
    let resumed_id = state_resumed_data.get("sessionId").and_then(Value::as_str);
    let resumed_name = state_resumed_data
        .get("sessionName")
        .and_then(Value::as_str);
    report.check(
        "/resume: switch_session restores the original session with its name",
        switch.get("success") == Some(&Value::Bool(true))
            && switch_cancelled == Some(false)
            && resumed_id == session_id.as_deref()
            && resumed_name == Some(name.as_str()),
        format!(
            "cancelled = {switch_cancelled:?}, sessionId restored = {}, name = {resumed_name:?}",
            resumed_id == session_id.as_deref()
        ),
    );

    // On-disk persistence of the /model, /thinking, and /name changes.
    let disk_entries = match &session_file {
        Some(path) => session_probe::read_jsonl_entries(path)?,
        None => Vec::new(),
    };
    let model_change = disk_entries.iter().any(|entry| {
        entry_type(entry, "model_change")
            && entry.get("modelId").and_then(Value::as_str) == Some(model_id.as_str())
    });
    let level_change = disk_entries.iter().any(|entry| {
        entry_type(entry, "thinking_level_change")
            && entry.get("thinkingLevel").and_then(Value::as_str) == Some(level.as_str())
    });
    let session_info = disk_entries.iter().any(|entry| {
        entry_type(entry, "session_info")
            && entry.get("name").and_then(Value::as_str) == Some(name.as_str())
    });
    report.check(
        "persistence: model_change / thinking_level_change / session_info entries on disk",
        model_change && level_change && session_info,
        format!(
            "model_change({model_id}) = {model_change}, thinking_level_change({level}) = {level_change}, session_info({name:?}) = {session_info}"
        ),
    );

    // Persistence on reopen in a fresh RPC process.
    let mut reopen = RpcSession::spawn(pi_bin, &work, &launch, command_timeout)?;
    let reopen_switch = reopen.send(&RpcCommand::with_fields(
        "reopen-switch",
        "switch_session",
        json!({"sessionPath": original_file.display().to_string()}),
    ))?;
    let reopen_state = reopen.send(&RpcCommand::new("reopen-state", "get_state"))?;
    let reopen_data = reopen_state.get("data").cloned().unwrap_or(Value::Null);
    let reopen_model = reopen_data
        .get("model")
        .and_then(|m| m.get("id"))
        .and_then(Value::as_str);
    let reopen_level = reopen_data.get("thinkingLevel").and_then(Value::as_str);
    let reopen_name = reopen_data.get("sessionName").and_then(Value::as_str);
    let reopen_id = reopen_data.get("sessionId").and_then(Value::as_str);
    let reopen_outcome = reopen.shutdown()?;
    report.check(
        "persistence: reopened session keeps model, thinking level, name, and history",
        reopen_switch.get("success") == Some(&Value::Bool(true))
            && reopen_id == session_id.as_deref()
            && reopen_model == Some(model_id.as_str())
            && reopen_level == Some(level.as_str())
            && reopen_name == Some(name.as_str()),
        format!(
            "reopened: model = {reopen_model:?}, level = {reopen_level:?}, name = {reopen_name:?}, exit code = {:?}",
            reopen_outcome.exit_code
        ),
    );

    // /quit: closing stdin requests Pi's orderly shutdown (docs/rpc.md).
    let outcome = session.shutdown()?;
    report.check(
        "/quit: closing stdin shuts the RPC process down cleanly",
        outcome.exit_code == Some(0),
        format!("exit code after stdin close = {:?}", outcome.exit_code),
    );

    if !outcome.error_notes.is_empty() {
        report.notes.push(format!(
            "RPC error notes captured during the run: {:?}",
            outcome.error_notes
        ));
    }
    Ok(report)
}

// ---------------------------------------------------------------------------
// Scenario: cancel (interactive cancel behavior via extension handlers)
// ---------------------------------------------------------------------------

/// Runs the `cancel` scenario: a disposable extension cancels
/// `session_before_switch` and `session_before_fork`,
///
/// and the probe verifies that `new_session`, `switch_session`, `fork`, and
/// `clone` all respond with `cancelled: true` — the programmatic cancel
/// behavior the interactive pickers rely on.
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded command wait fails.
pub fn run_cancel_scenario(
    pi_bin: &Path,
    root: &Path,
    command_timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("cancel");
    let work = root.join("cancel-work");
    let sessions = root.join("cancel-sessions");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&sessions)?;
    let extension = write_cancel_extension(root)?;

    let launch = vec![
        "--no-tools".to_string(),
        // --no-extensions disables discovery but explicit -e paths still
        // work, so the disposable cancel extension loads without picking up
        // unrelated user extensions.
        "--no-extensions".to_string(),
        "--extension".into(),
        extension.display().to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
    ];
    let mut session = RpcSession::spawn(pi_bin, &work, &launch, command_timeout)?;

    let new_session = session.send(&RpcCommand::new("new", "new_session"))?;
    let new_cancelled = data_bool(&new_session, "cancelled");
    report.check(
        "/new cancel: session_before_switch handler cancels new_session",
        new_session.get("success") == Some(&Value::Bool(true)) && new_cancelled == Some(true),
        format!("new_session -> cancelled = {new_cancelled:?}"),
    );

    let switch = session.send(&RpcCommand::with_fields(
        "switch",
        "switch_session",
        json!({"sessionPath": sessions.join("does-not-exist.jsonl").display().to_string()}),
    ))?;
    let switch_cancelled = data_bool(&switch, "cancelled");
    report.check(
        "/resume cancel: session_before_switch handler cancels switch_session",
        switch.get("success") == Some(&Value::Bool(true)) && switch_cancelled == Some(true),
        format!("switch_session -> cancelled = {switch_cancelled:?}"),
    );

    let fork = session.send(&RpcCommand::with_fields(
        "fork",
        "fork",
        json!({"entryId": "00000000"}),
    ))?;
    let fork_cancelled = data_bool(&fork, "cancelled");
    report.check(
        "/fork cancel: session_before_fork handler cancels fork",
        fork.get("success") == Some(&Value::Bool(true)) && fork_cancelled == Some(true),
        format!("fork -> cancelled = {fork_cancelled:?}"),
    );

    let clone = session.send(&RpcCommand::new("clone", "clone"))?;
    let clone_cancelled = data_bool(&clone, "cancelled");
    report.check(
        "/clone cancel: session_before_fork handler cancels clone",
        clone.get("success") == Some(&Value::Bool(true)) && clone_cancelled == Some(true),
        format!("clone -> cancelled = {clone_cancelled:?}"),
    );

    let outcome = session.shutdown()?;
    report
        .notes
        .push(format!("shutdown exit code: {:?}", outcome.exit_code));
    Ok(report)
}

// ---------------------------------------------------------------------------
// Scenario: compact
// ---------------------------------------------------------------------------

/// Runs the `compact` scenario.
///
/// First verifies `compact` is wired by observing its honest small-session
/// rejection, then builds a session with enough context for a real compaction
/// and verifies the success response (summary, `firstKeptEntryId`,
/// `tokensBefore`).
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded command wait fails.
pub fn run_compact_scenario(
    pi_bin: &Path,
    root: &Path,
    command_timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("compact");
    let work = root.join("compact-work");
    let sessions = root.join("compact-sessions");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&sessions)?;

    let launch = vec![
        "--no-tools".to_string(),
        "--no-extensions".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
    ];
    let mut session = RpcSession::spawn(pi_bin, &work, &launch, command_timeout)?;

    // Small session: compact must fail honestly rather than silently.
    let small = session.send(&RpcCommand::with_fields(
        "compact-small",
        "compact",
        json!({"customInstructions": "Focus on the marker"}),
    ))?;
    let small_error = small
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("<no error>")
        .to_string();
    report.check(
        "/compact: small session is rejected with an honest error",
        small.get("success") == Some(&Value::Bool(false))
            && small_error.contains("Nothing to compact"),
        format!("compact on empty session -> {small_error:?}"),
    );

    // Large session: compaction only summarizes entries older than the
    // keepRecentTokens window, and the cut point walks back from the newest
    // entry — so a single large turn can never be compacted (the cut point
    // lands on its own user message). Record a small turn first, then a
    // large turn, so older content exists to summarize. The filler is
    // intentionally repetitive harmless text.
    let small_turn = session.send(&RpcCommand::with_fields(
        "prompt-small-turn",
        "prompt",
        json!({"message": format!("Reply with exactly this line and nothing else: {TURN_PROMPT_PREFIX} SMALL OK")}),
    ))?;
    if small_turn.get("success") != Some(&Value::Bool(true)) || !session.settled {
        report.environment_blocked = true;
        report.notes.push(format!(
            "environment blocked: small probe turn did not settle (success = {:?})",
            small_turn.get("success")
        ));
        let outcome = session.shutdown()?;
        report
            .notes
            .push(format!("shutdown exit code: {:?}", outcome.exit_code));
        return Ok(report);
    }
    let filler = "The quick brown fox jumps over the lazy dog. ".repeat(1200);
    let big_prompt = format!(
        "Remember this number: 42. {filler} Reply with exactly: {TURN_PROMPT_PREFIX} BIG OK"
    );
    let big = session.send(&RpcCommand::with_fields(
        "prompt-big",
        "prompt",
        json!({"message": big_prompt}),
    ))?;
    if big.get("success") != Some(&Value::Bool(true)) || !session.settled {
        report.environment_blocked = true;
        report.notes.push(format!(
            "environment blocked: large probe turn did not settle (success = {:?})",
            big.get("success")
        ));
        let outcome = session.shutdown()?;
        report
            .notes
            .push(format!("shutdown exit code: {:?}", outcome.exit_code));
        return Ok(report);
    }

    let compact = session.send(&RpcCommand::with_fields(
        "compact-big",
        "compact",
        json!({"customInstructions": "Preserve the number and markers"}),
    ))?;
    let tokens_before = compact
        .get("data")
        .and_then(|d| d.get("tokensBefore"))
        .and_then(Value::as_u64);
    let first_kept = data_str(&compact, "firstKeptEntryId");
    let summary = data_str(&compact, "summary");
    let compact_error = compact
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("<no error>")
        .to_string();
    if compact.get("success") == Some(&Value::Bool(true)) {
        report.check(
            "/compact: compaction succeeds on a large session",
            tokens_before.unwrap_or(0) > 0 && first_kept.is_some() && summary.is_some(),
            format!(
                "tokensBefore = {tokens_before:?}, firstKeptEntryId = {first_kept:?}, summary chars = {}",
                summary.as_ref().map_or(0, |s| s.chars().count())
            ),
        );
    } else if compact_error.contains("Nothing to compact") {
        // The configured keepRecentTokens may already cover this session;
        // that is an environment property, not a Pi behaviour failure.
        report.environment_blocked = true;
        report.notes.push(format!(
            "environment blocked: compaction settings left nothing to summarize ({compact_error:?})"
        ));
    } else {
        report.check(
            "/compact: compaction succeeds on a large session",
            false,
            format!("compact failed: {compact_error:?}"),
        );
    }

    let outcome = session.shutdown()?;
    report
        .notes
        .push(format!("shutdown exit code: {:?}", outcome.exit_code));
    Ok(report)
}

// ---------------------------------------------------------------------------
// Scenario: gaps (TUI names as RPC types)
// ---------------------------------------------------------------------------

/// Runs the `gaps` scenario: sends each of the twelve interactive command names
/// as an RPC `type` and records which Pi accepts.
///
/// This documents the contract fact that the TUI command names are not RPC
/// names (except where a same-named RPC command exists, e.g. `fork`, `clone`,
/// `compact`), so the IDE must map each command to the operation recorded in
/// [`CONTRACT`].
///
/// # Errors
/// A filesystem operation, Pi process operation, or bounded command wait fails.
pub fn run_gaps_scenario(
    pi_bin: &Path,
    root: &Path,
    command_timeout: Duration,
) -> std::io::Result<ScenarioReport> {
    let mut report = ScenarioReport::new("gaps");
    let work = root.join("gaps-work");
    let sessions = root.join("gaps-sessions");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&sessions)?;

    let launch = vec![
        "--no-tools".to_string(),
        "--no-extensions".to_string(),
        "--session-dir".into(),
        sessions.display().to_string(),
    ];
    let mut session = RpcSession::spawn(pi_bin, &work, &launch, command_timeout)?;

    let mut accepted = Vec::new();
    let mut unknown = Vec::new();
    for (command, kind) in TUI_NAME_PROBES {
        let response = session.send(&RpcCommand::new(&format!("probe-{kind}"), kind))?;
        if response.get("success") == Some(&Value::Bool(false))
            && response
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|error| error.starts_with("Unknown command"))
        {
            unknown.push(command);
        } else {
            accepted.push(command);
        }
    }
    report.check(
        "gaps: TUI-only names are rejected as unknown RPC commands",
        unknown.len() == 9
            && unknown.contains(&"/model")
            && unknown.contains(&"/thinking")
            && unknown.contains(&"/new")
            && unknown.contains(&"/resume")
            && unknown.contains(&"/name")
            && unknown.contains(&"/session")
            && unknown.contains(&"/tree")
            && unknown.contains(&"/copy")
            && unknown.contains(&"/quit"),
        format!("accepted as RPC types: {accepted:?}; unknown: {unknown:?}"),
    );
    report.check(
        "gaps: fork, clone, and compact share their TUI and RPC names",
        accepted.contains(&"/fork")
            && accepted.contains(&"/clone")
            && accepted.contains(&"/compact"),
        format!("accepted as RPC types: {accepted:?}"),
    );

    let outcome = session.shutdown()?;
    report
        .notes
        .push(format!("shutdown exit code: {:?}", outcome.exit_code));
    Ok(report)
}

/// Prints the twelve-command integration contract table.
pub fn print_contract() {
    println!("\n== integration contract (verified empirically) ==");
    for contract in CONTRACT {
        let status = if contract.supported {
            "SUPPORTED"
        } else {
            "GAP/APP-ACTION"
        };
        println!(
            "  {:<10} [{}] {}",
            contract.command, status, contract.operation
        );
    }
}
