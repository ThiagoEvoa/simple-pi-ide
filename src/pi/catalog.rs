//! Bounded, read-only session discovery through the installed Pi SDK.
use super::*;

#[derive(Clone)]
pub(crate) struct SavedSession {
    pub id: String,
    pub path: PathBuf,
    pub launch_path: PathBuf,
    pub cwd: PathBuf,
    pub title: String,
    pub modified: String,
    pub messages: u64,
    pub associated: bool,
    pub saved_model: Option<PiModel>,
    pub explicit_model: Option<PiModel>,
    pub saved_thinking: Option<String>,
    // Only requested for missing-folder handoffs; projected by Pi's SDK,
    // never reconstructed from append-order records by the IDE.
    pub history: Option<Vec<Value>>,
}

// Match Pi 1.9 assertValidSessionId, not the UUID-only identity used when
// creating/binding IDE sessions. Discovery is read-only and also lists CLI IDs.
fn valid_pi_session_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

const LIMIT: usize = 4 * 1024 * 1024;
pub(crate) const CATALOG_FAILURE: &str = "Could not list Pi sessions. Check that Pi 1.9/1.10’s Node SDK and node are available on the app’s PATH, and that Pi settings, session history and saved project associations are readable and valid. Retry after fixing the cause. No sessions were opened or imported.";

impl PiLaunch {
    pub(crate) fn list_project_sessions(
        &self,
        project: &Path,
        state_dir: &Path,
        checks: &PiChecks,
        cancelled: &AtomicBool,
    ) -> Result<Vec<SavedSession>, ()> {
        self.catalog(project, state_dir, checks, cancelled, None, false)
    }

