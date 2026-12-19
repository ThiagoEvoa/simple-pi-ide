//! Controlled lifecycle coverage for SPI-023. Only run phase is arranged
//! internally: all input/navigation/Send actions and observations use the real
//! production window. This does not claim a native Stop action exists (SPI-024).
use super::*;
use gpui::{TestAppContext, VisualTestContext};
use std::os::unix::fs::PermissionsExt;

#[allow(dead_code)]
#[path = "../../tests/support/mod.rs"]
pub(super) mod support;
use support::DisposableFixture;

fn settle(cx: &TestAppContext, vctx: &mut VisualTestContext) {
    cx.run_until_parked();
    vctx.simulate_accessibility_activation();
    cx.run_until_parked();
}

fn click(vctx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vctx.debug_bounds(selector).expect(selector);
    vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
}

fn tree(cx: &mut TestAppContext, window: gpui::AnyWindowHandle) -> String {
    cx.update_window(window, |_, window, _| window.debug_a11y_tree_json())
        .unwrap()
        .unwrap()
}

fn contains_text(tree: &str, text: &str) -> bool {
    // Match complete a11y values, including leading/trailing whitespace.
    tree.contains(&serde_json::to_string(text).unwrap())
}

/// The Stop action is deliberately absent. Arrange a controlled run lifecycle,
/// then exercise the actual composer, chat rows and Send through GPUI. Once the
/// controlled lifecycle settles, the real Pi adapter delivers only the explicit
/// manual Send to a disposable external inbox.
#[gpui::test]
async fn spi023_running_and_stopping_keep_exact_per_chat_drafts_until_manual_send(
    cx: &mut TestAppContext,
) {
    for stopping in [false, true] {
        let fixture = DisposableFixture::create();
        let bin = fixture.root().join("bin");
        let state = fixture.root().join("state");
        let home = fixture.root().join("home");
        let agent = fixture.root().join("agent");
        for path in [&bin, &state, &home, &agent] {
            std::fs::create_dir_all(path).unwrap();
        }
        std::os::unix::fs::symlink("/usr/bin/git", bin.join("git")).unwrap();
        let script = include_str!("../../tests/support/spi023_rpc.py").replace(
            "os.environ['SPI023_CONTROL_DIR']",
            &format!("{:?}", fixture.root().to_str().unwrap()),
        );
        std::fs::write(bin.join("pi"), script).unwrap();
        std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // Backend executor runs blocking external I/O to completion. The native
        // scenario separately holds these gates through intermediate renders.
        for gate in ["1-end", "1-settle"] {
            std::fs::write(fixture.root().join(gate), "").unwrap();
        }
        std::fs::write(
            state.join("projects.json"),
            serde_json::json!([{"name":"SPI023 fixture", "path": fixture.project_dir()}])
                .to_string(),
        )
        .unwrap();
        let launch = PiLaunch::isolated(vec![
            ("PATH".into(), bin.into_os_string()),
            ("HOME".into(), home.into_os_string()),
            ("PI_CODING_AGENT_DIR".into(), agent.into_os_string()),
        ]);
        let task = cx.update(|cx| open_main_window_with_pi(&state, launch, cx));
        let window = task.await.unwrap();
        let mut vctx = VisualTestContext::from_window(*window, cx);
        settle(cx, &mut vctx);
        click(&mut vctx, "project-entry-0");
        settle(cx, &mut vctx);
        click(&mut vctx, "new-chat-project-0");
        settle(cx, &mut vctx);
        // This is the ONLY controlled production state: no draft, selection,
        // messages, pending prompt, or send helper is set/called by this test.
        // The run lifecycle is arranged through the authoritative contract:
        // prepare, dispatch, then optionally request Stop.
        let mut generation = None;
        window
            .update(cx, |view, _, cx| {
                let chat = &mut view.chats.values_mut().next().unwrap()[0];
                chat.chat_runtime.begin_preparing();
                generation = chat.chat_runtime.begin_run();
                if stopping {
                    chat.chat_runtime.request_stop();
                }
                cx.notify();
            })
            .unwrap();
        settle(cx, &mut vctx);
        let send = vctx.debug_bounds("send-message").unwrap();
        let stop = vctx.debug_bounds("stop-run").unwrap();
        assert_eq!(send.center(), stop.center(), "stop replaces send in place");
        assert!(
            vctx.debug_bounds("chat-composer")
                .unwrap()
                .contains(&stop.center())
        );
        let draft = "  exact e\u{301}🙂 A draft  ";
        click(&mut vctx, "chat-composer");
        vctx.simulate_input(draft);
        settle(cx, &mut vctx);
        let rendered = tree(cx, *window);
        assert!(contains_text(&rendered, draft), "{rendered}");
        let reason = if stopping {
            "Send unavailable while Pi is stopping."
        } else {
            "Send unavailable while Pi is running."
        };
        assert!(rendered.contains(reason), "{rendered}");
        assert!(rendered.contains("Nothing is sent, steered, or queued."));
        let a11y: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(
            vctx.debug_bounds("composer-activity-guidance")
                .unwrap()
                .size
                .height,
            px(0.),
            "routine running/stopping guidance must not flash below the composer"
        );
        // Keep the reason in the Send control's accessible description without
        // painting a redundant footer below the composer.
        assert!(a11y["nodes"].as_object().unwrap().values().any(|node| {
            node["element_id"] == "Name(\"send-message\")"
                && node["aria"]["description"]
                    .as_str()
                    .is_some_and(|description| description.starts_with(reason))
        }));
        vctx.simulate_keystrokes("shift-enter");
        settle(cx, &mut vctx);
        assert!(contains_text(&tree(cx, *window), &format!("{draft}\n")));
        vctx.simulate_keystrokes("backspace");
        settle(cx, &mut vctx);
        assert!(contains_text(&tree(cx, *window), draft));
        // A disabled Send click and composer submission keystrokes may neither
        // consume nor queue the draft, even when the lifecycle is Stopping.
        click(&mut vctx, "send-message");
        click(&mut vctx, "chat-composer");
        for key in ["enter", "cmd-enter", "ctrl-enter"] {
            vctx.simulate_keystrokes(key);
            vctx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
        }
        settle(cx, &mut vctx);
        let after_keys = tree(cx, *window);
        assert!(contains_text(&after_keys, draft), "{after_keys}");
        click(&mut vctx, "new-chat-project-0");
        settle(cx, &mut vctx);
        click(&mut vctx, "chat-composer");
        vctx.simulate_input("Independent B draft");
        settle(cx, &mut vctx);
        for _ in 0..2 {
            click(&mut vctx, "unsent-chat-0");
            settle(cx, &mut vctx);
            let rendered = tree(cx, *window);
            assert!(contains_text(&rendered, draft), "{rendered}");
            assert!(!contains_text(&rendered, "Independent B draft"));
            click(&mut vctx, "unsent-chat-1");
            settle(cx, &mut vctx);
            assert!(contains_text(&tree(cx, *window), "Independent B draft"));
        }
        assert!(!fixture.root().join("inbox.json").exists());
        // Controlled confirmation/settlement while B is selected. This is not
        // an implementation or a claim of the SPI-024 cancellation protocol.
        window
            .update(cx, |view, _, cx| {
                let chat = &mut view.chats.values_mut().next().unwrap()[0];
                chat.chat_runtime.settle_run(generation.unwrap(), false);
                cx.notify();
            })
            .unwrap();
        settle(cx, &mut vctx);
        assert!(contains_text(&tree(cx, *window), "Independent B draft"));
        click(&mut vctx, "unsent-chat-0");
        settle(cx, &mut vctx);
        let rendered = tree(cx, *window);
        assert!(contains_text(&rendered, draft), "{rendered}");
        assert!(!rendered.contains(reason));
        assert!(!fixture.root().join("inbox.json").exists(), "no auto-send");
        assert!(
            vctx.debug_bounds("stop-run").is_none(),
            "idle restores send"
        );
        assert!(vctx.debug_bounds("send-message").is_some());
        // Newline editing works both while busy and idle. Enter sends now;
        // Shift-Enter inserts a newline without delivering the draft.
        click(&mut vctx, "chat-composer");
        vctx.simulate_keystrokes("shift-enter");
        settle(cx, &mut vctx);
        assert!(contains_text(&tree(cx, *window), &format!("{draft}\n")));
        assert!(!fixture.root().join("inbox.json").exists());
        vctx.simulate_keystrokes("backspace");
        settle(cx, &mut vctx);
        assert!(contains_text(&tree(cx, *window), draft));
        // Real production Send and Pi process/RPC path, not a private helper.
        click(&mut vctx, "send-message");
        settle(cx, &mut vctx);
        let delivered: serde_json::Value =
            serde_json::from_slice(&std::fs::read(fixture.root().join("inbox.json")).unwrap())
                .unwrap();
        assert_eq!(
            delivered,
            serde_json::json!([{"kind":"prompt", "message":draft,
                "cwd":fixture.project_dir().canonicalize().unwrap()}])
        );
        let rendered = tree(cx, *window);
        assert!(
            contains_text(&rendered, "Pi response complete."),
            "{rendered}"
        );
        click(&mut vctx, "unsent-chat-1");
        settle(cx, &mut vctx);
        assert!(contains_text(&tree(cx, *window), "Independent B draft"));
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

/// Real wheel input over an overlapping popup must never move the transcript,
/// including when the popup cannot scroll or has reached either edge.
#[gpui::test]
async fn settings_picker_wheel_does_not_scroll_chat_behind_it(cx: &mut TestAppContext) {
    for (model_picker, choice_count) in [(true, 30), (true, 3), (false, 30), (false, 3)] {
        let fixture = DisposableFixture::create();
        let launch = PiLaunch::isolated(vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), fixture.root().as_os_str().to_owned()),
            (
                "PI_CODING_AGENT_DIR".into(),
                fixture.root().as_os_str().to_owned(),
            ),
        ]);
        let task =
            cx.update(|cx| open_main_window_with_pi(&fixture.root().join("state"), launch, cx));
        let window = task.await.unwrap();
        let mut vctx = VisualTestContext::from_window(*window, cx);
        click(&mut vctx, "new-chat-project-chat");
        settle(cx, &mut vctx);
        window
            .update(cx, |root, _, cx| {
                let chat = &mut root.chats.values_mut().next().unwrap()[0];
                let models: Vec<_> = (0..choice_count)
                    .map(|i| PiModel {
                        provider: "fixture".into(),
                        id: format!("model-{i}"),
                    })
                    .collect();
                chat.record_selections(PiSelections {
                    model: Some(models[choice_count - 1].clone()),
                    thinking: Some(format!("level-{}", choice_count - 1)),
                    models,
                    virtual_models: Vec::new(),
                    levels: (0..choice_count).map(|i| format!("level-{i}")).collect(),
                });
                chat.replace_turn_entries(
                    0,
                    (0..60)
                        .map(|i| TranscriptEntry::Text(format!("History message {i}")))
                        .collect(),
                );
                cx.notify();
            })
            .unwrap();
        settle(cx, &mut vctx);
        let transcript = vctx.debug_bounds("chat-transcript").unwrap();
        let wheel = |position, delta| gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(delta))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        };
        vctx.simulate_event(wheel(transcript.center(), 300.));
        settle(cx, &mut vctx);
        click(
            &mut vctx,
            if model_picker {
                "choose-next-model"
            } else {
                "choose-next-thinking"
            },
        );
        settle(cx, &mut vctx);
        let popup = vctx
            .debug_bounds(if model_picker {
                "model-picker"
            } else {
                "thinking-picker"
            })
            .unwrap();
        let wheel_position = gpui::point(
            popup.center().x,
            popup.center().y.min(transcript.bottom() - px(10.)),
        );
        assert!(
            transcript.contains(&wheel_position) && popup.contains(&wheel_position),
            "wheel must target the overlap between popup and chat"
        );
        let history = vctx.debug_bounds("transcript-message-0").unwrap();
        let option = if model_picker {
            "model-option-0"
        } else {
            "thinking-option-0"
        };
        let first = vctx.debug_bounds(option).unwrap();
        assert!(
            popup.contains(&first.center()) && first.top() >= popup.top(),
            "opening a picker must show the top of the list, even when the selected option is near the end"
        );

        for (event_index, delta) in [100., -10000., -100., 50., 10000., 100.]
            .into_iter()
            .enumerate()
        {
            vctx.simulate_event(wheel(wheel_position, delta));
            settle(cx, &mut vctx);
            let after = vctx.debug_bounds("transcript-message-0").unwrap();
            assert_eq!(
                after.origin, history.origin,
                "scroll leaked behind picker (model={model_picker}, choices={choice_count}, delta={delta})"
            );
            if choice_count == 30 && event_index == 1 {
                assert!(
                    vctx.debug_bounds(option).unwrap().top() < first.top(),
                    "the popup itself must still scroll"
                );
            }
        }
        // Focus the popup through its header before exercising keyboard End.
        vctx.simulate_click(
            gpui::point(popup.center().x, popup.top() + px(12.)),
            gpui::Modifiers::none(),
        );
        settle(cx, &mut vctx);
        vctx.simulate_keystrokes("end");
        settle(cx, &mut vctx);
        vctx.simulate_keystrokes("escape");
        settle(cx, &mut vctx);
        click(
            &mut vctx,
            if model_picker {
                "choose-next-model"
            } else {
                "choose-next-thinking"
            },
        );
        settle(cx, &mut vctx);
        let reopened_first = vctx.debug_bounds(option).unwrap();
        assert_eq!(
            reopened_first.origin, first.origin,
            "reopening a picker must reset to the top after scrolling to the end"
        );
        click(
            &mut vctx,
            if model_picker {
                "choose-next-model"
            } else {
                "choose-next-thinking"
            },
        );
        settle(cx, &mut vctx);
        assert!(
            vctx.debug_bounds(if model_picker {
                "model-picker"
            } else {
                "thinking-picker"
            })
            .is_none()
        );
        vctx.simulate_event(wheel(transcript.center(), 100.));
        settle(cx, &mut vctx);
        assert_ne!(
            vctx.debug_bounds("transcript-message-0").unwrap().origin,
            history.origin,
            "chat must still scroll after dismissing the picker"
        );
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

