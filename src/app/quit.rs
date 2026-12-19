//! SPI-025: one quit guard for menu/keyboard, native termination and close.
//! This runs before `App::quit`: GPUI's `on_app_quit` is cleanup, not a veto hook.
use super::chat_runtime::{Activity, OperationKind};
use super::*;
use std::time::Duration;

gpui::actions!(
    app,
    [
        #[derive(Eq)]
        Quit
    ]
);

#[derive(Default)]
pub(super) struct QuitDialog {
    #[cfg(test)]
    pub(super) cleanup_gate: Option<futures::channel::oneshot::Receiver<()>>,
    stopping: bool,
    saving_drafts: bool,
    rejected_project_change: Option<String>,
    failures: Vec<String>,
    pending: Vec<String>,
    // Retain forks present when Quit was requested, including those that
    // settle while the user is deciding whether to stop and close.
    fork_targets: Vec<(PathBuf, u64)>,
}

impl RootView {
    /// `begin_shutdown` is the admission boundary shared with child producers.
    /// Before it, Quit loops over all accepted project revisions and can still
    /// fail back to Stay Open/Retry. After it, no new project intent is accepted.
    pub(super) fn reject_project_change_during_shutdown(
        &mut self,
        operation: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.pi_checks.is_closed() {
            return false;
        }
        let notice = format!(
            "Project {operation} was not accepted because the app is closing. Reopen the app to try again. Previously saved projects are unchanged."
        );
        eprintln!("{notice}");
        if let Some(dialog) = &mut self.quit_dialog {
            dialog.rejected_project_change = Some(notice);
        }
        cx.notify();
        true
    }

    pub(super) fn request_quit(&mut self, cx: &mut Context<Self>) {
        // A project cascade can include unopened histories and no live chats.
        // Do not tear down the window between Trash and durable metadata saves.
        if self.pi_checks.is_closed() || self.project_deletion_pending() {
            return;
        }
        if self.quit_dialog.is_some() {
            return;
        }
        if self.chats.values().flatten().any(Chat::is_busy) {
            let fork_targets = self
                .chats
                .iter()
                .flat_map(|(path, chats)| {
                    chats
                        .iter()
                        .filter(|chat| {
                            matches!(
                                chat.chat_runtime.activity(),
                                Activity::ProjectClosing | Activity::Operation(_)
                            )
                        })
                        .map(|chat| (path.clone(), chat.id))
                })
                .collect();
            self.quit_dialog = Some(QuitDialog {
                fork_targets,
                ..QuitDialog::default()
            });
            cx.notify();
        } else {
            self.finish_quit(cx);
        }
    }

