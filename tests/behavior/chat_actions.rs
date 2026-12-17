//! `chat_actions` capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::assert_composer_text_and_caret;
use crate::shared::install_spi026_profile;
use crate::shared::install_spi045_history;
use crate::shared::isolated_pi_environment;
use crate::shared::open_readiness_composer;
use crate::shared::open_session_chooser;
use crate::shared::read_a11y_texts;
use crate::shared::settle_for_a11y;
use crate::shared::spi026_profile;
use crate::shared::spi030_click;
use crate::shared::spi045_session_files;
use crate::shared::spi045_slash;
use crate::support::DisposableFixture;
use gpui::TestAppContext;

// SPI-046: clone through the same production slash/confirmation path as users.
#[gpui::test]
async fn spi046_clone_preserves_source_and_retains_all_history_in_distinct_session(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi045_slash(cx, &mut vctx, "/clone");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Clone session")
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(spi045_session_files(&history), vec![history.clone()]);
    spi045_slash(cx, &mut vctx, "/clone");
    spi030_click(cx, &mut vctx, "confirm-clone");
    let files = spi045_session_files(&history);
    assert_eq!(files.len(), 2);
    let clone = files.iter().find(|p| **p != history).unwrap();
    let cloned = std::fs::read_to_string(clone).unwrap();
    let header: serde_json::Value = serde_json::from_str(cloned.lines().next().unwrap()).unwrap();
    assert_ne!(header["id"], "00000000-0000-4000-8000-000000000031");
    assert_eq!(
        header["cwd"],
        fixture
            .project_dir()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    let texts = read_a11y_texts(cx, *window);
    for retained in [
        "SPI031 saved question",
        "SPI031 saved answer",
        "SPI045 selected second question",
    ] {
        assert!(
            texts.iter().any(|t| t == retained),
            "missing {retained}: {texts:?}"
        );
        assert!(cloned.contains(retained));
    }
    spi045_slash(cx, &mut vctx, "/session");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| *t == format!("Session ID: {}", header["id"].as_str().unwrap()))
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("SPI046 clone-only continuation");
    spi030_click(cx, &mut vctx, "send-message");
    assert!(
        std::fs::read_to_string(clone)
            .unwrap()
            .contains("SPI046 clone-only continuation")
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    let binding: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            fixture
                .root()
                .join("state/session-associations")
                .join(format!("{}.json", header["id"].as_str().unwrap())),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(binding["project_path"], header["cwd"]);
    assert_eq!(binding["effective_cwd"], header["cwd"]);
    assert_eq!(
        binding["session_file"],
        clone.canonicalize().unwrap().to_str().unwrap()
    );
    assert!(!fixture.root().join("state/worktrees").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi046_pi_veto_and_uncertain_failures_preserve_source_and_recovery(
    cx: &mut TestAppContext,
) {
    for failure in [
        "fork-cancel",
        "fork-fail",
        "fork-state-fail",
        "fork-history-fail",
        "fork-disconnect",
        "fork-error-after-effect",
        "association",
    ] {
        let fixture = DisposableFixture::create();
        let history = install_spi045_history(&fixture);
        let original = std::fs::read(&history).unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        if failure == "association" {
            let bindings = fixture.root().join("state/session-associations");
            std::fs::remove_dir_all(&bindings).unwrap();
            std::fs::write(bindings, "external obstruction").unwrap();
        } else {
            std::fs::write(fixture.root().join(failure), "").unwrap();
        }
        spi045_slash(cx, &mut vctx, "/clone");
        vctx.simulate_keystrokes("enter");
        settle_for_a11y(cx, &mut vctx);
        let expected = if failure == "fork-cancel" {
            "You canceled the clone"
        } else {
            "Could not confirm the clone's identity"
        };
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|t| t.contains(expected)),
            "{failure}: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("synthetic-private-diagnostic"))
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        let files = spi045_session_files(&history);
        assert_eq!(
            files.len(),
            if matches!(failure, "fork-cancel" | "fork-fail") {
                1
            } else {
                2
            }
        );
        let snapshots: Vec<_> = files.iter().map(|p| std::fs::read(p).unwrap()).collect();
        if failure != "fork-cancel" {
            // No second clone or prompt after an uncertain mutating response.
            vctx.simulate_keystrokes("enter");
            settle_for_a11y(cx, &mut vctx);
        }
        spi030_click(cx, &mut vctx, "close-fork");
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.contains(expected))
        );
        if failure == "fork-cancel" {
            std::fs::remove_file(fixture.root().join(failure)).unwrap();
            spi045_slash(cx, &mut vctx, "/clone");
            vctx.simulate_keystrokes("enter");
            settle_for_a11y(cx, &mut vctx);
            assert_eq!(spi045_session_files(&history).len(), 2);
        } else {
            spi030_click(cx, &mut vctx, "chat-composer");
            vctx.simulate_input("SPI046 must not send into uncertain clone");
            spi030_click(cx, &mut vctx, "send-message");
            assert_eq!(spi045_session_files(&history), files);
            for (file, snapshot) in files.iter().zip(snapshots) {
                assert_eq!(std::fs::read(file).unwrap(), snapshot);
            }
        }
        assert_eq!(std::fs::read(&history).unwrap(), original);
        assert!(!fixture.root().join("state/worktrees").exists());
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
async fn spi046_clone_keeps_existing_effective_cwd_different_from_project(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let cwd = fixture.root().join("existing-working-folder");
    std::fs::create_dir(&cwd).unwrap();
    let cwd = cwd.canonicalize().unwrap();
    let mut entries: Vec<serde_json::Value> = std::fs::read_to_string(&history)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    entries[0]["cwd"] = serde_json::json!(cwd);
    std::fs::write(
        &history,
        entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
    )
    .unwrap();
    let id = entries[0]["id"].as_str().unwrap();
    let bindings = fixture.root().join("state/session-associations");
    std::fs::create_dir_all(&bindings).unwrap();
    std::fs::write(
        bindings.join(format!("{id}.json")),
        serde_json::to_vec(&serde_json::json!({
            "version": 1, "session_id": id, "session_file": history.canonicalize().unwrap(),
            "project_path": fixture.project_dir().canonicalize().unwrap(), "effective_cwd": cwd
        }))
        .unwrap(),
    )
    .unwrap();
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi045_slash(cx, &mut vctx, "/clone");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let fork = spi045_session_files(&history)
        .into_iter()
        .find(|p| *p != history)
        .unwrap();
    let fork_text = std::fs::read_to_string(&fork).unwrap();
    let header: serde_json::Value =
        serde_json::from_str(fork_text.lines().next().unwrap()).unwrap();
    let binding: serde_json::Value = serde_json::from_slice(
        &std::fs::read(bindings.join(format!("{}.json", header["id"].as_str().unwrap()))).unwrap(),
    )
    .unwrap();
    assert_eq!(binding["effective_cwd"], cwd.to_str().unwrap());
    assert_eq!(
        binding["project_path"],
        fixture
            .project_dir()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert_ne!(binding["effective_cwd"], binding["project_path"]);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| *t == format!("Effective working path: {}", cwd.display()))
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert!(!fixture.root().join("state/worktrees").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[test]
#[ignore = "requires macOS GUI/Accessibility, actual Pi 1.9, and a built production binary"]
fn spi046_actual_pi_native_clone_cancellation_and_shared_folder_warning() {
    let evidence = std::env::temp_dir().join(format!("spi046-native-{}", std::process::id()));
    let status = std::process::Command::new("python3")
        .args(["-B", "tests/native_spi046.py", "--actual-pi"])
        .arg(std::env::var_os("SPI_ACTUAL_PI").unwrap_or_else(|| "/opt/homebrew/bin/pi".into()))
        .arg("--evidence-dir")
        .arg(&evidence)
        .status()
        .unwrap();
    assert!(status.success(), "native evidence: {}", evidence.display());
}

// SPI-047: production slash/dialog boundary, scripted external Pi only.
#[gpui::test]
async fn spi047_compact_collects_optional_input_and_reports_only_validated_outcomes(
    cx: &mut TestAppContext,
) {
    for mode in [
        "success",
        "compact-fail",
        "compact-malformed",
        "compact-disconnect",
    ] {
        let fixture = DisposableFixture::create();
        let history = install_spi045_history(&fixture);
        let original = std::fs::read(&history).unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        spi045_slash(cx, &mut vctx, "/compact");
        let texts = read_a11y_texts(cx, *window);
        assert!(texts.iter().any(|t| t == "Compact Pi session"), "{texts:?}");
        vctx.simulate_keystrokes("escape");
        settle_for_a11y(cx, &mut vctx);
        assert_eq!(std::fs::read(&history).unwrap(), original);
        if mode != "success" {
            std::fs::write(fixture.root().join(mode), "").unwrap();
        }
        spi045_slash(cx, &mut vctx, "/compact");
        vctx.simulate_input("Keep the SPI047 marker");
        spi030_click(cx, &mut vctx, "confirm-compact");
        let texts = read_a11y_texts(cx, *window);
        let completed = texts
            .iter()
            .any(|t| t.starts_with("Pi completed compaction."));
        assert_eq!(completed, mode == "success", "{mode}: {texts:?}");
        if mode == "success" {
            let saved = std::fs::read_to_string(&history).unwrap();
            assert!(saved.contains("Keep the SPI047 marker"), "{saved}");
            assert!(
                texts
                    .iter()
                    .any(|t| t.contains("SPI047 actual boundary summary")),
                "{texts:?}"
            );
        } else {
            assert!(
                texts
                    .iter()
                    .any(|t| t.contains("could not confirm compaction")
                        || t.contains("Pi could not compact")),
                "{texts:?}"
            );
            assert!(
                !texts
                    .iter()
                    .any(|t| t.contains("synthetic-private-diagnostic"))
            );
        }
        spi030_click(cx, &mut vctx, "close-compact");
        if matches!(mode, "compact-malformed" | "compact-disconnect") {
            spi030_click(cx, &mut vctx, "chat-composer");
            vctx.simulate_input("SPI047 must not send through uncertain connection");
            spi030_click(cx, &mut vctx, "send-message");
            assert_eq!(std::fs::read(&history).unwrap(), original);
            let texts = read_a11y_texts(cx, *window);
            assert!(
                texts.iter().any(|t| t.contains("connection was closed")),
                "{texts:?}"
            );
        } else if mode == "compact-fail" {
            std::fs::remove_file(fixture.root().join(mode)).unwrap();
            spi045_slash(cx, &mut vctx, "/compact");
            // Blank instructions use Pi's default, not a synthetic prompt.
            spi030_click(cx, &mut vctx, "confirm-compact");
            assert!(
                read_a11y_texts(cx, *window)
                    .iter()
                    .any(|t| t.starts_with("Pi completed compaction."))
            );
            let saved = std::fs::read_to_string(&history).unwrap();
            assert!(!saved.contains("/compact"));
            assert!(saved.contains("SPI047 actual boundary summary: "));
        }
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
async fn spi047_compact_without_session_preserves_unsent_command(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi045_history(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    spi045_slash(cx, &mut vctx, "/compact");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("/compact is unavailable: this chat has no open Pi session")),
        "{texts:?}"
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "/compact", 8);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[test]
#[ignore = "requires native macOS accessibility and a supported actual Pi 1.9 executable"]
fn spi047_actual_pi_native_compaction_error_and_cli_reopen() {
    let evidence = std::env::temp_dir().join(format!("spi047-native-{}", std::process::id()));
    let status = std::process::Command::new("python3")
        .args(["-B", "tests/native_spi047.py", "--actual-pi"])
        .arg(std::env::var_os("SPI_ACTUAL_PI").expect("set SPI_ACTUAL_PI to supported Pi 1.9"))
        .arg("--evidence-dir")
        .arg(&evidence)
        .status()
        .unwrap();
    assert!(status.success(), "native evidence: {}", evidence.display());
}

// SPI-053: a production /copy with no connection must not reserve the runtime.
// A second /copy and a fresh Send must still execute instead of inheriting
// a phantom busy operation.
#[gpui::test]
async fn spi053_copy_without_session_keeps_chat_available(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let sentinel = "SPI053 unchanged clipboard";
    cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(sentinel.to_owned())));
    for _ in 0..2 {
        spi045_slash(cx, &mut vctx, "/copy");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("No assistant response to copy")),
            "{texts:?}"
        );
        assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
        assert_eq!(
            cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap()),
            sentinel
        );
    }
    // Sending a fresh draft must not be disabled by a failed acquisition.
    // Test this before Quit: child shutdown is now irreversible even when the
    // test platform's final native termination is a no-op.
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("SPI053 usable after session-less copy");
    spi030_click(cx, &mut vctx, "send-message");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "SPI053 usable after session-less copy"),
        "{texts:?}"
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    let inbox: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture.root().join("inbox.json")).unwrap()).unwrap();
    assert_eq!(inbox["message"], "SPI053 usable after session-less copy");
    spi045_slash(cx, &mut vctx, "/quit");
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|text| text == "Closing Simple Pi IDE"));
    assert!(
        !texts.iter().any(|text| text == "Stop Runs and Quit"),
        "no phantom activity may require a quit guard"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// SPI-048: production composer/chooser and actual clipboard interface; only
// the external Pi executable is scripted here. Native paste is tested separately.
#[gpui::test]
async fn spi048_copy_uses_pi_text_and_preserves_clipboard_on_empty_or_failed_read(
    cx: &mut TestAppContext,
) {
    for mode in [
        "success",
        "copy-null",
        "copy-whitespace",
        "copy-empty",
        "copy-fail",
        "copy-malformed",
        "copy-disconnect",
    ] {
        let fixture = DisposableFixture::create();
        let history = install_spi045_history(&fixture);
        let original = std::fs::read(&history).unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let sentinel = "SPI048 clipboard sentinel";
        cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(sentinel.to_owned())));
        spi045_slash(cx, &mut vctx, "/copy");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("No assistant response to copy")),
            "{texts:?}"
        );
        assert_eq!(
            cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap()),
            sentinel
        );
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        if mode != "success" {
            std::fs::write(fixture.root().join(mode), "").unwrap();
        }
        spi045_slash(cx, &mut vctx, "/copy");
        let texts = read_a11y_texts(cx, *window);
        let expected = if mode == "success" {
            "SPI048 last reply\n**raw Markdown** — café 🦀"
        } else {
            sentinel
        };
        assert_eq!(
            cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap()),
            expected,
            "{mode}: {texts:?}"
        );
        let notice = match mode {
            "success" => "Copied last assistant response to the system clipboard.",
            "copy-empty" | "copy-null" | "copy-whitespace" => "No assistant response to copy",
            _ => "Could not read the last assistant response from Pi",
        };
        assert!(
            texts.iter().any(|t| t.contains(notice)),
            "{mode}: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("synthetic-private-diagnostic"))
        );
        if matches!(mode, "copy-fail" | "copy-malformed" | "copy-disconnect") {
            spi030_click(cx, &mut vctx, "chat-composer");
            vctx.simulate_input("SPI048 do not send through a failed read connection");
            spi030_click(cx, &mut vctx, "send-message");
            let texts = read_a11y_texts(cx, *window);
            assert!(
                texts.iter().any(|t| t.contains("connection was closed")),
                "{texts:?}"
            );
        }
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
async fn spi048_copy_click_writes_response_without_sending_or_changing_history(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/copy");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "slash-option-10");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Copied last assistant response to the system clipboard."))
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert_eq!(
        cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        "SPI048 last reply\n**raw Markdown** — café 🦀"
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}
