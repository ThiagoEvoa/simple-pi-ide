//! Crate library surface.
//!
//! The production app is the `simple-pi-ide` binary (`src/main.rs`). The
//! `spike` module is the disposable SPI-002 validation workspace: it is
//! exercised by the dev-only `spike` binary (`src/bin/spike.rs`) and by the
//! scripted checks in `spike.rs`'s test module. Nothing in `spike` is wired
//! into the production app.

// The `app` module is the production app shell (SPI-008): the root view and
// the window open path. The `simple-pi-ide` binary uses it to launch, and
// the behavior-test runner (`tests/behavior.rs`) drives the same path.
pub mod app;

/// Pi RPC discovery, credential-safe readiness, and persistent chat execution.
pub mod pi;

mod local_state;
mod session_association;
mod worktree;

pub mod spike;

// The `pi_probe` module is the disposable SPI-003 validation probe: it is
// exercised by the dev-only `pi-probe` binary (`src/bin/pi_probe.rs`).
// Nothing in `pi_probe` is wired into the production app.
pub mod pi_probe;

// The `session_probe` module is the disposable SPI-004 validation probe:
// it is exercised by the dev-only `session-probe` binary
// (`src/bin/session_probe.rs`). Nothing in `session_probe` is wired into
// the production app.
pub mod session_probe;

// The `run_probe` module is the disposable SPI-005 validation probe: it is
// exercised by the dev-only `run-probe` binary (`src/bin/run_probe.rs`).
// Nothing in `run_probe` is wired into the production app.
pub mod run_probe;

// The `pi_command_probe` module is the disposable SPI-006 validation probe:
// it is exercised by the dev-only `pi-command-probe` binary
// (`src/bin/pi_command_probe.rs`). Nothing in `pi_command_probe` is wired
// into the production app.
pub mod pi_command_probe;

// The `session_handoff_probe` module is the disposable SPI-007 validation
// probe: it is exercised by the dev-only `session-handoff-probe` binary
// (`src/bin/session_handoff_probe.rs`). Nothing in `session_handoff_probe`
// is wired into the production app.
pub mod session_handoff_probe;
