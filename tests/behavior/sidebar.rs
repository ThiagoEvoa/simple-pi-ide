//! sidebar capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::assert_composer_text_and_caret;
use crate::shared::install_spi030_sdk;
use crate::shared::install_spi031_history;
use crate::shared::isolated_pi_environment;
use crate::shared::open_fixture_composer;
use crate::shared::open_readiness_composer;
use crate::shared::read_a11y_texts;
use crate::shared::read_project_state;
use crate::shared::settle_for_a11y;
use crate::shared::spi030_cli_history;
use crate::shared::spi030_click;
use crate::support::DisposableFixture;
use gpui::{AppContext, TestAppContext, VisualTestContext};
use simple_pi_ide::app;

/// SE-4: compare actual laid-out path and chat regions, not string presence.
/// SE-5's actual system-font foreground/background is checked by native smoke
/// (GPUI's test platform does not expose painted glyph colors).
#[gpui::test]
async fn sidebar_headers_contain_wrapped_paths_before_chat_labels(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
    let header = vctx.debug_bounds("project-entry-0").unwrap();
    // An available project is labelled by its folder name alone; the entire
    // saved path must not appear on its row.
    assert!(
        vctx.debug_bounds("project-path-0").is_none(),
        "available project must not show its entire path"
    );
    let chat = vctx.debug_bounds("unsent-chat-0").unwrap();
    assert!(header.bottom() <= chat.top(), "chat must follow header");

    let segment = "another project with a very long name";
    let b = fixture
        .root()
        .join(segment)
        .join(segment)
        .join(segment)
        .join(segment);
    std::fs::create_dir_all(&b).unwrap();
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![b.clone()]));
    std::fs::remove_dir_all(&b).unwrap();
    settle_for_a11y(cx, &mut vctx);
    // A third unavailable project keeps the sidebar list overflowing after the
    // Projects header and its add control were merged into one row, so the
    // scroll assertions below still exercise a genuinely scrollable region.
    let c = fixture
        .root()
        .join(segment)
        .join(segment)
        .join("yet another project with a very long name");
    std::fs::create_dir_all(&c).unwrap();
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![c.clone()]));
    std::fs::remove_dir_all(&c).unwrap();
    settle_for_a11y(cx, &mut vctx);
    // Restore A while the unavailable B entry wraps below it. New chats
    // are created by section plus buttons, without a separate footer.
    let row = vctx.debug_bounds("project-entry-0").unwrap();
    vctx.simulate_click(row.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let b_header = vctx.debug_bounds("project-entry-1").unwrap();
    let b_path = vctx.debug_bounds("project-path-1").unwrap();
    let unavailable = vctx.debug_bounds("project-unavailable-1").unwrap();
    assert!(
        b_path.bottom() <= b_header.bottom(),
        "wrapped saved path must be contained: {b_path:?} vs {b_header:?}"
    );
    assert!(
        unavailable.bottom() <= b_header.bottom(),
        "unavailable state belongs inside the growing header"
    );
    let list = vctx.debug_bounds("project-list").unwrap();
    assert!(vctx.debug_bounds("new-chat-action").is_none());
    let b_before = b_header.top();
    vctx.simulate_event(gpui::ScrollEvent {
        position: list.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    settle_for_a11y(cx, &mut vctx);
    let b_after = vctx.debug_bounds("project-entry-1").unwrap();
    assert!(
        b_after.top() < b_before,
        "overflowing project list must actually scroll"
    );
    let unavailable = vctx.debug_bounds("project-unavailable-1").unwrap();
    assert!(
        unavailable.top() >= list.top() && unavailable.bottom() <= list.bottom(),
        "scrolled unavailable state must be reachable"
    );
    assert!(vctx.debug_bounds("new-chat-action").is_none());
}

#[gpui::test]
async fn sidebar_session_click_opens_history_without_confirmation(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    spi030_click(cx, &mut vctx, "saved-session-0-0");
    assert!(
        vctx.debug_bounds("resume-dialog").is_none(),
        "sidebar click must open the session, not a confirmation dialog"
    );
    let texts = read_a11y_texts(cx, *window);
    for expected in [
        "SPI031 saved question",
        "SPI031 saved answer",
        "Next prompt model: fixture/reasoner",
        "Next thinking: high",
    ] {
        assert!(texts.iter().any(|t| t == expected), "{expected}: {texts:?}");
    }
    assert!(
        vctx.debug_bounds("saved-session-0-0").is_none(),
        "opened history must not be duplicated in the sidebar"
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert!(!fixture.root().join("state/worktrees").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn sidebar_session_failed_open_keeps_draft_and_retries_inline(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    std::fs::write(fixture.root().join("resume-wrong-id"), "").unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    spi030_click(cx, &mut vctx, "saved-session-0-0");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with("Could not open session.")),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t == "Keep this retry draft"));
    assert!(
        !texts
            .iter()
            .any(|t| t == "CLI writer closed — Open session")
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    std::fs::remove_file(fixture.root().join("resume-wrong-id")).unwrap();
    spi030_click(cx, &mut vctx, "saved-session-0-0");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI031 saved answer")
    );
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Keep this retry draft")
    );
    spi030_click(cx, &mut vctx, "unsent-chat-1");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI031 saved answer")
    );
    vctx.simulate_input("SPI031 resumed question");
    spi030_click(cx, &mut vctx, "send-message");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI031 resumed response")
    );
    assert_eq!(
        std::fs::read_to_string(&history)
            .unwrap()
            .matches("SPI031 resumed question")
            .count(),
        1
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn sidebar_opens_sessions_without_a_resume_button(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi031_history(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    assert!(vctx.debug_bounds("resume-pi-session").is_none());
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.starts_with("Resume Pi Session"))
    );
    spi030_click(cx, &mut vctx, "saved-session-0-0");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI031 saved answer")
    );
    assert!(vctx.debug_bounds("new-chat-project-0").is_some());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn project_name_row_toggles_all_sessions_without_losing_the_active_draft(
    cx: &mut TestAppContext,
) {
    fn assert_expanded(cx: &mut TestAppContext, window: gpui::AnyWindowHandle, expected: bool) {
        let json = cx
            .update_window(window, |_, w, _| w.debug_a11y_tree_json())
            .unwrap()
            .unwrap();
        let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
        let row = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .find(|node| node["element_id"] == "Name(\"project-entry-0\")")
            .unwrap();
        assert_eq!(row["aria"]["expanded"], expected);
    }

    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    settle_for_a11y(cx, &mut vctx);
    assert_expanded(cx, *window, true);
    assert!(vctx.debug_bounds("unsent-chat-0").is_some());
    assert!(vctx.debug_bounds("saved-session-0-0").is_some());

    spi030_click(cx, &mut vctx, "project-entry-0");
    assert_expanded(cx, *window, false);
    assert!(
        vctx.debug_bounds("unsent-chat-0").is_none(),
        "collapsed project hides drafts"
    );
    assert!(
        vctx.debug_bounds("saved-session-0-0").is_none(),
        "collapsed project hides saved sessions"
    );
    assert!(
        vctx.debug_bounds("chat-composer").is_some(),
        "collapse does not close the active chat"
    );

    spi030_click(cx, &mut vctx, "project-entry-0");
    assert_expanded(cx, *window, true);
    assert!(vctx.debug_bounds("unsent-chat-0").is_some());
    assert!(vctx.debug_bounds("saved-session-0-0").is_some());
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);

    spi030_click(cx, &mut vctx, "project-entry-0");
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    assert_expanded(cx, *window, true);
    assert!(vctx.debug_bounds("unsent-chat-0").is_some());
    assert!(
        vctx.debug_bounds("unsent-chat-1").is_some(),
        "new chat reveals the project's sessions"
    );
    assert!(vctx.debug_bounds("saved-session-0-0").is_some());
    assert_eq!(std::fs::read(&history).unwrap(), original);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn sidebar_sessions_are_indented_and_separated(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi031_history(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    let project = vctx.debug_bounds("project-entry-0").unwrap();
    let first = vctx.debug_bounds("unsent-chat-0").unwrap();
    let second = vctx.debug_bounds("unsent-chat-1").unwrap();
    let saved = vctx.debug_bounds("saved-session-0-0").unwrap();
    assert!(
        first.left() >= project.left() + gpui::px(16.),
        "sessions are indented under their project"
    );
    assert!(
        second.top() >= first.bottom() + gpui::px(4.),
        "draft sessions have a visible gap"
    );
    assert!(
        saved.top() >= second.bottom() + gpui::px(4.),
        "saved sessions use the same separation"
    );
    assert_eq!(first.left(), saved.left());
    assert_eq!(first.right(), saved.right());
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn standalone_chat_section_works_without_projects_and_restores_drafts(
    cx: &mut TestAppContext,
) {
    fn chat_path(
        cx: &mut TestAppContext,
        window: &gpui::WindowHandle<app::RootView>,
    ) -> std::path::PathBuf {
        read_a11y_texts(cx, **window)
            .iter()
            .find_map(|text| text.strip_prefix("Effective working path: "))
            .unwrap()
            .into()
    }
    let fixture = DisposableFixture::create();
    install_spi031_history(&fixture);
    let state = fixture.root().join("state");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch.clone(), cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    assert!(read_a11y_texts(cx, *window).iter().any(|t| t == "Chat"));
    assert!(vctx.debug_bounds("remove-project-chat").is_none());
    spi030_click(cx, &mut vctx, "new-chat-project-chat");
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Independent draft");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Independent draft", 17);
    assert_eq!(read_project_state(cx, &window), (0, None));
    let cwd = chat_path(cx, &window);
    assert_eq!(cwd, state.canonicalize().unwrap().join("chat-workspace"));
    spi030_click(cx, &mut vctx, "project-entry-chat");
    assert!(vctx.debug_bounds("unsent-chat-0").is_none());
    spi030_click(cx, &mut vctx, "project-entry-chat");
    assert!(vctx.debug_bounds("unsent-chat-0").is_some());
    spi030_click(cx, &mut vctx, "new-chat-project-chat");
    assert!(vctx.debug_bounds("unsent-chat-1").is_some());
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    assert_eq!(read_project_state(cx, &window).0, 1);
    let chat_header = vctx.debug_bounds("project-entry-chat").unwrap();
    let project_header = vctx.debug_bounds("project-entry-0").unwrap();
    assert!(chat_header.bottom() <= project_header.top());
    spi030_click(cx, &mut vctx, "project-entry-0");
    assert!(vctx.debug_bounds("unsent-chat-2").is_none());
    assert!(
        vctx.debug_bounds("unsent-chat-0").is_some(),
        "project collapse is independent of Chat"
    );
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Independent draft", 17);
    assert_eq!(read_project_state(cx, &window), (1, None));
    spi030_click(cx, &mut vctx, "remove-project-control");
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(vctx.debug_bounds("unsent-chat-0").is_some());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("chat-composer").is_none());
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert_composer_text_and_caret(cx, &mut vctx, &reopened, "Independent draft", 17);
    assert_eq!(chat_path(cx, &reopened), cwd);
    assert_eq!(read_project_state(cx, &reopened), (0, None));
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn standalone_chat_sent_session_returns_only_in_chat_after_restart(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let state = fixture.root().join("state");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch.clone(), cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "new-chat-project-chat");
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Standalone request");
    spi030_click(cx, &mut vctx, "send-message");
    let delivered: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture.root().join("delivered.json")).unwrap())
            .unwrap();
    let cwd = state.canonicalize().unwrap().join("chat-workspace");
    assert_eq!(delivered["cwd"], cwd.display().to_string());
    assert_eq!(delivered["prompt"], "Standalone request");
    assert_eq!(
        delivered["binding_at_delivery"]["project_path"],
        cwd.display().to_string()
    );
    let history = std::path::PathBuf::from(delivered["sessionFile"].as_str().unwrap());
    let bytes = std::fs::read(&history).unwrap();
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("saved-session-chat-0").is_some());
    assert!(vctx.debug_bounds("saved-session-chat-1").is_none());
    assert!(vctx.debug_bounds("unsent-chat-0").is_none());
    assert!(vctx.debug_bounds("chat-composer").is_none());
    assert_eq!(read_project_state(cx, &reopened), (0, None));
    assert_eq!(std::fs::read(&history).unwrap(), bytes);
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn standalone_chat_saved_history_opens_and_sends_without_a_project(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let project_history = install_spi031_history(&fixture);
    let original_project = std::fs::read(&project_history).unwrap();
    let state = fixture.root().join("state");
    let chat_dir = state.join("chat-workspace");
    std::fs::create_dir_all(&chat_dir).unwrap();
    let chat_dir = chat_dir.canonicalize().unwrap();
    let id = "00000000-0000-4000-8000-000000000099";
    let history = spi030_cli_history(&fixture, &chat_dir, id, "Standalone saved history");
    let mut entries: Vec<serde_json::Value> = std::str::from_utf8(&original_project)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    entries[0]["id"] = serde_json::json!(id);
    entries[0]["cwd"] = serde_json::json!(chat_dir);
    entries[0]["name"] = serde_json::json!("Standalone saved history");
    std::fs::write(
        &history,
        entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
    )
    .unwrap();
    let original_chat = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text == "Standalone saved history")
    );
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text == "Resume fixture")
    );
    spi030_click(cx, &mut vctx, "saved-session-chat-0");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text == "SPI031 saved answer")
    );
    assert_eq!(
        std::fs::read(&history).unwrap(),
        original_chat,
        "opening is read-only"
    );
    assert_eq!(read_project_state(cx, &window), (0, None));
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Continue standalone history");
    spi030_click(cx, &mut vctx, "send-message");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text == "SPI031 resumed response")
    );
    let updated = std::fs::read_to_string(&history).unwrap();
    assert!(updated.contains("Continue standalone history"));
    assert_eq!(std::fs::read(&project_history).unwrap(), original_project);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn standalone_chat_restart_does_not_recreate_a_missing_working_folder(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let state = fixture.root().join("state");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch.clone(), cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    let folder = state.join("chat-workspace");
    assert!(
        !folder.exists(),
        "launch does not allocate a working folder"
    );
    spi030_click(cx, &mut vctx, "new-chat-project-chat");
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Keep me without recreating my folder");
    settle_for_a11y(cx, &mut vctx);
    assert!(folder.is_dir());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    std::fs::rename(&folder, state.join("moved-chat-folder")).unwrap();
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert!(
        !folder.exists(),
        "opening a restored draft must not recreate its missing folder"
    );
    let texts = read_a11y_texts(cx, *reopened);
    assert!(texts.iter().any(|text| text == "Missing working folder"));
    assert!(
        texts
            .iter()
            .any(|text| text == "Keep me without recreating my folder")
    );
    spi030_click(cx, &mut vctx, "send-message");
    assert!(!fixture.root().join("delivered.json").exists());
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn standalone_chat_is_a_separate_section_above_the_projects_heading(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi031_history(&fixture);
    let state = fixture.root().join("state");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    let chat = vctx.debug_bounds("project-entry-chat").unwrap();
    let projects = vctx.debug_bounds("add-project-control").unwrap();
    assert!(
        chat.bottom() <= projects.top(),
        "Chat must appear above the Projects heading, not below it"
    );
    spi030_click(cx, &mut vctx, "new-chat-project-chat");
    let session = vctx.debug_bounds("unsent-chat-0").unwrap();
    let projects = vctx.debug_bounds("add-project-control").unwrap();
    assert!(session.bottom() <= projects.top());
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle_for_a11y(cx, &mut vctx);
    let project = vctx.debug_bounds("project-entry-0").unwrap();
    let projects = vctx.debug_bounds("add-project-control").unwrap();
    assert!(projects.bottom() <= project.top());
    spi030_click(cx, &mut vctx, "project-entry-chat");
    assert!(vctx.debug_bounds("unsent-chat-0").is_none());
    assert!(vctx.debug_bounds("project-entry-0").is_some());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn sidebar_uses_section_plus_buttons_without_a_duplicate_new_chat_footer(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi031_history(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    assert!(vctx.debug_bounds("new-chat-action").is_none());
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    assert!(vctx.debug_bounds("unsent-chat-1").is_some());
    assert!(vctx.debug_bounds("new-chat-action").is_none());
    spi030_click(cx, &mut vctx, "new-chat-project-chat");
    assert!(vctx.debug_bounds("unsent-chat-2").is_some());
    assert!(vctx.debug_bounds("new-chat-action").is_none());
    assert_eq!(read_project_state(cx, &window).1, None);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}
