//! SPI-033: rename the idle Pi-owned session; never rename history ourselves.
use super::chat_runtime::{OperationKind, OperationToken};
use super::*;
use crate::pi::{RenameFailure, valid_session_name};

pub(super) struct RenameDialog {
    project: PathBuf,
    id: u64,
    input: gpui::Entity<NameInput>,
    // UI pending/focus state only; the runtime owns exclusivity.
    token: Option<OperationToken>,
    pending: bool,
    error: Option<&'static str>,
    focus: FocusHandle,
}

impl RootView {
    pub(super) fn rename_control(&self, chat: &Chat, cx: &mut Context<Self>) -> gpui::AnyElement {
        let enabled = !chat.is_busy()
            && chat.session.is_some()
            && !chat.chat_runtime.is_closed()
            && !chat.messages.is_empty();
        div().id("rename-chat").role(gpui::Role::Button).aria_label("Rename chat")
            .aria_description(if enabled { "Rename this saved Pi session" } else {
                "Unavailable: open a saved session with its working folder, and wait for Pi to settle before renaming"
            })
            .tab_index(0).tab_stop(enabled)
            // The pencil icon carries the established accessible "Rename chat"
            // name; GPUI tints it with this text color, dimming it while the
            // control is unavailable.
            .child(
                gpui::svg()
                    .data(PENCIL_ICON_SVG)
                    .size(px(16.))
                    .text_color(rgb(if enabled { TEXT_SECONDARY } else { TEXT_DISABLED })),
            )
            .debug_selector(|| "rename-chat".to_owned())
            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
            .when(enabled, |button| button.cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.show_rename(window, cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.show_rename(window, cx);
                        cx.stop_propagation();
                    }
                }))).into_any_element()
    }

    pub(super) fn show_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        if chat.is_busy()
            || chat.session.is_none()
            || chat.chat_runtime.is_closed()
            || chat.messages.is_empty()
        {
            return;
        }
        let name = chat
            .title
            .clone()
            .unwrap_or_else(|| format!("Chat {}", id + 1));
        let input = cx.new(|cx| NameInput::new(name, cx));
        input.read(cx).focus.clone().focus(window, cx);
        self.rename_dialog = Some(RenameDialog {
            project,
            id,
            input,
            token: None,
            pending: false,
            error: None,
            focus: cx.focus_handle(),
        });
        cx.notify();
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .rename_dialog
            .as_ref()
            .is_some_and(|dialog| !dialog.pending)
        {
            self.rename_dialog = None;
            self.composer_focus.focus(window, cx);
            cx.notify();
        }
    }

    fn confirm_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.rename_dialog else {
            return;
        };
        if dialog.pending || dialog.input.read(cx).marked.is_some() {
            return;
        }
        let Some(name) = valid_session_name(&dialog.input.read(cx).text).map(str::to_owned) else {
            dialog.error = Some(
                "Enter a non-empty, single-line name (up to 1024 UTF-8 bytes). No control characters.",
            );
            dialog.input.read(cx).focus.clone().focus(window, cx);
            cx.notify();
            return;
        };
        let project = dialog.project.clone();
        let id = dialog.id;
        let Some(chat) = self
            .chats
            .get_mut(&project)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        if chat.is_busy() {
            return;
        }
        let Some((token, mut session)) =
            chat.chat_runtime
                .begin(&mut chat.session, id, OperationKind::Rename)
        else {
            return;
        };
        dialog.token = Some(token);
        dialog.pending = true;
        dialog.error = None;
        dialog.focus.focus(window, cx);
        dialog.input.update(cx, |input, cx| {
            input.enabled = false;
            cx.notify();
        });
        let rename = cx.background_spawn(async move {
            let result = session.rename(&name);
            // Reaping can wait for Pi's EOF shutdown. Keep it off the UI
            // thread, and keep the save busy until cleanup is complete.
            let session = if matches!(result, Err(RenameFailure::Unconfirmed)) {
                session.close();
                None
            } else {
                Some(session)
            };
            (session, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (mut session, result) = rename.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(chat) = this.chats.get_mut(&project).and_then(|chats| chats.iter_mut().find(|c| c.id == id)) else { return; };
                if !chat.chat_runtime.settle(&mut chat.session, token, &mut session) { return; }
                // An uncertain write is never silently retried on this stream.
                if matches!(result, Err(RenameFailure::Unconfirmed)) {
                    chat.rename_unconfirmed = true;
                }
                // Update the owner even after selection changes, but never close
                // or populate a replacement dialog or steal another chat's focus.
                let same_dialog = this.rename_dialog.as_ref().is_some_and(|dialog| dialog.token == Some(token));
                let selected = this.selected_chat.as_ref() == Some(&(project.clone(), id));
                match result {
                    Ok(name) => {
                        chat.title = Some(name);
                        if same_dialog {
                            this.rename_dialog = None;
                            if selected && this.quit_dialog.is_none() { this.composer_focus.focus(window, cx); }
                        }
                    }
                    Err(failure) => {
                        if let Some(dialog) = &mut this.rename_dialog
                            && dialog.token == Some(token) {
                            dialog.pending = false;
                            dialog.error = Some(match failure {
                                RenameFailure::Rejected => "Pi could not save the name. The previous name is retained. Fix session storage and try again, or Cancel.",
                                RenameFailure::Unconfirmed => "Could not confirm the rename. The displayed name was not changed; Pi may have saved it. Cancel, close the IDE and reopen the saved session to verify before retrying.",
                            });
                            dialog.input.update(cx, |input, cx| { input.enabled = true; cx.notify(); });
                            if selected && this.quit_dialog.is_none() { dialog.input.read(cx).focus.clone().focus(window, cx); }
                        }
                    }
                }
                this.cache_drafts();
                cx.notify();
            });
            // Removed chats/rejected completions must not reap Pi on the UI thread.
            cx.background_executor().spawn(async move { drop(session) }).await;
        }).detach();
        cx.notify();
    }

    pub(super) fn render_rename(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dialog = self.rename_dialog.as_ref().unwrap();
        let pending = dialog.pending;
        let can_save = !pending
            && self
                .chats
                .get(&dialog.project)
                .and_then(|chats| chats.iter().find(|chat| chat.id == dialog.id))
                .is_some_and(|chat| chat.session.is_some());
        if !dialog.focus.contains_focused(window, cx) {
            if pending {
                dialog.focus.focus(window, cx);
            } else {
                dialog.input.read(cx).focus.clone().focus(window, cx);
            }
        }
        div().size_full().flex().flex_col().justify_center().gap_3().p_4()
            .bg(rgb(0x001e_1f22)).text_color(rgb(TEXT_PRIMARY))
            .id("rename-dialog").role(gpui::Role::Dialog).aria_label("Rename Pi session")
            .track_focus(&dialog.focus).tab_group()
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| this.cancel_rename(window, cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" { this.confirm_rename(window, cx); cx.stop_propagation(); }
            }))
            .child(text!("Rename Pi session"))
            .child(text!("The sidebar changes only after Pi confirms the saved name. Your message draft is not changed."))
            .child(dialog.input.clone())
            .when_some(dialog.error, |view, error| view.child(div().id("rename-error").role(gpui::Role::Status).child(text!(error))))
            .when(pending, |view| view.child(div().id("rename-saving").role(gpui::Role::Status).child(text!("Saving name… Wait for Pi to confirm; cancellation is unavailable once saving begins."))))
            .child(div().flex().gap_3()
                .child(div().id("confirm-rename").role(gpui::Role::Button).aria_label("Save name")
                    .tab_index(0).tab_stop(can_save).px_3().py_1().bg(rgb(0x0045_4851))
                    .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .child(text!("Save name")).debug_selector(|| "confirm-rename".to_owned())
                    .when(can_save, |button| button.cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.confirm_rename(window, cx)))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.confirm_rename(window, cx); cx.stop_propagation(); }
                        }))))
                .child(div().id("cancel-rename").role(gpui::Role::Button).aria_label("Cancel rename")
                    .tab_index(0).tab_stop(!pending).px_3().py_1().bg(rgb(0x0045_4851))
                    .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .child(text!("Cancel rename")).debug_selector(|| "cancel-rename".to_owned())
                    .when(!pending, |button| button.cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_rename(window, cx)))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.cancel_rename(window, cx); cx.stop_propagation(); }
                        }))))).into_any_element()
    }
}

