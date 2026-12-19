//! `chat_run` capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::click_sidebar_item;
use crate::shared::install_chat_pi;
use crate::shared::install_readiness_pi;
use crate::shared::isolated_pi_environment;
use crate::shared::open_readiness_composer;
use crate::shared::read_a11y_texts;
use crate::shared::settle_for_a11y;
use crate::support::DisposableFixture;
use gpui::{TestAppContext, VisualTestContext};
use simple_pi_ide::app;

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
            let script = include_str!("../support/spi020_rpc.py").replace(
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
    let script = include_str!("../support/spi021_rpc.py").replace(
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
async fn spi021_busy_transcript_shows_processing_indicator_until_settlement(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = include_str!("../support/spi021_rpc.py").replace(
        "os.environ['SPI021_CONTROL_DIR']",
        &format!("{:?}", fixture.root().to_str().unwrap()),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    // The settle gate stays closed: the scripted Pi emits its tools and then
    // blocks before `agent_settled`, holding the chat busy deterministically.
    for gate in ["progress", "finish"] {
        std::fs::write(fixture.root().join(gate), "").unwrap();
    }
    let launch = isolated_pi_environment(&fixture, bin.into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    // Queue Send through the focused composer without draining the live RPC's
    // background tasks; the deterministic executor would otherwise park until
    // the scripted Pi's gate deadline. The busy indicator is foreground state,
    // so a foreground-only poll observes it while the run stays held.
    vctx.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx)
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut visible;
    loop {
        cx.dispatcher.tick(false);
        visible = read_a11y_texts(cx, *window);
        if visible.iter().any(|t| t == "Pi is working") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the busy transcript never showed the processing indicator: {visible:?}"
        );
    }
    assert!(
        visible.iter().any(|t| t == "Pi is working"),
        "busy transcript must show the processing indicator: {visible:?}"
    );
    assert!(
        !visible.iter().any(|t| t == "Pi response complete."),
        "{visible:?}"
    );
    std::fs::write(fixture.root().join("settle"), "").unwrap();
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible.iter().any(|t| t == "Pi response complete."),
        "{visible:?}"
    );
    assert!(
        !visible.iter().any(|t| t == "Pi is working"),
        "settled transcript must clear the indicator: {visible:?}"
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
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
        let script = include_str!("../support/spi021_rpc.py").replace(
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
            || t == "Pi is working"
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
    let script = r"#!/usr/bin/python3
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
";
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
/// `native_spi022.py` separately asserts every concurrent intermediate render.
#[gpui::test]
async fn spi022_project_and_chat_navigation_keep_completed_or_failed_output_with_its_chat(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    for fail_b in [false, true] {
        let fixture = DisposableFixture::create();
        let bin = fixture.root().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = include_str!("../support/spi022_rpc.py").replace(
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
/// completion, so pending cancellation is driven by `native_spi024.py` instead.
/// These production Send tests cover normal completion and unsolicited/stale
/// aborted events; neither may be falsely reported as a confirmed user stop.
#[gpui::test]
async fn spi024_only_requested_confirmed_aborts_report_a_stopped_run(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    for unsolicited_abort in [false, true] {
        let fixture = DisposableFixture::create();
        let bin = fixture.root().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = include_str!("../support/spi024_rpc.py").replace(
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
