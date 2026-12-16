//! commands capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::assert_composer_text_and_caret;
use crate::shared::dirty_git_fixture;
use crate::shared::effective_path;
use crate::shared::fixture_git;
use crate::shared::install_spi026_profile;
use crate::shared::install_spi028_boundary;
use crate::shared::install_spi030_sdk;
use crate::shared::install_spi031_history;
use crate::shared::install_spi045_history;
use crate::shared::isolated_pi_environment;
use crate::shared::open_readiness_composer;
use crate::shared::open_session_chooser;
use crate::shared::read_a11y_texts;
use crate::shared::settle_for_a11y;
use crate::shared::spi026_profile;
use crate::shared::spi030_cli_history;
use crate::shared::spi030_click;
use crate::shared::spi045_session_files;
use crate::shared::spi045_slash;
use crate::support::DisposableFixture;
use gpui::{TestAppContext, VisualTestContext};
use simple_pi_ide::app;

// SPI-040: drive production composer input/keys, inspect visible chooser and
// chat rows. No command handler or private chooser helper is invoked directly.
#[gpui::test]
async fn spi040_slash_keyboard_cancel_reopen_activate_once_without_prompt(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("/");
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible.iter().any(|t| t == "Built-in commands"),
        "{visible:?}"
    );
    for command in [
        "/model",
        "/thinking",
        "/new",
        "/resume",
        "/name",
        "/session",
        "/tree",
        "/fork",
        "/clone",
        "/compact",
        "/copy",
        "/quit",
    ] {
        assert!(
            visible
                .iter()
                .any(|t| t.starts_with(&format!("{command} ·"))),
            "missing {command}: {visible:?}"
        );
    }
    vctx.simulate_keystrokes("down escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Built-in commands")
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "/", 1);
    vctx.simulate_keystrokes("ctrl-space home down down");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "/new · New Chat · selected")
    );
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert!(vctx.debug_bounds("unsent-chat-0").is_some());
    assert!(vctx.debug_bounds("unsent-chat-1").is_some());
    assert!(
        vctx.debug_bounds("unsent-chat-2").is_none(),
        "one activation must create only one new chat"
    );
    assert!(
        !fixture.root().join("inbox.json").exists(),
        "selector must not deliver a prompt"
    );
    assert!(!read_a11y_texts(cx, *window).iter().any(|t| t == "You"));
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi040_filter_unavailable_unsupported_and_dismissed_commands_never_send(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    for input in ["/resume", "/new extra", "/unsupported", "/", "/new"] {
        vctx.simulate_keystrokes("cmd-a");
        vctx.simulate_input(input);
        settle_for_a11y(cx, &mut vctx);
        if input == "/resume" {
            let texts = read_a11y_texts(cx, *window);
            assert!(texts.iter().any(|t| t.starts_with("/resume ·")));
            assert!(!texts.iter().any(|t| t.starts_with("/thinking ·")));
            vctx.simulate_keystrokes("enter");
            settle_for_a11y(cx, &mut vctx);
            // SPI-042: the same project-scoped chooser as the sidebar action
            // opens. The consumed command draft is never sent or retained.
            let opened = read_a11y_texts(cx, *window);
            assert!(
                vctx.debug_bounds("resume-session-list").is_some(),
                "chooser must open: {opened:?}"
            );
            assert!(!opened.iter().any(|t| t.contains("is not wired yet")));
            vctx.simulate_keystrokes("escape");
            settle_for_a11y(cx, &mut vctx);
            assert!(vctx.debug_bounds("resume-session-list").is_none());
            assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
            assert!(!fixture.root().join("inbox.json").exists());
            assert!(vctx.debug_bounds("unsent-chat-1").is_none());
            let composer = vctx.debug_bounds("chat-composer").unwrap();
            vctx.simulate_click(composer.center(), gpui::Modifiers::none());
            continue;
        }
        if input == "/new extra" || input == "/unsupported" {
            assert!(
                read_a11y_texts(cx, *window)
                    .iter()
                    .any(|t| t.contains("No matching built-in"))
            );
        }
        vctx.simulate_keystrokes("escape");
        settle_for_a11y(cx, &mut vctx);
        for key in ["enter", "cmd-enter", "ctrl-enter"] {
            vctx.simulate_keystrokes(key);
            assert_composer_text_and_caret(cx, &mut vctx, &window, input, input.len());
        }
        spi030_click(cx, &mut vctx, "send-message");
        assert!(!fixture.root().join("inbox.json").exists());
        assert!(vctx.debug_bounds("unsent-chat-1").is_none());
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    }
    // Pointer activation is the same command path; repeated Enter in the new
    // plain composer must not create another chat or submit a prompt.
    vctx.simulate_keystrokes("ctrl-space");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "slash-option-2");
    assert!(vctx.debug_bounds("unsent-chat-1").is_some());
    assert!(vctx.debug_bounds("unsent-chat-2").is_none());
    assert!(!fixture.root().join("inbox.json").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi040_browsing_wraps_scrolls_and_dismissal_stays_with_its_chat(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("/");
    settle_for_a11y(cx, &mut vctx);
    for key in ["end", "home", "up", "down"] {
        vctx.simulate_keystrokes(key);
        settle_for_a11y(cx, &mut vctx);
        let last = matches!(key, "end" | "up");
        let label = if last {
            "/quit · Quit · selected"
        } else {
            "/model · Model picker · selected"
        };
        assert!(read_a11y_texts(cx, *window).iter().any(|t| t == label));
        let chooser = vctx.debug_bounds("slash-chooser").unwrap();
        let row = vctx
            .debug_bounds(if last {
                "slash-option-11"
            } else {
                "slash-option-0"
            })
            .unwrap();
        assert!(
            chooser.contains(&row.center()),
            "selected row reachable: {row:?} in {chooser:?}"
        );
        assert!(chooser.origin.y >= gpui::px(0.) && chooser.bottom() <= gpui::px(640.));
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        assert!(
            composer.bottom() < gpui::px(640.),
            "chooser must not push draft out of window"
        );
    }
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("/model");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Built-in commands")
    );
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Built-in commands")
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "/", 1);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_keystrokes("ctrl-space");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Built-in commands")
    );
    assert!(!fixture.root().join("inbox.json").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

fn install_spi041_boundary(fixture: &DisposableFixture) {
    use std::os::unix::fs::PermissionsExt;
    install_spi028_boundary(fixture);
    let pi = fixture.root().join("bin/pi");
    let script = std::fs::read_to_string(&pi)
        .unwrap()
        .replace(
            "['reasoner', 'plain']",
            "['reasoner', 'reasoner-next', 'plain']",
        )
        .replace("selected['id'] == 'reasoner'", "selected['id'] != 'plain'");
    std::fs::write(&pi, script).unwrap();
    std::fs::set_permissions(&pi, std::fs::Permissions::from_mode(0o755)).unwrap();
}

// SPI-041 uses production keyboard/pointer dispatch and visible UI plus the
// external Pi fixture's delivered prompt, never private command helpers.
#[gpui::test]
async fn spi041_slash_pickers_confirm_cancel_and_deliver_confirmed_settings(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi041_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("/m");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("model-picker").is_some(),
        "slash must open the existing graphical model picker"
    );
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Built-in commands")
    );
    vctx.simulate_keystrokes("down enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next prompt model: spi028-local/reasoner-next")
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    vctx.simulate_input("/thinking");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("thinking-picker").is_some());
    vctx.simulate_keystrokes("end enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next thinking: high")
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    for (command, picker) in [("/model", "model-picker"), ("/thinking", "thinking-picker")] {
        vctx.simulate_input(command);
        vctx.simulate_keystrokes("enter home");
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t == "Next prompt model: spi028-local/reasoner-next")
        );
        assert!(texts.iter().any(|t| t == "Next thinking: high"));
        vctx.simulate_keystrokes("escape");
        settle_for_a11y(cx, &mut vctx);
        assert!(vctx.debug_bounds(picker).is_none());
        assert_composer_text_and_caret(cx, &mut vctx, &window, command, command.len());
        // Reopening then immediately confirming must use the current setting,
        // not the browsed-and-cancelled cursor (Home above).
        vctx.simulate_keystrokes("ctrl-space enter enter");
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t == "Next prompt model: spi028-local/reasoner-next"),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Next thinking: high"),
            "{texts:?}"
        );
        assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    }
    assert!(
        !fixture
            .root()
            .join("Keep this retry draft-request.json")
            .exists()
    );
    vctx.simulate_input("Keep this retry draft");
    spi030_click(cx, &mut vctx, "send-message");
    settle_for_a11y(cx, &mut vctx);
    let delivered: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("Keep this retry draft-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(delivered["model"], "reasoner-next");
    assert_eq!(delivered["thinking"], "high");
    assert_eq!(delivered["prompt"], "Keep this retry draft");
    assert_eq!(delivered["previous"], serde_json::json!([]));
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi041_pointer_uses_same_pickers_preserves_newer_draft_and_chat_ownership(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi041_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("/model");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "slash-option-0");
    assert!(vctx.debug_bounds("model-picker").is_some());
    // Clicking another chat dismisses the popup without losing the source
    // command draft; returning requires explicitly reopening the picker.
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    assert!(vctx.debug_bounds("model-picker").is_none());
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next prompt model: spi028-local/reasoner")
    );
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert!(vctx.debug_bounds("model-picker").is_none());
    assert_composer_text_and_caret(cx, &mut vctx, &window, "/model", 6);
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_keystrokes("ctrl-space enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("model-picker").is_some());
    spi030_click(cx, &mut vctx, "model-option-1");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next prompt model: spi028-local/reasoner-next")
    );
    vctx.simulate_input("/thinking");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "slash-option-1");
    assert!(vctx.debug_bounds("thinking-picker").is_some());
    // Clicking the editor dismisses the picker. Reopening from the trigger
    // must preserve newer text rather than consuming the old slash command.
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("Keep this newer draft");
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("thinking-picker").is_none());
    spi030_click(cx, &mut vctx, "choose-next-thinking");
    spi030_click(cx, &mut vctx, "thinking-option-2");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this newer draft", 21);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next thinking: high")
    );
    spi030_click(cx, &mut vctx, "unsent-chat-1");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "Next prompt model: spi028-local/reasoner")
    );
    assert!(texts.iter().any(|t| t == "Next thinking: off"));
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this newer draft", 21);
    assert!(
        !fixture
            .root()
            .join("Keep this newer draft-request.json")
            .exists()
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

// SPI-042: production slash actions, observable chat/project/context state and
// unchanged saved histories. Pi/SDK boundaries are scripted in these GPUI tests.
#[gpui::test]
async fn spi042_new_uses_selected_project_and_allocates_one_unsent_worktree(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let head = dirty_git_fixture(&fixture);
    install_spi026_profile(&fixture, spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let original = effective_path(cx, &window);
    let other = fixture.root().join("project-B");
    std::fs::create_dir(&other).unwrap();
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![other.clone()]));
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "new-chat-project-1");
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("B draft stays in B");
    spi030_click(cx, &mut vctx, "project-entry-0");
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("/new");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let fresh = effective_path(cx, &window);
    assert_ne!(fresh, original);
    assert_ne!(fresh, other);
    let output = std::process::Command::new("/usr/bin/git")
        .args(["-C", fresh.to_str().unwrap(), "rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), head);
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    // The fresh chat belongs to the selected project: header and sidebar
    // render the same chat name.
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Unsent chat 3")
    );
    assert!(vctx.debug_bounds("unsent-chat-2").is_some());
    assert!(vctx.debug_bounds("unsent-chat-3").is_none());
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert_eq!(effective_path(cx, &window), original);
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    spi030_click(cx, &mut vctx, "project-entry-1");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "B draft stays in B", 18);
    assert!(!fixture.root().join("inbox.json").exists());
    assert!(!fixture.root().join("state/session-associations").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi042_resume_cancel_reopen_select_and_duplicate_preserve_context_without_prompt(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let other = fixture.root().join("project-B");
    std::fs::create_dir(&other).unwrap();
    let foreign = spi030_cli_history(&fixture, &other, "spi042-foreign", "Foreign history");
    let foreign_bytes = std::fs::read(&foreign).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("/resume");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        vctx.debug_bounds("resume-session-list").is_some(),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t == "Resume fixture"));
    assert!(!texts.iter().any(|t| t == "Foreign history"));
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("resume-session-list").is_none());
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert!(vctx.debug_bounds("unsent-chat-1").is_none());
    assert_eq!(std::fs::read(&history).unwrap(), original);
    // Cancel returns focus to the composer; pointer activation reuses the same
    // project chooser and its explicit CLI-writer handoff.
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("/res");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "slash-option-3");
    spi030_click(cx, &mut vctx, "open-resume-0");
    assert_eq!(std::fs::read(&history).unwrap(), original);
    spi030_click(cx, &mut vctx, "confirm-resume");
    let texts = read_a11y_texts(cx, *window);
    for expected in [
        "SPI031 saved question",
        "SPI031 saved answer",
        "Next thinking: high",
    ] {
        assert!(texts.iter().any(|t| t == expected), "{texts:?}");
    }
    let expected_path = format!(
        "Effective working path: {}",
        fixture.project_dir().canonicalize().unwrap().display()
    );
    assert!(texts.iter().any(|t| t == &expected_path));
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    // Reopening an already-open history selects it, not another chat/writer.
    vctx.simulate_input("/resume");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    assert!(vctx.debug_bounds("resume-session-list").is_none());
    assert!(vctx.debug_bounds("unsent-chat-2").is_none());
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == &expected_path)
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert_eq!(std::fs::read(&foreign).unwrap(), foreign_bytes);
    assert!(!fixture.root().join("state/worktrees").exists());
    assert!(!fixture.root().join("inbox.json").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// SPI-043: /name opens the rename UI and /session opens a read-only view
// mapped to the verified statistics result. Dismissing changes nothing.
#[gpui::test]
async fn spi043_slash_name_and_session_map_verified_stats_and_dismiss_without_history_change(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi043_rpc.py"),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    settle_for_a11y(cx, &mut vctx);
    // /name consumes the command draft and opens the rename UI itself.
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/name");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "Rename Pi session"), "{texts:?}");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("SPI043 slash renamed");
    spi030_click(cx, &mut vctx, "confirm-rename");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "SPI043 slash renamed"),
        "{texts:?}"
    );
    // The dialog closed and the consumed command draft left the composer empty.
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    // The rename persists in the saved history, not just the sidebar.
    let confirmed = std::fs::read(&history).unwrap();
    assert!(String::from_utf8_lossy(&confirmed).contains("SPI043 slash renamed"));
    // /session opens the read-only view mapped to the verified result.
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/session");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    for expected in [
        "Session name: SPI043 slash renamed",
        "Session ID: 00000000-0000-4000-8000-000000000031",
        "Messages — Total: 3 · User: 1 · Assistant: 1",
        "Tools: 1 calls, 1 results",
        "Tokens — Input: 0 · Output: 0 · Cache read: 0 · Cache write: 0 · Total: 0",
        "Cost: $0.000",
    ] {
        assert!(texts.iter().any(|t| t == expected), "{expected}: {texts:?}");
    }
    assert!(
        texts.iter().any(|t| t.starts_with("Session file: ")
            && t.contains("00000000-0000-4000-8000-000000000031.jsonl")),
        "{texts:?}"
    );
    // Dismissing the read-only view changes neither history nor draft.
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        !texts.iter().any(|t| t == "Session information"),
        "{texts:?}"
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert_eq!(std::fs::read(&history).unwrap(), confirmed);
    assert!(!fixture.root().join("inbox.json").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// SPI-043: without an open Pi session, both slash actions stay honest notices
// and never open a control or touch the surviving history.
#[gpui::test]
async fn spi043_slash_session_actions_without_open_session_are_honest_notices(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_spi030_sdk(&fixture);
    let executable = fixture.root().join("bin/pi");
    std::fs::write(&executable, include_str!("../support/spi043_rpc.py")).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let project = fixture.project_dir().canonicalize().unwrap();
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
    let worktree = worktree.canonicalize().unwrap();
    let id = "00000000-0000-4000-8000-000000000043";
    let history = spi030_cli_history(&fixture, &worktree, id, "SPI043 missing folder");
    let entries = [
        serde_json::json!({"type":"session", "id":id, "cwd":worktree, "name":"SPI043 missing folder"}),
        serde_json::json!({"type":"message", "message":{"role":"user", "content":"SPI043 saved question"}}),
        serde_json::json!({"type":"message", "message":{"role":"assistant", "provider":"fixture", "model":"reasoner", "content":[
            {"type":"text", "text":"SPI043 saved answer"}
        ]}}),
    ];
    std::fs::write(
        &history,
        entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
    )
    .unwrap();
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
        texts.iter().any(|t| t == "SPI043 missing folder"),
        "{texts:?}"
    );
    // Delete the idle worktree outside the IDE before opening the history.
    std::fs::remove_dir_all(&worktree).unwrap();
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    settle_for_a11y(cx, &mut vctx);
    let original = std::fs::read(&history).unwrap();
    // A missing-folder history has no open Pi session: both slash actions
    // explain themselves instead of opening a control.
    for command in ["/name", "/session"] {
        spi030_click(cx, &mut vctx, "chat-composer");
        vctx.simulate_keystrokes("cmd-a");
        vctx.simulate_input(command);
        settle_for_a11y(cx, &mut vctx);
        vctx.simulate_keystrokes("enter");
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|t| *t == format!(
                "{command} is unavailable: this chat has no open Pi session to act on. Open or resume a saved session first. Nothing was sent."
            )),
            "{texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|t| t == "Rename Pi session" || t == "Session information"),
            "{texts:?}"
        );
        // The unavailable explanation follows the existing unwired-command
        // pattern: the command draft stays visible and can never be sent.
        assert_composer_text_and_caret(cx, &mut vctx, &window, command, command.len());
        assert_eq!(std::fs::read(&history).unwrap(), original);
    }
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// SPI-043: a failed read-only statistics answer stays honest, and the idle
// conversation survives it: a later /session still maps the verified result.
#[gpui::test]
async fn spi043_failed_stats_read_is_honest_and_leaves_the_conversation_usable(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi043_rpc.py"),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    settle_for_a11y(cx, &mut vctx);
    let original = std::fs::read(&history).unwrap();
    std::fs::write(fixture.root().join("stats-fail"), "").unwrap();
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/session");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "Pi could not answer the read-only session-statistics request. Nothing about the session was changed; close and retry, or inspect the session in Pi."),
        "{texts:?}"
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    std::fs::remove_file(fixture.root().join("stats-fail")).unwrap();
    // The failed read returned its idle conversation: a retry maps the
    // verified result again.
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/session");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "Messages — Total: 3 · User: 1 · Assistant: 1"),
        "{texts:?}"
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// SPI-044: the graphical history-tree selector over Pi's validated tree data
// distinguishes the current position from its branches. Cancelling never
// changes the history position; confirming a different branch node moves the
// active history through Pi's supported extension navigation operation — the
// IDE verifies the move against Pi's own data and never edits history files.
#[gpui::test]
async fn spi044_tree_selector_distinguishes_position_and_branches_confirming_moves_history(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi044_rpc.py"),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    settle_for_a11y(cx, &mut vctx);
    let original = std::fs::read(&history).unwrap();
    let answer_id = "00000000-0000-4000-8000-000000000042";
    let branch_id = "00000000-0000-4000-8000-000000000043";
    let leaf = fixture.root().join("tree-leaf");
    assert_eq!(std::fs::read_to_string(&leaf).unwrap(), answer_id);
    // Cancelling: the selector distinguishes the current position and the
    // branches, and Escape dismisses it without changing the position.
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/tree");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "History tree"), "{texts:?}");
    assert!(
        texts
            .iter()
            .any(|t| *t == format!("branching history · 3 entries · current position: {answer_id}")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == "Row 1: branch point. user: SPI044 first question"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| *t == "Row 2: current position. assistant: SPI044 first answer"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == "Row 3: user: SPI044 branched question"),
        "{texts:?}"
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(!texts.iter().any(|t| t == "History tree"), "{texts:?}");
    // Canceling changed nothing: the position and the history are intact.
    assert_eq!(std::fs::read_to_string(&leaf).unwrap(), answer_id);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    // Confirming: reopen, move the selection to the branch node, and confirm.
    // The move goes through Pi's supported operation and is verified against
    // Pi's own data; the history file is never edited.
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/tree");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("down down");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t
            == "Moved the current position to the selected entry; the active history now follows that branch."),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| *t == format!("branching history · 3 entries · current position: {branch_id}")),
        "{texts:?}"
    );
    assert_eq!(std::fs::read_to_string(&leaf).unwrap(), branch_id);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// SPI-044: a failed read-only tree answer is an honest failure, and the idle
