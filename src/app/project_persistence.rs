//! Project snapshots share the bounded revision mailbox used for drafts, but
//! have their own file/owner. No cross-process locking or merge is implied.
use super::*;
use crate::local_state::StoredProject;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ProjectSaveStatus {
    Unchanged,
    Pending,
    Saved,
    Failed,
}

pub(super) fn snapshot(projects: &[Project], removals: &HashSet<PathBuf>) -> Vec<StoredProject> {
    projects
        .iter()
        .filter(|p| !removals.contains(&p.path))
        .map(|p| StoredProject {
            path: p.path.to_string_lossy().into_owned(),
            name: p.name.to_string(),
        })
        .collect()
}

impl RootView {
    /// Capture only on mutation/Retry, never during render. A failed addition
    /// stays usable in memory but is explicitly not promised across restart.
    /// Returns the submitted revision, not a durable acknowledgment: the
    /// observer (or a durability-sensitive caller) must await its flush.
    pub(super) fn save_project_metadata(&mut self, cx: &mut Context<Self>) -> Result<u64, ()> {
        if self.reject_project_change_during_shutdown("save request", cx) {
            return Err(());
        }
        self.project_save_generation += 1;
        let generation = self.project_save_generation;
        if self.project_restore_failed {
            self.project_save_status = ProjectSaveStatus::Failed;
            cx.notify();
            return Err(());
        }
        let revision = self
            .project_writer
            .submit(snapshot(&self.projects, &self.pending_project_removals));
        self.project_save_status = ProjectSaveStatus::Pending;
        let writer = self.project_writer.clone();
        cx.spawn(async move |this, cx| {
            let result = writer.flush(revision).await;
            let _ = this.update(cx, |this, cx| {
                // A late observation may not clear a newer failure/pending save,
                // mutate navigation, or remove a re-added project by old index.
                if this.project_save_generation != generation {
                    return;
                }
                this.project_save_status = if result.is_ok() {
                    ProjectSaveStatus::Saved
                } else {
                    ProjectSaveStatus::Failed
                };
                if result.is_ok() {
                    this.finish_saved_project_removals(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Ok(revision)
    }

    pub(super) fn render_project_save_status(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let status = match self.project_save_status {
            ProjectSaveStatus::Unchanged => return div().into_any_element(),
            ProjectSaveStatus::Pending => "Saving project changes… Not yet confirmed saved.",
            ProjectSaveStatus::Saved => "Project changes saved.",
            ProjectSaveStatus::Failed => {
                "Project changes not saved. Changes may not survive restart. Check app-state storage permissions and free space, then Retry. If storage was unreadable on launch, repair the original and restart."
            }
        };
        div()
            .id("project-save-status")
            .role(gpui::Role::Status)
            .text_sm()
            .text_color(rgb(TEXT_SECONDARY))
            .child(text!(status))
            .when(
                self.project_save_status == ProjectSaveStatus::Failed,
                |view| {
                    view.child(
                        div()
                            .id("retry-project-save")
                            .debug_selector(|| "retry-project-save".into())
                            .role(gpui::Role::Button)
                            .aria_label("Retry saving project changes")
                            .tab_index(0)
                            .tab_stop(true)
                            .cursor_pointer()
                            .child(text!("Retry"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.save_project_metadata(cx);
                            }))
                            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    let _ = this.save_project_metadata(cx);
                                    cx.stop_propagation();
                                }
                            })),
                    )
                },
            )
            .into_any_element()
    }
}
