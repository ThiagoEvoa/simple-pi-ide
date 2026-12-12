//! SPI-047: graphical optional instructions and an exclusive, guarded Pi RPC.
use super::rename::NameInput;
use super::*;

pub(super) struct CompactDialog {
    project: PathBuf,
    id: u64,
    input: gpui::Entity<NameInput>,
    pending: bool,
    finished: bool,
    warning: bool,
    notice: Option<String>,
    focus: FocusHandle,
}

enum Outcome {
    Approval,
    Finished(Result<(String, u64), (bool, &'static str)>),
}

impl RootView {
    pub(super) fn show_compact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        if chat.is_busy() || chat.session.is_none() || chat.connection_lost {
            return;
        }
        let input = cx
            .new(|cx| NameInput::with_label(String::new(), "Optional compaction instructions", cx));
        input.read(cx).focus.clone().focus(window, cx);
        self.compact_dialog = Some(CompactDialog {
            project,
            id,
            input,
            pending: false,
            finished: false,
            warning: false,
            notice: None,
            focus: cx.focus_handle(),
        });
        cx.notify();
    }

    fn close_compact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.compact_dialog.as_ref().is_some_and(|d| !d.pending) {
            self.compact_dialog = None;
            self.composer_focus.focus(window, cx);
            cx.notify();
        }
    }

    fn confirm_compact(&mut self, approved: bool, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.compact_dialog else {
            return;
        };
        if dialog.pending
            || dialog.finished
            || (dialog.warning && !approved)
            || dialog.input.read(cx).marked.is_some()
        {
            return;
        }
        let project = dialog.project.clone();
        let id = dialog.id;
        let instructions = dialog.input.read(cx).text.clone();
        let Some(chat) = self
            .chats
            .get_mut(&project)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        if chat.is_busy() || chat.connection_lost {
            return;
        }
        let Some(Ok(context)) = &chat.working_context else {
            return;
        };
        let cwd = context.path.clone();
        let Some(mut session) = chat.session.take() else {
            return;
        };
        chat.session_operation_pending = true;
        chat.session_operation = "compact";
        chat.session_notice = None;
        dialog.pending = true;
        dialog.warning = false;
        dialog.notice = None;
        dialog.input.update(cx, |input, cx| {
            input.enabled = false;
            cx.notify();
        });
        let checks = self.pi_checks.clone();
        let task = cx.background_spawn(async move {
            let (outcome, reservation) = match checks.claim_run(&cwd, approved) {
                Ok(None) => (Outcome::Approval, None),
                Ok(Some(reservation)) => (
                    Outcome::Finished(session.compact(&instructions)),
                    Some(reservation),
                ),
                Err(_) => (
                    Outcome::Finished(Err((
                        false,
                        "Pi could not compact: the working-folder run guard is unavailable.",
                    ))),
                    None,
                ),
            };
            let uncertain = matches!(&outcome, Outcome::Finished(Err((true, _))));
            // Reap uncertain processes off the UI thread, never reuse that stream.
            let session = if uncertain {
                drop(session);
                None
            } else {
                Some(session)
            };
            // Keep the shared-folder reservation until an uncertain child has
            // been reaped too; a deadline does not roll back Pi's mutation.
            drop(reservation);
            (session, outcome)
        });
        cx.spawn(async move |this, cx| {
            let (session, outcome) = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(chat) = this
                    .chats
                    .get_mut(&project)
                    .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
                else {
                    return;
                };
                chat.session_operation_pending = false;
                chat.session = session;
                let approval = matches!(&outcome, Outcome::Approval);
                chat.session_notice = match outcome {
                    Outcome::Approval => None,
                    Outcome::Finished(Ok((summary, tokens))) => Some(format!(
                        "Pi completed compaction. Tokens before: {tokens}. Pi summary:\n{summary}"
                    )),
                    Outcome::Finished(Err((uncertain, notice))) => {
                        if uncertain {
                            chat.connection_lost = true;
                        }
                        Some(notice.to_owned())
                    }
                };
                if let Some(dialog) = &mut this.compact_dialog
                    && dialog.project == project
                    && dialog.id == id
                {
                    dialog.pending = false;
                    dialog.finished = !approval;
                    dialog.warning = approval;
                    dialog.notice = chat.session_notice.clone();
                    dialog.input.update(cx, |input, cx| {
                        input.enabled = approval;
                        cx.notify();
                    });
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_compact(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dialog = self.compact_dialog.as_ref().unwrap();
        if !dialog.focus.contains_focused(window, cx) {
            if dialog.pending || dialog.finished || dialog.warning {
                dialog.focus.focus(window, cx);
            } else {
                dialog.input.read(cx).focus.clone().focus(window, cx);
            }
        }
        let can_confirm = !dialog.pending && !dialog.finished && !dialog.warning;
        div().id("compact-dialog").role(gpui::Role::Dialog).aria_label("Compact Pi session")
            .size_full().flex().flex_col().justify_center().gap_3().p_4().bg(rgb(0x1e1f22)).text_color(rgb(TEXT_PRIMARY))
            .track_focus(&dialog.focus).tab_group()
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| this.close_compact(window, cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => { this.close_compact(window, cx); cx.stop_propagation(); }
                    "enter" => { this.confirm_compact(false, cx); cx.stop_propagation(); }
                    _ => {}
                }
            }))
            .child(text!("Compact Pi session"))
            .child(text!("Optional instructions for Pi's summary (up to 4096 UTF-8 bytes). Leave blank for Pi's default. Nothing is compacted before confirmation. Saved history stays Pi-owned."))
            .child(dialog.input.clone())
            .when(dialog.pending, |d| d.child(div().id("compact-progress").role(gpui::Role::Status).child(text!("Compacting through Pi… waiting for the actual result. This can take several minutes; cancellation is unavailable once confirmed."))))
            .when_some(dialog.notice.clone(), |d, notice| d.child(div().id("compact-result").role(gpui::Role::Status).max_h(px(240.)).overflow_y_scroll().child(text!(notice))))
            .when(dialog.warning, |d| d.child(div().id("compact-shared-warning").role(gpui::Role::Alert).child(text!("Another IDE run is active in this working folder. Concurrent runs can change the same files. Continue explicitly, or Close without compacting."))
                .child(div().id("compact-continue").debug_selector(|| "compact-continue".to_owned()).role(gpui::Role::Button).aria_label("Continue compaction")
                    .tab_index(0).tab_stop(true).cursor_pointer().child(text!("Continue compaction"))
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_compact(true, cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.confirm_compact(true, cx); cx.stop_propagation(); }
                    })))))
            .child(div().flex().gap_3()
                .when(can_confirm, |d| d.child(div().id("confirm-compact").debug_selector(|| "confirm-compact".to_owned()).role(gpui::Role::Button).aria_label("Compact session now")
                    .tab_index(0).tab_stop(true).cursor_pointer().px_3().py_1().bg(rgb(0x454851)).focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .child(text!("Compact session now"))
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_compact(false, cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.confirm_compact(false, cx); cx.stop_propagation(); }
                    }))))
                .when(!dialog.pending, |d| d.child(div().id("close-compact").debug_selector(|| "close-compact".to_owned()).role(gpui::Role::Button).aria_label("Close compaction")
                    .tab_index(0).tab_stop(true).cursor_pointer().px_3().py_1().bg(rgb(0x454851)).focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .child(text!("Close compaction"))
                    .on_click(cx.listener(|this, _, window, cx| this.close_compact(window, cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.close_compact(window, cx); cx.stop_propagation(); }
                    })))))
            .into_any_element()
    }
}
