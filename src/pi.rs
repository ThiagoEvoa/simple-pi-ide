//! Production Pi readiness boundary (SPI-014).
//!
//! This deliberately does not submit prompts or create saved sessions: SPI-015
//! owns running the first chat. Only Pi decides configuration, available models,
//! and trust. Never inspect auth files or surface child output as UI/log text.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// How the Pi child inherits its environment. Normal app launches inherit all
/// configuration unchanged. Isolated launches let integration tests supply a
/// disposable HOME/agent directory without changing process-global environment.
#[derive(Clone, Default)]
pub struct PiLaunch {
    environment: Option<Vec<(OsString, OsString)>>,
}

impl PiLaunch {
    /// A completely isolated environment, with no inherited credentials.
    pub fn isolated(environment: Vec<(OsString, OsString)>) -> Self {
        Self {
            environment: Some(environment),
        }
    }

    fn executable(&self) -> Option<PathBuf> {
        let path = match &self.environment {
            Some(env) => env
                .iter()
                .find(|(key, _)| key == "PATH")
                .map(|(_, value)| value.clone()),
            None => std::env::var_os("PATH"),
        }?;
        std::env::split_paths(&path)
            .map(|dir| dir.join("pi"))
            .find_map(|candidate| {
                let metadata = candidate.metadata().ok()?;
                #[cfg(unix)]
                let executable = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let executable = true;
                (metadata.is_file() && executable)
                    .then(|| candidate.canonicalize().ok())
                    .flatten()
            })
    }

