//! Production app shell (SPI-008, SPI-009): the root view and the window
//! open path.
//!
//! This module owns the same user-facing action path the `simple-pi-ide`
//! binary launches: opening the single IDE window with its project sidebar
//! and empty workspace. It lives in the library so the behavior-test runner
//! (`tests/behavior.rs`) can drive the identical path through gpui's
//! `TestAppContext` instead of duplicating the view or the open sequence.
//! The binary keeps the launch behavior unchanged: open the window, activate
//! the app, and quit when the last window closes.
//!
//! SPI-009 adds the sidebar's "Add Project" action: it invokes the system
//! folder picker ([`App::prompt_for_paths`], which the gpui macOS platform
//! implements with `NSOpenPanel`) for one existing directory, shows the
//! chosen directory's basename as a sidebar entry, inserts nothing when the
//! picker is cancelled, and selects the existing project when the same
//! directory is picked again instead of creating an indistinguishable
//! duplicate. The project list is in-memory view state; persisting and
//! restoring it across restarts is SPI-010.
//!
//! The sidebar/workspace text uses the [`text!`] macro rather than a bare
//! string child. gpui only emits an accessibility node for an element that
//! carries both an [`ElementId`] and an accessibility role, and `text!`
//! supplies both (a `Label` role) while rendering through the identical
//! `TextLayout` machinery as a bare string. This makes the user-visible
//! empty state and the project entries observable to screen readers and to
//! the behavior-test runner's accessibility-tree assertions, without changing
//! what is drawn. Each project entry carries a unique [`ElementId`] so every
//! row keeps its own accessibility node.

use gpui::{
    App, Bounds, Context, ElementId, PathPromptOptions, Render, SharedString, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size, text,
};
use std::path::{Path, PathBuf};

/// Window title shown in the macOS titlebar.
pub const WINDOW_TITLE: &str = "Simple Pi IDE";

/// A project added through the system folder picker (SPI-009).
///
/// The project list is in-memory view state: persisting and restoring it
/// across restarts is SPI-010, so this card only holds the chosen directory
/// and its display name.
pub struct Project {
    /// Canonicalized absolute path of the chosen directory.
    path: PathBuf,
    /// Display name of the directory (its basename).
    name: SharedString,
}

impl Project {
    /// The project's directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The project's display name (the directory's basename).
    pub fn name(&self) -> &SharedString {
        &self.name
    }
}

/// Root view of the single IDE window: the project sidebar on the left and
/// an empty chat workspace on the right.
///
/// The project list and the selection are in-memory view state (SPI-009).
#[derive(Default)]
pub struct RootView {
    projects: Vec<Project>,
    selected: Option<usize>,
}

impl RootView {
    /// The projects added through the folder picker, in the order they were
    /// added.
    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    /// The currently selected project, or `None` when nothing is selected.
    pub fn selected_project(&self) -> Option<&Project> {
        self.selected.and_then(|ix| self.projects.get(ix))
    }

    /// Invokes the system folder picker for one existing directory.
    ///
    /// This is the same user-facing action path the sidebar's "Add Project"
    /// button uses. When the picker resolves:
    /// - cancel (`None`) inserts nothing;
    /// - a chosen directory that is already in the list selects the existing
    ///   project instead of inserting an indistinguishable duplicate;
    /// - any other directory is inserted under its basename and selected.
    pub fn add_project(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a project folder".into()),
        });
        cx.spawn(async move |this, cx| {
            // The receiver resolves to `Result<Result<Option<Vec<PathBuf>>>, _>`:
            // a receive error, a cancellation (`None`), or an empty selection
            // all mean there is no project to insert.
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |view, cx| {
                    view.insert_or_select_project(path, cx);
                });
            }
        })
        .detach();
    }

    /// Adds the chosen directory as a project, or selects the existing
    /// project when the same directory is picked again.
    fn insert_or_select_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // Canonicalize so equivalent paths (symlinks, trailing slashes)
        // resolve to the same project; keep the given path when
        // canonicalization fails.
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        if let Some(ix) = self
            .projects
            .iter()
            .position(|project| project.path == path)
        {
            // Already in the list: select the existing project instead of
            // creating an indistinguishable duplicate.
            self.selected = Some(ix);
        } else {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            self.projects.push(Project {
                path,
                name: name.into(),
            });
            self.selected = Some(self.projects.len() - 1);
        }
        cx.notify();
    }

    /// Sidebar entries for the added projects. The selected entry is
    /// highlighted; each entry's text carries a unique [`ElementId`] so every
    /// row keeps its own accessibility node. The list is append-only in this
    /// card's scope, so the index is a stable per-run identifier.
    fn project_entries(&self) -> impl Iterator<Item = gpui::Div> + '_ {
        self.projects.iter().enumerate().map(|(ix, project)| {
            let mut entry = div().px_2().py_1().rounded_sm();
            if self.selected == Some(ix) {
                entry = entry.bg(rgb(0x33343a));
            }
            entry.child(text!(project.name.clone()).with_id(ElementId::Integer(ix as u64)))
        })
    }
}

impl Render for RootView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(0x1e1f22))
            .child(
                // Sidebar: the project list (SPI-009) and the Add Project
                // action.
                div()
                    .w(px(260.0))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .bg(rgb(0x24252a))
                    .border_r_1()
                    .border_color(rgb(0x33343a))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(0x9ca0a8))
                            .child(text!("Projects")),
                    )
                    .child(
                        // "Add Project" action: opens the system folder picker
                        // for one existing directory. `.id(..)` makes the div
                        // stateful so the fluent `on_click` is available.
                        div()
                            .cursor_pointer()
                            .text_sm()
                            .text_color(rgb(0x9ca0a8))
                            .child(text!("Add Project"))
                            .id("add-project")
                            .on_click(cx.listener(|this, _, _window, cx| this.add_project(cx))),
                    )
                    .child(if self.projects.is_empty() {
                        div()
                            .text_sm()
                            .text_color(rgb(0x6b7078))
                            .child(text!("No projects yet"))
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(self.project_entries())
                    }),
            )
            .child(
                // Empty workspace: no chat is selected at startup.
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .text_color(rgb(0x9ca0a8))
                            .child(text!("No chat selected")),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(0x6b7078))
                            .child(text!("Open a project to start a chat")),
                    ),
            )
    }
}

/// Opens the single IDE window through the production path.
///
/// Returns the gpui task that resolves to the window handle; the binary
/// detaches it and logs errors, exactly as the inline launch code did
/// before this module existed.
pub fn open_main_window(cx: &mut App) -> gpui::Task<gpui::Result<gpui::WindowHandle<RootView>>> {
    let bounds = Bounds::centered(None, size(px(960.0), px(640.0)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |_, cx| cx.new(|_| RootView::default()),
    )
}
