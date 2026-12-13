//! SPI-034: explicit history-only deletion, after the owned writer is reaped.
use super::*;

pub(super) struct DeleteDialog {
    project: PathBuf,
    id: u64,
    name: String,
    key: (String, PathBuf),
    pending: bool,
    focus: FocusHandle,
    confirm_focus: FocusHandle,
    cancel_focus: FocusHandle,
    close_focus: FocusHandle,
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
            .get_mut(&project)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        let Some(key) = chat.history_key.clone() else {
            return;
        };
        if chat.is_busy() {
            chat.session_notice = Some("Deletion blocked: this session is running or busy in the IDE. Cancel, Stop and wait for settlement before deleting.".into());
        } else if chat.session_notice.as_ref().is_some_and(|notice| notice.starts_with("Deletion blocked:")) {
            chat.session_notice = None;
        }
        self.delete_dialog = Some(DeleteDialog {
            project,
            id,
            key,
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

    fn cycle_delete_focus(&self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.delete_dialog else { return; };
        let busy = self.chats.values().flatten()
            .any(|c| c.history_key.as_ref() == Some(&dialog.key) && c.is_busy());
        if dialog.pending {
            dialog.focus.focus(window, cx);
        } else {
            let mut controls = vec![&dialog.close_focus, &dialog.cancel_focus];
            if !busy { controls.push(&dialog.confirm_focus); }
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
        chat.session_notice = None;
        let sessions: Vec<_> = self
            .chats
            .values_mut()
            .flatten()
            .filter(|c| c.history_key.as_ref() == Some(&key))
            .filter_map(|c| c.session.take())
            .collect();
        dialog.pending = true;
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
                        chat.deleting = false;
                        chat.connection_lost = true;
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
        let max_height = (window.viewport_size().height - px(48.)).min(px(440.));
        let description = format!("This moves “{}” to Trash. Project files and worktrees are not deleted.", dialog.name);
        let popup = div().w(px(550.)).max_w_full().max_h(max_height)
            .flex().flex_col().gap_3().p_6().rounded_lg().shadow_xl()
            .bg(rgb(0x2b2b2b)).text_color(rgb(0xf5f5f5))
            .debug_selector(|| "delete-popup".to_owned())
            .id("delete-dialog").role(gpui::Role::Dialog).aria_label("Delete chat?")
            .track_focus(&dialog.focus).tab_group()
            .on_action(cx.listener(|this, _: &FocusNext, window, cx| this.cycle_delete_focus(false, window, cx)))
            .on_action(cx.listener(|this, _: &FocusPrevious, window, cx| this.cycle_delete_focus(true, window, cx)))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| {
                this.cancel_delete(window, cx);
                cx.stop_propagation();
            }))
            .child(div().flex_none().flex().items_start().justify_between().gap_3()
                .child(div().text_size(px(26.)).font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(text!("Delete chat?")))
                .child(div().id("close-delete").track_focus(&dialog.close_focus)
                    .role(gpui::Role::Button).aria_label("Close deletion popup")
                    .tab_index(0).tab_stop(!dialog.pending).size(px(24.)).flex_none()
                    .flex().items_center().justify_center().rounded_sm()
                    .text_color(rgb(0xc8c8c8))
                    .focus_visible(|s| s.border_2().border_color(rgb(0x0a84ff)))
                    .child(gpui::svg().data(include_bytes!("../../assets/close.svg")).size(px(16.)))
                    .debug_selector(|| "close-delete".to_owned())
                    .when(!dialog.pending, |v| v.cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_delete(window, cx)))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.cancel_delete(window, cx); cx.stop_propagation(); }
                        })))))
            .child(div().id("delete-details").min_h_0().overflow_y_scroll()
                .text_size(px(18.)).text_color(rgb(0x969696))
                .child(text!(description)))
            .child(div().flex_none().flex().justify_end().gap_4().mt_1()
                .child(div().id("cancel-delete").track_focus(&dialog.cancel_focus).role(gpui::Role::Button).aria_label("Cancel")
                    .tab_index(0).tab_stop(!dialog.pending).w(px(104.)).h(px(44.))
                    .flex().items_center().justify_center().text_size(px(19.))
                    .rounded_2xl().border_1().border_color(rgb(0x424242)).bg(rgb(0x303030))
                    .focus_visible(|s| s.border_2().border_color(rgb(0x0a84ff)))
                    .child(text!("Cancel")).debug_selector(|| "cancel-delete".to_owned())
                    .when(!dialog.pending, |v| v.cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_delete(window, cx)))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.cancel_delete(window, cx); cx.stop_propagation(); }
                        }))))
                .child(div().id("confirm-delete").track_focus(&dialog.confirm_focus).role(gpui::Role::Button).aria_label("Delete")
                    .tab_index(0).tab_stop(can_delete).w(px(104.)).h(px(44.))
                    .flex().items_center().justify_center().text_size(px(19.))
                    .rounded_2xl().border_1().border_color(rgb(0x583330)).bg(rgb(0x50302e))
                    .text_color(rgb(if can_delete { 0xff453a } else { TEXT_DISABLED }))
                    .focus_visible(|s| s.border_2().border_color(rgb(0x0a84ff)))
                    .child(text!("Delete")).debug_selector(|| "confirm-delete".to_owned())
                    .when(can_delete, |v| v.cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.confirm_delete(window, cx)))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.confirm_delete(window, cx); cx.stop_propagation(); }
                        })))));
        // Deferred painting keeps the modal above the chat and any file pane.
        // Occlude the full backdrop, including scroll, rather than replacing
        // the workspace or letting pointer events reach controls behind it.
        gpui::deferred(div().absolute().inset_0().p_6().flex()
            .items_center().justify_center().bg(gpui::rgba(0x00000080))
            .occlude().child(popup)).into_any_element()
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