    pub(crate) fn check(&self, cwd: &Path, checks: &PiChecks) -> Readiness {
        let Some(executable) = self.executable() else {
            return Readiness::MissingPi;
        };
        let mut command = Command::new(executable);
        command
            .current_dir(cwd)
            .args(["--mode", "rpc", "--no-session"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Raw startup diagnostics may include secrets. Do not retain them.
            .stderr(Stdio::null());
        if let Some(environment) = &self.environment {
            command.env_clear().envs(environment.iter().cloned());
        }
        // Spawn and register under the same lock as shutdown. Once closing
        // begins, a queued background task cannot start another child.
        let mut state = checks.state();
        if state.closed {
            return Readiness::CheckFailed;
        }
        let Ok(mut child) = command.spawn() else {
            return Readiness::CannotLaunchPi;
        };
        let mut stdout = child.stdout.take().expect("piped stdout");
        let mut stdin = child.stdin.take().expect("piped stdin");
        let id = child.id();
        state.children.insert(id, child);
        drop(state);
        let _process = PiProcess {
            checks: checks.clone(),
            id,
        };
        if set_nonblocking(&stdout).is_err() {
            drop(stdin);
            return Readiness::CheckFailed;
        }
        let result = check_responses(&mut stdin, &mut stdout, checks);
        drop(stdin);
        result
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Readiness {
    MissingPi,
    CannotLaunchPi,
    ProviderUnavailable,
    CheckFailed,
    TimedOut,
    Ready,
}

impl Readiness {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::MissingPi => {
                "Pi executable not found. Install Pi and make `pi --version` work on the PATH used to launch this app, then retry Send. Your draft is unchanged."
            }
            Self::CannotLaunchPi => {
                "Pi could not start. Check that `pi --version` works and repair the Pi installation or executable permissions, then retry Send. Your draft is unchanged."
            }
            Self::ProviderUnavailable => {
                "Pi has no usable configured provider/model. Open Pi in this working folder, configure a provider or sign in there, and select an available model with /model. Retry Send here afterward. Your draft is unchanged."
            }
            Self::CheckFailed => {
                "Pi readiness check failed. Open Pi in this working folder and resolve startup, configuration, or provider errors there. If project resources are needed, review /trust in Pi; the IDE never approves them for you. Then retry Send. Your draft is unchanged."
            }
            Self::TimedOut => {
                "Pi readiness check timed out. Open Pi in this working folder and resolve startup or extension problems there, then retry Send. Your draft is unchanged."
            }
            Self::Ready => {
                "Pi configuration is available. Provider credentials have not been verified remotely. Your draft was not sent; chat runs are not available yet."
            }
        }
    }
}

fn check_responses(stdin: &mut impl Write, stdout: &mut impl Read, checks: &PiChecks) -> Readiness {
    for (id, command) in [
        ("ide-state", "get_state"),
        ("ide-models", "get_available_models"),
    ] {
        if writeln!(stdin, "{}", json!({"id": id, "type": command})).is_err() {
            return Readiness::CheckFailed;
        }
    }
    if stdin.flush().is_err() {
        return Readiness::CheckFailed;
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut model = None;
    let mut models = None;
    let mut has_state = false;
    let mut pending = Vec::new();
    let mut buffer = [0; 8192];
    while Instant::now() < deadline {
        if checks.state().closed {
            return Readiness::CheckFailed;
        }
        let record = if let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
            if newline > 1024 * 1024 {
                return Readiness::CheckFailed;
            }
            let line: Vec<u8> = pending.drain(..=newline).collect();
            match serde_json::from_slice::<Value>(&line) {
                Ok(value) => value,
                Err(_) => return Readiness::CheckFailed,
            }
        } else {
            if pending.len() > 1024 * 1024 {
                return Readiness::CheckFailed;
            }
            match stdout.read(&mut buffer) {
                Ok(0) => return Readiness::CheckFailed,
                Ok(count) => pending.extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Readiness::CheckFailed,
            }
            continue;
        };
        if record.get("type").and_then(Value::as_str) != Some("response") {
            continue;
        }
        let id = record.get("id").and_then(Value::as_str);
        let expected = match id {
            Some("ide-state") => "get_state",
            Some("ide-models") => "get_available_models",
            _ => continue,
        };
        if record.get("command").and_then(Value::as_str) != Some(expected)
            || record.get("success").and_then(Value::as_bool) != Some(true)
        {
            return Readiness::CheckFailed;
        }
        if id == Some("ide-state") {
            let Some(data) = record.get("data").filter(|data| data.is_object()) else {
                return Readiness::CheckFailed;
            };
            has_state = true;
            model = data.get("model").cloned();
        } else {
            let Some(available) = record.pointer("/data/models").and_then(Value::as_array) else {
                return Readiness::CheckFailed;
            };
            models = Some(available.clone());
        }
        if has_state && let Some(models) = &models {
            let selected = model.as_ref().and_then(model_identity);
            return if selected.is_some()
                && models
                    .iter()
                    .any(|available| model_identity(available) == selected)
            {
                Readiness::Ready
            } else {
                Readiness::ProviderUnavailable
            };
        }
    }
    Readiness::TimedOut
}

fn model_identity(model: &Value) -> Option<(&str, &str)> {
    Some((model.get("provider")?.as_str()?, model.get("id")?.as_str()?))
}

#[cfg(unix)]
fn set_nonblocking(stdout: &std::process::ChildStdout) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let fd = stdout.as_raw_fd();
    // SAFETY: stdout owns a live pipe descriptor throughout both fcntl calls.
    // F_GETFL takes no extra argument; F_SETFL takes only the integer flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_nonblocking(_: &std::process::ChildStdout) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Pi readiness requires Unix pipes",
    ))
}

/// Window-owned readiness children. The lock protects spawn/registration and
/// the complete terminate/wait operation, not RPC I/O. Shutdown thus also waits
/// for any normal cleanup already in progress, without a PID-only kill race.
#[derive(Clone, Default)]
pub(crate) struct PiChecks(Arc<Mutex<CheckState>>);

#[derive(Default)]
struct CheckState {
    closed: bool,
    children: HashMap<u32, Child>,
}

impl PiChecks {
    fn state(&self) -> MutexGuard<'_, CheckState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.state().closed
    }

    pub(crate) fn shutdown(&self) {
        let mut state = self.state();
        state.closed = true;
        for (_, mut child) in state.children.drain() {
            // Normal close must finish ownership before the platform exits.
            // Kill only our Child handles; never signal a process name/group.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct PiProcess {
    checks: PiChecks,
    id: u32,
}

impl Drop for PiProcess {
    fn drop(&mut self) {
        let mut state = self.checks.state();
        let Some(mut child) = state.children.remove(&self.id) else {
            return; // Window shutdown already killed and waited for this child.
        };
        // stdin is dropped by the caller before this guard. Allow Pi's normal
        // EOF shutdown, then forcibly end a stalled startup/check. Keep the
        // lock until wait completes so window shutdown cannot outrun cleanup.
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}
