//! SPI-008 behavior-test runner.
//!
//! Documented entry point for driving the same GPUI actions as users, with
//! disposable app state:
//!
//! ```text
//! cargo test --test behavior
//! ```
//!
//! What it drives
//! --------------
//! - The production window open/close path: `simple_pi_ide::app::
//!   open_main_window` (the same function the `simple-pi-ide` binary calls
//!   at launch) executed under gpui's `TestAppContext`, then the window is
//!   closed through the window-removal path. Assertions read externally
//!   observable results — the user-visible text exposed by the window's
//!   accessibility tree — not private helper calls.
//! - The disposable temp fixture (`tests/support/mod.rs`): created under the
//!   system temp directory, verified to be isolated from personal projects
//!   (`~/Projects`) and real `~/.pi` sessions, and removed on drop. No test
//!   in this runner touches personal projects or real Pi sessions.
//! - The scripted Pi boundary (`ScriptedPi`): controlled success and
//!   failure event scripts rendered as the documented Pi JSONL records, so
//!   event/failure handling can be exercised without a real Pi.
//!
//! Demonstrating the empty-state assertion actually fails
//! ------------------------------------------------------
//! The user-visible assertions in
//! `window_opens_and_closes_through_the_production_path` hard-code the
//! expected empty-state strings ("No projects yet", "No chat selected",
//! "Open a project to start a chat"). If the expected empty state in
//! `src/app.rs` is changed (for example "No chat selected" renamed), the
//! test fails with the observed a11y text. This was demonstrated on the
//! delivery branch by temporarily changing the production string, running
//! this test, observing the failure, and restoring the string; the command
//! outputs are recorded in the SPI-008 delivery evidence.
//!
//! Scripted vs. manual/smoke cases (honest limits)
//! ------------------------------------------------
//! - Scripted (automated, this file): window open/close through the
//!   production path, user-visible empty-state text via the a11y tree,
//!   fixture isolation from personal state, scripted Pi success/failure
//!   event scripts.
//! - Manual/smoke (NOT automated here; no real Pi or macOS session is
//!   driven by this runner): launching the real installed `pi` and its
//!   actual event stream, real macOS window-server/titlebar behavior, and
//!   real screen-reader (VoiceOver) interaction. The a11y assertions here
//!   use gpui's debug a11y tree, which is the same tree a screen reader
//!   consumes, but they are not a substitute for a real assistive-technology
//!   session.

use gpui::{AppContext, TestAppContext, VisualTestContext};
use simple_pi_ide::app;

mod support;

use support::{DisposableFixture, ScriptedPi, observed_record_types, parse_records};

/// Recursively collects every user-visible string (`aria.value` and
/// `aria.label`) from a gpui debug accessibility tree JSON document.
fn collect_a11y_texts(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(aria) = map.get("aria").and_then(|aria| aria.as_object()) {
                for key in ["value", "label"] {
                    if let Some(text) = aria.get(key).and_then(|text| text.as_str()) {
                        out.push(text.to_string());
                    }
                }
            }
            for child in map.values() {
                collect_a11y_texts(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_a11y_texts(item, out);
            }
        }
        _ => {}
    }
}

