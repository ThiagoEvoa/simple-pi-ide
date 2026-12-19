//! composer capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::assert_composer_text_and_caret;
use crate::shared::click_sidebar_item;
use crate::shared::dirty_git_fixture;
use crate::shared::effective_path;
use crate::shared::install_spi026_profile;
use crate::shared::install_spi030_sdk;
use crate::shared::install_spi031_history;
use crate::shared::isolated_pi_environment;
use crate::shared::open_fixture_composer;
use crate::shared::open_readiness_composer;
use crate::shared::read_a11y_texts;
use crate::shared::read_project_state;
use crate::shared::settle_for_a11y;
use crate::shared::spi026_profile;
use crate::shared::spi030_cli_history;
use crate::shared::spi030_click;
use crate::support::DisposableFixture;
use gpui::{AppContext, EntityInputHandler, TestAppContext, VisualTestContext};
use simple_pi_ide::app;

/// SPI-013: New Chat is available only in the selected project context. The
/// draft is visible under project A, accepts text through GPUI's text-input
/// event path, and remains attached to A after selecting B; switching never
/// displays A's text in B; opening a draft alone never checks or runs Pi.
#[gpui::test]
async fn new_unsent_chat_is_project_scoped_and_editable(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let first = fixture.root().join("project-a");
    let second = fixture.root().join("project-b");
    std::fs::create_dir_all(&first).expect("create project A");
    std::fs::create_dir_all(&second).expect("create project B");
    let state_dir = fixture.root().join("state");

    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
    let window = task.await.expect("production window should open");
    cx.run_until_parked();
    let entity = *window;
    let mut vctx = VisualTestContext::from_window(entity, cx);
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();
    assert!(
        read_a11y_texts(cx, entity)
            .iter()
            .all(|text| text != "New Chat"),
        "there must be no global New Chat action before selecting a project"
    );

    for project in [&first, &second] {
        window
            .update(cx, |root, _, cx| root.add_project(cx))
            .expect("Add Project action");
        cx.simulate_path_prompt_response(|_| Some(vec![project.clone()]));
        settle_for_a11y(cx, &mut vctx);
    }

    // Select A using the rendered project row, then invoke the visible,
    // project-context-only New Chat control by real GPUI hit testing.
    let row = vctx
        .debug_bounds("project-entry-0")
        .expect("project A row bounds");
    vctx.simulate_click(
        gpui::point(
            row.origin.x + gpui::px(30.),
            row.origin.y + row.size.height / 2.,
        ),
        gpui::Modifiers::none(),
    );
    settle_for_a11y(cx, &mut vctx);
    let new_chat = vctx
        .debug_bounds("new-chat-project-0")
        .expect("selected project exposes New Chat");
    vctx.simulate_click(
        gpui::point(
            new_chat.origin.x + new_chat.size.width / 2.,
            new_chat.origin.y + new_chat.size.height / 2.,
        ),
        gpui::Modifiers::none(),
    );
    settle_for_a11y(cx, &mut vctx);

    let opened = read_a11y_texts(cx, entity);
    assert!(
        opened.iter().any(|text| text == "Unsent chat 1"),
        "draft should open in project A context with its synced name: {opened:?}"
    );
    let canonical_first = std::fs::canonicalize(&first).expect("fixture project A canonicalizes");
    assert!(
        opened
            .iter()
            .any(|text| text == &format!("Working context: {}", canonical_first.display())),
        "initial working context should identify A: {opened:?}"
    );
    assert!(
        opened.iter().any(|text| text == "Write a message…"),
        "new draft starts with an empty editable composer: {opened:?}"
    );
    assert!(
        opened.iter().any(|text| text == "Message composer"),
        "the editable composer should be labeled for accessibility: {opened:?}"
    );
    assert!(
        opened.iter().any(|text| text == "Unsent chat 1"),
        "draft should appear under project A in the sidebar: {opened:?}"
    );
    assert!(
        opened.iter().any(|text| text
            == "Send runs Pi in this chat's working folder. Pi saves sent conversations; unsent chats and drafts are saved locally.")
            && vctx.debug_bounds("pi-readiness").is_none(),
        "opening a draft must not check or run Pi: {opened:?}"
    );

    // Focus the actual composer and type through GPUI's platform text input
    // event path, rather than editing a model helper directly.
    let composer = vctx
        .debug_bounds("chat-composer")
        .expect("editable composer bounds");
    vctx.simulate_click(
        gpui::point(
            composer.origin.x + gpui::px(24.),
            composer.origin.y + gpui::px(24.),
        ),
        gpui::Modifiers::none(),
    );
    cx.simulate_input(entity, "unsent SPI-013 draft");
    settle_for_a11y(cx, &mut vctx);
    let edited = read_a11y_texts(cx, entity);
    assert!(
        edited.iter().any(|text| text == "unsent SPI-013 draft"),
        "typed text should appear in the composer: {edited:?}"
    );

    // Click inside existing text, away from its end, and type through the same
    // GPUI input path. This must reposition the native text-input selection,
    // not merely retain the previous insertion point.
    vctx.simulate_click(
        gpui::point(
            composer.origin.x + gpui::px(42.),
            composer.origin.y + gpui::px(24.),
        ),
        gpui::Modifiers::none(),
    );
    cx.simulate_input(entity, "X");
    settle_for_a11y(cx, &mut vctx);
    let inserted = read_a11y_texts(cx, entity);
    assert!(
        inserted.iter().any(|text| text == "unsXent SPI-013 draft"),
        "clicking within the draft should move the caret and insert at that position: {inserted:?}"
    );

    // Select with a rendered left-button drag, then query the selected range
    // through the production EntityInputHandler API before editing. The query
    // proves this gesture established a nonempty native text selection.
    let drag_start = gpui::point(
        composer.origin.x + gpui::px(42.),
        composer.origin.y + gpui::px(24.),
    );
    let drag_end = gpui::point(
        composer.origin.x + gpui::px(65.),
        composer.origin.y + gpui::px(24.),
    );
    vctx.simulate_mouse_down(drag_start, gpui::MouseButton::Left, gpui::Modifiers::none());
    vctx.simulate_mouse_move(
        drag_end,
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    vctx.simulate_mouse_up(drag_end, gpui::MouseButton::Left, gpui::Modifiers::none());
    let selected = window
        .update(cx, |root, window, cx| {
            root.selected_text_range(false, window, cx).unwrap()
        })
        .expect("read dragged selection");
    assert_eq!(
        selected.range,
        3..6,
        "drag selects the expected Xen substring"
    );
    assert!(!selected.reversed);
    // Reverse the pointer gesture: the ordered range stays the same, but
    // native text services must see the active end at its start.
    vctx.simulate_mouse_down(drag_end, gpui::MouseButton::Left, gpui::Modifiers::none());
    vctx.simulate_mouse_move(
        drag_start,
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    vctx.simulate_mouse_up(drag_start, gpui::MouseButton::Left, gpui::Modifiers::none());
    let selected = window
        .update(cx, |root, window, cx| {
            root.selected_text_range(false, window, cx).unwrap()
        })
        .unwrap();
    assert_eq!(selected.range, 3..6);
    assert!(selected.reversed);
    cx.simulate_input(entity, "DR");
    settle_for_a11y(cx, &mut vctx);
    let replaced = read_a11y_texts(cx, entity);
    assert!(
        replaced.iter().any(|text| text == "unsDRt SPI-013 draft"),
        "typing replaces the dragged selection: {replaced:?}"
    );
    let caret = window
        .update(cx, |root, window, cx| {
            root.selected_text_range(false, window, cx)
                .expect("composer caret is available")
        })
        .expect("read caret after replacement");
    assert_eq!(
        caret.range,
        5..5,
        "replacement leaves caret after inserted text"
    );

    // Native editor systems also set selection using this callback. Select a
    // second nonempty range and read it back before exercising deletion.
    let selected = window
        .update(cx, |root, window, cx| {
            root.set_selected_text_range(7..10, window, cx);
            root.selected_text_range(false, window, cx)
                .expect("composer selection is available")
        })
        .expect("set deletion range through GPUI input handler");
    assert_eq!(selected.range, 7..10, "SPI substring is selected");
    // Dispatch the actual editor key, not an empty replacement callback.
    // GPUI forwards non-printing keys to application-owned editor bindings.
    cx.simulate_keystrokes(entity, "backspace");
    settle_for_a11y(cx, &mut vctx);
    let deleted = read_a11y_texts(cx, entity);
    assert!(
        deleted.iter().any(|text| text == "unsDRt -013 draft"),
        "Backspace removes the selected substring: {deleted:?}"
    );
    let caret = window
        .update(cx, |root, window, cx| {
            root.selected_text_range(false, window, cx)
                .expect("composer caret is available")
        })
        .expect("read caret after deletion");
    assert_eq!(
        caret.range,
        7..7,
        "deletion leaves caret at the removed range start"
    );

    cx.simulate_keystrokes(entity, "cmd-a");
    let selected = window
        .update(cx, |root, window, cx| {
            root.selected_text_range(false, window, cx).unwrap()
        })
        .unwrap();
    assert_eq!(
        selected.range,
        0..17,
        "leave a nonempty selection before switching contexts"
    );

    // Select B by clicking its rendered project row. The original draft remains
    // listed under A while B receives its own empty workspace context.
    let row_b = vctx
        .debug_bounds("project-entry-1")
        .expect("project B row remains visible");
    vctx.simulate_click(
        gpui::point(
            row_b.origin.x + gpui::px(30.),
            row_b.origin.y + row_b.size.height / 2.,
        ),
        gpui::Modifiers::none(),
    );
    settle_for_a11y(cx, &mut vctx);
    let switched = read_a11y_texts(cx, entity);
    assert!(
        switched.iter().any(|text| text == "Unsent chat 1"),
        "A's unsent draft remains in its project sidebar context: {switched:?}"
    );
    assert!(
        switched
            .iter()
            .any(|text| text == "Open a chat in project-b"),
        "B does not display A's chat: {switched:?}"
    );
    assert!(
        !switched.iter().any(|text| text == "unsDRt -013 draft"),
        "A's composer text must not move to B: {switched:?}"
    );
    assert!(
        !switched
            .iter()
            .any(|text| text == "Send" || text == "Prompt"),
        "switching projects must not run Pi: {switched:?}"
    );

    // Return to A to prove the unsent content remains attached and editable
    // after a project switch; opening/switching has not created a Pi response.
    let row_a = vctx
        .debug_bounds("project-entry-0")
        .expect("project A row remains visible");
    vctx.simulate_click(
        gpui::point(
            row_a.origin.x + gpui::px(30.),
            row_a.origin.y + row_a.size.height / 2.,
        ),
        gpui::Modifiers::none(),
    );
    settle_for_a11y(cx, &mut vctx);
    let returned = read_a11y_texts(cx, entity);
    assert!(
        returned.iter().any(|text| text == "unsDRt -013 draft"),
        "A's unsent content should remain in A after switching: {returned:?}"
    );
    let selected = window
        .update(cx, |root, window, cx| {
            root.selected_text_range(false, window, cx).unwrap()
        })
        .unwrap();
    assert_eq!(
        selected.range,
        17..17,
        "context switches reset selection to this draft's end"
    );
    assert!(!selected.reversed);
    assert!(
        returned.iter().any(|text| text == "New chat · not sent"),
        "the draft remains unsent: {returned:?}"
    );
    assert!(
        !returned
            .iter()
            .any(|text| text.contains("SPI-013 scripted reply")),
        "opening and switching does not produce a Pi response"
    );
}

/// Native selection callbacks use UTF-16, while Rust stores UTF-8. Exercise
/// that public editor contract in the real production window, not draft fields.
#[gpui::test]
async fn composer_native_ranges_replace_delete_and_collapse_to_utf16_carets(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
    let entity = *window;
    cx.simulate_input(entity, "A🙂éZ");
    settle_for_a11y(cx, &mut vctx);

    let selected = window
        .update(cx, |root, window, cx| {
            root.set_selected_text_range(1..4, window, cx);
            root.selected_text_range(false, window, cx).unwrap()
        })
        .unwrap();
    assert_eq!(
        selected.range,
        1..4,
        "select the emoji and accented character"
    );
    assert!(!selected.reversed);
    // Multi-character typing arrives as successive replace(None, character)
    // callbacks; only the first must consume the old nonempty selection.
    cx.simulate_input(entity, "漢Q");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "A漢QZ", 3);

    window
        .update(cx, |root, window, cx| {
            root.set_selected_text_range(1..3, window, cx);
            assert_eq!(
                root.selected_text_range(false, window, cx).unwrap().range,
                1..3
            );
            root.replace_text_in_range(None, "", window, cx);
        })
        .unwrap();
    assert_composer_text_and_caret(cx, &mut vctx, &window, "AZ", 1);

    // An explicit range supplied by native text services wins over selection.
    window
        .update(cx, |root, window, cx| {
            root.set_selected_text_range(0..1, window, cx);
            assert_eq!(
                root.selected_text_range(false, window, cx).unwrap().range,
                0..1
            );
            root.replace_text_in_range(Some(1..2), "🙂", window, cx);
        })
        .unwrap();
    assert_composer_text_and_caret(cx, &mut vctx, &window, "A🙂", 3);
}

/// The macOS backend sends non-printing keys back to GPUI keybindings. Prove
/// selection exists before editing, and use actual keys for both delete modes.
#[gpui::test]
async fn composer_keyboard_selection_and_deletion_use_grapheme_boundaries(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
    let entity = *window;
    cx.simulate_input(entity, "a👩‍💻e\u{301}Z");
    cx.simulate_keystrokes(entity, "left shift-left shift-left");
    let selected = window
        .update(cx, |root, window, cx| {
            root.selected_text_range(false, window, cx).unwrap()
        })
        .unwrap();
    assert_eq!(
        selected.range,
        1..8,
        "reverse selection spans two graphemes, seven UTF-16 units"
    );
    assert!(selected.reversed);
    cx.simulate_input(entity, "🙂Q");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "a🙂QZ", 4);

    cx.simulate_keystrokes(entity, "shift-left");
    let selected = window
        .update(cx, |root, window, cx| {
            root.selected_text_range(false, window, cx).unwrap()
        })
        .unwrap();
    assert_eq!(selected.range, 3..4);
    cx.simulate_keystrokes(entity, "delete");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "a🙂Z", 3);
    cx.simulate_keystrokes(entity, "backspace");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "aZ", 1);
    cx.simulate_keystrokes(entity, "delete");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "a", 1);

    cx.simulate_keystrokes(entity, "cmd-a");
    let selected = window
        .update(cx, |root, window, cx| {
            root.selected_text_range(false, window, cx).unwrap()
        })
        .unwrap();
    assert_eq!(
        selected.range,
        0..1,
        "Select All is an application command, not simulated native magic"
    );
    cx.simulate_input(entity, "fresh");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "fresh", 5);
    cx.simulate_keystrokes(entity, "cmd-a backspace backspace delete");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
}

