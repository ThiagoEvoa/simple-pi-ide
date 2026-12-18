//! App-owned disk schemas. Decoding never creates folders or runtime entities.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const VERSION: u64 = 1;
static WRITE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredProject {
    pub path: String,
    pub name: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredDraft {
    pub project: String,
    pub message: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    // Legacy files included a runtime chat ID as an ordering hint. Array order
    // is authoritative on restore; new files do not persist runtime IDs.
    #[serde(default, skip_serializing)]
    pub order: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<T> {
    version: u64,
    records: T,
}

pub struct ProjectLoad {
    pub records: Vec<StoredProject>,
    pub warnings: Vec<String>,
    pub writable: bool,
}

fn rows(bytes: &[u8]) -> io::Result<Vec<Value>> {
    let value: Value = serde_json::from_slice(bytes)?;
    if let Value::Array(rows) = value {
        return Ok(rows);
    }
    let envelope: Envelope<Vec<Value>> = serde_json::from_value(value)?;
    if envelope.version != VERSION {
        return Err(io::Error::other(format!(
            "unsupported local-state version {} (supported: {VERSION})",
            envelope.version
        )));
    }
    Ok(envelope.records)
}

// Keep quoted, escaped paths in existing storage warnings, including unusual filenames.
#[allow(clippy::unnecessary_debug_formatting)]
pub fn load_projects(path: &Path) -> ProjectLoad {
    let mut result = ProjectLoad {
        records: vec![],
        warnings: vec![],
        writable: true,
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return result,
        Err(e) => {
            result.writable = false;
            result
                .warnings
                .push(format!("could not read {path:?}: {e}"));
            return result;
        }
    };
    match rows(&bytes) {
        Ok(rows) => {
            for (index, row) in rows.into_iter().enumerate() {
                // Legacy malformed path/name entries may be discarded, but an
                // extension field could carry data from another app version.
                if row
                    .as_object()
                    .is_some_and(|r| r.keys().any(|k| k != "path" && k != "name"))
                {
                    result.writable = false;
                    result.warnings.push(format!(
                        "unknown fields in project entry {index} of {path:?}; original protected"
                    ));
                }
                // Decode known fields for display even if an extension protects writes.
                let known = serde_json::json!({"path": row.get("path"), "name": row.get("name")});
                match serde_json::from_value(known) {
                    Ok(record) => result.records.push(record),
                    Err(e) => result
                        .warnings
                        .push(format!("ignoring project entry {index} of {path:?}: {e}")),
                }
            }
        }
        Err(e) => {
            result.writable = false;
            result.warnings.push(format!(
                "could not decode {path:?}: {e}; original protected"
            ));
        }
    }
    result
}

pub fn load_drafts(path: &Path) -> io::Result<Vec<StoredDraft>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    rows(&bytes)?
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            let draft: StoredDraft = serde_json::from_value(row)
                .map_err(|e| io::Error::other(format!("draft entry {index}: {e}")))?;
            if !Path::new(&draft.project).is_absolute()
                || draft
                    .cwd
                    .as_ref()
                    .is_some_and(|p| !Path::new(p).is_absolute())
            {
                return Err(io::Error::other(format!(
                    "draft entry {index}: paths must be absolute"
                )));
            }
            Ok(draft)
        })
        .collect()
}

pub fn encode<T: Serialize>(records: &[T]) -> io::Result<Vec<u8>> {
    serde_json::to_vec_pretty(&Envelope {
        version: VERSION,
        records,
    })
    .map_err(io::Error::other)
}

pub fn save_projects(path: &Path, records: &[StoredProject]) -> io::Result<()> {
    let loaded = load_projects(path);
    if !loaded.writable {
        return Err(io::Error::other(loaded.warnings.join("; ")));
    }
    atomic_replace(path, &encode(records)?)
}