/// Importing a saved session must replace its row in place, not move it
/// ahead of unopened sessions. Selection alone must never reorder rows.
#[gpui::test]
async fn opening_saved_sessions_preserves_sidebar_order(cx: &mut TestAppContext) {
    for standalone in [true, false] {
        let fixture = DisposableFixture::create();
        let launch = PiLaunch::isolated(vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), fixture.root().as_os_str().to_owned()),
            (
                "PI_CODING_AGENT_DIR".into(),
                fixture.root().as_os_str().to_owned(),
            ),
        ]);
        let task =
            cx.update(|cx| open_main_window_with_pi(&fixture.root().join("state"), launch, cx));
        let window = task.await.unwrap();
        let mut vctx = VisualTestContext::from_window(*window, cx);
        settle(cx, &mut vctx);
        if !standalone {
            window
                .update(cx, |root, _, cx| root.add_project(cx))
                .unwrap();
            cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
            settle(cx, &mut vctx);
        }
        let project = window
            .update(cx, |root, _, _| {
                if standalone {
                    root.chat_group.path.clone()
                } else {
                    root.projects[0].path.clone()
                }
            })
            .unwrap();
        let saved: Vec<_> = (0..3)
            .map(|i| crate::pi::SavedSession {
                id: format!("saved-{i}"),
                path: fixture.root().join(format!("saved-{i}.jsonl")),
                launch_path: fixture.root().join(format!("saved-{i}.jsonl")),
                cwd: fixture.root().join("missing-working-folder"),
                title: format!("Saved session {i}"),
                modified: String::new(),
                messages: 1,
                associated: true,
                saved_model: None,
                explicit_model: None,
                saved_thinking: None,
                history: None,
            })
            .collect();
        window
            .update(cx, |root, _, cx| {
                root.saved_sidebar
                    .insert(project.clone(), Ok(saved.clone()));
                cx.notify();
            })
            .unwrap();
        settle(cx, &mut vctx);
        let group = if standalone { "chat" } else { "0" };
        let selector: &'static str = Box::leak(format!("saved-session-{group}-1").into_boxed_str());
        let middle_before = vctx.debug_bounds(selector).unwrap();
        // Complete the production resume handoff with controlled external history.
        for (row_index, chat_id) in [(1, 0), (2, 1)] {
            window
                .update(cx, |root, window, cx| {
                    root.import_resumed(
                        &project,
                        crate::pi::ResumeOutcome::HistoryOnly(Box::new(crate::pi::HistoryOnly {
                            saved: saved[row_index].clone(),
                            history: vec![crate::pi::HistoryMessage {
                                role: "Pi".into(),
                                timestamp: None,
                                entry: TranscriptEntry::Text("Saved answer".into()),
                            }],
                        })),
                        window,
                        cx,
                    );
                })
                .unwrap();
            settle(cx, &mut vctx);
            let texts = tree(cx, *window);
            let positions: Vec<_> = (0..3)
                .map(|i| texts.find(&format!("Saved session {i}")).unwrap())
                .collect();
            assert!(
                positions.windows(2).all(|p| p[0] < p[1]),
                "opening session {row_index} must preserve sidebar order: {positions:?}"
            );
            let selector: &'static str =
                Box::leak(format!("unsent-chat-{chat_id}").into_boxed_str());
            click(&mut vctx, selector);
            settle(cx, &mut vctx);
        }
        assert_eq!(
            vctx.debug_bounds("unsent-chat-0").unwrap().origin,
            middle_before.origin,
            "opening and switching sessions must preserve the middle row's position"
        );
        click(&mut vctx, "unsent-chat-0");
        settle(cx, &mut vctx);
        assert_eq!(
            vctx.debug_bounds("unsent-chat-0").unwrap().origin,
            middle_before.origin
        );
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