/// SE-3: the same callbacks used by native setMarkedText/insertText must
/// replace preedit, not leave a spacing accent in the committed message.
#[gpui::test]
async fn composer_dead_key_commit_replaces_preedit(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
    window
        .update(cx, |root, window, cx| {
            root.replace_and_mark_text_in_range(None, "´", Some(1..1), window, cx);
            root.replace_text_in_range(None, "é", window, cx);
            assert_eq!(root.marked_text_range(window, cx), None);
        })
        .unwrap();
    assert_composer_text_and_caret(cx, &mut vctx, &window, "é", 1);
}

/// Preedit updates use UTF-16 ranges, including selection relative to the new
/// preedit. Explicit replacement ranges take precedence, as with plain input.
#[gpui::test]
async fn composer_preedit_updates_selection_unmark_and_context_reset(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
    cx.simulate_input(*window, "AZ");
    window
        .update(cx, |root, window, cx| {
            root.set_selected_text_range(1..1, window, cx);
            root.replace_and_mark_text_in_range(None, "🙂é", Some(2..3), window, cx);
            assert_eq!(root.marked_text_range(window, cx), Some(1..4));
            assert_eq!(
                root.selected_text_range(false, window, cx).unwrap().range,
                3..4
            );
            root.replace_and_mark_text_in_range(None, "漢", Some(0..1), window, cx);
            assert_eq!(
                root.text_for_range(0..usize::MAX, &mut None, window, cx)
                    .as_deref(),
                Some("A漢Z")
            );
            assert_eq!(root.marked_text_range(window, cx), Some(1..2));
            assert_eq!(
                root.selected_text_range(false, window, cx).unwrap().range,
                1..2
            );
            root.replace_text_in_range(Some(0..1), "Q", window, cx);
            assert_eq!(root.marked_text_range(window, cx), None);
        })
        .unwrap();
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Q漢Z", 1);
    window
        .update(cx, |root, window, cx| {
            root.replace_and_mark_text_in_range(Some(1..2), "🙂é", Some(99..99), window, cx);
            assert_eq!(
                root.selected_text_range(false, window, cx).unwrap().range,
                4..4
            );
            root.unmark_text(window, cx);
            assert_eq!(root.marked_text_range(window, cx), None);
            root.replace_text_in_range(None, "!", window, cx);
        })
        .unwrap();
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Q🙂é!Z", 5);
    window
        .update(cx, |root, window, cx| {
            root.replace_and_mark_text_in_range(Some(1..4), "´", None, window, cx);
            root.replace_and_mark_text_in_range(None, "", None, window, cx);
            assert_eq!(root.marked_text_range(window, cx), None);
        })
        .unwrap();
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Q!Z", 1);
    window
        .update(cx, |root, window, cx| {
            root.replace_and_mark_text_in_range(None, "´", None, window, cx);
        })
        .unwrap();
    // A real A -> B -> A context switch must not carry a marked range into
    // B or subsequent edits in A (A's existing draft text remains).
    let b = fixture.root().join("project-b");
    std::fs::create_dir_all(&b).unwrap();
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![b]));
    settle_for_a11y(cx, &mut vctx);
    window
        .update(cx, |root, window, cx| {
            assert_eq!(root.marked_text_range(window, cx), None);
            assert!(root.selected_text_range(false, window, cx).is_none());
        })
        .unwrap();
    let action = vctx.debug_bounds("new-chat-project-1").unwrap();
    vctx.simulate_click(action.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    cx.simulate_input(*window, "B independent");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "B independent", 13);
    let row = vctx.debug_bounds("project-entry-0").unwrap();
    vctx.simulate_click(row.center(), gpui::Modifiers::none());
    window
        .update(cx, |root, window, cx| {
            assert_eq!(root.marked_text_range(window, cx), None);
        })
        .unwrap();
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Q´!Z", 4);
}

