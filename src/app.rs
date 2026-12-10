//! Production app shell (SPI-008): the root view and the window open path.
//!
//! This module owns the same user-facing action path the `simple-pi-ide`
//! binary launches: opening the single IDE window with its sidebar
//! placeholder and empty workspace. It lives in the library so the
//! behavior-test runner (`tests/behavior.rs`) can drive the identical path
//! through gpui's `TestAppContext` instead of duplicating the view or the
//! open sequence. The binary keeps the launch behavior unchanged: open the
//! window, activate the app, and quit when the last window closes.
//!
//! The sidebar/workspace text uses the [`text!`] macro rather than a bare
//! string child. gpui only emits an accessibility node for an element that
//! carries both an [`ElementId`] and an accessibility role, and `text!`
//! supplies both (a `Label` role) while rendering through the identical
//! `TextLayout` machinery as a bare string. This makes the user-visible
//! empty state observable to screen readers and to the behavior-test
//! runner's accessibility-tree assertions, without changing what is drawn.

use gpui::{
    App, Bounds, Context, Render, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, rgb, size, text,
};

/// Window title shown in the macOS titlebar.
pub const WINDOW_TITLE: &str = "Simple Pi IDE";

/// Root view of the single IDE window: a sidebar placeholder on the left and
/// an empty chat workspace on the right.
pub struct RootView;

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
                            .child(text!("Projects")),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(0x6b7078))
                            .child(text!("No projects yet")),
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
                            .child(text!("No chat selected")),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(0x6b7078))
                            .child(text!("Open a project to start a chat")),
                    ),
            )
    }
}

/// Opens the single IDE window through the production path.
///
/// Returns the gpui task that resolves to the window handle; the binary
/// detaches it and logs errors, exactly as the inline launch code did
/// before this module existed.
pub fn open_main_window(cx: &mut App) -> gpui::Task<gpui::Result<gpui::WindowHandle<RootView>>> {
    let bounds = Bounds::centered(None, size(px(960.0), px(640.0)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |_, cx| cx.new(|_| RootView),
    )
}
