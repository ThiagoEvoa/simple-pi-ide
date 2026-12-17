//! Crate library surface.
//!
//! The production app is the `simple-pi-ide` binary (`src/main.rs`). The
//! retained SPI-002..SPI-007 probe/spike modules are development-only
//! validation tools. Since SPI-064 they compile only when the explicit
//! `dev-probes` feature is enabled, so normal default production builds
//! (and the default `cargo test`/`cargo clippy` configurations) never
//! include their implementation at Rust compilation time. Deliberate
//! developer commands:
//!
//! ```text
//! cargo build --locked --features dev-probes --bin spike
//! cargo build --locked --features dev-probes --bin pi-probe
//! cargo build --locked --features dev-probes --bin session-probe
//! cargo build --locked --features dev-probes --bin run-probe
//! cargo build --locked --features dev-probes --bin pi-command-probe
//! cargo build --locked --features dev-probes --bin session-handoff-probe
//! cargo test --locked --features dev-probes --lib --test behavior
//! ```

// Test-harness lint exceptions (strict-lint policy: see the [lints] table
// in Cargo.toml). gpui's TestAppContext is single-threaded (`Rc`-based), so
// `#[gpui::test]` futures are never `Send`, and long scenario tests are the
// norm in this crate's test modules. Both lints stay fully denied in
// production builds; the exceptions apply only under `cfg(test)`.
#![cfg_attr(test, allow(clippy::future_not_send, clippy::too_many_lines))]

// The `app` module is the production app shell (SPI-008): the root view and
// the window open path. The `simple-pi-ide` binary uses it to launch, and
// the behavior-test runner (`tests/behavior.rs`) drives the same path.
pub mod app;

/// Pi RPC discovery, credential-safe readiness, and persistent chat execution.
pub mod pi;

mod local_state;
mod session_association;
mod worktree;

// The `spike` module is the disposable SPI-002 validation workspace:
// it is exercised by the dev-only `spike` binary (`src/bin/spike.rs`)
// and by the scripted checks in `spike.rs`'s test module. Nothing in
// `spike` is wired into the production app. Compiled only with the
// explicit `dev-probes` feature (SPI-064).
#[cfg(feature = "dev-probes")]
pub mod spike;

// The `pi_probe` module is the disposable SPI-003 validation probe: it is
// exercised by the dev-only `pi-probe` binary (`src/bin/pi_probe.rs`).
// Nothing in `pi_probe` is wired into the production app. Compiled only
// with the explicit `dev-probes` feature (SPI-064). The opt-in actual-Pi
// behavior tests (`tests/behavior`) that use `pi_probe::discover_pi` are
// gated by the same feature.
#[cfg(feature = "dev-probes")]
pub mod pi_probe;

// The `session_probe` module is the disposable SPI-004 validation probe:
// it is exercised by the dev-only `session-probe` binary
// (`src/bin/session_probe.rs`). Nothing in `session_probe` is wired into
// the production app. Compiled only with the explicit `dev-probes` feature
// (SPI-064). It reuses `pi_probe`, so both are gated together.
#[cfg(feature = "dev-probes")]
pub mod session_probe;

// The `run_probe` module is the disposable SPI-005 validation probe: it is
// exercised by the dev-only `run-probe` binary (`src/bin/run_probe.rs`).
// Nothing in `run_probe` is wired into the production app. Compiled only
// with the explicit `dev-probes` feature (SPI-064).
#[cfg(feature = "dev-probes")]
pub mod run_probe;

// The `pi_command_probe` module is the disposable SPI-006 validation probe:
// it is exercised by the dev-only `pi-command-probe` binary
// (`src/bin/pi_command_probe.rs`). Nothing in `pi_command_probe` is wired
// into the production app. Compiled only with the explicit `dev-probes`
// feature (SPI-064). It reuses `session_probe`, so both are gated
// together.
#[cfg(feature = "dev-probes")]
pub mod pi_command_probe;

// The `session_handoff_probe` module is the disposable SPI-007 validation
// probe: it is exercised by the dev-only `session-handoff-probe` binary
// (`src/bin/session_handoff_probe.rs`). Nothing in `session_handoff_probe`
// is wired into the production app. Compiled only with the explicit
// `dev-probes` feature (SPI-064). It reuses `session_probe`, so both are
// gated together.
#[cfg(feature = "dev-probes")]
pub mod session_handoff_probe;
