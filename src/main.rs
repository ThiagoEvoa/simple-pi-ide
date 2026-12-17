//! Simple Pi IDE — macOS.
//!
//! SPI-001: launch an empty Rust/GPUI window with a sidebar placeholder and
//! an empty workspace. No `WebView`, no Swift frontend, and no Pi launch on
//! startup.
//!
//! SPI-008 moved the root view and the window open path into the
//! `simple_pi_ide::app` library module so the behavior-test runner can
//! drive the same user-facing path. The binary keeps the launch behavior:
//! open the window, activate the app, and quit when the last window closes.

use gpui::TaskExt;
use gpui_platform::application;
use simple_pi_ide::app;

fn main() {
    application()
        // Closing the last window quits the process, so relaunching via the
        // documented command always starts a fresh app.
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
        .run(|cx: &mut gpui::App| {
            #[cfg(target_os = "macos")]
            app::install_native_quit_handler(cx);
            app::open_main_window(cx).detach_and_log_err(cx);
            cx.activate(true);
        });
}
