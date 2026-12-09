//! SPI-002 spike binary — dev-only macOS validation workspace.
//!
//! Launches the disposable GPUI spike workspace: a composer, a long
//! transcript receiving scripted events, and a large side-by-side diff with
//! independent scroll regions. This binary is not part of the production app;
//! it exists only to exercise the workspace through a user-facing path on
//! real macOS (see issue #3 / SPI-002).

use gpui::{
    App, Bounds, KeyBinding, QuitMode, SharedString, TitlebarOptions, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use gpui_platform::application;
use simple_pi_ide::spike::{self, INITIAL_EVENT_COUNT, SpikeWorkspace};

fn main() {
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            cx.bind_keys([KeyBinding::new("tab", spike::TabNext, None)]);

            let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("SPI-002 Spike".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let workspace = cx.new(|cx| SpikeWorkspace::new(cx));
                    // Seed the initial long transcript, start the scripted
                    // event stream, and focus the composer so typing works
                    // immediately.
                    workspace.update(cx, |workspace, cx| {
                        for index in 0..INITIAL_EVENT_COUNT {
                            workspace
                                .transcript()
                                .update(cx, |transcript, cx| {
                                    transcript.push_scripted_event(SharedString::from(format!(
                                        "event {index:04} — agent step completed (fixture payload)"
                                    )));
                                    cx.notify();
                                });
                        }
                        workspace
                            .transcript()
                            .update(cx, |transcript, cx| {
                                transcript.start_scripted_stream(cx);
                            });
                    });
                    let composer_handle = workspace.read_with(cx, |w, _| {
                        w.composer()
                            .read_with(cx, |composer, _| composer.focus_handle().clone())
                    });
                    composer_handle.focus(window, cx);
                    workspace
                },
            )
            .detach_and_log_err(cx);

            cx.activate(true);
        });
}
