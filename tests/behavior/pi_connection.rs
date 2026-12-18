//! `pi_connection` capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::assert_composer_text_and_caret;
use crate::shared::click_send_and_assert;
use crate::shared::click_sidebar_item;
use crate::shared::install_chat_pi;
use crate::shared::install_readiness_pi;
use crate::shared::isolated_pi_environment;
use crate::shared::open_fixture_composer;
use crate::shared::open_readiness_composer;
use crate::shared::read_a11y_texts;
use crate::shared::settle_for_a11y;
use crate::support::DisposableFixture;
use gpui::TestAppContext;

/// SPI-014: sending starts readiness validation without losing the draft.
#[gpui::test]
async fn send_exposes_pi_readiness_action_without_consuming_the_draft(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
    vctx.simulate_input("Keep this retry draft");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("send-message").is_some(),
        "an unsent chat must expose the production Send readiness action"
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
}

/// Tab must leave the editable composer for Send; Space activates only there.
#[gpui::test]
async fn spi014_tab_to_send_and_back_preserves_space_editing_and_retry(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("space");
    settle_for_a11y(cx, &mut vctx);
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft ", 22);
    assert!(
        vctx.debug_bounds("pi-readiness").is_none(),
        "Space in composer edits, not sends"
    );
    vctx.simulate_keystrokes("tab space");
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible
            .iter()
            .any(|text| text.starts_with("Pi executable not found.")),
        "Tab then Space must activate Send, visible: {visible:?}"
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft ", 22);
    vctx.simulate_keystrokes("shift-tab");
    vctx.simulate_input("still editable");
    settle_for_a11y(cx, &mut vctx);
    assert_composer_text_and_caret(
        cx,
        &mut vctx,
        &window,
        "Keep this retry draft still editable",
        36,
    );
    install_readiness_pi(&fixture, "no-provider");
    vctx.simulate_keystrokes("tab enter");
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible
            .iter()
            .any(|text| text.starts_with("Pi has no usable configured provider/model.")),
        "keyboard retry must expose the new result, visible: {visible:?}"
    );
    assert_composer_text_and_caret(
        cx,
        &mut vctx,
        &window,
        "Keep this retry draft still editable",
        36,
    );
}