// conversation survives it: the selector returns the chat and a retry reads
// the tree again.
#[gpui::test]
async fn spi044_failed_tree_read_is_honest_and_leaves_the_conversation_usable(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi044_rpc.py"),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    settle_for_a11y(cx, &mut vctx);
    let original = std::fs::read(&history).unwrap();
    std::fs::write(fixture.root().join("tree-fail"), "").unwrap();
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/tree");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "Pi could not answer the read-only session-tree request. Nothing about the session was changed; close and retry, or inspect the session in Pi."),
        "{texts:?}"
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    std::fs::remove_file(fixture.root().join("tree-fail")).unwrap();
    // The failed read returned its idle conversation: a retry shows the tree.
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/tree");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "History tree"), "{texts:?}");
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// SPI-044: with no open Pi session, /tree explains itself honestly instead of
// opening the selector; the command draft stays visible and is never sent.
#[gpui::test]
async fn spi044_tree_command_without_open_session_is_an_honest_notice(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi031_history(&fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi044_rpc.py"),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("/tree");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "/tree is unavailable: this chat has no open Pi session to act on. Open or resume a saved session first. Nothing was sent."),
        "{texts:?}"
    );
    // The unavailable explanation follows the existing unwired-command
    // pattern: the command draft stays visible and can never be sent.
    assert_composer_text_and_caret(cx, &mut vctx, &window, "/tree", 5);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi045_cancel_selector_and_pi_cancellation_create_no_session(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi045_slash(cx, &mut vctx, "/fork");
    let texts = read_a11y_texts(cx, *window);
    for expected in [
        "Fork session",
        "Row 1: fork point. SPI031 saved question",
        "Row 2: fork point. SPI045 selected second question",
    ] {
        assert!(texts.iter().any(|t| t == expected), "{expected}: {texts:?}");
    }
    vctx.simulate_keystrokes("down escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("fork-row-0").is_none());
    assert_eq!(spi045_session_files(&history), vec![history.clone()]);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    // A real Pi extension can also veto session_before_fork. Surface that
    // answer honestly and preserve the source, then allow an ordinary retry.
    std::fs::write(fixture.root().join("fork-cancel"), "").unwrap();
    spi045_slash(cx, &mut vctx, "/fork");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("No new session was created; the source session is unchanged.")),
        "{texts:?}"
    );
    assert_eq!(spi045_session_files(&history), vec![history.clone()]);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    spi030_click(cx, &mut vctx, "close-fork");
    std::fs::remove_file(fixture.root().join("fork-cancel")).unwrap();
    spi045_slash(cx, &mut vctx, "/session");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Session ID: 00000000-0000-4000-8000-000000000031")
    );
    assert!(!fixture.root().join("state/worktrees").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi045_confirm_creates_distinct_session_preserving_source_project_cwd_and_no_worktree(
    cx: &mut TestAppContext,
) {
    spi045_assert_second_row_fork(cx, None).await;
}

#[gpui::test]
async fn spi045_tab_to_second_row_enter_retains_transcript_and_files(cx: &mut TestAppContext) {
    spi045_assert_second_row_fork(cx, Some("tab tab enter")).await;
}

#[gpui::test]
async fn spi045_tab_to_second_row_space_retains_transcript_and_files(cx: &mut TestAppContext) {
    spi045_assert_second_row_fork(cx, Some("tab tab space")).await;
}

#[gpui::test]
async fn spi045_tab_then_arrows_confirm_the_visible_selection(cx: &mut TestAppContext) {
    // Navigate from the focused row, not cursor 0; Enter must not reactivate
    // the row left behind by arrow navigation.
    for keys in [
        "tab down enter",
        "tab tab up down enter",
        "tab home end enter",
    ] {
        spi045_assert_second_row_fork(cx, Some(keys)).await;
    }
}

// Pointer selection and focused-row activation must produce the same retained
// transcript, persisted session and continuation through production UI actions.
async fn spi045_assert_second_row_fork(cx: &mut TestAppContext, keys: Option<&str>) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi045_slash(cx, &mut vctx, "/fork");
    if let Some(keys) = keys {
        vctx.simulate_keystrokes(keys);
    } else {
        spi030_click(cx, &mut vctx, "fork-row-1");
        vctx.simulate_keystrokes("enter");
    }
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("fork-row-0").is_none());
    assert_eq!(std::fs::read(&history).unwrap(), original);
    let fork_texts = read_a11y_texts(cx, *window);
    for retained in ["SPI031 saved question", "SPI031 saved answer"] {
        assert!(
            fork_texts.iter().any(|t| t == retained),
            "missing {retained}: {fork_texts:?}"
        );
    }
    assert!(
        !fork_texts
            .iter()
            .any(|t| t == "SPI045 selected second question"),
        "fork must display its own history, not the source's later turn: {fork_texts:?}"
    );
    let files = spi045_session_files(&history);
    assert_eq!(files.len(), 2);
    let fork = files.iter().find(|p| **p != history).unwrap();
    let fork_before_send = std::fs::read(fork).unwrap();
    let fork_text = String::from_utf8(fork_before_send.clone()).unwrap();
    let header: serde_json::Value =
        serde_json::from_str(fork_text.lines().next().unwrap()).unwrap();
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
    assert_eq!(
        header["parentSession"],
        history.canonicalize().unwrap().to_str().unwrap()
    );
    assert!(fork_text.contains("SPI031 saved question"));
    assert!(fork_text.contains("SPI031 saved answer"));
    assert!(!fork_text.contains("SPI045 selected second question"));
    spi045_slash(cx, &mut vctx, "/session");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| *t == format!("Session ID: {}", header["id"].as_str().unwrap())),
        "{texts:?}"
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| *t
            == format!(
                "Effective working path: {}",
                fixture.project_dir().canonicalize().unwrap().display()
            )),
        "{texts:?}"
    );
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("SPI045 fork-only continuation");
    spi030_click(cx, &mut vctx, "send-message");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t.starts_with("SPI045 completed in ")),
        "{texts:?}"
    );
    assert!(
        std::fs::read_to_string(fork)
            .unwrap()
            .contains("SPI045 fork-only continuation")
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    let binding = fixture
        .root()
        .join("state/session-associations")
        .join(format!("{}.json", header["id"].as_str().unwrap()));
    let binding: serde_json::Value =
        serde_json::from_slice(&std::fs::read(binding).unwrap()).unwrap();
    assert_eq!(binding["project_path"], header["cwd"]);
    assert_eq!(binding["effective_cwd"], header["cwd"]);
    assert_eq!(
        binding["session_file"],
        fork.canonicalize().unwrap().to_str().unwrap()
    );
    assert!(!fixture.root().join("state/worktrees").exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// A held subprocess blocks GPUI's deterministic backend executor; native
// macOS runs exercise the live warning while an actual Pi response is held.
#[test]
#[ignore = "requires macOS GUI/Accessibility, actual Pi, and a built production binary"]
fn spi045_actual_pi_native_fork_and_running_source_warning() {
    let evidence = std::env::temp_dir().join(format!("spi045-native-{}", std::process::id()));
    let status = std::process::Command::new("python3")
        .args(["-B", "tests/native_spi045.py", "--actual-pi"])
        .arg(std::env::var_os("SPI_ACTUAL_PI").unwrap_or_else(|| "/opt/homebrew/bin/pi".into()))
        .arg("--evidence-dir")
        .arg(&evidence)
        .status()
        .unwrap();
    assert!(status.success(), "native evidence: {}", evidence.display());
}

#[test]
#[ignore = "requires macOS GUI/Accessibility, actual Pi, and a built production binary"]
fn spi045_actual_pi_delayed_fork_quit_waits_for_binding_or_recovery() {
    for outcome in ["verified", "unconfirmed", "unconfirmed-before-stop"] {
        let evidence = std::env::temp_dir().join(format!(
            "spi045-native-quit-{outcome}-{}",
            std::process::id()
        ));
        let status = std::process::Command::new("python3")
            .args(["-B", "tests/native_spi045.py", "--actual-pi"])
            .arg(std::env::var_os("SPI_ACTUAL_PI").unwrap_or_else(|| "/opt/homebrew/bin/pi".into()))
            .args(["--quit-during-fork", outcome, "--evidence-dir"])
            .arg(&evidence)
            .status()
            .unwrap();
        assert!(status.success(), "native evidence: {}", evidence.display());
    }
}

#[test]
#[ignore = "requires macOS GUI/Accessibility, actual Pi, and a built production binary"]
fn spi045_actual_pi_dismissed_pending_fork_retains_recovery_with_and_without_quit() {
    for quit in [false, true] {
        let evidence = std::env::temp_dir().join(format!(
            "spi045-native-dismissed-quit-{quit}-{}",
            std::process::id()
        ));
        let mut command = std::process::Command::new("python3");
        command
            .args(["-B", "tests/native_spi045.py", "--actual-pi"])
            .arg(std::env::var_os("SPI_ACTUAL_PI").unwrap_or_else(|| "/opt/homebrew/bin/pi".into()))
            .args(["--dismiss-pending-fork", "--evidence-dir"])
            .arg(&evidence);
        if quit {
            command.args(["--quit-during-fork", "unconfirmed"]);
        }
        assert!(
            command.status().unwrap().success(),
            "native evidence: {}",
            evidence.display()
        );
    }
}

#[gpui::test]
async fn spi045_failed_fork_read_keeps_source_and_can_retry(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    std::fs::write(fixture.root().join("fork-fail"), "").unwrap();
    spi045_slash(cx, &mut vctx, "/fork");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with("Pi could not answer the fork request.")),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("synthetic-private-diagnostic"))
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert_eq!(spi045_session_files(&history), vec![history.clone()]);
    spi030_click(cx, &mut vctx, "close-fork");
    std::fs::remove_file(fixture.root().join("fork-fail")).unwrap();
    spi045_slash(cx, &mut vctx, "/fork");
    assert!(vctx.debug_bounds("fork-row-1").is_some());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi045_partially_completed_fork_closes_connection_without_retrying_or_sending(
    cx: &mut TestAppContext,
) {
    for failure in [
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
            // Real app-local persistence failure, not an owned-service mock.
            let bindings = fixture.root().join("state/session-associations");
            std::fs::remove_dir_all(&bindings).unwrap();
            std::fs::write(bindings, "external file blocks the association directory").unwrap();
        } else {
            std::fs::write(fixture.root().join(failure), "").unwrap();
        }
        spi045_slash(cx, &mut vctx, "/fork");
        vctx.simulate_keystrokes("down enter");
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(
                |t| t.contains("Pi may have created a new session. This connection was closed")
            ),
            "{failure}: {texts:?}"
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        let files = spi045_session_files(&history);
        assert_eq!(files.len(), 2);
        let fork = files.iter().find(|p| **p != history).unwrap();
        let fork_original = std::fs::read(fork).unwrap();
        // Reconfirming and Send after dismissal cannot mutate an uncertain
        // session, create another fork, or silently start a new conversation.
        vctx.simulate_keystrokes("enter");
        spi030_click(cx, &mut vctx, "close-fork");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(
                |t| t.contains("Pi may have created a new session. This connection was closed")
            ),
            "{failure}: recovery lost on dismissal: {texts:?}"
        );
        spi030_click(cx, &mut vctx, "chat-composer");
        vctx.simulate_input("SPI045 uncertain session must not send");
        spi030_click(cx, &mut vctx, "send-message");
        assert_eq!(spi045_session_files(&history), files);
        assert_eq!(std::fs::read(fork).unwrap(), fork_original);
        assert_eq!(std::fs::read(&history).unwrap(), original);
        assert!(!fixture.root().join("state/worktrees").exists());
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
async fn spi045_fork_keeps_existing_effective_cwd_different_from_project(cx: &mut TestAppContext) {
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
    spi045_slash(cx, &mut vctx, "/fork");
    vctx.simulate_keystrokes("down enter");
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

#[gpui::test]
async fn spi045_long_fork_selector_keeps_keyboard_selection_and_cancel_visible(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let mut extra = std::fs::OpenOptions::new()
        .append(true)
        .open(&history)
        .unwrap();
    use std::io::Write;
    for index in 2..80 {
        writeln!(
            extra,
            "{}",
            serde_json::json!({"type":"message", "id":format!("extra-{index}"),
            "message":{"role":"user", "content":format!("SPI045 long history question {index}")}})
        )
        .unwrap();
    }
    drop(extra);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi045_slash(cx, &mut vctx, "/fork");
    vctx.simulate_keystrokes("end");
    settle_for_a11y(cx, &mut vctx);
    let last = vctx.debug_bounds("fork-row-79").unwrap();
    let close = vctx.debug_bounds("close-fork").unwrap();
    assert!(
        last.origin.y >= gpui::px(0.) && last.bottom() <= gpui::px(640.),
        "selected row must be visible: {last:?}"
    );
    assert!(
        close.origin.y >= gpui::px(0.) && close.bottom() <= gpui::px(640.),
        "cancel must remain reachable: {close:?}"
    );
    spi030_click(cx, &mut vctx, "close-fork");
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert_eq!(spi045_session_files(&history), vec![history]);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}