/// Private same-directory temporary file, synced before atomic replacement.
/// No multi-process read/modify/write guarantee is implied.
pub fn atomic_replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing state directory"))?;
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".local-state-{}-{}.tmp",
        std::process::id(),
        WRITE_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    let _ = std::fs::remove_file(temporary);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "spi058-{}-{}",
                std::process::id(),
                WRITE_ID.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn put(&self, name: &str, value: &Value) -> std::path::PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn legacy_projects_migrate_only_on_save_preserving_order_names_and_missing_paths() {
        use std::os::unix::fs::PermissionsExt;

        let f = Fixture::new();
        let missing = f.0.join("missing/never-create");
        let path = f.put(
            "projects.json",
            &json!([
                {"path": missing, "name": "漢🙂\nfirst"},
                {"path": f.0, "name": "second"}
            ]),
        );
        let original = std::fs::read(&path).unwrap();
        let loaded = load_projects(&path);
        assert!(loaded.writable);
        assert_eq!(loaded.warnings, [] as [String; 0]);
        assert_eq!(loaded.records[0].name, "漢🙂\nfirst");
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(!missing.exists());
        save_projects(&path, &loaded.records).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["version"], VERSION);
        assert_eq!(saved["records"].as_array().unwrap().len(), 2);
        assert_eq!(load_projects(&path).records, loaded.records);
        assert!(!missing.exists());
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn legacy_and_versioned_empty_state_and_absent_files_are_supported() {
        let f = Fixture::new();
        assert_eq!(
            load_projects(&f.0.join("absent")).records,
            [] as [StoredProject; 0]
        );
        assert_eq!(
            load_drafts(&f.0.join("absent")).unwrap(),
            [] as [StoredDraft; 0]
        );
        for value in [json!([]), json!({"version":1,"records":[]})] {
            let path = f.put("state.json", &value);
            assert_eq!(load_projects(&path).records, [] as [StoredProject; 0]);
            assert!(load_projects(&path).writable);
            assert_eq!(load_drafts(&path).unwrap(), [] as [StoredDraft; 0]);
            save_projects(&path, &[]).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap(),
                json!({"version":1,"records":[]})
            );
        }
    }

    #[test]
    fn legacy_drafts_preserve_array_order_ownership_unicode_and_incomplete_context() {
        let f = Fixture::new();
        let standalone = f.0.join("chat-workspace");
        let missing = f.0.join("missing-cwd");
        let path = f.put("drafts.json", &json!([
            {"order":91,"project":standalone,"message":"line one\n漢🙂","title":"自分","cwd":missing},
            {"order":0,"project":f.0,"message":"project draft"}
        ]));
        let original = std::fs::read(&path).unwrap();
        let loaded = load_drafts(&path).unwrap();
        assert_eq!(loaded[0].project, standalone.to_str().unwrap());
        assert_eq!(loaded[0].message, "line one\n漢🙂");
        assert_eq!(loaded[0].title.as_deref(), Some("自分"));
        assert_eq!(loaded[0].cwd.as_deref(), missing.to_str());
        assert_eq!(loaded[1].cwd, None);
        assert_eq!(loaded[1].title, None);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(!standalone.exists() && !missing.exists());
        atomic_replace(&path, &encode(&loaded).unwrap()).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["version"], VERSION);
        assert!(saved["records"][0].get("order").is_none());
        let mut expected = loaded;
        for row in &mut expected {
            row.order = None;
        }
        assert_eq!(load_drafts(&path).unwrap(), expected);
        assert!(!standalone.exists() && !missing.exists());
    }

    #[test]
    fn malformed_project_rows_are_diagnosed_and_allow_legacy_rewrite() {
        let f = Fixture::new();
        let path = f.put(
            "projects.json",
            &json!([
                {"path":"/valid","name":"first"}, {"path":42,"name":"bad"},
                {"name":"missing"}, null, {"path":"/last","name":"last"}
            ]),
        );
        let loaded = load_projects(&path);
        assert!(loaded.writable);
        assert_eq!(loaded.records.len(), 2);
        assert_eq!(loaded.warnings.len(), 3);
        assert!(loaded.warnings[0].contains("entry 1"));
        save_projects(&path, &loaded.records).unwrap();
        assert_eq!(load_projects(&path).records, loaded.records);
    }

    #[test]
    fn unknown_versions_corruption_and_extensions_protect_project_originals() {
        let f = Fixture::new();
        for value in [
            json!({"version":2,"records":[]}),
            json!({"version":0,"records":[]}),
            json!({"version":1,"records":[],"extension":"keep"}),
            json!([{"path":"/valid","name":"name","extension":"keep"}]),
            json!({"not":"a schema"}),
        ] {
            let path = f.put("projects.json", &value);
            let original = std::fs::read(&path).unwrap();
            let loaded = load_projects(&path);
            assert!(!loaded.writable);
            assert_ne!(loaded.warnings, [] as [String; 0]);
            assert!(save_projects(&path, &[]).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
        let path = f.0.join("projects.json");
        std::fs::write(&path, b"[broken").unwrap();
        assert!(!load_projects(&path).writable);
        assert!(save_projects(&path, &[]).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"[broken");
    }

    #[test]
    fn malformed_or_partial_drafts_never_return_a_writable_partial_snapshot() {
        let f = Fixture::new();
        for value in [
            json!({"version":2,"records":[]}),
            json!({"version":1,"records":[],"extension":"keep"}),
            json!([{"project":"/valid","message":"keep"},{"project":"/bad","message":9}]),
            json!([{"project":"relative","message":"keep"}]),
            json!([{"project":"/valid","message":"keep","cwd":"relative"}]),
            json!([{"project":"/valid","message":"keep","extension":"unknown"}]),
        ] {
            let path = f.put("drafts.json", &value);
            let original = std::fs::read(&path).unwrap();
            assert!(load_drafts(&path).is_err());
            assert_eq!(std::fs::read(path).unwrap(), original);
        }
    }

    #[test]
    fn unreadable_store_and_failed_publish_retain_original_and_cleanup_temporary() {
        let f = Fixture::new();
        let directory = f.0.join("state.json");
        std::fs::create_dir(&directory).unwrap(); // Deterministic read failure, even as root.
        std::fs::write(directory.join("sentinel"), b"keep").unwrap();
        assert!(!load_projects(&directory).writable);
        assert!(load_drafts(&directory).is_err());
        assert!(save_projects(&directory, &[]).is_err());
        assert!(atomic_replace(&directory, b"replacement").is_err());
        assert_eq!(std::fs::read(directory.join("sentinel")).unwrap(), b"keep");
        assert_eq!(std::fs::read_dir(&f.0).unwrap().count(), 1);
        let path = f.put("projects.json", &json!([]));
        let original = std::fs::read(&path).unwrap();
        // A parent that is a file deterministically rejects preparation.
        let blocked = path.join("blocked.json");
        assert!(atomic_replace(&blocked, b"new").is_err());
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
}
