//! projects capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::assert_composer_text_and_caret;
use crate::shared::click_sidebar_item;
use crate::shared::install_spi030_sdk;
use crate::shared::install_spi031_history;
use crate::shared::isolated_pi_environment;
use crate::shared::open_readiness_composer;
use crate::shared::read_a11y_texts;
use crate::shared::read_project_state;
use crate::shared::settle_for_a11y;
use crate::shared::spi030_cli_history;
use crate::shared::spi030_click;
use crate::support::DisposableFixture;
use gpui::{AppContext, EntityInputHandler, TestAppContext, VisualTestContext};
use simple_pi_ide::app;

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
/// `RootView` action used by the per-entry sidebar control.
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
