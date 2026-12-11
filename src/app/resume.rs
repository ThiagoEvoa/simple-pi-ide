//! Project-scoped discovery only (SPI-030). Opening a session is SPI-031.
use super::*;
use crate::pi::{CATALOG_FAILURE, SavedSession};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct ResumeChooser {
    project: PathBuf,
    name: SharedString,
    rows: Option<Result<Vec<SavedSession>, ()>>,
    cancelled: Arc<AtomicBool>,
    scroll: gpui::ScrollHandle,
    pub(super) focus: FocusHandle,
}

impl Drop for ResumeChooser {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl RootView {
    pub(super) fn show_resume(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.selected_project() else {
            return;
        };
        let chooser = ResumeChooser {
            project: project.path.clone(),
            name: project.name.clone(),
            rows: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            scroll: gpui::ScrollHandle::new(),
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
                    chooser.rows = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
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
            .child(text!("Listing only. Session opening is not available yet. No sessions are opened or added to the sidebar."))
            .child(text!("Before a future handoff, close the session in Pi CLI. Pi cannot reliably detect another writer."))
            .child(div().id("resume-session-list").role(gpui::Role::List)
                .aria_label("Associated Pi sessions").tab_index(0).tab_stop(true)
                .debug_selector(|| "resume-session-list".to_owned())
                .flex_1().min_h_0().overflow_y_scroll().track_scroll(&chooser.scroll)
                .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    let Some(chooser) = &this.resume_chooser else { return; };
                    let scroll = &chooser.scroll;
                    let mut offset = scroll.offset();
                    match event.keystroke.key.as_str() {
                        "up" => offset.y += px(32.), "down" => offset.y -= px(32.),
                        "pageup" => offset.y += scroll.bounds().size.height,
                        "pagedown" => offset.y -= scroll.bounds().size.height,
                        "home" => offset.y = px(0.), "end" => offset.y = -scroll.max_offset().y,
                        _ => return,
                    }
                    offset.y = offset.y.clamp(-scroll.max_offset().y, px(0.));
                    scroll.set_offset(offset);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(match &chooser.rows {
                    None => div().child(text!("Listing Pi sessions…")).into_any_element(),
                    Some(Err(())) => div().child(text!(CATALOG_FAILURE)).into_any_element(),
                    Some(Ok(rows)) if rows.is_empty() => div().child(text!("No Pi sessions associated with this project.")).into_any_element(),
                    Some(Ok(rows)) => div().flex().flex_col().gap_3().children(rows.iter().enumerate().map(|(index, row)| {
                        div().id(format!("resume-session-{index}")).role(gpui::Role::ListItem)
                            .debug_selector(move || format!("resume-session-{index}"))
                            .flex_none().flex().flex_col().gap_1().p_2().border_1().border_color(rgb(0x454851))
                            .child(text!(row.title.clone()))
                            .child(text!(if row.associated { "Saved IDE association" } else { "Pi session" }))
                            .child(text!(format!("Session: {}", row.id)))
                            .child(text!(format!("Working folder: {}", row.cwd.display())))
                            .child(text!(format!("{} messages · Updated {}", row.messages, row.modified)))
                            .child(text!(format!("History: {}", row.path.display())))
                    })).into_any_element(),
                }))
            .child(div().flex().gap_4()
                .when(matches!(chooser.rows, Some(Err(()))), |v| v.child(div()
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
