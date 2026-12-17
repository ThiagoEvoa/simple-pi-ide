//! App-owned ownership metadata, separate from the removable project list and
//! Pi's history. One immutable file per Pi session avoids cross-chat/instance
//! lost updates. No session discovery or history rewriting lives here.
use serde_json::{Value, json};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static WRITE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionIdentity {
    id: String,
    file: PathBuf,
}

impl SessionIdentity {
    /// Pi 1.9 `get_state`: sessionId is a UUID; sessionFile is allocated at
    /// creation but may not exist until the first conversation entry.
    pub fn from_state(state: &Value) -> Option<Self> {
        let id = state.get("sessionId")?.as_str()?;
        if id.len() != 36
            || !id.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
        {
            return None;
        }
        let file = PathBuf::from(state.get("sessionFile")?.as_str()?);
        if !file.is_absolute() || file.file_name().is_none() {
            return None;
        }
        Some(Self {
            id: id.into(),
            file,
        })
    }

    /// Complete the binding before submitting a prompt. Repeated Sends are
    /// idempotent; a conflicting or malformed existing binding fails closed.
    /// Parent ownership never comes from navigation state or Pi's cwd history.
    pub fn bind(&self, state_dir: &Path, project: &Path, cwd: &Path) -> io::Result<()> {
        if !project.is_absolute() || !cwd.is_absolute() {
            return Err(io::Error::other("Association paths must be absolute"));
        }
        let record = json!({
            "version": 1,
            "session_id": self.id,
            "session_file": self.file,
            "project_path": project,
            "effective_cwd": cwd,
        });
        let directory = state_dir.join("session-associations");
        std::fs::create_dir_all(&directory)?;
        let destination = directory.join(format!("{}.json", self.id));
        let verify_existing = || -> io::Result<()> {
            let saved: Value = serde_json::from_slice(&std::fs::read(&destination)?)?;
            if saved != record {
                return Err(io::Error::other("Session already has another association"));
            }
            Ok(())
        };
        match std::fs::symlink_metadata(&destination) {
            Ok(_) => return verify_existing(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let temporary = directory.join(format!(
            ".{}-{}-{}.tmp",
            self.id,
            std::process::id(),
            WRITE_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec_pretty(&record)?)?;
            file.sync_all()?;
            // Atomic publish without replacement. Another writer can publish
            // this identity meanwhile, but cannot overwrite its original owner.
            match std::fs::hard_link(&temporary, &destination) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => verify_existing(),
                Err(e) => Err(e),
            }
        })();
        let _ = std::fs::remove_file(temporary);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            Self(std::env::temp_dir().join(format!(
                "spi029-store-{}-{nonce}-{}",
                std::process::id(),
                WRITE_ID.fetch_add(1, Ordering::Relaxed)
            )))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn future_or_corrupt_associations_remain_immutable_on_bind() {
        let fixture = Fixture::new();
        let identity = SessionIdentity::from_state(&json!({
            "sessionId": "00000000-0000-4000-8000-000000000001",
            "sessionFile": fixture.0.join("pi/session.jsonl")
        }))
        .unwrap();
        let directory = fixture.0.join("session-associations");
        std::fs::create_dir_all(&directory).unwrap();
        let file = directory.join("00000000-0000-4000-8000-000000000001.json");
        for original in [
            b"{\"version\":999,\"future\":\"keep\"}".as_slice(),
            b"broken",
        ] {
            std::fs::write(&file, original).unwrap();
            assert!(
                identity
                    .bind(
                        &fixture.0,
                        &fixture.0.join("project"),
                        &fixture.0.join("cwd")
                    )
                    .is_err()
            );
            assert_eq!(std::fs::read(&file).unwrap(), original);
        }
    }

    #[test]
    fn competing_writers_publish_one_immutable_owner_and_idempotent_retries() {
        let fixture = Fixture::new();
        let identity = SessionIdentity::from_state(&json!({
            "sessionId": "00000000-0000-4000-8000-000000000001",
            "sessionFile": fixture.0.join("pi/session.jsonl")
        }))
        .unwrap();
        let gate = std::sync::Barrier::new(8);
        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|i| {
                    let (identity, gate, root) = (&identity, &gate, &fixture.0);
                    scope.spawn(move || {
                        let project = root.join(format!("project-{i}"));
                        gate.wait();
                        (
                            project.clone(),
                            identity
                                .bind(root, &project, &root.join("working-cwd"))
                                .is_ok(),
                        )
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        let winners: Vec<_> = results.iter().filter(|(_, ok)| *ok).collect();
        assert_eq!(
            winners.len(),
            1,
            "another project must not overwrite the winning owner"
        );
        let winner = &winners[0].0;
        let file = fixture
            .0
            .join("session-associations/00000000-0000-4000-8000-000000000001.json");
        let saved = std::fs::read(&file).unwrap();
        let record: Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(record["project_path"], json!(winner));
        identity
            .bind(&fixture.0, winner, &fixture.0.join("working-cwd"))
            .unwrap();
        assert_eq!(std::fs::read(file).unwrap(), saved);
        assert_eq!(
            std::fs::read_dir(fixture.0.join("session-associations"))
                .unwrap()
                .count(),
            1,
            "no partial or temporary records remain"
        );
    }

    #[test]
    fn simultaneous_different_sessions_cannot_drop_each_others_bindings() {
        let fixture = Fixture::new();
        std::thread::scope(|scope| {
            for i in 0..8 {
                let root = &fixture.0;
                scope.spawn(move || {
                    let identity = SessionIdentity::from_state(&json!({
                        "sessionId": format!("00000000-0000-4000-8000-{i:012}"),
                        "sessionFile": root.join(format!("pi/{i}.jsonl"))
                    }))
                    .unwrap();
                    identity
                        .bind(root, &root.join("project"), &root.join(format!("cwd-{i}")))
                        .unwrap();
                });
            }
        });
        let records = std::fs::read_dir(fixture.0.join("session-associations"))
            .unwrap()
            .map(|entry| {
                serde_json::from_slice::<Value>(&std::fs::read(entry.unwrap().path()).unwrap())
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(records.len(), 8);
        for i in 0..8 {
            assert!(
                records
                    .iter()
                    .any(|r| r["effective_cwd"] == json!(fixture.0.join(format!("cwd-{i}"))))
            );
        }
    }
}
