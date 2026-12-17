//! Composer-only built-in selector. Never forwards command text to Pi.
//! Reuses the existing New Chat, Resume, rename, session-information and
//! next-prompt settings controls.
use super::*;

const COMMANDS: [(&str, &str); 12] = [
    ("/model", "Model picker"),
    ("/thinking", "Thinking picker"),
    ("/new", "New Chat"),
    ("/resume", "Resume session"),
    ("/name", "Rename session"),
    ("/session", "Session information"),
    ("/tree", "History tree"),
    ("/fork", "Fork session"),
    ("/clone", "Clone session"),
    ("/compact", "Compact session"),
    ("/copy", "Copy response"),
    ("/quit", "Quit"),
];

#[derive(Default)]
pub(super) struct Chooser {
    dismissed: bool,
    cursor: usize,
    scroll: gpui::ScrollHandle,
    notice: Option<String>,
    pub(super) picker_draft: Option<String>,
}

pub(super) fn is_command_draft(message: &str) -> bool {
    message.starts_with('/')
}

impl Chooser {
    pub(super) fn open(&self, message: &str) -> bool {
        is_command_draft(message) && !self.dismissed
    }

    fn matches(message: &str) -> Vec<usize> {
        COMMANDS
            .iter()
            .enumerate()
            .filter_map(|(index, (command, _))| command.starts_with(message).then_some(index))
            .collect()
    }
}

impl RootView {
    pub(super) fn slash_edited(&mut self) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
        {
            chat.slash.dismissed = false;
            chat.slash.picker_draft = None;
            chat.slash.cursor = 0;
            chat.slash.notice = None;
            chat.slash.scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
    }

