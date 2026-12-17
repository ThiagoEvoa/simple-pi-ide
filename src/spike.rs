//! SPI-002 disposable spike workspace (dev-only).
//!
//! This module exists solely to validate that the GPUI workspace under SPI-002
//! behaves under load: a composer, a long transcript receiving scripted
//! events, and a large side-by-side diff with independent scroll regions.
//! Nothing here is wired into the production app (`src/main.rs`); it is a
//! spike, not a product feature, and must not be treated as production code.
//!
//! The scripted checks in [`tests`] drive the same public methods
//! (`SpikeWorkspace::new`, `Transcript::push_scripted_event`, ...) that the
//! `spike` binary uses, so what the checks exercise is the user-facing path.

use std::time::Duration;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Render, ScrollHandle, SharedString,
    Window, actions, div, prelude::*, rgb,
};

// Action used by keyboard-only focus navigation (tab moves focus between
// the transcript, the diff, and the composer).
actions!(
    spike_actions,
    [
        #[derive(Eq)]
        TabNext
    ]
);

/// Size of the scripted transcript event stream started by the spike binary.
pub const SCRIPTED_EVENT_COUNT: usize = 400;
/// Interval between scripted events in the spike binary's stream.
pub const SCRIPTED_EVENT_INTERVAL: Duration = Duration::from_millis(50);
/// Number of lines in the side-by-side diff fixture (each side).
pub const DIFF_LINE_COUNT: usize = 240;
/// Number of transcript events seeded before the scripted stream starts.
pub const INITIAL_EVENT_COUNT: usize = 120;

/// Message composer: a focusable text input that accumulates a draft from
/// keystrokes. Exposed publicly so the scripted checks can observe the draft.
pub struct Composer {
    focus_handle: FocusHandle,
    draft: String,
}

impl Composer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_index(3).tab_stop(true),
            draft: String::new(),
        }
    }

    #[must_use]
    pub const fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// Current draft text. Read by the scripted checks.
    #[must_use]
    pub fn draft(&self) -> &str {
        &self.draft
    }

    /// Takes (and clears) the draft; used by the Send path.
    pub fn take_draft(&mut self) -> String {
        std::mem::take(&mut self.draft)
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        // Ignore modified keystrokes (shortcuts, not text input).
        if keystroke.modifiers.platform || keystroke.modifiers.control || keystroke.modifiers.alt {
            return;
        }
        if keystroke.key == "backspace" {
            self.draft.pop();
        } else if let Some(ch) = &keystroke.key_char {
            self.draft.push_str(ch);
        } else {
            return;
        }
        cx.notify();
    }
}

impl Focusable for Composer {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Composer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus_handle = self.focus_handle.clone();
        let draft = if self.draft.is_empty() {
            "Type a message…".to_string()
        } else {
            self.draft.clone()
        };
        div()
            .id("spike-composer")
            .track_focus(&focus_handle)
            .key_context("SpikeComposer")
            .on_key_down(cx.listener(Self::on_key_down))
            .role(gpui::Role::MultilineTextInput)
            .aria_label("Message composer")
            .accessibility_id("spike.composer")
            .flex_1()
            .px_3()
            .py_2()
            .bg(rgb(0x0024_252A))
            .border_1()
            .border_color(rgb(0x003A_3B42))
            .rounded_sm()
            .focus(|style| style.border_color(rgb(0x004F_8CFF)))
            .text_sm()
            .text_color(rgb(0x00D7_DADE))
            .child(draft)
    }
}

/// Long transcript pane.
///
/// Receives events through the public [`Transcript::push_scripted_event`] path
/// (the scripted checks and the spike binary's timer both use it), renders them
/// as selectable lines, and owns its own [`ScrollHandle`] so scrolling here
/// never affects the diff.
pub struct Transcript {
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    lines: Vec<SharedString>,
    selected_line: Option<usize>,
}

