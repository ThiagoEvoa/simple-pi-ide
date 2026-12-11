//! Controlled lifecycle coverage for SPI-023. Only run phase is arranged
//! internally: all input/navigation/Send actions and observations use the real
//! production window. This does not claim a native Stop action exists (SPI-024).
use super::*;
use gpui::{TestAppContext, VisualTestContext};
use std::os::unix::fs::PermissionsExt;

#[allow(dead_code)]
#[path = "../../tests/support/mod.rs"]
mod support;
use support::DisposableFixture;

fn settle(cx: &mut TestAppContext, vctx: &mut VisualTestContext) {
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
    for phase in [RunState::Running, RunState::Stopping] {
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
        click(&mut vctx, "new-chat-action");
        settle(cx, &mut vctx);
        // This is the ONLY controlled production state: no draft, selection,
        // messages, pending prompt, or send helper is set/called by this test.
        window
            .update(cx, |view, _, cx| {
                view.chats.values_mut().next().unwrap()[0].run_state = phase;
                cx.notify();
            })
            .unwrap();
        settle(cx, &mut vctx);
        let draft = "  exact e\u{301}🙂 A draft  ";
        click(&mut vctx, "chat-composer");
        vctx.simulate_input(draft);
        settle(cx, &mut vctx);
        let rendered = tree(cx, *window);
        assert!(contains_text(&rendered, draft), "{rendered}");
        let reason = if phase == RunState::Stopping {
            "Send unavailable while Pi is stopping."
        } else {
            "Send unavailable while Pi is running."
        };
        assert!(rendered.contains(reason), "{rendered}");
        assert!(rendered.contains("Nothing is sent, steered, or queued."));
        let a11y: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        // The reason is both visible text and the Send control's own accessible
        // description, not only an unrelated label elsewhere in the window.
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
        click(&mut vctx, "new-chat-action");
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
                view.chats.values_mut().next().unwrap()[0].run_state = RunState::Idle;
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
        // Suppression is scoped to the busy chat, not a global editing change:
        // idle Enter retains its existing newline behavior and does not send.
        click(&mut vctx, "chat-composer");
        vctx.simulate_keystrokes("enter");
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
