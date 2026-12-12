//! SPI-045/SPI-046: `/clone` confirms a full copy at the current position;
//! `/fork` opens a selector over the user turns Pi offers as fork
//! points. Confirming a selection forks through Pi's supported `fork`
//! operation, which creates a distinct Pi session in the same effective cwd
//! and leaves the source session file untouched; the IDE never edits session
//! history files to emulate a fork. Before a fork can start, the shared-folder
//! guard reserves the working folder, so an active run in the same folder
//! surfaces the existing concurrency warning instead of racing it. Canceling
//! never creates a session and never changes the source.
use super::*;
use crate::pi::{ForkFailure, ForkMessage};

/// The honest outcome notice when the user cancels at Pi's `session_before_fork`
/// prompt: no session change occurs and the source is left exactly as it was.
const FORK_CANCELED_NOTICE: &str = "You canceled the fork at Pi's confirmation. No new session was created; the source session is unchanged.";

pub(super) struct ForkDialog {
    project: PathBuf,
    id: u64,
    // Clone uses the same guarded identity transition, without fork points.
    clone: bool,
    // None: still loading. Some(Ok/Err): the fork points or their honest
    // failure. A failed read never costs the idle conversation.
    messages: Option<Result<Vec<ForkMessage>, ForkFailure>>,
    // The row the keyboard/cursor points at (fork only); never changes the session.
    cursor: usize,
    scroll: gpui::ScrollHandle,
    // True while a confirmation runs through Pi's supported operation; the
    // session is out of the chat until the answer returns.
    confirming: bool,
    // Some(cwd) while the shared-folder guard found an active run in the same
    // effective folder; the fork needs the user's explicit approval to proceed.
    warning: Option<PathBuf>,
    // An honest outcome notice shown under the selector (fork result).
    notice: Option<String>,
    focus: FocusHandle,
}

/// The background outcome of a confirmed fork: either the folder reservation
/// needs approval (a concurrent run is active), the reservation failed before
/// any fork attempt, or the fork RPC itself answered.
enum ForkGuard {
    NeedsApproval(PathBuf),
    GuardFailed(Readiness),
    Cancelled,
    Forked(Vec<(String, TranscriptEntry)>),
    Failed(ForkFailure),
}