impl Transcript {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_index(1).tab_stop(true),
            scroll_handle: ScrollHandle::new(),
            lines: Vec::new(),
            selected_line: None,
        }
    }

    #[must_use]
    pub const fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    #[must_use]
    pub const fn scroll_handle(&self) -> &ScrollHandle {
        &self.scroll_handle
    }

    /// Number of received events (read by the scripted checks).
    #[must_use]
    pub const fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Currently selected line index (set by clicking a line).
    #[must_use]
    pub const fn selected_line(&self) -> Option<usize> {
        self.selected_line
    }

    /// Public event path: appends one event to the transcript. Used by the
    /// scripted checks (interleaved with typing) and by the spike binary's
    /// scripted event stream.
    pub fn push_scripted_event(&mut self, text: impl Into<SharedString>) {
        self.lines.push(text.into());
    }

    /// Starts the real-time scripted event stream used by the spike binary.
    /// The scripted checks do not use this; they interleave typing and
    /// `push_scripted_event` directly so the timing is deterministic.
    pub fn start_scripted_stream(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |transcript, cx| {
            for index in 0..SCRIPTED_EVENT_COUNT {
                cx.background_executor()
                    .timer(SCRIPTED_EVENT_INTERVAL)
                    .await;
                transcript
                    .update(cx, |transcript, cx| {
                        transcript.push_scripted_event(SharedString::from(format!(
                            "event {index:04} — agent step completed (fixture payload)"
                        )));
                        cx.notify();
                    })
                    .ok();
            }
        })
        .detach();
    }
}

impl Focusable for Transcript {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Transcript {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus_handle = self.focus_handle.clone();
        let scroll_handle = self.scroll_handle.clone();
        let selected = self.selected_line;

        let lines: Vec<_> = self
            .lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let mut line_div = div()
                    .id(("spike-transcript-line", index))
                    .text_sm()
                    .text_color(rgb(0x00D7_DADE))
                    .py_1()
                    .px_2();
                line_div = with_debug_selector(line_div, line_debug_selector(index));
                if selected == Some(index) {
                    line_div = line_div.bg(rgb(0x002D_3348));
                }
                line_div
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.selected_line = Some(index);
                        cx.notify();
                    }))
                    .child(line.clone())
            })
            .collect();

        let container = div()
            .id("spike-transcript")
            .track_focus(&focus_handle)
            .key_context("SpikeTranscript")
            .role(gpui::Role::Log)
            .aria_label("Chat transcript")
            .accessibility_id("spike.transcript")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_scroll()
            .track_scroll(&scroll_handle)
            .children(lines);
        with_debug_selector(container, Some("spike.transcript"))
    }
}

/// Large side-by-side diff panel. Both sides are independent scroll regions
/// with their own [`ScrollHandle`]s, and neither shares a scroll state with
/// the transcript.
pub struct DiffPanel {
    focus_handle: FocusHandle,
    old_scroll: ScrollHandle,
    new_scroll: ScrollHandle,
    old_lines: Vec<SharedString>,
    new_lines: Vec<SharedString>,
}

impl DiffPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (old_lines, new_lines) = diff_fixture();
        Self {
            focus_handle: cx.focus_handle().tab_index(2).tab_stop(true),
            old_scroll: ScrollHandle::new(),
            new_scroll: ScrollHandle::new(),
            old_lines,
            new_lines,
        }
    }

    #[must_use]
    pub const fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    #[must_use]
    pub const fn old_scroll_handle(&self) -> &ScrollHandle {
        &self.old_scroll
    }

    #[must_use]
    pub const fn new_scroll_handle(&self) -> &ScrollHandle {
        &self.new_scroll
    }

    /// Number of fixture lines per side (read by the scripted checks).
    #[must_use]
    pub const fn line_count(&self) -> usize {
        self.old_lines.len()
    }
}

impl Focusable for DiffPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Deterministic side-by-side diff fixture: `DIFF_LINE_COUNT` lines where
/// every third line differs between the old and new sides.
fn diff_fixture() -> (Vec<SharedString>, Vec<SharedString>) {
    (0..DIFF_LINE_COUNT)
        .map(|index| {
            let old = SharedString::from(format!(
                "old {index:04} | fn sample_{index}() {{ /* stable */ }}"
            ));
            let new = if index % 3 == 0 {
                SharedString::from(format!(
                    "new {index:04} | fn sample_{index}() {{ /* changed */ }}"
                ))
            } else {
                old.clone()
            };
            (old, new)
        })
        .unzip()
}

