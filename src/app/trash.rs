//! Confirmed local-draft removal and history-only Trash after writers are reaped.
use super::*;
mod project;

pub(super) struct DeleteDialog {
    project: PathBuf,
    id: u64,
    name: String,
    key: Option<(String, PathBuf)>,
    project_wide: bool,
    error: Option<String>,
    pending: bool,
    focus: FocusHandle,
    confirm_focus: FocusHandle,
    cancel_focus: FocusHandle,
    close_focus: FocusHandle,
}

impl RootView {
    pub(super) fn delete_control(&self, chat: &Chat, cx: &mut Context<Self>) -> gpui::AnyElement {
        div().id("delete-session").role(gpui::Role::Button).aria_label("Delete session")
            .aria_description(if chat.history_key.is_some() {
                "Move only this saved session to macOS Trash after confirmation; running sessions must be stopped first"
            } else {
                "Delete this local unsent draft after confirmation; project files and working folders are kept"
            })
            .tab_index(0).tab_stop(true)
            // Both saved sessions and local drafts use the same trash control.
            .child(
                gpui::svg()
                    .data(TRASH_ICON_SVG)
                    .size(px(16.))
                    .text_color(rgb(TEXT_SECONDARY)),
            )
            .debug_selector(|| "delete-session".to_owned())
            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
            .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.show_delete(cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.show_delete(cx); cx.stop_propagation(); }
                })).into_any_element()
    }

    fn show_delete(&mut self, cx: &mut Context<Self>) {
        let Some((project, id)) = self.selected_chat.clone() else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(&project)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        let key = chat.history_key.clone();
        if chat.is_busy() {
            chat.session_notice = Some("Deletion blocked: this session is running or busy in the IDE. Cancel, Stop and wait for settlement before deleting.".into());
        } else if chat
            .session_notice
            .as_ref()
            .is_some_and(|notice| notice.starts_with("Deletion blocked:"))
        {
            chat.session_notice = None;
        }
        self.delete_dialog = Some(DeleteDialog {
            project,
            id,
            key,
            project_wide: false,
            error: None,
            name: chat
                .title
                .clone()
                .unwrap_or_else(|| format!("Chat {}", id + 1)),
            pending: false,
            focus: cx.focus_handle(),
            confirm_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
        });
        cx.notify();
    }

    fn cancel_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.delete_dialog.as_ref().is_some_and(|d| !d.pending) {
            self.delete_dialog = None;
            self.composer_focus.focus(window, cx);
            cx.notify();
        }
    }

    fn deletion_busy(&self, dialog: &DeleteDialog) -> bool {
        if dialog.project_wide {
            return self.project_delete_busy(&dialog.project);
        }
        self.chats.iter().any(|(project, chats)| {
            chats.iter().any(|chat| {
                let matches = match &dialog.key {
                    Some(key) => chat.history_key.as_ref() == Some(key),
                    None => project == &dialog.project && chat.id == dialog.id,
                };
                matches && chat.is_busy()
            })
        })
    }

    fn can_confirm_delete(&self, dialog: &DeleteDialog) -> bool {
        !dialog.pending
            && (!dialog.project_wide || !self.project_restore_failed)
            && !self.deletion_busy(dialog)
            && (dialog.key.is_some() || !self.drafts_unavailable())
    }

    fn cycle_delete_focus(&self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.delete_dialog else {
            return;
        };
        let can_delete = self.can_confirm_delete(dialog);
        if dialog.pending {
            dialog.focus.focus(window, cx);
        } else {
            let mut controls = vec![&dialog.close_focus, &dialog.cancel_focus];
            if can_delete {
                controls.push(&dialog.confirm_focus);
            }
            let current = controls.iter().position(|focus| focus.is_focused(window));
            let next = match (current, backwards) {
                (Some(index), true) => (index + controls.len() - 1) % controls.len(),
                (Some(index), false) => (index + 1) % controls.len(),
                (None, true) => controls.len() - 1,
                (None, false) => 0,
            };
            controls[next].focus(window, cx);
        }
        cx.stop_propagation();
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.delete_dialog else {
            return;
        };
        if !self.can_confirm_delete(dialog) {
            return;
        }
        if dialog.project_wide {
            self.confirm_project_delete(window, cx);
            return;
        }
        let project = dialog.project.clone();
        let id = dialog.id;
        let Some(key) = dialog.key.clone() else {
            self.confirm_discard_draft(project, id, window, cx);
            return;
        };
        // Recheck at the action boundary, not just when rendering the button.
        // Include all aliases of the same history so no IDE writer can survive.
        if self
            .chats
            .values()
            .flatten()
            .any(|c| c.history_key.as_ref() == Some(&key) && c.is_busy())
        {
            return;
        }
        let Some(chat) = self
            .chats
            .get_mut(&project)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        if chat.history_key.as_ref() != Some(&key) {
            return;
        }
        // The busy recheck above guarantees an idle/closed chat; deletion now
        // owns the runtime until it settles or the chat is removed.
        if !chat.chat_runtime.begin_deleting() {
            return;
        }
        chat.session_notice = None;
        let sessions: Vec<_> = self
            .chats
            .values_mut()
            .flatten()
            .filter(|c| c.history_key.as_ref() == Some(&key))
            .filter_map(|c| c.session.take())
            .collect();
        let dialog = self.delete_dialog.as_mut().unwrap();
        dialog.pending = true;
        dialog.focus.focus(window, cx);
        let cleanup_checks = self.pi_checks.clone();
        let deleting = cx.background_spawn(async move {
            // Closing stdin and reaping the owned idle Pi child must precede
            // Trash: a surviving writer could otherwise recreate the history.
            drop(sessions);
            cleanup_checks.wait_for_cleanup();
            move_history_to_trash(&key.1, &key.0)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = deleting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(dialog) = &mut this.delete_dialog else {
                    return;
                };
                let Some(key) = dialog.key.clone() else { return; };
                if result.is_ok() {
                    for rows in this.saved_sidebar.values_mut().filter_map(|rows| rows.as_mut().ok()) {
                        rows.retain(|row| row.path != key.1);
                    }
                    for chats in this.chats.values_mut() {
                        chats.retain(|c| c.history_key.as_ref() != Some(&key));
                    }
                    this.last_selected_chat.retain(|project, id| {
                        this.chats
                            .get(project)
                            .is_some_and(|chats| chats.iter().any(|c| c.id == *id))
                    });
                    this.selected_chat = None;
                    this.delete_dialog = None;
                    if this.quit_dialog.is_none() {
                        this.composer_focus.focus(window, cx);
                    }
                } else {
                    for chat in this
                        .chats
                        .values_mut()
                        .flatten()
                        .filter(|c| c.history_key.as_ref() == Some(&key))
                    {
                        // The idle writer was reaped for the failed attempt;
                        // the chat stays in the IDE but requires recovery.
                        chat.chat_runtime.mark_closed();
                        chat.delete_failed = true;
                        chat.session_notice = Some("Could not move the session to macOS Trash. The chat has not been removed from the IDE; no deletion success was reported. Check history/storage permissions and retry, or cancel. Its idle Pi writer was closed for a failed Trash attempt; restart the IDE to resume sending.".into());
                    }
                    dialog.pending = false;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_discard_draft(
        &mut self,
        project: PathBuf,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drafts_unavailable() {
            return;
        }
        let Some(chat) = self
            .chats
            .get_mut(&project)
            .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
        else {
            return;
        };
        // Recheck the target: a chat that acquired Pi history must use Trash,
        // never the draft-only path. Busy chats cannot lose an active writer.
        if chat.history_key.is_some() || chat.is_busy() {
            return;
        }
        // Not busy per the recheck above; deletion owns the draft-removal slot.
        chat.chat_runtime.begin_deleting();
        chat.session_notice = None;
        let session = chat.session.take();
        // Exclude the pending deletion from all snapshots. Persist it before
        // reporting success; failed writes keep the draft available to retry.
        let revision = self.cache_drafts();
        let drafts = self.draft_bytes.clone();
        let dialog = self.delete_dialog.as_mut().unwrap();
        dialog.pending = true;
        dialog.focus.focus(window, cx);
        let cleanup_checks = self.pi_checks.clone();
        let saving = cx.background_spawn(async move {
            drop(session);
            cleanup_checks.wait_for_cleanup();
            persistence::write_drafts(&drafts, revision).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = saving.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(dialog) = &mut this.delete_dialog else { return; };
                if dialog.project != project || dialog.id != id || dialog.key.is_some() { return; }
                if result.is_ok() {
                    if let Some(chats) = this.chats.get_mut(&project) {
                        chats.retain(|chat| chat.id != id);
                    }
                    if this.last_selected_chat.get(&project) == Some(&id) {
                        this.last_selected_chat.remove(&project);
                    }
                    if this.selected_chat.as_ref() == Some(&(project.clone(), id)) {
                        this.selected_chat = None;
                        this.reset_composer_selection();
                    }
                    this.delete_dialog = None;
                    if this.quit_dialog.is_none() { this.workspace_focus.focus(window, cx); }
                } else {
                    if let Some(chat) = this.chats.get_mut(&project)
                        .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id)) {
                        chat.chat_runtime.end_deleting();
                        chat.session_notice = Some("Could not save draft deletion. The draft has not been removed. Check app-state storage permissions and free space, then retry or cancel.".into());
                    }
                    dialog.pending = false;
                    this.cache_drafts();
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    // GPUI element tree for the delete confirmation; splitting would fragment the tree. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_delete(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dialog = self.delete_dialog.as_ref().unwrap();
        let can_delete = self.can_confirm_delete(dialog);
        if !dialog.focus.contains_focused(window, cx) {
            dialog.focus.focus(window, cx);
        }
        let max_height = (window.viewport_size().height - px(48.)).min(px(440.));
        let title = if dialog.project_wide {
            "Delete project and all sessions?"
        } else {
            "Delete chat?"
        };
        let description = if dialog.project_wide {
            self.project_delete_description(dialog)
        } else if dialog.key.is_some() {
            format!(
                "This moves “{}” to Trash. Project files and worktrees are not deleted.",
                dialog.name
            )
        } else if self.deletion_busy(dialog) && !dialog.pending {
            "Deletion blocked: this chat is running or busy. Cancel, Stop and wait for settlement before deleting.".to_owned()
        } else if self.drafts_unavailable() {
            "Draft storage is unreadable. Repair drafts.json and restart before deleting this draft. Nothing has been removed.".to_owned()
        } else {
            let failure = self
                .chats
                .get(&dialog.project)
                .and_then(|chats| chats.iter().find(|chat| chat.id == dialog.id))
                .and_then(|chat| chat.session_notice.as_deref())
                .filter(|notice| notice.starts_with("Could not save draft deletion."));
            failure.map(str::to_owned).unwrap_or_else(|| format!(
                "This permanently deletes the unsent draft “{}”. Project files, working folders and saved Pi sessions are not deleted.", dialog.name
            ))
        };
        let popup = div()
            .w(px(550.))
            .max_w_full()
            .max_h(max_height)
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .rounded_lg()
            .shadow_xl()
            .bg(rgb(0x002b_2b2b))
            .text_color(rgb(0x00f5_f5f5))
            .debug_selector(|| "delete-popup".to_owned())
            .id("delete-dialog")
            .role(gpui::Role::Dialog)
            .aria_label(title)
            .track_focus(&dialog.focus)
            .tab_group()
            .on_action(cx.listener(|this, _: &FocusNext, window, cx| {
                this.cycle_delete_focus(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusPrevious, window, cx| {
                this.cycle_delete_focus(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| {
                this.cancel_delete(window, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(26.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(text!(title)),
                    )
                    .child(
                        div()
                            .id("close-delete")
                            .track_focus(&dialog.close_focus)
                            .role(gpui::Role::Button)
                            .aria_label("Close deletion popup")
                            .tab_index(0)
                            .tab_stop(!dialog.pending)
                            .size(px(24.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .text_color(rgb(0x00c8_c8c8))
                            .focus_visible(|s| s.border_2().border_color(rgb(0x000a_84ff)))
                            .child(
                                gpui::svg()
                                    .data(include_bytes!("../../assets/close.svg"))
                                    .size(px(16.)),
                            )
                            .debug_selector(|| "close-delete".to_owned())
                            .when(!dialog.pending, |v| {
                                v.cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_delete(window, cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, event: &gpui::KeyDownEvent, window, cx| {
                                            if matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) {
                                                this.cancel_delete(window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                            }),
                    ),
            )
            .child(
                div()
                    .id("delete-details")
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_size(px(18.))
                    .text_color(rgb(0x0096_9696))
                    .child(text!(description)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .gap_4()
                    .mt_1()
                    .child(
                        div()
                            .id("cancel-delete")
                            .track_focus(&dialog.cancel_focus)
                            .role(gpui::Role::Button)
                            .aria_label("Cancel")
                            .tab_index(0)
                            .tab_stop(!dialog.pending)
                            .w(px(104.))
                            .h(px(44.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(19.))
                            .rounded_2xl()
                            .border_1()
                            .border_color(rgb(0x0042_4242))
                            .bg(rgb(0x0030_3030))
                            .focus_visible(|s| s.border_2().border_color(rgb(0x000a_84ff)))
                            .child(text!("Cancel"))
                            .debug_selector(|| "cancel-delete".to_owned())
                            .when(!dialog.pending, |v| {
                                v.cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_delete(window, cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, event: &gpui::KeyDownEvent, window, cx| {
                                            if matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) {
                                                this.cancel_delete(window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                            }),
                    )
                    .child(
                        div()
                            .id("confirm-delete")
                            .track_focus(&dialog.confirm_focus)
                            .role(gpui::Role::Button)
                            .aria_label("Delete")
                            .tab_index(0)
                            .tab_stop(can_delete)
                            .w(px(104.))
                            .h(px(44.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(19.))
                            .rounded_2xl()
                            .border_1()
                            .border_color(rgb(0x0058_3330))
                            .bg(rgb(0x0050_302e))
                            .text_color(rgb(if can_delete {
                                0x00ff_453a
                            } else {
                                TEXT_DISABLED
                            }))
                            .focus_visible(|s| s.border_2().border_color(rgb(0x000a_84ff)))
                            .child(text!("Delete"))
                            .debug_selector(|| "confirm-delete".to_owned())
                            .when(can_delete, |v| {
                                v.cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_delete(window, cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, event: &gpui::KeyDownEvent, window, cx| {
                                            if matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) {
                                                this.confirm_delete(window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                            }),
                    ),
            );
        // Deferred painting keeps the modal above the chat and any file pane.
        // Occlude the full backdrop, including scroll, rather than replacing
        // the workspace or letting pointer events reach controls behind it.
        gpui::deferred(
            div()
                .absolute()
                .inset_0()
                .p_6()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgba(0x0000_0080))
                .occlude()
                .child(popup),
        )
        .into_any_element()
    }
}

fn move_history_to_trash(path: &Path, id: &str) -> Result<(), ()> {
    validate_history(path, id)?;
    trash_file(path)
}

fn validate_history(path: &Path, id: &str) -> Result<(), ()> {
    use std::io::BufRead;
    // Fail closed on missing/replaced histories, directories and symlinks.
    // Parent stores may be symlinked: history_key is already canonicalized.
    if !path.is_absolute()
        || !std::fs::symlink_metadata(path)
            .map_err(|_| ())?
            .file_type()
            .is_file()
    {
        return Err(());
    }
    let file = std::fs::File::open(path).map_err(|_| ())?;
    let mut line = String::new();
    use std::io::Read;
    std::io::BufReader::new(file)
        .take(64 * 1024)
        .read_line(&mut line)
        .map_err(|_| ())?;
    let header: serde_json::Value = serde_json::from_str(&line).map_err(|_| ())?;
    if header["type"] != "session" || header["id"].as_str() != Some(id) {
        return Err(());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn trash_file(path: &Path) -> Result<(), ()> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    objc2::rc::autoreleasepool(|_| {
        let name = NSString::from_str(path.to_str().ok_or(())?);
        let url = NSURL::fileURLWithPath_isDirectory(&name, false);
        // Foundation performs volume-aware Trash placement and collision
        // handling. Never use removeItem/unlink or a home/.Trash rename fallback.
        NSFileManager::new()
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|_| ())
    })
}

#[cfg(not(target_os = "macos"))]
fn trash_file(_: &Path) -> Result<(), ()> {
    Err(())
}