    pub(super) fn catalog(
        &self,
        project: &Path,
        state_dir: &Path,
        checks: &PiChecks,
        cancelled: &AtomicBool,
        selected: Option<&Path>,
        include_history: bool,
    ) -> Result<Vec<SavedSession>, ()> {
        if !project.is_absolute() || !project.is_dir() || cancelled.load(Ordering::Acquire) {
            return Err(());
        }
        // Resolve the package belonging to the actual PATH-selected Pi, not a
        // different global installation. Pi 1.9 and 1.10 share the verified
        // SessionManager/settings adapter contract. Other versions and standalone
        // binaries without the SDK fail rather than guessing their history format.
        let pi = self.executable().ok_or(())?;
        let package = pi
            .ancestors()
            .skip(1)
            .find(|path| {
                std::fs::read(path.join("package.json"))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .is_some_and(|p| {
                        p["name"] == "@earendil-works/pi-coding-agent"
                            && p["version"]
                                .as_str()
                                .is_some_and(|v| v.starts_with("1.9.") || v.starts_with("1.10."))
                    })
            })
            .ok_or(())?;
        let sdk = package.join("dist/index.js");
        if !sdk.is_file() {
            return Err(());
        }
        let node = self.find_executable("node").ok_or(())?;
        let request = serde_json::to_vec(
            &json!({"project": project, "stateDir": state_dir, "selected": selected, "includeHistory": include_history}),
        )
        .map_err(|_| ())?;
        let mut command = Command::new(node);
        command
            .current_dir(project)
            .args([
                "--input-type=module",
                "--eval",
                include_str!("session_catalog.mjs"),
            ])
            .arg(sdk)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        self.configure_command(&mut command);
        let mut state = checks.state();
        if state.closed || cancelled.load(Ordering::Acquire) {
            return Err(());
        }
        let mut child = command.spawn().map_err(|_| ())?;
        let mut stdin = child.stdin.take().ok_or(())?;
        let mut stdout = child.stdout.take().ok_or(())?;
        let id = child.id();
        state.children.insert(id, child);
        drop(state);
        let _process = PiProcess {
            checks: checks.clone(),
            id,
        };
        set_nonblocking(&stdin).map_err(|_| ())?;
        set_nonblocking(&stdout).map_err(|_| ())?;
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut written = 0;
        let mut output = Vec::new();
        // Discovery/settings stay small. A missing-folder handoff carries the
        // SDK projection of a source bounded to 32 MiB, plus JSON/row overhead.
        // Keep that transport bounded without imposing the live RPC record cap
        // on otherwise inspectable histories (including private thinking).
        let output_limit = if include_history {
            64 * 1024 * 1024
        } else {
            LIMIT
        };
        while written < request.len() {
            if cancelled.load(Ordering::Acquire) || checks.is_closed() || Instant::now() >= deadline
            {
                return Err(());
            }
            match stdin.write(&request[written..]) {
                Ok(0) => return Err(()),
                Ok(count) => written += count,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => return Err(()),
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(stdin);
        loop {
            if cancelled.load(Ordering::Acquire) || checks.is_closed() || Instant::now() >= deadline
            {
                return Err(());
            }
            let mut buffer = [0; 8192];
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    output.extend_from_slice(&buffer[..count]);
                    if output.len() > output_limit {
                        return Err(());
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(_) => return Err(()),
            }
        }
        // EOF alone is not success (e.g. an SDK/import failure).
        loop {
            if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
                return Err(());
            }
            let mut state = checks.state();
            let child = state.children.get_mut(&id).ok_or(())?;
            if let Some(status) = child.try_wait().map_err(|_| ())? {
                if !status.success() {
                    return Err(());
                }
                break;
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(5));
        }
        let value: Value = serde_json::from_slice(&output).map_err(|_| ())?;
        let rows = value
            .as_array()
            .filter(|rows| rows.len() <= 2000)
            .ok_or(())?;
        rows.iter()
            .map(|row| {
                let string = |key| {
                    row.get(key)
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .ok_or(())
                };
                let id = string("id")?;
                let path = PathBuf::from(string("path")?);
                if !valid_pi_session_id(&id) || !path.is_absolute() || path.file_name().is_none() {
                    return Err(());
                }
                let launch_path = PathBuf::from(string("launchPath")?);
                if !launch_path.is_absolute() {
                    return Err(());
                }
                let cwd = PathBuf::from(string("cwd")?);
                if !cwd.is_absolute() {
                    return Err(());
                }
                Ok(SavedSession {
                    id,
                    path,
                    launch_path,
                    cwd,
                    title: string("title")?,
                    modified: string("modified")?,
                    messages: row["messages"].as_u64().ok_or(())?,
                    associated: row["associated"].as_bool().ok_or(())?,
                    saved_model: match row.get("savedModel").filter(|v| !v.is_null()) {
                        Some(value) => Some(PiModel::parse(value).ok_or(())?),
                        None => None,
                    },
                    explicit_model: match row.get("explicitModel").filter(|v| !v.is_null()) {
                        Some(value) => Some(PiModel::parse(value).ok_or(())?),
                        None => None,
                    },
                    history: match row.get("history") {
                        Some(value) => Some(value.as_array().ok_or(())?.clone()),
                        None => None,
                    },
                    saved_thinking: row
                        .get("savedThinking")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_accepts_pi_cli_ids_without_widening_saved_ide_identities() {
        for id in [
            "a",
            "9",
            "spi030-Custom.id_1",
            "00000000-0000-4000-8000-000000000001",
        ] {
            assert!(valid_pi_session_id(id), "{id:?}");
        }
        for id in [
            "", ".", "-id", "id_", "../id", "a/b", "a\\b", "a b", "é", "a\0b",
        ] {
            assert!(!valid_pi_session_id(id), "{id:?}");
        }
        assert!(
            SessionIdentity::from_state(&json!({
                "sessionId": "spi030-Custom.id_1", "sessionFile": "/tmp/session.jsonl"
            }))
            .is_none(),
            "CLI discovery must not broaden saved IDE associations"
        );
    }
}