    fn finish_quit(&mut self, cx: &mut Context<Self>) {
        if self.pi_checks.is_closed() {
            return;
        }
        let dialog = self.quit_dialog.get_or_insert_with(QuitDialog::default);
        if dialog.saving_drafts {
            return;
        }
        dialog.saving_drafts = true;
        dialog.failures.clear();
        let generation = self.quit_generation;
        self.cache_drafts();
        let drafts = self.draft_bytes.clone();
        let projects = self.project_writer.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            // Working-context completions can still arrive while the save is
            // pending. Drain through the latest required revision before closing
            // admissions; the modal already prevents any new composer edits.
            loop {
                let revision = drafts.writer.revision();
                let project_revision = projects.revision();
                let result = persistence::write_drafts(&drafts, revision).await;
                let project_result = projects.flush(project_revision).await;
                let decision = this.update(cx, |this, cx| {
                    if this.quit_generation != generation || this.quit_dialog.is_none() {
                        return None;
                    }
                    if result.is_err() {
                        let dialog = this.quit_dialog.as_mut().unwrap();
                        dialog.saving_drafts = false;
                        dialog.stopping = false;
                        dialog.failures = vec!["Could not save chat drafts. Nothing was reported saved. Stay Open to recover drafts/check app-state storage, or retry Quit.".into()];
                        cx.notify();
                        return None;
                    }
                    if project_result.is_err() || (this.project_restore_failed && this.project_save_generation != 0) {
                        let dialog = this.quit_dialog.as_mut().unwrap();
                        dialog.saving_drafts = false;
                        dialog.stopping = false;
                        dialog.failures = vec!["Could not save project changes. Changes may not survive restart. Stay Open to check app-state storage, or retry Quit.".into()];
                        this.project_save_status = project_persistence::ProjectSaveStatus::Failed;
                        cx.notify();
                        return None;
                    }
                    if this.project_writer.revision() > project_revision {
                        return Some(false);
                    }
                    if this.draft_bytes.writer.revision() > revision {
                        return Some(false);
                    }
                    this.finish_saved_project_removals(cx);
                    // No foreground producer may mutate project intent after
                    // this final revision check, including a pending picker.
                    this.pi_checks.begin_shutdown();
                    cx.notify();
                    Some(true)
                }).ok().flatten();
                match decision {
                    Some(false) => {},
                    Some(true) => break,
                    None => return,
                }
            }
            let checks = this.update(cx, |this, _| this.pi_checks.clone()).ok();
            if let Some(checks) = checks {
                #[cfg(test)]
                let cleanup_gate = this.update(cx, |this, _| {
                    this.quit_dialog.as_mut().and_then(|dialog| dialog.cleanup_gate.take())
                }).ok().flatten();
                cx.background_executor().spawn(async move {
                    checks.shutdown();
                    // Control the cleanup-completion boundary, not a timer or
                    // a replacement for the production shutdown/save path.
                    #[cfg(test)]
                    if let Some(gate) = cleanup_gate {
                        let _ = gate.await;
                    }
                }).await;
                cx.update(|cx| {
                    #[cfg(target_os = "macos")]
                    native::allow_termination();
                    cx.quit();
                });
            }
        }).detach();
    }

    fn stay_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quit_generation += 1;
        self.quit_dialog = None;
        // A retained Resume chooser restores its own focus when rendered.
        // Never focus a composer that is absent behind that modal. A live
        // inline rename draft keeps its own field focused instead.
        if self.resume_chooser.is_none()
            && self.rename_edit.is_none()
            && self.delete_dialog.is_none()
        {
            self.composer_focus.focus(window, cx);
        } else if let Some(edit) = &self.rename_edit
            && !edit.pending
        {
            edit.input.read(cx).focus.clone().focus(window, cx);
        }
        cx.notify();
    }

    // Quit sequence that stops active runs before confirming, kept whole. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    fn stop_runs_and_quit(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.quit_dialog else {
            return;
        };
        if dialog.saving_drafts || (dialog.stopping && dialog.failures.is_empty()) {
            return;
        }
        dialog.stopping = true;
        dialog.failures.clear();
        // Unlike model-run flags, these targets describe the operation that
        // opened this guard, even if it just finished behind the dialog.
        let fork_targets = dialog.fork_targets.clone();
        self.quit_generation += 1;
        let generation = self.quit_generation;
        // Capture every busy chat, not just the selected project. Readiness is
        // included: when it dispatches a run below, that run is stopped too.
        let mut targets: Vec<_> = self
            .chats
            .iter()
            .flat_map(|(path, chats)| {
                chats
                    .iter()
                    .filter(|chat| chat.is_busy())
                    .map(|chat| (path.clone(), chat.id))
            })
            .collect();
        for target in &fork_targets {
            if !targets.contains(target) {
                targets.push(target.clone());
            }
        }
        let operation_targets: Vec<_> = targets
            .iter()
            .filter(|(path, id)| {
                self.chats
                    .get(path)
                    .and_then(|chats| chats.iter().find(|c| c.id == *id))
                    .is_some_and(|chat| chat.chat_runtime.activity() == Activity::Deleting)
            })
            .cloned()
            .collect();
        for (path, id) in &targets {
            if let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
            {
                request_stop(chat);
            }
        }
        cx.spawn(async move |this, cx| {
            loop {
                let keep_waiting = this
                    .update(cx, |this, cx| {
                        if this.quit_generation != generation || this.quit_dialog.is_none() {
                            return false;
                        }
                        let mut pending = Vec::new();
                        let mut failures = Vec::new();
                        for (path, id) in &targets {
                            let label = this.quit_chat_label(path, *id);
                            let Some(chat) = this
                                .chats
                                .get_mut(path)
                                .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
                            else {
                                // A completed deletion intentionally removed this target.
                                if operation_targets.contains(&(path.clone(), *id)) {
                                    continue;
                                }
                                // Never silently accept another lost target.
                                failures.push(format!("Chat {} ({})", id + 1, path.display()));
                                continue;
                            };
                            // Two-tier quit check. Non-run exclusive activity
                            // (preparation, session operation, deletion, project
                            // cascade) is pending-only. Run activity must fall
                            // through to the run-state checks below so a failed
                            // stop is detected and the stop is re-sent.
                            if chat.chat_runtime.activity().is_active()
                                && !chat.chat_runtime.activity().is_run()
                            {
                                pending.push(label);
                                continue;
                            }
                            if fork_targets.contains(&(path.clone(), *id)) {
                                // Runtime busy/legacy pending clears only after the result,
                                // including identity/history
                                // refresh and binding (or an honest failure) have
                                // returned to the UI. Uncertain forks close their
                                // connection; keep the recovery notice reachable.
                                if chat.chat_runtime.is_closed() {
                                    failures.push(format!(
                                        "{label} — Could not confirm the {}. Stay Open to see recovery details.", chat.chat_runtime.last_operation_kind().map_or("session operation", OperationKind::label)
                                    ));
                                }
                                continue;
                            }
                            if chat.chat_runtime.activity() == Activity::Running {
                                request_stop(chat);
                            }
                            if chat.chat_runtime.activity().is_run() {
                                pending.push(label.clone());
                                if chat
                                    .stop
                                    .as_ref()
                                    .is_some_and(|s| s.outcome() == StopOutcome::Failed)
                                {
                                    failures.push(label);
                                }
                            } else if !chat.run_stopped
                                && !chat.completed_pi
                                && !operation_targets.contains(&(path.clone(), *id))
                            {
                                // EOF/protocol failure is not cancellation confirmation.
                                failures.push(label);
                            }
                        }
                        let dialog = this.quit_dialog.as_mut().unwrap();
                        // A failure is latched until the user explicitly retries or
                        // stays open, even if a late settlement arrives meanwhile.
                        for failure in failures {
                            if !dialog.failures.contains(&failure) {
                                dialog.failures.push(failure);
                            }
                        }
                        dialog.pending = pending;
                        if dialog.pending.is_empty() && dialog.failures.is_empty() {
                            this.finish_quit(cx);
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_waiting {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
        })
        .detach();
        cx.notify();
    }

    fn quit_chat_label(&self, path: &Path, id: u64) -> String {
        let project = self
            .projects
            .iter()
            .find(|p| p.path == path)
            .map_or("Unavailable project", |p| p.name.as_str());
        format!("Chat {} in {project} ({})", id + 1, path.display())
    }

    // GPUI element tree for the quit dialog; splitting would fragment the tree. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_quit_dialog(&self, cx: &Context<Self>) -> gpui::AnyElement {
        if self.pi_checks.is_closed() {
            return div()
                .id("quit-dialog")
                .role(gpui::Role::Dialog)
                .aria_label("Closing Simple Pi IDE")
                .size_full()
                .flex()
                .justify_center()
                .items_center()
                .bg(rgb(0x001e_1f22))
                .text_color(rgb(TEXT_PRIMARY))
                .child(
                    div()
                        .id("quit-status")
                        .role(gpui::Role::Status)
                        .child(text!(format!(
                            "Closing Pi conversations — waiting for owned children to exit…{}",
                            self.quit_dialog
                                .as_ref()
                                .and_then(|dialog| dialog.rejected_project_change.as_deref())
                                .map_or_default(|notice| format!("\n{notice}"))
                        ))),
                )
                .into_any_element();
        }
        let dialog = self.quit_dialog.as_ref().unwrap();
        let can_retry = !dialog.saving_drafts && (!dialog.stopping || !dialog.failures.is_empty());
        let renaming = self
            .chats
            .values()
            .flatten()
            .any(|chat| chat.chat_runtime.operation_kind() == Some(OperationKind::Rename));
        let deleting = self
            .chats
            .values()
            .flatten()
            .any(|chat| chat.chat_runtime.activity() == Activity::Deleting);
        let forking = self.chats.values().flatten().any(|chat| {
            matches!(
                chat.chat_runtime.activity(),
                Activity::ProjectClosing | Activity::Operation(_)
            )
        });
        let operation = self
            .chats
            .values()
            .flatten()
            .find(|chat| {
                matches!(
                    chat.chat_runtime.activity(),
                    Activity::ProjectClosing | Activity::Operation(_)
                ) || dialog.fork_targets.iter().any(|(_, id)| *id == chat.id)
            })
            .map_or("session operation", |chat| {
                chat.chat_runtime
                    .last_operation_kind()
                    .map_or("session operation", OperationKind::label)
            });
        let status = if dialog.saving_drafts {
            "Saving chat drafts and project changes — waiting for durable storage before closing…"
                .to_string()
        } else if deleting && dialog.failures.is_empty() {
            "Moving a session to macOS Trash. Stay Open, or Stop Runs and Quit to wait for the result. A confirmed Trash operation cannot be cancelled.".to_string()
        } else if renaming && dialog.failures.is_empty() {
            "Pi is saving a session name. Stay Open, or Stop Runs and Quit to wait for the save to finish before closing. A name already being saved cannot be cancelled.".to_string()
        } else if forking && dialog.failures.is_empty() {
            format!(
                "Still waiting for Pi to finish the {operation} and verify its result. Stay Open, or Stop Runs and Quit to wait before closing. A confirmed {operation} cannot be cancelled."
            )
        } else if !dialog.failures.is_empty() {
            format!(
                "Could not confirm stop — keep the app open. Affected chats:\n{}\nRetry Stop Runs and Quit, or Stay Open.",
                dialog.failures.join("\n")
            )
        } else if dialog.stopping {
            format!(
                "Stopping runs — waiting for every chat to confirm. The app will stay open until all runs stop.\n{}",
                dialog.pending.join("\n")
            )
        } else if !dialog.fork_targets.is_empty() {
            format!(
                "Pi returned a {operation} result. Stay Open to inspect it, or Stop Runs and Quit to check whether the {operation} was verified before closing."
            )
        } else {
            "Runs are active. Stay Open to let them continue, or Stop Runs and Quit. Partial output and file writes are retained.".to_string()
        };
        div()
            .id("quit-dialog")
            .role(gpui::Role::Dialog)
            .aria_label("Quit Simple Pi IDE?")
            .track_focus(&self.quit_focus)
            .on_action(cx.listener(|_, _: &Quit, _, _| {}))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| this.stay_open(window, cx)))
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .bg(rgb(0x001e_1f22))
            .text_color(rgb(TEXT_PRIMARY))
            .child(
                div()
                    .w_full()
                    .max_w(px(720.0))
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(text!("Quit Simple Pi IDE?"))
                    .child(
                        div()
                            .id("quit-status")
                            .role(gpui::Role::Status)
                            .max_h(px(320.0))
                            .overflow_y_scroll()
                            .child(text!(status)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_4()
                            .child(
                                div()
                                    .id("quit-stay-open")
                                    .role(gpui::Role::Button)
                                    .aria_label("Stay Open")
                                    .tab_index(0)
                                    .tab_stop(true)
                                    .cursor_pointer()
                                    .px_3()
                                    .py_2()
                                    .rounded_sm()
                                    .bg(rgb(0x0045_4851))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.stay_open(window, cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, event: &gpui::KeyDownEvent, window, cx| {
                                            if matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) {
                                                this.stay_open(window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .child(text!("Stay Open")),
                            )
                            .child(
                                div()
                                    .id("quit-stop-runs")
                                    .role(gpui::Role::Button)
                                    .aria_label("Stop Runs and Quit")
                                    .tab_index(0)
                                    .tab_stop(can_retry)
                                    .px_3()
                                    .py_2()
                                    .rounded_sm()
                                    .bg(rgb(0x0045_4851))
                                    .when(can_retry, |button| {
                                        button
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.stop_runs_and_quit(cx);
                                            }))
                                            .on_key_down(cx.listener(
                                                |this, event: &gpui::KeyDownEvent, _, cx| {
                                                    if matches!(
                                                        event.keystroke.key.as_str(),
                                                        "enter" | "space"
                                                    ) {
                                                        this.stop_runs_and_quit(cx);
                                                        cx.stop_propagation();
                                                    }
                                                },
                                            ))
                                    })
                                    .child(text!("Stop Runs and Quit")),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn request_stop(chat: &mut Chat) {
    if chat.chat_runtime.request_stop() {
        if let Some(stop) = &chat.stop {
            stop.request();
        }
    } else if chat.chat_runtime.activity() == Activity::Stopping
        && let Some(stop) = &chat.stop
        && stop.outcome() == StopOutcome::Failed
    {
        stop.request();
    }
}

#[cfg(target_os = "macos")]
#[path = "quit_native.rs"]
pub(super) mod native;
