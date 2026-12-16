//! SPI-048: Pi owns response selection; GPUI writes the system clipboard.
//! SPI-053: Routed through the chat-runtime seam for atomic connection ownership.
use super::chat_runtime::OperationKind;
use super::*;

const EMPTY: &str = "No assistant response to copy. The system clipboard is unchanged.";

impl RootView {
    pub(super) fn copy_response(&mut self, cx: &mut Context<Self>) {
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
        if chat.is_busy() {
            return;
        }
        chat.message.clear();
        chat.slash = slash::Chooser::default();
        self.cache_drafts();
        let chat = self
            .chats
            .get_mut(&project)
            .unwrap()
            .iter_mut()
            .find(|c| c.id == id)
            .unwrap();
        if chat.chat_runtime.is_closed() {
            chat.session_notice = Some("Could not read the last assistant response from Pi: the connection is closed. Reopen this saved session. The system clipboard is unchanged.".to_owned());
            cx.notify();
            return;
        }
        // SPI-053: Atomically acquire the connection and mark busy via the runtime.
        // The token identifies the owning chat and generation, not whichever chat
        // is currently selected. This ensures settlement applies to the correct chat.
        let Some((token, mut session)) =
            chat.chat_runtime
                .begin(&mut chat.session, id, OperationKind::Copy)
        else {
            chat.session_notice = Some(EMPTY.to_owned());
            cx.notify();
            return;
        };
        // Exclusive, bounded read off the UI thread. The runtime owns the
        // connection lifecycle until settlement. The token is captured for
        // settlement and will be rejected if stale.
        // Retain the runtime's typed identity for quit notices after settlement.
        chat.session_notice = Some("Reading the last assistant response from Pi…".to_owned());
        let fetch = cx.background_spawn(async move {
            let result = session.last_assistant_text();
            // A failed read must not leave a potentially desynchronized stream
            // available to future Sends. Reap only this owned child off-thread.
            let session = if result.is_err() {
                session.close();
                None
            } else {
                Some(session)
            };
            (session, result)
        });
        cx.spawn(async move |this, cx| {
            let (mut session, result) = fetch.await;
            let _ = this.update(cx, |this, cx| {
                let Some(chat) = this.chats.get_mut(&project).and_then(|chats| chats.iter_mut().find(|c| c.id == id)) else {
                    return;
                };
                // SPI-053: Settle the operation with the captured token.
                // The runtime rejects stale/duplicate tokens safely.
                let accepted = chat.chat_runtime.settle(&mut chat.session, token, &mut session);
                if !accepted {
                    // Token was stale; operation was already settled or chat changed.
                    // Do not touch a newer connection or activity.
                    return;
                }
                chat.session_notice = Some(match result {
                    Ok(Some(text)) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        "Copied last assistant response to the system clipboard.".to_owned()
                    }
                    Ok(None) => EMPTY.to_owned(),
                    Err(_) => {
                        "Could not read the last assistant response from Pi. The connection was closed; reopen this saved session before retrying. The system clipboard is unchanged.".to_owned()
                    }
                });
                // Do not touch a newer draft, focus or the selected chat.
                cx.notify();
            });
            // A removed chat or rejected token leaves the returned child here.
            // Reap it off the foreground thread, never over a newer connection.
            cx.background_executor().spawn(async move { drop(session) }).await;
        }).detach();
        cx.notify();
    }
}