impl Render for DiffPanel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let focus_handle = self.focus_handle.clone();
        let old_scroll = self.old_scroll.clone();
        let new_scroll = self.new_scroll.clone();

        let old_lines: Vec<_> = self
            .old_lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let mut line_div = div()
                    .id(("spike-diff-old-line", index))
                    .text_sm()
                    .py_1()
                    .px_2()
                    .text_color(rgb(0x00D7_DADE));
                line_div = with_debug_selector(
                    line_div,
                    if index == 0 {
                        Some("spike.diff.old.line.0")
                    } else {
                        None
                    },
                );
                if index % 3 == 0 {
                    line_div = line_div.bg(rgb(0x003A_2B2E));
                }
                line_div.child(line.clone())
            })
            .collect();

        let new_lines: Vec<_> = self
            .new_lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let mut line_div = div()
                    .id(("spike-diff-new-line", index))
                    .text_sm()
                    .py_1()
                    .px_2()
                    .text_color(rgb(0x00D7_DADE));
                line_div = with_debug_selector(
                    line_div,
                    if index == 0 {
                        Some("spike.diff.new.line.0")
                    } else {
                        None
                    },
                );
                if index % 3 == 0 {
                    line_div = line_div.bg(rgb(0x002B_3A2E));
                }
                line_div.child(line.clone())
            })
            .collect();

        let old_pane = div()
            .id("spike-diff-old")
            .role(gpui::Role::Document)
            .aria_label("Diff old side")
            .accessibility_id("spike.diff.old")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_scroll()
            .track_scroll(&old_scroll)
            .children(old_lines);
        let new_pane = div()
            .id("spike-diff-new")
            .role(gpui::Role::Document)
            .aria_label("Diff new side")
            .accessibility_id("spike.diff.new")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_scroll()
            .track_scroll(&new_scroll)
            .children(new_lines);

        div()
            .id("spike-diff")
            .track_focus(&focus_handle)
            .key_context("SpikeDiff")
            .flex()
            .flex_row()
            .flex_1()
            .gap_2()
            .child(with_debug_selector(old_pane, Some("spike.diff.old")))
            .child(with_debug_selector(new_pane, Some("spike.diff.new")))
    }
}

/// Root view of the spike workspace: transcript and diff side by side, with
/// the composer and Send button below. Owns the Tab focus-navigation action.
pub struct SpikeWorkspace {
    focus_handle: FocusHandle,
    composer: Entity<Composer>,
    transcript: Entity<Transcript>,
    diff: Entity<DiffPanel>,
}

impl SpikeWorkspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let composer = cx.new(Composer::new);
        let transcript = cx.new(Transcript::new);
        let diff = cx.new(DiffPanel::new);
        Self {
            focus_handle: cx.focus_handle(),
            composer,
            transcript,
            diff,
        }
    }

    #[must_use]
    pub const fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }

    #[must_use]
    pub const fn transcript(&self) -> &Entity<Transcript> {
        &self.transcript
    }

    #[must_use]
    pub const fn diff(&self) -> &Entity<DiffPanel> {
        &self.diff
    }

    /// Tab: move keyboard focus to the next tab stop (transcript -> diff ->
    /// composer -> ...). Bound to the `TabNext` action in the spike binary and
    /// in the scripted checks.
    // GPUI action listeners require the entity receiver even when focus is managed by the window.
    #[allow(clippy::unused_self)]
    fn on_tab_next(&mut self, _: &TabNext, window: &mut Window, cx: &mut Context<Self>) {
        window.focus_next(cx);
    }

    /// Send path: moves the composer draft into the transcript. Also used by
    /// the scripted checks through the Send button's click handler.
    fn on_send_draft(&self, _window: &mut Window, cx: &mut Context<Self>) {
        let draft = self
            .composer
            .update(cx, |composer, _| composer.take_draft());
        if draft.is_empty() {
            return;
        }
        self.transcript.update(cx, |transcript, cx| {
            transcript.push_scripted_event(SharedString::from(format!("draft> {draft}")));
            cx.notify();
        });
        cx.notify();
    }
}

impl Focusable for SpikeWorkspace {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SpikeWorkspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus_handle = self.focus_handle.clone();
        let composer = self.composer.clone();
        let transcript = self.transcript.clone();
        let diff = self.diff.clone();

