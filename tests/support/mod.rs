//! Test-support fixtures for the SPI-008 behavior-test runner.
//!
//! - [`DisposableFixture`]: a temp-folder project fixture created under the
//!   system temp directory and removed on drop. It never references personal
//!   projects (`~/Projects`) or real `~/.pi` sessions, and
//!   [`DisposableFixture::is_isolated_from_personal_state`] lets a test
//!   verify that isolation from the fixture itself.
//! - [`ScriptedPi`]: the scripted Pi boundary. It replays a fixed JSONL
//!   script of the documented Pi RPC/session record types — including
//!   controlled failures — so tests can exercise controlled events and
//!   failures without a real Pi installation. Interactions with the actual
//!   installed Pi remain explicit smoke/manual cases (see the runner's
//!   module docs).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Per-process sequence counter for fixture roots.
///
/// Parallel tests in one process read the same clock value often enough
/// (the system clock's distinct-value resolution is coarse) that a
/// pid+nanosecond name alone can collide; two tests sharing a root would
/// delete each other's fixture directories on drop. The counter keeps every
/// root distinct within the process even when two tests create fixtures in
/// the same nanosecond.
static FIXTURE_SEQ: AtomicU64 = AtomicU64::new(0);

/// A disposable fixture directory for behavior tests.
///
/// The root is created under the system temp directory with a unique name
/// and is removed when the fixture is dropped. Tests use it instead of any
/// personal project directory.
pub struct DisposableFixture {
    root: PathBuf,
}

impl DisposableFixture {
    /// Creates `<system-temp>/simple-pi-ide-spi008-<pid>-<nanos>-<seq>`
    /// containing a disposable `projects/disposable-project` folder with a
    /// marker file. Panics if the filesystem operations fail.
    pub fn create() -> Self {
        let unique = format!(
            "simple-pi-ide-spi008-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time after epoch")
                .as_nanos(),
            FIXTURE_SEQ.fetch_add(1, Ordering::Relaxed),
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(root.join("projects").join("disposable-project"))
            .expect("create fixture directories");
        std::fs::write(
            root.join("projects")
                .join("disposable-project")
                .join("MARKER.txt"),
            "disposable SPI-008 fixture; safe to delete",
        )
        .expect("write fixture marker");
        Self { root }
    }

    /// Absolute root of the fixture directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The disposable project folder inside the fixture.
    pub fn project_dir(&self) -> PathBuf {
        self.root.join("projects").join("disposable-project")
    }

    /// True when the fixture root is isolated from personal state: it lives
    /// inside the system temp directory and is neither under `~/Projects`
    /// nor under `~/.pi`.
    pub fn is_isolated_from_personal_state(&self) -> bool {
        let canonical = |path: &Path| std::fs::canonicalize(path).ok();
        let Some(root) = canonical(&self.root) else {
            return false;
        };
        let in_temp = std::env::temp_dir()
            .canonicalize()
            .map(|temp| root.starts_with(temp))
            .unwrap_or(false);
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let touches_personal = home
            .map(|home| {
                root.starts_with(home.join("Projects")) || root.starts_with(home.join(".pi"))
            })
            .unwrap_or(false);
        in_temp && !touches_personal
    }
}

impl Drop for DisposableFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The scripted Pi boundary: a controlled stand-in for the installed `pi`
/// executable.
///
/// A script is a fixed sequence of the documented Pi RPC/session record
/// types (the contract verified by the SPI-005/SPI-006 probes: `session`,
/// `agent_start`, `message_update` with nested `assistantMessageEvent`,
/// `message_end`, `agent_end`, `agent_settled`, and `response` command
/// replies). [`ScriptedPi::jsonl_lines`] renders the script the way a real
/// Pi would render it on stdout, so a consumer can parse and observe it
/// exactly as it would observe a real run — including controlled failures.
///
/// Field-level shapes outside the record `type` and the fields the probes
/// observed (`assistantMessageEvent.type`/`delta`, `response.command`/
/// `success`/`error`, `agent_settled.aborted`) are approximate; matching
/// them against the actual installed Pi is a manual/smoke case, not a
/// scripted one.
pub struct ScriptedPi {
    script: Vec<serde_json::Value>,
}

impl ScriptedPi {
    /// A scripted successful prompt run: session header, agent start, one
    /// streamed assistant message (`message_update` text deltas followed by
    /// `message_end`), agent end/settled, and a successful `prompt`
    /// response.
    pub fn successful_run(response_text: &str) -> Self {
        let script = vec![
            serde_json::json!({
                "type": "session",
                "sessionId": "spi008-scripted-session",
            }),
            serde_json::json!({ "type": "agent_start" }),
            serde_json::json!({ "type": "turn_start" }),
            serde_json::json!({
                "type": "message_update",
                "assistantMessageEvent": {
                    "type": "text_delta",
                    "delta": response_text,
                },
            }),
            serde_json::json!({
                "type": "message_end",
                "message": {
                    "role": "assistant",
                    "content": [{ "type": "text", "text": response_text }],
                    "stopReason": "stop",
                },
            }),
            serde_json::json!({ "type": "agent_end" }),
            serde_json::json!({ "type": "agent_settled", "aborted": false }),
            serde_json::json!({
                "type": "response",
                "command": "prompt",
                "success": true,
            }),
        ];
        Self { script }
    }

    /// A scripted failed prompt run: session header, agent start, and a
    /// failed `prompt` response carrying `message`. Used to exercise
    /// controlled failures without a real Pi.
    pub fn failed_run(message: &str) -> Self {
        let script = vec![
            serde_json::json!({
                "type": "session",
                "sessionId": "spi008-scripted-session",
            }),
            serde_json::json!({ "type": "agent_start" }),
            serde_json::json!({
                "type": "extension_error",
                "message": message,
            }),
            serde_json::json!({
                "type": "response",
                "command": "prompt",
                "success": false,
                "error": message,
            }),
        ];
        Self { script }
    }

    /// Appends a controlled failure to an existing script: an
    /// `extension_error` record followed by a failed `prompt` `response`
    /// carrying `message`.
    pub fn with_controlled_failure(mut self, message: &str) -> Self {
        self.script.push(serde_json::json!({
            "type": "extension_error",
            "message": message,
        }));
        self.script.push(serde_json::json!({
            "type": "response",
            "command": "prompt",
            "success": false,
            "error": message,
        }));
        self
    }

    /// The JSONL lines an app-side consumer would read from a real Pi's
    /// stdout, in order.
    pub fn jsonl_lines(&self) -> Vec<String> {
        self.script
            .iter()
            .map(|record| serde_json::to_string(record).expect("scripted record serializes"))
            .collect()
    }
}

/// Parses JSONL lines the way an app-side consumer would, returning the
/// observed records in order. Panics on malformed JSON so a broken script
/// fails loudly instead of passing silently.
pub fn parse_records(lines: &[String]) -> Vec<serde_json::Value> {
    lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("scripted line is valid JSON"))
        .collect()
}

/// Extracts the observed record `type` values, in order, the way the SPI-005
/// probe's consumer did.
pub fn observed_record_types(records: &[serde_json::Value]) -> Vec<String> {
    records
        .iter()
        .map(|record| {
            record
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("<missing>")
                .to_string()
        })
        .collect()
}
