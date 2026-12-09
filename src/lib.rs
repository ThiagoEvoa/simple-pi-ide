//! Crate library surface.
//!
//! The production app is the `simple-pi-ide` binary (`src/main.rs`). The
//! `spike` module is the disposable SPI-002 validation workspace: it is
//! exercised by the dev-only `spike` binary (`src/bin/spike.rs`) and by the
//! scripted checks in `spike.rs`'s test module. Nothing in `spike` is wired
//! into the production app.

pub mod spike;

// The `pi_probe` module is the disposable SPI-003 validation probe: it is
// exercised by the dev-only `pi-probe` binary (`src/bin/pi_probe.rs`).
// Nothing in `pi_probe` is wired into the production app.
pub mod pi_probe;
