//! Restore sidebar entries, not live Pi writers. Pi remains the history owner.
use super::*;
use crate::local_state::{self, StoredDraft};
use crate::pi::SavedSession;
use std::sync::atomic::AtomicBool;

#[derive(Default)]
pub(super) struct DraftStore {
    latest: Mutex<Vec<u8>>,
    writer: Mutex<()>,
    // Never replace an unreadable/corrupt store with a partial restoration.
    restore_failed: AtomicBool,
}

pub(super) type DraftBytes = Arc<DraftStore>;

pub(super) enum SidebarSession<'a> {
    Open(&'a Chat),
    Saved(usize, &'a SavedSession),
}

pub(super) fn write_drafts(state: &Path, latest: &DraftBytes) -> Result<(), ()> {
    // The quit hook awaits a final flush. Pending writers take this same lock.
    if latest
        .restore_failed
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Err(());
    }
    let _writer = latest.writer.lock().unwrap();
    // Do not hold the UI snapshot lock during disk I/O.
    let bytes = latest.latest.lock().unwrap().clone();
    if bytes.is_empty() {
        return Ok(());
    }
    let result = local_state::atomic_replace(&state.join("drafts.json"), &bytes);
    result.map_err(|error| {
        eprintln!("Could not save chat drafts: {error}");
    })
}

impl RootView {
    pub(super) fn drafts_unavailable(&self) -> bool {
        self.draft_bytes
            .restore_failed
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub(super) fn restore_drafts(&mut self, cx: &mut Context<Self>) {
        let file = self.state_dir.join("drafts.json");
        let rows = match local_state::load_drafts(&file) {
            Ok(rows) => rows,
            Err(error) => {
                eprintln!(
                    "Could not restore {file:?}: {error}; draft autosave disabled to preserve the original file."
                );
                self.draft_bytes
                    .restore_failed
                    .store(true, std::sync::atomic::Ordering::Release);
                return;
            }
        };
        for row in rows {
            let project = PathBuf::from(row.project);
            let id = self.next_chat_id;
            self.next_chat_id += 1;
            let mut chat = Chat::empty(id, cx);
            chat.preview_pending = false;
            chat.message = row.message.into();
            chat.title = row.title;
            if let Some(path) = row.cwd.map(PathBuf::from) {
                chat.working_context = Some(Ok(WorkingContext {
                    missing: !path.is_dir(),
                    isolated: path != project,
                    path,
                    shared_reason: Some("Restored unsent chat in its original working folder."),
                }));
            } else {
                // Never allocate a replacement worktree silently after restart.
                chat.working_context = Some(Err("Working folder setup did not finish before closing. Retry working context to prepare this draft.".into()));
            }
            self.chats.entry(project).or_default().push(chat);
        }
    }

    pub(super) fn cache_drafts(&self) -> bool {
        let mut rows = Vec::new();
        for (project, chats) in &self.chats {
            for chat in chats
                .iter()
                .filter(|c| c.history_key.is_none() && !c.chat_runtime.is_deleting())
            {
                rows.push((
                    chat.id,
                    StoredDraft {
                        project: project.to_string_lossy().into_owned(),
                        message: chat.message.to_string(),
                        title: chat.title.clone(),
                        cwd: chat
                            .working_context
                            .as_ref()
                            .and_then(|c| c.as_ref().ok())
                            .map(|c| c.path.to_string_lossy().into_owned()),
                        order: None,
                    },
                ));
            }
        }
        // Stable ordering prevents unrelated UI notifications from writing.
        rows.sort_by_key(|(id, _)| *id);
        let rows: Vec<_> = rows.into_iter().map(|(_, record)| record).collect();
        let bytes = local_state::encode(&rows).expect("JSON draft records");
        let mut pending = self.draft_bytes.latest.lock().unwrap();
        if *pending == bytes {
            return false;
        }
        *pending = bytes;
        true
    }

    pub(super) fn watch_drafts(&self, cx: &mut Context<Self>) {
        let latest = self.draft_bytes.clone();
        cx.observe(&cx.entity(), move |this, _, cx| {
            if latest
                .restore_failed
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return;
            }
            if !this.cache_drafts() {
                return;
            }
            let latest = latest.clone();
            let state = this.state_dir.clone();
            cx.background_spawn(async move {
                // Serialize writers and read the newest snapshot under the same
                // lock, so a delayed task cannot overwrite newer input.
                let _ = write_drafts(&state, &latest);
            })
            .detach();
        })
        .detach();
    }

    pub(super) fn discover_sidebar_sessions(&mut self, project: PathBuf, cx: &mut Context<Self>) {
        let launch = self.pi_launch.clone();
        let state = self.state_dir.clone();
        let checks = self.pi_checks.clone();
        let owner = project.clone();
        let task = cx.background_spawn(async move {
            launch.list_project_sessions(&project, &state, &checks, &AtomicBool::new(false))
        });
        cx.spawn(async move |this, cx| {
            let rows = task.await;
            let _ = this.update(cx, |this, cx| {
                this.saved_sidebar.insert(owner, rows);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn sidebar_sessions(&self, project: &Path) -> Vec<SidebarSession<'_>> {
        let saved = self
            .saved_sidebar
            .get(project)
            .and_then(|rows| rows.as_ref().ok());
        let chats = self
            .chats
            .get(project)
            .map(Vec::as_slice)
            .unwrap_or_default();
        // Newly created chats stay above saved history, even after a refresh
        // discovers their new Pi history. Imported chats replace catalog rows
        // in place, rather than being promoted into that leading group.
        let mut rows: Vec<_> = chats
            .iter()
            .filter(|chat| {
                !chat.opened_saved_session
                    || !saved.is_some_and(|saved| {
                        saved.iter().any(|row| {
                            chat.history_key
                                .as_ref()
                                .is_some_and(|(_, path)| path == &row.path)
                        })
                    })
            })
            .map(SidebarSession::Open)
            .collect();
        let mut unopened_index = 0;
        for row in saved.into_iter().flatten() {
            if let Some(chat) = chats.iter().find(|chat| {
                chat.history_key
                    .as_ref()
                    .is_some_and(|(_, path)| path == &row.path)
            }) {
                if chat.opened_saved_session {
                    rows.push(SidebarSession::Open(chat));
                }
            } else if !self.chats.values().flatten().any(|chat| {
                chat.history_key
                    .as_ref()
                    .is_some_and(|(_, path)| path == &row.path)
            }) {
                rows.push(SidebarSession::Saved(unopened_index, row));
                unopened_index += 1;
            }
        }
        rows
    }

    pub(super) fn open_saved_row(
        &mut self,
        project: &Path,
        row: SavedSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.group_for_path(project) else {
            return;
        };
        if self.resume_pending {
            return;
        }
        self.select_group(ix, cx);
        self.open_sidebar_session(project.to_path_buf(), row, window, cx);
    }
}