/// SE-7: each rendered chat row must recover its own draft, including an
/// earlier draft after another New Chat and after visiting another project.
#[gpui::test]
async fn multiple_unsent_chats_restore_exact_drafts_through_sidebar_selection(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let a = fixture.root().join("project-a");
    let b = fixture.root().join("project-b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    // Seed the canonical paths the production folder picker persists.
    let a = std::fs::canonicalize(a).unwrap();
    let b = std::fs::canonicalize(b).unwrap();
    let state = fixture.root().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("projects.json"),
        serde_json::json!([
            {"path": a, "name": "project-a"},
            {"path": b, "name": "project-b"},
        ])
        .to_string(),
    )
    .unwrap();
    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    let project = vctx.debug_bounds("project-entry-0").unwrap();
    vctx.simulate_click(project.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);

    let first = "FIRST ORIGINAL DRAFT é🙂";
    let second = "SECOND DISTINCT DRAFT 漢";
    for draft in [first, second] {
        let action = vctx.debug_bounds("new-chat-project-0").unwrap();
        vctx.simulate_click(action.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        vctx.simulate_click(composer.center(), gpui::Modifiers::none());
        cx.simulate_input(*window, draft);
        assert_composer_text_and_caret(cx, &mut vctx, &window, draft, draft.encode_utf16().count());
    }
    let first_row = vctx.debug_bounds("unsent-chat-0").unwrap();
    let second_row = vctx.debug_bounds("unsent-chat-1").unwrap();
    assert!(
        first_row.bottom() <= second_row.top(),
        "distinct laid-out rows"
    );

    // This first click reproduced SE-7 before the fix: the second draft
    // remained displayed despite clicking the first actual laid-out row.
    for _ in 0..2 {
        for (selector, draft, selected) in
            [("unsent-chat-0", first, 0), ("unsent-chat-1", second, 1)]
        {
            click_sidebar_item(cx, &mut vctx, selector);
            assert_composer_text_and_caret(
                cx,
                &mut vctx,
                &window,
                draft,
                draft.encode_utf16().count(),
            );
            assert_chat_rows_accessible(cx, *window, 2, selected);
        }
    }

    // Mark the existing final character without changing draft2's text.
    // Clicking its already-selected row preserves preedit; changing rows
    // clears the native marked range instead of leaking it into draft1.
    let end = second.encode_utf16().count();
    window
        .update(cx, |root, w, cx| {
            root.replace_and_mark_text_in_range(Some(end - 1..end), "漢", Some(1..1), w, cx);
            assert_eq!(root.marked_text_range(w, cx), Some(end - 1..end));
        })
        .unwrap();
    click_sidebar_item(cx, &mut vctx, "unsent-chat-1");
    window
        .update(cx, |root, w, cx| {
            assert_eq!(root.marked_text_range(w, cx), Some(end - 1..end));
        })
        .unwrap();
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    window
        .update(cx, |root, w, cx| {
            assert_eq!(root.marked_text_range(w, cx), None);
        })
        .unwrap();
    assert_composer_text_and_caret(cx, &mut vctx, &window, first, first.encode_utf16().count());
    click_sidebar_item(cx, &mut vctx, "unsent-chat-1");
    assert_composer_text_and_caret(cx, &mut vctx, &window, second, end);

    // Leave a nonempty selection in draft2. Switching rows resets transient
    // editing state rather than applying that range to draft1.
    cx.simulate_keystrokes(*window, "cmd-a");
    window
        .update(cx, |root, w, cx| {
            assert_eq!(
                root.selected_text_range(false, w, cx).unwrap().range,
                0..second.encode_utf16().count()
            );
        })
        .unwrap();
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    assert_composer_text_and_caret(cx, &mut vctx, &window, first, first.encode_utf16().count());
    // Row navigation focuses the recovered composer: no composer click is
    // needed for subsequent input, and only this draft may be changed.
    cx.simulate_input(*window, "!");
    let edited_first = format!("{first}!");
    assert_composer_text_and_caret(
        cx,
        &mut vctx,
        &window,
        &edited_first,
        edited_first.encode_utf16().count(),
    );

    click_sidebar_item(cx, &mut vctx, "project-entry-1");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("chat-composer").is_none(),
        "B cannot display A's draft"
    );
    let action = vctx.debug_bounds("new-chat-project-1").unwrap();
    vctx.simulate_click(action.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    cx.simulate_input(*window, "B INDEPENDENT");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "B INDEPENDENT", 13);
    assert_chat_rows_accessible(cx, *window, 3, 2);

    // Returning by the project header restores A's selected first chat, not
    // merely the most recently created chat. B retains its own association.
    click_sidebar_item(cx, &mut vctx, "project-entry-0");
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("unsent-chat-0").is_none());
    // The header now also collapses A; expand it again before inspecting rows.
    click_sidebar_item(cx, &mut vctx, "project-entry-0");
    assert_composer_text_and_caret(
        cx,
        &mut vctx,
        &window,
        &edited_first,
        edited_first.encode_utf16().count(),
    );
    assert_chat_rows_accessible(cx, *window, 3, 0);
    // Re-picking an existing project uses the same remembered selection.
    click_sidebar_item(cx, &mut vctx, "unsent-chat-2");
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![a.clone()]));
    assert_composer_text_and_caret(
        cx,
        &mut vctx,
        &window,
        &edited_first,
        edited_first.encode_utf16().count(),
    );
    assert_eq!(
        read_project_state(cx, &window),
        (2, Some("project-a".to_string()))
    );
    assert_chat_rows_accessible(cx, *window, 3, 0);
    click_sidebar_item(cx, &mut vctx, "unsent-chat-2");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "B INDEPENDENT", 13);
    assert_eq!(
        read_project_state(cx, &window).1.as_deref(),
        Some("project-b")
    );
    click_sidebar_item(cx, &mut vctx, "unsent-chat-1");
    assert_composer_text_and_caret(
        cx,
        &mut vctx,
        &window,
        second,
        second.encode_utf16().count(),
    );
    assert_eq!(
        read_project_state(cx, &window).1.as_deref(),
        Some("project-a")
    );
    assert_chat_rows_accessible(cx, *window, 3, 1);
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    assert_composer_text_and_caret(
        cx,
        &mut vctx,
        &window,
        &edited_first,
        edited_first.encode_utf16().count(),
    );

    // An existing chat row may remain visible after its directory moves,
    // but must not bypass the project's availability guard.
    click_sidebar_item(cx, &mut vctx, "unsent-chat-2");
    settle_for_a11y(cx, &mut vctx);
    std::fs::rename(&a, fixture.root().join("moved-a")).unwrap();
    settle_for_a11y(cx, &mut vctx);
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "B INDEPENDENT", 13);
    assert_eq!(
        read_project_state(cx, &window).1.as_deref(),
        Some("project-b")
    );
    assert_chat_rows_accessible(cx, *window, 3, 2);
}

