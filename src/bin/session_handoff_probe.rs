//! SPI-007 dev probe binary — decide the CLI-to-IDE session handoff with
//! the installed Pi on real macOS (dev-only; see issue #6 / SPI-007).
//!
//! Launch this the way a user would launch the IDE (`cargo run --features
//! dev-probes --bin session-handoff-probe`; SPI-064 gates the probe binaries
//! behind the explicit dev-probes feature). It discovers the installed `pi`
//! executable,
//! then runs two scenarios against disposable fixtures, each asserting
//! externally observable results (RPC responses, the on-disk session
//! store, process exit codes):
//!
//! - `owner-detection`: leave one Pi process holding a session open and
//!   attempt to resume it through a second Pi process without appending a
//!   competing turn; record whether any trustworthy "already open" signal
//!   exists (lock/marker file, ownership rejection, owner/pid/lock field).
//! - `handoff`: exercise the documented close-one-before-opening handoff —
//!   close the owner, resume through a successor, and verify the session
//!   identity, prior history, and on-disk file stay intact.
//!
//! The probe never writes to a session from two processes at once;
//! concurrent writing is not claimed safe. See `src/session_handoff_probe.rs`
//! for the full reasoning.
//!
//! Exit codes: 0 = all selected scenarios passed, 1 = a check failed,
//! 3 = environment-blocked (Pi missing, no models, ...).

use std::process::ExitCode;
use std::time::Duration;

use simple_pi_ide::{pi_probe, session_handoff_probe};

/// Exit codes observed by this probe.
const EXIT_OK: u8 = 0;
const EXIT_FAILED: u8 = 1;
const EXIT_ENV_BLOCKED: u8 = 3;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut scenario = "all".to_string();
    let mut timeout = Duration::from_secs(300);

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scenario" => {
                i += 1;
                scenario = args.get(i).cloned().unwrap_or_default();
            }
            "--timeout-secs" => {
                i += 1;
                timeout = Duration::from_secs(
                    args.get(i)
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(timeout.as_secs()),
                );
            }
            other => {
                eprintln!("session-handoff-probe: unknown argument {other}");
                return ExitCode::from(EXIT_FAILED);
            }
        }
        i += 1;
    }

    println!("== SPI-007 CLI-to-IDE session handoff decision probe ==");

    // 1. Discovery: find the installed `pi` executable on PATH.
    let pi_bin = match pi_probe::discover_pi() {
        Some(path) => path,
        None => {
            eprintln!(
                "Pi unavailable: no executable named `pi` found on PATH.\n\
                 Install Pi or add its directory to PATH, then re-run this probe."
            );
            return ExitCode::from(EXIT_ENV_BLOCKED);
        }
    };
    println!("discovered pi: {}", pi_bin.display());
    match pi_probe::pi_version(&pi_bin) {
        Ok(version) => println!("pi --version: {version}"),
        Err(err) => {
            eprintln!("Pi discovered but `pi --version` failed: {err}");
            return ExitCode::from(EXIT_FAILED);
        }
    }

    // 2. Disposable probe root for all fixtures.
    let root = match session_handoff_probe::create_probe_root() {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("failed to create disposable probe root: {err}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    println!("disposable probe root: {}", root.display());

    let scenarios: Vec<&str> = match scenario.as_str() {
        "all" => vec!["owner-detection", "handoff"],
        "owner-detection" => vec!["owner-detection"],
        "handoff" => vec!["handoff"],
        other => {
            eprintln!(
                "session-handoff-probe: unknown scenario {other} \
                 (expected owner-detection, handoff, or all)"
            );
            return ExitCode::from(EXIT_FAILED);
        }
    };

    let mut reports: Vec<session_handoff_probe::ScenarioReport> = Vec::new();
    let mut any_failed = false;
    let mut any_blocked = false;
    for name in scenarios {
        let result = match name {
            "owner-detection" => {
                session_handoff_probe::run_owner_detection_scenario(&pi_bin, &root, timeout)
            }
            "handoff" => session_handoff_probe::run_handoff_scenario(&pi_bin, &root, timeout),
            _ => unreachable!(),
        };
        let report = match result {
            Ok(report) => report,
            Err(err) => {
                eprintln!("scenario {name} failed to run: {err}");
                any_failed = true;
                continue;
            }
        };
        print_report(&report);
        if report.environment_blocked {
            any_blocked = true;
        } else if !report.passed() {
            any_failed = true;
        }
        reports.push(report);
    }

    session_handoff_probe::print_decision(&reports);

    if any_failed {
        ExitCode::from(EXIT_FAILED)
    } else if any_blocked {
        ExitCode::from(EXIT_ENV_BLOCKED)
    } else {
        ExitCode::from(EXIT_OK)
    }
}

fn print_report(report: &session_handoff_probe::ScenarioReport) {
    println!("\n== scenario: {} ==", report.name);
    for check in &report.checks {
        println!(
            "[{}] {}",
            if check.passed { "PASS" } else { "FAIL" },
            check.name
        );
        println!("       {}", check.detail);
    }
    for note in &report.notes {
        println!("note: {note}");
    }
    if report.environment_blocked {
        println!("RESULT: environment-blocked (not a product behaviour failure)");
    } else if report.passed() {
        println!("RESULT: all checks passed");
    } else {
        println!("RESULT: checks failed");
    }
}
