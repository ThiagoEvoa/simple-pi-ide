//! Characterization at the feature-facing `PiSession` seam, with real owned
//! pipes/process tracking and only the external executable scripted.
use super::request::{RequestFailure, RequestReply};
use super::*;

struct Fixture {
    root: PathBuf,
    checks: PiChecks,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "spi061-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        std::fs::write(root.join("history"), "Original").unwrap();
        Self {
            root,
            checks: PiChecks::default(),
        }
    }

    fn session(&self, mode: &str) -> PiSession {
        let mut command = Command::new("/usr/bin/python3");
        command
            .args([
                concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/spi061_rpc.py"),
                mode,
            ])
            .arg(&self.root)
            .env_clear()
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let (process, stdin, stdout) = self.checks.spawn(&mut command, &self.root, true).unwrap();
        let session = PiSession {
            stdin: stdin.unwrap(),
            stdout: stdout.unwrap(),
            pending: Vec::new(),
            next_request: 0,
            cwd: self.root.clone(),
            directory: self.root.metadata().unwrap(),
            process,
            identity: None,
            history_key: Some(("fixture".into(), self.root.join("history"))),
            resumed: false,
            session_name: Some("Original".into()),
            selections: None,
        };
        set_nonblocking(&session.stdin).unwrap();
        set_nonblocking(&session.stdout).unwrap();
        session
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.checks.shutdown();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn spi061_characterize_correlated_payloads_and_interleaved_records() {
    for mode in ["success", "noise"] {
        let fixture = Fixture::new();
        let mut session = fixture.session(mode);
        let info = session.session_info().ok().unwrap();
        assert_eq!(
            (
                info.session_id.as_str(),
                info.total_messages,
                info.token_total,
                info.cost
            ),
            ("fixture", 7, 50, 0.25)
        );
        assert_eq!(
            session.last_assistant_text().ok().unwrap().as_deref(),
            Some("Exact output\n🦀 **Markdown**")
        );
        assert_eq!(
            session.tree().unwrap(),
            SessionTree {
                nodes: vec![],
                leaf_id: None
            }
        );
        assert_eq!(
            session.rename("  Confirmed 🦀  ").ok().unwrap(),
            "Confirmed 🦀"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("history")).unwrap(),
            "Confirmed 🦀"
        );
    }
}

#[test]
fn spi061_characterize_negative_and_unconfirmed_rename_are_distinct() {
    for mode in [
        "negative",
        "wrong-command",
        "wrong-type",
        "invalid-success",
        "malformed",
        "eof",
        "partial-eof",
        "wrong-name",
    ] {
        let fixture = Fixture::new();
        let mut session = fixture.session(mode);
        let outcome = session.rename("Requested");
        assert!(
            if mode == "negative" {
                matches!(outcome, Err(RenameFailure::Rejected))
            } else {
                matches!(outcome, Err(RenameFailure::Unconfirmed))
            },
            "{mode}"
        );
        assert_eq!(session.session_name.as_deref(), Some("Original"));
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("history")).unwrap(),
            if mode == "negative" {
                "Original"
            } else {
                "Requested"
            }
        );
    }
}

#[test]
fn spi061_characterize_read_rejection_and_payload_validation() {
    for mode in [
        "negative",
        "wrong-command",
        "wrong-type",
        "invalid-success",
        "malformed",
        "eof",
        "partial-eof",
        "oversized",
        "bad-payload",
    ] {
        let fixture = Fixture::new();
        assert!(
            matches!(
                fixture.session(mode).session_info(),
                Err(SessionInfoFailure::Unavailable)
            ),
            "stats {mode}"
        );
        assert!(
            matches!(
                fixture.session(mode).last_assistant_text(),
                Err(SessionInfoFailure::Unavailable)
            ),
            "copy {mode}"
        );
        assert_eq!(
            fixture.session(mode).tree(),
            Err(TreeFailure::Unavailable),
            "tree {mode}"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("history")).unwrap(),
            "Original"
        );
    }
    let fixture = Fixture::new();
    assert!(matches!(
        fixture.session("null-payload").last_assistant_text(),
        Ok(None)
    ));
}

#[test]
fn spi061_characterize_one_deadline_for_noise_and_open_pipes() {
    for mode in ["only-noise", "held-open"] {
        let fixture = Fixture::new();
        let mut session = fixture.session(mode);
        let start = Instant::now();
        assert!(
            session
                .info_command(
                    "get_session_stats",
                    json!({}),
                    start + Duration::from_millis(150)
                )
                .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2), "{mode}");
    }
}

#[test]
fn spi061_closed_session_preserves_distinct_failure_mapping() {
    // A closed session cannot deliver or confirm a request. Rename stays
    // uncertain with history untouched; read-only helpers stay unavailable.
    // The exclusive &mut PiSession is still the only owner of these pipes.
    let fixture = Fixture::new();
    let mut session = fixture.session("success");
    fixture.checks.begin_shutdown();
    assert!(matches!(
        session.rename("Requested"),
        Err(RenameFailure::Unconfirmed)
    ));
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("history")).unwrap(),
        "Original"
    );
    assert!(matches!(
        session.session_info(),
        Err(SessionInfoFailure::Unavailable)
    ));
    assert!(matches!(
        session.last_assistant_text(),
        Err(SessionInfoFailure::Unavailable)
    ));
    assert!(matches!(session.tree(), Err(TreeFailure::Unavailable)));
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("history")).unwrap(),
        "Original"
    );
}

#[test]
fn spi061_request_write_bounds_stay_bounded_and_uncertain() {
    // Over the shared record bound the request is rejected before any byte
    // reaches the pipe, so a mutation cannot have been delivered. Within the
    // bound the request is delivered, correlated and observable at the boundary.
    let fixture = Fixture::new();
    let mut session = fixture.session("record");
    let oversized = json!({"padding": "x".repeat(MAX_RECORD)});
    let outcome = session.request(
        "info",
        "get_session_stats",
        oversized,
        Instant::now() + Duration::from_secs(5),
    );
    assert!(matches!(outcome, Err(RequestFailure::NotSent)));
    assert!(
        !fixture.root.join("received.jsonl").exists(),
        "an over-bound request must not reach the pipe"
    );
    let reply = session.request(
        "info",
        "get_session_stats",
        json!({}),
        Instant::now() + Duration::from_secs(5),
    );
    assert!(matches!(reply, Ok(RequestReply::Accepted(_))));
    let recorded = std::fs::read_to_string(fixture.root.join("received.jsonl")).unwrap();
    let sent: Vec<Value> = recorded
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["type"], json!("get_session_stats"));
    assert!(
        sent[0]["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("ide-info-"))
    );
}

#[test]
fn spi061_stuck_write_is_bounded_and_reported_possibly_sent() {
    // The scripted boundary never reads its stdin, so a large request cannot
    // complete. The deadline bounds the stuck write and the partial delivery is
    // reported as uncertain, never as "not sent".
    let fixture = Fixture::new();
    let mut session = fixture.session("blocked-write");
    let ready = fixture.root.join("ready");
    let started = Instant::now() + Duration::from_secs(5);
    while !ready.exists() {
        assert!(Instant::now() < started, "boundary did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let outcome = session.request(
        "info",
        "get_session_stats",
        json!({"padding": "x".repeat(1024 * 1024)}),
        Instant::now() + Duration::from_millis(500),
    );
    assert!(matches!(outcome, Err(RequestFailure::PossiblySent)));
}
