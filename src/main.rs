//! Simple Pi IDE — macOS.
//!
//! SPI-001: launch an empty Rust/GPUI window with a sidebar placeholder and
//! an empty workspace. No WebView, no Swift frontend, and no Pi launch on
//! startup.

use gpui::{
    App, Bounds, Context, Render, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, rgb, size,
};
use gpui_platform::application;

/// Root view of the single IDE window: a sidebar placeholder on the left and
/// an empty chat workspace on the right.
struct RootView;

impl Render for RootView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(0x1e1f22))
            .child(
                // Sidebar placeholder: project/chat list will live here (SPI-009+).
                div()
                    .w(px(260.0))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .bg(rgb(0x24252a))
                    .border_r_1()
                    .border_color(rgb(0x33343a))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(0x9ca0a8))
                            .child("Projects"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(0x6b7078))
                            .child("No projects yet"),
                    ),
            )
            .child(
                // Empty workspace: no chat is selected at startup.
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .text_color(rgb(0x9ca0a8))
                            .child("No chat selected"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(0x6b7078))
                            .child("Open a project to start a chat"),
                    ),
            )
    }
}

fn main() {
    application()
        // Closing the last window quits the process, so relaunching via the
        // documented command always starts a fresh app.
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(960.0), px(640.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Simple Pi IDE".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| RootView),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
