//! sessions capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::assert_composer_text_and_caret;
use crate::shared::click_send_and_assert;
use crate::shared::dirty_git_fixture;
use crate::shared::effective_path;
use crate::shared::fixture_git;
use crate::shared::install_spi029_boundary;
use crate::shared::install_spi030_sdk;
use crate::shared::install_spi031_history;
use crate::shared::isolated_pi_environment;
use crate::shared::open_readiness_composer;
use crate::shared::open_session_chooser;
use crate::shared::read_a11y_texts;
use crate::shared::settle_for_a11y;
use crate::shared::spi030_cli_history;
use crate::shared::spi030_click;
use crate::support::DisposableFixture;
use gpui::{TestAppContext, VisualTestContext};
use simple_pi_ide::app;

/// The UI creates/sends two isolated chats; external durable records, not
/// private storage helpers, must retain their original parent across restart.
#[gpui::test]
async fn spi029_session_bindings_survive_restart_and_metadata_detachment_readd(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_spi029_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch.clone()).await;
    let state = fixture.root().join("state");
    let bindings = state.join("session-associations");
    assert!(
        !bindings.exists(),
        "New Chat preview is not a saved conversation"
    );
    let project = fixture.project_dir().canonicalize().unwrap();
    let mut records = Vec::new();
    let mut saved_histories = Vec::new();
    for turn in 0..2 {
        if turn > 0 {
            let button = vctx.debug_bounds("new-chat-project-0").unwrap();
            vctx.simulate_click(button.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let composer = vctx.debug_bounds("chat-composer").unwrap();
            vctx.simulate_click(composer.center(), gpui::Modifiers::none());
            vctx.simulate_input("Second isolated chat");
        }
        let cwd = effective_path(cx, &window);
        settle_for_a11y(cx, &mut vctx);
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible.iter().any(|t| t.starts_with("SPI029 saved ")),
            "{visible:?}"
        );
        let receipt: serde_json::Value =
            serde_json::from_slice(&std::fs::read(fixture.root().join("delivered.json")).unwrap())
                .unwrap();
        assert_eq!(receipt["cwd"], cwd.display().to_string());
        let id = receipt["sessionId"].as_str().unwrap();
        let path = bindings.join(format!("{id}.json"));
        let bytes =
            std::fs::read(&path).expect("Send must persist Pi identity -> parent project + cwd");
        let record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(record["session_id"], id);
        assert_eq!(record["project_path"], project.display().to_string());
        assert_eq!(record["effective_cwd"], cwd.display().to_string());
        assert_eq!(record["session_file"], receipt["sessionFile"]);
        assert_eq!(
            record, receipt["binding_at_delivery"],
            "ownership must already be durable at prompt delivery"
        );
        assert!(cwd.is_dir());
        saved_histories.push((
            std::path::PathBuf::from(receipt["sessionFile"].as_str().unwrap()),
            std::fs::read(receipt["sessionFile"].as_str().unwrap()).unwrap(),
        ));
        records.push((path, bytes));
    }
    assert_ne!(records[0].0, records[1].0);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    vctx.simulate_accessibility_activation();
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *reopened)
            .iter()
            .any(|t| t == "No chat selected")
    );
    // SPI-030 listing/resume UI does not exist yet. Assert the retained mapping
    // available to that future flow; don't implement or pretend to drive it.
    // Exercise metadata-only detachment here. The user-facing delete action
    // now intentionally trashes every project session after confirmation.
    reopened
        .update(cx, |root, _, cx| root.remove_project(&project, cx))
        .unwrap();
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *reopened)
            .iter()
            .any(|t| t == "No projects yet")
    );
    for (path, bytes) in &records {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }
    reopened
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![project.clone()]));
    settle_for_a11y(cx, &mut vctx);
    let projects: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state.join("projects.json")).unwrap()).unwrap();
    assert_eq!(
        projects["records"].as_array().unwrap().len(),
        1,
        "working folders are not extra projects"
    );
    assert_eq!(
        projects["records"][0]["path"],
        project.display().to_string()
    );
    for (path, bytes) in records.into_iter().chain(saved_histories) {
        assert_eq!(
            std::fs::read(path).unwrap(),
            bytes,
            "removal/readd must not rewrite history or bindings"
        );
    }
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi029_unsavable_or_invalid_identity_blocks_delivery_and_retry_preserves_draft(
    cx: &mut TestAppContext,
) {
    for blocker in [
        "storage",
        "missing-identity",
        "invalid-identity",
        "relative-session-file",
    ] {
        let fixture = DisposableFixture::create();
        install_spi029_boundary(&fixture);
        if blocker != "storage" {
            std::fs::write(fixture.root().join(blocker), "").unwrap();
        }
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let bindings = fixture.root().join("state/session-associations");
        if blocker == "storage" {
            std::fs::write(&bindings, "blocked storage").unwrap();
        }
        click_send_and_assert(
            cx,
            &window,
            &mut vctx,
            "Could not save this Pi session’s project association.",
        );
        assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
        assert!(!fixture.root().join("delivered.json").exists());
        assert!(!fixture.root().join("pi-agent/sessions").exists());
        if blocker == "storage" {
            std::fs::remove_file(&bindings).unwrap();
        } else {
            std::fs::remove_file(fixture.root().join(blocker)).unwrap();
        }
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.starts_with("SPI029 saved "))
        );
        assert!(fixture.root().join("delivered.json").is_file());
        assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi029_conflicting_or_corrupt_binding_cannot_reassign_a_session_or_deliver(
    cx: &mut TestAppContext,
) {
    for corrupt in [false, true] {
        let fixture = DisposableFixture::create();
        install_spi029_boundary(&fixture);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let receipt = std::fs::read(fixture.root().join("delivered.json")).unwrap();
        let data: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
        let path = fixture
            .root()
            .join("state/session-associations")
            .join(format!("{}.json", data["sessionId"].as_str().unwrap()));
        let original = std::fs::read(&path).unwrap();
        let history = std::fs::read(data["sessionFile"].as_str().unwrap()).unwrap();
        let mut record: serde_json::Value = serde_json::from_slice(&original).unwrap();
        record["project_path"] = serde_json::json!(fixture.root().join("other-project"));
        let conflict = if corrupt {
            b"broken json".to_vec()
        } else {
            serde_json::to_vec(&record).unwrap()
        };
        std::fs::write(&path, &conflict).unwrap();
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        vctx.simulate_click(composer.center(), gpui::Modifiers::none());
        vctx.simulate_input("Second prompt must wait");
        settle_for_a11y(cx, &mut vctx);
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.starts_with("Could not save this Pi session’s project association."))
        );
        assert_eq!(std::fs::read(&path).unwrap(), conflict);
        assert_eq!(
            std::fs::read(fixture.root().join("delivered.json")).unwrap(),
            receipt
        );
        assert_eq!(
            std::fs::read(data["sessionFile"].as_str().unwrap()).unwrap(),
            history
        );
        assert_composer_text_and_caret(cx, &mut vctx, &window, "Second prompt must wait", 23);
        // The user repairs their disposable metadata; retry must retain the
        // same Pi conversation/identity, not create another history.
        std::fs::write(&path, original).unwrap();
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let retry: serde_json::Value =
            serde_json::from_slice(&std::fs::read(fixture.root().join("delivered.json")).unwrap())
                .unwrap();
        assert_eq!(retry["sessionId"], data["sessionId"]);
        assert_eq!(retry["prompt"], "Second prompt must wait");
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi030_resume_is_project_level_and_enumeration_failure_is_not_empty(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("cmd-shift-o");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("Could not list Pi sessions")),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t == "No Pi sessions associated with this project.")
    );
    let cancel = vctx.debug_bounds("cancel-resume").unwrap();
    vctx.simulate_click(cancel.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Keep this retry draft")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi030_lists_only_project_cli_and_saved_worktree_sessions_without_importing(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_spi030_sdk(&fixture);
    let project = fixture.project_dir().canonicalize().unwrap();
    let other = fixture.root().join("project-b");
    std::fs::create_dir_all(&other).unwrap();
    let a = spi030_cli_history(
        &fixture,
        &project,
        "00000000-0000-4000-8000-000000000001",
        "CLI A",
    );
    let b = spi030_cli_history(
        &fixture,
        &other,
        "00000000-0000-4000-8000-000000000002",
        "CLI B",
    );
    let custom_a = spi030_cli_history(&fixture, &project, "spi030-Custom.id_1", "Custom CLI A");
    let custom_b = spi030_cli_history(&fixture, &other, "spi030-unrelated-id", "Custom CLI B");
    // An enumerated store may contain foreign cwd histories (as with a shared
    // configured store). Their supported custom IDs must not poison A's list.
    let foreign = custom_a.parent().unwrap().join("foreign.jsonl");
    std::fs::rename(&custom_b, &foreign).unwrap();
    let cli_bytes = [
        (custom_a.clone(), std::fs::read(&custom_a).unwrap()),
        (foreign.clone(), std::fs::read(&foreign).unwrap()),
        (a.clone(), std::fs::read(&a).unwrap()),
        (b.clone(), std::fs::read(&b).unwrap()),
    ];
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch.clone()).await;
    spi030_click(cx, &mut vctx, "send-message");
    let bindings = fixture.root().join("state/session-associations");
    let record_path = std::fs::read_dir(&bindings)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let record_bytes = std::fs::read(&record_path).unwrap();
    let record: serde_json::Value = serde_json::from_slice(&record_bytes).unwrap();
    let cwd = std::path::PathBuf::from(record["effective_cwd"].as_str().unwrap());
    assert_ne!(cwd, project);
    let ide_path = std::path::PathBuf::from(record["session_file"].as_str().unwrap());
    let ide_bytes = std::fs::read(&ide_path).unwrap();
    let before = read_a11y_texts(cx, *window);
    open_session_chooser(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    for expected in [
        "CLI A",
        "Custom CLI A",
        "Session: spi030-Custom.id_1",
        "Scripted IDE session",
        "Saved IDE association",
    ] {
        assert!(texts.iter().any(|t| t == expected), "{expected}: {texts:?}");
    }
    assert!(
        !texts
            .iter()
            .any(|t| t == "CLI B" || t == "Custom CLI B" || t.contains("spi030-unrelated-id"))
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("Could not list Pi sessions"))
    );
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Working folder: {}", cwd.display()))
    );
    assert_eq!(
        texts.iter().filter(|t| t.starts_with("Session: ")).count(),
        3
    );
    spi030_click(cx, &mut vctx, "cancel-resume");
    assert_eq!(
        read_a11y_texts(cx, *window),
        before,
        "cancel must not add CLI/sidebar chats or change the current chat"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let state = fixture.root().join("state");
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    // Exercise metadata-only detachment here. The user-facing delete action
    // now intentionally trashes every project session after confirmation.
    reopened
        .update(cx, |root, _, cx| root.remove_project(&project, cx))
        .unwrap();
    settle_for_a11y(cx, &mut vctx);
    reopened
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![project.clone()]));
    settle_for_a11y(cx, &mut vctx);
    open_session_chooser(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *reopened);
    assert!(
        texts.iter().any(|t| t == "Scripted IDE session"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t == "CLI A"));
    assert!(texts.iter().any(|t| t == "Custom CLI A"));
    assert!(
        !texts
            .iter()
            .any(|t| t == "CLI B" || t == "Custom CLI B" || t.contains("spi030-unrelated-id"))
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("Could not list Pi sessions"))
    );
    spi030_click(cx, &mut vctx, "cancel-resume");
    assert!(
        read_a11y_texts(cx, *reopened)
            .iter()
            .any(|t| t == "No chat selected")
    );
    assert!(
        !read_a11y_texts(cx, *reopened)
            .iter()
            .any(|t| t.starts_with("Unsent chat ") || t.starts_with("Chat 1 in"))
    );
    for (path, bytes) in cli_bytes
        .into_iter()
        .chain([(record_path, record_bytes), (ide_path, ide_bytes)])
    {
        assert_eq!(
            std::fs::read(path).unwrap(),
            bytes,
            "listing must not rewrite history/mappings"
        );
    }
    assert!(cwd.is_dir());
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi030_empty_failure_retry_and_keyboard_cancel_leave_no_sidebar_imports(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let project = fixture.project_dir().canonicalize().unwrap();
    open_session_chooser(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "No Pi sessions associated with this project.")
    );
    assert!(
        !fixture.root().join("pi-agent/sessions").exists(),
        "empty listing is read-only"
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("chat-composer").is_some());
    let path = spi030_cli_history(
        &fixture,
        &project,
        "00000000-0000-4000-8000-000000000003",
        "Recoverable CLI session",
    );
    let bytes = std::fs::read(&path).unwrap();
    for failure in [
        "sdk-fail",
        "corrupt-history",
        "corrupt-mapping",
        "directory-not-folder",
        "unsupported-sdk-version",
    ] {
        match failure {
            "unsupported-sdk-version" => std::fs::write(
                fixture.root().join("package.json"),
                r#"{"name":"@earendil-works/pi-coding-agent","version":"2.0.0","type":"module"}"#,
            )
            .unwrap(),
            "sdk-fail" => std::fs::write(fixture.root().join(failure), "").unwrap(),
            "corrupt-history" => std::fs::write(&path, "not json\n").unwrap(),
            "corrupt-mapping" => {
                std::fs::create_dir_all(fixture.root().join("state/session-associations")).unwrap();
                std::fs::write(
                    fixture.root().join("state/session-associations/bad.json"),
                    "{}",
                )
                .unwrap();
            }
            _ => {
                std::fs::remove_file(&path).unwrap();
                std::fs::remove_dir(path.parent().unwrap()).unwrap();
                std::fs::write(path.parent().unwrap(), "not a directory").unwrap();
            }
        }
        open_session_chooser(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Could not list Pi sessions")),
            "{failure}: {texts:?}"
        );
        assert!(!texts.iter().any(|t| t.contains("synthetic-secret")
            || t == "No Pi sessions associated with this project."));
        match failure {
            "unsupported-sdk-version" => std::fs::write(
                fixture.root().join("package.json"),
                r#"{"name":"@earendil-works/pi-coding-agent","version":"1.9.0","type":"module"}"#,
            )
            .unwrap(),
            "sdk-fail" => std::fs::remove_file(fixture.root().join(failure)).unwrap(),
            "corrupt-history" => std::fs::write(&path, &bytes).unwrap(),
            "corrupt-mapping" => {
                std::fs::remove_file(fixture.root().join("state/session-associations/bad.json"))
                    .unwrap();
            }
            _ => {
                std::fs::remove_file(path.parent().unwrap()).unwrap();
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, &bytes).unwrap();
            }
        }
        spi030_click(cx, &mut vctx, "retry-resume");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|t| t == "Recoverable CLI session"),
            "{texts:?}"
        );
        spi030_click(cx, &mut vctx, "cancel-resume");
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "Keep this retry draft")
        );
    }
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi030_retry_keeps_keyboard_access_after_recovery_and_repeated_failure(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let project = fixture.project_dir().canonicalize().unwrap();
    for index in 0..24 {
        spi030_cli_history(
            &fixture,
            &project,
            &format!("00000000-0000-4000-8000-{index:012}"),
            &format!("CLI {index:02}"),
        );
    }
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let failure = fixture.root().join("sdk-fail");
    for keyboard_retry in [false, true] {
        for recover in [true, false] {
            for keyboard_cancel in [false, true] {
                std::fs::write(&failure, "").unwrap();
                open_session_chooser(cx, &mut vctx);
                assert!(vctx.debug_bounds("retry-resume").is_some());
                if recover {
                    std::fs::remove_file(&failure).unwrap();
                }
                // Exercise both production handlers, never call show_resume directly.
                if keyboard_retry {
                    vctx.simulate_keystrokes("tab tab enter");
                    settle_for_a11y(cx, &mut vctx);
                } else {
                    spi030_click(cx, &mut vctx, "retry-resume");
                }
                let texts = read_a11y_texts(cx, *window);
                assert!(
                    if recover {
                        texts.iter().any(|t| t == "CLI 23")
                    } else {
                        texts
                            .iter()
                            .any(|t| t.contains("Could not list Pi sessions"))
                    },
                    "keyboard_retry={keyboard_retry}, recover={recover}: {texts:?}"
                );
                if keyboard_cancel {
                    vctx.simulate_keystrokes("tab"); // focus the list after retry
                    if recover {
                        vctx.simulate_keystrokes("end");
                        settle_for_a11y(cx, &mut vctx);
                        let viewport = vctx.debug_bounds("resume-session-list").unwrap();
                        let last = vctx.debug_bounds("resume-session-23").unwrap();
                        assert!(
                            viewport.contains(&last.center()),
                            "retry must allow list scrolling"
                        );
                        vctx.simulate_keystrokes("home");
                        settle_for_a11y(cx, &mut vctx);
                        assert!(
                            viewport
                                .contains(&vctx.debug_bounds("resume-session-0").unwrap().center())
                        );
                    } else {
                        vctx.simulate_keystrokes("tab"); // skip Retry to reach Cancel
                    }
                    vctx.simulate_keystrokes("tab enter");
                } else {
                    vctx.simulate_keystrokes("escape");
                }
                settle_for_a11y(cx, &mut vctx);
                assert!(
                    vctx.debug_bounds("chat-composer").is_some(),
                    "retry must retain dismissal focus: keyboard_retry={keyboard_retry}, recover={recover}, keyboard_cancel={keyboard_cancel}"
                );
                assert!(
                    read_a11y_texts(cx, *window)
                        .iter()
                        .any(|t| t == "Keep this retry draft")
                );
                assert!(!fixture.root().join("state/session-associations").exists());
            }
        }
    }
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi030_saved_parent_wins_over_cwd_and_missing_history_is_not_a_ghost(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let project = fixture.project_dir().canonicalize().unwrap();
    let other = fixture.root().join("project-b");
    std::fs::create_dir_all(&other).unwrap();
    let id = "00000000-0000-4000-8000-000000000004";
    let history = spi030_cli_history(&fixture, &project, id, "Owned by B, not A");
    let records = fixture.root().join("state/session-associations");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(records.join(format!("{id}.json")), serde_json::to_vec(&serde_json::json!({
        "version":1, "session_id":id, "session_file": history, "project_path":other, "effective_cwd":project
    })).unwrap()).unwrap();
    let missing = "00000000-0000-4000-8000-000000000005";
    std::fs::write(records.join(format!("{missing}.json")), serde_json::to_vec(&serde_json::json!({
        "version":1, "session_id":missing, "session_file":fixture.root().join("missing-history/deleted.jsonl"),
        "project_path":project, "effective_cwd":fixture.root().join("missing-worktree")
    })).unwrap()).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "No Pi sessions associated with this project."),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t == "Owned by B, not A" || t.contains(missing))
    );
    spi030_click(cx, &mut vctx, "cancel-resume");
    // Move the persisted owner to A but mismatch its effective cwd: it must
    // report invalid enumeration rather than reinterpret the session.
    std::fs::write(records.join(format!("{id}.json")), serde_json::to_vec(&serde_json::json!({
        "version":1, "session_id":id, "session_file": history, "project_path":project, "effective_cwd":other
    })).unwrap()).unwrap();
    open_session_chooser(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Could not list Pi sessions"))
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi030_keyboard_scrolls_long_listing_and_cancel_preserves_draft(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let project = fixture.project_dir().canonicalize().unwrap();
    for index in 0..24 {
        spi030_cli_history(
            &fixture,
            &project,
            &format!("00000000-0000-4000-8000-{index:012}"),
            &format!("CLI {index:02}"),
        );
    }
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    vctx.simulate_keystrokes("tab end");
    settle_for_a11y(cx, &mut vctx);
    let viewport = vctx.debug_bounds("resume-session-list").unwrap();
    let last = vctx.debug_bounds("resume-session-23").unwrap();
    assert!(
        viewport.contains(&last.center()),
        "last session scrolls into view: {last:?}, {viewport:?}"
    );
    vctx.simulate_keystrokes("home");
    settle_for_a11y(cx, &mut vctx);
    assert!(viewport.contains(&vctx.debug_bounds("resume-session-0").unwrap().center()));
    vctx.simulate_keystrokes("tab enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Keep this retry draft")
    );
    assert!(!fixture.root().join("state/session-associations").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

/// Resume uses the production chooser action; an unopened row requires an
/// explicit external-writer handoff, while Cancel must never import a chat.
#[gpui::test]
async fn spi031_selected_session_requires_explicit_handoff_before_opening(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let project = fixture.project_dir().canonicalize().unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let history = spi030_cli_history(
        &fixture,
        &project,
        "00000000-0000-4000-8000-000000000031",
        "Resume fixture",
    );
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Resume fixture")
    );
    spi030_click(cx, &mut vctx, "open-resume-0");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("Close this session in Pi CLI")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == "CLI writer closed — Open session"),
        "{texts:?}"
    );
    spi030_click(cx, &mut vctx, "cancel-resume");
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert!(!read_a11y_texts(cx, *window).iter().any(|t| t == "Chat 2"));
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi057_resume_retry_waits_for_discarded_writer(cx: &mut TestAppContext) {
    use std::io::{Read, Write};
    for (entry, blocker) in ["chooser", "sidebar"].into_iter().flat_map(|entry| {
        [
            "identity",
            "missing-key",
            "canonical",
            "model",
            "context",
            "settings",
            "readiness",
            "history",
            "binding",
            "cancel",
        ]
        .map(|blocker| (entry, blocker))
    }) {
        let fixture = DisposableFixture::create();
        let history = install_spi031_history(&fixture);
        let original = std::fs::read(&history).unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut script = include_str!("../support/spi031_rpc.py").to_owned();
        {
            use std::fmt::Write as _;
            write!(
                &mut script,
                r"
if file:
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
        match blocker {
            "identity" => {
                std::fs::write(fixture.root().join("resume-wrong-id"), "").unwrap();
            }
            "missing-key" => {
                script = script.replace("data['sessionFile'] = str(file)", "pass");
            }
            "canonical" => {
                script = script.replace(
                    "data['sessionFile'] = str(file)",
                    "data['sessionFile'] = str(file)\n            file.unlink()",
                );
            }
            "model" => {
                script = script.replace("data['sessionFile'] = str(file)", "data['sessionFile'] = str(file)\n            data['model'] = {'provider': 'fixture', 'id': 'other-reasoner'}");
            }
            "context" => {
                script = script.replace(
                    "    elif kind == 'get_messages':",
                    &format!(
                        "    elif kind == 'get_messages':\n        os.rename({:?}, {:?})",
                        fixture.project_dir(),
                        fixture.root().join("held-project")
                    ),
                );
            }
            "settings" => {
                std::fs::write(fixture.root().join("resume-clamp"), "").unwrap();
            }
            "readiness" => {
                script = script.replace("'levels': ['off', 'high']", "'levels': None");
            }
            "history" => {
                script = script.replace("emit(request, {'messages': [e['message'] for e in entries if e.get('type') == 'message']})", "emit(request, {'messages': [{}]})");
            }
            "binding" => {
                script = script.replace("    elif kind == 'get_messages':", "    elif kind == 'get_messages':\n        (root / 'state/session-associations').write_text('blocked')");
            }
            "cancel" => {
                script = script.replace(
                    "    if kind == 'get_state':",
                    &format!(
                        r"    if kind == 'get_state':
        if file:
            import socket
            with socket.socket() as barrier:
                barrier.settimeout(5)
                barrier.connect(('127.0.0.1', {}))
                barrier.sendall(b'S')
                assert barrier.recv(1) == b'G'
",
                        listener.local_addr().unwrap().port()
                    ),
                );
            }
            _ => unreachable!(),
        }
        std::fs::write(fixture.root().join("bin/pi"), script).unwrap();
        let selector = if entry == "chooser" {
            open_session_chooser(cx, &mut vctx);
            spi030_click(cx, &mut vctx, "open-resume-0");
            "confirm-resume"
        } else {
            "saved-session-0-0"
        };
        let target = vctx.debug_bounds(selector).unwrap();
        vctx.update(|window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position: target.center(),
                    button: gpui::MouseButton::Left,
                    modifiers: gpui::Modifiers::none(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position: target.center(),
                    button: gpui::MouseButton::Left,
                    modifiers: gpui::Modifiers::none(),
                    click_count: 1,
                }),
                cx,
            );
        });
        // Blocking RPC/close runs on a real background worker, never GPUI.
        cx.dispatcher.allow_parking();
        let dispatcher = cx.dispatcher.clone();
        let worker = std::thread::spawn(move || while dispatcher.tick(true) {});
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let accept = |expected: u8| {
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "{entry}/{blocker}: no barrier"
                        );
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
            assert_eq!(signal, [expected]);
            stream
        };
        let selector = if blocker == "cancel" {
            let mut state = accept(b'S');
            if entry == "chooser" {
                vctx.simulate_keystrokes("escape");
            } else {
                spi030_click(cx, &mut vctx, "new-chat-project-0");
            }
            // Reopening a chooser does not inherit the cancelled token.
            open_session_chooser(cx, &mut vctx);
            spi030_click(cx, &mut vctx, "open-resume-0");
            state.write_all(b"G").unwrap();
            "confirm-resume"
        } else {
            selector
        };
        let mut stream = accept(b'E');
        let mut signal = [0];
        settle_for_a11y(cx, &mut vctx);
        let held = read_a11y_texts(cx, *window);
        // Repair the external cause and try the same history before reap.
        if blocker == "canonical" {
            std::fs::write(&history, &original).unwrap();
        }
        if blocker == "context" {
            std::fs::rename(fixture.root().join("held-project"), fixture.project_dir()).unwrap();
        }
        // Reinstalling affects only future launches, never the held child.
        std::fs::write(
            fixture.root().join("bin/pi"),
            include_str!("../support/spi031_rpc.py"),
        )
        .unwrap();
        for flag in ["resume-wrong-id", "resume-clamp"] {
            let _ = std::fs::remove_file(fixture.root().join(flag));
        }
        if blocker == "binding" {
            std::fs::remove_file(fixture.root().join("state/session-associations")).unwrap();
        }
        if let Some(target) = vctx.debug_bounds(selector) {
            vctx.simulate_click(target.center(), gpui::Modifiers::none());
        }
        settle_for_a11y(cx, &mut vctx);
        let retried = read_a11y_texts(cx, *window);
        stream.write_all(b"G").unwrap();
        stream.read_exact(&mut signal).unwrap();
        worker.join().unwrap();
        assert_eq!(
            signal,
            [b'X'],
            "writer must be alive through the gate assertions"
        );
        for texts in [&held, &retried] {
            assert!(
                texts.iter().any(|t| t
                    == if blocker == "cancel" {
                        "A prior handoff is still finishing. Wait for it to close, then retry. No second writer will be opened."
                    } else if entry == "chooser" {
                        "Opening Pi session…"
                    } else {
                        "Opening session…"
                    }),
                "{entry}/{blocker}: retry exposed before reap: {texts:?}"
            );
            assert!(
                !texts.iter().any(|t| t == "SPI031 saved answer"),
                "{entry}/{blocker}: overlapping history writer: {texts:?}"
            );
        }
        settle_for_a11y(cx, &mut vctx);
        spi030_click(cx, &mut vctx, selector);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "SPI031 saved answer")
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi031_keyboard_restores_history_settings_and_duplicate_open_has_one_append(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    vctx.simulate_keystrokes("tab home enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "CLI writer closed — Open session")
    );
    vctx.simulate_keystrokes("tab enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    for expected in [
        "SPI031 saved question",
        "SPI031 saved answer",
        "Next prompt model: fixture/reasoner",
        "Next thinking: high",
        "read · Completed",
    ] {
        assert!(texts.iter().any(|t| t == expected), "{expected}: {texts:?}");
    }
    assert!(texts.iter().any(|t| t
        == &format!(
            "Effective working path: {}",
            fixture.project_dir().canonicalize().unwrap().display()
        )));
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("private reasoning") || t.contains("opaque details"))
    );
    let transcript = vctx.debug_bounds("chat-transcript").unwrap();
    let target = vctx.debug_bounds("tool-toggle-2").unwrap();
    vctx.simulate_event(gpui::ScrollEvent {
        position: transcript.origin + gpui::point(gpui::px(1.), transcript.size.height / 2.),
        delta: gpui::ScrollDelta::Pixels(gpui::point(
            gpui::px(0.),
            transcript.center().y - target.center().y,
        )),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    settle_for_a11y(cx, &mut vctx);
    assert!(transcript.contains(&vctx.debug_bounds("tool-toggle-2").unwrap().center()));
    spi030_click(cx, &mut vctx, "tool-toggle-2");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI031 saved tool output")
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert!(!fixture.root().join("state/worktrees").exists());
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "SPI031 saved answer"));
    assert!(
        !texts
            .iter()
            .any(|t| t.starts_with("Unsent chat 3") || t.starts_with("Chat 3"))
    );
    vctx.simulate_input("SPI031 resumed question");
    spi030_click(cx, &mut vctx, "send-message");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI031 resumed response")
    );
    let entries = std::fs::read_to_string(&history).unwrap();
    assert_eq!(entries.matches("SPI031 resumed question").count(), 1);
    assert!(entries.as_bytes().starts_with(&original));
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi031_changed_or_unavailable_session_fails_closed_and_can_retry(cx: &mut TestAppContext) {
    for blocker in [
        "missing-history",
        "missing-cwd",
        "new-owner",
        "resume-wrong-id",
        "resume-clamp",
        "binding-storage",
    ] {
        let fixture = DisposableFixture::create();
        let history = install_spi031_history(&fixture);
        let original = std::fs::read(&history).unwrap();
        let project = fixture.project_dir().canonicalize().unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        let bindings = fixture.root().join("state/session-associations");
        let record = bindings.join("00000000-0000-4000-8000-000000000031.json");
        let moved = fixture.root().join("temporarily-moved-project");
        match blocker {
            "missing-history" => std::fs::remove_file(&history).unwrap(),
            "missing-cwd" => std::fs::rename(&project, &moved).unwrap(),
            "new-owner" => {
                std::fs::create_dir_all(&bindings).unwrap();
                std::fs::write(&record, serde_json::to_vec(&serde_json::json!({
                    "version":1, "session_id":"00000000-0000-4000-8000-000000000031", "session_file":history,
                    "project_path":fixture.root(), "effective_cwd":project
                })).unwrap()).unwrap();
            }
            "binding-storage" => std::fs::write(&bindings, "blocked").unwrap(),
            flag => std::fs::write(fixture.root().join(flag), "").unwrap(),
        }
        spi030_click(cx, &mut vctx, "confirm-resume");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Could not open Pi session")),
            "{blocker}: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|t| t == "SPI031 saved answer" || t.starts_with("Chat 2"))
        );
        if blocker != "missing-history" {
            assert_eq!(std::fs::read(&history).unwrap(), original);
        }
        assert!(!fixture.root().join("state/worktrees").exists());
        match blocker {
            "missing-history" => std::fs::write(&history, &original).unwrap(),
            "missing-cwd" => std::fs::rename(&moved, &project).unwrap(),
            "new-owner" => std::fs::remove_file(&record).unwrap(),
            "binding-storage" => std::fs::remove_file(&bindings).unwrap(),
            flag => std::fs::remove_file(fixture.root().join(flag)).unwrap(),
        }
        spi030_click(cx, &mut vctx, "confirm-resume");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|t| t == "SPI031 saved answer"),
            "retry {blocker}: {texts:?}"
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
async fn spi031_custom_ids_reused_in_other_projects_do_not_select_the_wrong_history(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let a = install_spi031_history(&fixture);
    let project_a = fixture.project_dir().canonicalize().unwrap();
    let project_b = fixture.root().join("project-b");
    std::fs::create_dir_all(&project_b).unwrap();
    let project_b = project_b.canonicalize().unwrap();
    let b = spi030_cli_history(&fixture, &project_b, "reused-custom.id", "Other history");
    let original = std::fs::read_to_string(&a).unwrap();
    let a_content = original.replace("00000000-0000-4000-8000-000000000031", "reused-custom.id");
    std::fs::write(&a, &a_content).unwrap();
    let b_content = a_content
        .replace(project_a.to_str().unwrap(), project_b.to_str().unwrap())
        .replace("Resume fixture", "Other history")
        .replace("SPI031 saved answer", "SPI031 other saved answer");
    std::fs::write(&b, &b_content).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI031 saved answer")
    );
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![project_b.clone()]));
    settle_for_a11y(cx, &mut vctx);
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    // Same custom ID, different canonical history: this is not A's writer.
    assert!(vctx.debug_bounds("confirm-resume").is_some());
    spi030_click(cx, &mut vctx, "confirm-resume");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "SPI031 other saved answer"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Effective working path: {}", project_b.display()))
    );
    assert_eq!(std::fs::read_to_string(&a).unwrap(), a_content);
    assert_eq!(std::fs::read_to_string(&b).unwrap(), b_content);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi031_restores_latest_physical_or_registered_virtual_model_selection(
    cx: &mut TestAppContext,
) {
    for virtual_model in [false, true] {
        let fixture = DisposableFixture::create();
        let history = install_spi031_history(&fixture);
        if virtual_model {
            std::fs::write(fixture.root().join("virtual-reasoner"), "").unwrap();
        }
        // Pi may have answered with a different physical model after a CLI
        // fallback. Its SDK projection, not the older model_change, is current.
        let content = std::fs::read_to_string(&history)
            .unwrap()
            .replace("\"model\":\"reasoner\"", "\"model\":\"other-reasoner\"");
        std::fs::write(&history, &content).unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        let texts = read_a11y_texts(cx, *window);
        let expected = if virtual_model {
            "Next prompt model: fixture/reasoner"
        } else {
            "Next prompt model: fixture/other-reasoner"
        };
        assert!(texts.iter().any(|t| t == expected), "{texts:?}");
        assert_eq!(std::fs::read_to_string(&history).unwrap(), content);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

// SPI-032: a session whose saved working folder was deleted outside the IDE
// keeps its surviving history inspectable. The shown path stays the deleted
// worktree (never the project root), Send stays disabled, and no prompt can
// reach Pi: the scripted boundary logs every launch and the test asserts the
// log never appears.
#[gpui::test]
async fn spi032_deleted_worktree_history_stays_inspectable_and_cannot_send(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_spi030_sdk(&fixture);
    let executable = fixture.root().join("bin/pi");
    std::fs::write(&executable, include_str!("../support/spi032_rpc.py")).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let project = fixture.project_dir().canonicalize().unwrap();
    // An idle test worktree created outside the IDE. The saved session
    // association (SPI-029/030 ownership record) references it as effective
    // cwd, so discovery lists the session while the folder still exists.
    let worktree = fixture.root().join("idle-worktree");
    fixture_git(
        &fixture,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            worktree.to_str().unwrap(),
            "HEAD",
        ],
    );
    // Discovery canonicalizes the saved cwd; keep the fixture's identity on
    // the canonical path so the macOS /var → /private/var symlink is stable.
    let worktree = worktree.canonicalize().unwrap();
    let id = "00000000-0000-4000-8000-000000000032";
    let history = spi030_cli_history(&fixture, &worktree, id, "SPI032 deleted worktree");
    let entries = [
        serde_json::json!({"type":"session", "id":id, "cwd":worktree, "name":"SPI032 deleted worktree"}),
        serde_json::json!({"type":"message", "message":{"role":"user", "content":"SPI032 saved question"}}),
        serde_json::json!({"type":"message", "message":{"role":"assistant", "provider":"fixture", "model":"reasoner", "content":[
            {"type":"text", "text":"SPI032 saved answer"},
            // Valid source histories can exceed the 4 MiB discovery response
            // cap. Private thinking must neither block nor enter the transcript.
            {"type":"thinking", "thinking":format!("SPI032 private thinking{}", "x".repeat(4 * 1024 * 1024))}
        ]}}),
        serde_json::json!({"type":"custom_message", "content":"SPI032 visible notice", "display":true}),
        serde_json::json!({"type":"custom_message", "content":"SPI032 hidden state", "display":false}),
    ];
    std::fs::write(&history, crate::shared::fixture_jsonl(&entries)).unwrap();
    let records = fixture.root().join("state/session-associations");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(
        records.join(format!("{id}.json")),
        serde_json::to_vec(&serde_json::json!({
            "version":1, "session_id":id, "session_file":history,
            "project_path":project, "effective_cwd":worktree
        }))
        .unwrap(),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    // Open through the production window path and add the project without
    // creating a New Chat: any Pi child would log, so the launch evidence
    // below stays attributable to the missing-folder flow alone.
    let task =
        cx.update(|cx| app::open_main_window_with_pi(&fixture.root().join("state"), launch, cx));
    let window = task.await.expect("production window opens");
    let mut vctx = VisualTestContext::from_window(*window, cx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle_for_a11y(cx, &mut vctx);
    open_session_chooser(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "SPI032 deleted worktree"),
        "{texts:?}"
    );
    // Delete the idle worktree outside the IDE before opening the history.
    std::fs::remove_dir_all(&worktree).unwrap();
    spi030_click(cx, &mut vctx, "open-resume-0");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| *t == format!("Working folder: {} (missing)", worktree.display())),
        "{texts:?}"
    );
    spi030_click(cx, &mut vctx, "confirm-resume");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    // The surviving history is inspectable…
    for expected in [
        "SPI032 saved question",
        "SPI032 saved answer",
        "SPI032 visible notice",
    ] {
        assert!(texts.iter().any(|t| t == expected), "{expected}: {texts:?}");
    }
    for hidden in ["SPI032 hidden state", "SPI032 private thinking"] {
        assert!(!texts.iter().any(|t| t.contains(hidden)), "{texts:?}");
    }
    // …shown under the deleted worktree's path, never the project root…
    assert!(
        texts
            .iter()
            .any(|t| *t == format!("Effective working path: {}", worktree.display())),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "Missing working folder"),
        "{texts:?}"
    );
    // …and a draft cannot reach Pi: Send is disabled with guidance, and
    // clicking it changes nothing.
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("SPI032 draft that must not send");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("saved working folder is missing")),
        "{texts:?}"
    );
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !fixture.root().join("spi032-pi-launches").exists(),
        "no Pi process may launch for a missing-folder history"
    );
    assert_composer_text_and_caret(
        cx,
        &mut vctx,
        &window,
        "SPI032 draft that must not send",
        31,
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

/// The visible rename action owns its draft; cancelling or a Pi rejection must
/// leave both the sidebar's confirmed title and history unchanged.
#[gpui::test]
async fn spi033_rename_confirm_cancel_and_failure_retain_confirmed_name(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi033_rpc.py"),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi030_click(cx, &mut vctx, "rename-chat");
    // The pencil click turns the header title into a focused inline field;
    // no dialog or overlay appears and the confirmed name stays visible.
    assert!(vctx.debug_bounds("rename-edit").is_some());
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "Resume fixture")
            && !texts.iter().any(|t| t == "Rename Pi session"),
        "{texts:?}"
    );
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("  SPI033 renamed 🦀  ");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "SPI033 renamed 🦀"), "{texts:?}");
    // A confirmed save closes the inline field and keeps the new name.
    assert!(vctx.debug_bounds("rename-edit").is_none());
    let confirmed = std::fs::read(&history).unwrap();
    assert!(String::from_utf8_lossy(&confirmed).contains("SPI033 renamed 🦀"));
    spi030_click(cx, &mut vctx, "rename-chat");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("Cancelled replacement");
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), confirmed);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI033 renamed 🦀")
    );
    // Escape discards the draft and restores the static title.
    assert!(vctx.debug_bounds("rename-edit").is_none());
    spi030_click(cx, &mut vctx, "rename-chat");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("   ");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), confirmed);
    // Whitespace-only names are rejected inline; the field stays open.
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Enter a non-empty, single-line name"))
    );
    assert!(vctx.debug_bounds("rename-edit").is_some());
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input(&"x".repeat(1025));
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), confirmed);
    let save = vctx.debug_bounds("rename-edit").unwrap();
    assert!(save.origin.y >= gpui::px(0.) && save.bottom() <= gpui::px(640.));
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("Failed replacement");
    std::fs::write(fixture.root().join("rename-fail"), "").unwrap();
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Pi could not save the name"))
    );
    assert_eq!(std::fs::read(&history).unwrap(), confirmed);
    // Escape cancels the failed draft; the confirmed name is restored.
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI033 renamed 🦀")
    );
    assert!(vctx.debug_bounds("rename-edit").is_none());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi033_unconfirmed_or_changed_identity_requires_reopen_without_optimistic_title(
    cx: &mut TestAppContext,
) {
    for failure in [
        "rename-disconnect",
        "rename-wrong-name",
        "resume-wrong-id",
        "rename-malformed-state",
    ] {
        let fixture = DisposableFixture::create();
        let history = install_spi031_history(&fixture);
        std::fs::write(
            fixture.root().join("bin/pi"),
            include_str!("../support/spi033_rpc.py"),
        )
        .unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        spi030_click(cx, &mut vctx, "rename-chat");
        vctx.simulate_keystrokes("cmd-a");
        vctx.simulate_input("SPI033 possibly saved");
        std::fs::write(fixture.root().join(failure), "").unwrap();
        vctx.simulate_keystrokes("enter");
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Could not confirm the rename")),
            "{failure}: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("synthetic-private-diagnostic"))
        );
        // The write may have committed; explicitly distinguish this from a
        // rejected write, and never retry or advertise it without confirmation.
        assert!(
            std::fs::read_to_string(&history)
                .unwrap()
                .contains("SPI033 possibly saved")
        );
        // The inline field reports the unconfirmed write; Escape discards it.
        assert!(vctx.debug_bounds("rename-edit").is_some());
        vctx.simulate_keystrokes("escape");
        settle_for_a11y(cx, &mut vctx);
        assert!(vctx.debug_bounds("rename-edit").is_none());
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t == "Resume fixture in Disposable project" || t == "Resume fixture"),
            "{texts:?}"
        );
        assert!(!texts.iter().any(|t| t.contains("SPI033 possibly saved")));
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Pi's conversation is no longer verified"))
        );
        let before = std::fs::read(&history).unwrap();
        spi030_click(cx, &mut vctx, "chat-composer");
        vctx.simulate_input("Do not send on an uncertain stream");
        spi030_click(cx, &mut vctx, "send-message");
        assert_eq!(std::fs::read(&history).unwrap(), before);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "Do not send on an uncertain stream")
        );
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

