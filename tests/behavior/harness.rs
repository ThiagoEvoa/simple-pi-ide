//! harness capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::collect_a11y_texts;
use crate::support::{DisposableFixture, ScriptedPi, observed_record_types, parse_records};
use gpui::{AppContext, TestAppContext, VisualTestContext};
use simple_pi_ide::app;

/// Opens the window through the production open path with a disposable
/// state directory (SPI-010), asserts the user-visible empty state via the
/// accessibility tree, then closes the window.
#[gpui::test]
async fn window_opens_and_closes_through_the_production_path(cx: &mut TestAppContext) {
    // Open through the same open path the binary's launch delegates to
    // (SPI-010), with a disposable state directory so this runner never
    // reads or writes the real app-local state.
    let fixture = DisposableFixture::create();
    let state_dir = fixture.root().join("state");
    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
    let window = task.await.expect("window should open");
    cx.run_until_parked();

    let window_entity = (*window).into();
    assert_eq!(
        cx.windows().len(),
        1,
        "exactly one window should exist after the production open path"
    );

    // Note: `Window::window_title()` returns "" under gpui's TestAppContext
    // because the test platform window does not implement the macOS-specific
    // `get_title` (it defaults to an empty string; observed on this branch).
    // The title is instead observable as the window's aria label in the
    // accessibility tree, asserted below via app::WINDOW_TITLE.

    // Activate accessibility (as a screen reader connecting would) so the
    // a11y tree is populated, then read the user-visible text.
    let mut vctx = VisualTestContext::from_window(window_entity, cx);
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();
    let json = cx
        .update_window(window_entity, |_, w, _cx| w.debug_a11y_tree_json())
        .expect("a11y tree readable")
        .expect("a11y tree should be present after activation");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("a11y tree is valid JSON");
    let mut texts = Vec::new();
    collect_a11y_texts(&tree, &mut texts);

    // User-visible empty-state assertions. These fail if the expected empty
    // state in src/app.rs is changed (demonstrated in delivery evidence).
    for expected in [
        app::WINDOW_TITLE,
        "Projects",
        "No projects yet",
        "No chat selected",
        "Choose Chat or a project to start a chat",
    ] {
        assert!(
            texts.iter().any(|text| text == expected),
            "expected user-visible text {expected:?} in a11y tree; observed: {texts:?}"
        );
    }

    // Close through the window-removal path and confirm it is gone.
    cx.update_window(window_entity, |_, w, _cx| w.remove_window())
        .expect("window close callable");
    cx.run_until_parked();
    assert_eq!(
        cx.windows().len(),
        0,
        "no windows should remain after the close path"
    );
}

/// The disposable fixture is created under the system temp directory, is
/// isolated from personal projects and real Pi sessions, and is removed on
/// drop. No personal state is read or written by this runner.
#[test]
fn fixture_is_disposable_and_isolated_from_personal_state() {
    let fixture = DisposableFixture::create();
    assert!(
        fixture.is_isolated_from_personal_state(),
        "fixture root {:?} must be inside the system temp directory and outside ~/Projects and ~/.pi",
        fixture.root()
    );
    assert!(
        fixture.project_dir().is_dir(),
        "disposable project folder should exist"
    );
    let root = fixture.root().to_path_buf();
    drop(fixture);
    assert!(
        !root.exists(),
        "fixture root {:?} should be removed on drop",
        root
    );
}

/// The scripted Pi boundary delivers a controlled successful event script:
/// the documented record types arrive in order and the streamed text is
/// observable, without a real Pi.
#[test]
fn scripted_pi_boundary_delivers_controlled_events() {
    let pi = ScriptedPi::successful_run("SPI-008 scripted reply");
    let records = parse_records(&pi.jsonl_lines());
    let types = observed_record_types(&records);
    assert_eq!(
        types,
        vec![
            "session",
            "agent_start",
            "turn_start",
            "message_update",
            "message_end",
            "agent_end",
            "agent_settled",
            "response",
        ],
        "scripted success run should deliver the documented record types in order"
    );

    // The streamed delta is observable to a consumer, as with a real run.
    let streamed: String = records
        .iter()
        .filter(|record| record.get("type").and_then(|t| t.as_str()) == Some("message_update"))
        .filter_map(|record| {
            record
                .get("assistantMessageEvent")
                .and_then(|update| update.get("delta"))
                .and_then(|delta| delta.as_str())
        })
        .collect();
    assert_eq!(streamed, "SPI-008 scripted reply");
}

/// The scripted Pi boundary surfaces a controlled failure: the appended
/// `extension_error` and failed `prompt` response are observable to a
/// consumer, without a real Pi.
#[test]
fn scripted_pi_boundary_surfaces_controlled_failure() {
    let pi = ScriptedPi::successful_run("SPI-008 scripted reply")
        .with_controlled_failure("SPI-008 scripted failure");
    let records = parse_records(&pi.jsonl_lines());
    let types = observed_record_types(&records);
    assert_eq!(
        types.last().expect("script should not be empty"),
        "response",
        "the failed response should be the final observed record"
    );
    assert!(
        types.contains(&"extension_error".to_string()),
        "controlled failure should surface an extension_error record; observed: {types:?}"
    );

    let failure = records
        .iter()
        .find(|record| {
            record.get("type").and_then(|t| t.as_str()) == Some("response")
                && record.get("success") == Some(&serde_json::Value::Bool(false))
        })
        .expect("failed prompt response should be observable");
    assert_eq!(
        failure.get("error").and_then(|error| error.as_str()),
        Some("SPI-008 scripted failure")
    );
}

/// A standalone scripted failed run surfaces the failure records too.
#[test]
fn scripted_pi_boundary_failed_run_surfaces_failure() {
    let pi = ScriptedPi::failed_run("SPI-008 standalone failure");
    let records = parse_records(&pi.jsonl_lines());
    let types = observed_record_types(&records);
    assert_eq!(
        types,
        vec!["session", "agent_start", "extension_error", "response"]
    );
    let failure = records
        .iter()
        .find(|record| {
            record.get("type").and_then(|t| t.as_str()) == Some("response")
                && record.get("success") == Some(&serde_json::Value::Bool(false))
        })
        .expect("failed prompt response should be observable");
    assert_eq!(
        failure.get("error").and_then(|error| error.as_str()),
        Some("SPI-008 standalone failure")
    );
}
