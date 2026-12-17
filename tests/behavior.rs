//! SPI-008 behavior-test runner.
//!
//! Documented entry point for driving the same GPUI actions as users, with
//! disposable app state:
//!
//! ```text
//! cargo test --test behavior
//! ```
//!
//! What it drives
//! --------------
//! - The production window open/close path: the binary launches through
//!   `simple_pi_ide::app::open_main_window`, which delegates to
//!   `open_main_window_with_state_dir` (SPI-010); this runner drives that
//!   open path with a disposable state directory under gpui's
//!   `TestAppContext`, then the window is closed through the window-removal
//!   path. Assertions read externally observable results — the user-visible
//!   text exposed by the window's accessibility tree — not private helper
//!   calls.
//! - The disposable temp fixture (`tests/support/mod.rs`): created under the
//!   system temp directory, verified to be isolated from personal projects
//!   (`~/Projects`) and real `~/.pi` sessions, and removed on drop. No test
//!   in this runner touches personal projects or real Pi sessions.
//! - The scripted Pi boundary (`ScriptedPi`): controlled success and
//!   failure event scripts rendered as the documented Pi JSONL records, so
//!   event/failure handling can be exercised without a real Pi.
//! - The SPI-010 restart scenarios: the project list is stored in a
//!   disposable state directory and restored on relaunch with nothing
//!   selected, a fresh state directory starts with no projects, and a
//!   partially malformed state file restores only its well-formed entries. Every
//!   window in this runner is opened through
//!   `open_main_window_with_state_dir` with a directory inside the
//!   disposable fixture, so no test reads or writes the real app-local
//!   state.
//!
//! Demonstrating the empty-state assertion actually fails
//! ------------------------------------------------------
//! The user-visible assertions in
//! `window_opens_and_closes_through_the_production_path` hard-code the
//! expected empty-state strings ("No projects yet", "No chat selected",
//! "Choose Chat or a project to start a chat"). If the expected empty state in
//! `src/app.rs` is changed (for example "No chat selected" renamed), the
//! test fails with the observed a11y text. This was demonstrated on the
//! delivery branch by temporarily changing the production string, running
//! this test, observing the failure, and restoring the string; the command
//! outputs are recorded in the SPI-008 delivery evidence.
//!
//! Scripted vs. manual/smoke cases (honest limits)
//! ------------------------------------------------
//! - Scripted (automated, this file): window open/close through the
//!   production path, user-visible empty-state text via the a11y tree,
//!   fixture isolation from personal state, scripted Pi success/failure
//!   event scripts.
//! - Opt-in actual Pi: `spi014_actual_pi_without_credentials_respects_trust_and_retains_draft`
//!   (run with `--ignored`) drives Send using the installed Pi and a fully
//!   disposable environment, empty auth, and trust canary. It makes no model
//!   request and does not verify remote credentials.
//! - Native macOS window-server/titlebar behavior and real screen-reader
//!   (`VoiceOver`) interaction remain separate smoke/manual checks. The a11y assertions here
//!   use gpui's debug a11y tree, which is the same tree a screen reader
//!   consumes, but they are not a substitute for a real assistive-technology
//!   session.
//! - The SPI-010 restart test closes the window and relaunches within one
//!   test process. State crosses the restart because it is written to disk
//!   on every insert, not on quit; a full process kill/relaunch of the
//!   shipped binary is not exercised by these tests.

// Test-harness lint exceptions (strict-lint policy: see the [lints] table
// in Cargo.toml). This crate is tests only: gpui's TestAppContext is
// single-threaded (`Rc`-based), so `#[gpui::test]` futures are never `Send`,
// and behavior scenarios are long by nature.
#![allow(clippy::future_not_send, clippy::too_many_lines)]

mod support;

#[path = "behavior/shared.rs"]
mod shared;

#[path = "behavior/chat_actions.rs"]
mod chat_actions;

#[path = "behavior/chat_run.rs"]
mod chat_run;

#[path = "behavior/chat_send.rs"]
mod chat_send;

#[path = "behavior/commands.rs"]
mod commands;

#[path = "behavior/composer.rs"]
mod composer;

#[path = "behavior/files.rs"]
mod files;

#[path = "behavior/harness.rs"]
mod harness;

#[path = "behavior/model_settings.rs"]
mod model_settings;

#[path = "behavior/pi_connection.rs"]
mod pi_connection;

#[path = "behavior/projects.rs"]
mod projects;

#[path = "behavior/quit_pending.rs"]
mod quit_pending;

#[path = "behavior/sessions.rs"]
mod sessions;

#[path = "behavior/sidebar.rs"]
mod sidebar;
