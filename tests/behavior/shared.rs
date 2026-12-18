//! Cross-capability behavior-test helpers (SPI-063 split).
//!
//! Scenario-specific fixtures stay in their capability module; only
//! helpers referenced from more than one capability live here.

use crate::support::DisposableFixture;
use gpui::{AppContext, EntityInputHandler, TestAppContext, VisualTestContext};
use simple_pi_ide::app;
use simple_pi_ide::pi as app_pi;

/// Recursively collects every user-visible string (`aria.value` and
/// `aria.label`) from a gpui debug accessibility tree JSON document.
pub fn collect_a11y_texts(value: &serde_json::Value, out: &mut Vec<String>) {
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

/// Scroll only the real sidebar list until the actual target fits inside
/// its viewport. Never click an offscreen debug bound over a fixed action.
pub fn click_sidebar_item(
    cx: &TestAppContext,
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

pub async fn open_fixture_composer(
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

pub fn assert_composer_text_and_caret(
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
pub fn read_project_state(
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
pub fn settle_for_a11y(cx: &TestAppContext, vctx: &mut VisualTestContext) {
    cx.run_until_parked();
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();
}

/// Reads the user-visible strings from the window's debug accessibility tree.
pub fn read_a11y_texts(
    cx: &mut TestAppContext,
    window_entity: gpui::AnyWindowHandle,
) -> Vec<String> {
    let json = cx
        .update_window(window_entity, |_, w, _cx| w.debug_a11y_tree_json())
        .expect("a11y tree readable")
        .expect("a11y tree should be present after activation");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("a11y tree is valid JSON");
    let mut texts = Vec::new();
    collect_a11y_texts(&tree, &mut texts);
    texts
}

// SPI-014 drives the real Send control and real subprocess adapter. Only the
// external executable is substituted; no owned readiness/view logic is mocked.
pub fn isolated_pi_environment(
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

pub fn install_readiness_pi(fixture: &DisposableFixture, outcome: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Synthetic secret used only to prove raw stdout/stderr is never presented.
    let script = format!(
        r"#!/usr/bin/python3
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
"
    );
    let executable = bin.join("pi");
    std::fs::write(&executable, script).unwrap();
    std::fs::set_permissions(executable, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub async fn open_readiness_composer(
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

pub fn click_send_and_assert(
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

// SPI-015: substitute only the external executable, keep the production RPC
// adapter, folder selection, composer input, and actual Send click intact.
pub fn install_chat_pi(fixture: &DisposableFixture, outcome: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        r"#!/usr/bin/python3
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
",
        receipt = fixture.root().join("pi-started"),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

// SPI-016: actual Git and production New Chat / composer / Send; only Pi is
// replaced at its external executable boundary for the deterministic check.
pub fn fixture_git(fixture: &DisposableFixture, args: &[&str]) -> String {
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

pub fn dirty_git_fixture(fixture: &DisposableFixture) -> String {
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

pub fn install_inspecting_pi(fixture: &DisposableFixture, inspection: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        r"#!/usr/bin/python3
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
            exec({inspection:?}, {{'mutate': request['message'] == 'mutate A'}})
        emit({{'id':request['id'], 'type':'response','command':kind,'success':True,'data':{{'disposition':'started'}}}})
        emit({{'type':'message_end', 'message':{{'role':'assistant','content':[{{'type':'text','text':result.getvalue().strip()}}], 'stopReason':'stop'}}}})
        emit({{'type':'agent_settled','aborted':False}})
        continue
    else:
        sys.exit(4)
    emit({{'id':request['id'],'type':'response','command':kind,'success':True,'data':data}})
"
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn effective_path(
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

// SPI-026 substitutes only Pi's executable boundary. All assertions inspect
// the production composer/a11y tree or the external prompt-delivery inbox.
pub fn install_spi026_profile(fixture: &DisposableFixture, profile: &serde_json::Value) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(fixture.root().join("profile.json"), profile.to_string()).unwrap();
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        r"#!/usr/bin/python3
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
",
        root = fixture.root().to_str().unwrap(),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn spi026_profile() -> serde_json::Value {
    serde_json::json!({
        "state": {"model": {"provider":"profile-provider", "id":"distinct-default"}, "thinkingLevel":"high"},
        "models": [{"provider":"profile-provider", "id":"other-option"},
                   {"provider":"profile-provider", "id":"distinct-default"}],
        "levels": ["off", "high"]
    })
}

pub fn install_spi028_boundary(fixture: &DisposableFixture) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = include_str!("../support/spi028_rpc.py").replace(
        "os.environ['SPI028_CONTROL_DIR']",
        &format!("{:?}", fixture.root().to_str().unwrap()),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(fixture.root().join("Keep this retry draft-release"), "").unwrap();
}

pub fn install_spi029_boundary(fixture: &DisposableFixture) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pi"), include_str!("../support/spi029_rpc.py")).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn install_spi030_sdk(fixture: &DisposableFixture) {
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
        include_str!("../support/spi030_sdk.mjs"),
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

pub fn spi030_cli_history(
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
pub fn open_session_chooser(cx: &TestAppContext, vctx: &mut VisualTestContext) {
    vctx.simulate_keystrokes("cmd-shift-o");
    settle_for_a11y(cx, vctx);
}

pub fn spi030_click(cx: &TestAppContext, vctx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vctx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing control {selector}"));
    vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, vctx);
}

pub fn install_spi031_history(fixture: &DisposableFixture) -> std::path::PathBuf {
    install_spi030_sdk(fixture);
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi031_rpc.py"),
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
    std::fs::write(&path, crate::shared::fixture_jsonl(&entries)).unwrap();
    path
}

/// Serialize fixture values as newline-delimited JSON, including the final newline.
#[must_use]
pub fn fixture_jsonl(entries: &[serde_json::Value]) -> String {
    use std::fmt::Write as _;
    entries.iter().fold(String::new(), |mut output, entry| {
        writeln!(output, "{entry}").expect("writing to a String cannot fail");
        output
    })
}

// SPI-045: drive the production slash/selector/send controls. Only Pi's external
// executable/SDK boundary is scripted; filesystem, guard, session ownership and
// all UI behavior are real. Native actual-Pi evidence is recorded separately.
pub fn install_spi045_history(fixture: &DisposableFixture) -> std::path::PathBuf {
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
    std::fs::write(&history, crate::shared::fixture_jsonl(&entries)).unwrap();
    std::fs::write(
        fixture.root().join("bin/pi"),
        include_str!("../support/spi045_rpc.py"),
    )
    .unwrap();
    history
}

pub fn spi045_slash(cx: &TestAppContext, vctx: &mut VisualTestContext, command: &str) {
    spi030_click(cx, vctx, "chat-composer");
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input(command);
    settle_for_a11y(cx, vctx);
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, vctx);
}

pub fn spi045_session_files(history: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(history.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .collect();
    files.sort();
    files
}