/// Assert the actual accessibility nodes expose selectable controls, not
/// just label text. Also require unselected rows to report false explicitly.
fn assert_chat_rows_accessible(
    cx: &mut TestAppContext,
    window: gpui::AnyWindowHandle,
    count: u64,
    selected: u64,
) {
    fn collect(value: &serde_json::Value, rows: &mut Vec<(u64, bool)>) {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(aria) = map.get("aria")
                    && let Some(id) = aria.get("label").and_then(|id| id.as_str())
                    && let Some(id) = id
                        .strip_prefix("Unsent chat ")
                        .and_then(|label| label.split_once(" in ").map(|(number, _)| number))
                {
                    assert_eq!(aria["role"], "Tab");
                    assert!(
                        aria["on_action"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|a| a == "Click")
                    );
                    rows.push((
                        id.parse::<u64>().unwrap() - 1,
                        aria["selected"].as_bool().unwrap(),
                    ));
                }
                for child in map.values() {
                    collect(child, rows);
                }
            }
            serde_json::Value::Array(items) => {
                for child in items {
                    collect(child, rows);
                }
            }
            _ => {}
        }
    }
    let json = cx
        .update_window(window, |_, w, _| w.debug_a11y_tree_json())
        .unwrap()
        .unwrap();
    let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
    let mut rows = Vec::new();
    collect(&tree, &mut rows);
    rows.sort_unstable_by_key(|(id, _)| *id);
    assert_eq!(
        rows.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        (0..count).collect::<Vec<_>>(),
        "all real chat controls must appear in the a11y tree: {tree}"
    );
    for (id, is_selected) in rows {
        assert_eq!(is_selected, id == selected, "selected state for chat {id}");
    }
}

