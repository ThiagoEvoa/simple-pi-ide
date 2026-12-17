//! SPI-003 dev probe binary — verify installed Pi discovery and basic
//! streaming on real macOS (dev-only; see issue #4 / SPI-003).
//!
//! Launch this the way a user would launch the IDE (`cargo run --features
//! dev-probes --bin pi-probe`; SPI-064 gates the probe binaries behind the
//! explicit dev-probes feature). It discovers the installed `pi` executable, launches it in
//! RPC mode inside a disposable working directory, sends one harmless
//! prompt, streams the events to completion, and compares the streamed
//! response with the same prompt run through the Pi JSON CLI.
//!
//! Scenarios (each an externally observable run of this same binary):
//! - default: discovery + RPC streaming + CLI comparison (happy path)
//! - `env PATH=<dir without pi> cargo run`-equivalent: Pi unavailable
//! - `--agent-dir <fixture>`: unusable provider (isolated agent dir whose
//!   configured provider points at an unreachable endpoint)

// Dev-only probe (strict-lint policy: see the [lints] table in Cargo.toml):
// probe scenarios are deliberately single long functions.
#![allow(clippy::too_many_lines)]

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use simple_pi_ide::pi_probe::{self, JsonCliReport, RpcProbeReport};

/// Exit codes observed by this probe.
const EXIT_OK: u8 = 0;
const EXIT_FAILED: u8 = 1;
const EXIT_PI_MISSING: u8 = 3;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut prompt = pi_probe::DEFAULT_PROMPT.to_string();
    let mut agent_dir: Option<PathBuf> = None;
    let mut timeout = Duration::from_secs(180);

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--prompt" => {
                i += 1;
                prompt = args.get(i).cloned().unwrap_or_default();
            }
            "--agent-dir" => {
                i += 1;
                agent_dir = args.get(i).map(PathBuf::from);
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
                eprintln!("pi-probe: unknown argument {other}");
                return ExitCode::from(EXIT_FAILED);
            }
        }
        i += 1;
    }

    println!("== SPI-003 Pi discovery and streaming probe ==");

    // 1. Discovery: find the installed `pi` executable on PATH.
    let pi_bin = match pi_probe::discover_pi() {
        Some(path) => path,
        None => {
            eprintln!(
                "Pi unavailable: no executable named `pi` found on PATH.\n\
                 Install Pi or add its directory to PATH, then re-run this probe.\n\
                 (This is the outcome the IDE would surface for a missing Pi.)"
            );
            return ExitCode::from(EXIT_PI_MISSING);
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

    // 2. Disposable working directory with a sentinel file.
    let cwd = match pi_probe::create_disposable_workspace() {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("failed to create disposable workspace: {err}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    println!("disposable cwd: {}", cwd.display());

    // 3. RPC-mode probe: launch, get_state, one prompt, stream to settled.
    let rpc = match pi_probe::run_rpc_probe(&pi_probe::RpcProbeOptions {
        pi_bin: &pi_bin,
        cwd: &cwd,
        prompt: &prompt,
        agent_dir: agent_dir.as_deref(),
        timeout,
    }) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("RPC probe failed to launch pi: {err}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    print_rpc_report(&rpc);

    // 4. CLI comparison: the same prompt through `pi --mode json`.
    let cli = match pi_probe::run_json_cli(&pi_bin, &cwd, &prompt, agent_dir.as_deref(), timeout) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("JSON CLI comparison failed to launch pi: {err}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    print_cli_report(&cli);

    // 5. Compare the visible outcomes.
    let rpc_text = rpc.final_text_or_streamed();
    let cli_text = cli.final_text.clone();
    println!("\n== comparison ==");
    match (rpc_text.as_deref(), cli_text.as_deref()) {
        (Some(rpc_out), Some(cli_out)) => {
            let identical = rpc_out.trim() == cli_out.trim();
            let marker = rpc_out.contains(pi_probe::PROMPT_MARKER)
                && cli_out.contains(pi_probe::PROMPT_MARKER);
            println!("probe final text: {:?}", rpc_out.trim());
            println!("cli final text:   {:?}", cli_out.trim());
            println!("texts identical: {identical}");
            println!("marker present in both: {marker}");
            if rpc.settled && marker && identical {
                ExitCode::from(EXIT_OK)
            } else {
                ExitCode::from(EXIT_FAILED)
            }
        }
        _ => {
            println!(
                "no comparable assistant text (rpc final/streamed: {:?}, cli final: {:?})",
                rpc_text, cli_text
            );
            ExitCode::from(EXIT_FAILED)
        }
    }
}

fn print_rpc_report(report: &RpcProbeReport) {
    println!("\n== RPC probe (pi --mode rpc) ==");
    println!("launch args: {}", report.launch_args.join(" "));
    println!("prompt response success: {:?}", report.prompt_success);
    println!("prompt disposition: {:?}", report.prompt_disposition);
    if let Some(state) = &report.state {
        println!(
            "get_state model: {} {}",
            state
                .get("model")
                .and_then(|m| m.get("provider"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("<none>"),
            state
                .get("model")
                .and_then(|m| m.get("id"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("<none>"),
        );
        println!("get_state thinkingLevel: {:?}", state.get("thinkingLevel"));
        println!("get_state sessionFile: {:?}", state.get("sessionFile"));
    }
    println!("observed events ({}):", report.observed_events.len());
    for event in &report.observed_events {
        println!("  {event}");
    }
    println!(
        "streamed text (delta accumulation): {:?}",
        report.streamed_text
    );
    println!("stopReason: {:?}", report.stop_reason);
    println!(
        "settled: {} (aborted: {:?})",
        report.settled, report.aborted
    );
    println!("exit code after stdin close: {:?}", report.exit_code);
    println!("elapsed: {:.1}s", report.elapsed.as_secs_f64());
    if !report.error_notes.is_empty() {
        println!("error notes:");
        for note in &report.error_notes {
            println!("  {note}");
        }
    }
    if !report.stderr_tail.is_empty() {
        println!("stderr tail:");
        for line in &report.stderr_tail {
            println!("  {line}");
        }
    }
}

fn print_cli_report(report: &JsonCliReport) {
    println!("\n== JSON CLI (pi --mode json) ==");
    println!("launch args: {}", report.launch_args.join(" "));
    if let Some(session) = &report.session {
        println!(
            "session header: id={} cwd={}",
            session
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("<none>"),
            session
                .get("cwd")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("<none>"),
        );
    }
    println!("observed events ({}):", report.observed_events.len());
    for event in &report.observed_events {
        println!("  {event}");
    }
    println!("final text: {:?}", report.final_text);
    println!("stopReason: {:?}", report.stop_reason);
    println!("exit code: {:?}", report.exit_code);
    println!("elapsed: {:.1}s", report.elapsed.as_secs_f64());
    if !report.error_notes.is_empty() {
        println!("error notes:");
        for note in &report.error_notes {
            println!("  {note}");
        }
    }
    if !report.stderr_tail.is_empty() {
        println!("stderr tail:");
        for line in &report.stderr_tail {
            println!("  {line}");
        }
    }
}

// Small ergonomic helper on the report used by the comparison step.
trait FinalTextOrStreamed {
    fn final_text_or_streamed(&self) -> Option<String>;
}

impl FinalTextOrStreamed for RpcProbeReport {
    fn final_text_or_streamed(&self) -> Option<String> {
        if let Some(message) = &self.final_message {
            if let Some(text) = pi_probe::message_text(message) {
                return Some(text);
            }
        }
        if self.streamed_text.is_empty() {
            None
        } else {
            Some(self.streamed_text.clone())
        }
    }
}