/// SPI-033: keyboard cancel and a rejected save followed by a successful
/// retry keep the sidebar's confirmed title and history honest.
#[gpui::test]
async fn spi033_keyboard_cancel_and_rejected_save_retry_preserve_confirmed_title(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi033_rpc.py"),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    let original = std::fs::read(&history).unwrap();
    spi030_click(cx, &mut vctx, "rename-chat");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("SPI033 cancelled by keyboard");
    // Escape cancels the inline draft; nothing is written to history.
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("rename-edit").is_none());
    assert_eq!(std::fs::read(&history).unwrap(), original);
    spi030_click(cx, &mut vctx, "rename-chat");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("SPI033 retry name");
    std::fs::write(fixture.root().join("rename-fail"), "").unwrap();
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    std::fs::remove_file(fixture.root().join("rename-fail")).unwrap();
    // Error recovery returns focus to the same intact inline draft; Enter
    // retries without retyping and the confirmed name appears.
    assert!(vctx.debug_bounds("rename-edit").is_some());
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI033 retry name")
    );
    assert!(
        std::fs::read_to_string(&history)
            .unwrap()
            .contains("SPI033 retry name")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

/// SPI-034: deletion starts with a named, explicit history-impact confirmation.
#[gpui::test]
async fn spi034_cancel_retains_named_session_and_history(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Delete session"),
        "saved sessions need a user-facing Delete session action"
    );
    spi030_click(cx, &mut vctx, "delete-session");
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "Resume fixture"));
    assert!(texts.iter().any(|t| t == "Delete chat?"));
    spi030_click(cx, &mut vctx, "cancel-delete");
    spi030_click(cx, &mut vctx, "delete-session");
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "delete-session");
    // Tab reaches confirm and then Cancel; Space cancels, never deletes.
    vctx.simulate_keystrokes("tab tab space");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Delete chat?")
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Resume fixture"))
    );
    open_session_chooser(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Open session Resume fixture")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

/// A replaced source must not turn a named confirmation into deletion of
/// another history, a symlink target, or a working folder. All failures keep
/// the visible chat and its draft; fixing storage restores Resume listing.
#[gpui::test]
async fn spi034_replaced_history_fails_closed_and_retains_chat(cx: &mut TestAppContext) {
    for replacement in ["identity", "directory", "symlink"] {
        let fixture = DisposableFixture::create();
        let history = install_spi031_history(&fixture);
        let original = std::fs::read(&history).unwrap();
        let sentinel = fixture.project_dir().join("SPI034-sentinel.txt");
        std::fs::write(&sentinel, b"working files must survive").unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        vctx.simulate_input("SPI034 unsent draft");
        settle_for_a11y(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "delete-session");
        match replacement {
            "identity" => std::fs::write(
                &history,
                b"{\"type\":\"session\",\"id\":\"another-session\"}\n",
            )
            .unwrap(),
            "directory" => {
                std::fs::remove_file(&history).unwrap();
                std::fs::create_dir(&history).unwrap();
                std::fs::write(history.join("sentinel.txt"), b"not a history").unwrap();
            }
            "symlink" => {
                std::fs::remove_file(&history).unwrap();
                std::os::unix::fs::symlink(&sentinel, &history).unwrap();
            }
            _ => unreachable!(),
        }
        spi030_click(cx, &mut vctx, "confirm-delete");
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.contains("Could not move the session to macOS Trash."))
        );
        assert_eq!(
            std::fs::read(&sentinel).unwrap(),
            b"working files must survive"
        );
        if replacement == "directory" {
            assert_eq!(
                std::fs::read(history.join("sentinel.txt")).unwrap(),
                b"not a history"
            );
            std::fs::remove_dir_all(&history).unwrap();
        } else {
            assert!(history.exists());
            std::fs::remove_file(&history).unwrap();
        }
        std::fs::write(&history, &original).unwrap();
        spi030_click(cx, &mut vctx, "cancel-delete");
        let texts = read_a11y_texts(cx, *window);
        assert!(texts.iter().any(|t| t.contains("Resume fixture")));
        assert!(texts.iter().any(|t| t == "SPI034 unsent draft"));
        assert!(
            texts
                .iter()
                .any(|t| t.contains("idle Pi writer was closed for a failed Trash attempt")),
            "writer was closed for safety: {texts:?}"
        );
        spi030_click(cx, &mut vctx, "send-message");
        assert_eq!(std::fs::read(&history).unwrap(), original);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "SPI034 unsent draft")
        );
        open_session_chooser(cx, &mut vctx);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "Open session Resume fixture")
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
async fn spi034_full_length_name_keeps_confirmation_and_cancel_reachable(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi033_rpc.py"),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi030_click(cx, &mut vctx, "rename-chat");
    vctx.simulate_keystrokes("cmd-a");
    let name = "x".repeat(1024);
    vctx.simulate_input(&name);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let original = std::fs::read(&history).unwrap();
    spi030_click(cx, &mut vctx, "delete-session");
    assert!(read_a11y_texts(cx, *window).iter().any(|t| t
        == &format!("This moves “{name}” to Trash. Project files and worktrees are not deleted.")));
    for id in ["confirm-delete", "cancel-delete"] {
        let bounds = vctx.debug_bounds(id).unwrap();
        assert!(bounds.origin.y >= gpui::px(0.) && bounds.bottom() <= gpui::px(640.));
    }
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}
