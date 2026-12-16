//! SPI-006 dev probe binary — verify all twelve Pi slash commands and
//! choose the integration contract with the installed Pi on real macOS
//! (dev-only; see issue #7 / SPI-006).
//!
//! Launch this the way a user would launch the IDE (`cargo run --features
//! dev-probes --bin pi-command-probe`; SPI-064 gates the probe binaries
//! behind the explicit dev-probes feature). It discovers the installed `pi`
//! executable, then
//! runs scenarios against disposable fixtures, each asserting externally
//! observable results (RPC responses, `get_state` fields, the on-disk
//! session store, process exit codes):
//!
//! - `commands`: /model, /thinking, /name, /session, /tree (reads), /copy
//!   (data path), /fork, /clone, /new, /resume, persistence on reopen,
//!   and /quit (orderly stdin close) in one RPC session.
//! - `cancel`: interactive cancel behavior for /new, /resume, /fork, and
//!   /clone via a disposable extension that cancels the switch/fork
//!   hooks.
//! - `compact`: /compact wiring (honest small-session error) and a real
//!   compaction on a large session.
//! - `gaps`: the twelve TUI command names sent as RPC `type` strings,
//!   documenting which are accepted and which escalate as gaps/app
//!   actions.
//!
//! Exit codes: 0 = all selected scenarios passed, 1 = a check failed,
//! 3 = environment-blocked (Pi missing, no alternate model, ...).

use std::process::ExitCode;
use std::time::Duration;

use simple_pi_ide::{pi_command_probe, pi_probe};

/// Exit codes observed by this probe.
const EXIT_OK: u8 = 0;
const EXIT_FAILED: u8 = 1;
const EXIT_ENV_BLOCKED: u8 = 3;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut scenario = "all".to_string();
    let mut timeout = Duration::from_secs(600);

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
                eprintln!("pi-command-probe: unknown argument {other}");
                return ExitCode::from(EXIT_FAILED);
            }
        }
        i += 1;
    }

    println!("== SPI-006 Pi command verification and integration contract probe ==");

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
    let root = match pi_command_probe::create_probe_root() {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("failed to create disposable probe root: {err}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    println!("disposable probe root: {}", root.display());

    let scenarios: Vec<&str> = match scenario.as_str() {
        "all" => vec!["commands", "cancel", "compact", "gaps"],
        "commands" => vec!["commands"],
        "cancel" => vec!["cancel"],
        "compact" => vec!["compact"],
        "gaps" => vec!["gaps"],
        other => {
            eprintln!("pi-command-probe: unknown scenario {other}");
            return ExitCode::from(EXIT_FAILED);
        }
    };

    let mut any_failed = false;
    let mut any_blocked = false;
    for name in scenarios {
        let result = match name {
            "commands" => pi_command_probe::run_commands_scenario(&pi_bin, &root, timeout),
            "cancel" => pi_command_probe::run_cancel_scenario(&pi_bin, &root, timeout),
            "compact" => pi_command_probe::run_compact_scenario(&pi_bin, &root, timeout),
            "gaps" => pi_command_probe::run_gaps_scenario(&pi_bin, &root, timeout),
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

    pi_command_probe::print_contract();

    if any_failed {
        ExitCode::from(EXIT_FAILED)
    } else if any_blocked {
        ExitCode::from(EXIT_ENV_BLOCKED)
    } else {
        ExitCode::from(EXIT_OK)
    }
}

fn print_report(report: &pi_command_probe::ScenarioReport) {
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
