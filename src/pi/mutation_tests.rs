//! SPI-062 characterization of the mutating fork/clone/compact loops at the
//! feature-facing `PiSession` seam. These tests pin the transport outcome
//! mapping before and after consolidating the loops onto the SPI-061
//! request primitive: a mutation's negative, lost, malformed or timed-out
//! answer is never success and never an automatic retry, while external
//! side effects are preserved and honestly reported.
use super::*;

struct Fixture {
    root: PathBuf,
    checks: PiChecks,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "spi062-{}-{}",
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
                concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/spi062_rpc.py"),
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

    fn received(&self) -> usize {
        std::fs::read_to_string(self.root.join("received.jsonl"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    fn history(&self) -> String {
        std::fs::read_to_string(self.root.join("history")).unwrap()
    }

    fn side_effect_exists(&self) -> bool {
        self.root.join("forked-session.jsonl").is_file()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.checks.shutdown();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const UNCERTAIN_COMPACTION: (bool, &str) = (
    true,
    "The IDE could not confirm compaction. Pi may have saved a result. Close the IDE and reopen this session in Pi to verify before retrying.",
);

#[test]
fn spi062_fork_and_clone_commits_are_confirmed_through_the_envelope() {
    let fixture = Fixture::new();
    let mut session = fixture.session("success");
    assert_eq!(
        session.fork("e1").ok(),
        Some(ForkResult {
            cancelled: false,
            text: "t".into()
        })
    );
    assert!(fixture.side_effect_exists());
    assert_eq!(fixture.history(), "Original");
    assert_eq!(fixture.received(), 1);

    let fixture = Fixture::new();
    let mut session = fixture.session("success");
    assert_eq!(
        session.clone_session().ok(),
        Some(ForkResult {
            cancelled: false,
            text: "t".into()
        })
    );
    assert!(fixture.side_effect_exists());
    assert_eq!(fixture.history(), "Original");
    assert_eq!(fixture.received(), 1);
}

#[test]
fn spi062_mutation_negative_after_side_effect_is_unconfirmed_and_never_retried() {
    // A post-fork extension/runtime replacement can report success:false
    // after the new session file already exists. That is unconfirmed, never
    // a safe rejection and never grounds for a transparent retry.
    let fixture = Fixture::new();
    let mut session = fixture.session("fork-negative-after-effect");
    assert!(matches!(session.fork("e1"), Err(ForkFailure::Unconfirmed)));
    assert!(fixture.side_effect_exists(), "side effect must persist");
    assert_eq!(fixture.history(), "Original");
    assert_eq!(fixture.received(), 1, "no automatic retry");
}

#[test]
fn spi062_lost_mutation_acknowledgement_is_unconfirmed_and_never_retried() {
    let fixture = Fixture::new();
    let mut session = fixture.session("fork-lost-ack");
    assert!(matches!(session.fork("e1"), Err(ForkFailure::Unconfirmed)));
    assert!(fixture.side_effect_exists(), "side effect must persist");
    assert_eq!(fixture.received(), 1, "no automatic retry");

    let fixture = Fixture::new();
    let mut session = fixture.session("compact-lost-ack");
    assert_eq!(session.compact(""), Err(UNCERTAIN_COMPACTION));
    assert!(fixture.history().contains("compaction"));
    assert_eq!(fixture.received(), 1, "no automatic retry");
}

#[test]
fn spi062_malformed_mutation_results_cannot_become_success() {
    let fixture = Fixture::new();
    let mut session = fixture.session("fork-malformed-result");
    assert!(matches!(session.fork("e1"), Err(ForkFailure::Unconfirmed)));
    assert!(fixture.side_effect_exists());

    let fixture = Fixture::new();
    let mut session = fixture.session("fork-wrong-command");
    assert!(matches!(session.fork("e1"), Err(ForkFailure::Unconfirmed)));

    // success:true with a shape the feature cannot validate stays uncertain;
    // the committed side effect is preserved, never claimed as rolled back.
    let fixture = Fixture::new();
    let mut session = fixture.session("compact-malformed");
    assert_eq!(session.compact(""), Err(UNCERTAIN_COMPACTION));
    assert!(fixture.history().contains("compaction"));
}

#[test]
fn spi062_interleaved_noise_and_stale_correlation_are_ignored() {
    let fixture = Fixture::new();
    let mut session = fixture.session("stale-then-valid");
    assert_eq!(
        session.fork("e1").ok(),
        Some(ForkResult {
            cancelled: false,
            text: "t".into()
        })
    );
    assert_eq!(fixture.received(), 1);

    let fixture = Fixture::new();
    let mut session = fixture.session("stale-then-valid");
    assert_eq!(
        session.compact(""),
        Ok(("SPI062 boundary summary".to_owned(), 1234))
    );

    let fixture = Fixture::new();
    let mut session = fixture.session("stale-then-valid");
    assert_eq!(
        session.fork_messages().ok(),
        Some(vec![ForkMessage {
            entry_id: "e1".into(),
            text: "first".into()
        }])
    );
}

#[test]
fn spi062_read_only_rejection_stays_unavailable_not_unconfirmed() {
    let fixture = Fixture::new();
    let mut session = fixture.session("read-negative");
    assert!(matches!(
        session.fork_messages(),
        Err(ForkFailure::Unavailable)
    ));
    assert_eq!(fixture.history(), "Original");
    assert!(!fixture.side_effect_exists());
}

#[test]
fn spi062_operation_deadline_is_uncertain_neither_cancellation_nor_rollback() {
    // The scripted boundary consumes the request but never answers. The
    // operation deadline must settle the wait as an uncertain outcome; a
    // transport deadline is not proof the mutation did not commit.
    let fixture = Fixture::new();
    let mut session = fixture.session("silent");
    let start = Instant::now();
    let outcome = session.fork_command(
        "fork",
        json!({"entryId": "e1"}),
        start + Duration::from_millis(300),
    );
    assert!(matches!(outcome, Err(ForkFailure::Unconfirmed)));
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(fixture.history(), "Original");
}

#[test]
fn spi062_compact_operation_deadline_is_uncertain_neither_cancellation_nor_rollback() {
    // The boundary consumes the request but never answers. The 300-second
    // compaction window is exercised here at a scaled bound: an expired
    // deadline settles as uncertain, never as cancellation, rollback or
    // proof that Pi left the session unchanged.
    let fixture = Fixture::new();
    let mut session = fixture.session("silent");
    let start = Instant::now();
    let outcome = session.compact_with_deadline("Keep", start + Duration::from_millis(300));
    assert_eq!(outcome, Err(UNCERTAIN_COMPACTION));
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(fixture.history(), "Original");
}

#[test]
fn spi062_partial_write_is_reported_uncertain_not_delivered() {
    // The boundary never reads its stdin, so a request beyond the pipe bound
    // cannot complete delivery. A partial write is uncertain, never a safe
    // "not sent", success or grounds for retry.
    let fixture = Fixture::new();
    let mut session = fixture.session("blocked-write");
    let ready = fixture.root.join("ready");
    let started = Instant::now() + Duration::from_secs(5);
    while !ready.exists() {
        assert!(Instant::now() < started, "boundary did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let instructions = "x".repeat(1024 * 1024);
    let outcome =
        session.compact_with_deadline(&instructions, Instant::now() + Duration::from_millis(500));
    assert_eq!(outcome, Err(UNCERTAIN_COMPACTION));
    assert_eq!(fixture.history(), "Original");
}

#[test]
fn spi062_compact_negative_replies_keep_allowlisted_notices() {
    for (mode, expected) in [
        (
            "compact-negative-allowlisted",
            "Pi could not compact: nothing to compact (session too small).",
        ),
        (
            "compact-negative-already",
            "Pi could not compact: this session is already compacted.",
        ),
        (
            "compact-negative-cancelled",
            "Pi could not compact: compaction was cancelled.",
        ),
        (
            "compact-negative-private",
            "Pi could not compact. No success was confirmed. Inspect this session in Pi before retrying.",
        ),
    ] {
        let fixture = Fixture::new();
        let mut session = fixture.session(mode);
        let outcome = session.compact("Keep the SPI062 marker");
        assert!(matches!(outcome, Err((false, _))), "{mode}");
        let (uncertain, message) = outcome.unwrap_err();
        assert!(!uncertain, "{mode}");
        assert_eq!(message, expected, "{mode}");
        // Arbitrary provider/extension diagnostics never reach the notice.
        assert!(
            !message.contains("credential") && !message.contains("synthetic-private"),
            "{mode}: {message}"
        );
        assert_eq!(fixture.history(), "Original", "{mode}");
    }
}
