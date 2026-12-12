//! SPI-048: Pi owns response selection; GPUI writes the system clipboard.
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
        if chat.connection_lost {
            chat.session_notice = Some("Could not read the last assistant response from Pi: the connection is closed. Reopen this saved session. The system clipboard is unchanged.".to_owned());
            cx.notify();
            return;
        }
        let Some(mut session) = chat.session.take() else {
            chat.session_notice = Some(EMPTY.to_owned());
            cx.notify();
            return;
        };
        // Exclusive, bounded read off the UI thread. The existing operation
        // lifecycle blocks Send/repeated activation and lets Quit await it.
        chat.session_operation_pending = true;
        chat.session_operation = "copy";
        chat.session_notice = Some("Reading the last assistant response from Pi…".to_owned());
        let fetch = cx.background_spawn(async move {
            let result = session.last_assistant_text();
            // A failed read must not leave a potentially desynchronized stream
            // available to future Sends. Reap only this owned child off-thread.
            let session = if result.is_err() {
                drop(session);
                None
            } else {
                Some(session)
            };
            (session, result)
        });
        cx.spawn(async move |this, cx| {
            let (session, result) = fetch.await;
            let _ = this.update(cx, |this, cx| {
                let Some(chat) = this.chats.get_mut(&project).and_then(|chats| chats.iter_mut().find(|c| c.id == id)) else {
                    return;
                };
                chat.session_operation_pending = false;
                chat.session = session;
                chat.session_notice = Some(match result {
                    Ok(Some(text)) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        "Copied last assistant response to the system clipboard.".to_owned()
                    }
                    Ok(None) => EMPTY.to_owned(),
                    Err(_) => {
                        chat.connection_lost = true;
                        "Could not read the last assistant response from Pi. The connection was closed; reopen this saved session before retrying. The system clipboard is unchanged.".to_owned()
                    }
                });
                // Do not touch a newer draft, focus or the selected chat.
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}