        div()
            .id("spike-root")
            .track_focus(&focus_handle)
            .on_action(cx.listener(Self::on_tab_next))
            // NOTE: no `size_full()` here on purpose. gpui stretches a root
            // view to the window only while its size is `auto`
            // (`stretch_auto_size_to_fill`); an explicit 100% size makes the
            // root content-sized, which would let the panes grow to their
            // full content height and lose their scroll ranges.
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .bg(rgb(0x001E_1F22))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    // `overflow_hidden` keeps this row at the viewport height:
                    // as a flex item of the column root, its implicit
                    // `min-height: auto` would otherwise resolve to the panes'
                    // full content height and the panes would lose their
                    // scroll ranges (gpui's Style exposes no min-height).
                    .overflow_hidden()
                    .gap_2()
                    .child(transcript)
                    .child(diff),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .items_end()
                    .child(composer)
                    .child(
                        div()
                            .id("spike-send")
                            .role(gpui::Role::Button)
                            .aria_label("Send draft")
                            .accessibility_id("spike.send")
                            .px_4()
                            .py_2()
                            .bg(rgb(0x002E_5BFF))
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(rgb(0x00FF_FFFF))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_send_draft(window, cx);
                            }))
                            .child("Send"),
                    ),
            )
    }
}

// ---------------------------------------------------------------------------
// Debug plumbing
//
// gpui only compiles `debug_selector`/`debug_bounds` when the gpui crate
// itself is built with `debug_assertions` and its `test-support` feature, so
// call sites are gated with our own `#[cfg(test)]`. In non-test builds the
// helpers are no-ops and the production build stays free of test plumbing.
// ---------------------------------------------------------------------------

#[cfg(test)]
fn with_debug_selector<T: StatefulInteractiveElement>(
    element: T,
    selector: Option<&'static str>,
) -> T {
    match selector {
        Some(selector) => element.debug_selector(move || selector.to_string()),
        None => element,
    }
}

#[cfg(not(test))]
const fn with_debug_selector<T: StatefulInteractiveElement>(
    element: T,
    _selector: Option<&'static str>,
) -> T {
    element
}

