//! SPI-005 dev probe binary — verify Pi run isolation, event coverage, and
//! cancellation with the installed Pi on real macOS (dev-only; see issue #5 /
//! SPI-005).
//!
//! Launch this the way a user would launch the IDE (`cargo run --features
//! dev-probes --bin run-probe`; SPI-064 gates the probe binaries behind the
//! explicit dev-probes feature). It discovers the installed `pi` executable, then runs
//! scenarios against disposable fixtures, each asserting externally
//! observable results (RPC event streams, abort confirmations, process exits):
//!
//! - `events`: C3.1 — capture documented event types, compare user-visible
//!   detail (tool arguments, output, errors, status, progress) between the
//!   RPC stream and the CLI (`pi --mode json`).
//! - `isolation`: C3.2 — two harmless long runs; stop one with `abort`;
//!   observe partial output + termination while the other continues.
//! - `stop-confirm`: C3.4 — how cancellation/termination are confirmed;
//!   simulate unconfirmed stops (idle abort, dead process) and distinguish
//!   them from a completed stop; record quit prerequisites.
//!
//! Exit codes: 0 = all selected scenarios passed, 1 = a check failed,
//! 3 = environment-blocked (Pi missing, model refused tools, ...).

use std::process::ExitCode;
use std::time::Duration;

use simple_pi_ide::{pi_probe, run_probe};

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
                eprintln!("run-probe: unknown argument {other}");
                return ExitCode::from(EXIT_FAILED);
            }
        }
        i += 1;
    }

    println!("== SPI-005 Pi run isolation, event coverage and cancellation probe ==");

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

    // 2. Disposable probe root.
    let root = match run_probe::create_probe_root("run") {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("failed to create disposable probe root: {err}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    println!("disposable probe root: {}", root.display());

    let scenarios: Vec<&str> = match scenario.as_str() {
        "all" => vec!["events", "isolation", "stop-confirm"],
        "events" => vec!["events"],
        "isolation" => vec!["isolation"],
        "stop-confirm" => vec!["stop-confirm"],
        other => {
            eprintln!("run-probe: unknown scenario {other}");
            return ExitCode::from(EXIT_FAILED);
        }
    };

    let mut any_failed = false;
    let mut any_blocked = false;
    for name in scenarios {
        let result = match name {
            "events" => run_probe::run_events_scenario(&pi_bin, &root, timeout),
            "isolation" => run_probe::run_isolation_scenario(&pi_bin, &root, timeout),
            "stop-confirm" => run_probe::run_stop_confirm_scenario(&pi_bin, &root, timeout),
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
    }

    if any_failed {
        ExitCode::from(EXIT_FAILED)
    } else if any_blocked {
        ExitCode::from(EXIT_ENV_BLOCKED)
    } else {
        ExitCode::from(EXIT_OK)
    }
}

fn print_report(report: &run_probe::ScenarioReport) {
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