#[gpui::test]
async fn composer_grows_then_scrolls_without_consuming_transcript(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
    let initial = vctx.debug_bounds("chat-composer").unwrap();
    cx.simulate_input(*window, "first\nsecond\nthird\nfourth\nfifth\nsixth");
    settle_for_a11y(cx, &mut vctx);
    let grown = vctx.debug_bounds("chat-composer").unwrap();
    assert!(
        grown.size.height > initial.size.height,
        "composer grows: {initial:?} -> {grown:?}"
    );
    let long = (0..60).fold(String::new(), |mut output, i| {
        use std::fmt::Write as _;
        writeln!(output, "line {i} 🙂").expect("writing to a String cannot fail");
        output
    });
    // Replace the draft through native selection/input callbacks.
    vctx.simulate_keystrokes("cmd-a");
    cx.simulate_input(*window, &long);
    settle_for_a11y(cx, &mut vctx);
    let capped = vctx.debug_bounds("chat-composer").unwrap();
    assert!(
        capped.size.height <= gpui::px(310.),
        "bounded composer: {capped:?}"
    );
    assert!(vctx.debug_bounds("chat-transcript").unwrap().size.height > gpui::px(0.));
    let area = vctx.debug_bounds("composer-text-area").unwrap();
    let bottom_index = window
        .update(cx, |root, window, cx| {
            root.character_index_for_point(
                gpui::point(area.left() + gpui::px(4.), area.bottom() - gpui::px(8.)),
                window,
                cx,
            )
            .unwrap()
        })
        .unwrap();
    assert!(
        bottom_index > long.encode_utf16().count() / 2,
        "typing reveals the tail, got UTF-16 index {bottom_index}"
    );

    cx.simulate_input(*window, &long);
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(
        vctx.debug_bounds("chat-composer").unwrap().size.height,
        capped.size.height
    );
    vctx.simulate_keystrokes("cmd-a backspace");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(
        vctx.debug_bounds("chat-composer").unwrap().size.height,
        initial.size.height
    );
}

#[gpui::test]
async fn composer_clipboard_and_vertical_arrows_edit_the_draft(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
    cx.simulate_input(*window, "abcd\nabcd\nabcd");
    vctx.simulate_keystrokes("up down");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "abcd\nabcd\nabcd", 14);
    vctx.simulate_keystrokes("up left shift-up cmd-c");
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("d\nabc"));
    vctx.simulate_keystrokes("cmd-a cmd-v");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "d\nabc", 5);
    vctx.simulate_keystrokes("shift-enter");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "d\nabc\n", 6);
    vctx.simulate_keystrokes("cmd-a cmd-x");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    vctx.simulate_keystrokes("cmd-v");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "d\nabc\n", 6);
}

