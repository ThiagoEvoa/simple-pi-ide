//! quit_pending capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::assert_composer_text_and_caret;
use crate::shared::install_spi026_profile;
use crate::shared::install_spi031_history;
use crate::shared::install_spi045_history;
use crate::shared::isolated_pi_environment;
use crate::shared::open_readiness_composer;
use crate::shared::open_session_chooser;
use crate::shared::read_a11y_texts;
use crate::shared::settle_for_a11y;
use crate::shared::spi026_profile;
use crate::shared::spi030_click;
use crate::shared::spi045_session_files;
use crate::shared::spi045_slash;
use crate::support::DisposableFixture;
use gpui::{EntityInputHandler, TestAppContext, VisualTestContext};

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
    let script = include_str!("../support/spi045_rpc.py").replace(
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
    let socket = spi054_install_barrier(
        &fixture,
        include_str!("../support/spi044_rpc.py"),
        "get_tree",
    );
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
    let socket =
        spi054_install_barrier(&fixture, include_str!("../support/spi044_rpc.py"), "prompt");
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
        include_str!("../support/spi033_rpc.py"),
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
        let script = include_str!("../support/spi044_rpc.py");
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
    let script = include_str!("../support/spi044_rpc.py").replace(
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
