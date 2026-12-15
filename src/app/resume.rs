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
        cx.spawn_in(window, async move |this, cx| {
            let result = opening.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Navigation can cancel the request, but the slot belongs to
                // this worker until its result/owned child has been reaped.
                this.resume_pending = false;
                cx.notify();
                let Some(pending) = &mut this.sidebar_resume else {
                    return;
                };
                if !Arc::ptr_eq(&pending.cancelled, &token) {
                    return;
                }
                match result {
                    Ok(resumed) => {
                        let project = pending.project.clone();
                        this.sidebar_resume = None;
                        this.import_resumed(project, resumed, window, cx);
                    }
                    Err(()) => pending.failed = true,
                }
            });
        })
        .detach();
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
        cx.spawn_in(window, async move |this, cx| {
            let result = opening.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.resume_pending = false;
                cx.notify();
                let Some(chooser) = &mut this.resume_chooser else {
                    return;
                };
                if !Arc::ptr_eq(&chooser.cancelled, &token) {
                    return;
                }
                chooser.opening = false;
                let Ok(resumed) = result else {
                    chooser.open_error = true;
                    cx.notify();
                    return;
                };
                let project = chooser.project.clone();
                this.resume_chooser = None;
                this.import_resumed(project, resumed, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn import_resumed(
        &mut self,
        project: PathBuf,
        resumed: ResumeOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        if self.existing_resume(&saved, window, cx) {
            return;
        }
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
            .map(|(role, entry)| ChatMessage { role, entry })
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
        self.chats.entry(project.clone()).or_default().push(chat);
        self.select_chat(&project, id, cx);
        self.composer_focus.focus(window, cx);
    }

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
            .bg(rgb(0x1e1f22)).text_color(rgb(TEXT_PRIMARY))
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
                            .border_color(rgb(if index == chooser.cursor { TEXT_PRIMARY } else { 0x454851 }))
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