#[gpui::test]
async fn composer_enter_sends_the_prompt_without_adding_a_newline(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, &spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let inbox: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("inbox.json")).expect("Enter delivers the prompt"),
    )
    .unwrap();
    assert_eq!(inbox["message"], "Keep this retry draft");
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn composer_footer_keeps_settings_inside_card_and_popup_above_text(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, &spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let card = vctx.debug_bounds("chat-composer").unwrap();
    for selector in ["choose-next-model", "choose-next-thinking", "send-message"] {
        let control = vctx.debug_bounds(selector).unwrap();
        assert!(
            card.contains(&control.center()),
            "{selector} belongs inside composer"
        );
    }
    let model = vctx.debug_bounds("choose-next-model").unwrap();
    vctx.simulate_click(model.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let popup = vctx.debug_bounds("model-picker").unwrap();
    assert!(
        popup.bottom() <= card.top(),
        "popup must not cover editor: {popup:?}, {card:?}"
    );
    vctx.simulate_keystrokes("escape");
    assert!(
        !fixture.root().join("inbox.json").exists(),
        "settings do not send a prompt"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn folder_icon_opens_working_directory_without_expanding_context_or_touching_draft(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, &spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    assert_eq!(
        vctx.debug_bounds("working-context-details")
            .unwrap()
            .size
            .height,
        gpui::px(0.)
    );
    let folder = vctx.debug_bounds("open-working-folder").unwrap();
    let rename = vctx.debug_bounds("rename-chat").unwrap();
    assert!(rename.right() <= folder.left(), "rename sits beside folder");
    assert!((folder.center().y - rename.center().y).abs() <= gpui::px(2.));
    vctx.simulate_click(folder.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(
        cx.opened_path(),
        Some(fixture.project_dir().canonicalize().unwrap()),
        "open the session directory itself, not its parent"
    );
    assert_eq!(
        vctx.debug_bounds("working-context-details")
            .unwrap()
            .size
            .height,
        gpui::px(0.)
    );
    vctx.simulate_keystrokes("space");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(
        vctx.debug_bounds("working-context-details")
            .unwrap()
            .size
            .height,
        gpui::px(0.)
    );
    assert!(!fixture.root().join("inbox.json").exists());
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn composer_pickers_dismiss_outside_without_changing_settings_or_blocking_clicks(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, &spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    for (trigger, popup) in [
        ("choose-next-model", "model-picker"),
        ("choose-next-thinking", "thinking-picker"),
    ] {
        let bounds = vctx.debug_bounds(trigger).unwrap();
        vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        assert!(vctx.debug_bounds(popup).is_some());
        // Clicking inside the menu header must not dismiss it.
        let menu = vctx.debug_bounds(popup).unwrap();
        vctx.simulate_click(
            gpui::point(menu.left() + gpui::px(10.), menu.top() + gpui::px(10.)),
            gpui::Modifiers::none(),
        );
        settle_for_a11y(cx, &mut vctx);
        assert!(vctx.debug_bounds(popup).is_some());
        let editor = vctx.debug_bounds("composer-text-area").unwrap();
        vctx.simulate_click(editor.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        assert!(vctx.debug_bounds(popup).is_none());
        vctx.simulate_input("x");
        settle_for_a11y(cx, &mut vctx);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|text| text.contains('x') && text.contains("Keep this retry")),
            "outside click still focuses editor"
        );
        let bounds = vctx.debug_bounds(trigger).unwrap();
        vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        assert!(vctx.debug_bounds(popup).is_some());
        vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        assert!(
            vctx.debug_bounds(popup).is_none(),
            "trigger toggles closed, not reopened by outside handler"
        );
    }
    assert!(!fixture.root().join("inbox.json").exists());
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|text| text == "Next prompt model: profile-provider/distinct-default")
    );
    assert!(texts.iter().any(|text| text == "Next thinking: high"));
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn persisted_chats_relaunch_restores_draft_and_lists_history_without_opening_it(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_spi030_sdk(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, _vctx) = open_readiness_composer(cx, &fixture, launch.clone()).await;
    let cwd = effective_path(cx, &window);
    let draft = "Keep this retry draft";
    let project = fixture.project_dir().canonicalize().unwrap();
    let history = spi030_cli_history(&fixture, &project, "retained-session", "Retained session");
    let bytes = std::fs::read(&history).unwrap();
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    let task =
        cx.update(|cx| app::open_main_window_with_pi(&fixture.root().join("state"), launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *reopened);
    assert!(
        texts.iter().any(|t| t == "Unsent chat 1"),
        "draft row lost after relaunch: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "Retained session"),
        "saved session missing from sidebar: {texts:?}"
    );
    assert!(
        vctx.debug_bounds("chat-composer").is_none(),
        "launch must not select or open a session"
    );
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert_eq!(
        effective_path(cx, &reopened),
        cwd,
        "restoration must reuse the original isolated working folder"
    );
    assert!(read_a11y_texts(cx, *reopened).iter().any(|t| t == draft));
    assert_eq!(std::fs::read(history).unwrap(), bytes);
    reopened
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn persisted_chats_sent_isolated_session_returns_once_under_original_project(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_spi030_sdk(&fixture);
    std::fs::write(
        fixture.root().join("package.json"),
        r#"{"name":"@earendil-works/pi-coding-agent","version":"1.10.0","type":"module"}"#,
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch.clone()).await;
    let cwd = effective_path(cx, &window);
    spi030_click(cx, &mut vctx, "send-message");
    let receipt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture.root().join("delivered.json")).unwrap())
            .unwrap();
    let history = std::path::PathBuf::from(receipt["sessionFile"].as_str().unwrap());
    let bytes = std::fs::read(&history).unwrap();
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    let task =
        cx.update(|cx| app::open_main_window_with_pi(&fixture.root().join("state"), launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("saved-session-0-0").is_some());
    assert!(vctx.debug_bounds("saved-session-0-1").is_none());
    assert!(
        vctx.debug_bounds("unsent-chat-0").is_none(),
        "sent chat must not also restore as an unsent draft"
    );
    assert!(vctx.debug_bounds("chat-composer").is_none());
    assert!(cwd.is_dir(), "original working folder survives relaunch");
    assert_eq!(std::fs::read(&history).unwrap(), bytes);
    reopened
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn persisted_chats_corrupt_drafts_are_not_overwritten_by_new_chat(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let original = b"{ interrupted or damaged draft store";
    std::fs::write(state.join("drafts.json"), original).unwrap();
    let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Draft storage unreadable"))
    );
    vctx.simulate_input("New draft must not destroy the damaged original");
    settle_for_a11y(cx, &mut vctx);
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(std::fs::read(state.join("drafts.json")).unwrap(), original);
}

#[gpui::test]
async fn unsent_chats_can_be_deleted_without_removing_other_drafts_or_folders(
    cx: &mut TestAppContext,
) {
    for standalone in [false, true] {
        for draft in ["", "Discard only this draft"] {
            let fixture = DisposableFixture::create();
            let history = install_spi031_history(&fixture);
            let history_bytes = std::fs::read(&history).unwrap();
            let state = fixture.root().join("state");
            let launch =
                isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
            let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch.clone(), cx));
            let window = task.await.unwrap();
            let mut vctx = VisualTestContext::from_window(*window, cx);
            settle_for_a11y(cx, &mut vctx);
            if !standalone {
                window
                    .update(cx, |root, _, cx| root.add_project(cx))
                    .unwrap();
                cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
                settle_for_a11y(cx, &mut vctx);
            }
            let plus = if standalone {
                "new-chat-project-chat"
            } else {
                "new-chat-project-0"
            };
            spi030_click(cx, &mut vctx, plus);
            let composer = vctx.debug_bounds("chat-composer").unwrap();
            vctx.simulate_click(composer.center(), gpui::Modifiers::none());
            vctx.simulate_input(draft);
            settle_for_a11y(cx, &mut vctx);
            let cwd = std::path::PathBuf::from(
                read_a11y_texts(cx, *window)
                    .iter()
                    .find_map(|text| text.strip_prefix("Effective working path: "))
                    .unwrap(),
            );
            spi030_click(cx, &mut vctx, plus);
            let composer = vctx.debug_bounds("chat-composer").unwrap();
            vctx.simulate_click(composer.center(), gpui::Modifiers::none());
            vctx.simulate_input("Keep the other draft");
            spi030_click(cx, &mut vctx, "unsent-chat-0");
            spi030_click(cx, &mut vctx, "delete-session");
            assert!(
                vctx.debug_bounds("delete-popup").is_some(),
                "unsent chats have a working delete control"
            );
            spi030_click(cx, &mut vctx, "cancel-delete");
            assert_composer_text_and_caret(
                cx,
                &mut vctx,
                &window,
                draft,
                draft.encode_utf16().count(),
            );
            spi030_click(cx, &mut vctx, "delete-session");
            spi030_click(cx, &mut vctx, "confirm-delete");
            assert!(vctx.debug_bounds("unsent-chat-0").is_none());
            assert!(vctx.debug_bounds("unsent-chat-1").is_some());
            assert!(vctx.debug_bounds("delete-popup").is_none());
            assert!(vctx.debug_bounds("chat-composer").is_none());
            assert!(
                cwd.is_dir(),
                "deleting a draft must not remove its working folder"
            );
            assert_eq!(std::fs::read(&history).unwrap(), history_bytes);
            let drafts: serde_json::Value =
                serde_json::from_slice(&std::fs::read(state.join("drafts.json")).unwrap()).unwrap();
            assert_eq!(drafts["records"].as_array().unwrap().len(), 1);
            assert_eq!(drafts["records"][0]["message"], "Keep the other draft");
            window.update(cx, |_, w, _| w.remove_window()).unwrap();
            cx.run_until_parked();
            let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
            let reopened = task.await.unwrap();
            let mut vctx = VisualTestContext::from_window(*reopened, cx);
            settle_for_a11y(cx, &mut vctx);
            assert!(vctx.debug_bounds("unsent-chat-1").is_none());
            spi030_click(cx, &mut vctx, "unsent-chat-0");
            assert_composer_text_and_caret(cx, &mut vctx, &reopened, "Keep the other draft", 20);
            reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
async fn unsent_chat_failed_delete_keeps_the_draft_and_can_retry(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let state = fixture.root().join("state");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "new-chat-project-chat");
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Keep until deletion is saved");
    settle_for_a11y(cx, &mut vctx);
    let file = state.join("drafts.json");
    let bytes = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap(); // Deterministic atomic-rename failure, even as root.
    spi030_click(cx, &mut vctx, "delete-session");
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(vctx.debug_bounds("delete-popup").is_some());
    assert!(vctx.debug_bounds("unsent-chat-0").is_some());
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text.starts_with("Could not save draft deletion."))
    );
    spi030_click(cx, &mut vctx, "cancel-delete");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep until deletion is saved", 28);
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, bytes).unwrap();
    spi030_click(cx, &mut vctx, "delete-session");
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(vctx.debug_bounds("delete-popup").is_none());
    assert!(vctx.debug_bounds("unsent-chat-0").is_none());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&file).unwrap()).unwrap(),
        serde_json::json!({"version": 1, "records": []})
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn persisted_chats_future_partial_and_unreadable_drafts_disable_autosave(
    cx: &mut TestAppContext,
) {
    for case in ["future", "partial", "unreadable", "extension"] {
        let fixture = DisposableFixture::create();
        let state = fixture.root().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let file = state.join("drafts.json");
        let original = match case {
            "future" => serde_json::json!({"version":999,"records":[]}).to_string(),
            "partial" => serde_json::json!([
                {"project":fixture.project_dir(),"message":"Never discard this valid row"},
                {"project":fixture.project_dir(),"message":false}
            ])
            .to_string(),
            "extension" => serde_json::json!([
                {"project":fixture.project_dir(),"message":"keep","new_field":"unknown content"}
            ])
            .to_string(),
            _ => String::new(),
        };
        if case == "unreadable" {
            std::fs::create_dir(&file).unwrap();
            std::fs::write(file.join("sentinel"), b"keep").unwrap();
        } else {
            std::fs::write(&file, &original).unwrap();
        }
        let (window, mut vctx) = open_fixture_composer(cx, &fixture).await;
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.contains("Draft storage unreadable"))
        );
        vctx.simulate_input("New text must not replace protected content");
        settle_for_a11y(cx, &mut vctx);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
        if case == "unreadable" {
            assert_eq!(std::fs::read(file.join("sentinel")).unwrap(), b"keep");
        } else {
            assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        }
    }
}