/// Separate native text-input entity: a rename draft can never replace the
/// chat composer or its IME/selection state. The same UTF-16/grapheme rules apply.
pub(super) struct NameInput {
    pub(super) text: String,
    label: &'static str,
    anchor: usize,
    head: usize,
    pub(super) marked: Option<std::ops::Range<usize>>,
    pub(super) focus: FocusHandle,
    pub(super) enabled: bool,
    layout: Option<(Bounds<gpui::Pixels>, gpui::Font, gpui::Pixels, gpui::Pixels)>,
}

impl NameInput {
    fn new(text: String, cx: &mut Context<Self>) -> Self {
        Self::with_label(text, "Session name", cx)
    }
    pub(super) fn with_label(text: String, label: &'static str, cx: &mut Context<Self>) -> Self {
        Self {
            label,
            head: text.len(),
            anchor: 0,
            text,
            marked: None,
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            enabled: true,
            layout: None,
        }
    }
    fn selection(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    fn change(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn move_cursor(
        &mut self,
        right: bool,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.enabled {
            return;
        }
        let range = self.selection();
        self.head = if !extend && !range.is_empty() {
            if right { range.end } else { range.start }
        } else if right {
            self.text
                .grapheme_indices(true)
                .find_map(|(i, _)| (i > self.head).then_some(i))
                .unwrap_or(self.text.len())
        } else {
            self.text
                .grapheme_indices(true)
                .rev()
                .find_map(|(i, _)| (i < self.head).then_some(i))
                .unwrap_or(0)
        };
        if !extend {
            self.anchor = self.head;
        }
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn delete(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection().is_empty() {
            self.move_cursor(right, true, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }
    fn replace(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
    ) -> Option<std::ops::Range<usize>> {
        if !self.enabled {
            return None;
        }
        let range = range
            .map(|r| {
                byte_offset_for_utf16(&self.text, r.start)..byte_offset_for_utf16(&self.text, r.end)
            })
            .unwrap_or_else(|| self.marked.clone().unwrap_or_else(|| self.selection()));
        if range.start > range.end || self.text.get(range.clone()).is_none() {
            return None;
        }
        // Bound in-progress input too, not only the eventual RPC payload.
        if self.text.len() - range.len() + text.len() > 4096 {
            return None;
        }
        self.text.replace_range(range.clone(), text);
        Some(range.start..range.start + text.len())
    }
}

impl Render for NameInput {
    // GPUI element tree for the name input; splitting would fragment the tree. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selection = self.selection();
        let text = gpui::StyledText::new(self.text.clone()).with_highlights(
            (!selection.is_empty()).then_some((
                selection.clone(),
                gpui::HighlightStyle {
                    background_color: Some(rgb(0x0036_5782).into()),
                    ..Default::default()
                },
            )),
        );
        let text_layout = text.layout().clone();
        let head = self.head;
        let focus = self.focus.clone();
        let view = cx.entity();
        let layout_view = view.clone();
        div()
            .id("rename-name")
            .role(gpui::Role::TextInput)
            .aria_label(self.label)
            .debug_selector(|| "rename-name".to_owned())
            .relative()
            .w_full()
            .min_h(px(44.))
            .max_h(px(120.))
            .overflow_y_scroll()
            .flex_none()
            .p_3()
            .bg(rgb(0x0024_252a))
            .border_1()
            .border_color(rgb(0x0044_464d))
            .track_focus(&self.focus)
            .key_context("RenameInput")
            .cursor(gpui::CursorStyle::IBeam)
            .on_action(
                cx.listener(|this, _: &Backspace, window, cx| this.delete(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &Delete, window, cx| this.delete(true, window, cx)))
            .on_action(
                cx.listener(|this, _: &Left, window, cx| {
                    this.move_cursor(false, false, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &Right, window, cx| {
                    this.move_cursor(true, false, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &SelectLeft, window, cx| {
                this.move_cursor(false, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectRight, window, cx| {
                this.move_cursor(true, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                this.anchor = 0;
                this.head = this.text.len();
                window.notify_text_selection_changed(&this.focus);
                cx.notify();
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    if let Some(index) = composer_index_for_point(
                        &this.text,
                        this.layout.as_ref(),
                        event.position,
                        window,
                    ) {
                        this.head = byte_offset_for_utf16(&this.text, index);
                        if !event.modifiers.shift {
                            this.anchor = this.head;
                        }
                        window.notify_text_selection_changed(&this.focus);
                        cx.notify();
                    }
                }),
            )
            .child(gpui::InteractiveText::new("rename-text", text))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let style = window.text_style();
                        layout_view.update(cx, |this, _| {
                            this.layout = Some((
                                bounds,
                                style.font(),
                                style.font_size.to_pixels(window.rem_size()),
                                style.line_height_in_pixels(window.rem_size()),
                            ));
                        });
                    },
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                        if focus.is_focused(window)
                            && selection.is_empty()
                            && let Some(position) = text_layout.position_for_index(head)
                        {
                            window.paint_quad(gpui::fill(
                                Bounds::new(position, size(px(1.), window.line_height())),
                                rgb(TEXT_PRIMARY),
                            ));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}

impl EntityInputHandler for NameInput {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        actual: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = byte_offset_for_utf16(&self.text, range.start)
            ..byte_offset_for_utf16(&self.text, range.end);
        *actual = Some(
            utf16_offset_for_byte(&self.text, range.start)
                ..utf16_offset_for_byte(&self.text, range.end),
        );
        self.text.get(range).map(str::to_owned)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let range = self.selection();
        Some(UTF16Selection {
            range: utf16_offset_for_byte(&self.text, range.start)
                ..utf16_offset_for_byte(&self.text, range.end),
            reversed: self.head < self.anchor,
        })
    }
    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        self.marked.as_ref().map(|r| {
            utf16_offset_for_byte(&self.text, r.start)..utf16_offset_for_byte(&self.text, r.end)
        })
    }
    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        self.change(window, cx);
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(range) = self.replace(range, text) {
            self.head = range.end;
            self.anchor = self.head;
            self.marked = None;
            self.change(window, cx);
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        selected: Option<std::ops::Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(range) = self.replace(range, text) {
            self.marked = (!range.is_empty()).then_some(range.clone());
            let selection = selected
                .map(|r| {
                    range.start + byte_offset_for_utf16(text, r.start)
                        ..range.start + byte_offset_for_utf16(text, r.end)
                })
                .unwrap_or(range.end..range.end);
            self.anchor = selection.start;
            self.head = selection.end;
            self.change(window, cx);
        }
    }
    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: Bounds<gpui::Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<gpui::Pixels>> {
        self.layout.as_ref().map(|layout| layout.0)
    }
    fn character_index_for_point(
        &mut self,
        point: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        composer_index_for_point(&self.text, self.layout.as_ref(), point, window)
    }
    fn set_selected_text_range(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.anchor = byte_offset_for_utf16(&self.text, range.start);
        self.head = byte_offset_for_utf16(&self.text, range.end);
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.encode_utf16().count())
    }
}
