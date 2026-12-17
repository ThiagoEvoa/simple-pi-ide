//! SPI-044: `/tree` opens a graphical selector over Pi's validated session
//! tree, distinguishing the current position from its branches. Confirming a
//! selection moves the current position through Pi's supported operation (the
//! internal `ctx.navigateTree` extension command, dispatched through the RPC
//! `prompt` command); canceling never changes the history position. The IDE
//! never edits session history files to emulate navigation, and any failure
//! is reported honestly without touching the session.
use super::chat_runtime::{OperationKind, OperationToken};
use super::*;
use crate::pi::{SessionTree, TreeFailure};

pub(super) struct TreeDialog {
    project: PathBuf,
    id: u64,
    // Only this operation generation may populate this dialog. Dismissal is UI-only.
    token: OperationToken,
    // None: still loading. Some(Ok/Err): the validated tree or its honest
    // failure. A failed read never costs the idle conversation.
    tree: Option<Result<SessionTree, TreeFailure>>,
    // The row the keyboard/cursor points at; never changes the session.
    cursor: usize,
    // True while a confirmation runs through Pi's supported operation; the
    // session is out of the chat until the answer returns.
    navigating: bool,
    // An honest outcome notice shown under the tree (navigation result).
    notice: Option<String>,
    focus: FocusHandle,
}

