//! SPI-033: rename the idle Pi-owned session; never rename history ourselves.
//! The edit lives inline in the chat header: Enter saves, Escape cancels, and
//! losing focus or the selected chat without confirming discards the draft.
//! A pending save always runs to settlement and updates the owner only on a
//! confirmed success.
use super::chat_runtime::{OperationKind, OperationToken};
use super::*;
use crate::pi::{RenameFailure, valid_session_name};

pub(super) struct RenameEdit {
    pub(super) project: PathBuf,
    pub(super) id: u64,
    pub(super) input: gpui::Entity<NameInput>,
    // UI pending state only; the runtime owns exclusivity.
    pub(super) token: Option<OperationToken>,
    pub(super) pending: bool,
    pub(super) error: Option<&'static str>,
}

impl RootView {
    pub(super) fn rename_control(chat: &Chat, cx: &Context<Self>) -> gpui::AnyElement {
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

    /// Start the inline header edit for the selected chat, or cancel a live
    /// draft when its own pencil is clicked again. A pending save owns the
    /// screen edge and cannot be toggled away.
    pub(super) fn show_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((project, id)) = self.selected_chat.clone() else {
            return;
        };
        if let Some(edit) = &self.rename_edit
            && edit.project == project
            && edit.id == id
        {
            if !edit.pending {
                self.cancel_rename(window, cx);
            }
            return;
        }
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
        let input = cx.new(|cx| NameInput::new_inline(name, cx));
        input.read(cx).focus.clone().focus(window, cx);
        self.rename_edit = Some(RenameEdit {
            project,
            id,
            input,
            token: None,
            pending: false,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename_edit.as_ref().is_some_and(|edit| !edit.pending) {
            self.rename_edit = None;
            self.composer_focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn confirm_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.rename_edit else {
            return;
        };
        if edit.pending || edit.input.read(cx).marked.is_some() {
            return;
        }
        let Some(name) = valid_session_name(&edit.input.read(cx).text).map(str::to_owned) else {
            let Some(edit) = &mut self.rename_edit else {
                return;
            };
            edit.error = Some(
                "Enter a non-empty, single-line name (up to 1024 UTF-8 bytes). No control characters.",
            );
            edit.input.read(cx).focus.clone().focus(window, cx);
            cx.notify();
            return;
        };
        let project = edit.project.clone();
        let id = edit.id;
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
        // Drop the validation error before the exclusive save begins.
        if let Some(edit) = &mut self.rename_edit {
            edit.token = Some(token);
            edit.pending = true;
            edit.error = None;
            edit.input.update(cx, |input, cx| {
                input.enabled = false;
                cx.notify();
            });
        }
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
                // Update the owner even after selection changes, but never
                // close a replacement edit or steal another chat's focus.
                let same_edit = this.rename_edit.as_ref().is_some_and(|edit| edit.token == Some(token));
                let selected = this.selected_chat.as_ref() == Some(&(project.clone(), id));
                match result {
                    Ok(name) => {
                        chat.title = Some(name);
                        if same_edit {
                            this.rename_edit = None;
                            if selected && this.quit_dialog.is_none() { this.composer_focus.focus(window, cx); }
                        }
                    }
                    Err(failure) => {
                        let message = match failure {
                            RenameFailure::Rejected => "Pi could not save the name. The previous name is retained. Fix session storage and try again, or press Escape to cancel.",
                            RenameFailure::Unconfirmed => "Could not confirm the rename. The displayed name was not changed; Pi may have saved it. Press Escape to cancel, close the IDE and reopen the saved session to verify before retrying.",
                        };
                        if let Some(edit) = &mut this.rename_edit
                            && edit.token == Some(token)
                        {
                            edit.pending = false;
                            edit.error = Some(message);
                            edit.input.update(cx, |input, cx| { input.enabled = true; cx.notify(); });
                            if selected && this.quit_dialog.is_none() { edit.input.read(cx).focus.clone().focus(window, cx); }
                        } else {
                            // The inline draft was discarded (navigation away
                            // from the chat, or the quit flow owns the screen).
                            // Surface the outcome on the affected chat instead
                            // of dropping it silently.
                            chat.session_notice = Some(message.to_owned());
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
    // Inline header edits use a compact presentation; dialogs keep the
    // larger default styling.
    inline: bool,
    layout: Option<(Bounds<gpui::Pixels>, gpui::Font, gpui::Pixels, gpui::Pixels)>,
}

impl NameInput {
    fn new(text: String, cx: &Context<Self>) -> Self {
        Self::with_label(text, "Session name", cx)
    }
    /// Compact inline-edit presentation for the chat header rename field.
    fn new_inline(text: String, cx: &Context<Self>) -> Self {
        let mut input = Self::new(text, cx);
        input.inline = true;
        input
    }
    pub(super) fn with_label(text: String, label: &'static str, cx: &Context<Self>) -> Self {
        Self {
            label,
            head: text.len(),
            anchor: 0,
            text,
            marked: None,
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            enabled: true,
            inline: false,
            layout: None,
        }
    }
    fn selection(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    fn change(&self, window: &Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn move_cursor(&mut self, right: bool, extend: bool, window: &Window, cx: &mut Context<Self>) {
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
        let range = range.map_or_else(
            || self.marked.clone().unwrap_or_else(|| self.selection()),
            |r| {
                byte_offset_for_utf16(&self.text, r.start)..byte_offset_for_utf16(&self.text, r.end)
            },
        );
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let focused = self.focus.is_focused(window);
        div()
            .id("rename-name")
            .role(gpui::Role::TextInput)
            .aria_label(self.label)
            .debug_selector(|| "rename-name".to_owned())
            .relative()
            .w_full()
            .when(self.inline, |style| {
                style.min_h(px(30.)).max_h(px(96.)).px_2().py_1()
            })
            .when(!self.inline, |style| {
                style.min_h(px(44.)).max_h(px(120.)).p_3()
            })
            .overflow_y_scroll()
            .flex_none()
            .bg(rgb(0x0024_252a))
            .border_1()
            .border_color(rgb(if self.inline && focused {
                ACCENT_BLUE
            } else {
                0x0044_464d
            }))
            // Inline edits have no ancestor text color to inherit (the old
            // modal dialog set one on its container), so the field paints its
            // own text in the same color as the static chat title; a pending
            // save dims it instead. Dialog-mode inputs keep inheriting their
            // dialog container's color.
            .when(self.inline, |style| {
                style.text_color(rgb(if self.enabled {
                    TEXT_PRIMARY
                } else {
                    TEXT_DISABLED
                }))
            })
            .track_focus(&self.focus)
            .key_context("RenameInput")
            .cursor(gpui::CursorStyle::IBeam)
            .on_action(
                cx.listener(|this, _: &Backspace, window, cx| this.delete(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &Delete, window, cx| this.delete(true, window, cx)))
            .on_action(cx.listener(|this, _: &Left, window, cx| {
                this.move_cursor(false, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Right, window, cx| {
                this.move_cursor(true, false, window, cx);
            }))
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
                    move |bounds, (), window, cx| {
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
