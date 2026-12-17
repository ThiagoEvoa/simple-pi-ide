//! Confirmed project-wide session deletion. Never deletes working folders.
use super::*;
use crate::pi::SavedSession;
use std::sync::atomic::AtomicBool;

type HistoryKey = (String, PathBuf);

impl RootView {
    pub(in crate::app) fn finish_saved_project_removals(&mut self, cx: &mut Context<Self>) {
        let removed = std::mem::take(&mut self.pending_project_removals);
        for path in removed {
            self.forget_project_entry(&path, cx);
            if self
                .delete_dialog
                .as_ref()
                .is_some_and(|d| d.project_wide && d.project == path && !d.pending)
            {
                self.delete_dialog = None;
            }
        }
    }

    pub(in crate::app) fn show_project_delete(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.reject_project_change_during_shutdown("deletion", cx) {
            return;
        }
        if self.delete_dialog.is_some() {
            return;
        }
        let Some(project) = self.projects.iter().find(|p| p.path == path) else {
            return;
        };
        let name = project.name.to_string();
        self.cancel_sidebar_resume();
        self.delete_dialog = Some(DeleteDialog {
            project: path.to_path_buf(),
            id: 0,
            name,
            key: None,
            project_wide: true,
            error: None,
            pending: false,
            focus: cx.focus_handle(),
            confirm_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
        });
        cx.notify();
    }

    pub(in crate::app) fn project_deletion_pending(&self) -> bool {
        self.delete_dialog
            .as_ref()
            .is_some_and(|d| d.project_wide && d.pending)
    }

    pub(super) fn project_delete_busy(&self, project: &Path) -> bool {
        let keys: Vec<_> = self
            .chats
            .get(project)
            .into_iter()
            .flatten()
            .filter_map(|chat| chat.history_key.clone())
            .collect();
        self.resume_pending
            || self.chats.iter().any(|(owner, chats)| {
                chats
                    .iter()
                    .any(|chat| affects(project, owner, chat, &keys) && chat.is_busy())
            })
    }

    pub(super) fn project_delete_description(&self, dialog: &DeleteDialog) -> String {
        if let Some(error) = &dialog.error {
            return error.clone();
        }
        if dialog.pending {
            return "Deleting this project's sessions and saving the updated sidebar. Please wait…"
                .into();
        }
        if self.pending_project_removals.contains(&dialog.project) {
            return "All sessions were already deleted. Retry saves only the pending project removal; no histories will be moved again. Project files and working folders are unchanged.".into();
        }
        if self.project_restore_failed {
            return "Project storage is unreadable. Repair projects.json and restart before deleting a project. Nothing has been deleted.".into();
        }
        if self.drafts_unavailable() {
            return "Draft storage is unreadable. Repair drafts.json and restart before deleting a project and all its sessions. Nothing has been deleted.".into();
        }
        if self.project_delete_busy(&dialog.project) {
            return "Deletion blocked: this project has running or busy sessions, or a session is opening. Cancel, Stop and wait for settlement before deleting.".into();
        }
        format!(
            "Delete “{}” and all its sessions? All unsent drafts will be permanently deleted, and all saved sessions will move to macOS Trash. Project files, working folders, other projects and standalone Chat sessions are kept.",
            dialog.name
        )
    }