    // GPUI scroll offsets are f32 pixels; extremely large choice indices may lose precision.
    #[allow(clippy::cast_precision_loss)]
    pub(super) fn slash_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(path)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
        else {
            return;
        };
        if !is_command_draft(&chat.message) {
            return;
        }
        let matches = Chooser::matches(&chat.message);
        match key {
            "escape" => chat.slash.dismissed = true,
            "open" => chat.slash.dismissed = false,
            "up" | "down" | "home" | "end" => {
                chat.slash.dismissed = false;
                if !matches.is_empty() {
                    chat.slash.cursor = match key {
                        "home" => 0,
                        "end" => matches.len() - 1,
                        "up" => (chat.slash.cursor + matches.len() - 1) % matches.len(),
                        _ => (chat.slash.cursor + 1) % matches.len(),
                    };
                    chat.slash
                        .scroll
                        .set_offset(gpui::point(px(0.), -px(chat.slash.cursor as f32 * 28.)));
                }
            }
            "enter"
                if !chat.is_busy()
                    && !chat.slash.dismissed
                    && self.composer_marked_range.is_none() =>
            {
                if let Some(&index) = matches.get(chat.slash.cursor) {
                    self.activate_slash(index, window, cx);
                    return;
                }
            }
            _ => {}
        }
        cx.notify();
    }

    // Slash activation revalidates chat/context/run state before acting, kept whole. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    fn activate_slash(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, id)) = self.selected_chat.clone() else {
            return;
        };
        if !self.selected_context().is_some_and(Project::is_available) {
            return;
        }
        let Some(chat) = self
            .chats
            .get_mut(&path)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        // Revalidate at activation: rendering and input delivery can straddle a run change.
        if chat.is_busy()
            || !chat.slash.open(&chat.message)
            || self.composer_marked_range.is_some()
            || !Chooser::matches(&chat.message).contains(&index)
        {
            return;
        }
        let Some(&(command, _)) = COMMANDS.get(index) else {
            return;
        };
        if matches!(command, "/model" | "/thinking") {
            // Reuse the graphical controls, including current-value cursor and
            // scroll initialization. Opening is not a settings confirmation.
            if command == "/model" {
                chat.model_picker_expanded = false;
                self.toggle_model_picker(cx);
            } else {
                chat.thinking_picker_expanded = false;
                self.toggle_thinking_picker(window, cx);
            }
            let Some(chat) = self
                .chats
                .get_mut(&path)
                .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
            else {
                return;
            };
            chat.slash.picker_draft = Some(chat.message.clone());
            chat.slash.dismissed = true;
            chat.slash.notice = None;
            if command == "/model" {
                chat.model_focus.focus(window, cx);
            } else {
                chat.thinking_focus.focus(window, cx);
            }
            cx.notify();
            return;
        }
        if command == "/resume" {
            // Same draft consumption as /new: the project-scoped chooser owns
            // the flow, and activating, selecting or canceling never sends the
            // command text. Shares the keyboard session-discovery operation.
            chat.message.clear();
            chat.slash = Chooser::default();
            self.cache_drafts();
            window.dispatch_action(Box::new(BrowseSavedSessions), cx);
            return;
        }
        if command == "/name" || command == "/session" {
            let available = command == "/session" || (!chat.messages.is_empty());
            let session_ready = chat.session.is_some() && !chat.chat_runtime.is_closed();
            if session_ready && available {
                // Same draft consumption as /resume: the graphical session
                // control owns the flow, and activating never sends the
                // command text.
                chat.message.clear();
                chat.slash = Chooser::default();
                self.cache_drafts();
                if command == "/name" {
                    // Exactly the sidebar Rename chat operation, with its own
                    // availability rules; nothing is renamed before confirmation.
                    self.show_rename(window, cx);
                } else {
                    // Exactly the read-only statistics view; it never changes
                    // the session or its history.
                    self.show_session_info(cx);
                }
            } else {
                // The unavailable explanation follows the existing unwired-command
                // pattern: the command draft and chooser stay visible with the
                // notice, and a command draft can never be sent.
                chat.slash.notice = Some(match (session_ready, available) {
                    (false, _) => format!(
                        "{command} is unavailable: this chat has no open Pi session to act on. Open or resume a saved session first. Nothing was sent."
                    ),
                    (true, false) => format!(
                        "{command} is unavailable: rename needs at least one settled message in the open session. Nothing was sent."
                    ),
                    _ => unreachable!("guarded above"),
                });
                cx.notify();
            }
            return;
        }
        if command == "/tree" {
            let session_ready = chat.session.is_some() && !chat.chat_runtime.is_closed();
            if session_ready {
                // Same draft consumption as /resume: the graphical history-tree
                // selector owns the flow, and activating never sends the
                // command text. Confirming uses Pi's supported navigation
                // operation; canceling never changes the history position.
                chat.message.clear();
                chat.slash = Chooser::default();
                self.cache_drafts();
                self.show_tree(cx);
            } else {
                // The unavailable explanation follows the existing
                // unwired-command pattern: the command draft and chooser stay
                // visible with the notice, and a command draft can never be
                // sent.
                chat.slash.notice = Some(format!(
                    "{command} is unavailable: this chat has no open Pi session to act on. Open or resume a saved session first. Nothing was sent."
                ));
                cx.notify();
            }
            return;
        }
        if command == "/copy" {
            self.copy_response(cx);
            self.reset_composer_selection();
            window.notify_text_input_changed(&self.composer_focus);
            return;
        }
        if command == "/compact" {
            if chat.session.is_some() && !chat.chat_runtime.is_closed() {
                chat.message.clear();
                chat.slash = Chooser::default();
                self.cache_drafts();
                self.show_compact(window, cx);
            } else {
                chat.slash.notice = Some("/compact is unavailable: this chat has no open Pi session to act on. Open or resume a saved session first. Nothing was sent.".to_owned());
                cx.notify();
            }
            return;
        }
        if command == "/quit" {
            // Same draft consumption as /resume: the application quit action
            // owns the flow, and activating never sends the command text.
            chat.message.clear();
            chat.slash = Chooser::default();
            self.cache_drafts();
            // Exactly the same quit action as the application menu, including
            // its active-run safeguards; an idle-only quit is the menu path too.
            self.request_quit(cx);
            return;
        }
        if command == "/fork" || command == "/clone" {
            let session_ready = chat.session.is_some() && !chat.chat_runtime.is_closed();
            let populated = command != "/clone" || !chat.messages.is_empty();
            if session_ready && populated {
                // Same draft consumption as /resume: the graphical copy
                // dialog owns the flow, and activating never sends the
                // command text. Confirming uses Pi's supported fork/clone operation;
                // canceling never creates a session or changes the source.
                chat.message.clear();
                chat.slash = Chooser::default();
                self.cache_drafts();
                if command == "/clone" {
                    self.show_clone(cx);
                } else {
                    self.show_fork(cx);
                }
            } else {
                // The unavailable explanation follows the existing
                // unwired-command pattern: the command draft and chooser stay
                // visible with the notice, and a command draft can never be
                // sent.
                chat.slash.notice = Some(if session_ready {
                    "Clone is unavailable: this session has no populated history to clone. Open or resume a populated saved session first. Nothing was sent.".to_owned()
                } else {
                    format!(
                        "{command} is unavailable: this chat has no open Pi session to act on. Open or resume a saved session first. Nothing was sent."
                    )
                });
                cx.notify();
            }
            return;
        }
        if command != "/new" {
            chat.slash.notice = Some(format!(
                "{command} is not wired yet. Use an existing graphical control where available; nothing was sent."
            ));
            cx.notify();
            return;
        }
        chat.message.clear();
        chat.slash = Chooser::default();
        self.cache_drafts();
        // Exactly the same operation as the sidebar New Chat control, not a second implementation.
        self.new_chat(cx);
        window.focus(&self.composer_focus, cx);
        window.notify_text_input_changed(&self.composer_focus);
    }

    /// Only picker confirmation consumes its unchanged originating command.
    /// Cancel/browse never changes settings or the draft (including its caret).
    pub(super) fn finish_settings_picker(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(path)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
        else {
            return;
        };
        chat.model_picker_expanded = false;
        chat.thinking_picker_expanded = false;
        if let Some(draft) = chat.slash.picker_draft.take()
            && confirmed
            && chat.message == draft
        {
            chat.message.clear();
            chat.slash = Chooser::default();
            self.cache_drafts();
            self.reset_composer_selection();
            window.notify_text_input_changed(&self.composer_focus);
        }
        window.focus(&self.composer_focus, cx);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn render_slash(chat: &Chat, cx: &Context<Self>) -> impl IntoElement {
        let open = chat.slash.open(&chat.message);
        let matches = Chooser::matches(&chat.message);
        div().flex_none().w_full().text_sm().text_color(rgb(TEXT_PRIMARY))
            .when(is_command_draft(&chat.message), |view| view
                .child(div().id("slash-help").role(gpui::Role::Status).child(text!(if chat.is_busy() {
                    "Commands paused while Pi is busy. Draft and Enter cannot send, steer or queue."
                } else {
                    "Slash commands: ↑/↓ browse, Enter activates, Esc dismisses, Ctrl-Space reopens. Command drafts are never sent to Pi."
                })))
                .when_some(chat.slash.notice.as_ref(), |view, notice| view.child(div().id("slash-notice").role(gpui::Role::Status).child(text!(notice.clone())))))
            .when(open, |view| view.child(
                div().id("slash-chooser").role(gpui::Role::Group).aria_label("Built-in commands")
                    .aria_description("Exactly twelve built-ins. Keyboard focus stays in the message composer. Command drafts are never sent to Pi.")
                    .debug_selector(|| "slash-chooser".to_owned())
                    .track_scroll(&chat.slash.scroll).max_h(px(112.)).overflow_y_scroll()
                    .flex().flex_col().bg(rgb(0x0024_252a)).border_1().border_color(rgb(0x0044_464d))
                    .when(matches.is_empty(), |view| view.child(text!("No matching built-in. Unsupported commands are not executed or sent.")))
                    .children(matches.into_iter().enumerate().map(|(cursor, index)| {
                        let (command, description) = COMMANDS[index];
                        let label = format!("{command} · {description}{}", if cursor == chat.slash.cursor { " · selected" } else { "" });
                        div().id(format!("slash-option-{index}")).role(gpui::Role::Button)
                            .aria_label(label.clone())
                            .debug_selector(move || format!("slash-option-{index}"))
                            .h(px(28.)).flex_none().cursor_pointer().px_2()
                            .when(cursor == chat.slash.cursor, |view| view.bg(rgb(0x0036_5782)))
                            .child(text!(label))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate_slash(index, window, cx);
                                cx.stop_propagation();
                            }))
                    }))
            ))
    }
}
