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
//! - The production window open/close path: the binary launches through
//!   `simple_pi_ide::app::open_main_window`, which delegates to
//!   `open_main_window_with_state_dir` (SPI-010); this runner drives that
//!   open path with a disposable state directory under gpui's
//!   `TestAppContext`, then the window is closed through the window-removal
//!   path. Assertions read externally observable results — the user-visible
//!   text exposed by the window's accessibility tree — not private helper
//!   calls.
//! - The disposable temp fixture (`tests/support/mod.rs`): created under the
//!   system temp directory, verified to be isolated from personal projects
//!   (`~/Projects`) and real `~/.pi` sessions, and removed on drop. No test
//!   in this runner touches personal projects or real Pi sessions.
//! - The scripted Pi boundary (`ScriptedPi`): controlled success and
//!   failure event scripts rendered as the documented Pi JSONL records, so
//!   event/failure handling can be exercised without a real Pi.
//! - The SPI-010 restart scenarios: the project list is stored in a
//!   disposable state directory and restored on relaunch with nothing
//!   selected, a fresh state directory starts with no projects, and a
//!   partially malformed state file restores only its well-formed entries. Every
//!   window in this runner is opened through
//!   `open_main_window_with_state_dir` with a directory inside the
//!   disposable fixture, so no test reads or writes the real app-local
//!   state.
//!
//! Demonstrating the empty-state assertion actually fails
//! ------------------------------------------------------
//! The user-visible assertions in
//! `window_opens_and_closes_through_the_production_path` hard-code the
//! expected empty-state strings ("No projects yet", "No chat selected",
//! "Choose Chat or a project to start a chat"). If the expected empty state in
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
//! - Opt-in actual Pi: `spi014_actual_pi_without_credentials_respects_trust_and_retains_draft`
//!   (run with `--ignored`) drives Send using the installed Pi and a fully
//!   disposable environment, empty auth, and trust canary. It makes no model
//!   request and does not verify remote credentials.
//! - Native macOS window-server/titlebar behavior and real screen-reader
//!   (VoiceOver) interaction remain separate smoke/manual checks. The a11y assertions here
//!   use gpui's debug a11y tree, which is the same tree a screen reader
//!   consumes, but they are not a substitute for a real assistive-technology
//!   session.
//! - The SPI-010 restart test closes the window and relaunches within one
//!   test process. State crosses the restart because it is written to disk
//!   on every insert, not on quit; a full process kill/relaunch of the
//!   shipped binary is not exercised by these tests.

use gpui::{AppContext, EntityInputHandler, TestAppContext, VisualTestContext};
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

    // Open through the production open path with a disposable state
    // directory (SPI-010), and activate accessibility (as a screen reader
    // connecting would) so the sidebar is observable.
    let state_dir = fixture.root().join("state");
    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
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

/// SPI-011: removing a project changes only saved app metadata. A real Git
/// worktree and sentinel survive removal and relaunch; re-adding the same
/// folder restores its sidebar entry. The action is invoked through the same
/// RootView action used by the per-entry sidebar control.
#[gpui::test]
async fn removing_project_preserves_files_and_worktree_across_restart_and_allows_readd(
    cx: &mut TestAppContext,
) {
    use std::process::Command;

    let fixture = DisposableFixture::create();
    let project_dir = fixture.root().join("project-with-worktree");
    let worktree_dir = fixture.root().join("existing-worktree");
    std::fs::create_dir_all(&project_dir).expect("create fixture project");
    std::fs::write(project_dir.join("sentinel.txt"), "must survive removal")
        .expect("write project sentinel");
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(&project_dir)
            .output()
            .expect("run git for disposable fixture");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "SPI-011 test"]);
    git(&["config", "user.email", "spi011@example.invalid"]);
    git(&["add", "sentinel.txt"]);
    git(&["commit", "-qm", "fixture commit"]);
    let output = Command::new("git")
        .args([
            "worktree",
            "add",
            "-qb",
            "spi011-existing",
            worktree_dir.to_str().unwrap(),
        ])
        .current_dir(&project_dir)
        .output()
        .expect("create actual git worktree");
    assert!(
        output.status.success(),
        "git worktree add failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::write(
        worktree_dir.join("worktree-sentinel.txt"),
        "worktree survives",
    )
    .expect("write worktree sentinel");

    let project_name = "project-with-worktree";
    let state_dir = fixture.root().join("state");
    install_spi030_sdk(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state_dir, launch, cx));
    let window = task.await.expect("window should open");
    cx.run_until_parked();
    let window_entity = *window;
    let mut vctx = VisualTestContext::from_window(window_entity, cx);
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();

    window
        .update(cx, |root, _window, cx| root.add_project(cx))
        .expect("add action should be callable");
    cx.simulate_path_prompt_response(|_| Some(vec![project_dir.clone()]));
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, window_entity);
    assert!(texts.iter().any(|text| text == project_name));
    assert!(texts.iter().any(|text| text == "Remove Project"));

    // Click the rendered Remove Project control at its actual layout bounds.
    // This exercises GPUI hit-testing and the production on_click wiring,
    // rather than calling a view helper directly.
    let remove_bounds = vctx
        .debug_bounds("remove-project-control")
        .expect("rendered Remove Project control should have debug bounds");
    let click_position = gpui::point(
        remove_bounds.origin.x + remove_bounds.size.width / 2.,
        remove_bounds.origin.y + remove_bounds.size.height / 2.,
    );
    vctx.simulate_click(click_position, gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(
        !read_a11y_texts(cx, window_entity)
            .iter()
            .any(|text| text == project_name),
        "removed project must disappear from the sidebar"
    );
    assert_eq!(read_project_state(cx, &window).0, 0);
    let saved: serde_json::Value = serde_json::from_slice(
        &std::fs::read(state_dir.join("projects.json")).expect("updated state should exist"),
    )
    .expect("updated project state is valid JSON");
    assert_eq!(
        saved["records"].as_array().unwrap().len(),
        0,
        "metadata is removed from saved state"
    );
    assert_eq!(
        std::fs::read_to_string(project_dir.join("sentinel.txt")).unwrap(),
        "must survive removal",
        "project contents must not be deleted"
    );
    assert!(worktree_dir.is_dir(), "the actual git worktree must remain");
    assert_eq!(
        std::fs::read_to_string(worktree_dir.join("worktree-sentinel.txt")).unwrap(),
        "worktree survives"
    );
    let output = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(&project_dir)
        .output()
        .expect("inspect surviving worktree");
    assert!(output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(worktree_dir.to_str().unwrap()),
        "git must still register the worktree"
    );

    cx.update_window(window_entity, |_, w, _| w.remove_window())
        .expect("close first window");
    cx.run_until_parked();
    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
    let relaunched = task.await.expect("window should relaunch");
    cx.run_until_parked();
    let relaunched_entity = *relaunched;
    let mut vctx2 = VisualTestContext::from_window(relaunched_entity, cx);
    vctx2.simulate_accessibility_activation();
    cx.run_until_parked();
    let relaunched_texts = read_a11y_texts(cx, relaunched_entity);
    assert!(
        relaunched_texts
            .iter()
            .any(|text| text == "No projects yet")
    );
    assert!(!relaunched_texts.iter().any(|text| text == project_name));
    assert_eq!(read_project_state(cx, &relaunched).0, 0);
    assert!(
        project_dir.is_dir(),
        "project directory must survive relaunch"
    );
    assert!(worktree_dir.is_dir(), "worktree must survive relaunch");

    // Re-add through the same Add Project picker path and verify the user-
    // visible entry returns while filesystem/worktree data remain untouched.
    relaunched
        .update(cx, |root, _window, cx| root.add_project(cx))
        .expect("re-add action should be callable");
    cx.simulate_path_prompt_response(|_| Some(vec![project_dir.clone()]));
    settle_for_a11y(cx, &mut vctx2);
    assert!(
        read_a11y_texts(cx, relaunched_entity)
            .iter()
            .any(|text| text == project_name),
        "re-adding the folder should restore the sidebar entry"
    );
    assert_eq!(read_project_state(cx, &relaunched).0, 1);
    assert!(worktree_dir.is_dir());
    assert!(project_dir.join("sentinel.txt").is_file());
}

/// SPI-010: the project list survives closing and relaunching the window,
/// and the restored window selects nothing.
///
/// Two folders are added through the same production `add_project` action
/// the sidebar button invokes; the window is then closed through the
/// window-removal path (the binary quits when the last window closes) and a
/// second window is opened through the same open path with the same state
/// directory. The restored sidebar shows both entries, the workspace still
/// shows "No chat selected", and the public API confirms nothing is
/// selected. The persisted state file in the disposable state directory is
/// read back as an externally observable artifact of "store the project
/// directory and display metadata in app-local state".
#[gpui::test]
async fn project_list_persists_across_restart_without_selecting_a_chat(cx: &mut TestAppContext) {
    // Two distinct non-Git folders and a disposable state directory, so the
    // test never touches the real app state.
    let fixture = DisposableFixture::create();
    let first = fixture.root().join("first-project");
    let second = fixture.root().join("second-project");
    std::fs::create_dir_all(&first).expect("create first fixture project dir");
    std::fs::create_dir_all(&second).expect("create second fixture project dir");
    let state_dir = fixture.root().join("state");

    // First run: add both folders through the production action.
    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
    let window = task.await.expect("window should open");
    cx.run_until_parked();
    let window_entity = *window;
    let mut vctx = VisualTestContext::from_window(window_entity, cx);
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();

    for dir in [&first, &second] {
        window
            .update(cx, |root, _window, cx| root.add_project(cx))
            .expect("add_project should be callable");
        cx.simulate_path_prompt_response(|_options| Some(vec![dir.clone()]));
        cx.run_until_parked();
    }
    settle_for_a11y(cx, &mut vctx);

    let (count, _) = read_project_state(cx, &window);
    assert_eq!(
        count, 2,
        "both projects should be in the list before restart"
    );

    // The persisted state file is an observable artifact: it stores each
    // chosen directory (canonicalized, in sidebar order) and its display
    // name.
    let state_file = state_dir.join("projects.json");
    assert!(
        state_file.is_file(),
        "the persisted state file should exist in the state directory"
    );
    let persisted: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&state_file).expect("state file should be readable"),
    )
    .expect("state file should be valid JSON");
    assert_eq!(persisted["version"], 1, "ordinary saves use schema v1");
    let entries = persisted["records"]
        .as_array()
        .expect("state file should hold versioned records");
    let persisted_paths: Vec<String> = entries
        .iter()
        .map(|entry| {
            entry["path"]
                .as_str()
                .expect("entry path is a string")
                .to_string()
        })
        .collect();
    let persisted_names: Vec<String> = entries
        .iter()
        .map(|entry| {
            entry["name"]
                .as_str()
                .expect("entry name is a string")
                .to_string()
        })
        .collect();
    assert_eq!(
        persisted_paths,
        vec![
            std::fs::canonicalize(&first)
                .expect("first fixture dir canonicalizes")
                .display()
                .to_string(),
            std::fs::canonicalize(&second)
                .expect("second fixture dir canonicalizes")
                .display()
                .to_string(),
        ],
        "the state file should store the chosen directories in sidebar order"
    );
    assert_eq!(
        persisted_names,
        vec!["first-project".to_string(), "second-project".to_string()],
        "the state file should store each project's display name"
    );

    // Close the window (the quit path of the binary) and relaunch through
    // the same open path with the same state directory.
    cx.update_window(window_entity, |_, w, _cx| w.remove_window())
        .expect("window close callable");
    cx.run_until_parked();
    assert_eq!(
        cx.windows().len(),
        0,
        "the window should be closed before relaunch"
    );

    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
    let window2 = task.await.expect("window should reopen");
    cx.run_until_parked();
    let window_entity2 = *window2;
    let mut vctx2 = VisualTestContext::from_window(window_entity2, cx);
    vctx2.simulate_accessibility_activation();
    cx.run_until_parked();

    let texts = read_a11y_texts(cx, window_entity2);
    for expected in [
        "first-project",
        "second-project",
        "No chat selected",
        "Choose Chat or a project to start a chat",
    ] {
        assert!(
            texts.iter().any(|text| text == expected),
            "the restored UI should contain {expected:?}; observed: {texts:?}"
        );
    }
    assert!(
        !texts.iter().any(|text| text == "No projects yet"),
        "the restored list should not show the empty state; observed: {texts:?}"
    );
    let (count, selected) = read_project_state(cx, &window2);
    assert_eq!(count, 2, "both persisted projects should be restored");
    assert_eq!(
        selected, None,
        "relaunching must not select a project or reopen a chat"
    );
}

/// SPI-010: a fresh test state directory starts with no projects.
///
/// Launching with a state directory that has never stored a project shows
/// the empty state and selects nothing; the launch itself writes no state.
#[gpui::test]
async fn fresh_state_dir_starts_with_no_projects(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let state_dir = fixture.root().join("state");
    assert!(
        !state_dir.exists(),
        "the fresh state directory should not exist yet"
    );

    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
    let window = task.await.expect("window should open");
    cx.run_until_parked();
    let window_entity = *window;
    let mut vctx = VisualTestContext::from_window(window_entity, cx);
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();

    let texts = read_a11y_texts(cx, window_entity);
    assert!(
        texts.iter().any(|text| text == "No projects yet"),
        "a fresh state directory should show the empty project state; observed: {texts:?}"
    );
    let (count, selected) = read_project_state(cx, &window);
    assert_eq!(count, 0, "a fresh state directory should have no projects");
    assert_eq!(selected, None, "nothing should be selected at launch");
    assert!(
        !state_dir.join("projects.json").exists(),
        "launching with no projects should not write a state file"
    );
}

/// SPI-010 (review correction R1-F3): a state file that holds a mix of
/// well-formed and malformed entries is handled observably: the window
/// still launches, the well-formed entry is restored and shown, the
/// malformed entries are dropped, and nothing is selected. Each dropped
/// entry is reported on stderr; capturing that report is not exercised by
/// this runner (honest limit), but the restore behavior itself is asserted
/// here through the accessibility tree and the public API.
#[gpui::test]
async fn partially_malformed_state_file_restores_only_valid_entries(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let valid = fixture.root().join("valid-project");
    std::fs::create_dir_all(&valid).expect("create fixture project dir");
    let state_dir = fixture.root().join("state");
    std::fs::create_dir_all(&state_dir).expect("create state dir");

    // One well-formed entry plus two malformed ones (a non-string `path`
    // and a missing `name`), written directly as the externally observable
    // state artifact.
    let state_file = state_dir.join("projects.json");
    std::fs::write(
        &state_file,
        serde_json::json!([
            { "path": valid.display().to_string(), "name": "valid-project" },
            { "path": 42, "name": "non-string-path" },
            { "name": "missing-path" },
        ])
        .to_string(),
    )
    .expect("write the seeded state file");

    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
    let window = task.await.expect("window should open");
    cx.run_until_parked();
    let window_entity = *window;
    let mut vctx = VisualTestContext::from_window(window_entity, cx);
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();

    let texts = read_a11y_texts(cx, window_entity);
    assert!(
        texts.iter().any(|text| text == "valid-project"),
        "the well-formed entry should be restored; observed: {texts:?}"
    );
    for malformed in ["non-string-path", "missing-path"] {
        assert!(
            !texts.iter().any(|text| text == malformed),
            "the malformed entry {malformed:?} must not appear as a sidebar entry; observed: {texts:?}"
        );
    }
    let (count, selected) = read_project_state(cx, &window);
    assert_eq!(
        count, 1,
        "only the well-formed entry should be restored from a partially malformed file"
    );
    assert_eq!(
        selected, None,
        "restoring a partially malformed list must not select a project"
    );
}

/// SPI-012 acceptance: add a real disposable directory through the production
/// folder-picker action, close the window, move the directory, and relaunch
/// from the persisted state. The original saved path and a visible
/// unavailable state remain; selecting that entry does not select an active
/// project or expose any chat/send UI.
#[gpui::test]
async fn moved_project_remains_visible_but_unavailable_after_restart(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let original = fixture.root().join("projects").join("disposable-project");
    let moved = fixture.root().join("projects").join("moved-project");
    let state_dir = fixture.root().join("state");
    assert!(original.is_dir());

    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
    let first = task.await.expect("first production window should open");
    cx.run_until_parked();
    first
        .update(cx, |root, _window, cx| root.add_project(cx))
        .expect("Add Project action should be callable");
    assert!(
        cx.did_prompt_for_paths(),
        "adding should use the folder picker"
    );
    cx.simulate_path_prompt_response(|_| Some(vec![original.clone()]));
    cx.run_until_parked();

    let saved: serde_json::Value = serde_json::from_slice(
        &std::fs::read(state_dir.join("projects.json")).expect("project state should persist"),
    )
    .expect("persisted project state should be valid JSON");
    let saved_path = std::fs::canonicalize(&original)
        .expect("original folder should canonicalize")
        .display()
        .to_string();
    assert_eq!(saved["records"][0]["path"], saved_path);

    let first_entity = *first;
    cx.update_window(first_entity, |_, window, _| window.remove_window())
        .expect("first window should close");
    cx.run_until_parked();
    std::fs::rename(&original, &moved).expect("move the fixture while the app is closed");
    assert!(!original.exists());
    assert!(moved.is_dir());

    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state_dir, cx));
    let relaunched = task.await.expect("window should reopen from saved state");
    cx.run_until_parked();
    let entity = *relaunched;
    let mut vctx = VisualTestContext::from_window(entity, cx);
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();

    let before_select = read_a11y_texts(cx, entity);
    for expected in ["disposable-project", &saved_path, "Project unavailable"] {
        assert!(
            before_select.iter().any(|text| text == expected),
            "restored missing entry should expose {expected:?}; observed {before_select:?}"
        );
    }
    assert!(before_select.iter().any(|text| text == "No chat selected"));
    assert!(
        !before_select
            .iter()
            .any(|text| text == "Send" || text == "Prompt")
    );

    // Select the actual rendered row via GPUI hit-testing and its production
    // click handler. A missing project stays unavailable and cannot become
    // the selected project/context.
    let row = vctx
        .debug_bounds("project-entry-0")
        .expect("unavailable project row should render");
    vctx.simulate_click(
        gpui::point(
            row.origin.x + gpui::px(30.0),
            row.origin.y + row.size.height / 2.0,
        ),
        gpui::Modifiers::none(),
    );
    settle_for_a11y(cx, &mut vctx);
    let after_select = read_a11y_texts(cx, entity);
    assert!(after_select.iter().any(|text| text == &saved_path));
    assert!(
        after_select
            .iter()
            .any(|text| text == "Project unavailable")
    );
    assert!(after_select.iter().any(|text| text == "No chat selected"));
    assert_eq!(read_project_state(cx, &relaunched), (1, None));

    // The moved directory is not substituted into persisted metadata, and
    // the UI action path has no Pi prompt/send control to invoke.
    let persisted_after: serde_json::Value = serde_json::from_slice(
        &std::fs::read(state_dir.join("projects.json")).expect("saved state remains readable"),
    )
    .expect("saved state remains valid JSON");
    assert_eq!(persisted_after["records"][0]["path"], saved_path);
    assert!(
        !after_select
            .iter()
            .any(|text| text == "Send" || text == "Prompt")
    );
    assert!(moved.is_dir());
}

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

/// SE-6: removing an unrelated entry is not switching the active project.
/// Exercise both removal orders so the selected-index adjustment is covered.
#[gpui::test]
async fn removing_other_project_preserves_active_composer_and_selection(cx: &mut TestAppContext) {
    for other_first in [false, true] {
        let fixture = DisposableFixture::create();
        let a = fixture.root().join("project-a");
        let b = fixture.root().join("project-b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let state = fixture.root().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let paths = if other_first { [&b, &a] } else { [&a, &b] };
        std::fs::write(
            state.join("projects.json"),
            serde_json::to_string(&paths.map(
                |p| serde_json::json!({"path":p,"name":p.file_name().unwrap().to_str().unwrap()}),
            ))
            .unwrap(),
        )
        .unwrap();
        let task = cx.update(|cx| app::open_main_window_with_state_dir(&state, cx));
        let window = task.await.unwrap();
        let mut vctx = VisualTestContext::from_window(*window, cx);
        settle_for_a11y(cx, &mut vctx);
        let row = vctx
            .debug_bounds(if other_first {
                "project-entry-1"
            } else {
                "project-entry-0"
            })
            .unwrap();
        vctx.simulate_click(row.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let action = vctx
            .debug_bounds(if other_first {
                "new-chat-project-1"
            } else {
                "new-chat-project-0"
            })
            .unwrap();
        vctx.simulate_click(action.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        vctx.simulate_click(composer.center(), gpui::Modifiers::none());
        cx.simulate_input(*window, "A independent");
        window
            .update(cx, |root, window, cx| {
                root.set_selected_text_range(1..4, window, cx);
                if other_first {
                    root.replace_and_mark_text_in_range(None, "🙂é", Some(0..2), window, cx);
                }
            })
            .unwrap();
        // Public removal action used by the per-project control. Canonical
        // stored path avoids a no-op removal on macOS /var -> /private/var.
        window
            .update(cx, |root, _, cx| {
                let path = root
                    .projects()
                    .iter()
                    .find(|p| p.name().as_ref() == "project-b")
                    .unwrap()
                    .path()
                    .to_path_buf();
                root.remove_project(&path, cx);
                assert_eq!(root.projects().len(), 1);
                assert_eq!(
                    root.selected_project().unwrap().name().as_ref(),
                    "project-a"
                );
            })
            .unwrap();
        settle_for_a11y(cx, &mut vctx);
        assert!(read_a11y_texts(cx, *window).iter().any(|t| t
            == if other_first {
                "A🙂édependent"
            } else {
                "A independent"
            }));
        window
            .update(cx, |root, window, cx| {
                assert_eq!(
                    root.selected_text_range(false, window, cx).unwrap().range,
                    if other_first { 1..3 } else { 1..4 }
                );
                assert_eq!(
                    root.marked_text_range(window, cx),
                    other_first.then_some(1..4)
                );
            })
            .unwrap();
        cx.simulate_input(*window, "X");
        assert_composer_text_and_caret(cx, &mut vctx, &window, "AXdependent", 2);
        // Removing the owner, unlike removing B, ends the active context.
        window
            .update(cx, |root, _, cx| {
                let path = root.selected_project().unwrap().path().to_path_buf();
                root.remove_project(&path, cx);
            })
            .unwrap();
        settle_for_a11y(cx, &mut vctx);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "No chat selected")
        );
        window
            .update(cx, |root, window, cx| {
                assert!(root.selected_text_range(false, window, cx).is_none());
                assert!(root.marked_text_range(window, cx).is_none());
            })
            .unwrap();
    }
}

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

/// The per-row plus control opens a fresh chat (session) in its own row's
/// project even when a different project is selected, and unavailable
/// projects do not show the control.
#[gpui::test]
async fn row_plus_opens_a_fresh_chat_in_its_own_project(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let a = fixture.root().join("project-a");
    let b = fixture.root().join("project-b");
    let c = fixture.root().join("project-c");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::create_dir_all(&c).unwrap();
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
            {"path": c, "name": "project-c"},
        ])
        .to_string(),
    )
    .unwrap();
    let task = cx.update(|cx| app::open_main_window_with_state_dir(&state, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);

    // Select the second project so the first row's plus must target its
    // own project rather than the currently selected one.
    click_sidebar_item(cx, &mut vctx, "project-entry-1");
    settle_for_a11y(cx, &mut vctx);

    // Available rows expose the plus action with a project-specific
    // accessible name beside their bin icon.
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|text| text == "New Chat in project-a"),
        "available project rows must expose the plus action: {texts:?}"
    );

    // Click the first row's plus: a fresh chat opens in project-a and is
    // selected even though project-b was the selected project.
    let plus = vctx
        .debug_bounds("new-chat-project-0")
        .expect("plus control should be rendered");
    vctx.simulate_click(plus.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("unsent-chat-0").is_some(),
        "the plus must open a fresh chat row"
    );
    assert_eq!(
        read_project_state(cx, &window).1.as_deref(),
        Some("project-a"),
        "the plus must select its own row's project"
    );
    assert!(
        vctx.debug_bounds("chat-composer").is_some(),
        "the fresh chat must display with its composer"
    );

    // An unavailable project never shows the plus action.
    std::fs::remove_dir_all(&c).unwrap();
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        !texts.iter().any(|text| text == "New Chat in project-c"),
        "unavailable projects must not expose the plus action"
    );
}

/// Scroll only the real sidebar list until the actual target fits inside
/// its viewport. Never click an offscreen debug bound over a fixed action.
fn click_sidebar_item(
    cx: &mut TestAppContext,
    vctx: &mut VisualTestContext,
    selector: &'static str,
) {
    for _ in 0..20 {
        settle_for_a11y(cx, vctx);
        let row = vctx.debug_bounds(selector).expect("sidebar row exists");
        let list = vctx.debug_bounds("project-list").unwrap();
        if row.top() >= list.top() && row.bottom() <= list.bottom() {
            vctx.simulate_click(row.center(), gpui::Modifiers::none());
            return;
        }
        let delta = if row.top() < list.top() {
            100.0
        } else {
            -100.0
        };
        vctx.simulate_event(gpui::ScrollEvent {
            position: list.center(),
            source: gpui::ScrollSource::Pointer,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(delta))),
            touch_phase: gpui::TouchPhase::Moved,
            modifiers: gpui::Modifiers::none(),
        });
    }
    panic!("sidebar item {selector} never became reachable");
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

