//! Attachment composition for the composer's file attachments.
//!
//! Attached files are runtime-only chat state: they are never written to the
//! app-local disk schemas, and they are consumed when a prompt is dispatched.
//! The model sees an attachment through the sent prompt itself: readable text
//! up to [`INLINE_LIMIT_BYTES`] is inlined under its absolute path header,
//! while oversized, binary, or unreadable files are referenced by path so the
//! agent can still read them from disk. The transcript bubble carries only the
//! compact path summary, never file contents.

use std::io::Read;
use std::path::{Path, PathBuf};

/// Text attachments at most this size are inlined into the sent prompt.
/// Larger files stay referenced by their path header instead.
pub(super) const INLINE_LIMIT_BYTES: usize = 256 * 1024;

/// The compact transcript-bubble suffix listing attached paths, one per line.
/// Only called when at least one file is attached.
pub(super) fn transcript_summary(attachments: &[PathBuf]) -> String {
    let mut summary = String::from("\n\nAttached files:\n");
    for path in attachments {
        summary.push_str("- ");
        summary.push_str(&path.display().to_string());
        summary.push('\n');
    }
    summary
}

/// The prompt actually sent to Pi: the user's draft followed by one delimited
/// block per attached file. File reads happen here, on whichever executor
/// dispatches the run, never in the transcript path.
pub(super) fn sent_prompt(draft: &str, attachments: &[PathBuf]) -> String {
    if attachments.is_empty() {
        return draft.to_owned();
    }
    let mut prompt = String::with_capacity(draft.len() + 64 * attachments.len());
    prompt.push_str(draft);
    prompt.push_str("\n\n[Attached files]\n");
    for path in attachments {
        prompt.push_str("--- ");
        prompt.push_str(&path.display().to_string());
        prompt.push_str(" ---\n");
        prompt.push_str(&inline_body(path));
    }
    prompt
}

/// The per-file body: inlined text, or an explicit reason the content is only
/// referenced by path. Never fails: every disk outcome is reported honestly.
fn inline_body(path: &Path) -> String {
    let Ok(metadata) = std::fs::metadata(path) else {
        return not_included("unreadable or missing on disk");
    };
    if metadata.len() > INLINE_LIMIT_BYTES as u64 {
        return not_included("larger than the inline limit");
    }
    // Read through a cap: at most one byte past the limit is ever buffered,
    // so a file growing between this stat and the read can neither be
    // inlined past the limit nor buffer without bound. Reading the extra
    // byte makes the growth detectable below.
    let Ok(mut file) = std::fs::File::open(path) else {
        return not_included("unreadable on disk");
    };
    let mut bytes = Vec::new();
    if (&mut file)
        .take(INLINE_LIMIT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return not_included("unreadable on disk");
    }
    if bytes.len() > INLINE_LIMIT_BYTES {
        return not_included("larger than the inline limit");
    }
    String::from_utf8(bytes).map_or_else(
        |_| not_included("binary file"),
        |text| {
            let mut body = text;
            if !body.ends_with('\n') {
                body.push('\n');
            }
            body
        },
    )
}

fn not_included(reason: &str) -> String {
    format!("(not included inline: {reason}; read it from the path above)\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static WRITE_ID: AtomicU64 = AtomicU64::new(0);

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "attachments-{}-{}",
                std::process::id(),
                WRITE_ID.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn no_attachments_sends_the_draft_unchanged() {
        assert_eq!(sent_prompt("hello", &[]), "hello");
        assert_eq!(transcript_summary(&[]), "\n\nAttached files:\n");
    }

    #[test]
    fn readable_text_is_inlined_under_its_path_header() {
        let fixture = Fixture::new();
        let file = fixture.put("notes.txt", b"remember this");
        let prompt = sent_prompt("look:", std::slice::from_ref(&file));
        assert!(prompt.starts_with("look:\n\n[Attached files]\n"));
        assert!(prompt.contains(&format!("--- {} ---\n", file.display())));
        assert!(prompt.ends_with("remember this\n"));
    }

    #[test]
    fn oversized_binary_and_missing_files_stay_referenced_by_path() {
        let fixture = Fixture::new();
        let big = fixture.put("big.txt", &vec![b'a'; INLINE_LIMIT_BYTES + 1]);
        let binary = fixture.put("blob.bin", &[0u8, 159, 146, 150]);
        let missing = fixture.0.join("gone.txt");
        let paths = [big.clone(), binary.clone(), missing];
        let prompt = sent_prompt("", &paths);
        for path in [&big, &binary] {
            assert!(prompt.contains(&format!("--- {} ---\n", path.display())));
        }
        assert!(prompt.contains("(not included inline: larger than the inline limit;"));
        assert!(prompt.contains("(not included inline: binary file;"));
        assert!(prompt.contains("(not included inline: unreadable or missing on disk;"));
        assert!(!prompt.contains("gone.txt ---\n(not included inline: larger"));
    }

    #[test]
    fn a_file_exactly_at_the_inline_limit_is_inlined() {
        let fixture = Fixture::new();
        let file = fixture.put("limit.txt", &vec![b'x'; INLINE_LIMIT_BYTES]);
        let prompt = sent_prompt("", std::slice::from_ref(&file));
        let header = format!("--- {} ---\n", file.display());
        assert!(prompt.contains(&header), "the boundary file is inlined");
        assert!(!prompt.contains("(not included inline:"));
        // The capped read must not truncate a file that fits the limit; the
        // body is the full file plus the trailing-newline guard.
        assert_eq!(
            prompt.split_once(&header).unwrap().1.len(),
            INLINE_LIMIT_BYTES + 1
        );
    }

    #[test]
    fn transcript_summary_lists_one_dash_path_line_per_attachment() {
        let fixture = Fixture::new();
        let first = fixture.put("one.txt", b"1");
        let second = fixture.put("two.rs", b"2");
        let summary = transcript_summary(&[first.clone(), second.clone()]);
        assert_eq!(
            summary,
            format!(
                "\n\nAttached files:\n- {}\n- {}\n",
                first.display(),
                second.display()
            )
        );
    }
}