impl RootView {
    pub(super) fn show_fork(&mut self, cx: &mut Context<Self>) {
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
        if chat.is_busy() || chat.session.is_none() || chat.connection_lost {
            return;
        }
        let Some(mut session) = chat.session.take() else {
            return;
        };
        // The read-only RPC keeps its idle conversation exclusive until the
        // background answer returns it; sending stays unavailable meanwhile.
        chat.session_operation_pending = true;
        chat.session_operation = "fork";
        self.fork_dialog = Some(ForkDialog {
            project: project.clone(),
            id,
            clone: false,
            messages: None,
            cursor: 0,
            scroll: gpui::ScrollHandle::new(),
            confirming: false,
            warning: None,
            notice: None,
            focus: cx.focus_handle(),
        });
        let fetch = cx.background_spawn(async move {
            let result = session.fork_messages();
            // A read failure never costs the conversation: return it either way.
            (Some(session), result)
        });
        cx.spawn(async move |this, cx| {
            let (session, result) = fetch.await;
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
                if let Some(dialog) = &mut this.fork_dialog
                    && dialog.project == project
                    && dialog.id == id
                {
                    dialog.messages = Some(result);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Clone has no history selection: confirm/cancel before any Pi mutation.
    pub(super) fn show_clone(&mut self, cx: &mut Context<Self>) {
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
        self.fork_dialog = Some(ForkDialog {
            project,
            id,
            clone: true,
            messages: Some(Ok(Vec::new())),
            cursor: 0,
            scroll: gpui::ScrollHandle::new(),
            confirming: false,
            warning: None,
            notice: None,
            focus: cx.focus_handle(),
        });
        cx.notify();
    }

    /// The selector can always be dismissed; a pending fork answer still
    /// returns its idle conversation to the chat.
    pub(super) fn close_fork(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fork_dialog.take().is_some() {
            if self.quit_dialog.is_none() {
                self.composer_focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    /// Dismiss the concurrency warning without forking. The selector stays
    /// open; nothing about the session changes.
    fn dismiss_fork_warning(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.fork_dialog {
            dialog.warning = None;
        }
        cx.notify();
    }

    /// Confirm the selected fork point through Pi's supported operation. The
    /// session stays exclusive to the flow until the answer returns; canceling
    /// before confirmation never creates a session. A reservation for the
    /// working folder precedes the fork so an active run in the same folder
    /// surfaces the concurrency warning instead of racing it.
    pub(super) fn confirm_fork(&mut self, approved: bool, cx: &mut Context<Self>) {
        let Some((project, id, entry_id, cloning)) = self.fork_dialog.as_ref().and_then(|dialog| {
            if dialog.confirming {
                return None;
            }
            // A pending warning must be resolved explicitly (Continue); Enter
            // never starts a concurrent fork implicitly.
            if !approved && dialog.warning.is_some() {
                return None;
            }
            let Some(Ok(messages)) = &dialog.messages else {
                return None;
            };
            let entry_id = if dialog.clone {
                String::new()
            } else {
                messages.get(dialog.cursor)?.entry_id.clone()
            };
            Some((dialog.project.clone(), dialog.id, entry_id, dialog.clone))
        }) else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(&project)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        // The effective cwd for the shared-folder guard, same source as Send.
        let Some(Ok(context)) = &chat.working_context else {
            return;
        };
        let cwd = context.path.clone();
        let Some(mut session) = chat.session.take() else {
            return;
        };
        chat.session_operation_pending = true;
        chat.session_operation = if cloning { "clone" } else { "fork" };
        chat.session_notice = None;
        if let Some(dialog) = &mut self.fork_dialog {
            dialog.confirming = true;
            dialog.warning = None;
            dialog.notice = None;
        }
        let checks = self.pi_checks.clone();
        let state = self.state_dir.clone();
        let owner = project.clone();
        let fork = cx.background_spawn(async move {
            // Reserve the folder before the fork; a concurrent run needs the
            // user's explicit approval, which Continue supplies.
            match checks.claim_run(&cwd, approved) {
                Ok(None) => (Some(session), ForkGuard::NeedsApproval(cwd)),
                Ok(Some(run)) => {
                    let result = if cloning {
                        session.clone_session()
                    } else {
                        session.fork(&entry_id)
                    };
                    let outcome = match result {
                        Ok(result) if result.cancelled => ForkGuard::Cancelled,
                        Ok(_) => match session.refresh_forked_identity().and_then(|history| {
                            session
                                .bind(&state, &owner)
                                .map_err(|_| ForkFailure::Unconfirmed)?;
                            Ok(history)
                        }) {
                            Ok(history) => ForkGuard::Forked(history),
                            Err(error) => ForkGuard::Failed(error),
                        },
                        Err(error) => ForkGuard::Failed(error),
                    };
                    drop(run);
                    // A partially completed fork must not leave a writable
                    // connection mislabeled as the old source session.
                    let usable = !matches!(outcome, ForkGuard::Failed(ForkFailure::Unconfirmed));
                    (usable.then_some(session), outcome)
                }
                Err(error) => (Some(session), ForkGuard::GuardFailed(error)),
            }
        });
        cx.spawn(async move |this, cx| {
            let (session, guard) = fork.await;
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
                // The chat owns the outcome even if Escape removed its selector
                // or Quit/Stay Open changes which modal is visible.
                chat.session_notice = match &guard {
                    ForkGuard::GuardFailed(error) => Some(error.message().to_owned()),
                    ForkGuard::Cancelled => Some(if cloning { "You canceled the clone at Pi's confirmation. No new session was created; the source session is unchanged.".to_owned() } else { FORK_CANCELED_NOTICE.to_owned() }),
                    ForkGuard::Failed(failure) => Some(if cloning { failure.message().replace("fork", "clone") } else { failure.message().to_owned() }),
                    ForkGuard::NeedsApproval(_) | ForkGuard::Forked(_) => None,
                };
                // A confirmed fork is a one-shot operation: the chat now holds
                // the distinct forked session, so the selector closes (the same
                // shape the resume chooser uses on success).
                let close = matches!(&guard, ForkGuard::Forked(_));
                if let ForkGuard::Forked(history) = &guard {
                    chat.history_key = chat.session.as_ref().and_then(|s| s.history_key.clone());
                    chat.title = chat.session.as_ref().and_then(|s| s.session_name.clone());
                    if let Some(session) = &chat.session {
                        let selections = session.selections().clone();
                        chat.next_model = selections.model.clone();
                        chat.next_thinking = selections.thinking.clone();
                        chat.record_selections(selections);
                    }
                    chat.messages = history
                        .iter()
                        .cloned()
                        .map(|(role, entry)| ChatMessage { role, entry })
                        .collect();
                    chat.tool_details.clear();
                    chat.files = files::Files::new();
                    chat.run_error = None;
                    chat.completed_pi = false;
                    chat.run_stopped = false;
                    chat.readiness = None;
                    chat.pi_selection_error = None;
                } else if matches!(&guard, ForkGuard::Failed(ForkFailure::Unconfirmed)) {
                    chat.history_key = None;
                    chat.connection_lost = true;
                    chat.completed_pi = false;
                    chat.run_stopped = false;
                }
                if let Some(dialog) = &mut this.fork_dialog
                    && dialog.project == project
                    && dialog.id == id
                {
                    dialog.confirming = false;
                    dialog.notice = chat.session_notice.clone();
                    if let ForkGuard::NeedsApproval(cwd) = guard {
                        dialog.warning = Some(cwd);
                    }
                }
                if close {
                    this.fork_dialog = None;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn move_fork_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.fork_dialog else {
            return;
        };
        let Some(Ok(messages)) = &dialog.messages else {
            return;
        };
        let count = messages.len();
        if count == 0 {
            return;
        }
        dialog.cursor = (dialog.cursor as isize)
            .saturating_add(delta)
            .clamp(0, count as isize - 1) as usize;
        dialog.scroll.scroll_to_item(dialog.cursor);
        cx.notify();
    }

    fn move_fork_cursor_to(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.fork_dialog {
            dialog.cursor = index;
            dialog.scroll.scroll_to_item(index);
            cx.notify();
        }
    }

    pub(super) fn render_fork(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dialog = self.fork_dialog.as_ref().unwrap();
        if !dialog.focus.contains_focused(window, cx) {
            dialog.focus.focus(window, cx);
        }
        let operation = if dialog.clone { "clone" } else { "fork" };
        let title = if dialog.clone {
            "Clone session"
        } else {
            "Fork session"
        };
        let body: gpui::AnyElement = match &dialog.messages {
            None => div()
                .id("fork-loading")
                .role(gpui::Role::Status)
                .child(text!(
                    "Loading the fork points from Pi… The selector is read-only until a selection is confirmed."
                ))
                .into_any_element(),
            Some(Err(_)) => div()
                .id("fork-failed")
                .role(gpui::Role::Status)
                .child(text!(ForkFailure::Unavailable.message()))
                .into_any_element(),
            Some(Ok(messages)) => {
                let mut list = div()
                    .id("fork-list")
                    .flex()
                    .flex_none()
                    .flex_col()
                    .max_h(px(200.))
                    .track_scroll(&dialog.scroll)
                    .gap_1()
                    .overflow_y_scroll();
                for (index, message) in messages.iter().enumerate() {
                    let selected = index == dialog.cursor;
                    let label = format!("Row {}: fork point. {}", index + 1, message.text);
                    let row_id = format!("fork-row-{index}");
                    let on_click = cx.listener(move |this, _, _, cx| {
                        this.move_fork_cursor_to(index, cx);
                    });
                    list = list.child(
                        div()
                            .id(row_id.clone())
                            .debug_selector(|| row_id.clone())
                            .role(gpui::Role::Button)
                            .aria_label(label)
                            .tab_index(0)
                            .tab_stop(true)
                            .flex_none()
                            .min_w_0()
                            .truncate()
                            .pr_2()
                            .py_1()
                            .bg(if selected {
                                rgb(0x33465e)
                            } else {
                                rgb(0x26272b)
                            })
                            .when(selected, |d| {
                                d.border_l_2().border_color(rgb(0x6c8cff))
                            })
                            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                            .child(text!(format!("Row {}: {}", index + 1, message.text)))
                            .cursor_pointer()
                            .on_click(on_click)
                            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                                match event.keystroke.key.as_str() {
                                    "enter" | "space" => {
                                        // A tabbable row activates its own fork point, not
                                        // the stale cursor from pointer/arrow selection.
                                        this.move_fork_cursor_to(index, cx);
                                        this.confirm_fork(false, cx);
                                        cx.stop_propagation();
                                    }
                                    "up" | "down" | "home" | "end" => {
                                        // Resume cursor navigation from the focused row.
                                        // The dialog handles the move and subsequent Enter.
                                        this.move_fork_cursor_to(index, cx);
                                        if let Some(dialog) = &this.fork_dialog {
                                            dialog.focus.focus(window, cx);
                                        }
                                    }
                                    _ => {}
                                }
                            })),
                    );
                }
                let footer = if dialog.clone && dialog.confirming {
                    "Cloning through Pi's supported operation… waiting for the answer; nothing is sent to the model."
                } else if dialog.clone {
                    "Clone the saved session at its current history position. The clone has a separate identity in this project and keeps this working folder. The source session and its history are never changed. Enter confirms, Escape cancels. No worktree is created."
                } else if dialog.confirming {
                    "Forking through Pi's supported operation… waiting for the answer; nothing is sent to the model."
                } else {
                    "Up/Down moves the selection, Enter forks before the selected turn, Escape cancels. Confirming creates a distinct Pi session in this working folder; the source session and its history are never changed."
                };
                div().flex().flex_none().flex_col().gap_2()
                    .when(!dialog.clone, |d| d.child(div().id("fork-coverage").role(gpui::Role::Status).child(text!(
                        format!(
                            "{} fork points · the source session is unchanged until you confirm",
                            messages.len()
                        )
                    ))))
                    .when(!dialog.clone, |d| d.child(list))
                    .when(dialog.clone && !dialog.confirming && dialog.warning.is_none(), |d| d.child(
                        div().id("confirm-clone").debug_selector(|| "confirm-clone".to_owned())
                            .role(gpui::Role::Button).aria_label("Clone session now")
                            .tab_index(0).tab_stop(true).cursor_pointer().px_3().py_1().bg(rgb(0x454851))
                            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                            .child(text!("Clone session now"))
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_fork(false, cx)))
                            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.confirm_fork(false, cx); cx.stop_propagation();
                                }
                            }))
                    ))
                    .when_some(dialog.warning.clone(), |d, cwd| d.child(
                        div().id("fork-shared-run-warning").role(gpui::Role::Alert)
                            .debug_selector(|| "fork-shared-run-warning".to_string())
                            .flex_none().w_full().flex().flex_col().gap_2().p_2()
                            .bg(rgb(0x383126)).text_sm().text_color(rgb(TEXT_PRIMARY))
                            .child(text!(format!("Another IDE run is active in this working folder: {}. Concurrent runs can change the same files. Continue with the {operation}, or Cancel without creating a session.", cwd.display())))
                            .child(div().flex().gap_3().children([(false, "Cancel"), (true, "Continue")].map(|(proceed, label)| {
                                div().id(if proceed { "fork-shared-run-continue" } else { "fork-shared-run-cancel" })
                                    .role(gpui::Role::Button).aria_label(label)
                                    .aria_description(if proceed { "Allow this operation to start concurrently in the same working folder" } else { "Do not start; keep the source session and dialog unchanged" })
                                    .tab_index(0).tab_stop(true).cursor_pointer().px_3().py_1().rounded_sm().bg(rgb(0x454851))
                                    .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                                    .child(text!(label))
                                    .debug_selector(move || if proceed { "fork-shared-run-continue".to_string() } else { "fork-shared-run-cancel".to_string() })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if proceed { this.confirm_fork(true, cx); } else { this.dismiss_fork_warning(cx); }
                                    }))
                                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                            if proceed { this.confirm_fork(true, cx); } else { this.dismiss_fork_warning(cx); }
                                            cx.stop_propagation();
                                        }
                                    }))
                            })))
                    ))
                    .child(div().id("fork-footer").role(gpui::Role::Status).child(text!(footer)))
                    .when_some(dialog.notice.clone(), |d, notice| {
                        d.child(div().id("fork-notice").role(gpui::Role::Status).child(text!(notice)))
                    })
                    .into_any_element()
            }
        };
        div().size_full().flex().flex_col().justify_center().gap_3().p_4()
            .bg(rgb(0x1e1f22)).text_color(rgb(TEXT_PRIMARY))
            .id("fork-dialog").role(gpui::Role::Dialog).aria_label(title)
            .aria_description("Confirming creates a distinct Pi session in the same working folder; the source session and its history are never changed.")
            .track_focus(&dialog.focus).tab_group()
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| this.close_fork(window, cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => { this.close_fork(window, cx); cx.stop_propagation(); }
                    "up" => { this.move_fork_cursor(-1, cx); cx.stop_propagation(); }
                    "down" => { this.move_fork_cursor(1, cx); cx.stop_propagation(); }
                    "home" => { this.move_fork_cursor_to(0, cx); cx.stop_propagation(); }
                    "end" => { this.move_fork_cursor(isize::MAX, cx); cx.stop_propagation(); }
                    "enter" | "space" => { this.confirm_fork(false, cx); cx.stop_propagation(); }
                    _ => {}
                }
            }))
            .child(text!(title))
            .child(body)
            .child(div().id("close-fork").role(gpui::Role::Button).aria_label(if dialog.clone { "Close clone session" } else { "Close fork session" })
                .tab_index(0).tab_stop(true).px_3().py_1().bg(rgb(0x454851))
                .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                .child(text!("Close")).debug_selector(|| "close-fork".to_owned())
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.close_fork(window, cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.close_fork(window, cx); cx.stop_propagation(); }
                }))).into_any_element()
    }
}
