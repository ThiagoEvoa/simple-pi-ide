//! SPI-004 dev probe binary — verify session and settings round trips with
//! the installed Pi on real macOS (dev-only; see issue #2 / SPI-004).
//!
//! Launch this the way a user would launch the IDE (`cargo run --features
//! dev-probes --bin session-probe`; SPI-064 gates the probe binaries behind
//! the explicit dev-probes feature). It discovers the installed `pi` executable, then runs
//! three scenarios against disposable fixtures, each asserting externally
//! observable results (RPC `get_state` responses, CLI output, and the
//! on-disk session store):
//!
//! - `settings`: list available models/thinking levels, change model +
//!   thinking level + session name, verify the changes in `get_state` and
//!   in the flat JSONL session entries.
//! - `roundtrip`: create a session with settings changes and a probe turn,
//!   resume it in a new RPC process, verify persistence, add a resumed
//!   turn, then reopen through the user-facing CLI (`--mode json
//!   --continue`).
//! - `isolation`: verify the session store is keyed by the working folder
//!   (`--agent-dir` fixture and a disposable git worktree).
//!
//! Exit codes: 0 = all selected scenarios passed, 1 = a check failed,
//! 3 = environment-blocked (Pi missing, no models, no git repository).

use std::process::ExitCode;
use std::time::Duration;

use simple_pi_ide::{pi_probe, session_probe};

/// Exit codes observed by this probe.
const EXIT_OK: u8 = 0;
const EXIT_FAILED: u8 = 1;
const EXIT_ENV_BLOCKED: u8 = 3;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut scenario = "all".to_string();
    let mut timeout = Duration::from_secs(240);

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
                eprintln!("session-probe: unknown argument {other}");
                return ExitCode::from(EXIT_FAILED);
            }
        }
        i += 1;
    }

    println!("== SPI-004 session and settings round-trip probe ==");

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
    let root = match session_probe::create_probe_root("probe") {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("failed to create disposable probe root: {err}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    println!("disposable probe root: {}", root.display());

    // 3. Run the selected scenarios.
    let selected: Vec<&str> = match scenario.as_str() {
        "all" => vec!["settings", "roundtrip", "isolation"],
        "settings" => vec!["settings"],
        "roundtrip" => vec!["roundtrip"],
        "isolation" => vec!["isolation"],
        other => {
            eprintln!(
                "session-probe: unknown scenario {other:?} (expected settings, roundtrip, isolation, or all)"
            );
            return ExitCode::from(EXIT_FAILED);
        }
    };

    let mut reports: Vec<session_probe::ScenarioReport> = Vec::new();
    for name in selected {
        let report = match run_scenario(name, &pi_bin, &root, timeout) {
            Ok(report) => report,
            Err(err) => {
                eprintln!("scenario {name} failed to run: {err}");
                return ExitCode::from(EXIT_FAILED);
            }
        };
        print_report(&report);
        reports.push(report);
    }

    // 4. Overall verdict.
    println!("\n== summary ==");
    let mut any_failed = false;
    let mut any_blocked = false;
    for report in &reports {
        let status = if report.environment_blocked {
            any_blocked = true;
            "ENVIRONMENT-BLOCKED"
        } else if report.passed() {
            "PASS"
        } else {
            any_failed = true;
            "FAIL"
        };
        println!("{}: {status}", report.name);
    }
    if any_failed {
        ExitCode::from(EXIT_FAILED)
    } else if any_blocked {
        ExitCode::from(EXIT_ENV_BLOCKED)
    } else {
        ExitCode::from(EXIT_OK)
    }
}

/// Runs one named scenario. Discovery and version reporting reuse the
/// SPI-003 probe module; scenario logic lives in `session_probe`.
fn run_scenario(
    name: &str,
    pi_bin: &std::path::Path,
    root: &std::path::Path,
    timeout: Duration,
) -> std::io::Result<session_probe::ScenarioReport> {
    match name {
        "settings" => session_probe::run_settings_scenario(pi_bin, root, timeout),
        "roundtrip" => session_probe::run_roundtrip_scenario(pi_bin, root, timeout),
        "isolation" => session_probe::run_isolation_scenario(pi_bin, root, timeout),
        other => unreachable!("scenario {other:?} validated above"),
    }
}

fn print_report(report: &session_probe::ScenarioReport) {
    println!("\n== scenario: {} ==", report.name);
    for check in &report.checks {
        println!(
            "  [{}] {} — {}",
            if check.passed { "PASS" } else { "FAIL" },
            check.name,
            check.detail
        );
    }
    for note in &report.notes {
        println!("  note: {note}");
    }
    if report.environment_blocked {
        println!("  (scenario was environment-blocked, not a behaviour failure)");
    }
}