async fn open_fixture_composer(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
) -> (gpui::WindowHandle<app::RootView>, VisualTestContext) {
    let task =
        cx.update(|cx| app::open_main_window_with_state_dir(&fixture.root().join("state"), cx));
    let window = task.await.expect("production window opens");
    let mut vctx = VisualTestContext::from_window(*window, cx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle_for_a11y(cx, &mut vctx);
    let action = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(action.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    (window, vctx)
}

fn assert_composer_text_and_caret(
    cx: &mut TestAppContext,
    vctx: &mut VisualTestContext,
    window: &gpui::WindowHandle<app::RootView>,
    expected: &str,
    cursor: usize,
) {
    settle_for_a11y(cx, vctx);
    let visible = read_a11y_texts(cx, **window);
    let displayed = if expected.is_empty() {
        "Write a message…"
    } else {
        expected
    };
    assert!(
        visible.iter().any(|text| text == displayed),
        "expected {displayed:?}, observed {visible:?}"
    );
    window
        .update(cx, |root, window, cx| {
            assert_eq!(
                root.text_for_range(0..usize::MAX, &mut None, window, cx)
                    .as_deref(),
                Some(expected)
            );
            let selection = root.selected_text_range(false, window, cx).unwrap();
            assert_eq!(
                selection.range,
                cursor..cursor,
                "post-edit caret for {expected:?}"
            );
            assert!(!selection.reversed);
        })
        .unwrap();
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

// SPI-014 drives the real Send control and real subprocess adapter. Only the
// external executable is substituted; no owned readiness/view logic is mocked.
fn isolated_pi_environment(
    fixture: &DisposableFixture,
    path: std::ffi::OsString,
) -> app_pi::PiLaunch {
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    if !bin.join("git").exists() {
        std::os::unix::fs::symlink("/usr/bin/git", bin.join("git")).unwrap();
    }
    let home = fixture.root().join("pi-home");
    let agent = fixture.root().join("pi-agent");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&agent).unwrap();
    app_pi::PiLaunch::isolated(vec![
        ("PATH".into(), path),
        ("HOME".into(), home.into_os_string()),
        ("PI_CODING_AGENT_DIR".into(), agent.into_os_string()),
    ])
}

use simple_pi_ide::pi as app_pi;

fn install_readiness_pi(fixture: &DisposableFixture, outcome: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Synthetic secret used only to prove raw stdout/stderr is never presented.
    let script = format!(
        r#"#!/usr/bin/python3
import json, os, sys, time
import os, uuid
session_id = str(uuid.uuid4())
identity = {{'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}}
outcome = {outcome:?}
launch_args = sys.argv[1:]
# SPI-044: every launch additionally loads the bundled internal
# tree-navigation extension. The boundary still pins the exact launch
# contract: at most one trailing --extension argument naming the bundled
# file, and nothing else may change.
if len(launch_args) >= 2 and launch_args[-2] == '--extension':
    if not launch_args[-1].endswith('ide-tree-navigate.js'):
        sys.exit(2)
    launch_args = launch_args[:-2]
if launch_args not in [['--mode', 'rpc'], ['--mode', 'rpc', '--no-session']]:
    sys.exit(2)
if not os.path.isfile('MARKER.txt'):
    sys.exit(3)
if outcome == 'exit':
    sys.stderr.write('synthetic-secret-SPI014\n')
    sys.exit(1)
if outcome == 'timeout':
    with open('SPI014_CHILD_PID', 'w') as f:
        f.write(str(os.getpid()))
    time.sleep(60)
    sys.exit(1)
if outcome == 'malformed':
    print('synthetic-secret-SPI014', flush=True)
    sys.exit(1)
if outcome == 'oversized':
    sys.stdout.write('x' * (2 * 1024 * 1024))
    sys.stdout.flush()
    sys.exit(1)
selected = {{'provider': 'fixture', 'id': 'configured'}}
for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state':
        data = {{}} if outcome == 'no-model' else {{**identity, 'model': selected, 'thinkingLevel': 'off'}}
    elif kind == 'get_available_thinking_levels':
        data = {{'levels': ['off']}}
    elif kind == 'get_available_models':
        data = {{'models': [selected] if outcome == 'ready' else []}}
    else:
        sys.exit(4)
    print(json.dumps({{'id': request['id'], 'type': 'response', 'command': kind,
        'success': outcome != 'rpc-error', 'data': data,
        'error': 'synthetic-secret-SPI014'}}), flush=True)
"#
    );
    let executable = bin.join("pi");
    std::fs::write(&executable, script).unwrap();
    std::fs::set_permissions(executable, std::fs::Permissions::from_mode(0o755)).unwrap();
}

async fn open_readiness_composer(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    launch: app_pi::PiLaunch,
) -> (gpui::WindowHandle<app::RootView>, VisualTestContext) {
    let task =
        cx.update(|cx| app::open_main_window_with_pi(&fixture.root().join("state"), launch, cx));
    let window = task.await.expect("production window opens");
    let mut vctx = VisualTestContext::from_window(*window, cx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle_for_a11y(cx, &mut vctx);
    let action = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(action.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Keep this retry draft");
    settle_for_a11y(cx, &mut vctx);
    (window, vctx)
}

fn click_send_and_assert(
    cx: &mut TestAppContext,
    window: &gpui::WindowHandle<app::RootView>,
    vctx: &mut VisualTestContext,
    expected: &str,
) -> Vec<String> {
    let send = vctx
        .debug_bounds("send-message")
        .expect("production Send control");
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, vctx);
    let visible = read_a11y_texts(cx, **window);
    let status = vctx
        .debug_bounds("pi-readiness")
        .expect("visible readiness guidance");
    assert!(
        status.right() <= gpui::px(960.) && status.bottom() <= gpui::px(640.),
        "guidance must fit the window: {status:?}"
    );
    assert!(
        visible.iter().any(|text| text.starts_with(expected)),
        "expected {expected:?}; visible {visible:?}"
    );
    assert!(
        visible
            .iter()
            .all(|text| !text.contains("synthetic-secret-SPI014")),
        "raw child diagnostics must not be visible"
    );
    assert_composer_text_and_caret(cx, vctx, window, "Keep this retry draft", 21);
    visible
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
        script.push_str(&format!(
            r#"
import socket
with socket.socket() as barrier:
    barrier.settimeout(5)
    barrier.connect(('127.0.0.1', {port}))
    barrier.sendall(b'E')
    assert barrier.recv(1) == b'G'
    barrier.sendall(b'X')
"#,
            port = listener.local_addr().unwrap().port()
        ));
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
        r#"import fs from 'node:fs';
export default function () { fs.writeFileSync('UNTRUSTED_EXTENSION_EXECUTED', 'unsafe'); }
"#,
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

// SPI-015: substitute only the external executable, keep the production RPC
// adapter, folder selection, composer input, and actual Send click intact.
fn install_chat_pi(fixture: &DisposableFixture, outcome: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        r#"#!/usr/bin/python3
import json, os, sys
import os, uuid
session_id = str(uuid.uuid4())
identity = {{'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}}
with open({receipt:?}, 'w') as f:
    json.dump({{'pid': os.getpid(), 'cwd': os.getcwd()}}, f)
outcome = {outcome:?}
launch_args = sys.argv[1:]
# SPI-044: every launch additionally loads the bundled internal
# tree-navigation extension. The boundary still pins the exact launch
# contract: at most one trailing --extension argument naming the bundled
# file, and nothing else may change.
if len(launch_args) >= 2 and launch_args[-2] == '--extension':
    if not launch_args[-1].endswith('ide-tree-navigate.js'):
        sys.exit(2)
    launch_args = launch_args[:-2]
if launch_args not in [['--mode', 'rpc'], ['--mode', 'rpc', '--no-session']]:
    sys.exit(2)
selected = {{'provider': 'fixture', 'id': 'configured'}}
def emit(record):
    print(json.dumps(record), flush=True)
turn = 0
for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    data = {{}}
    if kind == 'get_state':
        data = {{**identity, 'model': selected, 'thinkingLevel': 'off'}}
    elif kind == 'get_available_thinking_levels':
        data = {{'levels': ['off']}}
    elif kind == 'get_available_models':
        data = {{'models': [selected]}}
    elif kind == 'prompt':
        turn += 1
        if outcome == 'reject':
            emit({{'id': request['id'], 'type':'response', 'command':kind,
                  'success':False, 'error':'synthetic-secret-SPI015'}})
            continue
        emit({{'id': request['id'], 'type':'response', 'command':kind,
              'success':True, 'data':{{'disposition':'started'}}}})
        if outcome == 'exit':
            sys.exit(3)
        with open('MARKER.txt') as f:
            marker = f.read()
        answer = 'Turn ' + str(turn) + ': ' + request['message'] + ' | ' + marker + ' | cwd=' + os.getcwd()
        emit({{'type':'message_end', 'message':{{'role':'user','content':request['message']}}}})
        emit({{'type':'message_update','assistantMessageEvent':{{'type':'text_delta','delta':'DO NOT DUPLICATE'}}}})
        emit({{'type':'message_end','message':{{'role':'assistant','content':[{{'type':'text','text':answer}}],
              'stopReason':'error' if outcome == 'provider-error' else 'stop',
              'errorMessage':'synthetic-secret-SPI015'}}}})
        emit({{'type':'agent_end'}})
        # A low-level end isn't settled; final text may follow during recovery.
        emit({{'type':'message_end','message':{{'role':'assistant','content':[{{'type':'text','text':'Settled reply'}}], 'stopReason':'error' if outcome == 'provider-error' else 'stop'}}}})
        emit({{'type':'agent_settled','aborted':False}})
        continue
    else:
        sys.exit(4)
    emit({{'id':request['id'],'type':'response','command':kind,'success':True,'data':data}})
"#,
        receipt = fixture.root().join("pi-started"),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[gpui::test]
async fn spi015_send_runs_in_selected_shared_folder_and_renders_ordered_turns(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    assert!(fixture.is_isolated_from_personal_state());
    assert!(!fixture.project_dir().join(".git").exists());
    install_chat_pi(&fixture, "success");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    let cwd = fixture.project_dir().canonicalize().unwrap();
    let answer = format!(
        "Turn 1: Keep this retry draft | disposable SPI-008 fixture; safe to delete | cwd={}",
        cwd.display()
    );
    assert!(
        visible.iter().any(|text| text == &answer),
        "assistant response missing: {visible:?}"
    );
    assert!(
        visible
            .iter()
            .any(|text| text == "Shared · isolation unavailable"),
        "shared state: {visible:?}"
    );
    assert!(
        visible
            .iter()
            .any(|text| text == &format!("Effective working path: {}", cwd.display()))
    );
    let user = visible
        .iter()
        .position(|text| text == "Keep this retry draft")
        .unwrap();
    let assistant = visible.iter().position(|text| text == &answer).unwrap();
    let settled = visible
        .iter()
        .position(|text| text == "Settled reply")
        .unwrap();
    assert!(
        user < assistant && assistant < settled,
        "transcript order: {visible:?}"
    );
    assert!(!visible.iter().any(|text| text == "DO NOT DUPLICATE"));
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Second prompt");
    settle_for_a11y(cx, &mut vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible
            .iter()
            .any(|text| text.starts_with("Turn 2: Second prompt |")),
        "same Pi conversation: {visible:?}"
    );
    // A retained child must not continue in an old inode after the chosen
    // path is replaced, even though the path still exists and Send is enabled.
    std::fs::rename(fixture.project_dir(), fixture.root().join("moved-original")).unwrap();
    std::fs::create_dir(fixture.project_dir()).unwrap();
    std::fs::write(
        fixture.project_dir().join("MARKER.txt"),
        "replacement folder",
    )
    .unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Do not send into stale cwd");
    settle_for_a11y(cx, &mut vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible
            .iter()
            .any(|text| text.starts_with("The working folder moved or changed.")),
        "cwd identity: {visible:?}"
    );
    assert!(
        !visible.iter().any(|text| text.starts_with("Turn 3:")),
        "must not run in moved or replacement folder"
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Do not send into stale cwd", 26);
    assert!(!fixture.root().join("pi-agent/sessions").exists());
}

/// Real Pi 1.9.0, real built-in filesystem tool, controlled model endpoint.
/// No personal Pi home/auth/settings, inherited keys, or remote provider used.
#[gpui::test]
#[ignore = "requires actual locally installed Pi; isolated loopback provider, no credentials"]
async fn spi015_actual_pi_reads_fixture_only_in_selected_directory(cx: &mut TestAppContext) {
    use std::io::BufRead;
    struct Provider(std::process::Child);
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fixture = DisposableFixture::create();
    assert!(fixture.is_isolated_from_personal_state());
    let unique = fixture.root().file_name().unwrap().to_string_lossy();
    let filename = format!("spi015-selected-only-{unique}.txt");
    let secret_fixture = format!("SPI015-HARMLESS-READ-{unique}");
    std::fs::write(fixture.project_dir().join(&filename), &secret_fixture).unwrap();
    assert!(!std::env::current_dir().unwrap().join(&filename).exists());
    assert!(!fixture.project_dir().join(".git").exists());
    let mut provider = Provider(
        std::process::Command::new("/usr/bin/python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi015_provider.py"
            ))
            .arg(&filename)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    std::io::BufReader::new(provider.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port: u16 = port.trim().parse().unwrap();
    let pi = simple_pi_ide::pi_probe::discover_pi().expect("actual Pi installed on PATH");
    let version = std::process::Command::new(&pi)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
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
    std::fs::write(fixture.root().join("pi-agent/settings.json"),
        r#"{"defaultProvider":"spi015-local","defaultModel":"fixture-reader","defaultProjectTrust":"ask"}"#).unwrap();
    std::fs::write(fixture.root().join("pi-agent/auth.json"), "{}").unwrap();
    std::fs::write(fixture.root().join("pi-agent/models.json"), serde_json::json!({"providers":{
        "spi015-local": {"baseUrl":format!("http://127.0.0.1:{port}/v1"),"api":"openai-completions",
        "apiKey":"fixture-not-a-secret","models":[{"id":"fixture-reader","reasoning":false,
        "input":["text"],"contextWindow":32768,"maxTokens":1024,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}
    }}).to_string()).unwrap();
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("cmd-a backspace");
    let prompt = format!(
        "Read {filename} from the current working folder using the read tool and report its contents. Do not modify files."
    );
    vctx.simulate_input(&prompt);
    settle_for_a11y(cx, &mut vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    let reply = visible
        .iter()
        .find(|text| text.starts_with("Actual Pi read result:") && text.contains(&secret_fixture));
    assert!(
        reply.is_some(),
        "real Pi must return the fixture through its built-in read tool: {visible:?}"
    );
    let cwd = fixture.project_dir().canonicalize().unwrap();
    assert!(
        visible
            .iter()
            .any(|text| text == &format!("Effective working path: {}", cwd.display()))
    );
    assert!(
        visible
            .iter()
            .any(|text| text == "Shared · isolation unavailable")
    );
    assert!(
        visible.iter().position(|text| text == &prompt).unwrap()
            < visible.iter().position(|text| Some(text) == reply).unwrap()
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert_eq!(
        std::fs::read_to_string(fixture.project_dir().join(&filename)).unwrap(),
        secret_fixture
    );
    assert!(!fixture.root().join("pi-agent/trust.json").exists());
    assert!(!fixture.root().join("pi-agent/sessions").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("pi-agent/auth.json")).unwrap(),
        "{}"
    );
    eprintln!(
        "SPI015 actual Pi {} at {}; selected cwd={}; response={}; loopback model endpoint (not a remote model)",
        String::from_utf8_lossy(&version.stdout).trim(),
        pi.display(),
        cwd.display(),
        reply.unwrap()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi015_rejected_prompt_and_provider_failure_keep_safe_retry_context(
    cx: &mut TestAppContext,
) {
    for (outcome, expected) in [
        ("reject", "Pi did not accept the prompt."),
        ("provider-error", "Pi could not complete the response."),
        ("exit", "Pi stopped or returned an invalid response."),
    ] {
        let fixture = DisposableFixture::create();
        install_chat_pi(&fixture, outcome);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible.iter().any(|text| text.starts_with(expected)),
            "safe failure status: {visible:?}"
        );
        assert!(
            !visible
                .iter()
                .any(|text| text.contains("synthetic-secret-SPI015")),
            "raw errors must not be surfaced: {visible:?}"
        );
        assert!(
            visible.iter().any(|text| text == "Keep this retry draft"),
            "prompt must remain inspectable: {visible:?}"
        );
        let expected_draft = if outcome == "reject" {
            "Keep this retry draft"
        } else {
            ""
        };
        assert_composer_text_and_caret(
            cx,
            &mut vctx,
            &window,
            expected_draft,
            expected_draft.len(),
        );
        // Retrying a rejection is permitted without silently consuming it.
        if outcome == "reject" {
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            assert_composer_text_and_caret(
                cx,
                &mut vctx,
                &window,
                expected_draft,
                expected_draft.len(),
            );
        }
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi015_restored_relative_path_is_unavailable_not_app_cwd(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    std::fs::create_dir_all(&state).unwrap();
    // '.' exists, but using it would silently run in the application's cwd.
    std::fs::write(
        state.join("projects.json"),
        r#"[{"path":".","name":"Relative saved project"}]"#,
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    click_sidebar_item(cx, &mut vctx, "project-entry-0");
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(visible.iter().any(|text| text == "Project unavailable"));
    assert!(vctx.debug_bounds("chat-composer").is_none());
    assert!(vctx.debug_bounds("send-message").is_none());
}

// SPI-016: actual Git and production New Chat / composer / Send; only Pi is
// replaced at its external executable boundary for the deterministic check.
fn fixture_git(fixture: &DisposableFixture, args: &[&str]) -> String {
    let output = std::process::Command::new("/usr/bin/git")
        .current_dir(fixture.project_dir())
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn dirty_git_fixture(fixture: &DisposableFixture) -> String {
    fixture_git(fixture, &["init", "-b", "fixture"]);
    fixture_git(fixture, &["config", "user.name", "Disposable SPI016"]);
    fixture_git(
        fixture,
        &["config", "user.email", "fixture@example.invalid"],
    );
    for (name, content) in [
        ("committed.txt", "committed content"),
        ("staged-tracked.txt", "committed staged baseline"),
        ("removed.txt", "committed removed baseline"),
        (".gitignore", "ignored-only.txt\n"),
    ] {
        std::fs::write(fixture.project_dir().join(name), content).unwrap();
    }
    fixture_git(fixture, &["add", "."]);
    fixture_git(fixture, &["commit", "-m", "Disposable committed baseline"]);
    let head = fixture_git(fixture, &["rev-parse", "HEAD"]);
    std::fs::write(
        fixture.project_dir().join("committed.txt"),
        "UNSTAGED DIRTY",
    )
    .unwrap();
    std::fs::write(
        fixture.project_dir().join("staged-tracked.txt"),
        "STAGED DIRTY",
    )
    .unwrap();
    std::fs::write(fixture.project_dir().join("staged-only.txt"), "STAGED ONLY").unwrap();
    fixture_git(fixture, &["add", "staged-tracked.txt", "staged-only.txt"]);
    std::fs::remove_file(fixture.project_dir().join("removed.txt")).unwrap();
    std::fs::write(
        fixture.project_dir().join("untracked-only.txt"),
        "UNTRACKED ONLY",
    )
    .unwrap();
    std::fs::write(
        fixture.project_dir().join("ignored-only.txt"),
        "IGNORED ONLY",
    )
    .unwrap();
    head
}

// This exact inspection is executed in the subprocess cwd, not in the test or
// model endpoint. A relative write proves which filesystem Pi can change.
const SPI016_INSPECT: &str = include_str!("support/spi016_inspect.py");

fn install_worktree_pi(fixture: &DisposableFixture) {
    install_inspecting_pi(fixture, SPI016_INSPECT);
}

fn install_inspecting_pi(fixture: &DisposableFixture, inspection: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        r#"#!/usr/bin/python3
import json, sys
import os, uuid
session_id = str(uuid.uuid4())
identity = {{'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}}
selected = {{'provider': 'fixture', 'id': 'configured'}}
def emit(record):
    print(json.dumps(record), flush=True)
for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    data = {{}}
    if kind == 'get_state':
        data = {{**identity, 'model': selected, 'thinkingLevel': 'off'}}
    elif kind == 'get_available_thinking_levels':
        data = {{'levels': ['off']}}
    elif kind == 'get_available_models':
        data = {{'models': [selected]}}
    elif kind == 'prompt':
        import contextlib, io
        result = io.StringIO()
        with contextlib.redirect_stdout(result):
            exec({inspect:?}, {{'mutate': request['message'] == 'mutate A'}})
        emit({{'id':request['id'], 'type':'response','command':kind,'success':True,'data':{{'disposition':'started'}}}})
        emit({{'type':'message_end', 'message':{{'role':'assistant','content':[{{'type':'text','text':result.getvalue().strip()}}], 'stopReason':'stop'}}}})
        emit({{'type':'agent_settled','aborted':False}})
        continue
    else:
        sys.exit(4)
    emit({{'id':request['id'],'type':'response','command':kind,'success':True,'data':data}})
"#,
        inspect = inspection
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn effective_path(
    cx: &mut TestAppContext,
    window: &gpui::WindowHandle<app::RootView>,
) -> std::path::PathBuf {
    let texts = read_a11y_texts(cx, **window);
    assert!(
        texts.iter().any(|text| text == "Isolated"),
        "must display Isolated before first Send: {texts:?}"
    );
    texts
        .iter()
        .find_map(|text| text.strip_prefix("Effective working path: "))
        .unwrap()
        .into()
}

fn send_worktree_prompt(
    cx: &mut TestAppContext,
    window: &gpui::WindowHandle<app::RootView>,
    vctx: &mut VisualTestContext,
    prompt: &str,
) -> serde_json::Value {
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_keystrokes("cmd-a backspace");
    vctx.simulate_input(prompt);
    settle_for_a11y(cx, vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, vctx);
    let texts = read_a11y_texts(cx, **window);
    let snapshot = texts
        .iter()
        .rev()
        .find_map(|text| text.trim().strip_prefix("SPI016 snapshot: "))
        .unwrap_or_else(|| panic!("expected observable Pi filesystem reply: {texts:?}"));
    let snapshot: serde_json::Value = serde_json::from_str(snapshot).unwrap();
    assert_composer_text_and_caret(cx, vctx, window, "", 0);
    snapshot
}

async fn worktree_chat_scenario(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    launch: app_pi::PiLaunch,
    head: &str,
) {
    let original = fixture.project_dir().canonicalize().unwrap();
    let original_status = fixture_git(fixture, &["status", "--porcelain", "--ignored"]);
    let original_index = std::fs::read(original.join(".git/index")).unwrap();
    let (window, mut vctx) = open_readiness_composer(cx, fixture, launch).await;
    let a = effective_path(cx, &window);
    assert_ne!(a, original);
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let b = effective_path(cx, &window);
    assert_ne!(b, a);
    assert_ne!(b, original);
    for path in [&a, &b] {
        assert!(
            path.starts_with(fixture.root().canonicalize().unwrap()),
            "fixture-only worktrees"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("committed.txt")).unwrap(),
            "committed content"
        );
    }
    // Move the original HEAD after chat creation without changing its dirty
    // index/worktree. Later Sends must still use the captured creation commit.
    let new_head = fixture_git(
        fixture,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            &format!("{head}^{{tree}}"),
            "-p",
            head,
            "-m",
            "Later commit",
        ],
    );
    fixture_git(fixture, &["update-ref", "HEAD", &new_head, head]);
    assert_ne!(&new_head, head);
    let first_b = send_worktree_prompt(cx, &window, &mut vctx, "inspect B");
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    assert_eq!(effective_path(cx, &window), a);
    let first_a = send_worktree_prompt(cx, &window, &mut vctx, "inspect A");
    for (snapshot, path) in [(&first_a, &a), (&first_b, &b)] {
        assert_eq!(snapshot["cwd"], path.display().to_string());
        assert_eq!(snapshot["head"], head);
        assert_eq!(snapshot["committed.txt"], "committed content");
        assert_eq!(snapshot["staged-tracked.txt"], "committed staged baseline");
        assert_eq!(snapshot["removed.txt"], "committed removed baseline");
        for name in ["staged-only.txt", "untracked-only.txt", "ignored-only.txt"] {
            assert!(
                snapshot[name].is_null(),
                "dirty-only {name} leaked: {snapshot}"
            );
        }
    }
    let edited = send_worktree_prompt(cx, &window, &mut vctx, "mutate A");
    assert_eq!(edited["committed.txt"], "chat A edit");
    assert_eq!(edited["cwd"], first_a["cwd"]);
    click_sidebar_item(cx, &mut vctx, "unsent-chat-1");
    let unchanged_b = send_worktree_prompt(cx, &window, &mut vctx, "inspect B again");
    assert_eq!(unchanged_b, first_b);
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    let again_a = send_worktree_prompt(cx, &window, &mut vctx, "inspect A again");
    assert_eq!(again_a, edited);
    assert_eq!(
        std::fs::read_to_string(original.join("committed.txt")).unwrap(),
        "UNSTAGED DIRTY"
    );
    assert_eq!(
        fixture_git(fixture, &["status", "--porcelain", "--ignored"]),
        original_status
    );
    assert_eq!(
        std::fs::read(original.join(".git/index")).unwrap(),
        original_index
    );
    // Metadata survives the window; closing/removing project never deletes edits.
    let records: Vec<serde_json::Value> = std::fs::read_dir(fixture.root().join("state/worktrees"))
        .unwrap()
        .map(|entry| {
            serde_json::from_str(
                &std::fs::read_to_string(entry.unwrap().path().join("context.json")).unwrap(),
            )
            .unwrap()
        })
        .collect();
    assert_eq!(records.len(), 2);
    for path in [&a, &b] {
        assert!(records.iter().any(|record| record["effective_path"]
            == path.display().to_string()
            && record["project_path"] == original.display().to_string()
            && record["state"] == "Isolated"
            && record["commit"] == head));
    }
    window
        .update(cx, |root, _, cx| root.remove_project(&original, cx))
        .unwrap();
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(a.join("committed.txt")).unwrap(),
        "chat A edit"
    );
    assert_eq!(
        std::fs::read_to_string(b.join("committed.txt")).unwrap(),
        "committed content"
    );
    eprintln!(
        "SPI016 observable isolation: A={first_a}; B={first_b}; A edited/reused={again_a}; B unchanged={unchanged_b}; original dirty/index preserved; durable records={records:?}"
    );
}

#[gpui::test]
async fn spi016_new_chats_isolate_committed_head_and_reuse_worktrees(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let head = dirty_git_fixture(&fixture);
    install_worktree_pi(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    worktree_chat_scenario(cx, &fixture, launch, &head).await;
}

#[gpui::test]
async fn spi016_creation_failure_blocks_send_without_fallback_and_keeps_draft(
    cx: &mut TestAppContext,
) {
    {
        let fixture = DisposableFixture::create();
        dirty_git_fixture(&fixture);
        let state = fixture.root().join("state");
        std::fs::create_dir_all(&state).unwrap();
        // Unborn repos now deliberately use Shared (SPI-018). Unexpected
        // app-state allocation failures must still fail closed.
        std::fs::write(state.join("worktrees"), "blocked allocation").unwrap();
        install_worktree_pi(&fixture);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(texts.iter().any(|text| text.starts_with("Could not prepare or save this chat's Git worktree.")), "{texts:?}");
        assert!(
            texts
                .iter()
                .any(|text| text == "Effective working path: Not ready")
        );
        assert!(
            !texts
                .iter()
                .any(|text| text == "Shared · isolation unavailable"
                    || text.starts_with("SPI016 snapshot:"))
        );
        assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
        assert!(vctx.debug_bounds("pi-readiness").is_none());
        assert_eq!(
            std::fs::read_to_string(fixture.project_dir().join("MARKER.txt")).unwrap(),
            "disposable SPI-008 fixture; safe to delete"
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi016_linked_worktree_root_is_eligible_and_checkout_hooks_are_not_run(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    let head = dirty_git_fixture(&fixture);
    // Hook writes into its checkout; suppressing it keeps newly materialized
    // worktrees strictly at committed content and avoids automatic hook code.
    let hook = fixture.project_dir().join(".git/hooks/post-checkout");
    std::fs::write(&hook, "#!/bin/sh\nprintf unsafe > HOOK_EXECUTED\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let linked = fixture.root().join("linked root with spaces");
    fixture_git(
        &fixture,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            &head,
        ],
    );
    assert!(linked.join(".git").is_file());
    let state = fixture.root().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("projects.json"),
        serde_json::json!([{"path":linked, "name":"linked root"}]).to_string(),
    )
    .unwrap();
    let window = cx
        .update(|cx| app::open_main_window_with_state_dir(&state, cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    click_sidebar_item(cx, &mut vctx, "project-entry-0");
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let isolated = effective_path(cx, &window);
    assert_ne!(isolated, linked);
    assert_eq!(
        std::fs::read_to_string(isolated.join("committed.txt")).unwrap(),
        "committed content"
    );
    assert!(!isolated.join("HOOK_EXECUTED").exists());
    assert!(!linked.join("HOOK_EXECUTED").exists());
    assert!(!fixture.project_dir().join("HOOK_EXECUTED").exists());
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
#[ignore = "requires actual locally installed Pi; isolated loopback provider, no credentials"]
async fn spi016_actual_pi_reads_and_changes_only_its_chat_worktree(cx: &mut TestAppContext) {
    use std::io::BufRead;
    struct Provider(std::process::Child);
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fixture = DisposableFixture::create();
    let head = dirty_git_fixture(&fixture);
    let mut provider = Provider(
        std::process::Command::new("/usr/bin/python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi016_provider.py"
            ))
            .arg(SPI016_INSPECT)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    std::io::BufReader::new(provider.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port: u16 = port.trim().parse().unwrap();
    let pi = simple_pi_ide::pi_probe::discover_pi().expect("actual Pi installed on PATH");
    let version = std::process::Command::new(&pi)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    let bin = fixture.root().join("actual-bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&pi, bin.join("pi")).unwrap();
    let launch = isolated_pi_environment(
        &fixture,
        std::env::join_paths([
            bin,
            "/opt/homebrew/bin".into(),
            "/usr/bin".into(),
            "/bin".into(),
        ])
        .unwrap(),
    );
    std::fs::write(fixture.root().join("pi-agent/settings.json"), r#"{"defaultProvider":"spi016-local","defaultModel":"fixture-filesystem","defaultProjectTrust":"ask"}"#).unwrap();
    std::fs::write(fixture.root().join("pi-agent/auth.json"), "{}").unwrap();
    std::fs::write(fixture.root().join("pi-agent/models.json"), serde_json::json!({"providers":{
        "spi016-local": {"baseUrl":format!("http://127.0.0.1:{port}/v1"),"api":"openai-completions",
        "apiKey":"fixture-not-a-secret","models":[{"id":"fixture-filesystem","reasoning":false,
        "input":["text"],"contextWindow":32768,"maxTokens":2048,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}
    }}).to_string()).unwrap();
    worktree_chat_scenario(cx, &fixture, launch, &head).await;
    assert!(!fixture.root().join("pi-agent/trust.json").exists());
    assert!(!fixture.root().join("pi-agent/sessions").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("pi-agent/auth.json")).unwrap(),
        "{}"
    );
    eprintln!(
        "SPI016 actual Pi {} at {}; real bash tool executed fixture inspection/writes; model provider controlled loopback only; disposable config/no personal credentials",
        String::from_utf8_lossy(&version.stdout).trim(),
        pi.display()
    );
}

#[gpui::test]
async fn spi016_context_metadata_and_edits_survive_relaunch_without_reusing_an_old_chat(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let head = dirty_git_fixture(&fixture);
    let state = fixture.root().join("state");
    let window = cx
        .update(|cx| app::open_main_window_with_state_dir(&state, cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle_for_a11y(cx, &mut vctx);
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let old = effective_path(cx, &window);
    std::fs::write(old.join("committed.txt"), "preserve on relaunch").unwrap();
    let record_path = old.parent().unwrap().join("context.json");
    let record = std::fs::read(&record_path).unwrap();
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    let reopened = cx
        .update(|cx| app::open_main_window_with_state_dir(&state, cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *reopened);
    assert!(texts.iter().any(|text| text == "No chat selected"));
    assert!(vctx.debug_bounds("chat-composer").is_none());
    click_sidebar_item(cx, &mut vctx, "project-entry-0");
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let new = effective_path(cx, &reopened);
    assert_ne!(
        old, new,
        "relaunch resets runtime IDs, not the durable namespace"
    );
    assert_eq!(std::fs::read(&record_path).unwrap(), record);
    assert_eq!(
        std::fs::read_to_string(old.join("committed.txt")).unwrap(),
        "preserve on relaunch"
    );
    assert_eq!(
        std::fs::read_to_string(new.join("committed.txt")).unwrap(),
        "committed content"
    );
    let record: serde_json::Value = serde_json::from_slice(&record).unwrap();
    assert_eq!(record["commit"], head);
    reopened
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

// SPI-017: picker/New Chat/Send must map a nested project, not the repo root.
const SPI017_RELATIVE: &str = "packages/selected project";
const SPI017_INSPECT: &str = r#"
import json, os, subprocess
from pathlib import Path
print('SPI016 snapshot: ' + json.dumps({
    'cwd': os.getcwd(),
    'head': subprocess.check_output(['/usr/bin/git', 'rev-parse', 'HEAD'], text=True).strip(),
    'chosen.txt': Path('chosen.txt').read_text(),
    'dirty-only': Path('dirty-only.txt').exists()
}, sort_keys=True))
"#;

fn nested_git_fixture(fixture: &DisposableFixture) -> (std::path::PathBuf, String) {
    fixture_git(fixture, &["init", "-b", "fixture"]);
    fixture_git(fixture, &["config", "user.name", "Disposable SPI017"]);
    fixture_git(
        fixture,
        &["config", "user.email", "fixture@example.invalid"],
    );
    let nested = fixture.project_dir().join(SPI017_RELATIVE);
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("chosen.txt"), "nested committed SPI017 content").unwrap();
    // A wrong cwd cannot accidentally produce the expected relative read.
    std::fs::write(fixture.project_dir().join("chosen.txt"), "WRONG ROOT").unwrap();
    fixture_git(fixture, &["add", "."]);
    fixture_git(
        fixture,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Nested baseline",
        ],
    );
    let head = fixture_git(fixture, &["rev-parse", "HEAD"]);
    std::fs::write(nested.join("chosen.txt"), "DIRTY SOURCE").unwrap();
    std::fs::write(nested.join("dirty-only.txt"), "SOURCE ONLY").unwrap();
    (nested, head)
}

async fn open_nested_composer(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    project: &std::path::Path,
    launch: app_pi::PiLaunch,
) -> (gpui::WindowHandle<app::RootView>, VisualTestContext) {
    let window = cx
        .update(|cx| app::open_main_window_with_pi(&fixture.root().join("state"), launch, cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![project.to_path_buf()]));
    settle_for_a11y(cx, &mut vctx);
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Keep this retry draft");
    settle_for_a11y(cx, &mut vctx);
    (window, vctx)
}

async fn nested_chat_scenario(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    project: &std::path::Path,
    head: &str,
    launch: app_pi::PiLaunch,
) {
    let status = fixture_git(fixture, &["status", "--porcelain", "--ignored"]);
    let index = std::fs::read(fixture.project_dir().join(".git/index")).unwrap();
    let (window, mut vctx) = open_nested_composer(cx, fixture, project, launch).await;
    let cwd = effective_path(cx, &window);
    assert!(
        cwd.ends_with(SPI017_RELATIVE),
        "nested effective cwd: {cwd:?}"
    );
    assert!(
        cwd.starts_with(
            fixture
                .root()
                .canonicalize()
                .unwrap()
                .join("state/worktrees")
        )
    );
    assert_ne!(cwd, project.canonicalize().unwrap());
    let snapshot = send_worktree_prompt(
        cx,
        &window,
        &mut vctx,
        "Inspect chosen.txt relative to this project and report cwd",
    );
    assert_eq!(snapshot["cwd"], cwd.display().to_string());
    assert_eq!(snapshot["head"], head);
    assert_eq!(snapshot["chosen.txt"], "nested committed SPI017 content");
    assert_eq!(snapshot["dirty-only"], false);
    // Same chat and later Send must keep the same nested context, including edits.
    std::fs::write(cwd.join("chosen.txt"), "retained nested chat edit").unwrap();
    let second = send_worktree_prompt(
        cx,
        &window,
        &mut vctx,
        "Inspect chosen.txt again relative to this project",
    );
    assert_eq!(second["cwd"], snapshot["cwd"]);
    assert_eq!(second["chosen.txt"], "retained nested chat edit");
    let worktree = cwd.parent().unwrap().parent().unwrap();
    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(worktree.parent().unwrap().join("context.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        record["project_path"],
        project.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(record["effective_path"], cwd.display().to_string());
    assert_eq!(record["commit"], head);
    assert_eq!(
        fixture_git(fixture, &["status", "--porcelain", "--ignored"]),
        status
    );
    assert_eq!(
        std::fs::read(fixture.project_dir().join(".git/index")).unwrap(),
        index
    );
    assert_eq!(
        std::fs::read_to_string(project.join("chosen.txt")).unwrap(),
        "DIRTY SOURCE"
    );
    eprintln!(
        "SPI017 nested cwd/relative read: {snapshot}; reused: {second}; durable project association: {record}; source/index unchanged"
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi017_nested_project_reads_committed_relative_file_and_reuses_cwd(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let (nested, head) = nested_git_fixture(&fixture);
    install_inspecting_pi(&fixture, SPI017_INSPECT);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    nested_chat_scenario(cx, &fixture, &nested, &head, launch).await;
}

async fn assert_nested_setup_failure(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    nested: &std::path::Path,
    launch: app_pi::PiLaunch,
) {
    let status = fixture_git(fixture, &["status", "--porcelain", "--ignored"]);
    let index = std::fs::read(fixture.project_dir().join(".git/index")).unwrap();
    let (window, mut vctx) = open_nested_composer(cx, fixture, nested, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Could not prepare or save this chat's Git worktree.")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text == "Effective working path: Not ready")
    );
    assert!(!texts.iter().any(
        |text| text == "Shared · isolation unavailable" || text.starts_with("SPI016 snapshot:")
    ));
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
    assert!(vctx.debug_bounds("pi-readiness").is_none());
    // The executable boundary leaves a durable process-start receipt if run.
    assert!(
        !fixture.root().join("pi-started").exists(),
        "Pi must not launch after setup failure"
    );
    assert_eq!(
        fixture_git(fixture, &["status", "--porcelain", "--ignored"]),
        status
    );
    assert_eq!(
        std::fs::read(fixture.project_dir().join(".git/index")).unwrap(),
        index
    );
    assert_eq!(
        std::fs::read_to_string(nested.join("chosen.txt")).unwrap(),
        "DIRTY SOURCE"
    );
    eprintln!(
        "SPI017 rejected nested setup at {}; draft retained; effective cwd Not ready; no Pi process-start receipt; source/index unchanged",
        nested.display()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

fn nested_failure_launch(fixture: &DisposableFixture) -> app_pi::PiLaunch {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pi"), format!("#!/usr/bin/python3\nfrom pathlib import Path\nPath({:?}).write_text('unexpected Pi process')\n", fixture.root().join("pi-started"))).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    isolated_pi_environment(fixture, bin.into_os_string())
}

#[gpui::test]
async fn spi017_missing_file_or_escaping_symlink_at_commit_blocks_pi_and_retains_draft(
    cx: &mut TestAppContext,
) {
    for variant in ["dirty-only", "file", "symlink", "ancestor-symlink"] {
        let fixture = DisposableFixture::create();
        let (nested, _) = nested_git_fixture(&fixture);
        fixture_git(&fixture, &["rm", "-rf", SPI017_RELATIVE]);
        // git rm preserves the untracked dirty-only file; remove it only in
        // this disposable fixture to construct each committed-path variant.
        std::fs::remove_dir_all(&nested).unwrap();
        let outside = fixture.root().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("chosen.txt"), "OUTSIDE SENTINEL").unwrap();
        match variant {
            "file" => std::fs::write(&nested, "committed file, not folder").unwrap(),
            "symlink" => std::os::unix::fs::symlink(&outside, &nested).unwrap(),
            "ancestor-symlink" => {
                std::fs::remove_dir(nested.parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(&outside, nested.parent().unwrap()).unwrap();
            }
            _ => {}
        }
        fixture_git(&fixture, &["add", "-A"]);
        fixture_git(
            &fixture,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "Nested path absent or unsafe at commit",
            ],
        );
        match variant {
            "file" | "symlink" => std::fs::remove_file(&nested).unwrap(),
            "ancestor-symlink" => std::fs::remove_file(nested.parent().unwrap()).unwrap(),
            _ => {}
        }
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("chosen.txt"), "DIRTY SOURCE").unwrap();
        assert_nested_setup_failure(cx, &fixture, &nested, nested_failure_launch(&fixture)).await;
        assert_eq!(
            std::fs::read_to_string(outside.join("chosen.txt")).unwrap(),
            "OUTSIDE SENTINEL"
        );
        eprintln!("SPI017 setup rejection variant: {variant}");
    }
}

#[gpui::test]
#[ignore = "requires actual locally installed Pi; isolated loopback provider, no credentials"]
async fn spi017_actual_pi_uses_nested_cwd_and_dirty_only_folder_never_launches(
    cx: &mut TestAppContext,
) {
    use std::io::BufRead;
    use std::os::unix::fs::PermissionsExt;
    struct Provider(std::process::Child);
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fixture = DisposableFixture::create();
    let (nested, head) = nested_git_fixture(&fixture);
    let mut provider = Provider(
        std::process::Command::new("/usr/bin/python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi016_provider.py"
            ))
            .arg(SPI017_INSPECT)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    std::io::BufReader::new(provider.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port: u16 = port.trim().parse().unwrap();
    let pi = simple_pi_ide::pi_probe::discover_pi().expect("actual Pi installed on PATH");
    let version = std::process::Command::new(&pi)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    let bin = fixture.root().join("actual-bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Launch audit only: exec the actual Pi with unchanged argv/environment.
    // The receipt proves both the positive process cwd and no negative launch.
    let receipt = fixture.root().join("pi-started");
    std::fs::write(
        bin.join("pi"),
        format!(
            r#"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
Path({receipt:?}).write_text(json.dumps({{'cwd': os.getcwd(), 'pid': os.getpid()}}))
os.execv({pi:?}, [{pi:?}] + sys.argv[1:])
"#
        ),
    )
    .unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let launch = isolated_pi_environment(
        &fixture,
        std::env::join_paths([
            bin,
            "/opt/homebrew/bin".into(),
            "/usr/bin".into(),
            "/bin".into(),
        ])
        .unwrap(),
    );
    std::fs::write(fixture.root().join("pi-agent/settings.json"), r#"{"defaultProvider":"spi016-local","defaultModel":"fixture-filesystem","defaultProjectTrust":"ask"}"#).unwrap();
    std::fs::write(fixture.root().join("pi-agent/auth.json"), "{}").unwrap();
    std::fs::write(fixture.root().join("pi-agent/models.json"), serde_json::json!({"providers":{
        "spi016-local": {"baseUrl":format!("http://127.0.0.1:{port}/v1"),"api":"openai-completions",
        "apiKey":"fixture-not-a-secret","models":[{"id":"fixture-filesystem","reasoning":false,
        "input":["text"],"contextWindow":32768,"maxTokens":2048,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}
    }}).to_string()).unwrap();
    nested_chat_scenario(cx, &fixture, &nested, &head, launch.clone()).await;
    let started: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
    assert!(std::path::Path::new(started["cwd"].as_str().unwrap()).ends_with(SPI017_RELATIVE));
    let pid = started["pid"].as_i64().unwrap() as libc::pid_t;
    // Only query this fixture-owned PID; do not touch unrelated user processes.
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "closed window must reap actual Pi"
    );
    std::fs::remove_file(&receipt).unwrap();
    let dirty_only = fixture
        .project_dir()
        .join("dirty source only/nested project");
    std::fs::create_dir_all(&dirty_only).unwrap();
    std::fs::write(dirty_only.join("chosen.txt"), "DIRTY SOURCE").unwrap();
    assert_nested_setup_failure(cx, &fixture, &dirty_only, launch).await;
    assert!(!fixture.root().join("pi-agent/trust.json").exists());
    assert!(!fixture.root().join("pi-agent/sessions").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("pi-agent/auth.json")).unwrap(),
        "{}"
    );
    eprintln!(
        "SPI017 actual Pi {} at {}; real bash tool inspected chosen.txt relative to nested cwd; launch receipt={started}; dirty-only project rejected with no Pi launch; disposable config/no personal credentials; loopback model, not remote authentication/model quality",
        String::from_utf8_lossy(&version.stdout).trim(),
        pi.display()
    );
}

#[gpui::test]
async fn spi017_linked_checkout_nested_project_preserves_context(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let (_, head) = nested_git_fixture(&fixture);
    let linked = fixture.root().join("linked checkout");
    fixture_git(
        &fixture,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            &head,
        ],
    );
    let nested = linked.join(SPI017_RELATIVE);
    std::fs::write(nested.join("chosen.txt"), "DIRTY SOURCE").unwrap();
    install_inspecting_pi(&fixture, SPI017_INSPECT);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    nested_chat_scenario(cx, &fixture, &nested, &head, launch).await;
}

#[gpui::test]
async fn spi017_storage_cannot_escape_into_source_repository_outside_selected_subfolder(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let (nested, _) = nested_git_fixture(&fixture);
    let forbidden = fixture.project_dir().join("source sibling storage");
    std::fs::create_dir_all(&forbidden).unwrap();
    let state = fixture.root().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::os::unix::fs::symlink(&forbidden, state.join("worktrees")).unwrap();
    assert_nested_setup_failure(cx, &fixture, &nested, nested_failure_launch(&fixture)).await;
    assert_eq!(
        std::fs::read_dir(forbidden).unwrap().count(),
        0,
        "no allocation anywhere in source checkout"
    );
}

// SPI-018 exercises production picker/New Chat/composer/Send, never context helpers.
// Only Git is relative; Pi stays in an absolute disposable bin so Send also
// verifies that a different worktree cwd does not break executable discovery.
fn spi018_relative_git_launch(
    fixture: &DisposableFixture,
    project: &std::path::Path,
    relative: &str,
) -> app_pi::PiLaunch {
    let git_dir = project.join(relative);
    std::fs::create_dir_all(&git_dir).unwrap();
    std::os::unix::fs::symlink("/usr/bin/git", git_dir.join("git")).unwrap();
    let path = std::env::join_paths([
        fixture.root().join("bin"),
        std::path::PathBuf::from(relative),
    ])
    .unwrap();
    let launch = isolated_pi_environment(fixture, path);
    std::fs::remove_file(fixture.root().join("bin/git")).unwrap();
    launch
}

async fn spi018_assert_shared_send(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    launch: app_pi::PiLaunch,
    reason: &str,
) {
    let (window, mut vctx) = open_readiness_composer(cx, fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    let cwd = fixture.project_dir().canonicalize().unwrap();
    assert!(
        texts
            .iter()
            .any(|text| text == "Shared · isolation unavailable"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text == reason), "{texts:?}");
    assert!(
        texts
            .iter()
            .any(|text| text == &format!("Effective working path: {}", cwd.display())),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text == &format!("Turn 1: Keep this retry draft | disposable SPI-008 fixture; safe to delete | cwd={}", cwd.display())), "{texts:?}");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert!(!fixture.root().join("state/worktrees").exists());
    eprintln!(
        "SPI018 Shared Send: {reason}; cwd={}; response confirms selected-folder relative read",
        cwd.display()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi018_missing_git_plain_folder_and_unborn_send_shared_with_explanation(
    cx: &mut TestAppContext,
) {
    for variant in ["missing-git", "plain", "unborn"] {
        let fixture = DisposableFixture::create();
        assert!(fixture.is_isolated_from_personal_state());
        match variant {
            "missing-git" => {
                dirty_git_fixture(&fixture);
            }
            "unborn" => {
                fixture_git(&fixture, &["init", "-b", "unborn-fixture"]);
            }
            _ => {}
        }
        install_chat_pi(&fixture, "success");
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        // Missing executable only in this window's child environment, never a
        // process-global PATH mutation or a change to the user's Git install.
        if variant == "missing-git" {
            let git = fixture.root().join("bin/git");
            if git.exists() {
                std::fs::remove_file(git).unwrap();
            }
        }
        let reason = match variant {
            "missing-git" => {
                "Git executable not found on PATH. This chat runs directly in the selected folder; Git isolation is unavailable."
            }
            "unborn" => {
                "This Git repository has no first commit. This chat runs directly in the selected folder until a commit is available for isolation."
            }
            _ => {
                "This folder is not in a Git working copy. This chat runs directly in the selected folder."
            }
        };
        spi018_assert_shared_send(cx, &fixture, launch, reason).await;
    }
}

#[gpui::test]
async fn spi018_git_worktree_error_is_visible_blocks_send_and_same_draft_retries(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_chat_pi(&fixture, "success");
    // Real Git fails inside `worktree add`, not during app-state allocation.
    let obstruction = fixture.project_dir().join(".git/worktrees");
    std::fs::write(&obstruction, "force real Git worktree creation failure").unwrap();
    let launch =
        spi018_relative_git_launch(&fixture, &fixture.project_dir(), "spi018-relative-git");
    let index = std::fs::read(fixture.project_dir().join(".git/index")).unwrap();
    let status = fixture_git(&fixture, &["status", "--porcelain", "--ignored"]);
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Could not prepare or save this chat's Git worktree.")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.contains("fatal:") && text.contains("Not a directory")),
        "original Git diagnostic must be visible: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text == "Effective working path: Not ready")
    );
    assert!(texts.iter().any(|text| text == "New chat · not sent"));
    assert!(
        !texts
            .iter()
            .any(|text| text == "Shared · isolation unavailable"
                || text == "You"
                || text.starts_with("Turn 1:"))
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
    assert!(
        !fixture.root().join("pi-started").exists(),
        "blocked Send must not start Pi"
    );
    assert_eq!(
        std::fs::read(fixture.project_dir().join(".git/index")).unwrap(),
        index
    );
    assert_eq!(
        fixture_git(&fixture, &["status", "--porcelain", "--ignored"]),
        status
    );
    std::fs::remove_file(&obstruction).unwrap();
    let retry = vctx
        .debug_bounds("retry-working-context")
        .expect("recover without losing this chat's draft");
    vctx.simulate_click(retry.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|text| text == &format!("Turn 1: Keep this retry draft | disposable SPI-008 fixture; safe to delete | cwd={}", cwd.display())), "{texts:?}");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    eprintln!(
        "SPI018 real Git worktree-add failure: original fatal/Not a directory visible; no Pi launch/message/Shared fallback; same draft retried successfully in isolated cwd={}",
        cwd.display()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi018_broken_git_or_corrupt_head_is_not_an_unborn_shared_repo(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    for variant in [
        "missing-interpreter",
        "relative-missing-interpreter",
        "dangling-git",
        "non-executable",
        "corrupt-head",
        "verbose-worktree-error",
    ] {
        let fixture = DisposableFixture::create();
        dirty_git_fixture(&fixture);
        install_chat_pi(&fixture, "success");
        let (launch, git) = if variant == "relative-missing-interpreter" {
            (
                spi018_relative_git_launch(&fixture, &fixture.project_dir(), "spi018-relative-git"),
                fixture.project_dir().join("spi018-relative-git/git"),
            )
        } else {
            (
                isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string()),
                fixture.root().join("bin/git"),
            )
        };
        let expected = match variant {
            "dangling-git" => {
                std::fs::remove_file(&git).unwrap();
                std::os::unix::fs::symlink(fixture.root().join("absent-git"), &git).unwrap();
                "No such file or directory"
            }
            "missing-interpreter" | "relative-missing-interpreter" | "non-executable" => {
                std::fs::remove_file(&git).unwrap();
                std::fs::write(&git, "#!/missing/spi018/interpreter\n").unwrap();
                std::fs::set_permissions(
                    &git,
                    std::fs::Permissions::from_mode(if variant == "non-executable" {
                        0o644
                    } else {
                        0o755
                    }),
                )
                .unwrap();
                if variant == "non-executable" {
                    "Permission denied"
                } else {
                    "No such file or directory"
                }
            }
            "corrupt-head" => {
                std::fs::write(
                    fixture.project_dir().join(".git/refs/heads/fixture"),
                    "ffffffffffffffffffffffffffffffffffffffff\n",
                )
                .unwrap();
                "Needed a single revision"
            }
            _ => {
                std::fs::remove_file(&git).unwrap();
                // Only substitute Git's executable boundary. All discovery and
                // HEAD reads use real Git; only actual worktree add is rejected.
                std::fs::write(&git, r#"#!/usr/bin/python3
import os, sys
if 'worktree' in sys.argv and 'add' in sys.argv:
    sys.stderr.write('fatal: SPI018 controlled worktree creation error\n' + 'bounded diagnostic\n' * 10000)
    sys.exit(73)
os.execv('/usr/bin/git', ['/usr/bin/git'] + sys.argv[1:])
"#).unwrap();
                std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
                "fatal: SPI018 controlled worktree creation error"
            }
        };
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|text| text
                .starts_with("Could not prepare or save this chat's Git worktree.")
                && text.contains(expected)),
            "{variant}: {texts:?}"
        );
        assert!(texts.iter().any(|text| text == "New chat · not sent"));
        assert!(
            !texts
                .iter()
                .any(|text| text == "Shared · isolation unavailable" || text == "You")
        );
        assert!(!fixture.root().join("pi-started").exists());
        assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        assert!(
            composer.bottom() < gpui::px(640.),
            "diagnostics must not push draft out of window: {composer:?}"
        );
        if variant == "verbose-worktree-error" {
            let diagnostic = texts.iter().find(|text| text.contains(expected)).unwrap();
            assert!(diagnostic.ends_with("[Git output truncated]"));
            assert!(diagnostic.len() < 66000);
        }
        eprintln!(
            "SPI018 unexpected {variant}: original diagnostic {expected:?}; blocked/no Pi launch; draft kept"
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

const SPI018_INSPECT: &str = r#"
import json, os
from pathlib import Path
print('SPI016 snapshot: ' + json.dumps({'cwd': os.getcwd(), 'marker': Path('MARKER.txt').read_text()}))
"#;

#[gpui::test]
#[ignore = "requires actual locally installed Pi; isolated loopback provider, no credentials"]
async fn spi018_actual_pi_shared_cases_and_worktree_failure_never_launches(
    cx: &mut TestAppContext,
) {
    use std::io::BufRead;
    use std::os::unix::fs::PermissionsExt;
    struct Provider(std::process::Child);
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut provider = Provider(
        std::process::Command::new("/usr/bin/python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi016_provider.py"
            ))
            .arg(SPI018_INSPECT)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    std::io::BufReader::new(provider.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port: u16 = port.trim().parse().unwrap();
    let pi = simple_pi_ide::pi_probe::discover_pi().expect("actual Pi installed on PATH");
    let version = std::process::Command::new(&pi)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    for variant in [
        "missing-git",
        "plain",
        "unborn",
        "relative-git",
        "worktree-failure",
    ] {
        let fixture = DisposableFixture::create();
        assert!(fixture.is_isolated_from_personal_state());
        match variant {
            "missing-git" | "relative-git" | "worktree-failure" => {
                dirty_git_fixture(&fixture);
            }
            "unborn" => {
                fixture_git(&fixture, &["init", "-b", "unborn-fixture"]);
            }
            _ => {}
        }
        let obstruction = fixture.project_dir().join(".git/worktrees");
        if variant == "worktree-failure" {
            std::fs::write(&obstruction, "force real Git failure").unwrap();
        }
        let bin = fixture.root().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // PATH contains only disposable links to necessary installed tools. In
        // the missing-Git variant there is truly no Git executable on PATH.
        for (name, target) in [
            ("node", "/opt/homebrew/bin/node"),
            ("bash", "/bin/bash"),
            ("sh", "/bin/sh"),
        ] {
            std::os::unix::fs::symlink(target, bin.join(name)).unwrap();
        }
        let receipt = fixture.root().join("pi-started");
        std::fs::write(
            bin.join("pi"),
            format!(
                r#"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
Path({receipt:?}).write_text(json.dumps({{'cwd': os.getcwd(), 'pid': os.getpid()}}))
os.execv({pi:?}, [{pi:?}] + sys.argv[1:])
"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let launch = if matches!(variant, "relative-git" | "worktree-failure") {
            spi018_relative_git_launch(&fixture, &fixture.project_dir(), "spi018-relative-git")
        } else {
            isolated_pi_environment(&fixture, bin.clone().into_os_string())
        };
        if variant == "missing-git" {
            std::fs::remove_file(bin.join("git")).unwrap();
        }
        std::fs::write(fixture.root().join("pi-agent/settings.json"), r#"{"defaultProvider":"spi016-local","defaultModel":"fixture-filesystem","defaultProjectTrust":"ask"}"#).unwrap();
        std::fs::write(fixture.root().join("pi-agent/auth.json"), "{}").unwrap();
        std::fs::write(fixture.root().join("pi-agent/models.json"), serde_json::json!({"providers":{
            "spi016-local": {"baseUrl":format!("http://127.0.0.1:{port}/v1"),"api":"openai-completions",
            "apiKey":"fixture-not-a-secret","models":[{"id":"fixture-filesystem","reasoning":false,
            "input":["text"],"contextWindow":32768,"maxTokens":2048,
            "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}
        }}).to_string()).unwrap();
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let cwd = if variant == "relative-git" {
            let cwd = effective_path(cx, &window);
            assert_ne!(cwd, fixture.project_dir().canonicalize().unwrap());
            assert!(
                cwd.starts_with(
                    fixture
                        .root()
                        .canonicalize()
                        .unwrap()
                        .join("state/worktrees")
                )
            );
            cwd
        } else {
            fixture.project_dir().canonicalize().unwrap()
        };
        if variant == "worktree-failure" {
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let texts = read_a11y_texts(cx, *window);
            assert!(
                texts
                    .iter()
                    .any(|text| text.contains("fatal:") && text.contains("Not a directory")),
                "{texts:?}"
            );
            assert!(texts.iter().any(|text| text == "New chat · not sent"));
            assert!(
                !texts
                    .iter()
                    .any(|text| text == "Shared · isolation unavailable" || text == "You")
            );
            assert!(
                !receipt.exists(),
                "worktree failure must never start actual Pi"
            );
            assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
            eprintln!(
                "SPI018 actual-Pi launcher worktree failure: original error visible, draft kept, no process-start receipt or sent message"
            );
        } else {
            let texts = read_a11y_texts(cx, *window);
            if variant == "relative-git" {
                assert!(texts.iter().any(|text| text == "Isolated"), "{texts:?}");
                assert!(
                    !texts
                        .iter()
                        .any(|text| text == "Shared · isolation unavailable")
                );
            } else {
                assert!(
                    texts
                        .iter()
                        .any(|text| text == "Shared · isolation unavailable"),
                    "{texts:?}"
                );
                let expected_reason = match variant {
                    "missing-git" => "Git executable not found",
                    "unborn" => "This Git repository has no first commit",
                    _ => "This folder is not in a Git working copy",
                };
                assert!(
                    texts.iter().any(|text| text.starts_with(expected_reason)),
                    "{texts:?}"
                );
                assert!(!fixture.root().join("state/worktrees").exists());
            }
            assert!(
                texts
                    .iter()
                    .any(|text| text == &format!("Effective working path: {}", cwd.display()))
            );
            let snapshot = send_worktree_prompt(
                cx,
                &window,
                &mut vctx,
                "Inspect selected folder relative MARKER.txt and cwd",
            );
            assert_eq!(snapshot["cwd"], cwd.display().to_string());
            assert_eq!(
                snapshot["marker"],
                "disposable SPI-008 fixture; safe to delete"
            );
            eprintln!("SPI018 actual Pi {variant}: {snapshot}");
        }
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        if receipt.exists() {
            let started: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
            assert_eq!(
                unsafe { libc::kill(started["pid"].as_i64().unwrap() as libc::pid_t, 0) },
                -1,
                "closed fixture window reaps actual Pi"
            );
            assert_eq!(started["cwd"], cwd.display().to_string());
        }
        assert!(!fixture.root().join("pi-agent/trust.json").exists());
        assert!(!fixture.root().join("pi-agent/sessions").exists());
        assert_eq!(
            std::fs::read_to_string(fixture.root().join("pi-agent/auth.json")).unwrap(),
            "{}"
        );
    }
    eprintln!(
        "SPI018 actual Pi {} at {}; real bash tool/loopback model; disposable HOME/PATH/config, no inherited credentials; not remote model/auth quality or native-window/VoiceOver QA",
        String::from_utf8_lossy(&version.stdout).trim(),
        pi.display()
    );
}

#[gpui::test]
async fn spi018_relative_git_path_send_is_isolated_not_silently_shared(cx: &mut TestAppContext) {
    // Exact reviewer reproduction, plus an empty PATH segment (selected cwd).
    for relative in ["spi018-relative-git", ""] {
        let fixture = DisposableFixture::create();
        dirty_git_fixture(&fixture);
        install_chat_pi(&fixture, "success");
        let launch = spi018_relative_git_launch(&fixture, &fixture.project_dir(), relative);
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            fixture.root().join("pi-started").exists(),
            "exercise actual Send"
        );
        assert!(
            texts.iter().any(|text| text.starts_with("Turn 1:")),
            "prompt must reach external Pi fixture: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "Isolated"),
            "available Git must not be mistaken for missing: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| text == "Shared · isolation unavailable")
        );
        let cwd = effective_path(cx, &window);
        assert_ne!(cwd, fixture.project_dir().canonicalize().unwrap());
        assert!(
            cwd.starts_with(
                fixture
                    .root()
                    .canonicalize()
                    .unwrap()
                    .join("state/worktrees")
            )
        );
        assert!(texts.iter().any(|text| text == &format!("Turn 1: Keep this retry draft | disposable SPI-008 fixture; safe to delete | cwd={}", cwd.display())), "{texts:?}");
        assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
        eprintln!(
            "SPI018 relative PATH {relative:?}: Send completed in isolated cwd={}",
            cwd.display()
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi018_relative_git_path_survives_nested_project_to_root_cwd_change(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let (nested, head) = nested_git_fixture(&fixture);
    let relative = "spi018-relative-git";
    install_inspecting_pi(&fixture, SPI017_INSPECT);
    let launch = spi018_relative_git_launch(&fixture, &nested, relative);
    nested_chat_scenario(cx, &fixture, &nested, &head, launch).await;
}

#[gpui::test]
async fn spi018_unset_child_path_uses_native_git_lookup_not_shared(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let home = fixture.root().join("pi-home");
    std::fs::create_dir_all(&home).unwrap();
    // No global env mutation. Native Unix lookup can still find system Git.
    let launch = app_pi::PiLaunch::isolated(vec![("HOME".into(), home.into_os_string())]);
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|text| text == "Isolated"), "{texts:?}");
    assert!(
        !texts
            .iter()
            .any(|text| text == "Shared · isolation unavailable")
    );
    let cwd = effective_path(cx, &window);
    assert_ne!(cwd, fixture.project_dir().canonicalize().unwrap());
    // Pi's existing unset-PATH discovery is separate; don't claim a sent turn.
    click_send_and_assert(cx, &window, &mut vctx, "Pi executable not found.");
    eprintln!(
        "SPI018 unset PATH: native Git isolated cwd={}; Pi discovery separately reports missing Pi with draft retained",
        cwd.display()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

/// Failed readiness, rejected prompts, provider errors, and lost connections
/// must not leave the folder active. Both Sends use the actual UI controls and
/// production process adapter; only the external Pi executable is controlled.
#[gpui::test]
async fn spi019_failed_runs_release_folder_for_another_chat(cx: &mut TestAppContext) {
    for (outcome, expected) in [
        ("missing", "Pi executable not found."),
        ("no-model", "Pi has no usable configured provider/model."),
        ("reject", "Pi did not accept the prompt."),
        ("provider-error", "Pi could not complete the response."),
        ("exit", "Pi stopped or returned an invalid response."),
    ] {
        let fixture = DisposableFixture::create();
        if outcome == "no-model" {
            install_readiness_pi(&fixture, outcome);
        } else if outcome != "missing" {
            install_chat_pi(&fixture, outcome);
        }
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        for chat in 0..2 {
            if chat == 1 {
                let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
                vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
                settle_for_a11y(cx, &mut vctx);
                let composer = vctx.debug_bounds("chat-composer").unwrap();
                vctx.simulate_click(composer.center(), gpui::Modifiers::none());
                vctx.simulate_input("Other chat retry");
                settle_for_a11y(cx, &mut vctx);
            }
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let texts = read_a11y_texts(cx, *window);
            assert!(
                texts.iter().any(|text| text.starts_with(expected)),
                "{outcome}, chat {chat}: {texts:?}"
            );
            assert!(vctx.debug_bounds("shared-run-warning").is_none());
        }
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

// SPI-020: all owned Send/RPC/transcript components are real. Native SPI-020
// separately asserts each delayed render before releasing the next event;
// this backend runner also covers snapshot compatibility and transport errors.
#[gpui::test]
async fn spi020_send_keeps_streamed_text_once_and_previous_turn_on_failure(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    for mode in ["wire", "snapshots", "blocks"] {
        for failure in ["provider", "exit", "malformed"] {
            let fixture = DisposableFixture::create();
            let bin = fixture.root().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let script = include_str!("support/spi020_rpc.py").replace(
                "os.environ['SPI020_CONTROL_DIR']",
                &format!("{:?}", fixture.root().to_str().unwrap()),
            );
            std::fs::write(bin.join("pi"), script).unwrap();
            std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
            if mode == "snapshots" {
                std::fs::write(fixture.root().join("snapshot-mode"), "").unwrap();
            }
            if mode == "blocks" {
                std::fs::write(fixture.root().join("blocks-mode"), "").unwrap();
            }
            let first_answer = if mode == "blocks" {
                "First second \nthird."
            } else {
                "First second third."
            };
            if failure != "provider" {
                std::fs::write(fixture.root().join("error-mode"), failure).unwrap();
            }
            // No timed sleeps in backend checks. Native checks hold these gates
            // until the actual preceding text is visible via macOS accessibility.
            for name in [
                "1-chunk-1",
                "1-chunk-2",
                "1-chunk-3",
                "1-end",
                "1-settle",
                "2-chunk-1",
                "2-chunk-2",
                "2-end",
                "2-settle",
            ] {
                std::fs::write(fixture.root().join(name), "").unwrap();
            }
            let launch = isolated_pi_environment(&fixture, bin.into_os_string());
            let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let visible = read_a11y_texts(cx, *window);
            assert_eq!(
                visible.iter().filter(|text| *text == first_answer).count(),
                1,
                "{visible:?}"
            );
            assert!(
                visible.iter().any(|text| text == "Pi response complete."),
                "{visible:?}"
            );
            let composer = vctx.debug_bounds("chat-composer").unwrap();
            vctx.simulate_click(composer.center(), gpui::Modifiers::none());
            vctx.simulate_input("Second prompt fails");
            settle_for_a11y(cx, &mut vctx);
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let visible = read_a11y_texts(cx, *window);
            for text in [
                "Keep this retry draft",
                first_answer,
                "Second prompt fails",
                "Error partial.",
            ] {
                assert_eq!(
                    visible.iter().filter(|value| *value == text).count(),
                    1,
                    "{failure}/{mode}: {visible:?}"
                );
            }
            let expected = if failure == "provider" {
                "Pi could not complete the response."
            } else {
                "Pi stopped or returned an invalid response."
            };
            assert!(
                visible.iter().any(|text| text.starts_with(expected)),
                "{visible:?}"
            );
            assert!(
                !visible.iter().any(|text| text.contains("STALE-SPI020")
                    || text.contains("SPI020-secret-diagnostic")),
                "{visible:?}"
            );
            assert!(
                !visible
                    .iter()
                    .any(|text| text == "Pi response complete." || text == "Running…"),
                "{visible:?}"
            );
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
async fn spi021_send_expands_full_tool_arguments_output_error_and_exposed_progress(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = include_str!("support/spi021_rpc.py").replace(
        "os.environ['SPI021_CONTROL_DIR']",
        &format!("{:?}", fixture.root().to_str().unwrap()),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    for gate in ["progress", "finish", "settle"] {
        std::fs::write(fixture.root().join(gate), "").unwrap();
    }
    let launch = isolated_pi_environment(&fixture, bin.into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    for expected in [
        "Before tools",
        "bash · Completed",
        "bash · Error",
        "After tools",
        "Expand bash tool long",
        "Expand bash tool fail",
    ] {
        assert!(
            visible.iter().any(|text| text == expected),
            "missing {expected}: {visible:?}"
        );
    }
    assert!(
        !visible
            .iter()
            .any(|text| text.contains("OUTPUT-END") || text.contains("ARGS-END")),
        "details must default collapsed"
    );
    for (selector, label) in [("tool-toggle-3", "fail"), ("tool-toggle-2", "long")] {
        let transcript = vctx.debug_bounds("chat-transcript").unwrap();
        vctx.simulate_event(gpui::ScrollEvent {
            position: transcript.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(
                gpui::px(0.),
                gpui::px(if label == "fail" { -10000. } else { 10000. }),
            )),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        settle_for_a11y(cx, &mut vctx);
        // The composer now includes the Pi selections strip. Scroll the tool
        // itself into the visible transcript instead of assuming its bounds
        // fit after jumping to an edge (clipped bounds are still discoverable).
        for _ in 0..12 {
            let viewport = vctx.debug_bounds("chat-transcript").unwrap();
            let target = vctx.debug_bounds(selector).expect(label).center();
            if target.y >= viewport.top() && target.y < viewport.bottom() {
                break;
            }
            vctx.simulate_event(gpui::ScrollEvent {
                position: viewport.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(
                    gpui::px(0.),
                    gpui::px(if target.y >= viewport.bottom() {
                        -30.
                    } else {
                        30.
                    }),
                )),
                modifiers: gpui::Modifiers::none(),
                touch_phase: gpui::TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            });
            settle_for_a11y(cx, &mut vctx);
        }
        let bounds = vctx.debug_bounds(selector).expect(label);
        assert!(
            vctx.debug_bounds("chat-transcript")
                .unwrap()
                .contains(&bounds.center()),
            "tool must be visible before click"
        );
        vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
    }
    let visible = read_a11y_texts(cx, *window);
    let output = (0..120)
        .map(|i| format!("SPI021 line {i:03} {}", "safe-output-".repeat(8)))
        .collect::<Vec<_>>()
        .join("\n")
        + "\nOUTPUT-END";
    let args = serde_json::to_string_pretty(&serde_json::json!({"command":"printf harmless-output", "fixture": "argument-".repeat(80) + "ARGS-END"})).unwrap();
    for expected in [
        args.as_str(),
        output.as_str(),
        "SPI021 deliberate harmless failure\nCommand exited with code 7",
        "SPI021 exposed progress: first batch",
        "SPI021 exposed progress: last batch",
    ] {
        assert_eq!(
            visible
                .iter()
                .filter(|text| text.as_str() == expected)
                .count(),
            1,
            "missing or duplicate {expected}: {visible:?}"
        );
    }
    assert!(!visible.iter().any(|text| text.contains("STALE-SPI021")
        || text.contains("SPI021-INTERNAL")
        || text.contains("SPI021-INCOMPLETE")));
    let before = visible.iter().position(|t| t == "Before tools").unwrap();
    let long = visible
        .iter()
        .position(|t| t == "bash · Completed")
        .unwrap();
    let fail = visible.iter().position(|t| t == "bash · Error").unwrap();
    let after = visible.iter().position(|t| t == "After tools").unwrap();
    assert!(
        before < long && long < fail && fail < after,
        "ordered transcript: {visible:?}"
    );
    // Keyboard disclosure must preserve full data after collapsing/reopening.
    let toggle = vctx.debug_bounds("tool-toggle-2").unwrap();
    vctx.simulate_click(toggle.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(!read_a11y_texts(cx, *window).iter().any(|t| t == &output));
    vctx.simulate_keystrokes("enter");
    vctx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    settle_for_a11y(cx, &mut vctx);
    assert!(read_a11y_texts(cx, *window).iter().any(|t| t == &output));
}

#[gpui::test]
async fn spi021_interrupted_invalid_or_oversized_tool_keeps_inspectable_partial_content(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    for failure in ["exit", "malformed", "mismatched", "settled", "limit"] {
        let fixture = DisposableFixture::create();
        let bin = fixture.root().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = include_str!("support/spi021_rpc.py").replace(
            "os.environ['SPI021_CONTROL_DIR']",
            &format!("{:?}", fixture.root().to_str().unwrap()),
        );
        std::fs::write(bin.join("pi"), script).unwrap();
        std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(fixture.root().join("failure-mode"), failure).unwrap();
        for gate in ["progress", "finish"] {
            std::fs::write(fixture.root().join(gate), "").unwrap();
        }
        let launch = isolated_pi_environment(&fixture, bin.into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible
                .iter()
                .any(|t| t == "bash · Incomplete (no final tool result)"),
            "{failure}: {visible:?}"
        );
        let error = if failure == "limit" {
            "Pi transcript exceeded the in-memory safety limit"
        } else {
            "Pi stopped or returned an invalid response."
        };
        assert!(
            visible.iter().any(|t| t.starts_with(error)),
            "{failure}: {visible:?}"
        );
        assert!(!visible.iter().any(|t| t == "Running…"
            || t == "Pi response complete."
            || t.contains("UNVALIDATED-SPI021")));
        let transcript = vctx.debug_bounds("chat-transcript").unwrap();
        vctx.simulate_event(gpui::ScrollEvent {
            position: transcript.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-10000.))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        settle_for_a11y(cx, &mut vctx);
        let toggle = vctx.debug_bounds("tool-toggle-2").unwrap();
        vctx.simulate_click(toggle.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible
                .iter()
                .any(|t| t == "SPI021 exposed progress: first batch")
        );
        assert!(visible.iter().any(|t| t.ends_with("ARGS-END\"\n}")));
        assert!(!visible.iter().any(|t| t.contains("SPI021-INTERNAL")));
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi021_interleaved_tools_keep_call_identity_and_inspectable_nontext_content(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = r#"#!/usr/bin/python3
import json, sys, os, uuid
session_id = str(uuid.uuid4())
identity = {'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}
def emit(v): print(json.dumps(v), flush=True)
model = {'provider': 'fixture', 'id': 'interleaved'}
for line in sys.stdin:
    r = json.loads(line)
    data = {**identity, 'model':model, 'thinkingLevel': 'off'} if r['type'] == 'get_state' else ({'levels':['off']} if r['type'] == 'get_available_thinking_levels' else {'models':[model]})
    emit({'id':r['id'], 'type':'response', 'command':r['type'], 'success':True, 'data':data})
    if r['type'] != 'prompt': continue
    emit({'type':'tool_execution_start','toolCallId':'outer','toolName':'one','args':{'choice':'first'}})
    emit({'type':'tool_execution_start','toolCallId':'inner','toolName':'two','args':{'choice':'second'}, 'parentToolCallId':'outer'})
    emit({'type':'tool_execution_update','toolCallId':'inner','toolName':'two','args':{'choice':'second'},'partialResult':{'content':[{'type':'text','text':'Second tool progress'}]}})
    emit({'type':'tool_execution_end','toolCallId':'inner','toolName':'two','isError':True,'result':{'content':[{'type':'text','text':'Second tool rejected'}]}})
    emit({'type':'tool_execution_end','toolCallId':'outer','toolName':'one','isError':False,'result':{'content':[{'type':'image','mimeType':'image/png','data':'iVBORw0KGgo='}], 'details':{'summary':'PRIVATE-SPI021'}}})
    emit({'type':'tool_execution_start','toolCallId':'empty','toolName':'three','args':{}})
    emit({'type':'tool_execution_end','toolCallId':'empty','toolName':'three','isError':False,'result':{'content':None}})
    emit({'type':'tool_execution_start','toolCallId':'outer','toolName':'one','args':{'choice':'retry'}})
    emit({'type':'tool_execution_end','toolCallId':'outer','toolName':'one','isError':False,'result':{'content':[{'type':'text','text':'Reused ID result'}]}})
    emit({'type':'agent_settled','aborted':False})
"#;
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let launch = isolated_pi_environment(&fixture, bin.into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    let outer = visible.iter().position(|t| t == "one · Completed").unwrap();
    let inner = visible.iter().position(|t| t == "two · Error").unwrap();
    let empty = visible
        .iter()
        .position(|t| t == "three · Completed")
        .unwrap();
    assert!(
        outer < inner && inner < empty,
        "call-start order, not result completion order: {visible:?}"
    );
    assert!(
        !visible
            .iter()
            .any(|t| t.contains("Second tool rejected") || t.contains("iVBOR"))
    );
    for selector in [
        "tool-toggle-4",
        "tool-toggle-3",
        "tool-toggle-2",
        "tool-toggle-1",
    ] {
        let transcript = vctx.debug_bounds("chat-transcript").unwrap();
        let target = vctx.debug_bounds(selector).unwrap();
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
        let bounds = vctx.debug_bounds(selector).unwrap();
        assert!(
            transcript.contains(&bounds.center()),
            "disclosure reachable by scrolling: {bounds:?} in {transcript:?}"
        );
        vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
    }
    let visible = read_a11y_texts(cx, *window);
    for value in [
        "Second tool rejected",
        "Second tool progress",
        "Reused ID result",
        "(No content returned by Pi)",
    ] {
        assert!(visible.iter().any(|t| t == value), "{visible:?}");
    }
    let image = serde_json::to_string_pretty(
        &serde_json::json!({"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="}),
    )
    .unwrap();
    assert!(
        visible.iter().any(|t| t == &image),
        "non-text data remains inspectable, not an invented image summary"
    );
    assert!(!visible.iter().any(|t| t.contains("PRIVATE-SPI021")));
}

/// The same production Send/project-header/chat-row paths used by native
/// SPI-022. Gates are pre-released here so the backend executor can settle;
/// native_spi022.py separately asserts every concurrent intermediate render.
#[gpui::test]
async fn spi022_project_and_chat_navigation_keep_completed_or_failed_output_with_its_chat(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    for fail_b in [false, true] {
        let fixture = DisposableFixture::create();
        let bin = fixture.root().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = include_str!("support/spi022_rpc.py").replace(
            "os.environ['SPI022_CONTROL_DIR']",
            &format!("{:?}", fixture.root().to_str().unwrap()),
        );
        std::fs::write(bin.join("pi"), script).unwrap();
        std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let a = fixture.root().join("project-a");
        let b = fixture.root().join("project-b");
        for path in [&a, &b] {
            std::fs::create_dir_all(path).unwrap();
            std::fs::write(
                fixture.root().join(format!(
                    "{}-startup",
                    path.file_name().unwrap().to_str().unwrap()
                )),
                "",
            )
            .unwrap();
        }
        for owner in ["A", "B"] {
            for gate in ["chunk-1", "chunk-2", "chunk-3", "end", "settle"] {
                std::fs::write(fixture.root().join(format!("{owner}-{gate}")), "").unwrap();
            }
        }
        if fail_b {
            std::fs::write(fixture.root().join("fail-B"), "").unwrap();
        }
        let state = fixture.root().join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("projects.json"),
            serde_json::json!([
                {"name":"project-a", "path":a},
                {"name":"project-b", "path":b}
            ])
            .to_string(),
        )
        .unwrap();
        let launch = isolated_pi_environment(&fixture, bin.into_os_string());
        let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
        let window = task.await.unwrap();
        let mut vctx = VisualTestContext::from_window(*window, cx);
        for (project, owner) in [("project-entry-0", "A"), ("project-entry-1", "B")] {
            click_sidebar_item(cx, &mut vctx, project);
            settle_for_a11y(cx, &mut vctx);
            let new_chat = vctx
                .debug_bounds(if owner == "A" {
                    "new-chat-project-0"
                } else {
                    "new-chat-project-1"
                })
                .unwrap();
            vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let composer = vctx.debug_bounds("chat-composer").unwrap();
            vctx.simulate_click(composer.center(), gpui::Modifiers::none());
            vctx.simulate_input(&format!("SPI022 run {owner}"));
            settle_for_a11y(cx, &mut vctx);
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
        }
        for _ in 0..2 {
            for (selector, owner, other) in [
                ("project-entry-0", "A", "B"),
                ("unsent-chat-1", "B", "A"),
                ("unsent-chat-0", "A", "B"),
                ("project-entry-1", "B", "A"),
            ] {
                click_sidebar_item(cx, &mut vctx, selector);
                settle_for_a11y(cx, &mut vctx);
                // Header navigation also toggles visibility. Restore expanded
                // rows so the next step can exercise chat-row navigation.
                let hidden_row = match selector {
                    "project-entry-0" => Some("unsent-chat-0"),
                    "project-entry-1" => Some("unsent-chat-1"),
                    _ => None,
                };
                if hidden_row.is_some_and(|row| vctx.debug_bounds(row).is_none()) {
                    click_sidebar_item(cx, &mut vctx, selector);
                    settle_for_a11y(cx, &mut vctx);
                }
                let visible = read_a11y_texts(cx, *window);
                let answer = format!("{owner}-first {owner}-second {owner}-last.");
                assert_eq!(
                    visible.iter().filter(|text| **text == answer).count(),
                    1,
                    "{visible:?}"
                );
                assert!(
                    visible.contains(&format!("SPI022 run {owner}")),
                    "{visible:?}"
                );
                assert!(
                    !visible.contains(&format!("SPI022 run {other}")),
                    "{visible:?}"
                );
                assert!(
                    !visible
                        .iter()
                        .any(|text| text.starts_with(&format!("{other}-first"))),
                    "{visible:?}"
                );
                let failed = owner == "B" && fail_b;
                assert_eq!(
                    visible.iter().any(|text| text == "Pi response complete."),
                    !failed,
                    "{visible:?}"
                );
                assert_eq!(visible.iter().any(|text| text.starts_with("Pi stopped or returned an invalid response.")), failed, "{visible:?}");
                assert!(
                    !visible
                        .iter()
                        .any(|text| text.starts_with("Running ·")
                            || text.starts_with("Checking Pi ·")),
                    "settled runs must have no activity indicator: {visible:?}"
                );
            }
        }
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

/// SPI-024: GPUI's deterministic executor drains blocking background I/O to
/// completion, so pending cancellation is driven by native_spi024.py instead.
/// These production Send tests cover normal completion and unsolicited/stale
/// aborted events; neither may be falsely reported as a confirmed user stop.
#[gpui::test]
async fn spi024_only_requested_confirmed_aborts_report_a_stopped_run(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    for unsolicited_abort in [false, true] {
        let fixture = DisposableFixture::create();
        let bin = fixture.root().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = include_str!("support/spi024_rpc.py").replace(
            "os.environ['SPI024_CONTROL_DIR']",
            &format!("{:?}", fixture.root().to_str().unwrap()),
        );
        std::fs::write(bin.join("pi"), script).unwrap();
        std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
        for gate in ["chunk", "end", "settle"] {
            std::fs::write(fixture.root().join(format!("A-t1-{gate}")), "").unwrap();
        }
        if unsolicited_abort {
            std::fs::write(fixture.root().join("unsolicited-abort"), "").unwrap();
        }
        let launch = isolated_pi_environment(&fixture, bin.into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible
                .iter()
                .any(|t| t == "SPI024 sentinel A partial A output"),
            "{visible:?}"
        );
        assert_eq!(
            visible.iter().any(|t| t == "Pi response complete."),
            !unsolicited_abort,
            "{visible:?}"
        );
        assert_eq!(
            visible
                .iter()
                .any(|t| t.starts_with("Pi could not complete the response.")),
            unsolicited_abort,
            "{visible:?}"
        );
        assert!(
            !visible
                .iter()
                .any(|t| t.starts_with("Run stopped.") || t.starts_with("Stopping")),
            "{visible:?}"
        );
        assert!(vctx.debug_bounds("stop-run").is_none());
        // Escape on an idle/failed chat cannot manufacture a confirmed stop.
        vctx.simulate_keystrokes("escape");
        settle_for_a11y(cx, &mut vctx);
        assert!(
            !read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.starts_with("Run stopped."))
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

// SPI-026 substitutes only Pi's executable boundary. All assertions inspect
// the production composer/a11y tree or the external prompt-delivery inbox.
fn install_spi026_profile(fixture: &DisposableFixture, profile: serde_json::Value) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(fixture.root().join("profile.json"), profile.to_string()).unwrap();
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        r#"#!/usr/bin/python3
import json, sys
import os, uuid
session_id = str(uuid.uuid4())
identity = {{'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}}
from pathlib import Path
root = Path({root:?})
profile = json.loads((root / 'profile.json').read_text())
for line in sys.stdin:
    r = json.loads(line)
    kind = r['type']
    data = {{'get_state': dict(profile['state'], **identity), 'get_available_models': {{'models': profile['models']}},
             'get_available_thinking_levels': {{'levels': profile['levels']}}}}.get(kind)
    if kind == 'prompt':
        (root / 'inbox.json').write_text(json.dumps({{'message': r['message'], 'state': profile['state']}}))
        data = {{'disposition': 'started'}}
    response = {{'id': r['id'], 'type': 'response', 'command': kind, 'success': True, 'data': data}}
    if profile.get('broken') and kind == 'get_available_thinking_levels':
        response['data'] = {{'levels': [{{'secret': 'SPI026-private-diagnostic'}}]}}
    print(json.dumps(response), flush=True)
    if kind == 'prompt': print(json.dumps({{'type': 'agent_settled', 'aborted': False}}), flush=True)
"#,
        root = fixture.root().to_str().unwrap(),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn spi026_profile() -> serde_json::Value {
    serde_json::json!({
        "state": {"model": {"provider":"profile-provider", "id":"distinct-default"}, "thinkingLevel":"high"},
        "models": [{"provider":"profile-provider", "id":"other-option"},
                   {"provider":"profile-provider", "id":"distinct-default"}],
        "levels": ["off", "high"]
    })
}

#[gpui::test]
async fn spi026_new_chat_inspects_pi_defaults_and_send_shows_actual_revalidated_session(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let initial = read_a11y_texts(cx, *window);
    for expected in [
        "Next prompt model: profile-provider/distinct-default",
        "Next thinking: high",
    ] {
        assert!(initial.iter().any(|t| t == expected), "{initial:?}");
    }
    assert!(!fixture.root().join("inbox.json").exists());
    vctx.simulate_keystrokes("cmd-i");
    settle_for_a11y(cx, &mut vctx);
    let offered = read_a11y_texts(cx, *window);
    for expected in [
        "Available models (Pi)",
        "profile-provider/other-option",
        "profile-provider/distinct-default",
        "Available thinking levels (Pi)",
        "off",
        "high",
    ] {
        assert!(offered.iter().any(|t| t == expected), "{offered:?}");
    }
    assert!(!offered.iter().any(|t| t.contains("Recommended")));
    // Change the external profile, not an IDE picker. Send must report the
    // session it actually starts, rather than keep its earlier preview label.
    let mut profile = spi026_profile();
    profile["state"]["model"]["id"] = serde_json::json!("other-option");
    profile["state"]["thinkingLevel"] = serde_json::json!("off");
    install_spi026_profile(&fixture, profile.clone());
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let after = read_a11y_texts(cx, *window);
    for expected in [
        "Next prompt model: profile-provider/other-option",
        "Next thinking: off",
        "Pi response complete.",
    ] {
        assert!(after.iter().any(|t| t == expected), "{after:?}");
    }
    let inbox: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture.root().join("inbox.json")).unwrap()).unwrap();
    assert_eq!(
        inbox,
        serde_json::json!({"message":"Keep this retry draft", "state":profile["state"]})
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi026_missing_model_or_thinking_never_substitutes_or_delivers_the_draft(
    cx: &mut TestAppContext,
) {
    for missing in ["model", "thinking", "malformed"] {
        let fixture = DisposableFixture::create();
        let mut profile = spi026_profile();
        match missing {
            "model" => {
                profile["models"].as_array_mut().unwrap().pop();
            }
            "thinking" => {
                profile["levels"] = serde_json::json!(["off"]);
            }
            _ => {
                profile["broken"] = serde_json::json!(true);
            }
        }
        install_spi026_profile(&fixture, profile);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let initial = read_a11y_texts(cx, *window);
        let expected = match missing {
            "model" => "Next prompt model unavailable: profile-provider/distinct-default",
            "thinking" => "Next thinking unavailable: high",
            _ => "Pi defaults unavailable",
        };
        assert!(
            initial.iter().any(|t| t.starts_with(expected)),
            "{initial:?}"
        );
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let after = read_a11y_texts(cx, *window);
        assert!(after.iter().any(|t| t.starts_with(expected)), "{after:?}");
        assert!(
            after.iter().any(|t| t == "Keep this retry draft"),
            "{after:?}"
        );
        assert!(
            !after
                .iter()
                .any(|t| t == "Next prompt model: profile-provider/other-option"
                    || t == "Next thinking: off"
                    || t.contains("SPI026-private-diagnostic"))
        );
        assert!(
            !fixture.root().join("inbox.json").exists(),
            "unavailable must not deliver"
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi026_choices_are_keyboard_inspectable_without_changing_defaults(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let mut profile = spi026_profile();
    let offered = profile["models"].as_array_mut().unwrap();
    for index in 0..18 {
        offered.push(
            serde_json::json!({"provider":"profile-provider", "id":format!("extra-{index}")}),
        );
    }
    install_spi026_profile(&fixture, profile);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    // Read-only diagnostics remain available without a footer disclosure.
    vctx.simulate_keystrokes("cmd-i");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Pi available choices")
    );
    vctx.simulate_keystrokes("end");
    settle_for_a11y(cx, &mut vctx);
    let viewport = vctx.debug_bounds("pi-choices").unwrap();
    let last = vctx.debug_bounds("pi-choice-23").unwrap();
    assert!(
        viewport.contains(&last.center()),
        "End exposes final offered level: {last:?}, {viewport:?}"
    );
    vctx.simulate_keystrokes("home");
    settle_for_a11y(cx, &mut vctx);
    let first = vctx.debug_bounds("pi-choice-0").unwrap();
    assert!(
        viewport.contains(&first.center()),
        "Home exposes model header"
    );
    for expected in [
        "Next prompt model: profile-provider/distinct-default",
        "Next thinking: high",
        "Keep this retry draft",
    ] {
        assert!(read_a11y_texts(cx, *window).iter().any(|t| t == expected));
    }
    assert!(!fixture.root().join("inbox.json").exists());
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi027_picker_applies_available_model_to_prompt_and_labels_response(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi027_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let picker = vctx
        .debug_bounds("choose-next-model")
        .expect("composer must offer a model picker");
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let option = vctx.debug_bounds("model-option-1").unwrap();
    vctx.simulate_click(option.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next prompt model: spi027-local/next-model")
    );
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let after = read_a11y_texts(cx, *window);
    assert!(
        !after.iter().any(|text| text.starts_with("Pi · ")),
        "answer headers show only Pi, not model/thinking metadata"
    );
    assert!(after.iter().any(|t| t == "Pi"), "{after:?}");
    let inbox: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("Keep this retry draft-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(inbox["model"], "next-model");
    assert_eq!(inbox["prompt"], "Keep this retry draft");
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

fn install_spi027_boundary(fixture: &DisposableFixture) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = include_str!("support/spi027_rpc.py").replace(
        "os.environ['SPI027_CONTROL_DIR']",
        &format!("{:?}", fixture.root().to_str().unwrap()),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(fixture.root().join("Keep this retry draft-release"), "").unwrap();
}

#[gpui::test]
async fn spi027_unavailable_or_rejected_next_model_retains_draft_without_delivery(
    cx: &mut TestAppContext,
) {
    for failure in ["remove-model", "reject-model"] {
        let fixture = DisposableFixture::create();
        install_spi027_boundary(&fixture);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let picker = vctx.debug_bounds("choose-next-model").unwrap();
        vctx.simulate_click(picker.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let option = vctx.debug_bounds("model-option-1").unwrap();
        vctx.simulate_click(option.center(), gpui::Modifiers::none());
        std::fs::write(fixture.root().join(failure), "").unwrap();
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible.iter().any(|t| t == "Keep this retry draft"),
            "{failure}: {visible:?}"
        );
        assert!(
            visible
                .iter()
                .any(|t| t.contains("Pi has no usable configured provider/model")),
            "{visible:?}"
        );
        assert!(
            !fixture
                .root()
                .join("Keep this retry draft-request.json")
                .exists()
        );
        // Retry the same captured choice after the external cause is fixed.
        std::fs::remove_file(fixture.root().join(failure)).unwrap();
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let inbox: serde_json::Value = serde_json::from_slice(
            &std::fs::read(fixture.root().join("Keep this retry draft-request.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(inbox["model"], "next-model");
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "Pi response complete.")
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi027_keyboard_browses_long_pi_catalog_and_only_confirm_changes_next_model(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let mut profile = spi026_profile();
    for index in 0..20 {
        profile["models"].as_array_mut().unwrap().push(
            serde_json::json!({"provider":"profile-provider", "id":format!("extra-{index}")}),
        );
    }
    install_spi026_profile(&fixture, profile);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("shift-tab shift-tab space tab end");
    settle_for_a11y(cx, &mut vctx);
    let viewport = vctx.debug_bounds("model-picker").unwrap();
    let last = vctx.debug_bounds("model-option-21").unwrap();
    assert!(
        viewport.contains(&last.center()),
        "last option visible: {last:?}, {viewport:?}"
    );
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next prompt model: profile-provider/distinct-default")
    );
    vctx.simulate_keystrokes("home");
    settle_for_a11y(cx, &mut vctx);
    assert!(viewport.contains(&vctx.debug_bounds("model-option-0").unwrap().center()));
    vctx.simulate_keystrokes("end enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next prompt model: profile-provider/extra-19")
    );
    assert!(!fixture.root().join("inbox.json").exists());
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Keep this retry draft")
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi027_rejected_model_on_retained_chat_retries_without_losing_conversation(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi027_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Pi response complete.")
    );
    let picker = vctx.debug_bounds("choose-next-model").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let option = vctx.debug_bounds("model-option-1").unwrap();
    vctx.simulate_click(option.center(), gpui::Modifiers::none());
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("SPI027 retry");
    std::fs::write(fixture.root().join("retry-release"), "").unwrap();
    std::fs::write(fixture.root().join("reject-model"), "").unwrap();
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(!fixture.root().join("retry-request.json").exists());
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI027 retry")
    );
    std::fs::remove_file(fixture.root().join("reject-model")).unwrap();
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let inbox: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture.root().join("retry-request.json")).unwrap())
            .unwrap();
    assert_eq!(inbox["model"], "next-model");
    assert_eq!(
        inbox["previous"],
        serde_json::json!(["Keep this retry draft"]),
        "retry must retain the conversation"
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi027_failed_selection_keeps_latest_choices_for_explicit_recovery(
    cx: &mut TestAppContext,
) {
    for retained in [false, true] {
        for failure in ["remove-model", "reject-model"] {
            let fixture = DisposableFixture::create();
            install_spi027_boundary(&fixture);
            let launch =
                isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
            let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
            if retained {
                let send = vctx.debug_bounds("send-message").unwrap();
                vctx.simulate_click(send.center(), gpui::Modifiers::none());
                settle_for_a11y(cx, &mut vctx);
                assert!(
                    read_a11y_texts(cx, *window)
                        .iter()
                        .any(|t| t == "Pi response complete.")
                );
                let composer = vctx.debug_bounds("chat-composer").unwrap();
                vctx.simulate_click(composer.center(), gpui::Modifiers::none());
                vctx.simulate_input("SPI027 recovery");
            }
            let picker = vctx.debug_bounds("choose-next-model").unwrap();
            vctx.simulate_click(picker.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let option = vctx.debug_bounds("model-option-1").unwrap();
            vctx.simulate_click(option.center(), gpui::Modifiers::none());
            std::fs::write(fixture.root().join(failure), "").unwrap();
            let inbox_path = fixture.root().join(if retained {
                "recovery-request.json"
            } else {
                "Keep this retry draft-request.json"
            });
            // Neither the failed Send nor its unchanged retry may substitute original.
            for _ in 0..2 {
                let send = vctx.debug_bounds("send-message").unwrap();
                vctx.simulate_click(send.center(), gpui::Modifiers::none());
                settle_for_a11y(cx, &mut vctx);
                assert!(!inbox_path.exists());
                let visible = read_a11y_texts(cx, *window);
                assert!(
                    visible
                        .iter()
                        .any(|t| t.contains("Pi has no usable configured provider/model")),
                    "{visible:?}"
                );
                assert!(
                    visible
                        .iter()
                        .any(|t| t == "Next prompt model unverified: spi027-local/next-model"),
                    "{visible:?}"
                );
                assert!(visible.iter().any(|t| t
                    == if retained {
                        "SPI027 recovery"
                    } else {
                        "Keep this retry draft"
                    }));
            }
            let picker = vctx.debug_bounds("choose-next-model").unwrap();
            vctx.simulate_click(picker.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            assert!(
                vctx.debug_bounds("model-option-0").is_some(),
                "{failure}, retained={retained}: remaining original must stay selectable"
            );
            assert_eq!(
                vctx.debug_bounds("model-option-1").is_some(),
                failure != "remove-model",
                "picker must use the latest catalog, not its preview"
            );
            let original = vctx.debug_bounds("model-option-0").unwrap();
            vctx.simulate_click(original.center(), gpui::Modifiers::none());
            // Leave the external failure in place; only an explicit user choice recovers.
            std::fs::write(fixture.root().join("recovery-release"), "").unwrap();
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let inbox: serde_json::Value =
                serde_json::from_slice(&std::fs::read(inbox_path).unwrap()).unwrap();
            assert_eq!(inbox["model"], "original");
            assert_eq!(
                inbox["previous"],
                if retained {
                    serde_json::json!(["Keep this retry draft"])
                } else {
                    serde_json::json!([])
                }
            );
            let visible = read_a11y_texts(cx, *window);
            assert!(
                visible.iter().any(|t| t == "Pi response complete."),
                "{visible:?}"
            );
            assert!(
                visible
                    .iter()
                    .any(|t| t == "Next prompt model: spi027-local/original")
            );
            assert!(fixture.root().join(failure).exists());
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
            cx.run_until_parked();
        }
    }
}

fn install_spi028_boundary(fixture: &DisposableFixture) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = include_str!("support/spi028_rpc.py").replace(
        "os.environ['SPI028_CONTROL_DIR']",
        &format!("{:?}", fixture.root().to_str().unwrap()),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(fixture.root().join("Keep this retry draft-release"), "").unwrap();
}

#[gpui::test]
async fn spi028_thinking_picker_delivers_explicit_selection(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi028_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let picker = vctx
        .debug_bounds("choose-next-thinking")
        .expect("composer must offer a next-prompt thinking picker");
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let high = vctx.debug_bounds("thinking-option-2").unwrap();
    vctx.simulate_click(high.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next thinking: high")
    );
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let delivered: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("Keep this retry draft-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(delivered["thinking"], "high");
    assert_eq!(delivered["model"], "reasoner");
    assert!(read_a11y_texts(cx, *window).iter().any(|t| t == "Pi"));
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi028_model_specific_choices_keep_incompatible_intent_until_explicit_recovery(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi028_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("end");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next thinking: off")
    );
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let keyboard_visible = read_a11y_texts(cx, *window);
    assert!(
        keyboard_visible.iter().any(|t| t == "Next thinking: high"),
        "{keyboard_visible:?}"
    );
    let picker = vctx.debug_bounds("choose-next-model").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let plain = vctx.debug_bounds("model-option-1").unwrap();
    vctx.simulate_click(plain.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next thinking unavailable: high")
    );
    let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let offered = read_a11y_texts(cx, *window);
    assert!(
        offered
            .iter()
            .any(|t| t == "Use thinking off for next prompt")
    );
    assert!(!offered.iter().any(
        |t| t == "Use thinking high for next prompt" || t == "Use thinking low for next prompt"
    ));
    // Even an explicit Send must reject the retained high intent; Pi's
    // model-switch reset to off is not permission to deliver a substitute.
    for _ in 0..2 {
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        assert!(
            !fixture
                .root()
                .join("Keep this retry draft-request.json")
                .exists()
        );
        let visible = read_a11y_texts(cx, *window);
        assert!(visible.iter().any(|t| t == "Keep this retry draft"));
        assert!(
            visible
                .iter()
                .any(|t| t.starts_with("Pi's selected thinking level is unavailable"))
        );
    }
    // Send is outside the menu, so explicitly reopen before recovering.
    let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let off = vctx.debug_bounds("thinking-option-0").unwrap();
    vctx.simulate_click(off.center(), gpui::Modifiers::none());
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let delivered: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("Keep this retry draft-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(delivered["model"], "plain");
    assert_eq!(delivered["thinking"], "off");
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi028_removed_rejected_or_clamped_thinking_cannot_deliver_a_substitute_or_lose_history(
    cx: &mut TestAppContext,
) {
    for failure in ["remove-high", "reject-thinking", "clamp-thinking"] {
        let fixture = DisposableFixture::create();
        install_spi028_boundary(&fixture);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
        vctx.simulate_click(picker.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let high = vctx.debug_bounds("thinking-option-2").unwrap();
        vctx.simulate_click(high.center(), gpui::Modifiers::none());
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        vctx.simulate_click(composer.center(), gpui::Modifiers::none());
        vctx.simulate_input("SPI028 retry");
        std::fs::write(fixture.root().join("retry-release"), "").unwrap();
        std::fs::write(fixture.root().join(failure), "").unwrap();
        for _ in 0..2 {
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let visible = read_a11y_texts(cx, *window);
            assert!(
                visible
                    .iter()
                    .any(|t| t.starts_with("Pi's selected thinking level is unavailable")),
                "{failure}: {visible:?}"
            );
            assert!(visible.iter().any(|t| t == "SPI028 retry"));
            assert!(
                visible
                    .iter()
                    .any(|t| t == "Keep this retry draft response from reasoner")
            );
            assert!(
                visible
                    .iter()
                    .any(|t| t == "Next thinking unverified: high")
            );
            assert!(
                !fixture.root().join("retry-request.json").exists(),
                "{failure}: no substitution"
            );
        }
        if failure == "remove-high" {
            // Fresh validation must supersede the now-stale support preview.
            let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
            vctx.simulate_click(picker.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            assert!(
                !read_a11y_texts(cx, *window)
                    .iter()
                    .any(|t| t == "Use thinking high for next prompt")
            );
        }
        std::fs::remove_file(fixture.root().join(failure)).unwrap();
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let delivered: serde_json::Value = serde_json::from_slice(
            &std::fs::read(fixture.root().join("retry-request.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(delivered["thinking"], "high");
        assert_eq!(
            delivered["previous"],
            serde_json::json!(["Keep this retry draft"])
        );
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "Pi response complete.")
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

fn install_spi029_boundary(fixture: &DisposableFixture) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pi"), include_str!("support/spi029_rpc.py")).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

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

fn install_spi030_sdk(fixture: &DisposableFixture) {
    install_spi029_boundary(fixture);
    // Package discovery follows the fixture PATH's Pi executable, never the
    // developer's real profile. Only the external SDK is substituted.
    std::fs::write(
        fixture.root().join("package.json"),
        r#"{"name":"@earendil-works/pi-coding-agent","version":"1.9.0","type":"module"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(fixture.root().join("dist")).unwrap();
    std::fs::write(
        fixture.root().join("dist/index.js"),
        include_str!("support/spi030_sdk.mjs"),
    )
    .unwrap();
    let output = std::process::Command::new("which")
        .arg("node")
        .output()
        .unwrap();
    assert!(output.status.success(), "Pi discovery requires node");
    std::os::unix::fs::symlink(
        String::from_utf8(output.stdout).unwrap().trim(),
        fixture.root().join("bin/node"),
    )
    .unwrap();
}

fn spi030_cli_history(
    fixture: &DisposableFixture,
    cwd: &std::path::Path,
    id: &str,
    name: &str,
) -> std::path::PathBuf {
    let encoded = format!(
        "--{}--",
        cwd.to_str()
            .unwrap()
            .trim_start_matches('/')
            .replace(['/', '\\', ':'], "-")
    );
    let directory = fixture.root().join("pi-agent/sessions").join(encoded);
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{id}.jsonl"));
    std::fs::write(
        &path,
        format!(
            "{}\n",
            serde_json::json!({"type":"session", "id":id, "cwd":cwd, "name":name})
        ),
    )
    .unwrap();
    path
}

// Exercise the real session-discovery shortcut without a sidebar button or
// replacing the current draft with command text.
fn open_session_chooser(cx: &mut TestAppContext, vctx: &mut VisualTestContext) {
    vctx.simulate_keystrokes("cmd-shift-o");
    settle_for_a11y(cx, vctx);
}

fn spi030_click(cx: &mut TestAppContext, vctx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vctx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing control {selector}"));
    vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, vctx);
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
                    .unwrap()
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

fn install_spi031_history(fixture: &DisposableFixture) -> std::path::PathBuf {
    install_spi030_sdk(fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("support/spi031_rpc.py"),
    )
    .unwrap();
    let project = fixture.project_dir().canonicalize().unwrap();
    let path = spi030_cli_history(
        fixture,
        &project,
        "00000000-0000-4000-8000-000000000031",
        "Resume fixture",
    );
    let header: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let entries = [
        header,
        serde_json::json!({"type":"model_change", "provider":"fixture", "modelId":"reasoner"}),
        serde_json::json!({"type":"thinking_level_change", "thinkingLevel":"high"}),
        serde_json::json!({"type":"message", "message":{"role":"user", "content":"SPI031 saved question"}}),
        serde_json::json!({"type":"message", "message":{"role":"assistant", "provider":"fixture", "model":"reasoner", "content":[
            {"type":"thinking", "thinking":"SPI031 private reasoning"},
            {"type":"text", "text":"SPI031 saved answer"},
            {"type":"toolCall", "id":"saved-tool", "name":"read", "arguments":{"path":"marker.txt"}}
        ]}}),
        serde_json::json!({"type":"message", "message":{"role":"toolResult", "toolCallId":"saved-tool", "toolName":"read", "isError":false,
            "content":[{"type":"text", "text":"SPI031 saved tool output"}], "details":{"private":"SPI031 opaque details"}}}),
    ];
    std::fs::write(
        &path,
        entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
    )
    .unwrap();
    path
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
        let mut script = include_str!("support/spi031_rpc.py").to_owned();
        script.push_str(&format!(
            r#"
if file:
    import socket
    with socket.socket() as barrier:
        barrier.settimeout(5)
        barrier.connect(('127.0.0.1', {port}))
        barrier.sendall(b'E')
        assert barrier.recv(1) == b'G'
        barrier.sendall(b'X')
"#,
            port = listener.local_addr().unwrap().port()
        ));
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
                        r#"    if kind == 'get_state':
        if file:
            import socket
            with socket.socket() as barrier:
                barrier.settimeout(5)
                barrier.connect(('127.0.0.1', {}))
                barrier.sendall(b'S')
                assert barrier.recv(1) == b'G'
"#,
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
            include_str!("support/spi031_rpc.py"),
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
    std::fs::write(&executable, include_str!("support/spi032_rpc.py")).unwrap();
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
        include_str!("support/spi033_rpc.py"),
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi030_click(cx, &mut vctx, "rename-chat");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Resume fixture")
    );
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("  SPI033 renamed 🦀  ");
    spi030_click(cx, &mut vctx, "confirm-rename");
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "SPI033 renamed 🦀"), "{texts:?}");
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
    spi030_click(cx, &mut vctx, "rename-chat");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("   ");
    spi030_click(cx, &mut vctx, "confirm-rename");
    assert_eq!(std::fs::read(&history).unwrap(), confirmed);
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input(&"x".repeat(1025));
    spi030_click(cx, &mut vctx, "confirm-rename");
    assert_eq!(std::fs::read(&history).unwrap(), confirmed);
    let save = vctx.debug_bounds("confirm-rename").unwrap();
    assert!(save.origin.y >= gpui::px(0.) && save.bottom() <= gpui::px(640.));
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("Failed replacement");
    std::fs::write(fixture.root().join("rename-fail"), "").unwrap();
    spi030_click(cx, &mut vctx, "confirm-rename");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Pi could not save the name"))
    );
    assert_eq!(std::fs::read(&history).unwrap(), confirmed);
    spi030_click(cx, &mut vctx, "cancel-rename");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI033 renamed 🦀")
    );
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
            include_str!("support/spi033_rpc.py"),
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
        spi030_click(cx, &mut vctx, "cancel-rename");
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

#[gpui::test]
async fn spi033_keyboard_cancel_and_rejected_save_retry_preserve_confirmed_title(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("support/spi033_rpc.py"),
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
    // Input -> Save -> Cancel; Enter on Cancel must not bubble into Save.
    vctx.simulate_keystrokes("tab tab enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Rename Pi session")
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    spi030_click(cx, &mut vctx, "rename-chat");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("SPI033 retry name");
    std::fs::write(fixture.root().join("rename-fail"), "").unwrap();
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    std::fs::remove_file(fixture.root().join("rename-fail")).unwrap();
    // Error recovery returns focus to the same intact rename draft.
    vctx.simulate_keystrokes("tab space");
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
        include_str!("support/spi033_rpc.py"),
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
    spi030_click(cx, &mut vctx, "confirm-rename");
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

// SPI-035: production Send, transcript links, and file-pane controls. Only Pi
// is scripted; filesystem permissions and disposable files are real.
#[gpui::test]
async fn spi035_explicit_paths_open_read_only_and_report_disappeared_or_unreadable_files(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_inspecting_pi(
        &fixture,
        "print('Open (relative.txt and gone.txt), and `private.txt`')",
    );
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    let external = fixture.root().join("outside file.txt");
    for (path, content) in [
        (
            cwd.join("relative.txt"),
            "SPI035 isolated content\nsecond line",
        ),
        (external.clone(), "SPI035 outside content"),
        (cwd.join("gone.txt"), "disappearing content"),
        (cwd.join("private.txt"), "private content"),
        (
            fixture.project_dir().join("relative.txt"),
            "WRONG parent content",
        ),
    ] {
        std::fs::write(path, content).unwrap();
    }
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input(&format!(
        "Open `{}`; ignore `not-here.txt` and https://example.invalid/file.txt",
        external.display()
    ));
    spi030_click(cx, &mut vctx, "send-message");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "Open file: relative.txt"),
        "missing relative file link: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "Open file: gone.txt"),
        "missing second parenthetical file link: {texts:?}"
    );
    assert!(!texts.iter().any(|t| t == "Open file: not-here.txt"));
    assert!(
        !texts
            .iter()
            .any(|t| t == "Open file: https://example.invalid/file.txt")
    );
    // External assertions use labeled UI controls, not private file helpers.
    let click_link = |label: &str, cx: &mut TestAppContext, vctx: &mut VisualTestContext| {
        let selector = format!("file-link-{label}");
        let bounds = vctx
            .debug_bounds(Box::leak(selector.into_boxed_str()))
            .unwrap();
        vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, vctx);
    };
    click_link("relative.txt", cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI035 isolated content"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Resolved path: {}", cwd.join("relative.txt").display()))
    );
    assert!(texts.iter().any(|t| t == "Read-only file pane"));
    assert!(texts.iter().any(|t| t == "New file (not in HEAD)"));
    assert!(texts.iter().any(|t| t == "2 + second line ⟪no newline⟫"));
    vctx.simulate_input("MUST NOT EDIT");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(
        std::fs::read_to_string(cwd.join("relative.txt")).unwrap(),
        "SPI035 isolated content\nsecond line"
    );
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("MUST NOT EDIT"))
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Read-only file pane")
    );
    click_link(external.to_str().unwrap(), cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "SPI035 outside content"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t
        == &format!(
            "Resolved path: {}",
            external.canonicalize().unwrap().display()
        )));
    spi030_click(cx, &mut vctx, "close-file-pane");
    click_link("gone.txt", cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "1 + disappearing content ⟪no newline⟫")
    );
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Resolved path: {}", cwd.join("gone.txt").display()))
    );
    spi030_click(cx, &mut vctx, "close-file-pane");
    std::fs::remove_file(cwd.join("gone.txt")).unwrap();
    std::fs::set_permissions(
        cwd.join("private.txt"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    for (path, error) in [
        ("gone.txt", "no longer exists"),
        ("private.txt", "Permission denied"),
    ] {
        click_link(path, cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(texts.iter().any(|t| t.contains(error)), "{path}: {texts:?}");
        assert!(
            !texts
                .iter()
                .any(|t| t == "SPI035 outside content" || t == "1 + private content ⟪no newline⟫")
        );
        spi030_click(cx, &mut vctx, "close-file-pane");
    }
    std::fs::set_permissions(
        cwd.join("private.txt"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    click_link("private.txt", cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "1 + private content ⟪no newline⟫")
    );
    assert_eq!(
        std::fs::read_to_string(&external).unwrap(),
        "SPI035 outside content"
    );
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        !texts
            .iter()
            .any(|t| t == "Read-only file pane" || t == "1 + private content ⟪no newline⟫")
    );
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Other chat independent draft");
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "1 + private content ⟪no newline⟫")
    );
    assert!(!texts.iter().any(|t| t == "Other chat independent draft"));
    spi030_click(cx, &mut vctx, "close-file-pane");
    click_sidebar_item(cx, &mut vctx, "unsent-chat-1");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Other chat independent draft")
    );

    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi035_text_formats_keyboard_and_replaced_or_unsupported_targets(cx: &mut TestAppContext) {
    use std::os::unix::fs::{PermissionsExt, symlink};
    for case in [
        "long",
        "empty",
        "unicode",
        "utf8",
        "binary",
        "oversized",
        "directory",
        "fifo",
        "symlink",
        "broken-symlink",
        "unreadable",
        "prose",
        "markdown",
        "markdown-spaces",
        "parenthetical-prose",
        "parenthetical-quoted",
        "dotless",
        "spaces",
    ] {
        let fixture = DisposableFixture::create();
        let name = match case {
            "dotless" => "LICENSE",
            "spaces" | "markdown-spaces" | "parenthetical-quoted" => "space name.txt",
            _ => "probe.txt",
        };
        let path = fixture.project_dir().join(name);
        let outside = fixture.root().join("outside.txt");
        std::fs::write(&outside, "outside symlink content").unwrap();
        let long = (0..200)
            .map(|i| format!("SPI035 scrolling line {i}\n"))
            .collect::<String>();
        let (bytes, expected): (&[u8], &str) = match case {
            "long" => (long.as_bytes(), "SPI035 scrolling line 199"),
            "empty" => (b"", "(Empty file)"),
            "unicode" => (
                "Hello 🌎 · café\nNext line".as_bytes(),
                "Hello 🌎 · café\nNext line",
            ),
            "utf8" => (&[0xff], "not UTF-8 text"),
            "binary" => (b"a\0b", "binary data"),
            "oversized" => (b"", "4 MiB limit"),
            "directory" | "fifo" => (b"was regular", "not a regular file"),
            "broken-symlink" => (b"", "no longer exists"),
            "symlink" => (b"", "outside symlink content"),
            "unreadable" => (b"restricted", "Permission denied"),
            _ => (b"exact path content", "exact path content"),
        };
        if matches!(case, "symlink" | "broken-symlink") {
            symlink(&outside, &path).unwrap();
        } else {
            std::fs::write(&path, bytes).unwrap();
        }
        if case == "oversized" {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(4 * 1024 * 1024 + 1)
                .unwrap();
        }
        if case == "unreadable" {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let reference = match case {
            "prose" => format!("Don't forget {name}; don't hide it."),
            "markdown" | "markdown-spaces" => format!("See [source]({name})"),
            "parenthetical-prose" => format!("Open (please read {name} before continuing)."),
            "parenthetical-quoted" => format!("Open (please read `{name}` before continuing)."),
            "dotless" => format!("Read {name}."),
            _ => format!("See `{name}`."),
        };
        install_inspecting_pi(&fixture, &format!("print({reference:?})"));
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1100.)));
        settle_for_a11y(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "send-message");
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == &format!("Open file: {name}")),
            "{case}: file must be linked before replacement"
        );
        match case {
            "directory" => {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
            }
            "fifo" => {
                std::fs::remove_file(&path).unwrap();
                assert!(
                    std::process::Command::new("/usr/bin/mkfifo")
                        .arg(&path)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            "broken-symlink" => {
                std::fs::remove_file(&outside).unwrap();
            }
            _ => (),
        }
        if case == "dotless" {
            let composer = vctx.debug_bounds("chat-composer").unwrap();
            vctx.simulate_click(composer.center(), gpui::Modifiers::none());
            // Thinking, model, then the actual file link.
            vctx.simulate_keystrokes("shift-tab shift-tab shift-tab enter");
            settle_for_a11y(cx, &mut vctx);
        } else {
            let selector = Box::leak(format!("file-link-{name}").into_boxed_str());
            spi030_click(cx, &mut vctx, selector);
        }
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible.iter().any(|t| t.contains(expected)),
            "{case}: expected {expected}: {visible:?}"
        );
        if case == "long" {
            let initial = vctx.debug_bounds("file-pane-text").unwrap();
            vctx.simulate_keystrokes("end");
            settle_for_a11y(cx, &mut vctx);
            let scrolled = vctx.debug_bounds("file-pane-text").unwrap();
            assert!(
                scrolled.top() < initial.top(),
                "End scrolls real file content: {initial:?} -> {scrolled:?}"
            );
            vctx.simulate_keystrokes("home");
            settle_for_a11y(cx, &mut vctx);
            let restored = vctx.debug_bounds("file-pane-text").unwrap();
            // Keyboard-visible focus adds a one-pixel border to the viewport.
            assert!((restored.top() - initial.top()).abs() <= gpui::px(1.));
        }
        if case == "symlink" {
            assert!(visible.iter().any(|t| t
                == &format!(
                    "Resolved path: {}",
                    outside.canonicalize().unwrap().display()
                )));
        }
        // Every outcome remains dismissible with no mutations to its target.
        spi030_click(cx, &mut vctx, "close-file-pane");
        if case == "unreadable" {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        if !matches!(
            case,
            "directory" | "fifo" | "broken-symlink" | "symlink" | "oversized"
        ) {
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

// SPI-035 extraction must not depend on surrounding text syntax. Drive both
// sent text and assistant text through production Send/render/open controls.
#[gpui::test]
async fn spi035_explicit_links_survive_all_text_contexts(cx: &mut TestAppContext) {
    let contexts = [
        ("prose", "Please open a.txt and b.txt."),
        ("parenthetical", "Open (please read a.txt and b.txt first)."),
        ("fenced", "Open these:\n```text\na.txt\nb.txt\n```"),
        ("fenced-unclosed", "Open these:\n```text\na.txt\nb.txt"),
        ("fenced-tilde", "~~~text\na.txt\nb.txt\n~~~"),
        ("list", "- a.txt\n* b.txt"),
        ("ordered-list", "1. a.txt\n2. b.txt"),
        ("inline-code", "Read `a.txt` and ``b.txt``."),
        ("quotes", "Read \"a.txt\" and 'b.txt'."),
        ("quoted-prose", "Read \"please open a.txt and b.txt\"."),
        ("quoted-multiline", "\"Read\na.txt\nb.txt\""),
        ("angle-prose", "<please open a.txt and b.txt>"),
        ("markdown", "[first](a.txt) and [second](b.txt)"),
        ("markdown-prose", "[files](please open a.txt and b.txt)"),
        ("adjacent", "a.txt,b.txt"),
        ("mixed", "Files (a.txt):\n- `b.txt`\n```text\na.txt\n```"),
        ("spaced-inline", "Read `space name.txt` and b.txt."),
        ("spaced-quotes", "Read \"space name.txt\" and b.txt."),
        ("spaced-single-quotes", "Read 'space name.txt' and b.txt."),
        ("spaced-markdown", "[source](space name.txt) and b.txt."),
        (
            "spaced-markdown-angle",
            "[source](<space name.txt>) and b.txt.",
        ),
        ("spaced-fenced", "```text\n`space name.txt`\nb.txt\n```"),
        ("spaced-parenthetical", "(read `space name.txt` and b.txt)"),
        ("literal-punctuation", "Read `trailing.txt.` and b.txt."),
        ("emphasis", "Read **a.txt** and _b.txt_."),
        ("blockquote", "> a.txt\n> b.txt"),
        ("checklist", "- [ ] a.txt\n- [x] b.txt"),
        (
            "spaced-emphasis",
            "Read **`space name.txt`** and **b.txt**.",
        ),
        ("nested-markdown", "[source](probe(1).txt) and b.txt."),
    ];
    for (context, reference) in contexts {
        for sent in [false, true] {
            let fixture = DisposableFixture::create();
            for name in [
                "a.txt",
                "b.txt",
                "space name.txt",
                "space",
                "name.txt",
                "trailing.txt.",
                "probe(1).txt",
            ] {
                std::fs::write(
                    fixture.project_dir().join(name),
                    format!("Contents of {name}"),
                )
                .unwrap();
            }
            let response = if sent {
                "No paths in this answer."
            } else {
                reference
            };
            install_inspecting_pi(&fixture, &format!("print({response:?})"));
            let launch =
                isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
            let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
            vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1100.)));
            settle_for_a11y(cx, &mut vctx);
            if sent {
                let composer = vctx.debug_bounds("chat-composer").unwrap();
                vctx.simulate_click(composer.center(), gpui::Modifiers::none());
                vctx.simulate_keystrokes("cmd-a");
                vctx.simulate_input(reference);
            }
            spi030_click(cx, &mut vctx, "send-message");
            let texts = read_a11y_texts(cx, *window);
            let first = if context.starts_with("spaced-") {
                "space name.txt"
            } else if context == "literal-punctuation" {
                "trailing.txt."
            } else if context == "nested-markdown" {
                "probe(1).txt"
            } else {
                "a.txt"
            };
            for name in [first, "b.txt"] {
                assert!(
                    texts.iter().any(|t| t == &format!("Open file: {name}")),
                    "{context} sent={sent}: missing {name}: {texts:?}"
                );
                let selector = Box::leak(format!("file-link-{name}").into_boxed_str());
                spi030_click(cx, &mut vctx, selector);
                let opened = read_a11y_texts(cx, *window);
                assert!(
                    opened.iter().any(|t| t == &format!("Contents of {name}")),
                    "{context} sent={sent}: {opened:?}"
                );
                assert!(
                    opened.iter().any(|t| t
                        == &format!(
                            "Resolved path: {}",
                            fixture
                                .project_dir()
                                .join(name)
                                .canonicalize()
                                .unwrap()
                                .display()
                        )),
                    "{context} sent={sent}: {opened:?}"
                );
                spi030_click(cx, &mut vctx, "close-file-pane");
            }
            assert!(
                !texts
                    .iter()
                    .any(|t| t == "Open file: space" || t == "Open file: name.txt"),
                "{context}: quoted filename must not link fragments: {texts:?}"
            );
            window.update(cx, |_, w, _| w.remove_window()).unwrap();
            cx.run_until_parked();
        }
    }
}

// SPI-036: production Send -> validated tool lifecycle -> existing file pane.
// This controlled RPC boundary is not a claim about actual Pi execution.
#[gpui::test]
async fn spi036_successful_reported_paths_open_live_contents_in_their_chat(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pi"), include_str!("support/spi036_rpc.py")).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let launch = isolated_pi_environment(&fixture, bin.into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1400.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    for name in [
        "edited.txt",
        "failed.txt",
        "read.txt",
        "custom.txt",
        "prose.txt",
        "incomplete.txt",
    ] {
        std::fs::write(cwd.join(name), "before").unwrap();
    }
    std::fs::write(
        fixture.project_dir().join("edited.txt"),
        "WRONG parent content",
    )
    .unwrap();
    spi030_click(cx, &mut vctx, "send-message");
    let texts = read_a11y_texts(cx, *window);
    assert_eq!(
        texts
            .iter()
            .filter(|t| t.starts_with("Open file:"))
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        4,
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == "Open file: removed-before-render.txt")
    );
    let external = fixture.root().join("outside file.txt");
    for name in [
        "created [one].txt",
        "edited.txt",
        external.to_str().unwrap(),
    ] {
        assert!(
            texts.iter().any(|t| t == &format!("Open file: {name}")),
            "missing confirmed tool file link {name}: {texts:?}"
        );
    }
    for name in [
        "failed.txt",
        "read.txt",
        "custom.txt",
        "prose.txt",
        "incomplete.txt",
    ] {
        assert!(
            !texts.iter().any(|t| t == &format!("Open file: {name}")),
            "{texts:?}"
        );
    }
    // Live reads on activation, not tool arguments/results cached as contents.
    std::fs::write(cwd.join("created [one].txt"), "SPI036 live created update").unwrap();
    for (name, path, expected) in [
        (
            "created [one].txt",
            cwd.join("created [one].txt"),
            "SPI036 live created update",
        ),
        ("edited.txt", cwd.join("edited.txt"), "SPI036 edited after"),
        (
            external.to_str().unwrap(),
            external.clone(),
            "SPI036 absolute",
        ),
    ] {
        let selector = Box::leak(format!("file-link-{name}").into_boxed_str());
        // Scroll the production transcript to keep a link inside its viewport.
        let transcript = vctx.debug_bounds("chat-transcript").unwrap();
        let target = vctx.debug_bounds(selector).unwrap();
        vctx.simulate_event(gpui::ScrollEvent {
            position: transcript.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(
                gpui::px(0.),
                transcript.center().y - target.center().y,
            )),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        settle_for_a11y(cx, &mut vctx);
        spi030_click(cx, &mut vctx, selector);
        let opened = read_a11y_texts(cx, *window);
        assert_eq!(
            opened
                .iter()
                .filter(|t| *t == "Read-only file pane")
                .count(),
            1,
            "{opened:?}"
        );
        let visible = if path.starts_with(&cwd) {
            assert!(
                opened.iter().any(|t| t == "New file (not in HEAD)"),
                "{opened:?}"
            );
            format!("1 + {expected} ⟪no newline⟫")
        } else {
            expected.to_owned()
        };
        assert!(opened.iter().any(|t| t == &visible), "{opened:?}");
        assert!(opened.iter().any(|t| t == &format!("Resolved path: {}", path.canonicalize().unwrap().display())), "{opened:?}");
        assert!(!opened.iter().any(|t| t == "WRONG parent content"));
        spi030_click(cx, &mut vctx, "close-file-pane");
    }
    spi030_click(cx, &mut vctx, "file-link-removed-before-render.txt");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("no longer exists"))
    );
    spi030_click(cx, &mut vctx, "close-file-pane");
    std::fs::remove_file(cwd.join("created [one].txt")).unwrap();
    spi030_click(cx, &mut vctx, "file-link-created [one].txt");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("no longer exists"))
    );
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.starts_with("Open file:") || t == "Read-only file pane")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi036_saved_successful_tool_targets_use_current_files_and_keyboard_links(
    cx: &mut TestAppContext,
) {
    // Saved reports use the same production link/open action as live reports.
    // Node path.resolve is lexical, unlike filesystem canonicalize through `..`.
    for case in [
        "plain",
        "symlink-parent",
        "missing-parent",
        "absolute-parent",
        "root-and-dots",
    ] {
        let fixture = DisposableFixture::create();
        let file = fixture.project_dir().join("saved file.txt");
        let candidate = match case {
            "plain" => "saved file.txt".to_owned(),
            "symlink-parent" => "link/../saved file.txt".to_owned(),
            "missing-parent" => "missing/../saved file.txt".to_owned(),
            "absolute-parent" => {
                format!("{}/link/../saved file.txt", fixture.project_dir().display())
            }
            "root-and-dots" => format!(
                "/../../{}/missing/.././saved file.txt//",
                fixture.project_dir().strip_prefix("/").unwrap().display()
            ),
            _ => unreachable!(),
        };
        let outside = fixture.root().join("outside");
        std::fs::create_dir_all(outside.join("deep")).unwrap();
        std::fs::write(
            outside.join("saved file.txt"),
            "WRONG symlink-parent contents",
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.join("deep"), fixture.project_dir().join("link"))
            .unwrap();
        assert!(!fixture.project_dir().join("missing").exists());
        let history = install_spi031_history(&fixture);
        let mut entries: Vec<serde_json::Value> = std::fs::read_to_string(&history)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        for entry in &mut entries {
            if entry["message"]["role"] == "assistant" {
                for block in entry["message"]["content"].as_array_mut().unwrap() {
                    if block["type"] == "toolCall" {
                        block["name"] = "edit".into();
                        block["arguments"] = serde_json::json!({"path":candidate, "edits":[{"oldText":"old", "newText":"new"}]});
                    }
                }
            }
            if entry["message"]["role"] == "toolResult" {
                entry["message"]["toolName"] = "edit".into();
                // Deliberately no path in output; exact target comes from the
                // correlated tool execution, not a result-text guess.
                entry["message"]["content"] =
                    serde_json::json!([{"type":"text", "text":"Completed edit"}]);
            }
        }
        std::fs::write(
            &history,
            entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
        )
        .unwrap();
        let original = std::fs::read(&history).unwrap();
        std::fs::write(&file, "SPI036 live saved-file contents").unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1100.)));
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t == &format!("Open file: {candidate}")),
            "{texts:?}"
        );
        let selector = Box::leak(format!("file-link-{candidate}").into_boxed_str());
        spi030_click(cx, &mut vctx, selector);
        let opened = read_a11y_texts(cx, *window);
        assert!(
            opened
                .iter()
                .any(|t| t == "SPI036 live saved-file contents"),
            "case {case}: {opened:?}"
        );
        let resolved = format!("Resolved path: {}", file.canonicalize().unwrap().display());
        assert!(
            opened.iter().any(|t| t == &resolved),
            "case {case}: {opened:?}"
        );
        assert_eq!(
            std::fs::read_to_string(outside.join("saved file.txt")).unwrap(),
            "WRONG symlink-parent contents"
        );
        spi030_click(cx, &mut vctx, "close-file-pane");
        // Mouse focus stays on Close's prior position; focus the preceding tool
        // toggle then use the production Tab/Enter path into its adjacent link.
        spi030_click(cx, &mut vctx, "tool-toggle-2");
        vctx.simulate_keystrokes("tab enter");
        settle_for_a11y(cx, &mut vctx);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "SPI036 live saved-file contents"),
            "case {case}: {:?}",
            read_a11y_texts(cx, *window)
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
async fn spi036_saved_unverified_results_do_not_confirm_file_changes(cx: &mut TestAppContext) {
    for invalid in ["missing-status", "wrong-tool"] {
        let fixture = DisposableFixture::create();
        let history = install_spi031_history(&fixture);
        let entries: Vec<serde_json::Value> = std::fs::read_to_string(&history)
            .unwrap()
            .lines()
            .map(|line| {
                let mut entry: serde_json::Value = serde_json::from_str(line).unwrap();
                if entry["message"]["role"] == "assistant" {
                    for block in entry["message"]["content"].as_array_mut().unwrap() {
                        if block["type"] == "toolCall" {
                            block["name"] = "write".into();
                        }
                    }
                }
                if entry["message"]["role"] == "toolResult" {
                    entry["message"]["toolName"] = "write".into();
                    if invalid == "missing-status" {
                        entry["message"].as_object_mut().unwrap().remove("isError");
                    } else {
                        entry["message"]["toolName"] = "read".into();
                    }
                }
                entry
            })
            .collect();
        std::fs::write(
            &history,
            entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
        )
        .unwrap();
        let original = std::fs::read(&history).unwrap();
        std::fs::write(
            fixture.project_dir().join("marker.txt"),
            "not a confirmed changed file",
        )
        .unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Could not open Pi session")),
            "{invalid}: {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.starts_with("Open file:")),
            "{invalid}: {texts:?}"
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

// SPI-037: real Git/index/worktrees, production transcript Open file action;
// only the Pi response is scripted. Assert rendered contents, not diff helpers.
fn spi037_git(path: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[gpui::test]
async fn selected_chat_file_diff_keeps_both_sides_visible_and_header_fixed(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let long_line = format!(
        "{} {}",
        "unbroken_identifier".repeat(30),
        "long_code_identifier ".repeat(30)
    );
    std::fs::write(
        fixture.project_dir().join("selected.txt"),
        format!("{long_line}old\nnext line\n"),
    )
    .unwrap();
    std::fs::write(
        fixture.project_dir().join("other.txt"),
        "unselected baseline\n",
    )
    .unwrap();
    fixture_git(&fixture, &["add", "."]);
    fixture_git(&fixture, &["commit", "-m", "Selected diff fixture"]);
    install_inspecting_pi(&fixture, "print('Open selected.txt and other.txt')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    std::fs::write(
        cwd.join("selected.txt"),
        format!("{long_line}new\nnext line\n"),
    )
    .unwrap();
    std::fs::write(cwd.join("other.txt"), "UNSELECTED FILE CHANGE\n").unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Show the two files");
    spi030_click(cx, &mut vctx, "send-message");
    assert!(
        vctx.debug_bounds("file-pane-content").is_none(),
        "mentioning a file must not open it"
    );
    spi030_click(cx, &mut vctx, "file-link-selected.txt");
    for width in [1600., 960., 1200., 1920.] {
        vctx.simulate_resize(gpui::size(gpui::px(width), gpui::px(1100.)));
        settle_for_a11y(cx, &mut vctx);
        let chat = vctx.debug_bounds("chat-workspace").unwrap();
        let pane = vctx.debug_bounds("file-pane").unwrap();
        assert!(
            (chat.size.width - pane.size.width).abs() <= gpui::px(1.),
            "chat and diff must split the workspace equally at {width}px: {chat:?}, {pane:?}"
        );
        assert!((chat.right() - pane.left()).abs() <= gpui::px(1.));
        let viewport = vctx.debug_bounds("file-pane-content").unwrap();
        let row = vctx.debug_bounds("working-change-row-0").unwrap();
        let left = vctx.debug_bounds("head-cell-0").unwrap();
        let right = vctx.debug_bounds("disk-cell-0").unwrap();
        assert!(
            (left.size.width - right.size.width).abs() <= gpui::px(2.),
            "revisions must have equal column widths"
        );
        assert_eq!(
            left.top(),
            right.top(),
            "wrapped revisions must start on the same row"
        );
        assert_eq!(
            left.bottom(),
            right.bottom(),
            "wrapped revisions must share row height"
        );
        assert!((left.right() - right.left()).abs() <= gpui::px(1.));
        assert!(
            row.left() >= viewport.left() - gpui::px(1.)
                && row.right() <= viewport.right() + gpui::px(1.),
            "both diff columns must fit inside the viewport at {width}px: {row:?}, {viewport:?}"
        );
    }
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == &format!("1 + {long_line}new")));
    assert!(!texts.iter().any(|t| t.contains("UNSELECTED FILE CHANGE")));
    let row = vctx
        .debug_bounds("working-change-row-0")
        .expect("first diff row");
    assert!(
        row.size.height > gpui::px(30.),
        "long code must wrap within its half instead of pushing the other side offscreen: {row:?}"
    );
    let header = vctx
        .debug_bounds("file-pane-header")
        .expect("visible selected file header");
    let content = vctx.debug_bounds("file-pane-content").unwrap();
    assert!(header.size.height > gpui::px(0.) && header.bottom() <= content.top());
    assert!(
        header.size.height <= gpui::px(28.),
        "the header should contain just the filename and close icon"
    );
    assert!(
        (content.top() - header.bottom() - gpui::px(8.)).abs() <= gpui::px(1.),
        "diff must start directly below the compact header, without metadata rows"
    );

    let close = vctx.debug_bounds("close-file-pane").unwrap();
    assert!(
        header.contains(&close.center()),
        "close control must be inside the header's top-right corner"
    );
    assert!((header.right() - close.right()).abs() <= gpui::px(1.));
    assert!(
        close.size.width <= gpui::px(32.) && close.size.height <= gpui::px(32.),
        "close control must be an icon-sized button"
    );

    vctx.simulate_keystrokes("right");
    settle_for_a11y(cx, &mut vctx);
    let scrolled = vctx.debug_bounds("working-change-row-0").unwrap();
    assert!(
        (scrolled.origin.x - row.origin.x).abs() <= gpui::px(1.),
        "horizontal input must not push either diff column out of view"
    );
    assert_eq!(
        vctx.debug_bounds("file-pane-header").unwrap(),
        header,
        "the selected file header must stay fixed while scrolling"
    );
    spi030_click(cx, &mut vctx, "file-link-other.txt");
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "1 + UNSELECTED FILE CHANGE"));
    assert!(
        !texts.iter().any(|t| t == &format!("1 + {long_line}new")),
        "selecting another file replaces the displayed diff"
    );
    let split_chat = vctx.debug_bounds("chat-workspace").unwrap();
    spi030_click(cx, &mut vctx, "close-file-pane");
    assert!(vctx.debug_bounds("file-pane-content").is_none());
    let full_chat = vctx.debug_bounds("chat-workspace").unwrap();
    assert!(
        (full_chat.size.width - split_chat.size.width * 2.).abs() <= gpui::px(1.),
        "closing the diff must return the full workspace to chat"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi037_head_to_disk_net_changes_ignore_index_and_stay_with_each_worktree(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let relative = "nested/compare.txt";
    std::fs::create_dir(fixture.project_dir().join("nested")).unwrap();
    let baseline = "first HEAD\nretained\nlast HEAD\n";
    std::fs::write(fixture.project_dir().join(relative), baseline).unwrap();
    fixture_git(&fixture, &["add", relative]);
    fixture_git(&fixture, &["commit", "-m", "Disposable SPI037 baseline"]);
    install_inspecting_pi(&fixture, "print('Open nested/compare.txt')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd_a = effective_path(cx, &window);
    let path_a = cwd_a.join(relative);
    std::fs::write(&path_a, "first STAGED\nretained\nlast HEAD\n").unwrap();
    spi037_git(&cwd_a, &["add", relative]);
    std::fs::write(&path_a, "first STAGED\nretained\nlast UNSTAGED\n").unwrap();
    let index = spi037_git(&cwd_a, &["show", ":nested/compare.txt"]);
    let head = spi037_git(&cwd_a, &["rev-parse", "HEAD"]);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Open nested/compare.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-nested/compare.txt");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "Working tree changes"),
        "{texts:?}"
    );
    for value in [
        "1 − first HEAD",
        "1 + first STAGED",
        "3 − last HEAD",
        "3 + last UNSTAGED",
        "HEAD",
        "On disk",
    ] {
        assert!(
            texts.iter().any(|t| t == value),
            "missing {value}: {texts:?}"
        );
    }
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Baseline: HEAD {}", head.trim()))
    );
    // Reversing the staged edit on disk yields no net changes (index still dirty).
    spi030_click(cx, &mut vctx, "close-file-pane");
    std::fs::write(&path_a, baseline).unwrap();
    spi030_click(cx, &mut vctx, "file-link-nested/compare.txt");
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == baseline), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("STAGED")));
    assert!(!texts.iter().any(|t| t == "Working tree changes"));
    assert_eq!(spi037_git(&cwd_a, &["show", ":nested/compare.txt"]), index);
    // Open the equivalent relative path through a second chat/worktree.
    std::fs::write(&path_a, "first WORKTREE A\nretained\nlast HEAD\n").unwrap();
    spi030_click(cx, &mut vctx, "file-link-nested/compare.txt");
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    let cwd_b = effective_path(cx, &window);
    assert_ne!(cwd_a, cwd_b);
    std::fs::write(
        cwd_b.join(relative),
        "first WORKTREE B\nretained\nlast HEAD\n",
    )
    .unwrap();
    // B's baseline is different too, not the parent's or A's HEAD.
    spi037_git(&cwd_b, &["add", relative]);
    spi037_git(
        &cwd_b,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Disposable B baseline",
        ],
    );
    std::fs::write(cwd_b.join(relative), "first B DISK\nretained\nlast HEAD\n").unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Open nested/compare.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-nested/compare.txt");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 − first WORKTREE B"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t == "1 + first B DISK"), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("WORKTREE A")));
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + first WORKTREE A"),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("WORKTREE B") || t.contains("B DISK"))
    );
    assert_eq!(spi037_git(&cwd_a, &["show", ":nested/compare.txt"]), index);
    assert_eq!(
        std::fs::read_to_string(fixture.project_dir().join(relative)).unwrap(),
        baseline
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi037_literal_paths_newlines_large_baselines_and_unavailable_baselines(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let large_prefix = (0..6000)
        .map(|i| format!("retained line {i}\n"))
        .collect::<String>();
    let cases: Vec<(&str, Vec<u8>, String, &str, bool)> = vec![
        (
            "newline.txt",
            b"same\n".to_vec(),
            "same".into(),
            "1 + same ⟪no newline⟫",
            true,
        ),
        (
            "crlf.txt",
            b"same\r\n".to_vec(),
            "same\n".into(),
            "1 − same␍",
            true,
        ),
        (
            "odd [*].txt",
            b"literal HEAD\n".to_vec(),
            "literal disk\n".into(),
            "1 − literal HEAD",
            true,
        ),
        (
            "large.txt",
            format!("{large_prefix}large HEAD tail\n").into_bytes(),
            format!("{large_prefix}large disk tail\n"),
            "6001 − large HEAD tail",
            true,
        ),
        (
            "removed-index.txt",
            b"HEAD present\n".to_vec(),
            "index absent\n".into(),
            "1 − HEAD present",
            true,
        ),
        (
            "empty.txt",
            b"delete this\n".to_vec(),
            String::new(),
            "1 − delete this",
            true,
        ),
        (
            "insert.txt",
            Vec::new(),
            "insert this\n".into(),
            "1 + insert this",
            true,
        ),
        (
            "binary.txt",
            b"binary\0HEAD".to_vec(),
            "safe disk text".into(),
            "Working tree changes unavailable: The HEAD baseline contains binary data.",
            false,
        ),
        (
            "oversize.txt",
            vec![b'x'; 4 * 1024 * 1024 + 1],
            "small disk text".into(),
            "Working tree changes unavailable: The HEAD baseline exceeds the read-only pane's 4 MiB limit.",
            false,
        ),
        (
            "invalid.txt",
            vec![0xff],
            "UTF-8 disk text".into(),
            "Working tree changes unavailable:",
            false,
        ),
        (
            "many.txt",
            "old\n".repeat(1100).into_bytes(),
            "new\n".repeat(1100),
            "Diff display limited to 1000 rows and 2000 characters per line.",
            true,
        ),
        (
            "long.txt",
            format!("{}\n", "a".repeat(2100)).into_bytes(),
            format!("{}\n", "b".repeat(2100)),
            "… [line clipped]",
            true,
        ),
    ];
    for (name, baseline, _, _, _) in &cases {
        std::fs::write(fixture.project_dir().join(name), baseline).unwrap();
        fixture_git(&fixture, &["add", "--", name]);
    }
    fixture_git(
        &fixture,
        &["commit", "-m", "Disposable SPI037 edge baselines"],
    );
    install_inspecting_pi(&fixture, "print('Ready')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1600.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    for (name, _, disk, _, _) in &cases {
        std::fs::write(cwd.join(name), disk).unwrap();
    }
    spi037_git(&cwd, &["rm", "--cached", "--", "removed-index.txt"]);
    let index = spi037_git(&cwd, &["diff", "--cached", "--raw"]);
    // One user text links all targets, including an exact pathspec-like name.
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input(
        &cases
            .iter()
            .map(|(n, ..)| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(" "),
    );
    spi030_click(cx, &mut vctx, "send-message");
    for (name, _, disk, expected, has_diff) in &cases {
        // Activate the rendered production transcript link.
        let selector: &'static str = Box::leak(format!("file-link-{name}").into_boxed_str());
        spi030_click(cx, &mut vctx, selector);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|t| t.contains(expected)),
            "missing {expected} for {name}"
        );
        assert_eq!(
            texts.iter().any(|t| t == "Working tree changes"),
            *has_diff,
            "{name}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("[Git output truncated]")),
            "{name}"
        );
        if !has_diff {
            assert!(
                texts.iter().any(|t| t == disk),
                "disk fallback missing for {name}"
            );
        }
        assert_eq!(std::fs::read_to_string(cwd.join(name)).unwrap(), *disk);
        spi030_click(cx, &mut vctx, "close-file-pane");
    }
    assert_eq!(spi037_git(&cwd, &["diff", "--cached", "--raw"]), index);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

// SPI-038 drives the production Send / Open file path with actual disposable
// Git repositories. Only the external Pi text response is scripted.
#[gpui::test]
async fn spi038_untracked_is_new_and_inapplicable_diffs_show_current_contents(
    cx: &mut TestAppContext,
) {
    for variant in [
        "untracked",
        "empty-new",
        "unchanged",
        "non-git",
        "no-git",
        "unborn",
        "external-non-git",
        "nested-unborn",
    ] {
        let fixture = DisposableFixture::create();
        let has_head = !matches!(variant, "non-git" | "unborn");
        let disk = if variant == "empty-new" {
            ""
        } else {
            "SPI038 current contents\nsecond line\n"
        };
        if has_head {
            dirty_git_fixture(&fixture);
        } else if variant == "unborn" {
            fixture_git(&fixture, &["init", "-b", "unborn-fixture"]);
        }
        if matches!(variant, "unchanged" | "no-git") {
            std::fs::write(fixture.project_dir().join("visible.txt"), disk).unwrap();
            fixture_git(&fixture, &["add", "visible.txt"]);
            fixture_git(&fixture, &["commit", "-m", "Disposable SPI038 baseline"]);
        }
        install_inspecting_pi(&fixture, "print('Ready')");
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        if variant == "no-git" {
            std::fs::remove_file(fixture.root().join("bin/git")).unwrap();
        }
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        let cwd = std::path::PathBuf::from(
            texts
                .iter()
                .find_map(|t| t.strip_prefix("Effective working path: "))
                .unwrap(),
        );
        let path = match variant {
            "external-non-git" => fixture.root().join("outside.txt"),
            "nested-unborn" => {
                let nested = cwd.join("nested-repository");
                std::fs::create_dir(&nested).unwrap();
                spi037_git(&nested, &["init", "-b", "unborn-fixture"]);
                nested.join("visible.txt")
            }
            // Literal pathspec punctuation and a new subdirectory absent in HEAD.
            "untracked" => {
                std::fs::create_dir(cwd.join("new folder")).unwrap();
                cwd.join("new folder/:(glob)*.txt")
            }
            _ => cwd.join("visible.txt"),
        };
        std::fs::write(&path, disk).unwrap();
        let index = if has_head {
            Some(spi037_git(&cwd, &["diff", "--cached", "--raw"]))
        } else {
            None
        };
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        vctx.simulate_click(composer.center(), gpui::Modifiers::none());
        vctx.simulate_keystrokes("cmd-a");
        vctx.simulate_input(&format!("Open `{}`", path.display()));
        spi030_click(cx, &mut vctx, "send-message");
        let selector: &'static str =
            Box::leak(format!("file-link-{}", path.display()).into_boxed_str());
        spi030_click(cx, &mut vctx, selector);
        let texts = read_a11y_texts(cx, *window);
        let is_new = matches!(variant, "untracked" | "empty-new");
        assert_eq!(
            texts.iter().any(|t| t == "New file (not in HEAD)"),
            is_new,
            "{variant}: {texts:?}"
        );
        assert_eq!(
            texts.iter().any(|t| t == "Working tree changes"),
            is_new,
            "{variant}: {texts:?}"
        );
        if is_new {
            let head = spi037_git(&cwd, &["rev-parse", "HEAD"]);
            assert!(
                texts
                    .iter()
                    .any(|t| t == &format!("Baseline: HEAD {}", head.trim())),
                "{variant}: {texts:?}"
            );
            if !disk.is_empty() {
                assert!(
                    texts.iter().any(|t| t == "1 + SPI038 current contents"),
                    "{variant}: {texts:?}"
                );
            }
            assert!(
                !texts.iter().any(|t| t.contains("− SPI038")),
                "{variant}: {texts:?}"
            );
        } else {
            assert!(texts.iter().any(|t| t == disk), "{variant}: {texts:?}");
            assert!(
                texts.iter().any(|t| t == "Read-only file contents"),
                "{variant}: {texts:?}"
            );
            assert!(
                !texts
                    .iter()
                    .any(|t| t.starts_with("Baseline: HEAD") || t == "On disk"),
                "{variant}: {texts:?}"
            );
        }
        // Typing into the pane cannot edit the file or become a stage action.
        vctx.simulate_input("MUST_NOT_EDIT_SPI038");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), disk);
        if let Some(index) = index {
            assert_eq!(spi037_git(&cwd, &["diff", "--cached", "--raw"]), index);
        }
        eprintln!("SPI038 {variant}: new={is_new}; current contents and index preserved");
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

// SPI-039: external filesystem changes, real Git, same production Open file
// action and visible a11y assertions. Pi text is scripted, time is controlled.
fn spi039_tick(cx: &mut TestAppContext, vctx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    settle_for_a11y(cx, vctx);
}

#[gpui::test]
async fn spi039_open_pane_refreshes_disk_head_errors_and_recovers_without_reopening(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let baseline = "SPI039 HEAD contents\n";
    std::fs::write(fixture.project_dir().join("visible.txt"), baseline).unwrap();
    fixture_git(&fixture, &["add", "visible.txt"]);
    fixture_git(&fixture, &["commit", "-m", "Disposable SPI039 baseline"]);
    install_inspecting_pi(&fixture, "print('Ready')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    let path = cwd.join("visible.txt");
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Open visible.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-visible.txt");
    assert!(read_a11y_texts(cx, *window).iter().any(|t| t == baseline));

    std::fs::write(&path, "SPI039 external edit\n").unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 external edit"),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "1 − SPI039 HEAD contents"),
        "{texts:?}"
    );

    // Revert disk, while leaving a different staged version in the index.
    spi037_git(&cwd, &["add", "visible.txt"]);
    let index = spi037_git(&cwd, &["show", ":visible.txt"]);
    std::fs::write(&path, baseline).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == baseline), "{texts:?}");
    assert!(
        !texts
            .iter()
            .any(|t| t == "Working tree changes" || t == "On disk")
    );
    assert_eq!(spi037_git(&cwd, &["show", ":visible.txt"]), index);

    std::fs::remove_file(&path).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t.contains("no longer exists")),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t == baseline || t.contains("1 − SPI039"))
    );
    std::fs::write(&path, "SPI039 recovered\n").unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 recovered"),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|t| t.contains("no longer exists")));

    // Updating only HEAD must also clear the diff (disk metadata unchanged).
    spi037_git(&cwd, &["add", "visible.txt"]);
    spi037_git(
        &cwd,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Recovered baseline",
        ],
    );
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "SPI039 recovered\n"), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "Working tree changes"));
    for (bytes, error) in [
        (&b"binary\0"[..], "binary data"),
        (&b"\xff"[..], "not UTF-8"),
    ] {
        std::fs::write(&path, bytes).unwrap();
        spi039_tick(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(texts.iter().any(|t| t.contains(error)), "{texts:?}");
        assert!(
            !texts
                .iter()
                .any(|t| t == "SPI039 recovered\n" || t == "Working tree changes")
        );
    }
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t.contains("not a regular file")),
        "{texts:?}"
    );
    std::fs::remove_dir(&path).unwrap();
    // Atomic replacement (as used by editors), with same-length content.
    std::fs::write(cwd.join("replacement"), "SPI039 replaced!\n").unwrap();
    std::fs::rename(cwd.join("replacement"), &path).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 replaced!"),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|t| t.contains("not a regular file")));
    assert_eq!(
        std::fs::read_to_string(fixture.project_dir().join("visible.txt")).unwrap(),
        baseline
    );
    // Refresh never steals or replaces pane focus: Escape still closes it.
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Read-only file pane")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi039_refresh_stays_with_chat_worktree_and_original_link_and_stops_on_close(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    std::fs::write(
        fixture.project_dir().join("visible.txt"),
        "SPI039 baseline\n",
    )
    .unwrap();
    fixture_git(&fixture, &["add", "visible.txt"]);
    fixture_git(
        &fixture,
        &["commit", "-m", "Disposable SPI039 context baseline"],
    );
    install_inspecting_pi(&fixture, "print('Ready')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd_a = effective_path(cx, &window);
    let path_a = cwd_a.join("visible.txt");
    // The requested path, not the first canonical target, must be re-read.
    let link = cwd_a.join("linked.txt");
    std::os::unix::fs::symlink(&path_a, &link).unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("Open visible.txt linked.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-linked.txt");
    std::fs::write(cwd_a.join("alternate.txt"), "SPI039 symlink retarget\n").unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(cwd_a.join("alternate.txt"), &link).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 symlink retarget"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Resolved path: {}", cwd_a.join("alternate.txt").display()))
    );
    // Switching the file cancels the previous refresh loop.
    spi030_click(cx, &mut vctx, "file-link-visible.txt");
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    let cwd_b = effective_path(cx, &window);
    assert_ne!(cwd_a, cwd_b);
    let path_b = cwd_b.join("visible.txt");
    std::fs::write(&path_b, "SPI039 worktree B\n").unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Open visible.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-visible.txt");
    std::fs::write(&path_a, "SPI039 worktree A while hidden\n").unwrap();
    std::fs::write(&path_b, "SPI039 worktree B refreshed\n").unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 worktree B refreshed"),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("worktree A") || t.contains("symlink retarget"))
    );
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "1 + SPI039 worktree A while hidden"),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("worktree B") || t.contains("symlink retarget"))
    );
    spi030_click(cx, &mut vctx, "close-file-pane");
    std::fs::remove_file(path_a).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        !texts
            .iter()
            .any(|t| t == "Read-only file pane" || t.contains("no longer exists"))
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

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
        include_str!("support/spi043_rpc.py"),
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
    std::fs::write(&executable, include_str!("support/spi043_rpc.py")).unwrap();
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
        include_str!("support/spi043_rpc.py"),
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
        include_str!("support/spi044_rpc.py"),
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
        include_str!("support/spi044_rpc.py"),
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
        include_str!("support/spi044_rpc.py"),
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

// SPI-045: drive the production slash/selector/send controls. Only Pi's external
// executable/SDK boundary is scripted; filesystem, guard, session ownership and
// all UI behavior are real. Native actual-Pi evidence is recorded separately.
fn install_spi045_history(fixture: &DisposableFixture) -> std::path::PathBuf {
    let history = install_spi031_history(fixture);
    let mut entries: Vec<serde_json::Value> = std::fs::read_to_string(&history)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    entries.push(serde_json::json!({"type":"message", "message":{
        "role":"user", "content":"SPI045 selected second question"
    }}));
    // Explicit entry IDs and parents make the fixture's fork-before contract
    // independent of how production happens to render the selected row.
    for (index, entry) in entries.iter_mut().enumerate().skip(1) {
        entry["id"] = serde_json::json!(format!("turn-{index}"));
        entry["parentId"] = if index == 1 {
            serde_json::Value::Null
        } else {
            serde_json::json!(format!("turn-{}", index - 1))
        };
    }
    std::fs::write(
        &history,
        entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
    )
    .unwrap();
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("support/spi045_rpc.py"),
    )
    .unwrap();
    history
}

fn spi045_slash(cx: &mut TestAppContext, vctx: &mut VisualTestContext, command: &str) {
    spi030_click(cx, vctx, "chat-composer");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input(command);
    settle_for_a11y(cx, vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, vctx);
}

fn spi045_session_files(history: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(history.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .collect();
    files.sort();
    files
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

// SPI-053: the test scheduler normally executes blocking RPC reads inline.
// Move only the queued background read onto a real thread; the production
// foreground callback and every UI action still run in TestAppContext. A loopback TCP
// socket handshake proves Pi reached the request and cannot answer until release.
struct Spi053PendingRead {
    stream: std::net::TcpStream,
    worker: Option<std::thread::JoinHandle<()>>,
}

fn spi053_click_quit(cx: &mut TestAppContext, vctx: &mut VisualTestContext, label: &str) {
    vctx.simulate_keystrokes(if label == "Stay Open" {
        "tab enter"
    } else {
        "tab tab enter"
    });
    settle_for_a11y(cx, vctx);
}

impl Spi053PendingRead {
    fn start(
        cx: &mut TestAppContext,
        vctx: &mut VisualTestContext,
        socket: &std::path::Path,
    ) -> Self {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(socket, listener.local_addr().unwrap().port().to_string()).unwrap();
        listener.set_nonblocking(true).unwrap();
        // Prepare the command before spawning, so the only queued background
        // work is its RPC read (not layout, readiness, or draft persistence).
        vctx.update(|window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx)
        });
        // This barrier deliberately mixes external I/O with the deterministic
        // scheduler. GPUI requires opting in before the worker wakes a local task.
        cx.dispatcher.allow_parking();
        let dispatcher = cx.dispatcher.clone();
        let worker = std::thread::spawn(move || {
            assert!(dispatcher.tick(true), "the migrated RPC must be queued");
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "Pi never reached the barrier"
                    );
                    std::thread::yield_now();
                }
                Err(error) => panic!("barrier accept: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut ready = [0];
        stream.read_exact(&mut ready).unwrap();
        assert_eq!(ready, [b'R']);
        assert!(!worker.is_finished(), "the read must still be held");
        settle_for_a11y(cx, vctx);
        Self {
            stream,
            worker: Some(worker),
        }
    }

    fn release(&mut self, cx: &mut TestAppContext, vctx: &mut VisualTestContext) {
        use std::io::Write;
        self.stream.write_all(b"G").unwrap();
        self.worker.take().unwrap().join().unwrap();
        settle_for_a11y(cx, vctx);
    }
}

impl Drop for Spi053PendingRead {
    fn drop(&mut self) {
        // Release on assertion failure too: never strand a child or test thread.
        use std::io::Write;
        if let Some(worker) = self.worker.take() {
            let _ = self.stream.write_all(b"G");
            let _ = worker.join();
        }
    }
}

fn spi053_install_barrier(fixture: &DisposableFixture, kind: &str) -> std::path::PathBuf {
    let socket = fixture.root().join("rpc-barrier-port");
    let script = include_str!("support/spi045_rpc.py").replace(
        "    kind = request['type']",
        &format!(
            r#"    kind = request['type']
    if kind == {kind:?} and (root / 'hold-read').exists():
        import socket
        with socket.socket(socket.AF_INET) as barrier:
            barrier.settimeout(10)
            barrier.connect(('127.0.0.1', int((root / 'rpc-barrier-port').read_text())))
            barrier.sendall(b'R')
            assert barrier.recv(1) == b'G'
        (root / 'hold-read').unlink()
"#
        ),
    );
    std::fs::write(fixture.root().join("bin/pi"), script).unwrap();
    std::fs::write(fixture.root().join("hold-read"), "").unwrap();
    socket
}

#[gpui::test]
async fn spi053_pending_statistics_dismiss_navigation_edit_rejections_and_quit_wait(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let socket = spi053_install_barrier(&fixture, "get_session_stats");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/session");
    settle_for_a11y(cx, &mut vctx);
    let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Loading session statistics"))
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Session information")
    );
    // Repeat the migrated action while its first result is still outstanding.
    spi045_slash(cx, &mut vctx, "/session");
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Session information")
    );
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("original pending draft");
    vctx.simulate_keystrokes("enter enter");
    settle_for_a11y(cx, &mut vctx);
    assert_composer_text_and_caret(cx, &mut vctx, &window, "original pending draft", 22);
    for _ in 0..2 {
        spi030_click(cx, &mut vctx, "delete-session");
        spi030_click(cx, &mut vctx, "confirm-delete");
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.contains("Deletion blocked:"))
        );
        spi030_click(cx, &mut vctx, "close-delete");
    }
    assert_eq!(std::fs::read(&history).unwrap(), original);
    // Actual sidebar navigation to another chat, which remains editable/usable.
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("new chat retained draft");
    vctx.simulate_keystrokes("shift-left shift-left");
    settle_for_a11y(cx, &mut vctx);
    // Menu/keyboard quit remains available even when the owner is not selected.
    vctx.simulate_keystrokes("cmd-q");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Still waiting for Pi to finish the statistics"))
    );
    // Stay Open allows us to inspect the retained selection after settlement.
    // The second test below exercises Stop Runs and Quit through completion.
    spi053_click_quit(cx, &mut vctx, "Stay Open");
    pending.release(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Session information")
    );
    window
        .update(cx, |root, w, cx| {
            assert_eq!(
                root.text_for_range(0..usize::MAX, &mut None, w, cx)
                    .as_deref(),
                Some("new chat retained draft")
            );
            assert_eq!(
                root.selected_text_range(false, w, cx).unwrap().range,
                21..23
            );
        })
        .unwrap();
    // A resumed session is now an open chat row, not a saved-only session row.
    spi030_click(cx, &mut vctx, "unsent-chat-1");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "original pending draft", 22);
    spi045_slash(cx, &mut vctx, "/session");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Messages — Total: 4 · User: 2 · Assistant: 1")
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi053_pending_copy_failure_preserves_draft_selection_clipboard_and_quit_recovery(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let socket = spi053_install_barrier(&fixture, "get_last_assistant_text");
    std::fs::write(fixture.root().join("copy-fail"), "").unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    cx.update(|cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("SPI053 sentinel".into()))
    });
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/copy");
    settle_for_a11y(cx, &mut vctx);
    let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
    spi045_slash(cx, &mut vctx, "/copy");
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("copy retained draft");
    vctx.simulate_keystrokes("enter shift-left shift-left");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("cmd-q");
    settle_for_a11y(cx, &mut vctx);
    spi053_click_quit(cx, &mut vctx, "Stop Runs and Quit");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Still waiting for Pi to finish the copy"))
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    pending.release(cx, &mut vctx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Could not confirm the copy. Stay Open to see recovery details."))
    );
    spi053_click_quit(cx, &mut vctx, "Stay Open");
    assert_eq!(
        cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        "SPI053 sentinel"
    );
    window
        .update(cx, |root, w, cx| {
            assert_eq!(
                root.text_for_range(0..usize::MAX, &mut None, w, cx)
                    .as_deref(),
                Some("copy retained draft")
            );
            assert_eq!(
                root.selected_text_range(false, w, cx).unwrap().range,
                17..19
            );
        })
        .unwrap();
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("connection was closed"))
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// SPI-049: /quit is a built-in command that routes through the same
// application quit action as the menu. From an idle chat the guard settles
// immediately, the command draft is consumed, the chooser resets, and nothing
// is ever delivered to Pi. The busy-run acceptance (run A active + idle chat
// B -> /quit -> Stay Open / Stop Runs and Quit) lives in tests/native_spi049.py:
// the backend scheduler runs the owned Pi child to completion, so it cannot
// hold a run busy across the guard the way a native window can.
#[gpui::test]
async fn spi049_quit_command_consumes_draft_and_routes_without_sending(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    // Replace the seeded draft with the /quit command draft.
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("/quit");
    settle_for_a11y(cx, &mut vctx);
    // Activation is the same user-facing path as the menu quit.
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    // Quit enters an irreversible asynchronous child-cleanup phase rather
    // than exposing an editable composer behind a no-op test-platform quit.
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text == "Closing Simple Pi IDE")
    );
    assert!(
        vctx.debug_bounds("slash-chooser").is_none(),
        "the chooser must reset after activating /quit"
    );
    // Nothing was delivered to Pi: the command draft was never sent.
    assert!(
        !fixture.root().join("inbox.json").exists(),
        "the /quit draft must never reach the Pi boundary"
    );
    // The platform quit is a no-op here. Production has already closed the
    // window-owned child registry and must not offer Stay Open / Send again.
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text == "Closing Simple Pi IDE")
    );
    let drafts = std::fs::read_to_string(fixture.root().join("state/drafts.json")).unwrap();
    assert!(
        !drafts.contains("/quit"),
        "the command draft must be consumed"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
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
    let long = (0..60)
        .map(|i| format!("line {i} 🙂\n"))
        .collect::<String>();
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
    install_spi026_profile(&fixture, spi026_profile());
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
    install_spi026_profile(&fixture, spi026_profile());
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
    install_spi026_profile(&fixture, spi026_profile());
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
    assert!(folder.right() <= rename.left(), "folder sits beside rename");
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
    install_spi026_profile(&fixture, spi026_profile());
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
async fn delete_confirmation_is_a_popup_over_chat_and_blocks_background_input(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    spi030_click(cx, &mut vctx, "saved-session-0-0");
    vctx.simulate_input("Keep this draft behind the popup");
    settle_for_a11y(cx, &mut vctx);
    let project_bounds = vctx.debug_bounds("project-entry-0").unwrap();
    let transcript_bounds = vctx.debug_bounds("chat-transcript").unwrap();
    spi030_click(cx, &mut vctx, "delete-session");
    assert_eq!(
        vctx.debug_bounds("project-entry-0"),
        Some(project_bounds),
        "confirmation must leave the sidebar visible"
    );
    assert_eq!(
        vctx.debug_bounds("chat-transcript"),
        Some(transcript_bounds),
        "confirmation must leave the current conversation in place"
    );
    let popup_texts = read_a11y_texts(cx, *window);
    for expected in [
        "Delete chat?",
        "Cancel",
        "Delete",
        "Close deletion popup",
        "This moves “Resume fixture” to Trash. Project files and worktrees are not deleted.",
    ] {
        assert!(
            popup_texts.iter().any(|t| t == expected),
            "{expected}: {popup_texts:?}"
        );
    }
    assert!(!popup_texts.iter().any(|t| t.starts_with("History:")
        || t.contains("both IDE and CLI history")
        || t.starts_with("Close this history in Pi CLI")));
    let cancel_bounds = vctx.debug_bounds("cancel-delete").unwrap();
    let delete_bounds = vctx.debug_bounds("confirm-delete").unwrap();
    assert!(
        cancel_bounds.right() <= delete_bounds.left(),
        "Cancel should precede Delete on the right-aligned footer"
    );
    let close_bounds = vctx
        .debug_bounds("close-delete")
        .expect("top-right close icon");
    assert!(close_bounds.top() < cancel_bounds.top());
    let popup = vctx.debug_bounds("delete-popup").unwrap();
    assert!(
        popup.size.width <= gpui::px(560.) && popup.size.height <= gpui::px(480.),
        "confirmation should be a compact popup: {popup:?}"
    );
    // The full-window backdrop must prevent pointer and text input reaching
    // the still-rendered workspace, not merely paint over it.
    spi030_click(cx, &mut vctx, "close-delete");
    assert!(vctx.debug_bounds("delete-popup").is_none());
    assert_eq!(std::fs::read(&history).unwrap(), original);
    spi030_click(cx, &mut vctx, "delete-session");
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    vctx.simulate_input("must not reach the composer");
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "Keep this draft behind the popup")
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("must not reach the composer") || t == "Unsent chat 3")
    );
    spi030_click(cx, &mut vctx, "delete-session");
    vctx.simulate_keystrokes("tab tab tab tab space");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("delete-popup").is_none(),
        "Tab must stay within the popup; Space on Close dismisses it"
    );
    assert_eq!(std::fs::read(&history).unwrap(), original);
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
async fn project_delete_requires_confirmation_and_discards_its_drafts(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let state = fixture.root().join("state");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch.clone()).await;
    let original_projects = std::fs::read(state.join("projects.json")).unwrap();
    let original_drafts = std::fs::read(state.join("drafts.json")).unwrap();
    spi030_click(cx, &mut vctx, "remove-project-control");
    assert!(vctx.debug_bounds("delete-popup").is_some());
    assert_eq!(read_project_state(cx, &window).0, 1);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text == "Delete project and all sessions?")
    );
    spi030_click(cx, &mut vctx, "cancel-delete");
    assert_eq!(
        std::fs::read(state.join("projects.json")).unwrap(),
        original_projects
    );
    assert_eq!(
        std::fs::read(state.join("drafts.json")).unwrap(),
        original_drafts
    );
    spi030_click(cx, &mut vctx, "remove-project-control");
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert_eq!(read_project_state(cx, &window), (0, None));
    assert!(vctx.debug_bounds("unsent-chat-0").is_none());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(
            &std::fs::read(state.join("drafts.json")).unwrap()
        )
        .unwrap(),
        serde_json::json!({"version": 1, "records": []})
    );
    assert!(fixture.project_dir().is_dir());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(read_project_state(cx, &reopened).0, 0);
    assert!(vctx.debug_bounds("unsent-chat-0").is_none());
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn project_delete_trashes_all_owned_histories_and_preserves_other_groups_and_files(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let opened = install_spi031_history(&fixture);
    let state = fixture.root().join("state");
    let owner = fixture.project_dir().canonicalize().unwrap();
    let other = fixture.root().join("other-project");
    let worktree = fixture.root().join("retained-worktree");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(worktree.join("sentinel"), "keep this working file").unwrap();
    let foreign = spi030_cli_history(&fixture, &other, "foreign-session", "Foreign session");
    let foreign_bytes = std::fs::read(&foreign).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch.clone()).await;
    spi030_click(cx, &mut vctx, "saved-session-0-0");
    let writer: libc::pid_t = std::fs::read_to_string(fixture.root().join("resume-active"))
        .unwrap()
        .parse()
        .unwrap();
    let unopened = spi030_cli_history(&fixture, &owner, "unopened-session", "Unopened session");
    let associated = spi030_cli_history(
        &fixture,
        &worktree,
        "00000000-0000-4000-8000-000000000060",
        "Worktree session",
    );
    std::fs::create_dir_all(state.join("session-associations")).unwrap();
    std::fs::write(
        state.join("session-associations/00000000-0000-4000-8000-000000000060.json"),
        serde_json::json!({"version":1,"session_id":"00000000-0000-4000-8000-000000000060",
            "session_file":associated, "project_path":owner, "effective_cwd":worktree})
        .to_string(),
    )
    .unwrap();
    spi030_click(cx, &mut vctx, "new-chat-project-0"); // id 2, plus the original unsent chat 0.
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![other.clone()]));
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "new-chat-project-1"); // id 3.
    spi030_click(cx, &mut vctx, "new-chat-project-chat"); // id 4, kept active throughout deletion.
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Keep standalone draft");
    spi030_click(cx, &mut vctx, "remove-project-0");
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(vctx.debug_bounds("delete-popup").is_none());
    assert_eq!(read_project_state(cx, &window), (1, None));
    assert!(!opened.exists());
    assert!(
        !unopened.exists(),
        "fresh discovery must include histories absent from the sidebar cache"
    );
    assert!(
        !associated.exists(),
        "associated worktree histories are part of the project"
    );
    assert_eq!(
        unsafe { libc::kill(writer, 0) },
        -1,
        "owned idle Pi writer must be reaped before Trash"
    );
    assert_eq!(std::fs::read(&foreign).unwrap(), foreign_bytes);
    assert_eq!(
        std::fs::read_to_string(worktree.join("sentinel")).unwrap(),
        "keep this working file"
    );
    assert!(owner.is_dir());
    assert!(vctx.debug_bounds("unsent-chat-0").is_none());
    assert!(vctx.debug_bounds("unsent-chat-2").is_none());
    assert!(vctx.debug_bounds("unsent-chat-3").is_some());
    assert!(vctx.debug_bounds("unsent-chat-4").is_some());
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep standalone draft", 21);
    let drafts: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state.join("drafts.json")).unwrap()).unwrap();
    assert!(
        drafts["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|draft| draft["project"] != owner.display().to_string())
    );
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![owner.clone()]));
    settle_for_a11y(cx, &mut vctx);
    assert!(
        vctx.debug_bounds("saved-session-1-0").is_none(),
        "readding a project must not resurrect deleted sessions"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("saved-session-1-0").is_none());
    assert_eq!(std::fs::read(&foreign).unwrap(), foreign_bytes);
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn project_delete_discovery_failure_keeps_everything_and_can_retry(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let bytes = std::fs::read(&history).unwrap();
    let state = fixture.root().join("state");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let drafts = std::fs::read(state.join("drafts.json")).unwrap();
    let projects = std::fs::read(state.join("projects.json")).unwrap();
    std::fs::write(fixture.root().join("sdk-fail"), "").unwrap();
    spi030_click(cx, &mut vctx, "remove-project-0");
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text.starts_with("Could not verify the complete session list."))
    );
    assert_eq!(std::fs::read(&history).unwrap(), bytes);
    assert_eq!(std::fs::read(state.join("drafts.json")).unwrap(), drafts);
    assert_eq!(
        std::fs::read(state.join("projects.json")).unwrap(),
        projects
    );
    assert_eq!(read_project_state(cx, &window).0, 1);
    std::fs::remove_file(fixture.root().join("sdk-fail")).unwrap();
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert_eq!(read_project_state(cx, &window).0, 0);
    assert!(!history.exists());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn project_delete_storage_failures_report_actual_state_and_allow_retry(
    cx: &mut TestAppContext,
) {
    for blocked in ["drafts.json", "projects.json"] {
        let fixture = DisposableFixture::create();
        let history = install_spi031_history(&fixture);
        let state = fixture.root().join("state");
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let store = state.join(blocked);
        let original = std::fs::read(&store).unwrap();
        std::fs::remove_file(&store).unwrap();
        std::fs::create_dir(&store).unwrap();
        spi030_click(cx, &mut vctx, "remove-project-0");
        spi030_click(cx, &mut vctx, "confirm-delete");
        assert_eq!(
            read_project_state(cx, &window).0,
            1,
            "project stays until both stores are saved"
        );
        assert!(
            !history.exists(),
            "already-completed Trash operations are reported, not rolled back or hidden"
        );
        let texts = read_a11y_texts(cx, *window);
        if blocked == "drafts.json" {
            assert!(texts.iter().any(|text| text.starts_with(
                "Saved sessions were moved to Trash, but draft deletion could not be saved."
            )));
            assert!(vctx.debug_bounds("unsent-chat-0").is_some());
        } else {
            assert!(texts.iter().any(|text| text.starts_with(
                "All sessions were deleted, but removing the project from projects.json failed."
            )));
            assert!(vctx.debug_bounds("unsent-chat-0").is_none());
        }
        // A metadata-only retry must not rediscover or delete histories that
        // appeared after the already-completed Trash/draft effects.
        let late_history = if blocked == "projects.json" {
            let path = spi030_cli_history(
                &fixture,
                &fixture.project_dir(),
                "later-history",
                "Created after deletion",
            );
            std::fs::write(fixture.root().join("sdk-fail"), "").unwrap();
            Some(path)
        } else {
            None
        };
        std::fs::remove_dir(&store).unwrap();
        std::fs::write(&store, &original).unwrap();
        spi030_click(cx, &mut vctx, "confirm-delete");
        assert_eq!(read_project_state(cx, &window).0, 0);
        if let Some(path) = late_history {
            assert!(
                path.is_file(),
                "metadata Retry cannot authorize another Trash pass"
            );
        }
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(
                &std::fs::read(state.join("drafts.json")).unwrap()
            )
            .unwrap(),
            serde_json::json!({"version": 1, "records": []})
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(
                &std::fs::read(state.join("projects.json")).unwrap()
            )
            .unwrap(),
            serde_json::json!({"version": 1, "records": []})
        );
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn project_delete_partial_trash_failure_keeps_remaining_sessions_and_retries(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let state = fixture.root().join("state");
    let owner = fixture.project_dir().canonicalize().unwrap();
    let mut histories = Vec::new();
    for (folder, suffix) in [("a-store", "000000000081"), ("z-store", "000000000082")] {
        let id = format!("00000000-0000-4000-8000-{suffix}");
        let source = spi030_cli_history(&fixture, &owner, &id, folder);
        let directory = fixture.root().join(folder);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{id}.jsonl"));
        std::fs::rename(source, &path).unwrap();
        std::fs::create_dir_all(state.join("session-associations")).unwrap();
        std::fs::write(
            state
                .join("session-associations")
                .join(format!("{id}.json")),
            serde_json::json!({"version":1,"session_id":id,"session_file":path,
                "project_path":owner,"effective_cwd":owner})
            .to_string(),
        )
        .unwrap();
        histories.push(path);
    }
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let blocked_dir = histories[1].parent().unwrap();
    std::fs::set_permissions(blocked_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    spi030_click(cx, &mut vctx, "remove-project-0");
    spi030_click(cx, &mut vctx, "confirm-delete");
    std::fs::set_permissions(blocked_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!histories[0].exists());
    assert!(histories[1].exists());
    assert_eq!(read_project_state(cx, &window).0, 1);
    assert!(
        vctx.debug_bounds("unsent-chat-0").is_some(),
        "drafts are retained after partial Trash failure"
    );
    assert!(read_a11y_texts(cx, *window).iter().any(|text| {
        text.starts_with("1 saved session(s) moved to Trash; 1 could not be deleted.")
    }));
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(!histories[1].exists());
    assert_eq!(read_project_state(cx, &window).0, 0);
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

// SPI-054: keep the actual production UI/RPC lifecycle, substituting only Pi.
// A socket barrier holds the external request until the test explicitly releases it.
fn spi054_install_barrier(
    fixture: &DisposableFixture,
    script: &str,
    kind: &str,
) -> std::path::PathBuf {
    let socket = fixture.root().join("rpc-barrier-port");
    let script = script.replace(
        "    kind = request['type']",
        &format!(
            r#"    kind = request['type']
    if kind == {kind:?} and (root / 'hold-read').exists():
        import socket
        with socket.socket(socket.AF_INET) as barrier:
            barrier.settimeout(10)
            barrier.connect(('127.0.0.1', int((root / 'rpc-barrier-port').read_text())))
            barrier.sendall(b'R')
            assert barrier.recv(1) == b'G'
        (root / 'hold-read').unlink()
"#
        ),
    );
    std::fs::write(fixture.root().join("bin/pi"), script).unwrap();
    std::fs::write(fixture.root().join("hold-read"), "").unwrap();
    socket
}

#[gpui::test]
async fn spi054_pending_tree_dismissal_keeps_ownership_and_preserves_other_chat_draft(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let socket =
        spi054_install_barrier(&fixture, include_str!("support/spi044_rpc.py"), "get_tree");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/tree");
    settle_for_a11y(cx, &mut vctx);
    let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Loading the session tree from Pi"))
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    spi045_slash(cx, &mut vctx, "/tree");
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "History tree")
    );
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("tree owner draft");
    vctx.simulate_keystrokes("enter enter");
    settle_for_a11y(cx, &mut vctx);
    assert_composer_text_and_caret(cx, &mut vctx, &window, "tree owner draft", 16);
    spi030_click(cx, &mut vctx, "delete-session");
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Deletion blocked:"))
    );
    spi030_click(cx, &mut vctx, "close-delete");
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("other tree draft");
    vctx.simulate_keystrokes("shift-left shift-left");
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("cmd-q");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Still waiting for Pi to finish the tree listing"))
    );
    spi053_click_quit(cx, &mut vctx, "Stay Open");
    pending.release(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "History tree")
    );
    window
        .update(cx, |root, w, cx| {
            assert_eq!(
                root.text_for_range(0..usize::MAX, &mut None, w, cx)
                    .as_deref(),
                Some("other tree draft")
            );
            assert_eq!(
                root.selected_text_range(false, w, cx).unwrap().range,
                14..16
            );
        })
        .unwrap();
    spi030_click(cx, &mut vctx, "unsent-chat-1");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "tree owner draft", 16);
    spi045_slash(cx, &mut vctx, "/tree");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("branching history · 3 entries"))
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert!(
        std::fs::read_to_string(fixture.root().join("tree-leaf"))
            .unwrap()
            .ends_with("0042")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi054_pending_navigation_is_exclusive_after_dismissal_and_quit_waits(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let socket = spi054_install_barrier(&fixture, include_str!("support/spi044_rpc.py"), "prompt");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi045_slash(cx, &mut vctx, "/tree");
    vctx.simulate_keystrokes("down down");
    settle_for_a11y(cx, &mut vctx);
    let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
    vctx.simulate_keystrokes("enter enter escape");
    settle_for_a11y(cx, &mut vctx);
    spi045_slash(cx, &mut vctx, "/tree");
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "History tree")
    );
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("navigation retained draft");
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "delete-session");
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Deletion blocked:"))
    );
    spi030_click(cx, &mut vctx, "close-delete");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "navigation retained draft", 25);
    vctx.simulate_keystrokes("cmd-q");
    settle_for_a11y(cx, &mut vctx);
    spi053_click_quit(cx, &mut vctx, "Stop Runs and Quit");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Still waiting for Pi to finish the tree navigation"))
    );
    pending.release(cx, &mut vctx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Could not confirm"))
    );
    // Settlement has now committed Quit. The scripted platform does not
    // terminate, but it must not offer a fake Stay Open after children close.
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text == "Closing Simple Pi IDE")
    );
    // Saved-session drafts are memory-only; their preservation was checked
    // before committing Quit, rather than inventing a persistence contract.
    assert_eq!(std::fs::read(&history).unwrap(), original);
    assert!(
        std::fs::read_to_string(fixture.root().join("tree-leaf"))
            .unwrap()
            .ends_with("0043")
    );
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "History tree")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi054_pending_unconfirmed_rename_quit_retains_reopen_guidance(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let socket = spi054_install_barrier(
        &fixture,
        include_str!("support/spi033_rpc.py"),
        "set_session_name",
    );
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi030_click(cx, &mut vctx, "rename-chat");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("SPI054 uncertain name");
    settle_for_a11y(cx, &mut vctx);
    std::fs::write(fixture.root().join("rename-disconnect"), "").unwrap();
    let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
    vctx.simulate_keystrokes("enter escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Saving name…"))
    );
    vctx.simulate_keystrokes("cmd-q");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Pi is saving a session name"))
    );
    spi053_click_quit(cx, &mut vctx, "Stay Open");
    vctx.simulate_keystrokes("cmd-q");
    settle_for_a11y(cx, &mut vctx);
    spi053_click_quit(cx, &mut vctx, "Stop Runs and Quit");
    pending.release(cx, &mut vctx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    settle_for_a11y(cx, &mut vctx);
    assert!(read_a11y_texts(cx, *window).iter().any(|t| t.contains("Could not confirm the rename. Stay Open to see recovery details.")));
    spi053_click_quit(cx, &mut vctx, "Stay Open");
    assert!(read_a11y_texts(cx, *window).iter().any(|t| t.contains("Could not confirm the rename. The displayed name was not changed")));
    spi030_click(cx, &mut vctx, "cancel-rename");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "Resume fixture" || t == "Resume fixture in Disposable project")
    );
    assert!(!texts.iter().any(|t| t.contains("SPI054 uncertain name")));
    assert!(
        std::fs::read_to_string(&history)
            .unwrap()
            .contains("SPI054 uncertain name")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi054_tree_invalid_target_unsupported_and_failed_navigation_keep_history(
    cx: &mut TestAppContext,
) {
    for mode in ["invalid-target", "unsupported", "unavailable"] {
        let fixture = DisposableFixture::create();
        let history = install_spi031_history(&fixture);
        let original = std::fs::read(&history).unwrap();
        let script = include_str!("support/spi044_rpc.py");
        let script = match mode {
            // Model a stale target: it was present in the listed tree but Pi
            // no longer accepts it when the user confirms.
            "invalid-target" => script.replace(
                "if target in (ROOT_ID, ANSWER_ID, BRANCH_ID):",
                "if target in (ROOT_ID, ANSWER_ID):",
            ),
            "unsupported" => script.replace("if extension_loaded:", "if False:"),
            _ => script.to_owned(),
        };
        std::fs::write(fixture.root().join("bin/pi"), script).unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        spi045_slash(cx, &mut vctx, "/tree");
        vctx.simulate_keystrokes("down down");
        settle_for_a11y(cx, &mut vctx);
        if mode == "unavailable" {
            std::fs::write(fixture.root().join("tree-fail"), "").unwrap();
        }
        vctx.simulate_keystrokes("enter");
        settle_for_a11y(cx, &mut vctx);
        let expected = match mode {
            "invalid-target" => "Pi did not move the current position to the selected entry.",
            "unsupported" => "Tree navigation is unavailable:",
            _ => "Pi could not answer the read-only session-tree request.",
        };
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|t| t.starts_with(expected)),
            "{mode}: {texts:?}"
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        if mode != "unavailable" {
            assert!(
                std::fs::read_to_string(fixture.root().join("tree-leaf"))
                    .unwrap()
                    .ends_with("0042")
            );
        }
        vctx.simulate_keystrokes("escape");
        settle_for_a11y(cx, &mut vctx);
        if mode == "unavailable" {
            std::fs::remove_file(fixture.root().join("tree-fail")).unwrap();
        }
        // Every existing tree failure mode returns the connection for retry.
        spi045_slash(cx, &mut vctx, "/tree");
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.contains("branching history · 3 entries"))
        );
        vctx.simulate_keystrokes("escape");
        settle_for_a11y(cx, &mut vctx);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
async fn spi054_late_tree_listing_does_not_replace_another_chats_dialog(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    // Only the first session waits, and its result is visibly distinguishable.
    let script = include_str!("support/spi044_rpc.py").replace(
        "    kind = request['type']",
        "    kind = request['type']\n    if header['id'].endswith('0032'):\n        TREE['tree'][0]['entry']['message']['content'] = 'SPI054 second dialog question'",
    );
    let socket = spi054_install_barrier(&fixture, &script, "get_tree");
    let script = std::fs::read_to_string(fixture.root().join("bin/pi")).unwrap().replace(
        "if kind == \"get_tree\" and (root / 'hold-read').exists():",
        "if kind == \"get_tree\" and header['id'].endswith('0031') and (root / 'hold-read').exists():",
    );
    std::fs::write(fixture.root().join("bin/pi"), script).unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    // Add a second saved session only after opening the first. The fixture SDK
    // gives both the same modification time, so ID ordering lists this one second.
    let mut entries: Vec<serde_json::Value> = std::fs::read_to_string(&history)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    entries[0]["id"] = serde_json::json!("00000000-0000-4000-8000-000000000032");
    entries[0]["name"] = serde_json::json!("SPI054 second session");
    let second = history.with_file_name("00000000-0000-4000-8000-000000000032.jsonl");
    std::fs::write(
        &second,
        entries
            .iter()
            .map(|entry| format!("{entry}\n"))
            .collect::<String>(),
    )
    .unwrap();
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/tree");
    settle_for_a11y(cx, &mut vctx);
    let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    open_session_chooser(cx, &mut vctx);
    vctx.simulate_keystrokes("tab end enter");
    settle_for_a11y(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi045_slash(cx, &mut vctx, "/tree");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("SPI054 second dialog question")),
        "{texts:?}"
    );
    pending.release(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("SPI054 second dialog question")),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("SPI044 first question")),
        "{texts:?}"
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

// SPI-055: delayed external mutation completion must not be confused with
// selector lifetime, duplicate activation, or the user's Quit/Stay Open choice.
#[gpui::test]
async fn spi055_delayed_mutations_keep_ownership_and_recovery_after_stay_open(
    cx: &mut TestAppContext,
) {
    for kind in ["fork", "clone", "compact"] {
        for uncertain in [false, true] {
            let fixture = DisposableFixture::create();
            let history = install_spi045_history(&fixture);
            let original = std::fs::read(&history).unwrap();
            let socket = spi053_install_barrier(&fixture, kind);
            if uncertain {
                std::fs::write(
                    fixture.root().join(if kind == "compact" {
                        "compact-malformed"
                    } else {
                        "fork-history-fail"
                    }),
                    "",
                )
                .unwrap();
            }
            let launch =
                isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
            let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
            open_session_chooser(cx, &mut vctx);
            spi030_click(cx, &mut vctx, "open-resume-0");
            spi030_click(cx, &mut vctx, "confirm-resume");
            spi045_slash(cx, &mut vctx, &format!("/{kind}"));
            let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
            vctx.simulate_keystrokes("enter enter escape");
            settle_for_a11y(cx, &mut vctx);
            if kind == "compact" {
                assert!(read_a11y_texts(cx, *window).iter().any(|t| t.contains("Compacting through Pi… waiting for the actual result")), "pending compaction is not dismissible");
                assert!(vctx.debug_bounds("confirm-compact").is_none());
            } else {
                assert!(
                    !read_a11y_texts(cx, *window)
                        .iter()
                        .any(|t| t == "Fork session" || t == "Clone session")
                );
                spi045_slash(cx, &mut vctx, &format!("/{kind}"));
                assert!(
                    !read_a11y_texts(cx, *window)
                        .iter()
                        .any(|t| t == "Fork session" || t == "Clone session")
                );
                spi030_click(cx, &mut vctx, "chat-composer");
                vctx.simulate_keystrokes("cmd-a");
                vctx.simulate_input("owner draft must not send");
                vctx.simulate_keystrokes("enter enter");
                settle_for_a11y(cx, &mut vctx);
                spi030_click(cx, &mut vctx, "delete-session");
                spi030_click(cx, &mut vctx, "confirm-delete");
                assert!(
                    read_a11y_texts(cx, *window)
                        .iter()
                        .any(|t| t.contains("Deletion blocked:"))
                );
                spi030_click(cx, &mut vctx, "close-delete");
                spi030_click(cx, &mut vctx, "new-chat-project-0");
                spi030_click(cx, &mut vctx, "chat-composer");
                vctx.simulate_input("unrelated draft");
                settle_for_a11y(cx, &mut vctx);
            }
            assert_eq!(std::fs::read(&history).unwrap(), original);
            vctx.simulate_keystrokes("cmd-q");
            settle_for_a11y(cx, &mut vctx);
            assert!(
                read_a11y_texts(cx, *window)
                    .iter()
                    .any(|t| t.contains(&format!("Still waiting for Pi to finish the {kind}")))
            );
            spi053_click_quit(cx, &mut vctx, "Stop Runs and Quit");
            assert!(
                read_a11y_texts(cx, *window)
                    .iter()
                    .any(|t| t == "Quit Simple Pi IDE?")
            );
            vctx.simulate_keystrokes("escape");
            settle_for_a11y(cx, &mut vctx);
            pending.release(cx, &mut vctx);
            if kind == "compact" {
                spi030_click(cx, &mut vctx, "close-compact");
            } else {
                assert_composer_text_and_caret(cx, &mut vctx, &window, "unrelated draft", 15);
                spi030_click(cx, &mut vctx, "unsent-chat-1");
                assert!(
                    !read_a11y_texts(cx, *window)
                        .iter()
                        .any(|t| t == "Fork session" || t == "Clone session"),
                    "late result cannot reopen a dismissed selector"
                );
            }
            let texts = read_a11y_texts(cx, *window);
            if uncertain {
                assert!(
                    texts
                        .iter()
                        .any(|t| t.contains("could not confirm compaction")
                            || t.contains("Could not confirm the")),
                    "{kind}: {texts:?}"
                );
                spi030_click(cx, &mut vctx, "chat-composer");
                vctx.simulate_keystrokes("cmd-a");
                vctx.simulate_input("must not use uncertain writer");
                spi030_click(cx, &mut vctx, "send-message");
            } else if kind == "compact" {
                assert!(
                    texts
                        .iter()
                        .any(|t| t.contains("Pi completed compaction. Tokens before: 1234."))
                );
            }
            if kind != "compact" {
                assert_eq!(
                    std::fs::read(&history).unwrap(),
                    original,
                    "source is untouched"
                );
                assert_eq!(
                    spi045_session_files(&history).len(),
                    2,
                    "duplicate activation must not fork a fork"
                );
            }
            window.update(cx, |_, w, _| w.remove_window()).unwrap();
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
async fn spi055_pending_fork_listing_dismissal_preserves_owner_and_quit_label(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi045_history(&fixture);
    let original = std::fs::read(&history).unwrap();
    let socket = spi053_install_barrier(&fixture, "get_fork_messages");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    open_session_chooser(cx, &mut vctx);
    spi030_click(cx, &mut vctx, "open-resume-0");
    spi030_click(cx, &mut vctx, "confirm-resume");
    spi030_click(cx, &mut vctx, "chat-composer");
    vctx.simulate_input("/fork");
    settle_for_a11y(cx, &mut vctx);
    let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    spi045_slash(cx, &mut vctx, "/fork");
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Fork session" || t == "Clone session")
    );
    vctx.simulate_keystrokes("cmd-q");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("Still waiting for Pi to finish the fork-point listing"))
    );
    spi053_click_quit(cx, &mut vctx, "Stay Open");
    pending.release(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Fork session" || t == "Clone session")
    );
    assert_eq!(spi045_session_files(&history), vec![history.clone()]);
    assert_eq!(std::fs::read(history).unwrap(), original);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi055_shared_effective_cwd_requires_explicit_approval_for_each_mutation(
    cx: &mut TestAppContext,
) {
    for kind in ["fork", "clone", "compact"] {
        let fixture = DisposableFixture::create();
        let history = install_spi045_history(&fixture);
        let cwd = fixture.root().join("shared-existing-worktree");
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
        let bindings = fixture.root().join("state/session-associations");
        std::fs::create_dir_all(&bindings).unwrap();
        let bind = |path: &std::path::Path, id: &str| {
            std::fs::write(bindings.join(format!("{id}.json")), serde_json::json!({
                "version": 1, "session_id": id, "session_file": path,
                "project_path": fixture.project_dir().canonicalize().unwrap(), "effective_cwd": cwd
            }).to_string()).unwrap();
        };
        bind(&history, entries[0]["id"].as_str().unwrap());
        let original = std::fs::read(&history).unwrap();
        // Hold the post-effect history refresh, not just the mutating RPC:
        // the folder must stay reserved until identity/history/binding settle.
        let socket = spi053_install_barrier(&fixture, "get_messages");
        let pi_script = fixture.root().join("bin/pi");
        let script = std::fs::read_to_string(&pi_script).unwrap().replace(
            "if kind == \"get_messages\" and (root / 'hold-read').exists():",
            "if kind == \"get_messages\" and header.get('parentSession') and (root / 'hold-read').exists():",
        );
        std::fs::write(&pi_script, script).unwrap();
        std::fs::remove_file(fixture.root().join("hold-read")).unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        let second_id = "00000000-0000-4000-8000-000000000032";
        entries[0]["id"] = serde_json::json!(second_id);
        let second = history.with_file_name(format!("{second_id}.jsonl"));
        std::fs::write(
            &second,
            entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
        )
        .unwrap();
        bind(&second, second_id);
        let second_original = std::fs::read(&second).unwrap();
        spi045_slash(cx, &mut vctx, "/fork");
        std::fs::write(fixture.root().join("hold-read"), "").unwrap();
        let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
        vctx.simulate_keystrokes("escape");
        settle_for_a11y(cx, &mut vctx);
        open_session_chooser(cx, &mut vctx);
        vctx.simulate_keystrokes("tab end enter");
        settle_for_a11y(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "confirm-resume");
        spi045_slash(cx, &mut vctx, &format!("/{kind}"));
        vctx.simulate_keystrokes("enter");
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Another IDE run is active in this working folder")),
            "{kind}: {texts:?}"
        );
        // Enter is never implicit approval, and cancellation must leave both
        // sources untouched even though their cwd differs from project root.
        vctx.simulate_keystrokes("enter enter");
        settle_for_a11y(cx, &mut vctx);
        assert_eq!(std::fs::read(&second).unwrap(), second_original);
        assert_eq!(spi045_session_files(&history).len(), 3);
        if kind == "compact" {
            spi030_click(cx, &mut vctx, "close-compact");
        } else {
            spi030_click(cx, &mut vctx, "fork-shared-run-cancel");
            vctx.simulate_keystrokes("escape");
            settle_for_a11y(cx, &mut vctx);
        }
        assert_eq!(std::fs::read(&second).unwrap(), second_original);
        spi045_slash(cx, &mut vctx, &format!("/{kind}"));
        vctx.simulate_keystrokes("enter");
        settle_for_a11y(cx, &mut vctx);
        // The first request remains held; only the second is approved here.
        // Remove the barrier marker so a second fork will not also be held.
        std::fs::remove_file(fixture.root().join("hold-read")).unwrap();
        spi030_click(
            cx,
            &mut vctx,
            if kind == "compact" {
                "compact-continue"
            } else {
                "fork-shared-run-continue"
            },
        );
        let texts = read_a11y_texts(cx, *window);
        if kind == "compact" {
            assert!(
                texts
                    .iter()
                    .any(|t| t.starts_with("Pi completed compaction.")),
                "{texts:?}"
            );
            spi030_click(cx, &mut vctx, "close-compact");
        } else {
            assert_eq!(spi045_session_files(&history).len(), 4);
            assert_eq!(std::fs::read(&second).unwrap(), second_original);
        }
        // Recreate the one-shot marker for the blocked fixture's release path.
        std::fs::write(fixture.root().join("hold-read"), "").unwrap();
        pending.release(cx, &mut vctx);
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi055_quit_latches_uncertain_mutation_and_stay_open_restores_recovery(
    cx: &mut TestAppContext,
) {
    for kind in ["fork", "clone", "compact"] {
        let fixture = DisposableFixture::create();
        let history = install_spi045_history(&fixture);
        let socket = spi053_install_barrier(&fixture, kind);
        std::fs::write(
            fixture.root().join(if kind == "compact" {
                "compact-malformed"
            } else {
                "fork-history-fail"
            }),
            "",
        )
        .unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        spi045_slash(cx, &mut vctx, &format!("/{kind}"));
        let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
        if kind != "compact" {
            vctx.simulate_keystrokes("escape");
            settle_for_a11y(cx, &mut vctx);
        }
        vctx.simulate_keystrokes("cmd-q");
        settle_for_a11y(cx, &mut vctx);
        spi053_click_quit(cx, &mut vctx, "Stop Runs and Quit");
        pending.release(cx, &mut vctx);
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(100));
        settle_for_a11y(cx, &mut vctx);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.contains(&format!(
                    "Could not confirm the {kind}. Stay Open to see recovery details."
                )))
        );
        spi053_click_quit(cx, &mut vctx, "Stay Open");
        if kind == "compact" {
            spi030_click(cx, &mut vctx, "close-compact");
        }
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t.contains("could not confirm compaction")
                    || t.contains("Could not confirm the"))
        );
        assert!(history.is_file());
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi055_moved_effective_cwd_during_fork_refresh_is_unconfirmed_not_adopted(
    cx: &mut TestAppContext,
) {
    for kind in ["fork", "clone"] {
        let fixture = DisposableFixture::create();
        let history = install_spi045_history(&fixture);
        let original = std::fs::read(&history).unwrap();
        let socket = spi053_install_barrier(&fixture, "get_messages");
        std::fs::remove_file(fixture.root().join("hold-read")).unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        spi045_slash(cx, &mut vctx, &format!("/{kind}"));
        std::fs::write(fixture.root().join("hold-read"), "").unwrap();
        let mut pending = Spi053PendingRead::start(cx, &mut vctx, &socket);
        std::fs::rename(fixture.project_dir(), fixture.root().join("moved-project")).unwrap();
        std::fs::create_dir(fixture.project_dir()).unwrap();
        pending.release(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|t| t.contains("Could not confirm the")),
            "{texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "SPI045 fork"),
            "unverified identity is not announced"
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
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

#[gpui::test]
async fn spi060_failed_project_add_is_unsaved_retryable_and_reopens_unselected(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi030_sdk(&fixture);
    let state = fixture.root().join("state");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let window = cx
        .update(|cx| app::open_main_window_with_pi(&state, launch.clone(), cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    std::fs::create_dir(state.join("projects.json")).unwrap();
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(read_project_state(cx, &window).0, 1);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text.starts_with("Project changes not saved."))
    );
    std::fs::remove_dir(state.join("projects.json")).unwrap();
    spi030_click(cx, &mut vctx, "retry-project-save");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text == "Project changes saved.")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let reopened = cx
        .update(|cx| app::open_main_window_with_pi(&state, launch, cx))
        .await
        .unwrap();
    cx.run_until_parked();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(read_project_state(cx, &reopened), (1, None));
    assert!(
        read_a11y_texts(cx, *reopened)
            .iter()
            .any(|text| text == "No chat selected")
    );
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi060_cascade_metadata_banner_retry_keeps_later_histories_and_other_projects(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let history = install_spi031_history(&fixture);
    let state = fixture.root().join("state");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let store = state.join("projects.json");
    let old = std::fs::read(&store).unwrap();
    std::fs::remove_file(&store).unwrap();
    std::fs::create_dir(&store).unwrap();
    spi030_click(cx, &mut vctx, "remove-project-0");
    spi030_click(cx, &mut vctx, "confirm-delete");
    assert!(!history.exists());
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|text| text.starts_with("All sessions were deleted, but removing the project"))
    );
    spi030_click(cx, &mut vctx, "cancel-delete");
    assert!(vctx.debug_bounds("new-chat-project-0").is_none());
    // The failed empty removal is not a usable container for new drafts.
    window.update(cx, |root, _, cx| root.new_chat(cx)).unwrap();
    settle_for_a11y(cx, &mut vctx);
    assert!(vctx.debug_bounds("unsent-chat-1").is_none());
    let late = spi030_cli_history(
        &fixture,
        &fixture.project_dir(),
        "later-history",
        "Later external session",
    );
    let bytes = std::fs::read(&late).unwrap();
    std::fs::write(fixture.root().join("sdk-fail"), "").unwrap();
    let other = fixture.root().join("other-project");
    std::fs::create_dir(&other).unwrap();
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![other.clone()]));
    settle_for_a11y(cx, &mut vctx);
    std::fs::remove_dir(&store).unwrap();
    std::fs::write(&store, old).unwrap();
    spi030_click(cx, &mut vctx, "retry-project-save");
    assert_eq!(read_project_state(cx, &window).0, 1);
    assert_eq!(std::fs::read(&late).unwrap(), bytes);
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
    assert_eq!(saved["records"].as_array().unwrap().len(), 1);
    assert_eq!(
        saved["records"][0]["path"],
        other.canonicalize().unwrap().to_str().unwrap()
    );
    assert!(fixture.project_dir().join("MARKER.txt").is_file());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}