#[gpui::test]
async fn persisted_chats_legacy_launch_is_read_only_and_save_migrates_without_reassignment(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let state = state.canonicalize().unwrap();
    let project = fixture.project_dir().canonicalize().unwrap();
    let standalone = state.join("chat-workspace");
    let missing = fixture.root().join("saved-missing-folder");
    let projects = serde_json::json!([{"path":project,"name":"Project 漢"}]).to_string();
    let drafts = serde_json::json!([
        {"project":standalone,"message":"Standalone\n漢🙂","title":"Own title","cwd":missing,"order":90},
        {"project":project,"message":"Incomplete setup stays incomplete","order":1}
    ]).to_string();
    std::fs::write(state.join("projects.json"), &projects).unwrap();
    std::fs::write(state.join("drafts.json"), &drafts).unwrap();
    let launch =
        isolated_pi_environment(&fixture, fixture.root().join("absent-bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(read_project_state(cx, &window), (1, None));
    assert!(vctx.debug_bounds("chat-composer").is_none());
    assert_eq!(
        std::fs::read_to_string(state.join("projects.json")).unwrap(),
        projects
    );
    assert_eq!(
        std::fs::read_to_string(state.join("drafts.json")).unwrap(),
        drafts
    );
    assert!(!missing.exists() && !standalone.exists());
    spi030_click(cx, &mut vctx, "unsent-chat-0");
    assert_composer_text_and_caret(
        cx,
        &mut vctx,
        &window,
        "Standalone\n漢🙂",
        "Standalone\n漢🙂".encode_utf16().count(),
    );
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == &format!("Effective working path: {}", missing.display()))
    );
    assert!(!missing.exists() && !standalone.exists());
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state.join("drafts.json")).unwrap()).unwrap();
    // Selection may notify, but an identical snapshot is not a migration trigger.
    assert!(saved.is_array());
    vctx.simulate_input(" appended");
    settle_for_a11y(cx, &mut vctx);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state.join("drafts.json")).unwrap()).unwrap();
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["records"][0]["project"], standalone.to_str().unwrap());
    assert_eq!(saved["records"][0]["cwd"], missing.to_str().unwrap());
    assert_eq!(saved["records"][0]["title"], "Own title");
    assert_eq!(saved["records"][1]["project"], project.to_str().unwrap());
    assert_eq!(saved["records"][1]["cwd"], serde_json::Value::Null);
    assert!(saved["records"][0].get("order").is_none());
    assert!(!missing.exists() && !standalone.exists());
    spi030_click(cx, &mut vctx, "unsent-chat-1");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Working folder setup did not finish"))
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn persisted_chats_protected_projects_keep_original_and_require_restart_after_repair(
    cx: &mut TestAppContext,
) {
    for case in ["future", "corrupt", "unreadable", "extension"] {
        let fixture = DisposableFixture::create();
        let state = fixture.root().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let file = state.join("projects.json");
        let original = match case {
            "future" => serde_json::json!({"version":999,"records":[]}).to_string(),
            "extension" => serde_json::json!([{"path":fixture.project_dir(),"name":"Known project","unknown":"keep"}]).to_string(),
            _ => "[broken".to_owned(),
        };
        if case == "unreadable" {
            std::fs::create_dir(&file).unwrap();
        } else {
            std::fs::write(&file, &original).unwrap();
        }
        let task = cx.update(|cx| app::open_main_window_with_state_dir(&state, cx));
        let window = task.await.unwrap();
        let mut vctx = VisualTestContext::from_window(*window, cx);
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("Project storage warning:"))
        );
        assert!(!texts.iter().any(|t| t == "No projects yet"));
        let added = fixture.root().join("added");
        std::fs::create_dir(&added).unwrap();
        window
            .update(cx, |root, _, cx| root.add_project(cx))
            .unwrap();
        cx.simulate_path_prompt_response(|_| Some(vec![added]));
        settle_for_a11y(cx, &mut vctx);
        if case == "unreadable" {
            assert!(file.is_dir());
        } else {
            assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        }
        // Repair cannot make this session's incomplete snapshot safe. A
        // subsequent ordinary save must still leave the repaired bytes alone.
        if case == "unreadable" {
            std::fs::remove_dir(&file).unwrap();
        }
        let repaired =
            serde_json::json!([{"path":"/retained-after-repair","name":"Retained"}]).to_string();
        std::fs::write(&file, &repaired).unwrap();
        let another = fixture.root().join("another");
        std::fs::create_dir(&another).unwrap();
        window
            .update(cx, |root, _, cx| root.add_project(cx))
            .unwrap();
        cx.simulate_path_prompt_response(|_| Some(vec![another]));
        settle_for_a11y(cx, &mut vctx);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), repaired);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

