//! Project-scoped discovery and explicit external-writer handoff (SPI-030/031).
use super::*;
use crate::pi::{CATALOG_FAILURE, ResumeOutcome, SavedSession};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct SidebarResume {
    project: PathBuf,
    row: SavedSession,
    cancelled: Arc<AtomicBool>,
    failed: bool,
}

impl Drop for SidebarResume {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub(super) struct ResumeChooser {
    project: PathBuf,
    name: SharedString,
    rows: Option<Result<Vec<SavedSession>, ()>>,
    cancelled: Arc<AtomicBool>,
    scroll: gpui::ScrollHandle,
    cursor: usize,
    selected: Option<SavedSession>,
    opening: bool,
    open_error: bool,
    pub(super) focus: FocusHandle,
}

impl Drop for ResumeChooser {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl RootView {
    pub(super) fn sidebar_resume_status(
        &self,
        project: &Path,
        row: &SavedSession,
    ) -> Option<&'static str> {
        self.sidebar_resume.as_ref()
            .filter(|pending| pending.project == project && pending.row.path == row.path)
            .map(|pending| if pending.failed {
                "Could not open session. Check the original folder, history and Pi settings, then click to retry."
            } else { "Opening session…" })
    }

    pub(super) fn cancel_sidebar_resume(&mut self) {
        self.sidebar_resume = None;
    }

    pub(super) fn open_sidebar_session(
        &mut self,
        project: PathBuf,
        row: SavedSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.existing_resume(&row, window, cx) || self.resume_pending {
            return;
        }
        let token = Arc::new(AtomicBool::new(false));
        self.sidebar_resume = Some(SidebarResume {
            project: project.clone(),
            row: row.clone(),
            cancelled: token.clone(),
            failed: false,
        });
        self.resume_pending = true;
        let launch = self.pi_launch.clone();
        let state = self.state_dir.clone();
        let checks = self.pi_checks.clone();
        let cancelled = token.clone();
        let opening = cx.background_spawn(async move {
            launch.resume(&project, &state, &row, &checks, &cancelled)
        });
        Self::finish_resume(opening, token, true, window, cx);
        cx.notify();
    }