/// Stable debug selectors for the first lines of each region, so the scripted
/// checks can click/scroll deterministic targets without depending on layout.
const fn line_debug_selector(index: usize) -> Option<&'static str> {
    match index {
        0 => Some("spike.transcript.line.0"),
        1 => Some("spike.transcript.line.1"),
        2 => Some("spike.transcript.line.2"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        KeyBinding, Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase,
        VisualTestContext, px,
    };

    use super::*;

    /// Builds the workspace in a `VisualTestContext` with the same key binding
    /// the spike binary installs, and focuses the composer through the same
    /// public path the binary uses at startup.
    fn setup(cx: &mut TestAppContext) -> (Entity<SpikeWorkspace>, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.bind_keys([KeyBinding::new("tab", TabNext, None)]);
        });
        let (workspace, cx) = cx.add_window_view(|_window, cx| SpikeWorkspace::new(cx));
        let composer_handle = workspace.read_with(cx, |workspace, cx| {
            workspace
                .composer()
                .read_with(cx, |composer, _| composer.focus_handle().clone())
        });
        cx.update(|window, cx| composer_handle.focus(window, cx));
        (workspace, cx)
    }

    /// Reads observable state through the same public accessors the checks
    /// document, so the assertions exercise the user-facing API surface.
    fn draft_of(workspace: &Entity<SpikeWorkspace>, cx: &VisualTestContext) -> String {
        workspace.read_with(cx, |w, cx| {
            w.composer()
                .read_with(cx, |composer, _| composer.draft().to_string())
        })
    }

    fn transcript_lines(workspace: &Entity<SpikeWorkspace>, cx: &VisualTestContext) -> usize {
        workspace.read_with(cx, |w, cx| {
            w.transcript()
                .read_with(cx, |transcript, _| transcript.line_count())
        })
    }

    fn transcript_selected(
        workspace: &Entity<SpikeWorkspace>,
        cx: &VisualTestContext,
    ) -> Option<usize> {
        workspace.read_with(cx, |w, cx| {
            w.transcript()
                .read_with(cx, |transcript, _| transcript.selected_line())
        })
    }

    fn transcript_offset(
        workspace: &Entity<SpikeWorkspace>,
        cx: &VisualTestContext,
    ) -> gpui::Point<gpui::Pixels> {
        workspace.read_with(cx, |w, cx| {
            w.transcript()
                .read_with(cx, |transcript, _| transcript.scroll_handle().offset())
        })
    }

    fn diff_lines(workspace: &Entity<SpikeWorkspace>, cx: &VisualTestContext) -> usize {
        workspace.read_with(cx, |w, cx| {
            w.diff().read_with(cx, |diff, _| diff.line_count())
        })
    }

    fn diff_new_offset(
        workspace: &Entity<SpikeWorkspace>,
        cx: &VisualTestContext,
    ) -> gpui::Point<gpui::Pixels> {
        workspace.read_with(cx, |w, cx| {
            w.diff()
                .read_with(cx, |diff, _| diff.new_scroll_handle().offset())
        })
    }

    fn pane_handles(
        workspace: &Entity<SpikeWorkspace>,
        cx: &VisualTestContext,
    ) -> (FocusHandle, FocusHandle, FocusHandle) {
        workspace.read_with(cx, |w, cx| {
            (
                w.composer()
                    .read_with(cx, |composer, _| composer.focus_handle().clone()),
                w.transcript()
                    .read_with(cx, |transcript, _| transcript.focus_handle().clone()),
                w.diff()
                    .read_with(cx, |diff, _| diff.focus_handle().clone()),
            )
        })
    }

    /// Pushes `count` scripted events through the same public path the spike
    /// binary's timer uses.
    fn push_scripted_events(
        workspace: &Entity<SpikeWorkspace>,
        cx: &mut VisualTestContext,
        count: usize,
    ) {
        for index in 0..count {
            workspace.update(cx, |workspace, cx| {
                workspace.transcript().update(cx, |transcript, cx| {
                    transcript.push_scripted_event(SharedString::from(format!(
                        "event {index:04} — scripted fixture payload"
                    )));
                    cx.notify();
                });
            });
        }
    }

    /// Scrolls over the region with the given debug selector.
    ///
    /// NOTE: for a scroll container, gpui's debug bounds report the full
    /// content size (not the viewport), so `center()` can fall outside the
    /// window. Both regions start at scroll offset 0 in these checks, so a
    /// point near the content's top-left origin is inside the viewport.
    fn scroll_at(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} bounds must be recorded"));
        let position = bounds.origin + gpui::point(px(100.0), px(100.0));
        cx.simulate_event(ScrollEvent {
            position,
            // Negative y scrolls down (gpui clamps the offset to [-max, 0],
            // so a positive delta would clamp back to zero).
            delta: ScrollDelta::Pixels(gpui::point(px(0.0), px(-240.0))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
    }

    /// Acceptance: no lost input. A draft typed into the composer must survive
    /// scripted transcript events interleaved with edits (backspace, more
    /// typing), with every event delivered.
    #[gpui::test]
    // Keep GPUI’s async test executor and teardown behavior even without an explicit await.
    #[allow(clippy::unused_async)]
    async fn draft_input_survives_interleaved_events_and_edits(cx: &mut TestAppContext) {
        let (workspace, cx) = setup(cx);

        cx.simulate_input("fix:");
        assert_eq!(
            draft_of(&workspace, cx),
            "fix:",
            "composer must receive typed input"
        );

        let events_before = transcript_lines(&workspace, cx);
        push_scripted_events(&workspace, cx, 25);

        cx.simulate_keystrokes("backspace backspace backspace backspace");
        cx.simulate_input("rebase");
        push_scripted_events(&workspace, cx, 25);

        assert_eq!(
            draft_of(&workspace, cx),
            "rebase",
            "draft must survive scripted events and edits without lost input"
        );
        assert_eq!(
            transcript_lines(&workspace, cx),
            events_before + 50,
            "every scripted event must be delivered"
        );
    }

    /// Acceptance: independent chat and diff scroll. Scrolling over the
    /// transcript region changes only the transcript's scroll offset; scrolling
    /// over the diff region changes only the diff's offset.
    #[gpui::test]
    // Keep GPUI’s async test executor and teardown behavior even without an explicit await.
    #[allow(clippy::unused_async)]
    async fn transcript_and_diff_scroll_independently(cx: &mut TestAppContext) {
        let (workspace, cx) = setup(cx);

        push_scripted_events(&workspace, cx, SCRIPTED_EVENT_COUNT);
        assert_eq!(transcript_lines(&workspace, cx), SCRIPTED_EVENT_COUNT);
        assert_eq!(diff_lines(&workspace, cx), DIFF_LINE_COUNT);

        let transcript_before = transcript_offset(&workspace, cx);
        let diff_before = diff_new_offset(&workspace, cx);

        scroll_at(cx, "spike.transcript");

        let transcript_after = transcript_offset(&workspace, cx);
        let diff_mid = diff_new_offset(&workspace, cx);
        assert_ne!(
            transcript_after, transcript_before,
            "transcript must scroll when scrolled over"
        );
        assert_eq!(
            diff_mid, diff_before,
            "diff must not scroll when the transcript scrolls"
        );

        scroll_at(cx, "spike.diff.new");

        let transcript_final = transcript_offset(&workspace, cx);
        let diff_final = diff_new_offset(&workspace, cx);
        assert_eq!(
            transcript_final, transcript_after,
            "transcript must not scroll when the diff scrolls"
        );
        assert_ne!(
            diff_final, diff_before,
            "diff must scroll when scrolled over"
        );
    }

    /// Acceptance: select visible text. Clicking a visible transcript line
    /// selects it (the selection is observed through the public
    /// `selected_line()` path).
    #[gpui::test]
    // Keep GPUI’s async test executor and teardown behavior even without an explicit await.
    #[allow(clippy::unused_async)]
    async fn clicking_a_visible_transcript_line_selects_it(cx: &mut TestAppContext) {
        let (workspace, cx) = setup(cx);
        push_scripted_events(&workspace, cx, 25);

        assert_eq!(
            transcript_selected(&workspace, cx),
            None,
            "nothing is selected before the click"
        );

        let bounds = cx
            .debug_bounds("spike.transcript.line.1")
            .expect("transcript line bounds must be recorded");
        // `Bounds::center()` is already absolute (origin + size/2).
        let center = bounds.center();
        cx.simulate_click(center, Modifiers::default());

        assert_eq!(
            transcript_selected(&workspace, cx),
            Some(1),
            "clicking a visible line must select it"
        );
    }

    /// Acceptance: keyboard focus navigation. Tab cycles focus between the
    /// transcript, the diff, and the composer, and input routes only to the
    /// focused element.
    #[gpui::test]
    // Keep GPUI’s async test executor and teardown behavior even without an explicit await.
    #[allow(clippy::unused_async)]
    async fn keyboard_focus_cycles_panes_and_routes_input(cx: &mut TestAppContext) {
        let (workspace, cx) = setup(cx);

        let (composer_handle, transcript_handle, diff_handle) = pane_handles(&workspace, cx);

        // setup() focused the composer; typing reaches it.
        cx.simulate_input("alpha");
        assert_eq!(draft_of(&workspace, cx), "alpha");

        // Tab -> transcript.
        cx.simulate_keystrokes("tab");
        assert_eq!(
            cx.update(|window, cx| window.focused(cx)),
            Some(transcript_handle),
            "tab must move focus to the transcript"
        );

        // Typing while the transcript is focused must not reach the composer.
        cx.simulate_input("beta");
        assert_eq!(
            draft_of(&workspace, cx),
            "alpha",
            "input must not route to an unfocused composer"
        );

        // Tab -> diff.
        cx.simulate_keystrokes("tab");
        assert_eq!(
            cx.update(|window, cx| window.focused(cx)),
            Some(diff_handle),
            "tab must move focus to the diff"
        );

        // Tab -> back to the composer.
        cx.simulate_keystrokes("tab");
        assert_eq!(
            cx.update(|window, cx| window.focused(cx)),
            Some(composer_handle),
            "tab must cycle focus back to the composer"
        );

        cx.simulate_input("gamma");
        assert_eq!(
            draft_of(&workspace, cx),
            "alphagamma",
            "composer must receive input again after the focus cycle"
        );
    }

    /// Accessibility smoke check: a screen-reader-style accessibility
    /// activation must not break rendering or input. NOTE: this exercises
    /// gpui's test-platform accessibility activation path only; real `VoiceOver`
    /// navigation and composer/pane operation is a manual check on macOS and
    /// is reported separately (see the PR description).
    #[gpui::test]
    // Keep GPUI’s async test executor and teardown behavior even without an explicit await.
    #[allow(clippy::unused_async)]
    async fn accessibility_activation_smoke(cx: &mut TestAppContext) {
        let (workspace, cx) = setup(cx);

        cx.simulate_accessibility_activation();

        let composer_handle = workspace.read_with(cx, |w, cx| {
            w.composer()
                .read_with(cx, |composer, _| composer.focus_handle().clone())
        });
        cx.update(|window, cx| composer_handle.focus(window, cx));
        cx.simulate_input("after-a11y");
        assert_eq!(
            draft_of(&workspace, cx),
            "after-a11y",
            "input must still work after an accessibility activation"
        );
    }
}