/// Opens the window through the production path, asserts the user-visible
/// empty state via the accessibility tree, then closes the window.
#[gpui::test]
async fn window_opens_and_closes_through_the_production_path(cx: &mut TestAppContext) {
    // Open through the same function the binary calls at launch.
    let task = cx.update(app::open_main_window);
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
        "Open a project to start a chat",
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

/// SPI-009: the sidebar "Add Project" action invokes the system folder
/// picker for one existing directory, inserts the chosen directory's basename
/// as a sidebar project entry and selects it, inserts nothing when the picker
/// is cancelled, and selects the existing project when the same directory is
/// picked again instead of creating an indistinguishable duplicate.
///
/// The picker is driven by gpui's test-platform path-prompt double
/// ([`gpui::App::prompt_for_paths`] queued by the production action and
/// answered with [`TestAppContext::simulate_path_prompt_response`]). The real
/// macOS `NSOpenPanel` is not driven by this runner; see the honest-limits
/// note at the top of this file. Project state is asserted through the public
/// view API and the user-visible sidebar text through the debug a11y tree —
/// not through private helpers.
#[gpui::test]
async fn add_project_inserts_selects_and_dedupes(cx: &mut TestAppContext) {
    // A non-Git folder: a plain temp directory with no `.git`, created inside
    // the disposable fixture so no personal state is touched.
    let fixture = DisposableFixture::create();
    let project_dir = fixture.root().join("non-git-project");
    std::fs::create_dir_all(&project_dir).expect("create non-git project dir");
    assert!(
        !project_dir.join(".git").exists(),
        "the test folder must be a non-Git directory"
    );
    let project_name = project_dir
        .file_name()
        .expect("directory has a basename")
        .to_string_lossy()
        .into_owned();

    // Open through the production path and activate accessibility (as a
    // screen reader connecting would) so the sidebar is observable.
    let task = cx.update(app::open_main_window);
    let window = task.await.expect("window should open");
    cx.run_until_parked();
    let window_entity = *window;
    let mut vctx = VisualTestContext::from_window(window_entity, cx);
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();

    // Before any pick: the Add Project action and the empty state are
    // visible, and no project entry exists.
    let texts = read_a11y_texts(cx, window_entity);
    assert!(
        texts.iter().any(|text| text == "Add Project"),
        "the Add Project action should be visible before any pick; observed: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "No projects yet"),
        "the empty state should be visible before any pick; observed: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == &project_name),
        "no project entry should exist before any pick; observed: {texts:?}"
    );

    // Pick the non-Git folder through the production action.
    window
        .update(cx, |root, _window, cx| root.add_project(cx))
        .expect("add_project should be callable");
    assert!(
        cx.did_prompt_for_paths(),
        "Add Project should invoke the system folder picker"
    );
    cx.simulate_path_prompt_response(|_options| Some(vec![project_dir.clone()]));
    settle_for_a11y(cx, &mut vctx);

    // Exactly one project, named by the directory's basename, and selected.
    let (count, selected) = read_project_state(cx, &window);
    assert_eq!(count, 1, "one project should exist after one pick");
    assert_eq!(
        selected.as_deref(),
        Some(project_name.as_str()),
        "the picked project should be selected under its directory basename"
    );
    let texts = read_a11y_texts(cx, window_entity);
    assert!(
        texts.iter().any(|text| text == &project_name),
        "the chosen project's basename should be a sidebar entry; observed: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == "No projects yet"),
        "the empty state should be replaced once a project exists; observed: {texts:?}"
    );

    // Cancel: open the picker again and cancel — no new project is inserted
    // and the selection is unchanged.
    window
        .update(cx, |root, _window, cx| root.add_project(cx))
        .expect("add_project should be callable");
    assert!(
        cx.did_prompt_for_paths(),
        "the picker should be invoked again on the second Add Project"
    );
    cx.simulate_path_prompt_response(|_options| None);
    settle_for_a11y(cx, &mut vctx);
    let (count, selected) = read_project_state(cx, &window);
    assert_eq!(count, 1, "cancelling the picker must not insert a project");
    assert_eq!(
        selected.as_deref(),
        Some(project_name.as_str()),
        "cancelling must leave the selection unchanged"
    );

    // Re-pick the same folder: the existing project is selected instead of an
    // indistinguishable duplicate being created.
    window
        .update(cx, |root, _window, cx| root.add_project(cx))
        .expect("add_project should be callable");
    cx.simulate_path_prompt_response(|_options| Some(vec![project_dir.clone()]));
    settle_for_a11y(cx, &mut vctx);
    let (count, selected) = read_project_state(cx, &window);
    assert_eq!(
        count, 1,
        "re-picking the same folder must not create a duplicate"
    );
    assert_eq!(
        selected.as_deref(),
        Some(project_name.as_str()),
        "re-picking the same folder should select the existing project"
    );
}

/// Reads the project count and the selected project's name through the
/// public view API (`RootView::projects` / `RootView::selected_project`).
fn read_project_state(
    cx: &mut TestAppContext,
    window: &gpui::WindowHandle<app::RootView>,
) -> (usize, Option<String>) {
    window
        .update(cx, |root, _window, _cx| {
            (
                root.projects().len(),
                root.selected_project()
                    .map(|project| project.name().to_string()),
            )
        })
        .expect("project state should be readable")
}

/// Drives the executor and refreshes the accessibility tree after a view
/// state change so the next [`read_a11y_texts`] observes the updated sidebar.
fn settle_for_a11y(cx: &mut TestAppContext, vctx: &mut VisualTestContext) {
    cx.run_until_parked();
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();
}

/// Reads the user-visible strings from the window's debug accessibility tree.
fn read_a11y_texts(cx: &mut TestAppContext, window_entity: gpui::AnyWindowHandle) -> Vec<String> {
    let json = cx
        .update_window(window_entity, |_, w, _cx| w.debug_a11y_tree_json())
        .expect("a11y tree readable")
        .expect("a11y tree should be present after activation");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("a11y tree is valid JSON");
    let mut texts = Vec::new();
    collect_a11y_texts(&tree, &mut texts);
    texts
}