    pub(super) fn show_resume(&mut self, cx: &mut Context<Self>) {
        self.cancel_sidebar_resume();
        let Some(project) = self.selected_context() else {
            return;
        };
        let chooser = ResumeChooser {
            project: project.path.clone(),
            name: project.name.clone(),
            rows: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            scroll: gpui::ScrollHandle::new(),
            cursor: 0,
            selected: None,
            opening: false,
            open_error: false,
            focus: cx.focus_handle(),
        };
        let path = chooser.project.clone();
        let state = self.state_dir.clone();
        let launch = self.pi_launch.clone();
        let checks = self.pi_checks.clone();
        let cancelled = chooser.cancelled.clone();
        self.resume_chooser = Some(chooser);
        let token = cancelled.clone();
        let listing = cx.background_spawn(async move {
            launch.list_project_sessions(&path, &state, &checks, &cancelled)
        });
        cx.spawn(async move |this, cx| {
            let result = listing.await;
            let _ = this.update(cx, |this, cx| {
                // Cancellation, re-opening or navigation cannot receive stale
                // results, nor can discovery ever insert chats into the sidebar.
                if let Some(chooser) = &mut this.resume_chooser
                    && Arc::ptr_eq(&chooser.cancelled, &token)
                {
                    this.saved_sidebar
                        .insert(chooser.project.clone(), result.clone());
                    chooser.rows = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn existing_resume(
        &mut self,
        row: &SavedSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let existing = self.chats.iter().find_map(|(project, chats)| {
            chats
                .iter()
                .find(|chat| {
                    chat.history_key
                        .as_ref()
                        .is_some_and(|(_, path)| path == &row.path)
                })
                .map(|chat| (project.clone(), chat.id))
        });
        if let Some((project, id)) = existing {
            self.resume_chooser = None;
            self.select_chat(&project, id, cx);
            self.composer_focus.focus(window, cx);
            return true;
        }
        false
    }

    fn choose_resume(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self
            .resume_chooser
            .as_ref()
            .and_then(|chooser| chooser.rows.as_ref())
            .and_then(|rows| rows.as_ref().ok())
            .and_then(|rows| rows.get(index))
            .cloned()
        else {
            return;
        };
        if self.existing_resume(&row, window, cx) {
            return;
        }
        if let Some(chooser) = &mut self.resume_chooser {
            chooser.selected = Some(row);
            chooser.open_error = false;
        }
        cx.notify();
    }

    fn confirm_resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chooser) = &mut self.resume_chooser else {
            return;
        };
        if chooser.opening {
            return;
        }
        let Some(row) = chooser.selected.clone() else {
            return;
        };
        let project = chooser.project.clone();
        let token = chooser.cancelled.clone();
        if self.existing_resume(&row, window, cx) {
            return;
        }
        if self.resume_pending {
            if let Some(chooser) = &mut self.resume_chooser {
                chooser.open_error = true;
            }
            cx.notify();
            return;
        }
        let chooser = self.resume_chooser.as_mut().unwrap();
        chooser.opening = true;
        chooser.open_error = false;
        // Cancel may dismiss the modal while Pi is starting. Retain the slot
        // until that worker has finished and its child/result has been reaped.
        self.resume_pending = true;
        let launch = self.pi_launch.clone();
        let state = self.state_dir.clone();
        let checks = self.pi_checks.clone();
        let cancelled = token.clone();
        let opening = cx.background_spawn(async move {
            launch.resume(&project, &state, &row, &checks, &cancelled)
        });
        Self::finish_resume(opening, token, false, window, cx);
        cx.notify();
    }

    /// The handoff slot covers the worker AND disposal of any stale success.
    /// Keep ownership outside the foreground closure so window/entity loss
    /// cannot implicitly drop a writer and advertise completion before reap.
    fn finish_resume(
        opening: gpui::Task<Result<ResumeOutcome, ()>>,
        token: Arc<AtomicBool>,
        sidebar: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let mut result = Some(opening.await);
            let _ = this.update_in(cx, |this, window, cx| {
                let project = if sidebar {
                    this.sidebar_resume
                        .as_ref()
                        .filter(|pending| Arc::ptr_eq(&pending.cancelled, &token))
                        .map(|pending| pending.project.clone())
                } else {
                    this.resume_chooser
                        .as_ref()
                        .filter(|chooser| Arc::ptr_eq(&chooser.cancelled, &token))
                        .map(|chooser| chooser.project.clone())
                };
                if token.load(Ordering::Acquire) || this.pi_checks.is_closed() {
                    return;
                }
                let Some(project) = project else { return };
                match result.take().expect("one Resume result") {
                    Ok(resumed) => {
                        // A duplicate may have appeared while opening. Return
                        // its unimported session for background disposal too.
                        if let Some(discarded) = this.import_resumed(&project, resumed, window, cx)
                        {
                            result = Some(Ok(discarded));
                        }
                        if sidebar {
                            this.sidebar_resume = None;
                        } else {
                            this.resume_chooser = None;
                        }
                    }
                    Err(()) => {
                        if sidebar {
                            if let Some(pending) = &mut this.sidebar_resume {
                                pending.failed = true;
                            }
                        } else if let Some(chooser) = &mut this.resume_chooser {
                            chooser.open_error = true;
                        }
                    }
                }
                cx.notify();
            });
            if let Some(Ok(ResumeOutcome::Session(resumed))) = result {
                cx.background_spawn(async move {
                    resumed.session.close();
                })
                .await;
            }
            let _ = this.update(cx, |this, cx| {
                // No replacement worker can acquire this slot before now.
                this.resume_pending = false;
                if let Some(chooser) = &mut this.resume_chooser
                    && Arc::ptr_eq(&chooser.cancelled, &token)
                {
                    chooser.opening = false;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn import_resumed(
        &mut self,
        project: &Path,
        resumed: ResumeOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ResumeOutcome> {
        let saved = match &resumed {
            ResumeOutcome::Session(resumed) => &resumed.saved,
            ResumeOutcome::HistoryOnly(history) => &history.saved,
        };
        if self.existing_resume(saved, window, cx) {
            return Some(resumed);
        }
        // SPI-032: a missing saved working folder still opens as a
        // read-only, inspectable history; a present folder keeps the
        // live session. Neither recreates the folder nor falls back
        // to the project root.
        let (saved, history, session) = match resumed {
            ResumeOutcome::Session(resumed) => {
                (resumed.saved, resumed.history, Some(resumed.session))
            }
            ResumeOutcome::HistoryOnly(history_only) => {
                (history_only.saved, history_only.history, None)
            }
        };
        // No New Chat path: never allocate a fresh worktree or preview.
        let id = self.next_chat_id;
        self.next_chat_id += 1;
        let mut chat = Chat::empty(id, cx);
        chat.preview_pending = false;
        chat.opened_saved_session = true;
        chat.history_key = Some((saved.id.clone(), saved.path.clone()));
        chat.next_model = session
            .as_ref()
            .and_then(|session| session.selections().model.clone())
            .or_else(|| saved.saved_model.clone())
            .or_else(|| saved.explicit_model.clone());
        chat.next_thinking = session
            .as_ref()
            .and_then(|session| session.selections().thinking.clone())
            .or_else(|| saved.saved_thinking.clone());
        if let Some(session) = &session {
            chat.record_selections(session.selections().clone());
        }
        chat.messages = history
            .into_iter()
            .map(|message| ChatMessage {
                role: message.role,
                sent_at: message
                    .timestamp
                    .as_deref()
                    .and_then(timestamps::parse_timestamp),
                entry: message.entry,
            })
            .collect();
        // GPUI applies this on the first layout, using the loaded history's
        // actual height. Do it once so later renders preserve manual scrolling.
        chat.transcript_scroll.scroll_to_bottom();
        let missing = session.is_none();
        chat.working_context = Some(Ok(WorkingContext {
            isolated: saved.cwd != project,
            path: saved.cwd,
            missing,
            shared_reason: Some(if missing {
                "The saved working folder is missing. Its surviving history stays read-only; sending is disabled. The IDE never recreates the folder or falls back to the project root."
            } else {
                "Resumed in the original working folder. No new worktree was created."
            }),
        }));
        chat.title = session
            .as_ref()
            .and_then(|session| session.session_name.clone())
            .or(Some(saved.title));
        chat.session = session;
        self.chats
            .entry(project.to_path_buf())
            .or_default()
            .push(chat);
        self.select_chat(project, id, cx);
        self.composer_focus.focus(window, cx);
        None
    }

    // GPUI supplies f32 pixel ratios; Rust’s saturating float-to-usize cast preserves the existing page-step behavior.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn resume_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chooser) = &mut self.resume_chooser else {
            return;
        };
        if chooser.selected.is_some() {
            return;
        }
        let count = chooser
            .rows
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map_or(0, Vec::len);
        if count == 0 {
            return;
        }
        let scroll = &chooser.scroll;
        let page = scroll.bounds_for_item(chooser.cursor).map_or(1, |b| {
            (scroll.bounds().size.height / b.size.height)
                .floor()
                .max(1.) as usize
        });
        match key {
            "enter" | "space" => {
                let cursor = chooser.cursor;
                self.choose_resume(cursor, window, cx);
                cx.stop_propagation();
                return;
            }
            "up" => chooser.cursor = chooser.cursor.saturating_sub(1),
            "down" => chooser.cursor = (chooser.cursor + 1).min(count - 1),
            "pageup" => chooser.cursor = chooser.cursor.saturating_sub(page),
            "pagedown" => chooser.cursor = (chooser.cursor + page).min(count - 1),
            "home" => chooser.cursor = 0,
            "end" => chooser.cursor = count - 1,
            _ => return,
        }
        scroll.scroll_to_item(chooser.cursor);
        cx.stop_propagation();
        cx.notify();
    }

    fn cancel_resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resume_chooser = None;
        self.composer_focus.focus(window, cx);
        cx.notify();
    }

    // GPUI element tree for the resume view; splitting would fragment the tree. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_resume(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let chooser = self.resume_chooser.as_ref().expect("chooser is open");
        // The visible modal owns focus, not the action that happened to open
        // it. This covers initial open, either Retry, async list updates and
        // restoration after Quit/Stay Open. Preserve focus within the subtree
        // so re-renders never reset keyboard navigation or scrolling.
        if !chooser.focus.contains_focused(window, cx) {
            chooser.focus.focus(window, cx);
        }
        div().size_full().flex().flex_col().gap_3().p_4()
            .bg(rgb(0x001e_1f22)).text_color(rgb(TEXT_PRIMARY))
            .id("resume-dialog").role(gpui::Role::Dialog).aria_label("Resume Pi Session")
            .track_focus(&chooser.focus).tab_group()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_resume(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &StopRun, window, cx| this.cancel_resume(window, cx)))
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .child(div().text_lg().child(text!("Resume Pi Session")))
            .child(text!(format!("Project: {}", chooser.name)))
            .child(text!(chooser.project.display().to_string()))
            .child(text!("Open an existing session in its original working folder. Already-open sessions select their existing chat."))
            .child(text!("Pi cannot reliably detect an external writer. Close the other writer before opening history here."))
            .child(div().id("resume-session-list").role(gpui::Role::List)
                .aria_label("Associated Pi sessions").tab_index(0).tab_stop(true)
                .debug_selector(|| "resume-session-list".to_owned())
                .flex_1().min_h_0().overflow_y_scroll().track_scroll(&chooser.scroll)
                .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                .aria_description("Up/Down, Page Up/Down, Home/End choose a session; Enter or Space opens it. Tab moves to Cancel.")
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| this.resume_key(&event.keystroke.key, window, cx)))
                .children(match &chooser.rows {
                    _ if chooser.selected.is_some() => {
                        let row = chooser.selected.as_ref().unwrap();
                        let missing = !row.cwd.is_dir();
                        vec![div().flex().flex_col().gap_3()
                            .child(text!(row.title.clone()))
                            .child(text!(format!("History: {}", row.path.display())))
                            .child(text!(format!(
                                "Working folder: {}{}",
                                row.cwd.display(),
                                if missing { " (missing)" } else { "" }
                            )))
                            .when(missing, |v| v.child(text!("The saved working folder no longer exists. Opening imports its surviving history as read-only: the saved path stays shown, and sending stays disabled. The IDE never recreates the folder or falls back to the project root.")))
                            .child(text!("Close this session in Pi CLI (Ctrl-D or /quit) and wait for it to exit. Also close it in any other IDE instance. Then confirm below. The IDE cannot detect or stop an external writer."))
                            .when(chooser.opening, |v| v.child(text!("Opening Pi session…")))
                            .when(self.resume_pending && !chooser.opening, |v| v.child(text!("A prior handoff is still finishing. Wait for it to close, then retry. No second writer will be opened.")))
                            .when(chooser.open_error, |v| v.child(text!("Could not open Pi session. Check the original working folder, history, saved model/thinking availability, Pi startup/trust and project associations. Close external writers, fix the cause and retry. No prompt was sent or chat imported.")))
                            .into_any_element()]
                    },
                    None => vec![div().child(text!("Listing Pi sessions…")).into_any_element()],
                    Some(Err(())) => vec![div().child(text!(CATALOG_FAILURE)).into_any_element()],
                    Some(Ok(rows)) if rows.is_empty() => vec![div().child(text!("No Pi sessions associated with this project.")).into_any_element()],
                    Some(Ok(rows)) => rows.iter().enumerate().map(|(index, row)| {
                        div().id(format!("resume-session-{index}")).role(gpui::Role::ListItem)
                            .debug_selector(move || format!("resume-session-{index}"))
                            .flex_none().flex().flex_col().gap_1().p_2().mb_3().border_1()
                            .border_color(rgb(if index == chooser.cursor { TEXT_PRIMARY } else { 0x0045_4851 }))
                            .child(div().id(format!("open-resume-{index}")).role(gpui::Role::Button)
                                .aria_label(format!("Open session {}", row.title))
                                .cursor_pointer().child(text!("Open session"))
                                .debug_selector(move || format!("open-resume-{index}"))
                                .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                                .on_click(cx.listener(move |this, _, window, cx| this.choose_resume(index, window, cx)))
                                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.choose_resume(index, window, cx); cx.stop_propagation(); }
                                })))
                            .child(text!(row.title.clone()))
                            .child(text!(if row.associated { "Saved IDE association" } else { "Pi session" }))
                            .child(text!(format!("Session: {}", row.id)))
                            .child(text!(format!("Working folder: {}", row.cwd.display())))
                            .child(text!(format!("{} messages · Updated {}", row.messages, row.modified)))
                            .child(text!(format!("History: {}", row.path.display())))
                            .into_any_element()
                    }).collect::<Vec<_>>(),
                }))
            .child(div().flex().gap_4()
                .when(chooser.selected.is_some() && !chooser.opening, |v| v.child(div()
                    .id("confirm-resume").role(gpui::Role::Button).aria_label("CLI writer closed — Open session")
                    .tab_index(0).tab_stop(true).cursor_pointer().child(text!("CLI writer closed — Open session"))
                    .debug_selector(|| "confirm-resume".to_owned())
                    .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_resume(window, cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.confirm_resume(window, cx); cx.stop_propagation(); }
                    }))))
                .when(chooser.selected.is_none() && matches!(chooser.rows, Some(Err(()))), |v| v.child(div()
                    .id("retry-resume").role(gpui::Role::Button).aria_label("Retry listing")
                    .tab_index(0).tab_stop(true).cursor_pointer().child(text!("Retry listing"))
                    .debug_selector(|| "retry-resume".to_owned())
                    .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .on_click(cx.listener(|this, _, _, cx| this.show_resume(cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.show_resume(cx); cx.stop_propagation(); }
                    }))))
                .child(div().id("cancel-resume").role(gpui::Role::Button).aria_label("Cancel")
                    .tab_index(0).tab_stop(true).cursor_pointer().child(text!("Cancel"))
                    .debug_selector(|| "cancel-resume".to_owned())
                    .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .on_click(cx.listener(|this, _, window, cx| this.cancel_resume(window, cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") { this.cancel_resume(window, cx); cx.stop_propagation(); }
                    }))))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;

    use crate::app::tests::support;

    // Arrange an already-successful result at the application completion seam:
    // cancellation can happen after the background worker's last token check.
    // The session/transport/child and application completion are all real.
    #[gpui::test]
    async fn spi057_stale_resume_success_keeps_handoff_until_reaped(cx: &mut TestAppContext) {
        for sidebar in [false, true] {
            for mode in ["cancelled", "stale", "duplicate"] {
                let stale = mode == "stale";
                let fixture = support::DisposableFixture::create();
                let bin = fixture.root().join("bin");
                std::fs::create_dir_all(&bin).unwrap();
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                listener.set_nonblocking(true).unwrap();
                let script = format!(
                    "{}\nimport socket\nwith socket.socket() as barrier:\n    barrier.settimeout(5)\n    barrier.connect(('127.0.0.1', {}))\n    barrier.sendall(b'E')\n    assert barrier.recv(1) == b'G'\n    barrier.sendall(b'X')\n",
                    include_str!("../../tests/support/spi031_rpc.py"),
                    listener.local_addr().unwrap().port(),
                );
                std::fs::write(bin.join("pi"), script).unwrap();
                std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755))
                    .unwrap();
                let launch = PiLaunch::isolated(vec![
                    ("PATH".into(), bin.into_os_string()),
                    ("HOME".into(), fixture.root().join("home").into_os_string()),
                    (
                        "PI_CODING_AGENT_DIR".into(),
                        fixture.root().join("agent").into_os_string(),
                    ),
                ]);
                let task = cx.update(|cx| {
                    open_main_window_with_pi(&fixture.root().join("state"), launch.clone(), cx)
                });
                let window = task.await.unwrap();
                let mut vctx = VisualTestContext::from_window(*window, cx);
                cx.run_until_parked();
                let checks = window
                    .read_with(cx, |root, _| root.pi_checks.clone())
                    .unwrap();
                let project = fixture.project_dir().canonicalize().unwrap();
                let run = checks.claim_run(&project, false).ok().unwrap().unwrap();
                let session = launch.prepare(&run, None, None, None).ok().unwrap();
                drop(run);
                let saved = SavedSession {
                    id: "stale-result".into(),
                    path: fixture.root().join("saved.jsonl"),
                    launch_path: fixture.root().join("saved.jsonl"),
                    cwd: project.clone(),
                    title: "Discarded result".into(),
                    modified: String::new(),
                    messages: 0,
                    associated: true,
                    saved_model: None,
                    explicit_model: None,
                    saved_thinking: None,
                    history: None,
                };
                let retry_row = saved.clone();
                window
                    .update(cx, |root, window, cx| {
                        if mode == "duplicate" {
                            assert!(
                                root.import_resumed(
                                    &project,
                                    ResumeOutcome::HistoryOnly(Box::new(crate::pi::HistoryOnly {
                                        saved: saved.clone(),
                                        history: vec![],
                                    })),
                                    window,
                                    cx
                                )
                                .is_none()
                            );
                        }
                        let token = Arc::new(AtomicBool::new(mode == "cancelled"));
                        // A newer chooser/sidebar has a different identity; a
                        // cancelled completion retains its original identity.
                        let visible = if stale {
                            Arc::new(AtomicBool::new(false))
                        } else {
                            token.clone()
                        };
                        if sidebar {
                            root.sidebar_resume = Some(SidebarResume {
                                project: project.clone(),
                                row: saved.clone(),
                                cancelled: visible,
                                failed: false,
                            });
                        } else {
                            root.resume_chooser = Some(ResumeChooser {
                                project: project.clone(),
                                name: "Fixture".into(),
                                rows: Some(Ok(vec![saved.clone()])),
                                cancelled: visible,
                                scroll: gpui::ScrollHandle::new(),
                                cursor: 0,
                                selected: Some(saved.clone()),
                                opening: !stale,
                                open_error: false,
                                focus: cx.focus_handle(),
                            });
                        }
                        root.resume_pending = true;
                        RootView::finish_resume(
                            gpui::Task::ready(Ok(ResumeOutcome::Session(Box::new(
                                crate::pi::ResumedSession {
                                    session,
                                    history: vec![],
                                    saved,
                                },
                            )))),
                            token,
                            sidebar,
                            window,
                            cx,
                        );
                    })
                    .unwrap();
                // The ready foreground completion queues background disposal.
                // Drain only that callback before migrating the blocking close.
                assert!(cx.dispatcher.tick(false));
                cx.dispatcher.allow_parking();
                let dispatcher = cx.dispatcher.clone();
                let worker = std::thread::spawn(move || while dispatcher.tick(true) {});
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(
                                std::time::Instant::now() < deadline,
                                "no discarded-child EOF"
                            );
                            std::thread::yield_now();
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut signal = [0];
                stream.read_exact(&mut signal).unwrap();
                assert_eq!(signal, [b'E']);
                cx.run_until_parked();
                vctx.simulate_accessibility_activation();
                let held = window
                    .read_with(cx, |root, _| {
                        (
                            root.resume_pending,
                            root.chats.values().map(Vec::len).sum::<usize>(),
                        )
                    })
                    .unwrap();
                // A competing same-history handoff must be ignored, not queued.
                window
                    .update(cx, |root, window, cx| {
                        root.open_sidebar_session(project.clone(), retry_row, window, cx);
                    })
                    .unwrap();
                let pending = window.read_with(cx, |root, _| root.resume_pending).unwrap();
                stream.write_all(b"G").unwrap();
                stream.read_exact(&mut signal).unwrap();
                worker.join().unwrap();
                assert_eq!(signal, [b'X']);
                assert!(
                    held.0 && pending,
                    "{mode} success released its slot before reap"
                );
                assert_eq!(
                    held.1,
                    usize::from(mode == "duplicate"),
                    "discarded result imported a chat or removed the existing history"
                );
                cx.run_until_parked();
                assert!(!window.read_with(cx, |root, _| root.resume_pending).unwrap());
                window.update(cx, |_, w, _| w.remove_window()).unwrap();
                cx.run_until_parked();
            }
        }
    }
}