/// Import a long saved history through the shared sidebar/chooser completion
/// path, then check the rendered viewport rather than just the scroll handle.
#[gpui::test]
async fn loaded_session_opens_at_last_message_and_allows_scrolling_up(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let launch = PiLaunch::isolated(vec![
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("HOME".into(), fixture.root().as_os_str().to_owned()),
        (
            "PI_CODING_AGENT_DIR".into(),
            fixture.root().as_os_str().to_owned(),
        ),
    ]);
    let task = cx.update(|cx| open_main_window_with_pi(&fixture.root().join("state"), launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle(cx, &mut vctx);
    window
        .update(cx, |root, window, cx| {
            let saved = crate::pi::SavedSession {
                id: "saved-history".into(),
                path: fixture.root().join("saved.jsonl"),
                launch_path: fixture.root().join("saved.jsonl"),
                cwd: fixture.root().join("missing-working-folder"),
                title: "Saved history".into(),
                modified: String::new(),
                messages: 60,
                associated: true,
                saved_model: None,
                explicit_model: None,
                saved_thinking: None,
                history: None,
            };
            let outcome = crate::pi::ResumeOutcome::HistoryOnly(Box::new(crate::pi::HistoryOnly {
                saved,
                history: (0..60)
                    .map(|i| crate::pi::HistoryMessage {
                        role: "Pi".into(),
                        timestamp: None,
                        entry: TranscriptEntry::Text(format!("Saved message {i}")),
                    })
                    .collect(),
            }));
            root.import_resumed(
                &fixture.project_dir().canonicalize().unwrap(),
                outcome,
                window,
                cx,
            );
        })
        .unwrap();
    settle(cx, &mut vctx);
    let viewport = vctx.debug_bounds("chat-transcript").unwrap();
    let last = vctx.debug_bounds("transcript-message-59").unwrap();
    assert!(
        viewport.contains(&last.center()),
        "loaded history must show its last message: {last:?}, {viewport:?}"
    );
    vctx.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(10000.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    settle(cx, &mut vctx);
    let first = vctx.debug_bounds("transcript-message-0").unwrap();
    assert!(
        viewport.contains(&first.center()),
        "the reader must still be able to scroll to the beginning"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

/// Feed successive streaming snapshots through the production update path;
/// observe actual rendered rows and pointer scrolling, not scroll calculations.
#[gpui::test]
async fn transcript_follows_updates_but_keeps_scrolled_history_readable(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let launch = PiLaunch::isolated(vec![
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("HOME".into(), fixture.root().as_os_str().to_owned()),
        (
            "PI_CODING_AGENT_DIR".into(),
            fixture.root().as_os_str().to_owned(),
        ),
    ]);
    let task = cx.update(|cx| open_main_window_with_pi(&fixture.root().join("state"), launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle(cx, &mut vctx);
    click(&mut vctx, "new-chat-project-0");
    settle(cx, &mut vctx);
    for count in [40, 50] {
        window
            .update(cx, |root, _, cx| {
                let chat = &mut root.chats.values_mut().next().unwrap()[0];
                chat.replace_turn_entries(
                    0,
                    (0..count)
                        .map(|i| TranscriptEntry::Text(format!("Streamed message {i}")))
                        .collect(),
                );
                cx.notify();
            })
            .unwrap();
        settle(cx, &mut vctx);
        let viewport = vctx.debug_bounds("chat-transcript").unwrap();
        let last = vctx
            .debug_bounds(if count == 40 {
                "transcript-message-39"
            } else {
                "transcript-message-49"
            })
            .unwrap();
        assert!(
            viewport.contains(&last.center()),
            "latest update must be visible: {last:?}, {viewport:?}"
        );
    }
    let viewport = vctx.debug_bounds("chat-transcript").unwrap();
    vctx.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(10000.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    settle(cx, &mut vctx);
    let first = vctx.debug_bounds("transcript-message-0").unwrap();
    window
        .update(cx, |root, _, cx| {
            let chat = &mut root.chats.values_mut().next().unwrap()[0];
            chat.replace_turn_entries(
                0,
                (0..60)
                    .map(|i| TranscriptEntry::Text(format!("Streamed message {i}")))
                    .collect(),
            );
            chat.completed_pi = true;
            cx.notify();
        })
        .unwrap();
    settle(cx, &mut vctx);
    assert_eq!(
        vctx.debug_bounds("transcript-message-0").unwrap().origin,
        first.origin,
        "new tokens must not pull the reader away from history"
    );
    assert!(
        vctx.debug_bounds("inspect-pi-choices").is_none(),
        "no three-dot footer control"
    );
    assert_eq!(
        vctx.debug_bounds("pi-run-complete").unwrap().size.height,
        px(0.),
        "no visible completion footer"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn unsent_chat_delete_waits_for_readiness_and_run_settlement(cx: &mut TestAppContext) {
    for (checking, stopping) in [(true, false), (false, false), (false, true)] {
        let fixture = DisposableFixture::create();
        let state = fixture.root().join("state");
        let launch = PiLaunch::isolated(vec![
            (
                "PATH".into(),
                fixture.root().join("no-tools").into_os_string(),
            ),
            ("HOME".into(), fixture.root().join("home").into_os_string()),
            (
                "PI_CODING_AGENT_DIR".into(),
                fixture.root().join("agent").into_os_string(),
            ),
        ]);
        let task = cx.update(|cx| open_main_window_with_pi(&state, launch, cx));
        let window = task.await.unwrap();
        let mut vctx = VisualTestContext::from_window(*window, cx);
        settle(cx, &mut vctx);
        click(&mut vctx, "new-chat-project-chat");
        settle(cx, &mut vctx);
        let mut generation = None;
        window
            .update(cx, |root, _, cx| {
                let (path, id) = root.selected_chat.clone().unwrap();
                let chat = root
                    .chats
                    .get_mut(&path)
                    .unwrap()
                    .iter_mut()
                    .find(|c| c.id == id)
                    .unwrap();
                assert!(chat.history_key.is_none());
                // Arrange the readiness/run lifecycle through the contract.
                chat.chat_runtime.begin_preparing();
                if !checking {
                    generation = chat.chat_runtime.begin_run();
                    if stopping {
                        chat.chat_runtime.request_stop();
                    }
                }
                cx.notify();
            })
            .unwrap();
        settle(cx, &mut vctx);
        click(&mut vctx, "delete-session");
        settle(cx, &mut vctx);
        assert!(tree(cx, *window).contains("Deletion blocked:"));
        click(&mut vctx, "confirm-delete");
        settle(cx, &mut vctx);
        assert!(vctx.debug_bounds("unsent-chat-0").is_some());
        click(&mut vctx, "cancel-delete");
        window
            .update(cx, |root, _, cx| {
                let (path, id) = root.selected_chat.clone().unwrap();
                let chat = root
                    .chats
                    .get_mut(&path)
                    .unwrap()
                    .iter_mut()
                    .find(|c| c.id == id)
                    .unwrap();
                if let Some(generation) = generation {
                    chat.chat_runtime.settle_run(generation, false);
                } else {
                    chat.chat_runtime.settle_preparing();
                }
                cx.notify();
            })
            .unwrap();
        settle(cx, &mut vctx);
        click(&mut vctx, "delete-session");
        settle(cx, &mut vctx);
        click(&mut vctx, "confirm-delete");
        settle(cx, &mut vctx);
        assert!(vctx.debug_bounds("unsent-chat-0").is_none());
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn project_delete_blocks_busy_sessions_and_cancel_keeps_the_project(cx: &mut TestAppContext) {
    for (checking, stopping) in [(true, false), (false, false), (false, true)] {
        let fixture = DisposableFixture::create();
        let state = fixture.root().join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("projects.json"),
            serde_json::json!([
                {"path":fixture.project_dir(),"name":"Busy project"}
            ])
            .to_string(),
        )
        .unwrap();
        let launch = PiLaunch::isolated(vec![
            (
                "PATH".into(),
                fixture.root().join("no-tools").into_os_string(),
            ),
            ("HOME".into(), fixture.root().join("home").into_os_string()),
            (
                "PI_CODING_AGENT_DIR".into(),
                fixture.root().join("agent").into_os_string(),
            ),
        ]);
        let task = cx.update(|cx| open_main_window_with_pi(&state, launch, cx));
        let window = task.await.unwrap();
        let mut vctx = VisualTestContext::from_window(*window, cx);
        settle(cx, &mut vctx);
        click(&mut vctx, "new-chat-project-0");
        settle(cx, &mut vctx);
        let mut generation = None;
        window
            .update(cx, |root, _, cx| {
                let (path, id) = root.selected_chat.clone().unwrap();
                let chat = root
                    .chats
                    .get_mut(&path)
                    .unwrap()
                    .iter_mut()
                    .find(|c| c.id == id)
                    .unwrap();
                chat.chat_runtime.begin_preparing();
                if !checking {
                    generation = chat.chat_runtime.begin_run();
                    if stopping {
                        chat.chat_runtime.request_stop();
                    }
                }
                cx.notify();
            })
            .unwrap();
        settle(cx, &mut vctx);
        let projects = std::fs::read(state.join("projects.json")).unwrap();
        let drafts = std::fs::read(state.join("drafts.json")).unwrap();
        click(&mut vctx, "remove-project-0");
        settle(cx, &mut vctx);
        assert!(tree(cx, *window).contains("Deletion blocked:"));
        click(&mut vctx, "confirm-delete");
        settle(cx, &mut vctx);
        assert!(vctx.debug_bounds("delete-popup").is_some());
        assert!(vctx.debug_bounds("unsent-chat-0").is_some());
        assert_eq!(
            std::fs::read(state.join("projects.json")).unwrap(),
            projects
        );
        assert_eq!(std::fs::read(state.join("drafts.json")).unwrap(), drafts);
        vctx.simulate_keystrokes("escape");
        settle(cx, &mut vctx);
        assert!(vctx.debug_bounds("delete-popup").is_none());
        assert_eq!(
            window.read_with(cx, |root, _| root.projects.len()).unwrap(),
            1
        );
        window
            .update(cx, |root, _, cx| {
                let (path, id) = root.selected_chat.clone().unwrap();
                let chat = root
                    .chats
                    .get_mut(&path)
                    .unwrap()
                    .iter_mut()
                    .find(|c| c.id == id)
                    .unwrap();
                if let Some(generation) = generation {
                    chat.chat_runtime.settle_run(generation, false);
                } else {
                    chat.chat_runtime.settle_preparing();
                }
                cx.notify();
            })
            .unwrap();
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

/// SPI-022 sidebar regression: while a chat runs, its activity indicator (now
/// the animated busy spinner that replaced the old " · Running…" text) must sit
/// on the session name's center line. The row is a flex row mixing two sizes;
/// without cross-axis centering the smaller indicator box is stretched to the
/// row and drawn top-aligned above the name. A stretched indicator is exactly
/// as tall as the name box, so the height comparison below fails on the
/// misaligned layout. The test also pins that the literal busy text is gone
/// while the accessible name still conveys "Running".
#[gpui::test]
async fn sidebar_activity_indicator_aligns_with_the_session_name(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    let launch = PiLaunch::isolated(vec![
        (
            "PATH".into(),
            fixture.root().join("no-tools").into_os_string(),
        ),
        ("HOME".into(), fixture.root().join("home").into_os_string()),
        (
            "PI_CODING_AGENT_DIR".into(),
            fixture.root().join("agent").into_os_string(),
        ),
    ]);
    let task = cx.update(|cx| open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    click(&mut vctx, "new-chat-project-chat");
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, cx| {
            let (path, id) = root.selected_chat.clone().unwrap();
            let chat = root
                .chats
                .get_mut(&path)
                .unwrap()
                .iter_mut()
                .find(|c| c.id == id)
                .unwrap();
            chat.chat_runtime.begin_preparing();
            chat.chat_runtime.begin_run();
            cx.notify();
        })
        .unwrap();
    settle(cx, &mut vctx);
    let row = vctx.debug_bounds("unsent-chat-0").unwrap();
    let name = vctx.debug_bounds("chat-name-0").unwrap();
    let activity = vctx.debug_bounds("chat-activity-0").unwrap();
    // The indicator keeps its own shorter box instead of being stretched to
    // the row, and its center line matches the name's within a pixel.
    assert!(
        activity.size.height < name.size.height,
        "activity indicator must not stretch to the row height: {activity:?} vs {name:?}"
    );
    let name_center = (name.top() + name.bottom()) / 2.0;
    let activity_center = (activity.top() + activity.bottom()) / 2.0;
    assert!(
        (name_center - activity_center).abs() <= px(1.),
        "activity indicator must be centered on the session name: {name:?} vs {activity:?}"
    );
    assert!(row.contains(&activity.center()));
    // The spinner replaces the painted text; the run state stays conveyed via
    // the indicator's accessible name.
    let rendered = tree(cx, *window);
    assert!(
        !contains_text(&rendered, " · Running…"),
        "the literal busy text must be gone while a chat runs: {rendered}"
    );
    let a11y: serde_json::Value = serde_json::from_str(&rendered).unwrap();
    assert!(a11y["nodes"].as_object().unwrap().values().any(|node| {
        node["element_id"] == "Name(\"chat-activity-0\")"
            && node["aria"]["label"]
                .as_str()
                .is_some_and(|label| label.starts_with("Running · "))
    }));
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

/// Exercise the real Quit/Stay Open callbacks and the waiting task's next tick.
/// Only the run lifecycle is controlled, as in the deletion tests above; no Pi
/// process or stop-confirmation protocol is simulated by this test.
#[gpui::test]
async fn canceled_quit_releases_the_loop_without_disturbing_the_run(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    let launch = PiLaunch::isolated(vec![
        (
            "PATH".into(),
            fixture.root().join("no-tools").into_os_string(),
        ),
        ("HOME".into(), fixture.root().join("home").into_os_string()),
        (
            "PI_CODING_AGENT_DIR".into(),
            fixture.root().join("agent").into_os_string(),
        ),
    ]);
    let task = cx.update(|cx| open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    click(&mut vctx, "new-chat-project-chat");
    settle(cx, &mut vctx);
    let generation = window
        .update(cx, |root, _, cx| {
            let chat = root.chats.values_mut().next().unwrap().first_mut().unwrap();
            assert!(chat.chat_runtime.begin_preparing());
            let generation = chat.chat_runtime.begin_run().unwrap();
            cx.notify();
            generation
        })
        .unwrap();
    settle(cx, &mut vctx);
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    vctx.simulate_keystrokes("tab tab enter");
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Stopping runs — waiting for every chat to confirm."));
    let waiting_generation = window
        .update(cx, |root, _, _| {
            assert_eq!(
                root.chats.values().next().unwrap()[0]
                    .chat_runtime
                    .activity(),
                chat_runtime::Activity::Stopping
            );
            root.quit_generation
        })
        .unwrap();
    vctx.simulate_keystrokes("tab enter");
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| {
            assert!(root.quit_dialog.is_none());
            assert_ne!(
                root.quit_generation, waiting_generation,
                "Stay Open invalidates the waiting quit task"
            );
            assert_eq!(
                root.chats.values().next().unwrap()[0]
                    .chat_runtime
                    .activity(),
                chat_runtime::Activity::Stopping
            );
        })
        .unwrap();
    // Wake the actual pending quit task after cancellation. It must exit before
    // touching the dismissed dialog; the run must remain unsettled and editable.
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(50));
    settle(cx, &mut vctx);
    assert!(!tree(cx, *window).contains("Quit Simple Pi IDE?"));
    click(&mut vctx, "chat-composer");
    vctx.simulate_input("draft after canceled quit");
    settle(cx, &mut vctx);
    assert!(contains_text(
        &tree(cx, *window),
        "draft after canceled quit"
    ));
    window
        .update(cx, |root, _, cx| {
            let chat = root.chats.values_mut().next().unwrap().first_mut().unwrap();
            assert_eq!(
                chat.chat_runtime.activity(),
                chat_runtime::Activity::Stopping
            );
            assert!(chat.chat_runtime.settle_run(generation, false));
            cx.notify();
        })
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(50));
    settle(cx, &mut vctx);
    assert!(vctx.debug_bounds("send-message").is_some());
    assert!(contains_text(
        &tree(cx, *window),
        "draft after canceled quit"
    ));
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi059_notifications_do_not_dirty_drafts_and_quit_waits_for_last_edit(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    let launch = PiLaunch::isolated(vec![
        (
            "PATH".into(),
            fixture.root().join("no-tools").into_os_string(),
        ),
        ("HOME".into(), fixture.root().join("home").into_os_string()),
        (
            "PI_CODING_AGENT_DIR".into(),
            fixture.root().join("agent").into_os_string(),
        ),
    ]);
    let task = cx.update(|cx| open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    click(&mut vctx, "new-chat-project-chat");
    settle(cx, &mut vctx);
    let writer = window
        .update(cx, |root, _, _| root.draft_bytes.writer.clone())
        .unwrap();
    let before = writer.revision();
    let original = std::fs::read(state.join("drafts.json")).unwrap();
    for _ in 0..100 {
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
    }
    settle(cx, &mut vctx);
    assert_eq!(writer.revision(), before);
    assert_eq!(std::fs::read(state.join("drafts.json")).unwrap(), original);
    let release = state_writer::tests::gate(&writer);
    click(&mut vctx, "chat-composer");
    vctx.simulate_input("last edited draft 漢🙂");
    settle(cx, &mut vctx);
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Saving chat drafts"));
    window
        .update(cx, |root, _, _| assert!(!root.pi_checks.is_closed()))
        .unwrap();
    assert_eq!(std::fs::read(state.join("drafts.json")).unwrap(), original);
    release.send(()).unwrap();
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| assert!(root.pi_checks.is_closed()))
        .unwrap();
    let rows = crate::local_state::load_drafts(&state.join("drafts.json")).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].message, "last edited draft 漢🙂");
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi059_quit_failed_save_keeps_recovery_open_and_retry_saves_before_shutdown(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    let launch = PiLaunch::isolated(vec![
        (
            "PATH".into(),
            fixture.root().join("no-tools").into_os_string(),
        ),
        ("HOME".into(), fixture.root().join("home").into_os_string()),
        (
            "PI_CODING_AGENT_DIR".into(),
            fixture.root().join("agent").into_os_string(),
        ),
    ]);
    let task = cx.update(|cx| open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    click(&mut vctx, "new-chat-project-chat");
    settle(cx, &mut vctx);
    let file = state.join("drafts.json");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    click(&mut vctx, "chat-composer");
    vctx.simulate_input("recover after storage failure");
    settle(cx, &mut vctx);
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Could not save chat drafts"));
    window
        .update(cx, |root, _, _| assert!(!root.pi_checks.is_closed()))
        .unwrap();
    vctx.simulate_keystrokes("tab enter");
    settle(cx, &mut vctx);
    assert!(contains_text(
        &tree(cx, *window),
        "recover after storage failure"
    ));
    std::fs::remove_dir(&file).unwrap();
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| assert!(root.pi_checks.is_closed()))
        .unwrap();
    assert_eq!(
        crate::local_state::load_drafts(&file).unwrap()[0].message,
        "recover after storage failure"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi059_pending_deletion_and_other_draft_edit_survive_coalescing_and_restart(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    let launch = PiLaunch::isolated(vec![
        (
            "PATH".into(),
            fixture.root().join("no-tools").into_os_string(),
        ),
        ("HOME".into(), fixture.root().join("home").into_os_string()),
        (
            "PI_CODING_AGENT_DIR".into(),
            fixture.root().join("agent").into_os_string(),
        ),
    ]);
    let task = cx.update(|cx| open_main_window_with_pi(&state, launch.clone(), cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    click(&mut vctx, "new-chat-project-chat");
    settle(cx, &mut vctx);
    click(&mut vctx, "chat-composer");
    vctx.simulate_input("Keep this draft");
    click(&mut vctx, "new-chat-project-chat");
    settle(cx, &mut vctx);
    let writer = window
        .update(cx, |root, _, _| root.draft_bytes.writer.clone())
        .unwrap();
    let release = state_writer::tests::gate(&writer);
    click(&mut vctx, "delete-session");
    settle(cx, &mut vctx);
    click(&mut vctx, "confirm-delete");
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| {
            assert!(root.delete_dialog.is_some());
            assert!(
                root.chats
                    .values()
                    .flatten()
                    .find(|chat| chat.id == 1)
                    .unwrap()
                    .chat_runtime
                    .is_deleting()
            );
            assert!(root.chats.values().flatten().any(|chat| chat.id == 1));
            // Controlled interleaving at the production editor boundary. The UI
            // modal prevents new gestures, but another producer can still complete.
            root.selected_chat = Some((root.chat_group.path.clone(), 0));
            root.reset_composer_selection();
            root.replace_composer_text(None, " — concurrent edit")
                .unwrap();
        })
        .unwrap();
    release.send(()).unwrap();
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| {
            assert!(root.delete_dialog.is_none());
            assert!(!root.chats.values().flatten().any(|chat| chat.id == 1));
        })
        .unwrap();
    let rows = crate::local_state::load_drafts(&state.join("drafts.json")).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].message, "Keep this draft — concurrent edit");
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let task = cx.update(|cx| open_main_window_with_pi(&state, launch, cx));
    let reopened = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle(cx, &mut vctx);
    click(&mut vctx, "unsent-chat-0");
    settle(cx, &mut vctx);
    assert!(contains_text(
        &tree(cx, *reopened),
        "Keep this draft — concurrent edit"
    ));
    assert!(vctx.debug_bounds("unsent-chat-1").is_none());
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

fn spi060_launch(fixture: &DisposableFixture) -> PiLaunch {
    PiLaunch::isolated(vec![
        (
            "PATH".into(),
            fixture.root().join("no-tools").into_os_string(),
        ),
        ("HOME".into(), fixture.root().join("home").into_os_string()),
        (
            "PI_CODING_AGENT_DIR".into(),
            fixture.root().join("agent").into_os_string(),
        ),
    ])
}

#[gpui::test]
async fn spi060_slow_project_saves_keep_foreground_navigation_live_and_quit_waits_for_latest(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    let other = fixture.root().join("other-project");
    let removed = fixture.root().join("removed-project");
    std::fs::create_dir(&other).unwrap();
    std::fs::create_dir(&removed).unwrap();
    let other = other.canonicalize().unwrap();
    let owner = fixture.project_dir().canonicalize().unwrap();
    let launch = spi060_launch(&fixture);
    let window = cx
        .update(|cx| open_main_window_with_pi(&state, launch.clone(), cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    let writer = window
        .update(cx, |root, _, _| root.project_writer.clone())
        .unwrap();
    let first = state_writer::tests::gate(&writer);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![owner.clone()]));
    settle(cx, &mut vctx); // first snapshot captured, publish held
    assert!(tree(cx, *window).contains("Saving project changes"));
    assert!(!state.join("projects.json").exists());
    let removed = removed.canonicalize().unwrap();
    let latest = state_writer::tests::gate(&writer);
    window
        .update(cx, |root, _, cx| root.remove_project(&owner, cx))
        .unwrap();
    for path in [&other, &owner, &removed] {
        window
            .update(cx, |root, _, cx| root.add_project(cx))
            .unwrap();
        cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
        settle(cx, &mut vctx);
    }
    window
        .update(cx, |root, _, cx| root.remove_project(&removed, cx))
        .unwrap();
    // Same foreground stays responsive while the first disk save is held.
    click(&mut vctx, "new-chat-project-chat");
    settle(cx, &mut vctx);
    click(&mut vctx, "chat-composer");
    vctx.simulate_input("independent standalone draft");
    settle(cx, &mut vctx);
    first.send(()).unwrap();
    settle(cx, &mut vctx); // old revision saved; latest publish still held
    assert!(tree(cx, *window).contains("Saving project changes"));
    window
        .update(cx, |root, _, _| {
            assert!(root.selected == Some(SidebarGroup::Chat));
            assert_eq!(root.active_message(), Some("independent standalone draft"));
        })
        .unwrap();
    let old = crate::local_state::load_projects(&state.join("projects.json"));
    assert_eq!(old.records.len(), 1);
    assert_eq!(old.records[0].path, owner.to_string_lossy());
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Saving chat drafts and project changes"));
    window
        .update(cx, |root, _, _| assert!(!root.pi_checks.is_closed()))
        .unwrap();
    latest.send(()).unwrap();
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| assert!(root.pi_checks.is_closed()))
        .unwrap();
    let saved = crate::local_state::load_projects(&state.join("projects.json"));
    assert!(saved.writable);
    assert_eq!(
        saved
            .records
            .iter()
            .map(|p| p.path.as_str())
            .collect::<Vec<_>>(),
        vec![other.to_str().unwrap(), owner.to_str().unwrap()]
    );
    assert!(removed.is_dir() && owner.is_dir());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let reopened = cx
        .update(|cx| open_main_window_with_pi(&state, launch, cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle(cx, &mut vctx);
    reopened
        .update(cx, |root, _, _| {
            assert!(root.selected.is_none() && root.selected_chat.is_none());
            assert_eq!(root.projects.len(), 2);
        })
        .unwrap();
    click(&mut vctx, "unsent-chat-0");
    settle(cx, &mut vctx);
    assert!(contains_text(
        &tree(cx, *reopened),
        "independent standalone draft"
    ));
    reopened.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi060_project_failure_blocks_quit_and_retry_preserves_latest_removal_and_add(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    let other = fixture.root().join("other-project");
    std::fs::create_dir(&other).unwrap();
    let other = other.canonicalize().unwrap();
    let owner = fixture.project_dir().canonicalize().unwrap();
    let window = cx
        .update(|cx| open_main_window_with_pi(&state, spi060_launch(&fixture), cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![owner.clone()]));
    settle(cx, &mut vctx);
    let file = state.join("projects.json");
    let baseline = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap(); // deterministic publish/read failure, no OS permission assumptions
    window
        .update(cx, |root, _, cx| root.remove_project(&owner, cx))
        .unwrap();
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![other.clone()]));
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Project changes not saved."));
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Could not save project changes."));
    window
        .update(cx, |root, _, _| assert!(!root.pi_checks.is_closed()))
        .unwrap();
    // Recover the previous complete durable file; Retry Quit must replace it
    // with the latest requested state, not the failed deletion alone.
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, baseline).unwrap();
    vctx.simulate_keystrokes("tab tab enter");
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| assert!(root.pi_checks.is_closed()))
        .unwrap();
    let saved = crate::local_state::load_projects(&file);
    assert_eq!(saved.records.len(), 1);
    assert_eq!(saved.records[0].path, other.to_string_lossy());
    assert!(owner.is_dir());
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi060_protected_project_add_and_quit_never_acknowledge_an_unsubmitted_change(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    std::fs::create_dir(&state).unwrap();
    let file = state.join("projects.json");
    std::fs::write(&file, r#"{"version":999,"records":[]}"#).unwrap();
    let window = cx
        .update(|cx| open_main_window_with_pi(&state, spi060_launch(&fixture), cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Project changes not saved."));
    let repaired = r#"[{"path":"/disposable/preserved-after-repair","name":"Preserved"}]"#;
    std::fs::write(&file, repaired).unwrap();
    click(&mut vctx, "retry-project-save");
    settle(cx, &mut vctx);
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Could not save project changes."));
    window
        .update(cx, |root, _, _| assert!(!root.pi_checks.is_closed()))
        .unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), repaired);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi060_late_picker_and_public_mutations_are_rejected_after_quit_barrier(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    let owner = fixture.project_dir().canonicalize().unwrap();
    let late = fixture.root().join("late-project");
    std::fs::create_dir(&late).unwrap();
    let window = cx
        .update(|cx| open_main_window_with_pi(&state, spi060_launch(&fixture), cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    let writer = window
        .update(cx, |root, _, _| root.project_writer.clone())
        .unwrap();
    let initial_save = state_writer::tests::gate(&writer);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![owner.clone()]));
    settle(cx, &mut vctx);
    // Leave the actual native path-prompt callback pending across Quit's
    // revision barrier, rather than calling an insertion helper ourselves.
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    let (cleanup_done, cleanup_pending) = futures::channel::oneshot::channel();
    window
        .update(cx, |root, _, _| {
            assert!(!root.pi_checks.is_closed());
            root.quit_dialog.as_mut().unwrap().cleanup_gate = Some(cleanup_pending);
        })
        .unwrap();
    initial_save.send(()).unwrap();
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| assert!(root.pi_checks.is_closed()))
        .unwrap();
    assert!(tree(cx, *window).contains("Closing Pi conversations"));
    let baseline = std::fs::read(state.join("projects.json")).unwrap();
    let revision = writer.revision();
    // Any incorrectly admitted late save would now be both held and destined
    // to fail. Rejection must leave the acknowledged snapshot untouched.
    let late_save = state_writer::tests::gate(&writer);
    std::fs::remove_file(state.join("projects.json")).unwrap();
    std::fs::create_dir(state.join("projects.json")).unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![late.clone()]));
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| {
            assert_eq!(
                root.projects.len(),
                1,
                "late picker must not accept an unsavable project"
            );
            assert_eq!(root.projects[0].path, owner);
        })
        .unwrap();
    assert!(tree(cx, *window).contains("Project addition was not accepted"));
    window
        .update(cx, |root, _, cx| {
            root.remove_project(&owner, cx);
            root.show_project_delete(&owner, cx);
            let _ = root.save_project_metadata(cx);
            root.add_project(cx);
            assert_eq!(root.projects.len(), 1);
            assert!(root.delete_dialog.is_none());
        })
        .unwrap();
    settle(cx, &mut vctx);
    assert_eq!(writer.revision(), revision);
    std::fs::remove_dir(state.join("projects.json")).unwrap();
    std::fs::write(state.join("projects.json"), &baseline).unwrap();
    let _ = late_save.send(());
    cleanup_done.send(()).unwrap();
    settle(cx, &mut vctx);
    assert_eq!(
        std::fs::read(state.join("projects.json")).unwrap(),
        baseline
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi060_failed_quit_keeps_picker_admissions_and_stay_open_recovery_usable(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    let owner = fixture.project_dir().canonicalize().unwrap();
    let other = fixture.root().join("other-project");
    std::fs::create_dir(&other).unwrap();
    let other = other.canonicalize().unwrap();
    let window = cx
        .update(|cx| open_main_window_with_pi(&state, spi060_launch(&fixture), cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![owner.clone()]));
    settle(cx, &mut vctx);
    let file = state.join("projects.json");
    let baseline = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    window
        .update(cx, |root, _, cx| {
            root.remove_project(&owner, cx);
            root.add_project(cx);
        })
        .unwrap();
    settle(cx, &mut vctx);
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Could not save project changes."));
    // An unsuccessful barrier must NOT close admissions or strand recovery.
    cx.simulate_path_prompt_response(|_| Some(vec![other.clone()]));
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| {
            assert!(!root.pi_checks.is_closed());
            assert_eq!(root.projects.len(), 1);
            assert_eq!(root.projects[0].path, other);
        })
        .unwrap();
    vctx.simulate_keystrokes("tab enter"); // actual Stay Open action
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| assert!(root.quit_dialog.is_none()))
        .unwrap();
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, baseline).unwrap();
    click(&mut vctx, "retry-project-save");
    settle(cx, &mut vctx);
    assert!(tree(cx, *window).contains("Project changes saved."));
    let saved = crate::local_state::load_projects(&file);
    assert_eq!(saved.records.len(), 1);
    assert_eq!(saved.records[0].path, other.to_string_lossy());
    vctx.simulate_keystrokes("cmd-q");
    settle(cx, &mut vctx);
    window
        .update(cx, |root, _, _| assert!(root.pi_checks.is_closed()))
        .unwrap();
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}
