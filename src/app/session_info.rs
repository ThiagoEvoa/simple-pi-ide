//! SPI-043: `/session` opens a read-only view mapped to the verified
//! `get_session_stats` command result. The view never changes the session or
//! its history; fields the verified result does not report stay honestly
//! labeled instead of being inferred.
//! SPI-053: Routed through the chat-runtime seam for atomic connection ownership.
use super::chat_runtime::OperationKind;
use super::*;
use crate::pi::{SessionInfo, SessionInfoFailure};

pub(super) struct SessionInfoDialog {
    project: PathBuf,
    id: u64,
    // The IDE's session title sits beside the statistics. It comes from the
    // IDE's saved session record (a Pi-confirmed rename or the saved history),
    // never from the statistics RPC, and the view labels it as such.
    name: Option<String>,
    // None: still loading. Some(Ok/Err): the verified answer or its honest
    // failure. A failed read never costs the idle conversation.
    info: Option<Result<SessionInfo, SessionInfoFailure>>,
    focus: FocusHandle,
}

impl RootView {
    pub(super) fn show_session_info(&mut self, cx: &mut Context<Self>) {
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
        let name = chat.title.clone();
        // SPI-053: Atomically acquire the connection and mark busy via the runtime.
        // The token identifies the owning chat and generation, not whichever chat
        // is currently selected. This ensures settlement applies to the correct chat.
        let Some((token, mut session)) =
            chat.chat_runtime
                .begin(&mut chat.session, id, OperationKind::Statistics)
        else {
            return;
        };
        // The read-only RPC keeps its idle conversation exclusive until the
        // background answer returns it; sending stays unavailable meanwhile.
        // The runtime owns the connection lifecycle until settlement.
        // Retain the runtime's typed identity for quit notices after settlement.
        chat.session_operation = token.kind.label();
        self.session_info_dialog = Some(SessionInfoDialog {
            project: project.clone(),
            id,
            name,
            info: None,
            focus: cx.focus_handle(),
        });
        let fetch = cx.background_spawn(async move {
            let result = session.session_info();
            // A read failure never costs the conversation: return it either way.
            (Some(session), result)
        });
        cx.spawn(async move |this, cx| {
            let (mut session, result) = fetch.await;
            let _ = this.update(cx, |this, cx| {
                let Some(chat) = this
                    .chats
                    .get_mut(&project)
                    .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
                else {
                    return;
                };
                // SPI-053: Settle the operation with the captured token.
                // The runtime rejects stale/duplicate tokens safely.
                // Statistics always succeeds in returning the connection (even on failure),
                // so the returned connection restores Idle state.
                let accepted = chat
                    .chat_runtime
                    .settle(&mut chat.session, token, &mut session);
                if !accepted {
                    // Token was stale; operation was already settled or chat changed.
                    // Do not touch a newer connection or activity.
                    return;
                }
                if let Some(dialog) = &mut this.session_info_dialog
                    && dialog.project == project
                    && dialog.id == id
                {
                    dialog.info = Some(result);
                }
                cx.notify();
            });
            // A removed chat or rejected token leaves the returned child here.
            // Reap it off the foreground thread, never over a newer connection.
            cx.background_executor()
                .spawn(async move { drop(session) })
                .await;
        })
        .detach();
        cx.notify();
    }

    /// The read-only view can always be dismissed; a pending statistics answer
    /// still returns its idle conversation to the chat.
    pub(super) fn close_session_info(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session_info_dialog.take().is_some() {
            if self.quit_dialog.is_none() {
                self.composer_focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn render_session_info(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dialog = self.session_info_dialog.as_ref().unwrap();
        if !dialog.focus.contains_focused(window, cx) {
            dialog.focus.focus(window, cx);
        }
        let body: gpui::AnyElement = match &dialog.info {
            None => div()
                .id("session-info-loading")
                .role(gpui::Role::Status)
                .child(text!(
                    "Loading session statistics from Pi… The view is read-only; nothing is sent, steered or queued."
                ))
                .into_any_element(),
            Some(Err(_)) => div()
                .id("session-info-failed")
                .role(gpui::Role::Status)
                .child(text!(
                    "Pi could not answer the read-only session-statistics request. Nothing about the session was changed; close and retry, or inspect the session in Pi."
                ))
                .into_any_element(),
            Some(Ok(info)) => {
                let name = dialog.name.as_deref().unwrap_or("not set").to_owned();
                let file = info.session_file.clone().unwrap_or_else(|| "In-memory".to_owned());
                div().flex_none().flex_col().gap_2()
                    .child(row("session-info-name", format!("Session name: {name}")))
                    .child(row("session-info-file", format!("Session file: {file}")))
                    .child(row("session-info-id", format!("Session ID: {}", info.session_id)))
                    .child(div().id("session-info-messages").child(text!(
                        format!(
                            "Messages — Total: {} · User: {} · Assistant: {}",
                            info.total_messages, info.user_messages, info.assistant_messages
                        )
                    )))
                    .child(div().id("session-info-tools").child(text!(
                        format!(
                            "Tools: {} calls, {} results",
                            info.tool_calls, info.tool_results
                        )
                    )))
                    .child(div().id("session-info-tokens").child(text!(
                        format!(
                            "Tokens — Input: {} · Output: {} · Cache read: {} · Cache write: {} · Total: {}",
                            info.token_input,
                            info.token_output,
                            info.token_cache_read,
                            info.token_cache_write,
                            info.token_total
                        )
                    )))
                    .child(div().id("session-info-cost").child(text!(
                        format!("Cost: ${:.3}", info.cost)
                    )))
                    .child(div().id("session-info-coverage").role(gpui::Role::Status).child(text!(
                        "Read-only view mapped to Pi's verified session-statistics result. The session name comes from the IDE's saved session record, not the statistics command. Cache warming and per-model usage breakdown are not part of that command."
                    )))
                    .into_any_element()
            }
        };
        div().size_full().flex().flex_col().justify_center().gap_3().p_4()
            .bg(rgb(0x1e1f22)).text_color(rgb(TEXT_PRIMARY))
            .id("session-info-dialog").role(gpui::Role::Dialog).aria_label("Session information (read-only)")
            .aria_description("Mapped to Pi's verified get_session_stats result. Nothing in this view changes the session.")
            .track_focus(&dialog.focus).tab_group()
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| this.close_session_info(window, cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" { this.close_session_info(window, cx); cx.stop_propagation(); }
            }))
            .child(text!("Session information"))
            .child(body)
            .child(div().id("close-session-info").role(gpui::Role::Button).aria_label("Close session information")
                .tab_index(0).tab_stop(true).px_3().py_1().bg(rgb(0x454851))
                .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                .child(text!("Close")).debug_selector(|| "close-session-info".to_owned())
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.close_session_info(window, cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.close_session_info(window, cx); cx.stop_propagation(); }
                }))).into_any_element()
    }
}

fn row(id: &'static str, label: String) -> gpui::Stateful<gpui::Div> {
    div().id(id).child(text!(label))
}