/// The composer's attach control adds files for the next prompt: the plus
/// button sits at the card's bottom-left, an attached-file icon appears in
/// the card's top corner, hovering it lists only the attached file names,
/// clicking pins that list and a press outside dismisses it, each row's
/// close control removes its file, and the dispatched prompt carries the
/// readable content while the transcript bubble only summarizes the paths.
#[gpui::test]
async fn composer_attach_control_lists_attached_names_and_inlines_content(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, &spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let entity = *window;

    // The attach control belongs to the composer card, left of Send.
    let card = vctx.debug_bounds("chat-composer").unwrap();
    let attach = vctx.debug_bounds("attach-files").unwrap();
    let send = vctx.debug_bounds("send-message").unwrap();
    assert!(
        card.contains(&attach.center()),
        "attach sits inside composer"
    );
    assert!(attach.right() < send.left(), "attach sits left of Send");

    // Attach one readable file through the production picker path.
    let source = fixture.root().join("attach-src");
    std::fs::create_dir_all(&source).unwrap();
    let file = source.join("notes.txt");
    std::fs::write(&file, "attachment marker 漢").unwrap();
    vctx.simulate_click(attach.center(), gpui::Modifiers::none());
    cx.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
    settle_for_a11y(cx, &mut vctx);

    // The indicator appears in the card's top corner, above the footer.
    let indicator = vctx
        .debug_bounds("attached-files-indicator")
        .expect("indicator after attach");
    assert!(
        card.contains(&indicator.center()),
        "indicator sits inside composer"
    );
    assert!(
        indicator.bottom() <= attach.top(),
        "indicator sits above the footer controls: {indicator:?}, {attach:?}"
    );
    assert!(
        indicator.left() < card.origin.x + card.size.width / 2.,
        "indicator sits in the left corner: {indicator:?}, {card:?}"
    );

    // Hovering the indicator opens the attached-name list upward above the
    // card, like the settings pickers, and lists names with extensions —
    // never folders.
    vctx.simulate_mouse_move(indicator.center(), None, gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let list = vctx
        .debug_bounds("attached-files-list")
        .expect("hover opens the attached-name list");
    assert!(
        list.bottom() <= indicator.top(),
        "the name list opens upward above its icon: {list:?}, {indicator:?}"
    );
    let texts = read_a11y_texts(cx, entity);
    assert!(
        texts.iter().any(|text| text == "notes.txt"),
        "the list shows the file name: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text.contains("attach-src")),
        "the list must not show folder paths: {texts:?}"
    );

    // Moving the pointer away closes the list again.
    vctx.simulate_mouse_move(attach.center(), None, gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("attached-files-list").is_none(),
        "leaving the icon and list closes the popup"
    );

    // Clicking the indicator pins the list open: it survives moving the
    // pointer away, and any press outside indicator and list dismisses it
    // without detaching the file.
    vctx.simulate_click(indicator.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let away = gpui::point(card.center().x, card.origin.y - gpui::px(96.));
    vctx.simulate_mouse_move(away, None, gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("attached-files-list").is_some(),
        "clicking the indicator pins the list open"
    );
    vctx.simulate_click(away, gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("attached-files-list").is_none(),
        "a press outside the indicator and list dismisses it"
    );
    assert!(
        vctx.debug_bounds("attached-files-indicator").is_some(),
        "dismissing the list keeps the file attached"
    );

    // The dismissing press must not be consumed: pressing another control —
    // the editor — both dismisses the list and still reaches that control,
    // exactly like the settings pickers' outside handler.
    vctx.simulate_click(indicator.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let editor = vctx.debug_bounds("composer-text-area").unwrap();
    vctx.simulate_click(editor.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("attached-files-list").is_none(),
        "a press on the editor dismisses the pinned list"
    );
    vctx.simulate_input("x");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, entity)
            .iter()
            .any(|text| text.contains('x') && text.contains("Keep this retry")),
        "outside dismissal does not consume the click; the editor still receives it"
    );
    // Restore the exact draft for the phases below.
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("Keep this retry draft");
    settle_for_a11y(cx, &mut vctx);
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);

    // The row's close control removes the attachment from the next prompt;
    // with the last file gone the indicator disappears too.
    vctx.simulate_mouse_move(indicator.center(), None, gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let remove = vctx
        .debug_bounds("attached-file-remove-0")
        .expect("the row carries a remove control");
    vctx.simulate_click(remove.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("attached-files-indicator").is_none(),
        "removing the only attached file clears the indicator"
    );

    // Re-attach through the picker so the dispatch phase below still proves
    // inlining with the same file.
    let attach_control = vctx
        .debug_bounds("attach-files")
        .expect("the attach control persists");
    vctx.simulate_click(attach_control.center(), gpui::Modifiers::none());
    cx.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
    settle_for_a11y(cx, &mut vctx);

    // Send dispatches the prompt with the attachment content inlined, while
    // the transcript bubble only carries the path summary.
    let send_control = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send_control.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let inbox: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("inbox.json")).expect("Send delivers the prompt"),
    )
    .unwrap();
    let message = inbox["message"].as_str().unwrap();
    assert!(
        message.starts_with("Keep this retry draft\n\n[Attached files]\n"),
        "the draft precedes the attachment block: {message:?}"
    );
    assert!(
        message.contains(&format!("--- {} ---\n", file.display())),
        "the attachment is delimited by its path header: {message:?}"
    );
    assert!(
        message.ends_with("attachment marker 漢\n"),
        "readable content is inlined under the header: {message:?}"
    );
    let texts = read_a11y_texts(cx, entity);
    assert!(
        texts.iter().any(|text| text.contains("Attached files:")),
        "the transcript bubble summarizes attachments: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.contains(&file.display().to_string())),
        "the summary lists the attached path: {texts:?}"
    );
    assert!(
        vctx.debug_bounds("attached-files-indicator").is_none(),
        "the dispatched turn consumes its attachments"
    );

    // Tab order survives attachments (SPI-014): with a file attached, one
    // Tab from the focused editor reaches Send — not the attach control,
    // which stays a later tab stop — and Space dispatches that keyboard
    // turn with its attachment inlined.
    let editor = vctx.debug_bounds("composer-text-area").unwrap();
    vctx.simulate_click(editor.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("Keyboard tab turn");
    settle_for_a11y(cx, &mut vctx);
    let attach_control = vctx
        .debug_bounds("attach-files")
        .expect("the attach control persists");
    vctx.simulate_click(attach_control.center(), gpui::Modifiers::none());
    cx.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("attached-files-indicator").is_some(),
        "the file is attached before the keyboard turn"
    );
    // Focus the editor itself so the Tab below starts from the composer.
    vctx.simulate_click(editor.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("tab space");
    settle_for_a11y(cx, &mut vctx);
    let second_inbox: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("inbox.json"))
            .expect("the keyboard turn delivers the prompt"),
    )
    .unwrap();
    let second_message = second_inbox["message"].as_str().unwrap();
    assert!(
        second_message.starts_with("Keyboard tab turn\n\n[Attached files]\n"),
        "one Tab from the composer reaches Send while a file is attached: {second_message:?}"
    );
    assert!(
        second_message.contains(&format!("--- {} ---\n", file.display())),
        "the keyboard-initiated turn inlines its attachment: {second_message:?}"
    );
    assert!(
        second_message.ends_with("attachment marker 漢\n"),
        "the keyboard-initiated turn keeps readable content: {second_message:?}"
    );
    assert!(
        vctx.debug_bounds("attached-files-indicator").is_none(),
        "the keyboard turn consumes its attachments"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}