impl RootView {
    pub(super) fn show_tree(&mut self, cx: &mut Context<Self>) {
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
        if chat.is_busy() || chat.session.is_none() || chat.chat_runtime.is_closed() {
            return;
        }
        let Some((token, mut session)) =
            chat.chat_runtime
                .begin(&mut chat.session, id, OperationKind::TreeListing)
        else {
            return;
        };
        // The read-only RPC keeps its idle conversation exclusive until the
        // background answer returns it; sending stays unavailable meanwhile.
        self.tree_dialog = Some(TreeDialog {
            project: project.clone(),
            id,
            token,
            tree: None,
            cursor: 0,
            navigating: false,
            notice: None,
            focus: cx.focus_handle(),
        });
        let fetch = cx.background_spawn(async move {
            let result = session.tree();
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
                if !chat
                    .chat_runtime
                    .settle(&mut chat.session, token, &mut session)
                {
                    return;
                }
                if let Some(dialog) = &mut this.tree_dialog
                    && dialog.token == token
                {
                    dialog.tree = Some(result);
                }
                cx.notify();
            });
            cx.background_executor()
                .spawn(async move { drop(session) })
                .await;
        })
        .detach();
        cx.notify();
    }

    /// The selector can always be dismissed; a pending tree answer still
    /// returns its idle conversation to the chat.
    pub(super) fn close_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree_dialog.take().is_some() {
            if self.quit_dialog.is_none() {
                self.composer_focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    /// Confirm the selected row through Pi's supported operation. The session
    /// stays exclusive to the flow until the answer returns; canceling before
    /// confirmation never changes the history position.
    pub(super) fn confirm_tree(&mut self, cx: &mut Context<Self>) {
        let Some((project, id, target)) = self.tree_dialog.as_ref().and_then(|dialog| {
            if dialog.navigating {
                return None;
            }
            let Some(Ok(tree)) = &dialog.tree else {
                return None;
            };
            let node = tree.rows().get(dialog.cursor)?.1;
            Some((dialog.project.clone(), dialog.id, node.id.clone()))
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
        if chat.is_busy() || chat.chat_runtime.is_closed() {
            return;
        }
        let Some((token, mut session)) =
            chat.chat_runtime
                .begin(&mut chat.session, id, OperationKind::TreeNavigation)
        else {
            return;
        };
        if let Some(dialog) = &mut self.tree_dialog {
            dialog.token = token;
            dialog.navigating = true;
            dialog.notice = None;
        }
        let target_for_notice = target.clone();
        let navigate = cx.background_spawn(async move {
            let result = session.navigate_tree(&target);
            // The confirmation failure never costs the conversation either.
            (Some(session), result)
        });
        cx.spawn(async move |this, cx| {
            let (mut session, result) = navigate.await;
            let _ = this.update(cx, |this, cx| {
                let Some(chat) = this
                    .chats
                    .get_mut(&project)
                    .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
                else {
                    return;
                };
                if !chat.chat_runtime.settle(&mut chat.session, token, &mut session) {
                    return;
                }
                if let Some(dialog) = &mut this.tree_dialog
                    && dialog.token == token
                {
                    dialog.navigating = false;
                    match result {
                        Ok(tree) => {
                            // Point the cursor at the entry Pi now treats as the
                            // current position.
                            dialog.cursor = tree
                                .rows()
                                .into_iter()
                                .position(|(_, node)| node.id == target_for_notice)
                                .unwrap_or(0);
                            dialog.notice = Some(
                                "Moved the current position to the selected entry; the active history now follows that branch.".to_owned(),
                            );
                            dialog.tree = Some(Ok(tree));
                        }
                        Err(failure @ (TreeFailure::Rejected | TreeFailure::Unsupported)) => {
                            // The tree itself is still valid; report the honest
                            // outcome and keep the last validated view.
                            dialog.notice = Some(failure.message().to_owned());
                        }
                        Err(failure) => {
                            dialog.tree = Some(Err(failure));
                        }
                    }
                }
                cx.notify();
            });
            cx.background_executor().spawn(async move { drop(session) }).await;
        })
        .detach();
        cx.notify();
    }

    fn move_tree_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.tree_dialog else {
            return;
        };
        let Some(Ok(tree)) = &dialog.tree else {
            return;
        };
        let count = tree.rows().len();
        if count == 0 {
            return;
        }
        dialog.cursor = dialog.cursor.saturating_add_signed(delta).min(count - 1);
        cx.notify();
    }

    fn move_tree_cursor_to(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.tree_dialog {
            dialog.cursor = index;
            cx.notify();
        }
    }

    // GPUI element tree for the file tree; splitting would fragment the tree. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    // GPUI indentation is in f32 pixels; extreme tree depths may lose precision.
    #[allow(clippy::cast_precision_loss)]
    pub(super) fn render_tree(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dialog = self.tree_dialog.as_ref().unwrap();
        if !dialog.focus.contains_focused(window, cx) {
            dialog.focus.focus(window, cx);
        }
        let body: gpui::AnyElement = match (&dialog.tree, &dialog.notice) {
            (None, _) => div()
                .id("tree-loading")
                .role(gpui::Role::Status)
                .child(text!(
                    "Loading the session tree from Pi… The selector is read-only until a selection is confirmed."
                ))
                .into_any_element(),
            (Some(Err(_)), _) => div()
                .id("tree-failed")
                .role(gpui::Role::Status)
                .child(text!(TreeFailure::Unavailable.message()))
                .into_any_element(),
            (Some(Ok(tree)), _) => {
                let leaf_id = tree.leaf_id.clone().unwrap_or_default();
                let branching = is_branch(tree);
                let mut list = div()
                    .id("tree-list")
                    .flex_1()
                    .flex_col()
                    .gap_1()
                    .overflow_y_scroll();
                for (index, (depth, node)) in tree.rows().into_iter().enumerate() {
                    let is_current = node.id == leaf_id;
                    let is_branch_point = node.children.len() > 1;
                    let prefix = if is_current {
                        "● current · "
                    } else if is_branch_point {
                        "⑂ branch · "
                    } else {
                        ""
                    };
                    let label = if is_current {
                        format!("Row {}: current position. {}", index + 1, node.summary)
                    } else if is_branch_point {
                        format!("Row {}: branch point. {}", index + 1, node.summary)
                    } else {
                        format!("Row {}: {}", index + 1, node.summary)
                    };
                    let indent = px(16.0 * depth as f32);
                    let row_id = format!("tree-row-{index}");
                    let selected = index == dialog.cursor;
                    let on_click = cx.listener(move |this, _, _, cx| {
                        this.move_tree_cursor_to(index, cx);
                    });
                    list = list.child(
                        div()
                            .id(row_id.clone())
                            .debug_selector(|| row_id.clone())
                            .role(gpui::Role::Button)
                            .aria_label(label)
                            .tab_index(0)
                            .tab_stop(true)
                            .pl(indent)
                            .pr_2()
                            .py_1()
                            .bg(if selected {
                                rgb(0x0033_465e)
                            } else {
                                rgb(0x0026_272b)
                            })
                            .when(selected, |d| {
                                d.border_l_2().border_color(rgb(0x006c_8cff))
                            })
                            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                            .child(text!(format!("{prefix}{}", node.summary)))
                            .cursor_pointer()
                            .on_click(on_click),
                    );
                }
                let footer = if dialog.navigating {
                    "Navigating through Pi's supported operation… waiting for the answer; nothing is sent to the model."
                } else {
                    "Up/Down moves the selection, Enter confirms the current position, Escape cancels. Confirming uses Pi's supported navigation operation; canceling never changes the history position."
                };
                div().flex_none().flex_col().gap_2()
                    .child(div().id("tree-coverage").role(gpui::Role::Status).child(text!(
                        format!(
                            "{} · {} entries · current position: {}",
                            if branching { "branching history" } else { "single branch" },
                            tree.rows().len(),
                            if leaf_id.is_empty() { "unknown".to_owned() } else { leaf_id }
                        )
                    )))
                    .child(list)
                    .child(div().id("tree-footer").role(gpui::Role::Status).child(text!(footer)))
                    .when_some(dialog.notice.clone(), |d, notice| {
                        d.child(div().id("tree-notice").role(gpui::Role::Status).child(text!(notice)))
                    })
                    .into_any_element()
            }
        };
        div().size_full().flex().flex_col().justify_center().gap_3().p_4()
            .bg(rgb(0x001e_1f22)).text_color(rgb(TEXT_PRIMARY))
            .id("tree-dialog").role(gpui::Role::Dialog).aria_label("History tree")
            .aria_description("Mapped to Pi's validated session tree. Distinguishes the current position from branches; confirming uses Pi's supported navigation operation.")
            .track_focus(&dialog.focus).tab_group()
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| this.close_tree(window, cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => { this.close_tree(window, cx); cx.stop_propagation(); }
                    "up" => { this.move_tree_cursor(-1, cx); cx.stop_propagation(); }
                    "down" => { this.move_tree_cursor(1, cx); cx.stop_propagation(); }
                    "home" => { this.move_tree_cursor_to(0, cx); cx.stop_propagation(); }
                    "end" => { this.move_tree_cursor(isize::MAX, cx); cx.stop_propagation(); }
                    "enter" | "space" => { this.confirm_tree(cx); cx.stop_propagation(); }
                    _ => {}
                }
            }))
            .child(text!("History tree"))
            .child(body)
            .child(div().id("close-tree").role(gpui::Role::Button).aria_label("Close history tree")
                .tab_index(0).tab_stop(true).px_3().py_1().bg(rgb(0x0045_4851))
                .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                .child(text!("Close")).debug_selector(|| "close-tree".to_owned())
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.close_tree(window, cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.close_tree(window, cx); cx.stop_propagation(); }
                }))).into_any_element()
    }
}

fn is_branch(tree: &SessionTree) -> bool {
    tree.nodes.iter().any(crate::pi::TreeNode::is_branch)
}