    pub(super) fn confirm_project_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reject_project_change_during_shutdown("deletion", cx) {
            return;
        }
        let Some(dialog) = &self.delete_dialog else {
            return;
        };
        if !dialog.project_wide || !self.can_confirm_delete(dialog) {
            return;
        }
        let project = dialog.project.clone();
        if !self.projects.iter().any(|p| p.path == project) {
            return;
        }
        if self.pending_project_removals.contains(&project) {
            // Histories and drafts already deleted: retry only metadata, never
            // rediscover/re-delete external histories for this partial outcome.
            self.save_project_removal(project, window, cx);
            return;
        }
        let launch = self.pi_launch.clone();
        let state = self.state_dir.clone();
        let checks = self.pi_checks.clone();
        let owner = project.clone();
        let dialog = self.delete_dialog.as_mut().unwrap();
        dialog.pending = true;
        dialog.error = None;
        dialog.focus.focus(window, cx);
        // The sidebar cache is not proof of completeness. Refresh every saved
        // session, including CLI sessions and sessions in associated worktrees.
        let listing = cx.background_spawn(async move {
            launch.list_project_sessions(&owner, &state, &checks, &AtomicBool::new(false))
        });
        cx.spawn_in(window, async move |this, cx| {
            let rows = listing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.begin_project_trash(project, rows, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn project_delete_error(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.delete_dialog {
            dialog.pending = false;
            dialog.error = Some(message);
        }
        cx.notify();
    }

    fn begin_project_trash(
        &mut self,
        project: PathBuf,
        rows: Result<Vec<SavedSession>, ()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.project_deletion_pending() {
            return;
        }
        let Ok(rows) = rows else {
            self.project_delete_error("Could not verify the complete session list. Nothing was deleted. Check the original project folder, Pi discovery and session-association storage, then retry.".into(), cx);
            return;
        };
        let mut keys: Vec<HistoryKey> = rows.into_iter().map(|row| (row.id, row.path)).collect();
        keys.sort_by(|a, b| a.1.cmp(&b.1));
        if keys
            .windows(2)
            .any(|pair| pair[0].1 == pair[1].1 && pair[0].0 != pair[1].0)
        {
            self.project_delete_error("Conflicting session identities. Nothing was deleted. Repair session ownership before retrying.".into(), cx);
            return;
        }
        keys.dedup();
        // An open chat's old ownership metadata cannot authorize deleting a
        // history that fresh discovery no longer associates with this project.
        if self
            .chats
            .get(&project)
            .into_iter()
            .flatten()
            .filter_map(|c| c.history_key.as_ref())
            .any(|key| !keys.contains(key))
        {
            self.project_delete_error("Could not verify ownership of an open saved session. Nothing was deleted. Restore its history/association and retry.".into(), cx);
            return;
        }
        if self.resume_pending
            || self.chats.iter().any(|(owner, chats)| {
                chats
                    .iter()
                    .any(|chat| affects(&project, owner, chat, &keys) && chat.is_busy())
            })
        {
            self.project_delete_error("Deletion blocked: an affected session is still busy. Cancel, Stop and wait for settlement, then retry.".into(), cx);
            return;
        }
        let mut sessions = Vec::new();
        for (owner, chats) in &mut self.chats {
            for chat in chats
                .iter_mut()
                .filter(|chat| affects(&project, owner, chat, &keys))
            {
                // Drafts stay in autosave until every history has been trashed.
                // The busy recheck above guarantees idle/closed chats, so the
                // cascade always owns their runtime until it settles.
                chat.chat_runtime.begin_project_closing();
                if let Some(session) = chat.session.take() {
                    sessions.push(session);
                }
            }
        }
        let targets = keys.clone();
        let cleanup_checks = self.pi_checks.clone();
        let deleting = cx.background_spawn(async move {
            drop(sessions);
            cleanup_checks.wait_for_cleanup(); // Reap idle writers before any history can move.
            let mut moved = Vec::new();
            // Validate the entire batch before its first destructive action.
            if targets
                .iter()
                .all(|(id, path)| validate_history(path, id).is_ok())
            {
                for key in targets {
                    if move_history_to_trash(&key.1, &key.0).is_err() {
                        break;
                    }
                    moved.push(key);
                }
            }
            moved
        });
        cx.spawn_in(window, async move |this, cx| {
            let moved = deleting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_project_trash(project, keys, moved, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_project_trash(
        &mut self,
        project: PathBuf,
        keys: Vec<HistoryKey>,
        moved: Vec<HistoryKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.project_deletion_pending() {
            return;
        }
        for rows in self
            .saved_sidebar
            .values_mut()
            .filter_map(|rows| rows.as_mut().ok())
        {
            rows.retain(|row| !moved.iter().any(|key| key.1 == row.path));
        }
        for chats in self.chats.values_mut() {
            chats.retain(|chat| {
                !chat
                    .history_key
                    .as_ref()
                    .is_some_and(|key| moved.contains(key))
            });
        }
        self.prune_deleted_chat_navigation();
        if moved.len() != keys.len() {
            self.restore_project_delete_flags(&project, &keys);
            self.project_delete_error(format!("{} saved session(s) moved to Trash; {} could not be deleted. The project and its drafts are retained. Check history permissions/identity and retry; completed deletions will not be repeated. Project files and working folders are unchanged.", moved.len(), keys.len() - moved.len()), cx);
            return;
        }
        for chat in self.chats.get_mut(&project).into_iter().flatten() {
            chat.chat_runtime.end_project_closing();
            chat.chat_runtime.begin_deleting(); // Now exclude drafts from durable snapshots.
        }
        let revision = self.cache_drafts();
        let drafts = self.draft_bytes.clone();
        let saving = cx.background_spawn(async move {
            persistence::write_drafts(&drafts, revision).await.is_ok()
        });
        cx.spawn_in(window, async move |this, cx| {
            let drafts_saved = saving.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.project_deletion_pending() { return; }
                if !drafts_saved {
                    this.restore_project_delete_flags(&project, &keys);
                    this.project_delete_error("Saved sessions were moved to Trash, but draft deletion could not be saved. The project and drafts remain available. Check app-state storage permissions and free space, then retry.".into(), cx);
                    return;
                }
                this.chats.remove(&project);
                this.saved_sidebar.remove(&project);
                this.prune_deleted_chat_navigation();
                // Capture the current project list only now, on the foreground,
                // after the draft barrier. All later snapshots retain this intent.
                this.pending_project_removals.insert(project.clone());
                this.save_project_removal(project, window, cx);
            });
        }).detach();
        cx.notify();
    }

    fn save_project_removal(
        &mut self,
        project: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = &mut self.delete_dialog {
            dialog.pending = true;
            dialog.error = None;
        }
        let Ok(revision) = self.save_project_metadata(cx) else {
            self.project_delete_error("All sessions were deleted, but removing the project from projects.json failed. The empty project is retained. Repair protected project storage and restart.".into(), cx);
            return;
        };
        let writer = self.project_writer.clone();
        cx.spawn_in(window, async move |this, cx| {
            let projects_saved = writer.flush(revision).await.is_ok();
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.project_deletion_pending() { return; }
                if !projects_saved && this.pending_project_removals.contains(&project) {
                    this.project_delete_error("All sessions were deleted, but removing the project from projects.json failed. The empty project is retained. Check app-state storage and retry.".into(), cx);
                    return;
                }
                if this.pending_project_removals.remove(&project) {
                    this.forget_project_entry(&project, cx);
                }
                this.delete_dialog = None;
                if this.selected_chat.is_some() { this.composer_focus.focus(window, cx); }
                else { this.workspace_focus.focus(window, cx); }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn restore_project_delete_flags(&mut self, project: &Path, keys: &[HistoryKey]) {
        for (owner, chats) in &mut self.chats {
            for chat in chats
                .iter_mut()
                .filter(|chat| affects(project, owner, chat, keys))
            {
                chat.chat_runtime.end_project_closing();
                chat.chat_runtime.end_deleting();
                if chat.history_key.is_some() {
                    // The idle writer was reaped for the failed attempt; the
                    // saved chat stays in the IDE but requires recovery.
                    chat.chat_runtime.mark_closed();
                    chat.delete_failed = true;
                    chat.session_notice = Some("An idle Pi writer was closed for the project deletion attempt. Retry deletion, or restart the IDE to reopen this saved session.".into());
                }
            }
        }
        self.cache_drafts();
    }

    fn prune_deleted_chat_navigation(&mut self) {
        self.last_selected_chat.retain(|project, id| {
            self.chats
                .get(project)
                .is_some_and(|chats| chats.iter().any(|chat| chat.id == *id))
        });
        if self.selected_chat.as_ref().is_some_and(|(project, id)| {
            !self
                .chats
                .get(project)
                .is_some_and(|chats| chats.iter().any(|chat| chat.id == *id))
        }) {
            self.selected_chat = None;
            self.reset_composer_selection();
        }
    }
}

fn affects(project: &Path, owner: &Path, chat: &Chat, keys: &[HistoryKey]) -> bool {
    owner == project
        || chat
            .history_key
            .as_ref()
            .is_some_and(|key| keys.contains(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state_writer;
    use crate::app::tests::support::DisposableFixture;
    use gpui::{TestAppContext, VisualTestContext};

    #[gpui::test]
    async fn spi060_cascade_draft_barrier_and_late_picker_results_share_latest_project_owner(
        cx: &mut TestAppContext,
    ) {
        let fixture = DisposableFixture::create();
        let state = fixture.root().join("state");
        let owner = fixture.project_dir().canonicalize().unwrap();
        let b = fixture.root().join("b");
        let c = fixture.root().join("c");
        std::fs::create_dir(&b).unwrap();
        std::fs::create_dir(&c).unwrap();
        let b = b.canonicalize().unwrap();
        let c = c.canonicalize().unwrap();
        let launch = PiLaunch::isolated(vec![
            (
                "PATH".into(),
                fixture.root().join("no-tools").into_os_string(),
            ),
            ("HOME".into(), fixture.root().join("home").into_os_string()),
            (
                "PI_CODING_AGENT_DIR".into(),
                fixture.root().join("agent").into_os_string(),
            ),
        ]);
        let window = cx
            .update(|cx| open_main_window_with_pi(&state, launch, cx))
            .await
            .unwrap();
        let mut vctx = VisualTestContext::from_window(*window, cx);
        window
            .update(cx, |root, _, cx| root.add_project(cx))
            .unwrap();
        cx.simulate_path_prompt_response(|_| Some(vec![owner.clone()]));
        cx.run_until_parked();
        window.update(cx, |root, _, cx| root.new_chat(cx)).unwrap();
        cx.run_until_parked();
        let (draft_writer, project_writer) = window
            .update(cx, |root, _, _| {
                (root.draft_bytes.writer.clone(), root.project_writer.clone())
            })
            .unwrap();
        let draft_release = state_writer::tests::gate(&draft_writer);
        window
            .update(cx, |root, window, cx| {
                root.show_project_delete(&owner, cx);
                root.delete_dialog.as_mut().unwrap().pending = true;
                // Supply only the external Pi listing result. The real cascade,
                // draft capture, both writers, UI completion and storage are used.
                root.begin_project_trash(owner.clone(), Ok(vec![]), window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let old_project_release = state_writer::tests::gate(&project_writer);
        window
            .update(cx, |root, _, cx| root.add_project(cx))
            .unwrap();
        cx.simulate_path_prompt_response(|_| Some(vec![b.clone()]));
        cx.run_until_parked();
        // Draft deletion has not acknowledged, so A is still in the latest
        // project intent. The pending ordinary [A,B] publish is now held.
        assert_eq!(
            crate::local_state::load_drafts(&state.join("drafts.json"))
                .unwrap()
                .len(),
            1
        );
        draft_release.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(
            crate::local_state::load_drafts(&state.join("drafts.json")).unwrap(),
            [] as [crate::local_state::StoredDraft; 0]
        );
        window
            .update(cx, |root, _, cx| root.add_project(cx))
            .unwrap();
        cx.simulate_path_prompt_response(|_| Some(vec![c.clone()]));
        cx.run_until_parked();
        let latest_release = state_writer::tests::gate(&project_writer);
        old_project_release.send(()).unwrap();
        cx.run_until_parked();
        let old = crate::local_state::load_projects(&state.join("projects.json"));
        assert_eq!(
            old.records
                .iter()
                .map(|p| p.path.as_str())
                .collect::<Vec<_>>(),
            vec![owner.to_str().unwrap(), b.to_str().unwrap()]
        );
        window
            .update(cx, |root, _, cx| {
                assert!(root.project_deletion_pending());
                root.request_quit(cx); // cannot exit between irreversible Trash/draft effects and metadata acknowledgment
                assert!(!root.pi_checks.is_closed());
                assert_eq!(root.projects.len(), 3);
            })
            .unwrap();
        latest_release.send(()).unwrap();
        cx.run_until_parked();
        window
            .update(cx, |root, _, _| {
                assert!(root.delete_dialog.is_none());
                assert_eq!(root.projects.len(), 2);
                assert_eq!(root.selected_project().unwrap().path, c);
                assert!(!root.chats.contains_key(&owner));
            })
            .unwrap();
        let saved = crate::local_state::load_projects(&state.join("projects.json"));
        assert_eq!(
            saved
                .records
                .iter()
                .map(|p| p.path.as_str())
                .collect::<Vec<_>>(),
            vec![b.to_str().unwrap(), c.to_str().unwrap()]
        );
        assert!(owner.join("MARKER.txt").is_file());
        vctx.simulate_accessibility_activation();
        cx.run_until_parked();
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}