/// First-connection rejection must remain busy until its discarded writer is
/// actually reaped, not merely queued for cleanup. Only the external Pi is fake.
#[gpui::test]
async fn spi057_first_connection_retry_waits_for_discarded_writer(cx: &mut TestAppContext) {
    use std::io::{Read, Write};
    for outcome in ["provider", "thinking", "context"] {
        let fixture = DisposableFixture::create();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        // Finish the read-only preview before installing the held writer.
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        install_readiness_pi(
            &fixture,
            if outcome == "provider" {
                "no-provider"
            } else {
                "ready"
            },
        );
        let executable = fixture.root().join("bin/pi");
        let mut script = std::fs::read_to_string(&executable).unwrap();
        if outcome == "thinking" {
            script = script.replace("'levels': ['off']", "'levels': []");
        }
        if outcome == "context" {
            // Remove the owner path only after startup/readiness has begun;
            // restore it after cleanup so retry uses exactly the same cwd.
            script = script.replace(
                "selected = ",
                &format!(
                    "os.rename({:?}, {:?})\nselected = ",
                    fixture.project_dir(),
                    fixture.root().join("held-project")
                ),
            );
        }
        {
            use std::fmt::Write as _;
            write!(
                &mut script,
                r"
import socket
with socket.socket() as barrier:
    barrier.settimeout(5)
    barrier.connect(('127.0.0.1', {port}))
    barrier.sendall(b'E')
    assert barrier.recv(1) == b'G'
    barrier.sendall(b'X')
",
                port = listener.local_addr().unwrap().port()
            )
            .expect("writing to a String cannot fail");
        }
        std::fs::write(&executable, script).unwrap();
        // Queue Send without automatically draining its background tasks.
        vctx.update(|window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("tab").unwrap(), cx)
        });
        vctx.update(|window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx)
        });
        let expected = match outcome {
            "provider" => "Pi has no usable configured provider/model.",
            "thinking" => "Pi's selected thinking level is unavailable",
            _ => "Working folder unavailable.",
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        // Stop immediately after the foreground readiness result. The next
        // background task (explicit close) is migrated to a real worker, just
        // as SPI-053 does for held RPC reads in this deterministic scheduler.
        loop {
            let texts = read_a11y_texts(cx, *window);
            if texts.iter().any(|t| t.contains(expected)) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{outcome}: no rejection: {texts:?}"
            );
            cx.dispatcher.tick(false);
        }
        cx.dispatcher.allow_parking();
        let dispatcher = cx.dispatcher.clone();
        let worker = std::thread::spawn(move || while dispatcher.tick(true) {});
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline, "{outcome}: no EOF");
                    std::thread::yield_now();
                }
                Err(e) => panic!("{e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut signal = [0];
        stream.read_exact(&mut signal).unwrap();
        assert_eq!(signal, [b'E']);
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        // An attempted retry while held must neither dispatch nor queue a send.
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let retry_texts = read_a11y_texts(cx, *window);
        // Release before asserting so failures cannot strand the fixture. The
        // acknowledgement proves the child was alive through these UI checks,
        // rather than silently reaching the reaper's forced-kill safety bound.
        stream.write_all(b"G").unwrap();
        stream.read_exact(&mut signal).unwrap();
        worker.join().unwrap();
        assert_eq!(signal, [b'X']);
        for texts in [&texts, &retry_texts] {
            assert!(
                texts.iter().any(|t| t == "Checking Pi…")
                    && texts
                        .iter()
                        .any(|t| t.contains("Send unavailable while Pi is being checked")),
                "{outcome}: retry exposed before reap: {texts:?}"
            );
            assert!(
                !texts
                    .iter()
                    .any(|t| t.contains("Another IDE run is active")),
                "{outcome}: {texts:?}"
            );
        }
        settle_for_a11y(cx, &mut vctx);
        if outcome == "context" {
            std::fs::rename(fixture.root().join("held-project"), fixture.project_dir()).unwrap();
        }
        assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
        install_chat_pi(&fixture, "success");
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("Turn 1: Keep this retry draft |")),
            "{outcome}: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("Another IDE run is active")),
            "{outcome}: {texts:?}"
        );
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi014_missing_pi_and_provider_have_distinct_guidance_and_draft_retries(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let missing = click_send_and_assert(cx, &window, &mut vctx, "Pi executable not found.");
    let status = vctx.debug_bounds("pi-readiness").unwrap();
    assert!(
        status.right() <= gpui::px(960.),
        "actionable guidance must fit inside the window: {status:?}"
    );
    assert!(
        status.bottom() <= gpui::px(640.),
        "guidance must remain visible: {status:?}"
    );
    assert!(
        missing
            .iter()
            .any(|text| text.contains("`pi --version`") && text.contains("PATH"))
    );
    // A real subprocess becomes discoverable on retry without recreating the
    // window or moving the draft. No global PATH mutation is needed.
    install_readiness_pi(&fixture, "no-provider");
    let provider = click_send_and_assert(
        cx,
        &window,
        &mut vctx,
        "Pi has no usable configured provider/model.",
    );
    assert!(
        provider
            .iter()
            .any(|text| text.contains("sign in there") && text.contains("/model"))
    );
    assert!(
        !provider
            .iter()
            .any(|text| text.starts_with("Pi executable not found."))
    );
    install_chat_pi(&fixture, "success");
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let ready = read_a11y_texts(cx, *window);
    assert!(
        ready
            .iter()
            .any(|text| text.starts_with("Turn 1: Keep this retry draft |")),
        "retry now sends the retained draft: {ready:?}"
    );
    assert!(
        !ready
            .iter()
            .any(|text| text.starts_with("Pi has no usable configured provider/model."))
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert!(
        !fixture.root().join("pi-agent/sessions").exists(),
        "scripted boundary does not write real Pi history"
    );
}

#[gpui::test]
async fn spi014_no_selected_model_keeps_the_draft_and_points_to_pi(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_readiness_pi(&fixture, "no-model");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    click_send_and_assert(
        cx,
        &window,
        &mut vctx,
        "Pi has no usable configured provider/model.",
    );
}

#[gpui::test]
async fn spi014_startup_rpc_and_malformed_failures_are_safe_and_retryable(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_readiness_pi(&fixture, "exit");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    for outcome in ["exit", "rpc-error", "malformed", "oversized"] {
        install_readiness_pi(&fixture, outcome);
        let visible = click_send_and_assert(cx, &window, &mut vctx, "Pi readiness check failed.");
        assert!(
            visible
                .iter()
                .any(|text| text.contains("/trust") && text.contains("never approves"))
        );
    }
}

#[gpui::test]
async fn spi014_executable_with_broken_interpreter_has_install_guidance(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pi"), "#!/nonexistent-spi014-interpreter\n").unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let launch = isolated_pi_environment(&fixture, bin.into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    click_send_and_assert(cx, &window, &mut vctx, "Pi could not start.");
}

#[gpui::test]
async fn spi014_nonresponsive_pi_times_out_and_retry_still_works(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_readiness_pi(&fixture, "timeout");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let start = std::time::Instant::now();
    click_send_and_assert(cx, &window, &mut vctx, "Pi readiness check timed out.");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(20),
        "bounded child lifetime"
    );
    let child_pid =
        std::fs::read_to_string(fixture.project_dir().join("SPI014_CHILD_PID")).unwrap();
    assert!(
        !std::process::Command::new("/bin/kill")
            .args(["-0", child_pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success(),
        "timed-out Pi child must be terminated and reaped before retry is offered"
    );
    install_chat_pi(&fixture, "success");
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible
            .iter()
            .any(|text| text.starts_with("Turn 1: Keep this retry draft |")),
        "retry after timeout sends: {visible:?}"
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
}

/// Opt-in actual Pi integration: uses the production Send path, actual installed
/// executable, empty disposable HOME/agent directory, and no inherited keys.
/// No network provider request or real user auth/config is used.
#[gpui::test]
// SPI-064: probe-dependent actual-Pi check; compiles with the dev-probes
// feature only (default production builds exclude the probe modules).
#[cfg(feature = "dev-probes")]
#[ignore = "requires actual locally installed Pi; run explicitly on macOS"]
async fn spi014_actual_pi_without_credentials_respects_trust_and_retains_draft(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    assert!(fixture.is_isolated_from_personal_state());
    let pi = simple_pi_ide::pi_probe::discover_pi().expect("actual Pi installed on PATH");
    let actual_bin = fixture.root().join("actual-bin");
    std::fs::create_dir_all(&actual_bin).unwrap();
    std::os::unix::fs::symlink(&pi, actual_bin.join("pi")).unwrap();
    let path = std::env::join_paths([
        actual_bin,
        "/opt/homebrew/bin".into(),
        "/usr/bin".into(),
        "/bin".into(),
    ])
    .unwrap();
    let launch = isolated_pi_environment(&fixture, path);
    std::fs::write(
        fixture.root().join("pi-agent/settings.json"),
        r#"{"defaultProvider":"openai","defaultModel":"gpt-4o","defaultProjectTrust":"ask"}"#,
    )
    .unwrap();
    std::fs::write(fixture.root().join("pi-agent/auth.json"), "{}").unwrap();
    // Project extension would leave an observable marker if the IDE bypassed
    // Pi's default ask/skip decision in noninteractive RPC mode.
    let extensions = fixture.project_dir().join(".pi/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    std::fs::write(
        extensions.join("trust-canary.js"),
        r"import fs from 'node:fs';
export default function () { fs.writeFileSync('UNTRUSTED_EXTENSION_EXECUTED', 'unsafe'); }
",
    )
    .unwrap();
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    click_send_and_assert(
        cx,
        &window,
        &mut vctx,
        "Pi has no usable configured provider/model.",
    );
    assert!(
        !fixture
            .project_dir()
            .join("UNTRUSTED_EXTENSION_EXECUTED")
            .exists(),
        "untrusted project extension must not execute"
    );
    assert!(
        !fixture.root().join("pi-agent/trust.json").exists(),
        "IDE must not write trust approvals"
    );
    assert!(
        !fixture.root().join("pi-agent/sessions").exists(),
        "no saved session in a readiness check"
    );
    // Positive control: an explicitly saved decision in the disposable Pi
    // configuration is inherited on retry. The IDE adds no trust flags or
    // decisions, and the same canary must now execute.
    let trust = serde_json::json!({
        std::fs::canonicalize(fixture.project_dir()).unwrap().display().to_string(): true
    })
    .to_string();
    std::fs::write(fixture.root().join("pi-agent/trust.json"), &trust).unwrap();
    click_send_and_assert(
        cx,
        &window,
        &mut vctx,
        "Pi has no usable configured provider/model.",
    );
    assert!(
        fixture
            .project_dir()
            .join("UNTRUSTED_EXTENSION_EXECUTED")
            .exists(),
        "saved Pi trust must allow the canary (positive control)"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("pi-agent/trust.json")).unwrap(),
        trust
    );
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("pi-agent/auth.json")).unwrap(),
        "{}"
    );
}

#[gpui::test]
async fn spi014_readiness_errors_stay_with_their_own_draft(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    click_send_and_assert(cx, &window, &mut vctx, "Pi executable not found.");
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("pi-readiness").is_none(),
        "a new draft must not inherit another draft's error"
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible
            .iter()
            .any(|text| text.starts_with("Pi executable not found."))
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
}

#[gpui::test]
async fn spi014_empty_draft_or_missing_working_folder_cannot_check_pi(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("cmd-a backspace");
    vctx.simulate_input("  ");
    settle_for_a11y(cx, &mut vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("pi-readiness").is_none(),
        "blank draft must not launch Pi"
    );
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("draft");
    std::fs::remove_dir_all(fixture.project_dir()).unwrap();
    // Force a normal render after an outside folder removal.
    window.update(cx, |_, _, cx| cx.notify()).unwrap();
    settle_for_a11y(cx, &mut vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("pi-readiness").is_none(),
        "missing folder must not fall back to app cwd"
    );
}
