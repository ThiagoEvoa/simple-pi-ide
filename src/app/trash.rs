//! SPI-034: explicit history-only deletion, after the owned writer is reaped.
use super::*;

pub(super) struct DeleteDialog {
    project: PathBuf,
    id: u64,
    name: String,
    key: (String, PathBuf),
    pending: bool,
    failed: bool,
    focus: FocusHandle,
}

impl RootView {
    pub(super) fn delete_control(&self, chat: &Chat, cx: &mut Context<Self>) -> gpui::AnyElement {
        let enabled = chat.history_key.is_some();
        div().id("delete-session").role(gpui::Role::Button).aria_label("Delete session")
            .aria_description("Move only this saved session to macOS Trash after confirmation; running sessions must be stopped first")
            .tab_index(0).tab_stop(enabled)
            // The bin icon carries the established accessible "Delete session"
            // name; GPUI tints it with this text color, dimming it while the
            // control is unavailable.
            .child(
                gpui::svg()
                    .data(TRASH_ICON_SVG)
                    .size(px(16.))
                    .text_color(rgb(if enabled { TEXT_SECONDARY } else { TEXT_DISABLED })),
            )
            .debug_selector(|| "delete-session".to_owned())
            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
            .when(enabled, |v| v.cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.show_delete(cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.show_delete(cx); cx.stop_propagation(); }
                }))).into_any_element()
    }

    fn show_delete(&mut self, cx: &mut Context<Self>) {
        let Some((project, id)) = self.selected_chat.clone() else {
            return;
        };
        let Some(chat) = self
            .chats
            .get(&project)
            .and_then(|chats| chats.iter().find(|c| c.id == id))
        else {
            return;
        };
        let Some(key) = chat.history_key.clone() else {
            return;
        };
        self.delete_dialog = Some(DeleteDialog {
            project,
            id,
            key,
            name: chat
                .title
                .clone()
                .unwrap_or_else(|| format!("Chat {}", id + 1)),
            pending: false,
            failed: false,
            focus: cx.focus_handle(),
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

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.delete_dialog else {
            return;
        };
        if dialog.pending {
            return;
        }
        let project = dialog.project.clone();
        let id = dialog.id;
        let key = dialog.key.clone();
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
        chat.deleting = true;
        let sessions: Vec<_> = self
            .chats
            .values_mut()
            .flatten()
            .filter(|c| c.history_key.as_ref() == Some(&key))
            .filter_map(|c| c.session.take())
            .collect();
        dialog.pending = true;
        dialog.failed = false;
        dialog.focus.focus(window, cx);
        let deleting = cx.background_spawn(async move {
            // Closing stdin and reaping the owned idle Pi child must precede
            // Trash: a surviving writer could otherwise recreate the history.
            drop(sessions);
            move_history_to_trash(&key.1, &key.0)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = deleting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(dialog) = &mut this.delete_dialog else {
                    return;
                };
                let key = dialog.key.clone();
                if result.is_ok() {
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
                        chat.deleting = false;
                        chat.connection_lost = true;
                        chat.delete_failed = true;
                    }
                    dialog.pending = false;
                    dialog.failed = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_delete(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dialog = self.delete_dialog.as_ref().unwrap();
        let busy = self
            .chats
            .values()
            .flatten()
            .any(|c| c.history_key.as_ref() == Some(&dialog.key) && c.is_busy());
        let can_delete = !dialog.pending && !busy;
        if !dialog.focus.contains_focused(window, cx) {
            dialog.focus.focus(window, cx);
        }
        div().size_full().flex().flex_col().gap_3().p_4()
            .bg(rgb(0x1e1f22)).text_color(rgb(TEXT_PRIMARY))
            .id("delete-dialog").role(gpui::Role::Dialog).aria_label("Delete Pi session?")
            .track_focus(&dialog.focus).tab_group()
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| this.cancel_delete(window, cx)))
            .child(div().id("delete-details").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_3()
            .child(text!("Delete Pi session?"))
            .child(text!(dialog.name.clone()))
            .child(text!("This session will disappear from both IDE and CLI history. Only its session history file moves to macOS Trash. This does not undo edits, delete project files, or clean up worktrees."))
            .child(text!(format!("History: {}", dialog.key.1.display())))
            .child(text!("Close this history in Pi CLI and any other IDE instance before confirming. Pi cannot detect external writers; the IDE never stops them."))
            .when(busy && !dialog.pending, |v| v.child(text!("Deletion blocked: this session is running or busy in the IDE. Cancel, Stop and wait for settlement before deleting.")))
            .when(dialog.pending, |v| v.child(text!("Moving session to macOS Trash… Wait for the result; cancellation is unavailable after confirmation.")))
            .when(dialog.failed, |v| v.child(div().id("delete-error").role(gpui::Role::Status).child(text!("Could not move the session to macOS Trash. The chat has not been removed from the IDE; no deletion success was reported. Check history/storage permissions and retry, or Cancel. Its idle IDE writer was closed for safety; restart the IDE to resume sending.")))))
            .child(div().flex_none().flex().gap_3()
                .child(div().id("confirm-delete").role(gpui::Role::Button).aria_label("Move session to Trash")
                    .tab_index(0).tab_stop(can_delete).px_3().py_1().bg(rgb(0x454851))
                    .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .child(text!("Move session to Trash")).debug_selector(|| "confirm-delete".to_owned())
                    .when(can_delete, |v| v.cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.confirm_delete(window, cx)))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.confirm_delete(window, cx); cx.stop_propagation(); }
                        }))))
                .child(div().id("cancel-delete").role(gpui::Role::Button).aria_label("Cancel deletion")
                    .tab_index(0).tab_stop(!dialog.pending).px_3().py_1().bg(rgb(0x454851))
                    .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .child(text!("Cancel deletion")).debug_selector(|| "cancel-delete".to_owned())
                    .when(!dialog.pending, |v| v.cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_delete(window, cx)))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.cancel_delete(window, cx); cx.stop_propagation(); }
                        }))))).into_any_element()
    }
}

fn move_history_to_trash(path: &Path, id: &str) -> Result<(), ()> {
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
    trash_file(path)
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
