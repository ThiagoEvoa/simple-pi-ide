//! Production app shell (SPI-008, SPI-009, SPI-010): the root view and the
//! window open path.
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
//! duplicate.
//!
//! SPI-010 persists the project list in app-local state and restores it on
//! launch. The original SPI-011 metadata-only hook preserves external state;
//! the sidebar's confirmed project-deletion flow now also discards its drafts
//! and moves its saved Pi histories to Trash, retaining working directories:
//!
//! - The app-local state directory follows the macOS convention
//!   `~/Library/Application Support/simple-pi-ide/` (the app has no bundle
//!   identifier yet, so the product name is the directory name). The project
//!   list is stored as `projects.json`, a versioned envelope containing
//!   `{ "path", "name" }` records in sidebar order (legacy arrays still load).
//! - Mutations submit coherent snapshots to one background revision-aware
//!   owner. Pending/failed changes are not promised durable; Retry retains the
//!   latest intent. Quit waits for acknowledgment or keeps recovery open.
//!   A synced temporary file is atomically renamed over the state file, so a
//!   failed publish preserves the previous complete state.
//! - On launch the restored list is shown with **nothing selected**: the
//!   selection is runtime state, and launching must never reopen a selected
//!   chat (spec P1.3). A missing state file starts an empty list; a
//!   malformed entry is skipped with a warning; unreadable/unsupported files
//!   and unknown fields protect the original from writes until repair/restart.
//! - [`open_main_window_with_state_dir`] exposes the state directory as a
//!   parameter so the behavior tests inject a disposable directory and
//!   never read or write the real app state.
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

use crate::pi::{
    PiChecks, PiLaunch, PiModel, PiSelections, PiSession, Readiness, StopControl, StopOutcome,
    ToolStatus, TranscriptEntry, TurnError,
};
use crate::worktree::WorkingContext;
use futures::StreamExt;
use gpui::{
    App, Bounds, Context, Div, ElementId, ElementInputHandler, EntityInputHandler, FocusHandle,
    Focusable, PathPromptOptions, Render, SharedString, TitlebarOptions, UTF16Selection, Window,
    WindowBounds, WindowOptions, canvas, div, prelude::*, px, rgb, size, text,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use unicode_segmentation::UnicodeSegmentation;

// GPUI supplies text insertion, but editing/selection commands belong to the
// application (see GPUI 0.3's input example). Restrict them to the composer.
gpui::actions!(
    composer,
    [
        #[derive(Eq)]
        Backspace,
        #[derive(Eq)]
        Delete,
        #[derive(Eq)]
        Left,
        #[derive(Eq)]
        Right,
        #[derive(Eq)]
        SelectLeft,
        #[derive(Eq)]
        SelectRight,
        #[derive(Eq)]
        SelectAll,
        #[derive(Eq)]
        HoldDraft,
        #[derive(Eq)]
        SendPrompt,
        #[derive(Eq)]
        InsertNewline,
        #[derive(Eq)]
        CopyDraft,
        #[derive(Eq)]
        CutDraft,
        #[derive(Eq)]
        PasteDraft,
        #[derive(Eq)]
        Up,
        #[derive(Eq)]
        Down,
        #[derive(Eq)]
        SelectUp,
        #[derive(Eq)]
        SelectDown,
        #[derive(Eq)]
        SlashUp,
        #[derive(Eq)]
        SlashDown,
        #[derive(Eq)]
        SlashHome,
        #[derive(Eq)]
        SlashEnd,
        #[derive(Eq)]
        SlashActivate,
        #[derive(Eq)]
        SlashDismiss,
        #[derive(Eq)]
        SlashOpen,
        #[derive(Eq)]
        InspectPiChoices,
        #[derive(Eq)]
        CancelSettingsPicker,
        #[derive(Eq)]
        PickerConfirm,
        #[derive(Eq)]
        PickerUp,
        #[derive(Eq)]
        PickerDown,
        #[derive(Eq)]
        PickerHome,
        #[derive(Eq)]
        PickerEnd,
        #[derive(Eq)]
        StopRun,
        #[derive(Eq)]
        FocusNext,
        #[derive(Eq)]
        FocusPrevious,
        #[derive(Eq)]
        ToolUp,
        #[derive(Eq)]
        ToolDown,
        #[derive(Eq)]
        ToolLeft,
        #[derive(Eq)]
        ToolRight,
        #[derive(Eq)]
        ToolPageUp,
        #[derive(Eq)]
        ToolPageDown,
        #[derive(Eq)]
        ToolHome,
        #[derive(Eq)]
        ToolEnd,
        #[derive(Eq)]
        CloseFilePane
    ]
);
mod attachments;
mod chat_runtime;
mod compact;
mod copy;
mod files;
mod fork;
mod persistence;
mod project_persistence;
mod quit;
mod rename;
mod resume;
mod session_info;
mod slash;
mod state_writer;
mod timestamps;
mod trash;
mod tree;
use quit::{Quit, QuitDialog};

/// Install the macOS pre-termination veto before accepting user actions.
/// GPUI's will-quit hook alone cannot cancel a Dock/OS quit request.
#[cfg(target_os = "macos")]
pub fn install_native_quit_handler(cx: &App) {
    quit::native::install(cx);
}

// Keep session discovery available without a redundant sidebar entry.
gpui::actions!(
    sessions,
    [
        #[derive(Eq)]
        BrowseSavedSessions
    ]
);

struct ComposerKeyBindings;
impl gpui::Global for ComposerKeyBindings {}

/// Window title shown in the macOS titlebar.
pub const WINDOW_TITLE: &str = "Simple Pi IDE";

/// The app-local state file name inside the state directory (SPI-010).
const STATE_FILE_NAME: &str = "projects.json";

/// The bin icon drawn at the end of each sidebar project row (vendored from
/// the user-supplied trash-can-outline.svg); GPUI tints it with the element's
/// text color.
const TRASH_ICON_SVG: &[u8] = include_bytes!("../assets/trash-can-outline.svg");

/// User-supplied disclosure icons for the project's session list.
const CHEVRON_RIGHT_ICON_SVG: &[u8] = include_bytes!("../assets/chevron-right.svg");
const CHEVRON_DOWN_ICON_SVG: &[u8] = include_bytes!("../assets/chevron-down.svg");

/// The plus icon drawn beside the sidebar's "Projects" header as the Add
/// Project action (vendored from the user-supplied plus.svg); GPUI tints it
/// with the element's text color.
const PLUS_ICON_SVG: &[u8] = include_bytes!("../assets/plus.svg");

/// User-supplied folder icon for opening the session working directory.
const FOLDER_ICON_SVG: &[u8] = include_bytes!("../assets/folder-outline.svg");

/// User-supplied file outline icon for the composer's attachment indicator
/// (vendored from the user-supplied file-outline.svg); GPUI tints it with the
/// element's text color.
const FILE_OUTLINE_ICON_SVG: &[u8] = include_bytes!("../assets/file-outline.svg");

/// User-supplied close icon for removing one attached file from the name
/// list; GPUI tints it with the element's text color.
const CLOSE_ICON_SVG: &[u8] = include_bytes!("../assets/close.svg");

/// User-supplied stop icon embedded in the binary for the active-run control.
const STOP_ICON_SVG: &[u8] = include_bytes!("../assets/stop-circle.svg");

/// WhatsApp-style "Pi is working" glyph (vendored from the user-supplied
/// message-processing-outline.svg); GPUI tints it with the element's text
/// color and pulses it while the selected chat is busy.
const MESSAGE_PROCESSING_ICON_SVG: &[u8] =
    include_bytes!("../assets/message-processing-outline.svg");

/// Busy spinner glyph (vendored from the user-supplied loading.svg): a single
/// arc that GPUI tints with the element's text color and rotates continuously
/// in place of literal "Running" text while work is active.
const LOADING_SPINNER_ICON_SVG: &[u8] = include_bytes!("../assets/loading.svg");

/// The pencil icon drawn as the chat header's Rename chat action (vendored
/// from the user-supplied pencil.svg); GPUI tints it with the element's text
/// color, so the disabled state dims it like the other controls.
const PENCIL_ICON_SVG: &[u8] = include_bytes!("../assets/pencil.svg");

// Current dark-shell palette. GPUI itself supplies no application theme;
// required labels must not fall back to its default black foreground.
const TEXT_PRIMARY: u32 = 0x00d7_dade;
const TEXT_SECONDARY: u32 = 0x009c_a0a8;
/// Shared by the focused chat composer and active sidebar session.
const ACCENT_BLUE: u32 = 0x004f_8cff;
/// Dimmer than `TEXT_SECONDARY`: marks a control that is present but currently
/// unavailable (e.g. Rename/Delete on an unsent chat).
const TEXT_DISABLED: u32 = 0x0062_666e;
/// Quieter than `TEXT_SECONDARY`: transient guidance and status hints (e.g. the
/// sidebar's busy spinner tint and the transcript clock labels) that must stay
/// readable without drawing the eye.
const TEXT_QUIET: u32 = 0x006b_7078;

/// The app-local state directory (SPI-010).
///
/// Follows the macOS application-support convention
/// (`~/Library/Application Support/<product>/`). The app is not bundled and
/// has no bundle identifier yet, so the product name is the directory name.
/// When the home directory cannot be determined, state falls back to a
/// subdirectory of the system temp directory so the app keeps working.
fn app_state_dir() -> PathBuf {
    std::env::var_os("HOME").map_or_else(
        || std::env::temp_dir().join("simple-pi-ide"),
        |home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("simple-pi-ide")
        },
    )
}

/// The path of the persisted project list inside `state_dir`.
fn state_file_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STATE_FILE_NAME)
}

/// Decode disk records before allocating any UI state. Diagnostics distinguish
/// a fresh install from an unreadable/protected store; saves recheck protection.
fn load_projects(state_dir: &Path) -> (Vec<Project>, bool, Option<String>) {
    let loaded = crate::local_state::load_projects(&state_file_path(state_dir));
    let warning = (!loaded.warnings.is_empty()).then(|| loaded.warnings.join("; "));
    for warning in &loaded.warnings {
        eprintln!("simple-pi-ide: {warning}");
    }
    let restore_failed = !loaded.writable;
    let records = loaded
        .records
        .into_iter()
        .map(|record| Project {
            path: PathBuf::from(record.path),
            name: record.name.into(),
        })
        .collect();
    (records, restore_failed, warning)
}

/// A project added through the system folder picker (SPI-009).
///
/// The list is persisted in app-local state and restored on launch
/// (SPI-010); each entry holds the chosen directory and its display name.
pub struct Project {
    /// Canonicalized absolute path of the chosen directory.
    path: PathBuf,
    /// Display name of the directory (its basename).
    name: SharedString,
}

impl Project {
    /// The project's directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The project's display name (the directory's basename).
    #[must_use]
    pub const fn name(&self) -> &SharedString {
        &self.name
    }

    /// Whether the saved project directory currently exists.
    ///
    /// This is checked against the filesystem whenever the view renders so a
    /// directory moved while the app is open cannot remain launchable based
    /// on stale availability state.
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.path.is_absolute() && self.path.is_dir()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarGroup {
    Chat,
    Project(usize),
}

impl std::fmt::Display for SidebarGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Chat => f.write_str("chat"),
            Self::Project(index) => write!(f, "{index}"),
        }
    }
}

/// Root view of the single IDE window: the project sidebar on the left and
/// an empty chat workspace on the right.
///
/// The project list is persisted in the app-local state directory
/// (`state_dir`) and restored on launch (SPI-010). The selection is runtime
/// state: a restored list is shown with nothing selected, and launching
/// never reopens a selected chat.
// These flags track independent UI, restore, and shutdown conditions; collapsing them into
// a single state machine would change established lifecycle behavior.
#[allow(clippy::struct_excessive_bools)]
pub struct RootView {
    projects: Vec<Project>,
    // Latch failed/incompatible startup loads until restart; a repaired file
    // must not be overwritten from this session's incomplete project list.
    project_restore_failed: bool,
    project_load_warning: Option<String>,
    project_writer: Arc<state_writer::ProjectWriter>,
    project_save_status: project_persistence::ProjectSaveStatus,
    project_save_generation: u64,
    pending_project_removals: HashSet<PathBuf>,
    // A permanent sidebar group, not an entry in the user's project list.
    chat_group: Project,
    // Runtime-only, keyed by path so removing another project cannot shift it.
    collapsed_groups: HashSet<PathBuf>,
    selected: Option<SidebarGroup>,
    state_dir: PathBuf,
    chats: HashMap<PathBuf, Vec<Chat>>,
    saved_sidebar: HashMap<PathBuf, Result<Vec<crate::pi::SavedSession>, ()>>,
    draft_bytes: persistence::DraftBytes,
    selected_chat: Option<(PathBuf, u64)>,
    // Runtime-only navigation memory; drafts never move between projects.
    last_selected_chat: HashMap<PathBuf, u64>,
    next_chat_id: u64,
    composer_focus: gpui::FocusHandle,
    workspace_focus: gpui::FocusHandle,
    composer_selection: std::ops::Range<usize>,
    composer_selection_reversed: bool,
    composer_marked_range: Option<std::ops::Range<usize>>,
    composer_selection_anchor: Option<usize>,
    pi_launch: PiLaunch,
    pi_checks: PiChecks,
    _pi_lifecycle: [gpui::Subscription; 2],
    quit_dialog: Option<QuitDialog>,
    resume_chooser: Option<resume::ResumeChooser>,
    resume_pending: bool,
    sidebar_resume: Option<resume::SidebarResume>,
    // SPI-033: the chat header's inline rename draft, targeted at one saved
    // session. Blur or navigating away discards it unless a save is pending;
    // a pending save always settles and reports through this edit or, when the
    // draft was already discarded, the affected chat's session notice.
    rename_edit: Option<rename::RenameEdit>,
    session_info_dialog: Option<session_info::SessionInfoDialog>,
    // SPI-044: the graphical selector over Pi's validated session tree.
    tree_dialog: Option<tree::TreeDialog>,
    // SPI-045: the graphical fork selector over Pi's user-message fork points.
    fork_dialog: Option<fork::ForkDialog>,
    compact_dialog: Option<compact::CompactDialog>,
    delete_dialog: Option<trash::DeleteDialog>,
    quit_generation: u64,
    quit_focus: FocusHandle,
    composer_layout: Option<(Bounds<gpui::Pixels>, gpui::Font, gpui::Pixels, gpui::Pixels)>,
    // The composer text area grows with the draft to a maximum height, then
    // scrolls internally; this handle tracks that scroll for caret visibility
    // and hit-testing.
    composer_scroll: gpui::ScrollHandle,
    composer_reveal_caret: bool,
    composer_goal_x: Option<gpui::Pixels>,
}

/// Runtime chat and Pi conversation. Activity/transcript state belongs here,
/// never to the selected view. Detached Send tasks capture (project path, chat
/// id, `turn_serial`), so navigation only changes which transcript is rendered.
/// Isolated context metadata is durable; saved sessions and chat restoration
/// remain separate responsibilities.
// Independent chat capabilities and outcomes can coexist; `chat_runtime` names the
// authoritative activity contract distinctly from the surrounding transcript state.
#[allow(clippy::struct_excessive_bools, clippy::struct_field_names)]
struct Chat {
    id: u64,
    message: String,
    // Files attached to this chat's next Send, so the model can see them in
    // the sent prompt. Runtime-only on purpose: the app-local disk schemas
    // stay stable, and attachments are consumed when a prompt dispatches.
    attachments: Vec<PathBuf>,
    // Attachment indicator UI state: hovering the icon or its name list,
    // or pinning the list with click/Enter for keyboard users.
    attachments_icon_hover: bool,
    attachments_popup_hover: bool,
    attachments_list_pinned: bool,
    // Tracks the name list's laid-out bounds so a press outside both the
    // indicator and the list dismisses it without consuming the click, as
    // the settings pickers do.
    attachments_popup_scroll: gpui::ScrollHandle,
    slash: slash::Chooser,
    readiness: Option<Readiness>,
    session: Option<PiSession>,
    history_key: Option<(String, PathBuf)>,
    title: Option<String>,
    // SPI-056: recovery-notice fields, NOT duplicate activity sources. They
    // explain *why* a chat is Closed/unavailable and drive honest user
    // notices; they never make a chat busy or independently change a Send,
    // Stop, session-operation or lifecycle decision (those read the runtime
    // Activity contract only).
    delete_failed: bool,
    rename_unconfirmed: bool,
    // SPI-053: private chat-runtime module for per-chat operation ownership.
    // Owns the connection take/return lifecycle for migrated operations
    // (copy, statistics, rename, tree, fork/clone, compact) and the
    // authoritative Send/Stop/lifecycle activity. Ensures atomic acquisition,
    // stable tokens, and rejection of stale/duplicate settlements.
    chat_runtime: chat_runtime::ChatRuntime,
    // Session-operation outcomes outlive their dialog, especially when Pi may
    // have created a session but identity/history/binding could not be verified.
    // Also carries an inline rename failure whose draft was already discarded.
    pub(super) session_notice: Option<String>,
    // A validated catalog survives selection/readiness failures. The error
    // marks intent unverified; it must never remove the user's alternatives.
    pi_selections: Option<PiSelections>,
    pi_selection_error: Option<Readiness>,
    // User intent for future Sends, never the active Pi session's model.
    next_model: Option<PiModel>,
    response_model: Option<PiModel>,
    next_thinking: Option<String>,
    response_thinking: Option<String>,
    // Support belongs to the selected next model, not the running session.
    thinking_choices: Option<PiSelections>,
    thinking_pending: bool,
    thinking_error: Option<Readiness>,
    thinking_revision: u64,
    thinking_picker_expanded: bool,
    thinking_cursor: usize,
    thinking_scroll: gpui::ScrollHandle,
    thinking_focus: FocusHandle,
    model_picker_expanded: bool,
    model_cursor: usize,
    model_scroll: gpui::ScrollHandle,
    model_focus: FocusHandle,
    preview_pending: bool,
    // Loaded histories keep their catalog slot; newly created chats stay above it.
    opened_saved_session: bool,
    choices_expanded: bool,
    choices_scroll: gpui::ScrollHandle,
    choices_focus: FocusHandle,
    messages: Vec<ChatMessage>,
    transcript_scroll: gpui::ScrollHandle,
    tool_details: HashMap<usize, ToolDetails>,
    // Indices of text messages the reader chose to expand past the collapsed
    // height cap; absent from the set means collapsed (or not collapsible).
    expanded_messages: HashSet<usize>,
    files: files::Files,
    run_error: Option<TurnError>,
    completed_pi: bool,
    turn_serial: u64,
    // None while New Chat prepares the context. Errors block Send, never fall back.
    working_context: Option<Result<WorkingContext, String>>,
    pending_send: Option<PendingSend>,
    // The active run's shared stop handle (SPI-024). None when no run is
    // active or the lifecycle was arranged by a controlled lifecycle test.
    stop: Option<StopControl>,
    run_stopped: bool,
}

// A warning owns the original click's snapshot, not any edits made afterward.
struct PendingSend {
    cwd: PathBuf,
    prompt: String,
    model: Option<PiModel>,
    thinking: Option<String>,
}

struct ToolDetails {
    expanded: bool,
    scroll: gpui::ScrollHandle,
    focus: FocusHandle,
}

struct ChatMessage {
    entry: TranscriptEntry,
    role: String,
    // The send instant driving the in-bubble clock; None when a restored
    // record carries no usable timestamp.
    sent_at: Option<SystemTime>,
}

impl ChatMessage {
    /// `WhatsApp` alignment: user-authored messages — including one whose
    /// acceptance never confirmed — render on the right; Pi renders left.
    fn is_outgoing(&self) -> bool {
        self.role == "You" || self.role.starts_with("Not sent")
    }

    /// A text bubble grows a shrink/expand toggle when it is long enough
    /// that the collapsed height cap would clip it: more than a handful of
    /// lines, or a wall of text that wraps past the cap at the bubble's
    /// 640px width. Short messages never grow a toggle.
    fn is_collapsible_text(&self) -> bool {
        let TranscriptEntry::Text(value) = &self.entry else {
            return false;
        };
        value.lines().count() > COLLAPSE_LINE_THRESHOLD
            || value.chars().count() > COLLAPSE_CHAR_THRESHOLD
    }
}

/// Collapsed text bubbles cap their text at `COLLAPSE_MAX_TEXT_HEIGHT`; the
/// shrink/expand toggle only appears on messages longer than these limits.
const COLLAPSE_MAX_TEXT_HEIGHT: f32 = 132.;
const COLLAPSE_LINE_THRESHOLD: usize = 6;
const COLLAPSE_CHAR_THRESHOLD: usize = 400;

impl Chat {
    /// The chat name rendered in the sidebar and the chat header. Both must
    /// stay in sync: the renamed title when set, otherwise the default
    /// "Unsent chat {n}" / "Chat {n}" derived from the chat id.
    fn name(&self) -> String {
        self.title.clone().unwrap_or_else(|| {
            format!(
                "{} {}",
                if self.messages.is_empty() {
                    "Unsent chat"
                } else {
                    "Chat"
                },
                self.id + 1
            )
        })
    }

    fn empty(id: u64, cx: &Context<RootView>) -> Self {
        Self {
            id,
            message: String::new(),
            attachments: Vec::new(),
            attachments_icon_hover: false,
            attachments_popup_hover: false,
            attachments_list_pinned: false,
            attachments_popup_scroll: gpui::ScrollHandle::new(),
            slash: slash::Chooser::default(),
            readiness: None,
            session: None,
            history_key: None,
            title: None,
            delete_failed: false,
            rename_unconfirmed: false,
            chat_runtime: chat_runtime::ChatRuntime::new(),
            session_notice: None,
            pi_selections: None,
            pi_selection_error: None,
            next_model: None,
            response_model: None,
            next_thinking: None,
            response_thinking: None,
            thinking_choices: None,
            thinking_pending: false,
            thinking_error: None,
            thinking_revision: 0,
            thinking_picker_expanded: false,
            thinking_cursor: 0,
            thinking_scroll: gpui::ScrollHandle::new(),
            thinking_focus: cx.focus_handle(),
            model_picker_expanded: false,
            model_cursor: 0,
            model_scroll: gpui::ScrollHandle::new(),
            model_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            preview_pending: true,
            opened_saved_session: false,
            choices_expanded: false,
            choices_scroll: gpui::ScrollHandle::new(),
            choices_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            messages: Vec::new(),
            transcript_scroll: gpui::ScrollHandle::new(),
            tool_details: HashMap::new(),
            expanded_messages: HashSet::new(),
            files: files::Files::new(),
            run_error: None,
            completed_pi: false,
            turn_serial: 0,
            working_context: None,
            pending_send: None,
            stop: None,
            run_stopped: false,
        }
    }

    /// SPI-056: the authoritative activity contract is the only busy source.
    /// Preparing/Running/Stopping/Operation/Deleting/ProjectClosing are busy;
    /// Idle and Closed are not.
    const fn is_busy(&self) -> bool {
        self.chat_runtime.activity().is_active()
    }

    /// `WhatsApp` typing semantics: the working bubble shows while Pi is busy
    /// and this turn has not started writing yet. Any Pi text entry after the
    /// newest user message means the response is being written, so the
    /// indicator gets out of the way before the bot starts writing; tool-only
    /// work keeps showing it, and settlement always clears it via `is_busy`.
    fn show_working_indicator(&self) -> bool {
        if !self.is_busy() {
            return false;
        }
        let turn_start = self
            .messages
            .iter()
            .rposition(ChatMessage::is_outgoing)
            .map_or(0, |index| index + 1);
        !self.messages[turn_start..]
            .iter()
            .any(|message| matches!(message.entry, TranscriptEntry::Text(_)))
    }

    fn send_activity_reason(&self) -> Option<&'static str> {
        if self.delete_failed {
            return Some(
                "Send unavailable: the idle Pi writer was closed for a failed Trash attempt. Retry Delete session, or restart the IDE and reopen this saved history to resume sending. Your draft is unchanged.",
            );
        }
        if self.rename_unconfirmed {
            return Some(
                "Send unavailable: Pi's conversation is no longer verified. Close the IDE and reopen this saved session after closing other writers. Your draft is unchanged.",
            );
        }
        if self
            .working_context
            .as_ref()
            .is_some_and(|context| context.as_ref().is_ok_and(|context| context.missing))
        {
            return Some(
                "Send unavailable: this chat's saved working folder is missing. Its history stays read-only and inspectable; the IDE never recreates the folder or sends from another folder.",
            );
        }
        match self.chat_runtime.activity() {
            chat_runtime::Activity::Preparing => Some(
                "Send unavailable while Pi is being checked. Keep editing; your draft stays in this chat. Nothing else is sent, steered, or queued.",
            ),
            chat_runtime::Activity::Running => Some(
                "Send unavailable while Pi is running. Keep editing; your draft stays in this chat. Nothing is sent, steered, or queued. Send it manually after the run finishes.",
            ),
            chat_runtime::Activity::Stopping => Some(
                "Send unavailable while Pi is stopping. Keep editing; your draft stays in this chat. Nothing is sent, steered, or queued. Send it manually after the run stops.",
            ),
            _ => None,
        }
    }

    fn selected_model(&self) -> Option<&PiModel> {
        self.next_model
            .as_ref()
            .or_else(|| self.pi_selections.as_ref()?.model.as_ref())
    }

    fn selected_thinking(&self) -> Option<&str> {
        self.next_thinking
            .as_deref()
            .or_else(|| self.pi_selections.as_ref()?.thinking.as_deref())
    }

    fn thinking_label(&self) -> String {
        let level = self.selected_thinking().unwrap_or("none reported by Pi");
        if self.thinking_pending {
            format!("Next thinking unverified (reading Pi choices): {level}")
        } else if matches!(
            self.pi_selection_error,
            Some(Readiness::ThinkingUnavailable)
        ) {
            format!("Next thinking unverified: {level}")
        } else if self
            .thinking_levels()
            .is_some_and(|levels| levels.iter().any(|l| l == level))
        {
            format!("Next thinking: {level}")
        } else {
            format!("Next thinking unavailable: {level}")
        }
    }

    fn record_selections(&mut self, choices: PiSelections) {
        // Fresh Send validation supersedes a preview for this same model.
        if self.selected_model() == choices.model.as_ref() {
            self.thinking_choices = None;
            self.thinking_error = None;
            self.thinking_revision += 1;
        }
        self.pi_selections = Some(choices);
        if self.model_picker_expanded {
            self.align_model_cursor();
        }
        if self.thinking_picker_expanded {
            self.align_thinking_cursor();
        }
    }

    fn align_model_cursor(&mut self) {
        self.model_cursor = self
            .pi_selections
            .as_ref()
            .and_then(|choices| {
                choices
                    .models
                    .iter()
                    .position(|model| Some(model) == self.selected_model())
            })
            .unwrap_or(0);
        // Always open at the list header; retain the current selection's
        // keyboard cursor without automatically scrolling down to it.
        self.model_scroll.set_offset(gpui::point(px(0.), px(0.)));
    }

    fn align_thinking_cursor(&mut self) {
        self.thinking_cursor = self
            .thinking_levels()
            .unwrap_or_default()
            .iter()
            .position(|level| Some(level.as_str()) == self.selected_thinking())
            .unwrap_or(0);
        // Reset on every open, including after scrolling a previous popup.
        self.thinking_scroll.set_offset(gpui::point(px(0.), px(0.)));
    }

    fn thinking_levels(&self) -> Option<&[String]> {
        if self.thinking_pending || self.thinking_error.is_some() {
            return None;
        }
        self.thinking_choices
            .as_ref()
            .or(self.pi_selections.as_ref())
            .filter(|c| c.model.as_ref() == self.selected_model())
            .map(|c| c.levels.as_slice())
    }

    fn replace_turn_entries(&mut self, start: usize, messages: Vec<TranscriptEntry>) {
        // Follow streamed updates only while the reader is already at the
        // tail; scrolling up to inspect history must not be interrupted.
        if (self.transcript_scroll.offset().y + self.transcript_scroll.max_offset().y).abs()
            <= px(24.)
        {
            self.transcript_scroll.scroll_to_bottom();
        }
        self.files.dirty = true;
        self.messages.truncate(start);
        self.messages
            .extend(messages.into_iter().map(|entry| ChatMessage {
                role: self.response_model.as_ref().map_or_else(
                    || "Pi".to_owned(),
                    |m| {
                        format!(
                            "Pi · {} · thinking {}",
                            m.label(),
                            self.response_thinking.as_deref().unwrap_or("unavailable")
                        )
                    },
                ),
                sent_at: Some(SystemTime::now()),
                entry,
            }));
    }
}

impl RootView {
    fn dismiss_picker_outside(
        &mut self,
        model: bool,
        point: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let Some(chat) = self
            .chats
            .get(path)
            .and_then(|chats| chats.iter().find(|c| c.id == *id))
        else {
            return;
        };
        let (expanded, scroll) = if model {
            (chat.model_picker_expanded, &chat.model_scroll)
        } else {
            (chat.thinking_picker_expanded, &chat.thinking_scroll)
        };
        // The trigger's outside handler already excludes the trigger. Also
        // exclude its popup; everything else dismisses without consuming clicks.
        if expanded && !scroll.bounds().contains(&point) {
            self.dismiss_settings_pickers(cx);
        }
    }

    fn dismiss_settings_pickers(&mut self, cx: &mut Context<Self>) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
        {
            chat.model_picker_expanded = false;
            chat.thinking_picker_expanded = false;
            chat.slash.picker_draft = None;
            cx.notify();
        }
    }

    /// Attach control at the card's bottom-left and Send control at the
    /// card's bottom-right. Stop mouse propagation so clicking either never
    /// moves the caret in the text area.
    fn render_composer_footer(
        cx: &Context<Self>,
        can_send: bool,
        send_label: &'static str,
        activity_reason: Option<&'static str>,
        stop_control: Option<(bool, &'static str)>,
    ) -> impl IntoElement {
        div().w_full().flex_none().mt_2().flex().items_center().justify_between().gap_2()
            .child(div().id("attach-files")
                .role(gpui::Role::Button)
                .aria_label("Attach files")
                .aria_description("Add files to this chat so the model can see them in its next prompt")
                // Tab order stays composer -> Send (SPI-014); the attach
                // control remains reachable as a later tab stop.
                .tab_index(1).tab_stop(true)
                .cursor_pointer()
                .size(px(28.)).rounded_md()
                .flex().items_center().justify_center()
                .hover(|style| style.bg(rgb(0x003a_3d44)))
                .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                .child(gpui::svg().data(PLUS_ICON_SVG).size(px(16.)).text_color(rgb(TEXT_SECONDARY)))
                .debug_selector(|| "attach-files".to_string())
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .on_mouse_up(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .on_click(cx.listener(|this, _, _, cx| this.attach_files(cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.attach_files(cx); cx.stop_propagation();
                    }
                })))
            .child(div().id("send-message")
                .role(if stop_control.is_some() { gpui::Role::Group } else { gpui::Role::Button })
                .aria_label(send_label)
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .on_mouse_up(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .tab_index(0).tab_stop(can_send)
                .aria_description(activity_reason.unwrap_or(if can_send { "Send this message to Pi in this chat's effective working folder" } else { "Unavailable: write a message in an available project and wait for Pi to finish" }))
                .flex_none().size(px(28.)).rounded_full()
                .flex().items_center().justify_center()
                .bg(if can_send { rgb(0x003d_6fe0) } else { rgb(0x003a_3c42) })
                .text_color(rgb(0x00f2_f3f5))
                .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                .when(stop_control.is_none(), |view| view.child(text!("↑")))
                .when_some(stop_control, |view, (enabled, description)| view.child(
                    div().id("stop-run").role(gpui::Role::Button).aria_label("Stop")
                        .aria_description(description).tab_index(0).tab_stop(enabled)
                        .size_full().flex().items_center().justify_center().rounded_full()
                        .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                        .child(gpui::svg().data(STOP_ICON_SVG).size(px(24.))
                            .text_color(rgb(if enabled { TEXT_PRIMARY } else { TEXT_DISABLED })))
                        .debug_selector(|| "stop-run".to_owned())
                        .when(enabled, |button| button.cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| { this.stop_run(cx); cx.stop_propagation(); }))
                            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.stop_run(cx); cx.stop_propagation();
                                }
                            })))
                ))
                .debug_selector(|| "send-message".to_string())
                .when(can_send, |button| button.cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.send(cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.send(cx);
                            cx.stop_propagation();
                        }
                    }))))
    }

    fn render_model_trigger(chat: &Chat, cx: &Context<Self>, label: &str) -> impl IntoElement {
        let expanded = chat.model_picker_expanded;
        div()
            .id("choose-next-model")
            .role(gpui::Role::Button)
            .aria_label("Choose next prompt model")
            .aria_expanded(expanded)
            .aria_description("Changes only this chat's future prompts, never its current response")
            .tab_index(0)
            .tab_stop(true)
            .cursor_pointer()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(0x002f_3138))
            .text_color(rgb(TEXT_SECONDARY))
            .hover(|s| s.bg(rgb(0x003a_3d44)).text_color(rgb(TEXT_PRIMARY)))
            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
            .child(text!(label))
            .debug_selector(|| "choose-next-model".to_owned())
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                this.dismiss_picker_outside(true, event.position, cx);
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if expanded {
                    this.dismiss_settings_pickers(cx);
                } else {
                    this.toggle_model_picker(cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.toggle_model_picker(cx);
                    cx.stop_propagation();
                }
            }))
    }

    // GPUI element tree for the model picker popup; splitting would fragment the tree. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    fn render_model_picker_popup(&self, chat: &Chat, cx: &Context<Self>) -> impl IntoElement {
        let choices = chat.pi_selections.as_ref();
        let models = choices.map_or_default(|c| c.models.clone());
        let selected = chat.selected_model();
        // Block wheel hit-testing through the overlay, including at list edges.
        div()
            .id("model-picker")
            .occlude()
            .role(gpui::Role::Group)
            .aria_label("Available models for next prompt")
            .aria_description(
                "Up/Down, Home/End browse; Enter or Space selects. Current response is unchanged.",
            )
            .tab_index(0)
            .tab_stop(true)
            .track_focus(&chat.model_focus)
            .track_scroll(&chat.model_scroll)
            .absolute()
            .bottom_full()
            .right_0()
            // Lift above the editor as well as the footer trigger.
            .mb(self.composer_scroll.bounds().size.height + px(24.))
            .w(px(280.))
            .max_h(px(224.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .py_1()
            .bg(rgb(0x001b_1c20))
            .rounded_lg()
            .border_1()
            .border_color(rgb(0x003a_3d44))
            .shadow_lg()
            .debug_selector(|| "model-picker".to_owned())
            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some((path, id)) = &this.selected_chat
                    && let Some(chat) = this
                        .chats
                        .get(path)
                        .and_then(|chats| chats.iter().find(|c| c.id == *id))
                {
                    chat.model_focus.focus(window, cx);
                }
            }))
            // Clicks inside the popup must not move the caret in the card.
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .key_context("SettingsPicker")
            .on_action(cx.listener(|this, _: &PickerConfirm, window, cx| {
                this.model_picker_key("enter", window, cx);
            }))
            .on_action(cx.listener(|this, _: &PickerUp, window, cx| {
                this.model_picker_key("up", window, cx);
            }))
            .on_action(cx.listener(|this, _: &PickerDown, window, cx| {
                this.model_picker_key("down", window, cx);
            }))
            .on_action(cx.listener(|this, _: &PickerHome, window, cx| {
                this.model_picker_key("home", window, cx);
            }))
            .on_action(cx.listener(|this, _: &PickerEnd, window, cx| {
                this.model_picker_key("end", window, cx);
            }))
            .on_action(cx.listener(|this, _: &CancelSettingsPicker, window, cx| {
                this.finish_settings_picker(false, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.model_picker_key(&event.keystroke.key, window, cx);
            }))
            .when(models.is_empty(), |view| {
                view.child(text!(
                    "No models offered by Pi. Retry Send or open a new chat after configuring Pi."
                ))
            })
            .child(
                div()
                    .flex_none()
                    .h(px(28.))
                    .px_3()
                    .py_1()
                    .text_sm()
                    .text_color(rgb(0x008b_8f98))
                    .child(text!("Select model")),
            )
            .children(models.into_iter().enumerate().map(|(index, model)| {
                let label = model.label();
                let is_selected = selected.is_some_and(|selected| selected.label() == label);
                div()
                    .id(format!("model-option-{index}"))
                    .role(gpui::Role::Button)
                    .aria_label(format!("Use {label} for next prompt"))
                    .cursor_pointer()
                    .h(px(28.))
                    .flex_none()
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .when(index == chat.model_cursor, |s| s.bg(rgb(0x0036_5782)))
                    .child(text!(label))
                    .when(is_selected, |s| s.child(text!("✓")))
                    .debug_selector(move || format!("model-option-{index}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_model(index, window, cx);
                        cx.stop_propagation();
                    }))
            }))
    }

    fn toggle_model_picker(&mut self, cx: &mut Context<Self>) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
        {
            chat.slash.picker_draft = None;
            chat.thinking_picker_expanded = false;
            chat.model_picker_expanded = !chat.model_picker_expanded;
            if chat.model_picker_expanded {
                chat.align_model_cursor();
            }
            cx.notify();
        }
    }

    fn choose_model(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
            && let Some(model) = chat
                .pi_selections
                .as_ref()
                .and_then(|c| c.models.get(index))
        {
            // Preserve the thinking intent even when Pi would reset/clamp it
            // for a different model. Only an explicit thinking choice changes it.
            if chat.next_thinking.is_none() {
                chat.next_thinking = chat.selected_thinking().map(str::to_owned);
            }
            chat.next_model = Some(model.clone());
            chat.model_cursor = index;
            chat.model_picker_expanded = false;
            chat.thinking_revision += 1;
            self.inspect_next_thinking(cx);
            self.finish_settings_picker(true, window, cx);
            cx.notify();
        }
    }

    // GPUI scroll offsets are f32 pixels; large model indices may lose subpixel precision.
    #[allow(clippy::cast_precision_loss)]
    fn model_picker_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(path)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
        else {
            return;
        };
        let count = chat.pi_selections.as_ref().map_or(0, |c| c.models.len());
        match key {
            "enter" | "space" if count > 0 => {
                let index = chat.model_cursor.min(count - 1);
                self.choose_model(index, window, cx);
                cx.stop_propagation();
                return;
            }
            "down" => chat.model_cursor = (chat.model_cursor + 1).min(count.saturating_sub(1)),
            "up" => chat.model_cursor = chat.model_cursor.saturating_sub(1),
            "home" => chat.model_cursor = 0,
            "end" => chat.model_cursor = count.saturating_sub(1),
            _ => return,
        }
        // Keep the keyboard cursor visible without submitting a selection.
        // The popup's non-interactive header row occupies the first 28px.
        let top = (chat.model_cursor as f32 + 1.) * 28.;
        let offset = chat.model_scroll.offset().y;
        if px(top) < -offset {
            chat.model_scroll.set_offset(gpui::point(px(0.), -px(top)));
        } else if px(top + 28.) > -offset + px(224.) {
            chat.model_scroll
                .set_offset(gpui::point(px(0.), -px(top + 28. - 224.)));
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_thinking_trigger(chat: &Chat, cx: &Context<Self>, label: &str) -> impl IntoElement {
        let expanded = chat.thinking_picker_expanded;
        div()
            .id("choose-next-thinking")
            .role(gpui::Role::Button)
            .aria_label("Choose next prompt thinking")
            .aria_expanded(expanded)
            .aria_description("Changes only this chat's future prompts, never its current response")
            .tab_index(0)
            .tab_stop(true)
            .cursor_pointer()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(0x002f_3138))
            .text_color(rgb(TEXT_SECONDARY))
            .hover(|s| s.bg(rgb(0x003a_3d44)).text_color(rgb(TEXT_PRIMARY)))
            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
            .child(text!(label))
            .debug_selector(|| "choose-next-thinking".to_owned())
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                this.dismiss_picker_outside(false, event.position, cx);
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if expanded {
                    this.dismiss_settings_pickers(cx);
                } else {
                    this.toggle_thinking_picker(window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.toggle_thinking_picker(window, cx);
                    cx.stop_propagation();
                }
            }))
    }

    fn render_thinking_picker_popup(&self, chat: &Chat, cx: &Context<Self>) -> impl IntoElement {
        let levels = chat.thinking_levels().unwrap_or_default().to_vec();
        let selected = chat.selected_thinking();
        // Short lists and scroll boundaries must not pass wheel input to chat.
        div().id("thinking-picker").occlude().role(gpui::Role::Group)
            .aria_label("Available thinking for next prompt")
            .aria_description("Pi choices for the next-prompt model. Up/Down, Home/End browse; Enter or Space selects.")
            .tab_index(0).tab_stop(true).track_focus(&chat.thinking_focus)
            .track_scroll(&chat.thinking_scroll)
            .absolute().bottom_full().right_0()
            // Lift above the editor as well as the footer trigger.
            .mb(self.composer_scroll.bounds().size.height + px(24.))
            .w(px(280.)).max_h(px(224.)).overflow_y_scroll()
            .flex().flex_col().py_1()
            .bg(rgb(0x001b_1c20)).rounded_lg().border_1().border_color(rgb(0x003a_3d44))
            .shadow_lg()
            .debug_selector(|| "thinking-picker".to_owned())
            .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some((path, id)) = &this.selected_chat
                    && let Some(chat) = this.chats.get(path).and_then(|chats| chats.iter().find(|c| c.id == *id))
                { chat.thinking_focus.focus(window, cx); }
            }))
            // Clicks inside the popup must not move the caret in the card.
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .key_context("SettingsPicker")
            .on_action(cx.listener(|this, _: &PickerConfirm, window, cx| this.thinking_picker_key("enter", window, cx)))
            .on_action(cx.listener(|this, _: &PickerUp, window, cx| this.thinking_picker_key("up", window, cx)))
            .on_action(cx.listener(|this, _: &PickerDown, window, cx| this.thinking_picker_key("down", window, cx)))
            .on_action(cx.listener(|this, _: &PickerHome, window, cx| this.thinking_picker_key("home", window, cx)))
            .on_action(cx.listener(|this, _: &PickerEnd, window, cx| this.thinking_picker_key("end", window, cx)))
            .on_action(cx.listener(|this, _: &CancelSettingsPicker, window, cx| this.finish_settings_picker(false, window, cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| this.thinking_picker_key(&event.keystroke.key, window, cx)))
            .when(levels.is_empty(), |view| view.child(text!(if chat.thinking_pending {
                "Reading thinking choices from Pi for the next-prompt model…"
            } else {
                "No verified thinking choices for this model. Retry Send or choose an available model. No replacement was selected by the IDE."
            })))
            .child(div().flex_none().h(px(28.)).px_3().py_1().text_sm().text_color(rgb(0x008b_8f98)).child(text!("Select thinking")))
            .children(levels.into_iter().enumerate().map(|(index, level)| {
                let is_selected = selected.is_some_and(|selected| selected == level);
                div().id(format!("thinking-option-{index}")).role(gpui::Role::Button)
                    .aria_label(format!("Use thinking {level} for next prompt"))
                    .cursor_pointer().h(px(28.)).flex_none().px_3()
                    .flex().items_center().justify_between().gap_2()
                    .when(index == chat.thinking_cursor, |s| s.bg(rgb(0x0036_5782)))
                    .child(text!(level))
                    .when(is_selected, |s| s.child(text!("✓")))
                    .debug_selector(move || format!("thinking-option-{index}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_thinking(index, window, cx);
                        cx.stop_propagation();
                    }))
            }))
    }

    fn toggle_thinking_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|cs| cs.iter_mut().find(|c| c.id == *id))
        {
            chat.slash.picker_draft = None;
            chat.model_picker_expanded = false;
            chat.thinking_picker_expanded = !chat.thinking_picker_expanded;
            if chat.thinking_picker_expanded {
                chat.thinking_focus.focus(window, cx);
                chat.align_thinking_cursor();
            }
            cx.notify();
        }
    }

    fn choose_thinking(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|cs| cs.iter_mut().find(|c| c.id == *id))
            && let Some(level) = chat
                .thinking_levels()
                .and_then(|levels| levels.get(index))
                .cloned()
        {
            chat.next_thinking = Some(level);
            chat.thinking_cursor = index;
            chat.thinking_picker_expanded = false;
            self.finish_settings_picker(true, window, cx);
            cx.notify();
        }
    }

    // GPUI scroll offsets are f32 pixels; large choice indices may lose subpixel precision.
    #[allow(clippy::cast_precision_loss)]
    fn thinking_picker_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(path)
            .and_then(|cs| cs.iter_mut().find(|c| c.id == *id))
        else {
            return;
        };
        let count = chat
            .thinking_levels()
            .map_or(0, <[std::string::String]>::len);
        match key {
            "enter" | "space" if count > 0 => {
                let index = chat.thinking_cursor.min(count - 1);
                self.choose_thinking(index, window, cx);
                cx.stop_propagation();
                return;
            }
            "down" => {
                chat.thinking_cursor = (chat.thinking_cursor + 1).min(count.saturating_sub(1));
            }
            "up" => chat.thinking_cursor = chat.thinking_cursor.saturating_sub(1),
            "home" => chat.thinking_cursor = 0,
            "end" => chat.thinking_cursor = count.saturating_sub(1),
            _ => return,
        }
        // The popup's non-interactive header row occupies the first 28px.
        let top = (chat.thinking_cursor as f32 + 1.) * 28.;
        let offset = chat.thinking_scroll.offset().y;
        if px(top) < -offset {
            chat.thinking_scroll
                .set_offset(gpui::point(px(0.), -px(top)));
        } else if px(top + 28.) > -offset + px(224.) {
            chat.thinking_scroll
                .set_offset(gpui::point(px(0.), -px(top + 28. - 224.)));
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// One preview at a time per chat; rapid model choices coalesce to the
    /// latest intent. Results never overwrite thinking intent or active labels.
    fn inspect_next_thinking(&mut self, cx: &Context<Self>) {
        let Some((path, id)) = self.selected_chat.clone() else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(&path)
            .and_then(|cs| cs.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        if chat.thinking_pending {
            return;
        }
        chat.thinking_pending = true;
        chat.thinking_error = None;
        let launch = self.pi_launch.clone();
        let checks = self.pi_checks.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let target = this
                    .update(cx, |this, _| {
                        if this.pi_checks.is_closed() {
                            return None;
                        }
                        let chat = this.chats.get(&path)?.iter().find(|c| c.id == id)?;
                        let cwd = chat.working_context.as_ref()?.as_ref().ok()?.path.clone();
                        Some((cwd, chat.selected_model()?.clone(), chat.thinking_revision))
                    })
                    .ok()
                    .flatten();
                let Some((cwd, model, revision)) = target else {
                    return;
                };
                let launch = launch.clone();
                let checks = checks.clone();
                let result = cx
                    .background_spawn(async move { launch.inspect_model(&cwd, &checks, &model) })
                    .await;
                let again = this
                    .update(cx, |this, cx| {
                        if this.pi_checks.is_closed() {
                            return false;
                        }
                        let Some(chat) = this
                            .chats
                            .get_mut(&path)
                            .and_then(|cs| cs.iter_mut().find(|c| c.id == id))
                        else {
                            return false;
                        };
                        if chat.thinking_revision != revision {
                            return true;
                        }
                        chat.thinking_pending = false;
                        match result {
                            Ok(choices) => {
                                chat.thinking_choices = Some(choices);
                                chat.thinking_error = None;
                            }
                            Err(error) => {
                                chat.thinking_choices = None;
                                chat.thinking_error = Some(error);
                            }
                        }
                        // A slash command may open the picker while the model's
                        // supported choices are still arriving. Select the current
                        // value, never a stale cursor from the previous model.
                        chat.align_thinking_cursor();
                        cx.notify();
                        false
                    })
                    .unwrap_or(false);
                if !again {
                    break;
                }
            }
        })
        .detach();
    }

    fn render_composer_controls(&self, chat: &Chat, cx: &Context<Self>) -> impl IntoElement {
        let model_label = chat
            .selected_model()
            .map_or_else(|| "Model…".to_owned(), super::pi::PiModel::label);
        // Keep the full status text: native tests assert this exact string.
        let thinking_label = chat.thinking_label();
        // Render before the input for keyboard traversal, but align visually
        // with the send/stop control at the bottom of the card.
        div()
            .absolute()
            .inset_0()
            .pb(px(12.))
            .pr(px(48.))
            .pl(px(12.))
            .flex()
            .justify_end()
            .items_end()
            .gap_1()
            .text_sm()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(Self::render_model_trigger(chat, cx, &model_label))
                    .when(chat.model_picker_expanded, |view| {
                        view.child(self.render_model_picker_popup(chat, cx))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(Self::render_thinking_trigger(chat, cx, &thinking_label))
                    .when(chat.thinking_picker_expanded, |view| {
                        view.child(self.render_thinking_picker_popup(chat, cx))
                    }),
            )
    }

    fn render_pi_selections(chat: &Chat, cx: &Context<Self>) -> impl IntoElement {
        let mut lines = Vec::new();
        let mut options = Vec::new();
        if let Some(error) = chat.pi_selection_error {
            lines.push(
                "Pi defaults unavailable — inspect choices for guidance or retry Send.".to_owned(),
            );
            options.push(error.message().to_owned());
        }
        if let Some(error) = chat.thinking_error {
            options.push(error.message().to_owned());
        }
        match &chat.pi_selections {
            None if chat.pi_selection_error.is_some() => {
                if let Some(model) = &chat.next_model {
                    lines.push(format!("Next prompt model unverified: {}", model.label()));
                }
            }
            None => lines.push(
                match &chat.working_context {
                    None => "Pi defaults wait for working context…",
                    Some(Err(_)) => {
                        "Pi defaults unavailable until the working context is repaired."
                    }
                    Some(Ok(_)) => "Reading Pi defaults…",
                }
                .to_owned(),
            ),
            Some(choices) => {
                let selected = chat.next_model.as_ref().or(choices.model.as_ref());
                let model = selected.map_or_else(
                    || "none reported by Pi".to_owned(),
                    super::pi::PiModel::label,
                );
                lines.push(if chat.pi_selection_error.is_some() {
                    format!("Next prompt model unverified: {model}")
                } else if selected.is_some_and(|m| choices.models.contains(m)) {
                    format!("Next prompt model: {model}")
                } else {
                    format!("Next prompt model unavailable: {model}")
                });
                if !choices.available() {
                    options.push("Pi's reported selection is not offered. No replacement was selected by the IDE. Configure an available model/thinking level in Pi, then open a new chat or retry Send. Your draft is unchanged.".to_owned());
                }
                options.push("Available models (Pi)".to_owned());
                options.extend(choices.models.iter().map(super::pi::PiModel::label));
                if choices.models.is_empty() {
                    options.push("No models offered by Pi".to_owned());
                }
                options.push("Available thinking levels (Pi)".to_owned());
                options.extend(chat.thinking_levels().unwrap_or_default().iter().cloned());
                if chat
                    .thinking_levels()
                    .is_none_or(<[std::string::String]>::is_empty)
                {
                    options.push("No thinking levels offered by Pi".to_owned());
                }
            }
        }
        let expanded = chat.choices_expanded;
        div().id("composer-pi-selections").role(gpui::Role::Group)
            .aria_label("Composer Pi selections").flex_none().w_full().text_sm().text_color(rgb(TEXT_PRIMARY))
            .when(!expanded && chat.pi_selection_error.is_none() && chat.thinking_error.is_none()
                && chat.pi_selections.as_ref().is_some_and(super::pi::PiSelections::available)
                && chat.thinking_levels().is_some_and(|levels| levels.iter().any(|level| Some(level.as_str()) == chat.selected_thinking())),
                |view| view.h(px(0.)).overflow_hidden())
            .child(div().flex().flex_wrap().gap_1().items_center()
            .children(lines.into_iter().enumerate().map(|(index, line)| div().id(format!("selection-{index}")).child(text!(line)))))
            .when(chat.pi_selections.as_ref().is_some_and(|choices| !choices.available())
                || chat.thinking_levels().is_some_and(|levels| !levels.iter().any(|l| Some(l.as_str()) == chat.selected_thinking())), |view| view.child(div().child(text!("No replacement was selected by the IDE. Inspect Pi choices for guidance."))))
            .when(expanded, |view| view.child(div().id("pi-choices").role(gpui::Role::Group)
                .aria_label("Pi available choices").aria_description("Read-only Pi choices; scroll with arrows, Page Up/Down, Home or End. Tab returns to the composer.")
                .tab_index(0).tab_stop(true).track_focus(&chat.choices_focus)
                .on_action(cx.listener(|this, _: &FocusNext, window, cx| this.composer_focus.focus(window, cx)))
                .track_scroll(&chat.choices_scroll)
                .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some((path, id)) = &this.selected_chat
                        && let Some(chat) = this.chats.get(path).and_then(|chats| chats.iter().find(|c| c.id == *id))
                    { chat.choices_focus.focus(window, cx); }
                }))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| this.scroll_pi_choices(&event.keystroke.key, cx)))
                .debug_selector(|| "pi-choices".to_owned())
                .max_h(px(110.)).overflow_y_scroll()
                .children(options.into_iter().enumerate().map(|(index, line)| div().id(format!("choice-{index}")).debug_selector(move || format!("pi-choice-{index}")).child(text!(line))))))
    }
}

impl RootView {
    /// A root view whose project list is loaded from `state_dir`.
    ///
    /// The restored list is shown with nothing selected (SPI-010).
    fn new(state_dir: PathBuf, pi_launch: PiLaunch, window: &Window, cx: &Context<Self>) -> Self {
        let (projects, project_restore_failed, project_load_warning) = load_projects(&state_dir);
        // Resolve only the app-state directory here. A missing Chat working
        // folder must not be recreated by merely reopening saved drafts.
        if let Err(error) = std::fs::create_dir_all(&state_dir) {
            eprintln!("Could not prepare app state: {error}");
        }
        let chat_group = Project {
            path: state_dir
                .canonicalize()
                .unwrap_or_else(|_| state_dir.clone())
                .join("chat-workspace"),
            name: "Chat".into(),
        };
        let pi_checks = PiChecks::default();
        let window_id = window.window_handle().window_id();
        let closing_checks = pi_checks.clone();
        let closed = cx.on_window_closed(move |_, closed_id| {
            if closed_id == window_id {
                closing_checks.begin_shutdown();
            }
        });
        let draft_bytes = Arc::new(persistence::DraftStore::new(
            &state_dir,
            cx.background_executor().clone(),
        ));
        let project_writer = state_writer::ProjectWriter::new(
            state_file_path(&state_dir),
            cx.background_executor().clone(),
            crate::local_state::save_projects,
        );
        project_writer.initialize(project_persistence::snapshot(&projects, &HashSet::new()));
        let quitting_projects = project_writer.clone();
        let quitting_drafts = draft_bytes.clone();
        let quitting_checks = pi_checks.clone();
        let quit = cx.on_app_quit(move |_, cx| {
            // App-level hook also covers Quit while the window is still open.
            quitting_checks.begin_shutdown();
            let checks = quitting_checks.clone();
            let drafts = quitting_drafts.clone();
            let revision = drafts.writer.revision();
            let projects = quitting_projects.clone();
            let project_revision = projects.revision();
            cx.background_spawn(async move {
                checks.shutdown();
                let _ = persistence::write_drafts(&drafts, revision).await;
                let _ = projects.flush(project_revision).await;
            })
        });
        let mut view = Self {
            projects,
            project_restore_failed,
            project_load_warning,
            project_writer,
            project_save_status: project_persistence::ProjectSaveStatus::Unchanged,
            project_save_generation: 0,
            pending_project_removals: HashSet::new(),
            chat_group,
            collapsed_groups: HashSet::new(),
            pi_launch,
            pi_checks,
            _pi_lifecycle: [closed, quit],
            quit_dialog: None,
            resume_chooser: None,
            resume_pending: false,
            sidebar_resume: None,
            rename_edit: None,
            session_info_dialog: None,
            tree_dialog: None,
            fork_dialog: None,
            compact_dialog: None,
            delete_dialog: None,
            quit_generation: 0,
            quit_focus: cx.focus_handle(),
            selected: None,
            state_dir,
            chats: HashMap::new(),
            saved_sidebar: HashMap::new(),
            draft_bytes,
            selected_chat: None,
            last_selected_chat: HashMap::new(),
            next_chat_id: 0,
            composer_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            workspace_focus: cx.focus_handle(),
            composer_selection: 0..0,
            composer_selection_reversed: false,
            composer_marked_range: None,
            composer_selection_anchor: None,
            composer_layout: None,
            composer_scroll: gpui::ScrollHandle::new(),
            composer_reveal_caret: false,
            composer_goal_x: None,
        };
        view.restore_drafts(cx);
        // Launch/discovery alone must not rewrite healthy legacy files.
        view.draft_bytes.writer.initialize(view.draft_snapshot());
        for project in view
            .sidebar_groups()
            .filter(|(_, p)| p.is_available())
            .map(|(_, p)| p.path.clone())
        {
            view.discover_sidebar_sessions(project, cx);
        }
        view
    }
    /// The projects added through the folder picker, in the order they were
    /// added.
    #[must_use]
    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    /// The selected user project, or `None` for standalone Chat/no selection.
    #[must_use]
    pub fn selected_project(&self) -> Option<&Project> {
        match self.selected {
            Some(SidebarGroup::Project(ix)) => self.projects.get(ix),
            _ => None,
        }
    }

    fn sidebar_groups(&self) -> impl Iterator<Item = (SidebarGroup, &Project)> {
        std::iter::once((SidebarGroup::Chat, &self.chat_group)).chain(
            self.projects
                .iter()
                .enumerate()
                .map(|(ix, project)| (SidebarGroup::Project(ix), project)),
        )
    }

    fn group_context(&self, group: SidebarGroup) -> Option<&Project> {
        match group {
            SidebarGroup::Chat => Some(&self.chat_group),
            SidebarGroup::Project(ix) => self.projects.get(ix),
        }
    }

    fn selected_context(&self) -> Option<&Project> {
        self.selected
            .and_then(|group| self.group_context(group))
            .filter(|p| !self.pending_project_removals.contains(&p.path))
    }

    fn group_for_path(&self, path: &Path) -> Option<SidebarGroup> {
        self.sidebar_groups()
            .find(|(group, p)| {
                p.path == path
                    && !self.pending_project_removals.contains(&p.path)
                    && (*group == SidebarGroup::Chat || p.is_available())
            })
            .map(|(group, _)| group)
    }

    fn prepare_working_context(&self, path: PathBuf, id: u64, cx: &Context<Self>) {
        let owner = path.clone();
        let state_dir = self.state_dir.clone();
        let launch = self.pi_launch.clone();
        let standalone = owner == self.chat_group.path;
        let prepare = cx.background_spawn(async move {
            if standalone {
                // Never inherit a project's repository or silently allocate a
                // worktree for a project-independent chat.
                std::fs::create_dir_all(&owner).map_err(|error| format!(
                    "Could not prepare the standalone Chat folder: {error}. Check app-state storage and retry working context."
                ))?;
                Ok(WorkingContext {
                    path: owner,
                    isolated: false,
                    missing: false,
                    shared_reason: Some("Standalone chat in the app-managed Chat folder; no project is attached."),
                })
            } else {
                WorkingContext::create(&owner, &state_dir, &launch)
            }
        });
        let owner = path;
        cx.spawn(async move |this, cx| {
            let context = prepare.await;
            let effective = context.as_ref().ok().map(|context| context.path.clone());
            let _ = this.update(cx, |this, cx| {
                // Quit has committed its final snapshot. Do not adopt a late
                // preparation result after closing durable-state admissions.
                if this.pi_checks.is_closed() {
                    return;
                }
                if let Some(chat) = this
                    .chats
                    .get_mut(&owner)
                    .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
                {
                    chat.working_context = Some(context);
                    this.cache_drafts();
                    cx.notify();
                }
            });
            if let Some(effective) = effective {
                let _ = this.update(cx, |this, cx| {
                    this.inspect_pi_defaults(owner, id, effective, cx);
                });
            }
        })
        .detach();
    }

    fn inspect_pi_defaults(&self, path: PathBuf, id: u64, cwd: PathBuf, cx: &Context<Self>) {
        let launch = self.pi_launch.clone();
        let checks = self.pi_checks.clone();
        let inspect = cx.background_spawn(async move { launch.inspect(&cwd, &checks) });
        cx.spawn(async move |this, cx| {
            let selections = inspect.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(chat) = this
                    .chats
                    .get_mut(&path)
                    .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
                    && chat.preview_pending
                {
                    match selections {
                        Ok(selections) => {
                            chat.record_selections(selections);
                            chat.pi_selection_error = None;
                        }
                        Err(error) => chat.pi_selection_error = Some(error),
                    }
                    chat.preview_pending = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_pi_choices(&mut self, cx: &mut Context<Self>) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|chats| chats.iter_mut().find(|chat| chat.id == *id))
        {
            chat.choices_expanded = !chat.choices_expanded;
            cx.notify();
        }
    }

    fn scroll_pi_choices(&self, key: &str, cx: &mut Context<Self>) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let Some(chat) = self
            .chats
            .get(path)
            .and_then(|chats| chats.iter().find(|c| c.id == *id))
        else {
            return;
        };
        let scroll = &chat.choices_scroll;
        let mut offset = scroll.offset();
        match key {
            "up" => offset.y += px(24.),
            "down" => offset.y -= px(24.),
            "pageup" => offset.y += scroll.bounds().size.height,
            "pagedown" => offset.y -= scroll.bounds().size.height,
            "home" => offset.y = px(0.),
            "end" => offset.y = -scroll.max_offset().y,
            _ => return,
        }
        offset.y = offset.y.clamp(-scroll.max_offset().y, px(0.));
        scroll.set_offset(offset);
        cx.stop_propagation();
        cx.notify();
    }

    fn retry_working_context(&mut self, cx: &mut Context<Self>) {
        let Some((path, id)) = self.selected_chat.clone() else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(&path)
            .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
        else {
            return;
        };
        if !matches!(chat.working_context, Some(Err(_))) {
            return;
        }
        chat.working_context = None;
        self.cache_drafts();
        self.prepare_working_context(path, id, cx);
        cx.notify();
    }

    /// Opens a fresh unsent chat in the selected sidebar group.
    /// Project chats keep their project context; standalone chats use the
    /// app-managed Chat folder. Drafts and working paths survive restarts.
    pub fn new_chat(&mut self, cx: &mut Context<Self>) {
        self.cancel_sidebar_resume();
        let Some(project) = self.selected_context() else {
            return;
        };
        if self.selected != Some(SidebarGroup::Chat) && !project.is_available() {
            return;
        }
        let path = project.path.clone();
        self.collapsed_groups.remove(&path);
        let id = self.next_chat_id;
        self.next_chat_id += 1;
        self.chats
            .entry(path.clone())
            .or_default()
            .push(Chat::empty(id, cx));
        self.cache_drafts();
        self.prepare_working_context(path.clone(), id, cx);
        self.last_selected_chat.insert(path.clone(), id);
        self.selected_chat = Some((path, id));
        self.reset_composer_selection();
        cx.notify();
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
        if self.reject_project_change_during_shutdown("addition", cx) {
            return;
        }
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

    /// Removes the matching project from the sidebar and saved app state.
    /// This deliberately does not modify the project directory, git worktrees,
    /// Pi session history, or any association stored outside the project list.
    /// Save acknowledgment/failure is presented asynchronously in the sidebar.
    /// Metadata-only compatibility hook. The sidebar action instead asks for
    /// confirmation and deletes the project's sessions before removing its entry.
    pub fn remove_project(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.reject_project_change_during_shutdown("removal", cx) {
            return;
        }
        self.forget_project_entry(path, cx);
        self.pending_project_removals.remove(path);
        let _ = self.save_project_metadata(cx);
    }

    // Path-based in-memory cleanup. Cascades call only after both store barriers;
    // the metadata-only public hook instead queues its asynchronous save after it.
    fn forget_project_entry(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.cancel_sidebar_resume();
        let Some(index) = self
            .projects
            .iter()
            .position(|project| project.path == path)
        else {
            return;
        };
        self.projects.remove(index);
        self.collapsed_groups.remove(path);
        // Removing B is not a switch away from A. Only the owning context's
        // removal ends the active editor; preserve A's selection/preedit too.
        if self
            .selected_chat
            .as_ref()
            .is_some_and(|(owner, _)| owner == path)
        {
            self.selected_chat = None;
            self.reset_composer_selection();
        }
        self.selected = match self.selected {
            Some(SidebarGroup::Project(selected)) if selected == index => None,
            Some(SidebarGroup::Project(selected)) if selected > index => {
                Some(SidebarGroup::Project(selected - 1))
            }
            selected => selected,
        };
        cx.notify();
    }

    /// Adds the chosen directory as a project, or selects the existing
    /// project when the same directory is picked again.
    fn insert_or_select_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.reject_project_change_during_shutdown("addition", cx) {
            return;
        }
        // Canonicalize so equivalent paths (symlinks, trailing slashes)
        // resolve to the same project; keep the given path when
        // canonicalization fails.
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        if path == self.chat_group.path {
            self.select_group(SidebarGroup::Chat, cx);
            return;
        }
        if let Some(ix) = self
            .projects
            .iter()
            .position(|project| project.path == path)
        {
            // Reuse the same navigation path as the project header so
            // re-picking A restores its selected chat, not its newest chat.
            self.select_group(SidebarGroup::Project(ix), cx);
            return;
        }
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        self.discover_sidebar_sessions(path.clone(), cx);
        self.projects.push(Project {
            path,
            name: name.into(),
        });
        self.selected = Some(SidebarGroup::Project(self.projects.len() - 1));
        self.selected_chat = None;
        let _ = self.save_project_metadata(cx);
        self.reset_composer_selection();
        cx.notify();
    }

    /// Toggle only sidebar visibility; chats and their ongoing runs stay alive.
    fn toggle_group(&mut self, ix: SidebarGroup, cx: &mut Context<Self>) {
        let Some(project) = self.group_context(ix) else {
            return;
        };
        let path = project.path.clone();
        if !self.collapsed_groups.remove(&path) {
            self.collapsed_groups.insert(path);
        }
        self.select_group(ix, cx);
    }

    /// Restore the project's last selected draft, without creating or running
    /// a chat. Like the sidebar header, unavailable entries are inspectable
    /// but cannot become an active context.
    fn select_group(&mut self, ix: SidebarGroup, cx: &mut Context<Self>) {
        self.cancel_sidebar_resume();
        if let Some(project) = self.group_context(ix)
            && (ix == SidebarGroup::Chat || project.is_available())
        {
            let path = project.path.clone();
            self.selected = Some(ix);
            self.selected_chat = self.last_selected_chat.get(&path).map(|id| (path, *id));
        } else {
            self.selected = None;
            self.selected_chat = None;
        }
        self.reset_composer_selection();
        cx.notify();
    }

    /// Select only a draft actually owned by an available sidebar project.
    /// A row under another project switches both contexts together. Clicking
    /// the already active row does not destroy its selection or preedit.
    fn select_chat(&mut self, path: &Path, id: u64, cx: &mut Context<Self>) -> bool {
        self.cancel_sidebar_resume();
        let Some(ix) = self.group_for_path(path) else {
            return false;
        };
        if !self
            .chats
            .get(path)
            .is_some_and(|chats| chats.iter().any(|chat| chat.id == id))
        {
            return false;
        }
        let selected_chat = (path.to_path_buf(), id);
        if self.selected_chat.as_ref() != Some(&selected_chat) {
            self.selected_chat = Some(selected_chat);
            self.reset_composer_selection();
        }
        self.selected = Some(ix);
        self.last_selected_chat.insert(path.to_path_buf(), id);
        let preview = self
            .chats
            .get_mut(path)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
            .filter(|chat| {
                !chat.preview_pending && chat.pi_selections.is_none() && chat.history_key.is_none()
            })
            .and_then(|chat| {
                let cwd = chat.working_context.as_ref()?.as_ref().ok()?.path.clone();
                chat.preview_pending = true;
                Some(cwd)
            });
        if let Some(cwd) = preview {
            self.inspect_pi_defaults(path.to_path_buf(), id, cwd, cx);
        }
        cx.notify();
        true
    }

    fn active_message(&self) -> Option<&str> {
        let (path, id) = self.selected_chat.as_ref()?;
        self.chats
            .get(path)?
            .iter()
            .find(|chat| chat.id == *id)
            .map(|chat| chat.message.as_str())
    }

    fn active_message_mut(&mut self) -> Option<&mut String> {
        let (path, id) = self.selected_chat.as_ref()?;
        self.chats
            .get_mut(path)?
            .iter_mut()
            .find(|chat| chat.id == *id)
            .map(|chat| &mut chat.message)
    }

    fn reset_composer_selection(&mut self) {
        let end = self.active_message().map_or(0, str::len);
        self.composer_selection = end..end;
        self.composer_selection_reversed = false;
        self.composer_selection_anchor = None;
        self.composer_marked_range = None;
        self.composer_layout = None;
        self.composer_goal_x = None;
        self.composer_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.composer_reveal_caret = true;
    }

    // Native replacement ranges are UTF-16; editor state is byte-based.
    // setMarkedText updates and insertText commits both replace the active
    // preedit unless text services supply an explicit replacement range.
    fn replace_composer_text(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        replacement: &str,
    ) -> Option<std::ops::Range<usize>> {
        let fallback = self
            .composer_marked_range
            .clone()
            .unwrap_or_else(|| self.composer_selection.clone());
        let message = self.active_message_mut()?;
        let replace = range.map_or(fallback, |range| {
            byte_offset_for_utf16(message, range.start)..byte_offset_for_utf16(message, range.end)
        });
        if replace.start > replace.end
            || replace.end > message.len()
            || !message.is_char_boundary(replace.start)
            || !message.is_char_boundary(replace.end)
        {
            return None;
        }
        message.replace_range(replace.clone(), replacement);
        self.composer_goal_x = None;
        self.slash_edited();
        self.cache_drafts();
        Some(replace.start..replace.start + replacement.len())
    }

    const fn composer_cursor(&self) -> usize {
        if self.composer_selection_reversed {
            self.composer_selection.start
        } else {
            self.composer_selection.end
        }
    }

    fn select_composer_to(
        &mut self,
        head: usize,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = if !extend {
            head
        } else if self.composer_selection_reversed {
            self.composer_selection.end
        } else {
            self.composer_selection.start
        };
        self.composer_goal_x = None;
        self.composer_selection = anchor.min(head)..anchor.max(head);
        self.composer_selection_reversed = head < anchor;
        window.notify_text_selection_changed(&self.composer_focus);
        cx.notify();
    }

    fn move_composer(
        &mut self,
        right: bool,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(message) = self.active_message() else {
            return;
        };
        let cursor = self.composer_cursor();
        let head = if !extend && !self.composer_selection.is_empty() {
            if right {
                self.composer_selection.end
            } else {
                self.composer_selection.start
            }
        } else if right {
            message
                .grapheme_indices(true)
                .find_map(|(ix, _)| (ix > cursor).then_some(ix))
                .unwrap_or(message.len())
        } else {
            message
                .grapheme_indices(true)
                .rev()
                .find_map(|(ix, _)| (ix < cursor).then_some(ix))
                .unwrap_or(0)
        };
        self.select_composer_to(head, extend, window, cx);
        self.composer_reveal_caret = true;
        cx.notify();
    }

    fn copy_draft(&self, cx: &Context<Self>) {
        if !self.composer_selection.is_empty()
            && let Some(message) = self.active_message()
            && let Some(selected) = message.get(self.composer_selection.clone())
        {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(selected.to_owned()));
        }
    }

    // GPUI line metrics are f32 pixels; extremely large wrap counts may lose precision.
    #[allow(clippy::cast_precision_loss)]
    fn move_composer_vertical(
        &mut self,
        down: bool,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some((bounds, font, font_size, line_height)) = self.composer_layout.clone() else {
            return;
        };
        let Some(message) = self.active_message() else {
            return;
        };
        let run = gpui::TextRun {
            len: message.len(),
            font,
            color: window.text_style().color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let Ok(lines) = window.text_system().shape_text(
            message.to_owned().into(),
            font_size,
            &[run],
            Some((bounds.size.width - px(24.)).max(px(1.))),
            None,
        ) else {
            return;
        };
        let cursor = self.composer_cursor();
        let mut offset = 0;
        let mut y = px(0.);
        let mut position = gpui::point(px(0.), px(0.));
        for line in &lines {
            if cursor <= offset + line.len() {
                if let Some(point) = line.position_for_index(cursor - offset, line_height) {
                    position = gpui::point(point.x, y + point.y);
                }
                break;
            }
            offset += line.len() + 1;
            y += line_height * (line.wrap_boundaries().len() + 1) as f32;
        }
        let x = self.composer_goal_x.unwrap_or(position.x);
        let total_height = lines
            .iter()
            .map(|line| line_height * (line.wrap_boundaries().len() + 1) as f32)
            .fold(px(0.), |sum, height| sum + height);
        let target_y = (position.y + if down { line_height } else { -line_height })
            .clamp(px(0.), (total_height - line_height).max(px(0.)));
        let mut row_y = px(0.);
        let mut byte_offset = 0;
        let mut head = message.len();
        for (i, line) in lines.iter().enumerate() {
            let height = line_height * (line.wrap_boundaries().len() + 1) as f32;
            if target_y < row_y + height || i + 1 == lines.len() {
                let point = gpui::point(x, (target_y - row_y).max(px(0.)) + line_height * 0.5);
                let index = line
                    .closest_index_for_position(point, line_height)
                    .unwrap_or_else(|index| index);
                head = byte_offset + index;
                break;
            }
            row_y += height;
            byte_offset += line.len() + 1;
        }
        self.select_composer_to(head, extend, window, cx);
        self.composer_goal_x = Some(x);
        self.composer_reveal_caret = true;
        cx.notify();
    }

    fn delete_composer(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer_selection.is_empty() {
            self.move_composer(forward, true, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn select_all_composer(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(message) = self.active_message() {
            self.composer_selection = 0..message.len();
            self.composer_selection_reversed = false;
            window.notify_text_selection_changed(&self.composer_focus);
            cx.notify();
        }
    }

    /// The composer text area grows with the draft to a maximum height, then
    /// scrolls internally so further typing never consumes transcript space.
    /// Whenever the caret moves (edits, IME, keyboard navigation), keep it
    /// visible: shape the text the same way `composer_index_for_point` does,
    /// then convert the caret from content space into the scroll-adjusted
    /// viewport that `composer_scroll` tracks.
    // GPUI line metrics are f32 pixels; extremely large wrap counts may lose precision.
    #[allow(clippy::cast_precision_loss)]
    fn ensure_composer_caret_visible(&self, window: &Window, cx: &mut Context<Self>) {
        let Some((bounds, font, font_size, line_height)) = self.composer_layout.clone() else {
            return;
        };
        let Some(message) = self.active_message() else {
            return;
        };
        let text_width = (bounds.size.width - px(24.)).max(px(1.));
        let run = gpui::TextRun {
            len: message.len(),
            font,
            color: window.text_style().color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let Ok(lines) = window.text_system().shape_text(
            message.to_owned().into(),
            font_size,
            &[run],
            Some(text_width),
            None,
        ) else {
            return;
        };
        let cursor_byte = self.composer_cursor();
        let mut caret_top = px(0.);
        let mut y = px(0.);
        let mut byte_offset = 0;
        for (index, line) in lines.iter().enumerate() {
            let line_height_total = line_height * (line.wrap_boundaries().len() + 1) as f32;
            let line_start = byte_offset;
            let line_end = line_start + line.len();
            if (line_start..=line_end).contains(&cursor_byte) || index + 1 == lines.len() {
                let index_in_line = cursor_byte.saturating_sub(line_start).min(line.len());
                if let Some(position) = line.position_for_index(index_in_line, line_height) {
                    caret_top = y + position.y;
                }
            }
            y += line_height_total;
            byte_offset += line.len();
            if byte_offset < message.len() && message.as_bytes()[byte_offset] == b'\n' {
                byte_offset += 1;
            }
        }
        let caret_bottom = caret_top + line_height;
        let offset = self.composer_scroll.offset();
        let visible_height = self.composer_scroll.bounds().size.height;
        // The viewport shows the content band [-offset.y, -offset.y + height];
        // scroll the smallest distance that brings the whole caret line back.
        let margin = px(8.);
        let desired = if caret_bottom > -offset.y + visible_height - margin {
            -(caret_bottom - visible_height + margin)
        } else if caret_top < -offset.y + margin {
            -(caret_top - margin)
        } else {
            offset.y
        };
        let desired = desired.clamp(-(y - visible_height).max(px(0.)), px(0.));
        if desired != offset.y {
            self.composer_scroll
                .set_offset(gpui::point(px(0.), desired));
            cx.notify();
        }
    }

    /// One click captures one prompt. Readiness failures don't consume it;
    /// later edits never get submitted implicitly. RPC I/O stays off the UI.
    fn send(&mut self, cx: &mut Context<Self>) {
        if self.active_message().is_some_and(slash::is_command_draft) {
            return;
        }
        self.submit_send(None, cx);
    }

    /// Opens the system file picker and attaches every chosen file to the
    /// chat selected at click time, so the model can see them in its next
    /// prompt. Cancellation or a receive error attaches nothing; the click's
    /// selection is captured first so a sidebar switch while the picker is
    /// open cannot retarget the addition.
    pub fn attach_files(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.selected_chat.clone() else {
            return;
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files to the next prompt".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let _ = this.update(cx, |view, cx| {
                    view.add_attachments(&target, paths, cx);
                });
            }
        })
        .detach();
    }

    /// Adds picker-selected paths to one chat's attachments, skipping paths
    /// the chat already has.
    fn add_attachments(
        &mut self,
        target: &(PathBuf, u64),
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self
            .chats
            .get_mut(&target.0)
            .and_then(|chats| chats.iter_mut().find(|chat| chat.id == target.1))
        else {
            return;
        };
        for path in paths {
            if !chat.attachments.contains(&path) {
                chat.attachments.push(path);
            }
        }
        cx.notify();
    }

    /// Removes one attached file by index from the next prompt; when the
    /// last attachment leaves, the indicator UI state resets so a stale
    /// pinned list can never reappear with the next attachment.
    fn remove_attachment(&mut self, index: usize, cx: &mut Context<Self>) {
        self.set_attachment_ui(cx, |chat| {
            if index < chat.attachments.len() {
                chat.attachments.remove(index);
            }
            if chat.attachments.is_empty() {
                chat.attachments_icon_hover = false;
                chat.attachments_popup_hover = false;
                chat.attachments_list_pinned = false;
            }
        });
    }

    /// Dismisses the attached-name list when a press lands outside both the
    /// indicator and the list itself, mirroring `dismiss_picker_outside`:
    /// the dismissal never consumes the click, so the control underneath
    /// still receives it.
    fn dismiss_attachments_outside(
        &mut self,
        point: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.set_attachment_ui(cx, |chat| {
            let list_open = !chat.attachments.is_empty()
                && (chat.attachments_icon_hover
                    || chat.attachments_popup_hover
                    || chat.attachments_list_pinned);
            if list_open && !chat.attachments_popup_scroll.bounds().contains(&point) {
                chat.attachments_list_pinned = false;
            }
        });
    }

    /// Applies one attachment-UI state change to the selected chat and
    /// repaints; used by the indicator's hover and pin listeners.
    fn set_attachment_ui(&mut self, cx: &mut Context<Self>, update: impl FnOnce(&mut Chat)) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|chats| chats.iter_mut().find(|chat| chat.id == *id))
        {
            update(chat);
            cx.notify();
        }
    }

    fn resolve_shared_run(&mut self, proceed: bool, cx: &mut Context<Self>) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let pending = self
            .chats
            .get_mut(path)
            .and_then(|chats| chats.iter_mut().find(|chat| chat.id == *id))
            .and_then(|chat| chat.pending_send.take());
        if proceed && let Some(pending) = pending {
            self.submit_send(Some(pending), cx);
        }
        // Cancel only dismisses: no readiness, child, prompt, or draft change.
        cx.notify();
    }

    /// SPI-024: requests cancellation of the selected chat's active run only.
    /// Stop and Esc share this path; the run stays visible (Stopping) until Pi
    /// confirms, and a failed attempt may retry here.
    fn stop_run(&mut self, cx: &mut Context<Self>) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(path)
            .and_then(|chats| chats.iter_mut().find(|chat| chat.id == *id))
        else {
            return;
        };
        if chat.chat_runtime.is_closed() {
            return;
        }
        match chat.chat_runtime.activity() {
            chat_runtime::Activity::Running => {
                chat.chat_runtime.request_stop();
                if let Some(stop) = &chat.stop {
                    stop.request();
                }
                cx.notify();
            }
            chat_runtime::Activity::Stopping => {
                // Retry only a failed attempt; an in-flight confirmation is
                // neither duplicated nor cancelled.
                if let Some(stop) = &chat.stop
                    && stop.outcome() == StopOutcome::Failed
                {
                    stop.request();
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    // Send-submission sequence (pending-send, worktree, run handoff) kept whole. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    fn submit_send(&mut self, approved: Option<PendingSend>, cx: &mut Context<Self>) {
        let Some((path, id)) = self.selected_chat.clone() else {
            return;
        };
        if !path.is_absolute() || !path.is_dir() {
            return;
        }
        let Some(chat) = self
            .chats
            .get_mut(&path)
            .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
        else {
            return;
        };
        if approved.as_ref().map_or_else(
            || chat.message.trim().is_empty(),
            |pending| pending.prompt.trim().is_empty(),
        ) || chat.is_busy()
            || chat.chat_runtime.is_closed()
            || chat.pending_send.is_some()
        {
            return;
        }
        let Some(Ok(context)) = &chat.working_context else {
            return;
        };
        if !context.path.is_absolute() || !context.path.is_dir() {
            chat.readiness = Some(Readiness::WorkingFolderUnavailable);
            cx.notify();
            return;
        }
        let allow_concurrent = approved.is_some();
        let PendingSend {
            cwd,
            prompt,
            model,
            thinking,
        } = approved.unwrap_or_else(|| PendingSend {
            cwd: context.path.clone(),
            prompt: chat.message.clone(),
            model: chat.next_model.clone(),
            thinking: chat.next_thinking.clone(),
        });
        // The guards above guarantee an idle chat; preparation reserves the
        // readiness/claim slot until the run dispatches or settlement returns.
        chat.chat_runtime.begin_preparing();
        chat.readiness = None;
        chat.run_error = None;
        chat.session_notice = None;
        chat.completed_pi = false;
        let launch = self.pi_launch.clone();
        let checks = self.pi_checks.clone();
        let association_state = self.state_dir.clone();
        let claim_cwd = cwd.clone();
        let claim =
            cx.background_spawn(async move { checks.claim_run(&claim_cwd, allow_concurrent) });
        cx.spawn(async move |this, cx| {
            // Reservation precedes both child startup and retained-session I/O.
            // Keep it through failures/reaping as well as a normal settled turn.
            let active_run = match claim.await {
                Ok(Some(run)) => run,
                result => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(chat) = this
                            .chats
                            .get_mut(&path)
                            .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
                        {
                            chat.chat_runtime.settle_preparing();
                            match result {
                                Ok(None) => {
                                    chat.pending_send = Some(PendingSend {
                                        cwd,
                                        prompt,
                                        model,
                                        thinking,
                                    });
                                }
                                Err(error) => chat.readiness = Some(error),
                                Ok(Some(_)) => unreachable!(),
                            }
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let existing = this
                .update(cx, |this, _| {
                    if this.pi_checks.is_closed() {
                        return None;
                    }
                    this.chats
                        .get_mut(&path)
                        .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
                        .map(|chat| {
                            // Once actual session readiness begins, a late preview
                            // must not overwrite it. A concurrency warning/Cancel
                            // before this point still allows discovery to finish.
                            chat.preview_pending = false;
                            chat.session.take()
                        })
                })
                .ok()
                .flatten();
            let Some(existing) = existing else {
                return;
            };
            let had_session = existing.is_some();
            let owner = path.clone();
            let check = cx.background_spawn(async move {
                let ready = launch
                    .prepare(&active_run, existing, model.as_ref(), thinking.as_deref())
                    .and_then(|session| {
                        if session.selections().available()
                            && let Err(error) = session.bind(&association_state, &owner)
                        {
                            return Err(Box::new(crate::pi::PreparationFailure {
                                selections: Some(session.selections().clone()),
                                session: Some(Box::new(session)),
                                error,
                            }));
                        }
                        Ok(session)
                    });
                (ready, active_run)
            });
            let (ready, active_run) = check.await;
            let mut session = match ready {
                Ok(session) => session,
                Err(failure) => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(chat) = this
                            .chats
                            .get_mut(&path)
                            .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
                        {
                            chat.chat_runtime
                                .fail_preparing(had_session && failure.session.is_none());
                            chat.session = failure.session.map(|session| *session);
                            chat.readiness = Some(failure.error);
                            chat.pi_selection_error = Some(failure.error);
                            if let Some(selections) = failure.selections {
                                chat.record_selections(selections);
                            }
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let dispatched_stop = StopControl::new();
            let dispatched = this
                .update(cx, |this, cx| {
                    if this.pi_checks.is_closed() {
                        return None;
                    }
                    let chat = this
                        .chats
                        .get_mut(&path)
                        .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))?;
                    chat.history_key.clone_from(&session.history_key);
                    if session.session_name.is_some() {
                        chat.title.clone_from(&session.session_name);
                    }
                    this.cache_drafts();
                    let chat = this.chats.get_mut(&path)?.iter_mut().find(|c| c.id == id)?;
                    let selections = session.selections().clone();
                    let available = selections.available();
                    let model_available = selections.model_available();
                    chat.record_selections(selections);
                    chat.pi_selection_error = None;
                    if !available {
                        chat.readiness = Some(if model_available {
                            Readiness::ThinkingUnavailable
                        } else {
                            Readiness::ProviderUnavailable
                        });
                        cx.notify();
                        return None;
                    }
                    if !path.is_dir()
                        || !chat.working_context.as_ref().is_some_and(|context| {
                            context.as_ref().is_ok_and(|context| context.path.is_dir())
                        })
                    {
                        chat.readiness = Some(Readiness::WorkingFolderUnavailable);
                        cx.notify();
                        return None;
                    }
                    chat.response_model.clone_from(&session.selections().model);
                    chat.response_thinking
                        .clone_from(&session.selections().thinking);
                    // Nothing can change the activity while Preparing, so this
                    // always succeeds; the generation identifies the run for
                    // stale-completion checks at settlement.
                    let Some(run_generation) = chat.chat_runtime.begin_run() else {
                        cx.notify();
                        return None;
                    };
                    chat.stop = Some(dispatched_stop.clone());
                    chat.run_stopped = false;
                    chat.turn_serial += 1;
                    let turn_serial = chat.turn_serial;
                    let user_index = chat.messages.len();
                    // Attachments belong to the dispatched turn: consume them
                    // here and keep only the compact path summary in the bubble.
                    let attachments = std::mem::take(&mut chat.attachments);
                    chat.attachments_icon_hover = false;
                    chat.attachments_popup_hover = false;
                    chat.attachments_list_pinned = false;
                    let bubble = if attachments.is_empty() {
                        prompt.clone()
                    } else {
                        format!("{prompt}{}", attachments::transcript_summary(&attachments))
                    };
                    chat.files.dirty = true;
                    chat.transcript_scroll.scroll_to_bottom();
                    chat.messages.push(ChatMessage {
                        role: "You".to_owned(),
                        sent_at: Some(SystemTime::now()),
                        entry: TranscriptEntry::Text(bubble),
                    });
                    // Preserve edits made during readiness. Clear only the submitted
                    // snapshot, never a newer draft or another chat's selection.
                    let cleared = chat.message == prompt;
                    if cleared {
                        chat.message.clear();
                    }
                    if cleared && this.selected_chat.as_ref() == Some(&(path.clone(), id)) {
                        this.reset_composer_selection();
                    }
                    this.cache_drafts();
                    cx.notify();
                    Some((turn_serial, user_index, run_generation, attachments))
                })
                .ok()
                .flatten();
            let Some((turn_serial, user_index, run_generation, attachments)) = dispatched else {
                // No prompt was dispatched. A valid idle conversation survives
                // unavailable thinking/context checks so retry never loses history.
                let mut discarded = Some(session);
                let _ = this.update(cx, |this, _| {
                    if had_session
                        && !this.pi_checks.is_closed()
                        && let Some(chat) = this
                            .chats
                            .get_mut(&path)
                            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
                    {
                        chat.session = discarded.take();
                    }
                });
                // Drop only queues cleanup. Keep Preparing and the run claim
                // until a discarded first connection has actually been reaped;
                // otherwise an immediate retry conflicts with its own writer.
                // Even a missing view/chat must close off the foreground.
                cx.background_spawn(async move {
                    if let Some(session) = discarded {
                        session.close();
                    }
                    drop(active_run);
                })
                .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(chat) = this
                        .chats
                        .get_mut(&path)
                        .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
                    {
                        chat.chat_runtime.settle_preparing();
                        cx.notify();
                    }
                });
                return;
            };
            // The sent prompt composes attachments off the UI thread; the
            // transcript bubble only carries the compact path summary.
            let draft = prompt.clone();
            // Coalesce snapshots in one bounded mailbox. A fast provider cannot
            // queue an unbounded transcript copy per token or block the UI.
            let latest = Arc::new(Mutex::new(None));
            let pending = latest.clone();
            let (mut wake, mut updates) = futures::channel::mpsc::channel(1);
            let run = cx.background_spawn(async move {
                let submitted = attachments::sent_prompt(&draft, &attachments);
                let result = session.run(
                    &submitted,
                    &active_run,
                    Some(&dispatched_stop),
                    |messages| {
                        *pending.lock().unwrap() = Some(messages.to_vec());
                        let _ = wake.try_send(());
                    },
                );
                let session = if result.usable {
                    Some(session)
                } else {
                    session.close();
                    None
                };
                // An unusable child has been dropped/reaped before releasing
                // its path. Settled usable children stay idle between turns.
                drop(active_run);
                (session, result, attachments)
            });
            let response_start = user_index + 1;
            while updates.next().await.is_some() {
                let snapshot = latest.lock().unwrap().take();
                if let Some(messages) = snapshot {
                    let _ = this.update(cx, |this, cx| {
                        if this.pi_checks.is_closed() {
                            return;
                        }
                        if let Some(chat) = this
                            .chats
                            .get_mut(&path)
                            .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
                            .filter(|chat| {
                                chat.chat_runtime.activity().is_run()
                                    && chat.turn_serial == turn_serial
                            })
                        {
                            chat.replace_turn_entries(response_start, messages);
                            cx.notify();
                        }
                    });
                }
            }
            let (session, result, attachments) = run.await;
            let _ = this.update(cx, |this, cx| {
                if this.pi_checks.is_closed() {
                    return;
                }
                if let Some(chat) = this
                    .chats
                    .get_mut(&path)
                    .and_then(|chats| chats.iter_mut().find(|chat| chat.id == id))
                {
                    if !chat.chat_runtime.activity().is_run() || chat.turn_serial != turn_serial {
                        return;
                    }
                    chat.stop = None;
                    chat.chat_runtime.settle_run(run_generation, !result.usable);
                    chat.run_stopped = result.stopped;
                    chat.completed_pi =
                        result.accepted && result.error.is_none() && !result.stopped;
                    chat.run_error = result.error;
                    chat.session = session;
                    let restored = !result.accepted && chat.message.is_empty();
                    if !result.accepted {
                        // Acceptance was not confirmed. Retain the captured text
                        // even if the user has already started another draft.
                        if let Some(message) = chat.messages.get_mut(user_index) {
                            "Not sent (acceptance unconfirmed)".clone_into(&mut message.role);
                        }
                        // Re-offer the attachments this turn consumed unless a
                        // newer attachment already occupies their slots.
                        for attachment_path in attachments {
                            if !chat.attachments.contains(&attachment_path) {
                                chat.attachments.push(attachment_path);
                            }
                        }
                        if restored {
                            chat.message = prompt;
                        }
                    }
                    // Final result replaces only this turn's response rows,
                    // including any snapshot coalesced just before completion.
                    chat.replace_turn_entries(response_start, result.messages);
                    if restored {
                        this.cache_drafts();
                    }
                    if restored && this.selected_chat.as_ref() == Some(&(path.clone(), id)) {
                        this.reset_composer_selection();
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_tool(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|chats| chats.iter_mut().find(|chat| chat.id == *id))
            && matches!(
                chat.messages.get(index).map(|message| &message.entry),
                Some(TranscriptEntry::Tool(_))
            )
        {
            let details = chat
                .tool_details
                .entry(index)
                .or_insert_with(|| ToolDetails {
                    expanded: false,
                    scroll: gpui::ScrollHandle::new(),
                    focus: cx.focus_handle().tab_index(0).tab_stop(true),
                });
            details.expanded = !details.expanded;
            cx.notify();
        }
    }

    /// Shrink/expand toggle for a long text bubble: flips the index in or
    /// out of `expanded_messages` so the transcript re-renders with (or
    /// without) the collapsed height cap.
    fn toggle_message_expansion(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((path, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(path)
                .and_then(|chats| chats.iter_mut().find(|chat| chat.id == *id))
            && matches!(
                chat.messages.get(index).map(|message| &message.entry),
                Some(TranscriptEntry::Text(_))
            )
        {
            if !chat.expanded_messages.remove(&index) {
                chat.expanded_messages.insert(index);
            }
            cx.notify();
        }
    }

    fn scroll_tool(&self, index: usize, key: &str, cx: &mut Context<Self>) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let Some(scroll) = self
            .chats
            .get(path)
            .and_then(|chats| chats.iter().find(|chat| chat.id == *id))
            .and_then(|chat| chat.tool_details.get(&index))
            .filter(|details| details.expanded)
            .map(|details| &details.scroll)
        else {
            return;
        };
        let mut offset = scroll.offset();
        match key {
            "up" => offset.y += px(24.),
            "down" => offset.y -= px(24.),
            "left" => offset.x += px(24.),
            "right" => offset.x -= px(24.),
            "pageup" => offset.y += scroll.bounds().size.height,
            "pagedown" => offset.y -= scroll.bounds().size.height,
            "home" => offset = gpui::point(px(0.), px(0.)),
            "end" => offset = -scroll.max_offset(),
            _ => return,
        }
        offset.x = offset.x.clamp(-scroll.max_offset().x, px(0.));
        offset.y = offset.y.clamp(-scroll.max_offset().y, px(0.));
        scroll.set_offset(offset);
        cx.stop_propagation();
        cx.notify();
    }

    fn open_working_folder(&self, cx: &Context<Self>) {
        let Some((path, id)) = &self.selected_chat else {
            return;
        };
        let Some(context) = self
            .chats
            .get(path)
            .and_then(|chats| chats.iter().find(|chat| chat.id == *id))
            .and_then(|chat| chat.working_context.as_ref())
            .and_then(|context| context.as_ref().ok())
            .filter(|context| {
                !context.missing && context.path.is_absolute() && context.path.is_dir()
            })
        else {
            return;
        };
        // Open the directory itself, rather than selecting it in its parent.
        cx.open_with_system(&context.path);
    }

    // GPUI element tree for the workspace view; splitting would fragment the tree. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    fn workspace(&mut self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        self.discover_file_links(cx);
        let Some(project) = self.selected_context() else {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .text_lg()
                        .text_color(rgb(TEXT_SECONDARY))
                        .child(text!("No chat selected")),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT_QUIET))
                        .child(text!("Choose Chat or a project to start a chat")),
                );
        };
        let project_name = project.name.clone();
        let project_path = project.path.display().to_string();
        let is_chat_open = self.active_message().is_some();
        let view = cx.entity();
        let layout_view = view.clone();
        let focus = self.composer_focus.clone();
        if is_chat_open {
            let chat = self
                .selected_chat
                .as_ref()
                .and_then(|(path, id)| self.chats.get(path)?.iter().find(|chat| chat.id == *id))
                .expect("active chat");
            let (context_state, effective_path, context_ready) = match &chat.working_context {
                None => ("Preparing working context…", "Not ready".to_owned(), false),
                Some(Err(error)) => (error.as_str(), "Not ready".to_owned(), false),
                Some(Ok(context)) => (
                    if context.missing {
                        // SPI-032: the saved path is shown exactly as saved,
                        // even though the folder no longer exists.
                        "Missing working folder"
                    } else if self.selected == Some(SidebarGroup::Chat) {
                        "Standalone chat"
                    } else if context.isolated {
                        "Isolated"
                    } else {
                        "Shared · isolation unavailable"
                    },
                    context.path.display().to_string(),
                    true,
                ),
            };
            let context_missing = chat
                .working_context
                .as_ref()
                .is_some_and(|context| context.as_ref().is_ok_and(|context| context.missing));
            let shared_reason = chat
                .working_context
                .as_ref()
                .and_then(|context| context.as_ref().ok())
                .and_then(|context| context.shared_reason);
            let context_failed = matches!(chat.working_context, Some(Err(_)));
            let busy = chat.is_busy();
            // These labels are never painted: the Send control shows the ↑ or
            // Stop glyph, and this string only names that control for screen
            // readers, so the busy states stay text here rather than icons.
            let send_label = match chat.chat_runtime.activity() {
                chat_runtime::Activity::Preparing => "Checking Pi…",
                chat_runtime::Activity::Running => "Running…",
                chat_runtime::Activity::Stopping => "Stopping…",
                _ => "Send",
            };
            let activity_reason = chat.send_activity_reason();
            let warning = chat
                .pending_send
                .as_ref()
                .map(|pending| pending.cwd.display().to_string());
            let has_messages = !chat.messages.is_empty();
            // Routine folder metadata is represented by the header icon;
            // preparation and actionable context failures remain visible.
            let context_quiet = context_ready && !context_missing;
            let run_error = chat.run_error;
            let readiness = chat.readiness;
            let stop = chat.stop.clone();
            let run_stopped = chat.run_stopped;
            let stop_outcome = stop.as_ref().map(StopControl::outcome);
            let stoppable = chat.chat_runtime.activity().is_run();
            let stop_enabled = stop.is_some()
                && match chat.chat_runtime.activity() {
                    chat_runtime::Activity::Running => true,
                    chat_runtime::Activity::Stopping => stop_outcome == Some(StopOutcome::Failed),
                    _ => false,
                };
            let stop_description = if !stoppable {
                "Unavailable: there is no run to stop in this chat"
            } else if stop_enabled {
                "Stop this chat's run and wait for Pi to confirm; partial output and file writes are retained"
            } else {
                "Unavailable: Pi is already confirming this chat's stop"
            };
            let message = chat.message.clone();
            let can_send = !message.trim().is_empty()
                && !slash::is_command_draft(&message)
                && !busy
                && warning.is_none()
                && !chat.chat_runtime.is_closed()
                && project.is_available()
                && context_ready
                // SPI-032: a missing saved working folder disables sending.
                && !context_missing;
            let is_empty = message.is_empty();
            // SPI-033: while an inline rename draft targets this chat, its
            // header title is replaced by the focused field. Error and pending
            // guidance render beside the field, never in a dialog.
            let rename_state = self
                .rename_edit
                .as_ref()
                .filter(|edit| {
                    self.selected_chat.as_ref() == Some(&(edit.project.clone(), edit.id))
                })
                .map(|edit| (edit.input.clone(), edit.error, edit.pending));
            let selection = self.composer_selection.clone();
            let cursor = self.composer_cursor();
            let text = gpui::StyledText::new(if is_empty {
                "Write a message…".to_owned()
            } else {
                message
            })
            .with_highlights((!selection.is_empty()).then_some((
                selection.clone(),
                gpui::HighlightStyle {
                    background_color: Some(rgb(0x0036_5782).into()),
                    ..Default::default()
                },
            )));
            let text_layout = text.layout().clone();
            div()
                .debug_selector(|| "chat-workspace".to_owned())
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .child(
                    div().flex().flex_none().items_center().gap_2()
                        .child(match rename_state {
                            Some((input, error, pending)) => div()
                                .id("rename-edit")
                                .debug_selector(|| "rename-edit".to_owned())
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                // Enter saves; Escape (StopRun) cancels. This
                                // wrapper shadows the root StopRun handler
                                // while its field is in the dispatch path,
                                // mirroring the former modal rename dialog.
                                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                                    if event.keystroke.key == "enter" {
                                        this.confirm_rename(window, cx);
                                        cx.stop_propagation();
                                    }
                                }))
                                .on_action(cx.listener(|this, _: &StopRun, window, cx| {
                                    this.cancel_rename(window, cx);
                                }))
                                .child(input)
                                .children(pending.then(|| div()
                                    .id("rename-saving")
                                    .role(gpui::Role::Status)
                                    .text_sm()
                                    .text_color(rgb(TEXT_SECONDARY))
                                    .child(text!("Saving name… Wait for Pi to confirm; cancellation is unavailable once saving begins."))))
                                .children(error.map(|error| div()
                                    .id("rename-error")
                                    .role(gpui::Role::Status)
                                    .text_sm()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(text!(error))))
                                .into_any_element(),
                            None => div().flex_1().min_w_0().truncate().text_lg().text_color(rgb(TEXT_PRIMARY))
                                .child(text!(chat.name()))
                                .into_any_element(),
                        })
                        .child(Self::rename_control(chat, cx))
                        .child(div().id("open-working-folder").role(gpui::Role::Button)
                            .aria_label("Open working folder in Finder")
                            .aria_description(if context_ready && !context_missing { format!("Open this session’s effective working folder in Finder: {effective_path}") } else { "Unavailable: the session working folder is not ready or is missing".to_owned() })
                            .tab_index(0).tab_stop(context_ready && !context_missing)
                            .when(context_ready && !context_missing, gpui::Styled::cursor_pointer)
                            .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                            .child(gpui::svg().data(FOLDER_ICON_SVG).size(px(16.)).text_color(rgb(if context_ready && !context_missing { TEXT_SECONDARY } else { TEXT_DISABLED })))
                            .debug_selector(|| "open-working-folder".to_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.open_working_folder(cx)))
                            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.open_working_folder(cx); cx.stop_propagation();
                                }
                            })))
                        .child(Self::delete_control(chat, cx)),
                )
                // The folder icon opens Finder instead of expanding routine
                // metadata. Actionable context failures remain visible.
                .child(
                    div().flex().flex_col().gap_3()
                        .debug_selector(|| "working-context-details".to_owned())
                        .when(context_quiet, |view| view.h(px(0.)).overflow_hidden())
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(TEXT_SECONDARY))
                                .child(text!(format!("Working context: {project_path}")))
                                .debug_selector(|| "working-context".to_string()),
                        )
                        .child(div().id("working-context-status").role(gpui::Role::Status).max_h(px(120.)).overflow_y_scroll().flex_none()
                            .text_sm().text_color(rgb(TEXT_SECONDARY))
                            .child(text!(context_state.to_owned())))
                        .child(div().text_sm().text_color(rgb(TEXT_SECONDARY))
                            .child(text!(format!("Effective working path: {effective_path}"))))
                )
                .when_some(shared_reason, |view, reason| view.child(div().text_sm().text_color(rgb(TEXT_SECONDARY))
                    .when(context_quiet, |view| view.h(px(0.)).overflow_hidden()).child(text!(reason))))
                .when(context_failed, |view| view.child(
                    div().id("retry-working-context").role(gpui::Role::Button).aria_label("Retry working context")
                        .aria_description("Retry Git setup for this chat without sending or clearing the draft")
                        .tab_index(0).tab_stop(true).cursor_pointer().text_sm().text_color(rgb(TEXT_PRIMARY))
                        .px_3().py_1().rounded_sm().bg(rgb(0x0045_4851))
                        .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                        .child(text!("Retry working context"))
                        .debug_selector(|| "retry-working-context".to_string())
                        .on_click(cx.listener(|this, _, _, cx| this.retry_working_context(cx)))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.retry_working_context(cx);
                                cx.stop_propagation();
                            }
                        }))
                ))
                .child(
                    div().id("chat-transcript").role(gpui::Role::Group).aria_label("Chat transcript").debug_selector(|| "chat-transcript".to_string())
                        .flex_1().min_h_0().when(has_messages, |view| view.min_h(px(80.)))
                        // Bottom padding so the last bubble can scroll clear of
                        // the composer edge instead of ending flush against it.
                        .pb_4()
                        .overflow_y_scroll().track_scroll(&chat.transcript_scroll).flex().flex_col()
                        .text_sm().text_color(rgb(TEXT_PRIMARY))
                        // Same collapse as the context block: the unsent
                        // marker stays in the accessibility tree but is not
                        // painted on an otherwise clean chat pane.
                        .when(!has_messages, |view| view.child(div().h(px(0.)).overflow_hidden().child(text!("New chat · not sent"))))
                        .children(Self::render_transcript(chat, cx)),
                )
                .child(Self::render_pi_selections(chat, cx))
                .when(slash::is_command_draft(&chat.message), |view| view.child(Self::render_slash(chat, cx)))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_h(px(100.0))
                        .p_3()
                        .bg(rgb(0x0024_252a))
                        .border_1()
                        .border_color(rgb(0x0044_464d))
                        .rounded_xl()
                        .when(focus.is_focused(window), |style| style.border_color(rgb(ACCENT_BLUE)))
                        .text_sm()
                        .text_color(rgb(TEXT_PRIMARY))
                        .key_context(match (busy, slash::is_command_draft(&chat.message), chat.slash.open(&chat.message)) {
                            (true, true, true) => "ChatComposer PiBusy SlashDraft SlashOpen",
                            (true, true, false) => "ChatComposer PiBusy SlashDraft",
                            (false, true, true) => "ChatComposer SlashDraft SlashOpen",
                            (false, true, false) => "ChatComposer SlashDraft",
                            (true, false, _) => "ChatComposer PiBusy",
                            _ => "ChatComposer",
                        })
                        .on_action(cx.listener(|this, _: &SlashUp, w, cx| this.slash_key("up", w, cx)))
                        .on_action(cx.listener(|this, _: &SlashDown, w, cx| this.slash_key("down", w, cx)))
                        .on_action(cx.listener(|this, _: &SlashHome, w, cx| this.slash_key("home", w, cx)))
                        .on_action(cx.listener(|this, _: &SlashEnd, w, cx| this.slash_key("end", w, cx)))
                        .on_action(cx.listener(|this, _: &SlashActivate, w, cx| this.slash_key("enter", w, cx)))
                        .on_action(cx.listener(|this, _: &SlashDismiss, w, cx| this.slash_key("escape", w, cx)))
                        .on_action(cx.listener(|this, _: &SlashOpen, w, cx| this.slash_key("open", w, cx)))
                        // Consume submission keys while busy without inserting a
                        // newline or touching the draft. Shift-Enter still edits.
                        .on_action(cx.listener(|_, _: &HoldDraft, _, _| {}))
                        .on_action(cx.listener(|this, _: &InspectPiChoices, window, cx| {
                            this.toggle_pi_choices(cx);
                            if let Some((path, id)) = &this.selected_chat
                                && let Some(chat) = this.chats.get(path).and_then(|chats| chats.iter().find(|c| c.id == *id))
                                && chat.choices_expanded
                            { chat.choices_focus.focus(window, cx); }
                        }))
                        .on_action(cx.listener(|this, _: &SendPrompt, _, cx| this.send(cx)))
                        .on_action(cx.listener(|this, _: &InsertNewline, window, cx| {
                            this.replace_text_in_range(None, "\n", window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &CopyDraft, _, cx| this.copy_draft(cx)))
                        .on_action(cx.listener(|this, _: &CutDraft, window, cx| {
                            this.copy_draft(cx);
                            if !this.composer_selection.is_empty() {
                                this.replace_text_in_range(None, "", window, cx);
                            }
                        }))
                        .on_action(cx.listener(|this, _: &PasteDraft, window, cx| {
                            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                                this.replace_text_in_range(None, &text.replace("\r\n", "\n").replace('\r', "\n"), window, cx);
                            }
                        }))
                        .on_action(cx.listener(|this, _: &Up, window, cx| this.move_composer_vertical(false, false, window, cx)))
                        .on_action(cx.listener(|this, _: &Down, window, cx| this.move_composer_vertical(true, false, window, cx)))
                        .on_action(cx.listener(|this, _: &SelectUp, window, cx| this.move_composer_vertical(false, true, window, cx)))
                        .on_action(cx.listener(|this, _: &SelectDown, window, cx| this.move_composer_vertical(true, true, window, cx)))
                        .on_action(cx.listener(|this, _: &Backspace, window, cx| {
                            this.delete_composer(false, window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &Delete, window, cx| {
                            this.delete_composer(true, window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &Left, window, cx| {
                            this.move_composer(false, false, window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &Right, window, cx| {
                            this.move_composer(true, false, window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &SelectLeft, window, cx| {
                            this.move_composer(false, true, window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &SelectRight, window, cx| {
                            this.move_composer(true, true, window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                            this.select_all_composer(window, cx);
                        }))
                        .id("chat-composer")
                        .role(gpui::Role::MultilineTextInput)
                        .aria_label("Message composer")
                        .accessibility_id("chat.composer")
                        .cursor(gpui::CursorStyle::IBeam)
                        .flex()
                        .flex_col()
                        // Attachment indicator in the card's top-left corner
                        // while files are attached: one file icon whose hover —
                        // or click/Enter pin for keyboard users — opens the
                        // attached file names upward above the card, like the
                        // settings pickers. Never their folders.
                        .when(!chat.attachments.is_empty(), |view| {
                            let list_open = chat.attachments_icon_hover
                                || chat.attachments_popup_hover
                                || chat.attachments_list_pinned;
                            let names: Vec<String> = chat
                                .attachments
                                .iter()
                                .map(|path| {
                                    path.file_name().map_or_else(
                                        || path.display().to_string(),
                                        |name| name.to_string_lossy().into_owned(),
                                    )
                                })
                                .collect();
                            view.child(
                                div().flex_none().w_full().flex().justify_start().pb_2()
                                    .child(div().relative()
                                        .child(div().id("attached-files-indicator")
                                            .role(gpui::Role::Button)
                                            .aria_label(format!("{} attached files", chat.attachments.len()))
                                            .aria_description("Hover, or click or press Enter to pin, a list of the attached file names")
                                            .tab_index(0).tab_stop(true)
                                            .cursor_pointer()
                                            .px_1().rounded_sm()
                                            .hover(|style| style.bg(rgb(0x003a_3d44)))
                                            .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                                            .child(gpui::svg().data(FILE_OUTLINE_ICON_SVG).size(px(16.)).text_color(rgb(TEXT_SECONDARY)))
                                            .debug_selector(|| "attached-files-indicator".to_string())
                                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                                this.set_attachment_ui(cx, |chat| chat.attachments_icon_hover = *hovered);
                                            }))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_attachment_ui(cx, |chat| {
                                                    chat.attachments_list_pinned = !chat.attachments_list_pinned;
                                                });
                                            }))
                                            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                                    this.set_attachment_ui(cx, |chat| {
                                                        chat.attachments_list_pinned = !chat.attachments_list_pinned;
                                                    });
                                                    cx.stop_propagation();
                                                }
                                            }))
                                            // Any press outside the indicator and its list
                                            // dismisses it without consuming the click, as
                                            // the settings pickers' outside handlers do.
                                            .on_mouse_down_out(cx.listener(
                                                |this, event: &gpui::MouseDownEvent, _, cx| {
                                                    this.dismiss_attachments_outside(event.position, cx);
                                                },
                                            )))
                                        .when(list_open, |view| view.child(
                                            div().id("attached-files-list")
                                                .role(gpui::Role::Group)
                                                .aria_label("Attached file names")
                                                .occlude()
                                                .absolute().bottom_full().left_0()
                                                // Lift clear of the card edge, as
                                                // the settings pickers lift above
                                                // the editor.
                                                .mb(px(16.))
                                                .w(px(240.)).max_h(px(160.)).overflow_y_scroll().track_scroll(&chat.attachments_popup_scroll)
                                                .flex().flex_col().py_1()
                                                .bg(rgb(0x001b_1c20)).rounded_lg().border_1().border_color(rgb(0x003a_3d44)).shadow_lg()
                                                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                                                .on_mouse_up(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                                                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                                    this.set_attachment_ui(cx, |chat| chat.attachments_popup_hover = *hovered);
                                                }))
                                                .debug_selector(|| "attached-files-list".to_string())
                                                .children(names.into_iter().enumerate().map(|(index, name)| {
                                                    let label = name.clone();
                                                    let remove_label =
                                                        format!("Remove {name} from the next prompt");
                                                    div()
                                                        .id(format!("attached-file-row-{index}"))
                                                        .role(gpui::Role::ListItem)
                                                        .aria_label(label)
                                                        .flex().items_center().justify_between().gap_2().px_3().py_1()
                                                        .child(gpui::svg().data(FILE_OUTLINE_ICON_SVG).size(px(14.)).text_color(rgb(TEXT_SECONDARY)))
                                                        .child(div().flex_grow_1().min_w_0().truncate().text_sm().text_color(rgb(TEXT_PRIMARY)).child(text!(name)))
                                                        // The close control on the row's far side removes
                                                        // this attachment from the next prompt; the list
                                                        // stays open for any remaining names.
                                                        .child(div().id(format!("attached-file-remove-{index}"))
                                                            .role(gpui::Role::Button)
                                                            .aria_label(remove_label)
                                                            .cursor_pointer().flex_none()
                                                            .size(px(20.)).rounded_sm()
                                                            .flex().items_center().justify_center()
                                                            .hover(|style| style.bg(rgb(0x003a_3d44)))
                                                            .debug_selector(move || format!("attached-file-remove-{index}"))
                                                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                                                            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                                                            .child(gpui::svg().data(CLOSE_ICON_SVG).size(px(12.)).text_color(rgb(TEXT_SECONDARY)))
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                this.remove_attachment(index, cx);
                                                            })))
                                                }))
                                        ))
                                    )
                            )
                        })
                        .child(self.render_composer_controls(chat, cx))
                        // The text area grows with the draft to a maximum
                        // height (also capped at a quarter of the window), then
                        // scrolls internally to preserve transcript space.
                        .child(
                            div().id("composer-text-area").track_focus(&focus).w_full().flex_grow_1().min_h_0().max_h(px(240.).min(window.viewport_size().height * 0.25))
                                .overflow_y_scroll().track_scroll(&self.composer_scroll)
                                .debug_selector(|| "composer-text-area".to_owned())
                                .child(div().relative().flex_none().w_full()
                                .child(gpui::InteractiveText::new("composer-text", text))
                                .child(canvas(
                                move |bounds, window, cx| {
                                    let style = window.text_style();
                                    let font_size = style.font_size.to_pixels(window.rem_size());
                                    let line_height =
                                        style.line_height_in_pixels(window.rem_size());
                                    layout_view.update(cx, |this, cx| {
                                        // Keep the existing padded hit-test contract,
                                        // but derive it from the scroll-adjusted text bounds.
                                        this.composer_layout = Some((
                                            Bounds::new(
                                                bounds.origin - gpui::point(px(12.), px(12.)),
                                                bounds.size + size(px(24.), px(24.)),
                                            ),
                                            style.font(), font_size, line_height,
                                        ));
                                        if this.composer_reveal_caret {
                                            this.composer_reveal_caret = false;
                                            this.ensure_composer_caret_visible(window, cx);
                                        }
                                    });
                                },
                                move |bounds, (), window, cx| {
                                    window.handle_input(
                                        &focus,
                                        ElementInputHandler::new(bounds, view),
                                        cx,
                                    );
                                    if focus.is_focused(window)
                                        && selection.is_empty()
                                        && let Some(position) =
                                            text_layout.position_for_index(cursor)
                                    {
                                        window.paint_quad(gpui::fill(
                                            Bounds::new(
                                                position,
                                                size(px(1.), window.line_height()),
                                            ),
                                            rgb(TEXT_PRIMARY),
                                        ));
                                    }
                                },
                            )
                            .absolute()
                            .inset_0()))
                        )
                        // Footer controls sit above the canvas so their clicks
                        // are hit before the card's caret-placement listener.
                        .child(Self::render_composer_footer(
                            cx,
                            can_send,
                            send_label,
                            activity_reason,
                            stoppable.then_some((stop_enabled, stop_description)),
                        ))
                        .debug_selector(|| "chat-composer".to_string())
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                                window.focus(&this.composer_focus, cx);
                                if let Some(message) = this.active_message()
                                    && let Some(index) = composer_index_for_point(
                                        message,
                                        this.composer_layout.as_ref(),
                                        event.position,
                                        window,
                                    )
                                {
                                    let head = byte_offset_for_utf16(message, index);
                                    this.select_composer_to(
                                        head,
                                        event.modifiers.shift,
                                        window,
                                        cx,
                                    );
                                    this.composer_selection_anchor =
                                        Some(if this.composer_selection_reversed {
                                            this.composer_selection.end
                                        } else {
                                            this.composer_selection.start
                                        });
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(
                            |this, event: &gpui::MouseMoveEvent, window, cx| {
                                if event.pressed_button != Some(gpui::MouseButton::Left) {
                                    return;
                                }
                                let Some(message) = this.active_message() else {
                                    return;
                                };
                                let Some(index) = composer_index_for_point(
                                    message,
                                    this.composer_layout.as_ref(),
                                    event.position,
                                    window,
                                ) else {
                                    return;
                                };
                                let head = byte_offset_for_utf16(message, index);
                                let Some(anchor) = this.composer_selection_anchor else {
                                    return;
                                };
                                this.composer_selection = anchor.min(head)..anchor.max(head);
                                this.composer_selection_reversed = head < anchor;
                                let focus = this.composer_focus.clone();
                                window.notify_text_selection_changed(&focus);
                                cx.notify();
                            },
                        ))
                        .on_mouse_up_out(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.composer_selection_anchor = None;
                            }),
                        )
                        .on_mouse_up(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.composer_selection_anchor = None;
                            }),
                        ),
                )
                .when_some(warning, |view, cwd| view.child(
                    div().id("shared-run-warning").role(gpui::Role::Alert)
                        .debug_selector(|| "shared-run-warning".to_string())
                        .flex_none().w_full().flex().flex_col().gap_2().p_2()
                        .bg(rgb(0x0038_3126)).text_sm().text_color(rgb(TEXT_PRIMARY))
                        .child(text!(format!("Another IDE run is active in this working folder: {cwd}. Concurrent runs can change the same files. Continue with the captured message, or Cancel without sending.")))
                        .child(div().flex().gap_3().children([(false, "Cancel"), (true, "Continue")].map(|(proceed, label)| {
                            div().id(if proceed { "shared-run-continue" } else { "shared-run-cancel" })
                                .role(gpui::Role::Button).aria_label(label)
                                .aria_description(if proceed { "Allow this message to run concurrently in the same working folder" } else { "Do not start Pi or send this message; keep the draft" })
                                .tab_index(0).tab_stop(true).cursor_pointer().px_3().py_1().rounded_sm().bg(rgb(0x0045_4851))
                                .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                                .child(text!(label))
                                .debug_selector(move || if proceed { "shared-run-continue".to_string() } else { "shared-run-cancel".to_string() })
                                .on_click(cx.listener(move |this, _, _, cx| this.resolve_shared_run(proceed, cx)))
                                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        this.resolve_shared_run(proceed, cx);
                                        cx.stop_propagation();
                                    }
                                }))
                        })))
                ))
                .child(
                    // The send/stop icon conveys routine activity. Keep its
                    // explanation accessible without flashing a footer below
                    // the composer whenever readiness or run state changes.
                    div().w_full().h(px(0.)).overflow_hidden().flex().gap_3().items_center()
                        .debug_selector(|| "composer-activity-guidance".to_owned())
                        .child(div().flex_1().min_w_0().text_sm().text_color(rgb(TEXT_SECONDARY))
                            .id("send-guidance").role(gpui::Role::Status)
                            .child(text!(if chat.chat_runtime.is_closed() && chat.session_notice.is_some() {
                                "Send unavailable: this connection was closed. See the session-operation outcome below for recovery."
                            } else { activity_reason.unwrap_or("Send runs Pi in this chat's working folder. Pi saves sent conversations; unsent chats and drafts are saved locally.") }))),
                )
                .when(
                    chat.chat_runtime.activity() == chat_runtime::Activity::Stopping
                        && stop.is_some(),
                    |view| view.child(
                    div().w_full().flex_none().text_sm().text_color(rgb(TEXT_PRIMARY))
                        .when(stop_outcome != Some(StopOutcome::Failed), |view| view.h(px(0.)).overflow_hidden())
                        .id("run-stop-status").role(gpui::Role::Status)
                        .child(text!(if stop_outcome == Some(StopOutcome::Failed) {
                            "Stop could not be confirmed — the run stays visible. Press Esc or click Stop to retry."
                        } else {
                            "Stopping — waiting for Pi to confirm. Partial output and file writes are retained."
                        }))
                        .debug_selector(|| "run-stop-status".to_string()),
                ))
                .when(run_stopped && !busy, |view| view.child(
                    div().w_full().flex_none().text_sm().text_color(rgb(TEXT_SECONDARY))
                        .id("pi-run-stopped").role(gpui::Role::Status)
                        .child(text!("Run stopped. Partial output and file writes are retained."))
                        .debug_selector(|| "pi-run-stopped".to_string()),
                ))
                .when(chat.completed_pi && !busy, |view| view.child(
                    div().h(px(0.)).overflow_hidden().w_full().flex_none()
                        .id("pi-run-complete").role(gpui::Role::Status)
                        .child(text!("Pi response complete."))
                        .debug_selector(|| "pi-run-complete".to_string()),
                ))
                .when_some(chat.session_notice.as_ref(), |view, notice| view.child(
                    div().w_full().flex_none().text_sm().text_color(rgb(TEXT_PRIMARY))
                        .id("pi-fork-outcome").role(gpui::Role::Status)
                        .child(text!(notice.clone()))
                        .debug_selector(|| "pi-fork-outcome".to_string()),
                ))
                .when(run_error.is_some(), |view| view.child(
                    div().w_full().flex_none().text_sm().text_color(rgb(TEXT_PRIMARY))
                        .id("pi-run-error").role(gpui::Role::Status)
                        .child(text!(run_error.unwrap().message()))
                        .debug_selector(|| "pi-run-error".to_string()),
                ))
                .when(readiness.is_some(), |view| view.child(
                    div().w_full().flex_none().text_sm().text_color(rgb(TEXT_PRIMARY))
                        .id("pi-readiness").role(gpui::Role::Status)
                        .child(text!(readiness.unwrap().message()))
                        .debug_selector(|| "pi-readiness".to_string()),
                ))
        } else {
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
                        .text_color(rgb(TEXT_SECONDARY))
                        .child(text!("No chat selected")),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT_QUIET))
                        .child(text!(if self.selected == Some(SidebarGroup::Chat) {
                            "Start a standalone chat".to_owned()
                        } else {
                            format!("Open a chat in {project_name}")
                        })),
                )
        }
    }

    /// Sidebar entries for Chat and the added projects. Thin bottom borders
    /// separate sessions; each project name carries a unique [`ElementId`] so every
    /// row keeps its own accessibility node. An available directory is
    /// identified by its folder name alone; a missing directory additionally
    /// shows its saved path and an unavailable state. The row ends with a bin
    /// icon carrying the established accessible "Remove Project" name, which
    /// opens the project-and-sessions deletion confirmation. Available projects additionally
    /// show a plus icon beside the bin that opens a fresh chat (session) in
    /// that project.
    // GPUI element tree for the sidebar entries; splitting would fragment the tree. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    fn sidebar_entries(&self, standalone: bool, cx: &Context<Self>) -> Vec<impl IntoElement> {
        self.sidebar_groups()
            .filter(|(group, _)| (*group == SidebarGroup::Chat) == standalone)
            .map(|(ix, project)| {
                let path = project.path.clone();
                let expanded = !self.collapsed_groups.contains(&path);
                let entry = div()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_start()
                    .gap_1();
                let removal_pending = self.pending_project_removals.contains(&path);
                let available = ix == SidebarGroup::Chat || (project.is_available() && !removal_pending);
                let saved_path = project.path.display().to_string();
                entry
                    .child(
                        div()
                            .w_full()
                            .text_color(rgb(TEXT_PRIMARY))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .child(
                                // The name row: the folder name fills the
                                // row and the bin icon ends it, vertically
                                // centered against the name line.
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        gpui::svg()
                                            .data(if expanded { CHEVRON_DOWN_ICON_SVG } else { CHEVRON_RIGHT_ICON_SVG })
                                            .size(px(16.))
                                            .flex_none()
                                            .text_color(rgb(TEXT_SECONDARY)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(
                                                text!(project.name.clone())
                                                    .with_id(ElementId::Name(format!("project-name-{ix}").into())),
                                            ),
                                    )
                                    // The plus icon opens a fresh chat
                                    // (session) in this project. It is only
                                    // drawn for available projects and the
                                    // permanent standalone Chat group.
                                    .when(available, |row| {
                                        let name = project.name.clone();
                                        row.child(
                                            div()
                                                .flex_none()
                                                // Same line-box nudge as the
                                                // bin icon below.
                                                .mt(px(2.))
                                                .cursor_pointer()
                                                .child(
                                                    gpui::svg()
                                                        .data(PLUS_ICON_SVG)
                                                        .size(px(16.))
                                                        .text_color(rgb(TEXT_SECONDARY)),
                                                )
                                                .id(format!("new-chat-project-{ix}"))
                                                .role(gpui::Role::Button)
                                                .aria_label(if ix == SidebarGroup::Chat {
                                                    "New standalone chat".to_owned()
                                                } else { format!("New Chat in {name}") })
                                                .debug_selector(
                                                    move || format!("new-chat-project-{ix}"),
                                                )
                                                .on_click(cx.listener(move |this, _, _window, cx| {
                                                    cx.stop_propagation();
                                                    this.select_group(ix, cx);
                                                    this.new_chat(cx);
                                                })),
                                        )
                                    })
                                    // The bin icon keeps the established
                                    // accessible "Remove Project" name; its
                                    // click must not also select the project
                                    // behind it.
                                    .when(matches!(ix, SidebarGroup::Project(_)), |row| row.child(
                                        div()
                                            .flex_none()
                                            // The name's line box carries more
                                            // empty space above the glyphs
                                            // than below them, so exact box
                                            // centering reads as the icon
                                            // floating high; nudge it onto the
                                            // name's visual center.
                                            .mt(px(2.))
                                            .cursor_pointer()
                                            .child(
                                                div().size(px(16.))
                                                    .debug_selector(|| "remove-project-control".to_owned())
                                                    .child(gpui::svg().data(TRASH_ICON_SVG).size(px(16.))
                                                        .text_color(rgb(TEXT_SECONDARY))),
                                            )
                                            .id(format!("remove-project-{ix}"))
                                            .role(gpui::Role::Button)
                                            .aria_label("Remove Project")
                                            .debug_selector(move || format!("remove-project-{ix}"))
                                            .on_click(cx.listener(move |this, _, _window, cx| {
                                                cx.stop_propagation();
                                                this.show_project_delete(&path, cx);
                                            }))
                                            .tab_index(0).tab_stop(true)
                                            .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                                            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                                    if let Some(project) = this.group_context(ix) {
                                                        let path = project.path.clone();
                                                        this.show_project_delete(&path, cx);
                                                    }
                                                    cx.stop_propagation();
                                                }
                                            })),
                                    )),
                            )
                            // The folder name is the row's only project
                            // identifier; the entire saved path is shown
                            // solely on unavailable entries (SPI-012), so an
                            // available project is never labelled by its full
                            // path.
                            .when(!available, |entry| {
                                entry.child(
                                    div()
                                        .child(text!(saved_path))
                                        .debug_selector(move || format!("project-path-{ix}")),
                                )
                            })
                            .when(!available, |entry| {
                                entry.child(
                                    div().child(text!(if removal_pending { "Project removal not saved — Retry project changes." } else { "Project unavailable" })).debug_selector(
                                        move || format!("project-unavailable-{ix}"),
                                    ),
                                )
                            })
                            .id(format!("project-entry-{ix}"))
                            .role(gpui::Role::Button)
                            .aria_label(format!("{} sessions", project.name))
                            .aria_expanded(expanded)
                            .tab_index(0).tab_stop(true)
                            .focus_visible(|style| style.bg(rgb(0x0045_4851)))
                            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.toggle_group(ix, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .debug_selector(move || format!("project-entry-{ix}"))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.toggle_group(ix, cx);
                            })),
                    )
                    .when(expanded, |entry| entry.child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .flex_none()
                            .pl_4()
                            .gap_1()
                            .id(format!("project-chats-{ix}"))
                            .role(gpui::accesskit::Role::TabList)
                            .aria_label(if ix == SidebarGroup::Chat {
                                "Standalone chats".to_owned()
                            } else { format!("{} chats", project.name) })
                            .tab_group()
                            .children(self.sidebar_sessions(&project.path).into_iter().enumerate().map(|(order, row)| {
                                match row {
                                    persistence::SidebarSession::Open(chat) => {
                                        let id = chat.id;
                                        let owner = project.path.clone();
                                        let keyboard_owner = owner.clone();
                                        let selected = self.selected_chat.as_ref()
                                            .is_some_and(|(path, selected_id)| path == &owner && *selected_id == id);
                                        let label = chat.name();
                                        let title = format!("{label} in {}", project.name);
                                        // Read the owning chat even when another project/chat is
                                        // selected. Checking counts as activity, but a dismissed
                                        // shared-folder warning or a settled/failed turn does not.
                                        let activity = match chat.chat_runtime.activity() {
                                            chat_runtime::Activity::Preparing => {
                                                Some("Checking Pi")
                                            }
                                            activity => activity.run_label(),
                                        };
                                        // Running paints the continuously rotating busy spinner
                                        // instead of literal "Running" text; the other run phases
                                        // keep their quiet text labels.
                                        let running = chat.chat_runtime.activity()
                                            == chat_runtime::Activity::Running;
                                        div()
                                            .flex_none()
                                            .w_full()
                                            .px_2()
                                            .py(px(2.))
                                            .flex()
                                            // The name and the activity indicator
                                            // mix two sizes on one row; centering
                                            // the cross axis keeps the smaller
                                            // indicator on the name's center line
                                            // instead of stretching it to the row and
                                            // drawing its text top-aligned.
                                            .items_center()
                                            .border_b_1().border_color(rgb(0x002d_2e33))
                                            .hover(|style| style.border_color(rgb(0x0038_3a41)))
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .cursor_pointer()
                                            .when(selected, |row| row
                                                .text_color(rgb(ACCENT_BLUE))
                                                .font_weight(gpui::FontWeight::SEMIBOLD))
                                            .child(div().flex_1().min_w_0().truncate()
                                                .debug_selector(move || format!("chat-name-{id}"))
                                                .child(text!(label)))
                                            .when_some(activity, |row, activity| row.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(TEXT_QUIET))
                                                    // Stay regular weight even on a
                                                    // selected (semibold) row.
                                                    .font_weight(gpui::FontWeight::NORMAL)
                                                    .id(format!("chat-activity-{id}"))
                                                    .debug_selector(move || format!("chat-activity-{id}"))
                                                    .role(gpui::Role::Group)
                                                    // The accessible name keeps conveying the
                                                    // run state now that Running paints an icon.
                                                    .aria_label(format!("{activity} · {title}"))
                                                    .when(running, |indicator| indicator
                                                        .child(Self::render_busy_spinner(
                                                            px(10.),
                                                            TEXT_QUIET,
                                                        )))
                                                    .when(!running, |indicator| indicator
                                                        .child(text!(format!(" · {activity}…"))))
                                            ))
                                            .id(format!("unsent-chat-{id}"))
                                            .role(gpui::accesskit::Role::Tab)
                                            .aria_label(title)
                                            .aria_selected(selected)
                                            .tab_index(isize::try_from(order).unwrap_or(isize::MAX))
                                            .focus_visible(|style| style.border_color(rgb(TEXT_PRIMARY)))
                                            .debug_selector(move || format!("unsent-chat-{id}"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if this.select_chat(&owner, id, cx) {
                                                    this.composer_focus.focus(window, cx);
                                                }
                                            }))
                                            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                                                if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                                    && this.select_chat(&keyboard_owner, id, cx)
                                                {
                                                    this.composer_focus.focus(window, cx);
                                                    cx.stop_propagation();
                                                }
                                            }))
                                    }
                                    persistence::SidebarSession::Saved(index, row) => {
                                        let row = row.clone();
                                        let owner = project.path.clone();
                                        let keyboard_owner = owner.clone();
                                        let keyboard_row = row.clone();
                                        div().flex_none().w_full().px_2().py(px(2.))
                                            .border_b_1().border_color(rgb(0x002d_2e33))
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .hover(|style| style.border_color(rgb(0x0038_3a41)))
                                            .id(format!("saved-session-{ix}-{index}"))
                                            .debug_selector(move || format!("saved-session-{ix}-{index}"))
                                            .role(gpui::Role::Button).aria_label(format!("Open saved session {}", row.title))
                                            .tab_index(0).tab_stop(true).cursor_pointer()
                                            .focus_visible(|s| s.border_color(rgb(TEXT_PRIMARY)))
                                            .flex().flex_col()
                                            .child(div().w_full().min_w_0().truncate().child(text!(row.title.clone())))
                                            .when_some(self.sidebar_resume_status(&project.path, &row), |view, status| view.child(
                                                div().text_xs().text_color(rgb(TEXT_SECONDARY)).child(text!(status))
                                            ))
                                            .on_click(cx.listener(move |this, _, window, cx| this.open_saved_row(&owner, row.clone(), window, cx)))
                                            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                                    this.open_saved_row(&keyboard_owner, keyboard_row.clone(), window, cx);
                                                    cx.stop_propagation();
                                                }
                                            }))
                                    }
                                }
                            })),
                    ))
            })
            .collect()
    }
}

impl Drop for RootView {
    fn drop(&mut self) {
        // Nonblocking fallback. The reaper retains ownership even if no UI
        // callback survives. Normal Quit awaits the barrier before termination.
        self.pi_checks.begin_shutdown();
    }
}

impl RootView {
    /// WhatsApp-style transcript items: one sender bubble per message.
    /// Consecutive messages from the same sender sit closer together than a
    /// sender switch. Messages whose timestamp is unusable get no clock and
    /// keep the plain sender-switch spacing — never an invented time.
    fn render_transcript(chat: &Chat, cx: &Context<Self>) -> Vec<gpui::AnyElement> {
        let mut items: Vec<gpui::AnyElement> = Vec::new();
        let mut previous_sender: Option<bool> = None;
        for (index, message) in chat.messages.iter().enumerate() {
            let outgoing = message.is_outgoing();
            let margin = match previous_sender {
                None => px(8.0),
                Some(previous) if previous == outgoing => px(2.0),
                Some(_) => px(12.0),
            };
            previous_sender = Some(outgoing);
            items.push(
                Self::render_message_row(chat, message, index, outgoing, margin, cx)
                    .into_any_element(),
            );
        }
        // While Pi works before writing starts, the transcript tail carries
        // the WhatsApp-style processing bubble with the same sender-group
        // spacing a Pi message would get; it clears once the assistant writes
        // or the activity settles.
        if chat.show_working_indicator() {
            let margin = match previous_sender {
                None => px(8.0),
                Some(false) => px(2.0),
                Some(true) => px(12.0),
            };
            items.push(Self::render_typing_indicator(margin).into_any_element());
        }
        items
    }

    /// The incoming bubble pulsing the vendored message-processing icon while
    /// the chat is busy. The pulse is a scene-side sprite animation: later
    /// frames move the already-painted sprite instead of re-rendering this
    /// view, and GPUI renders the static start pose when motion is reduced.
    fn render_typing_indicator(margin: gpui::Pixels) -> gpui::Stateful<Div> {
        div()
            .id("chat-typing-indicator")
            .debug_selector(|| "chat-typing-indicator".to_string())
            .flex_none()
            .self_start()
            .mt(margin)
            .px_3()
            .py_2()
            .bg(rgb(0x002f_3138))
            .rounded_lg()
            .rounded_bl_sm()
            .role(gpui::Role::Status)
            .aria_label("Pi is working")
            .child(
                gpui::svg()
                    .data(MESSAGE_PROCESSING_ICON_SVG)
                    .size(px(24.))
                    .text_color(rgb(TEXT_SECONDARY))
                    .with_timed_transformation(
                        gpui::TimedTransformation::new(Duration::from_millis(1200))
                            .from(gpui::Transformation::alpha(1.0))
                            .to(gpui::Transformation::alpha(0.35))
                            .with_alpha_easing(gpui::Easing::Heartbeat)
                            .with_max_fps(30.),
                    ),
            )
    }

    /// The busy spinner drawn from the vendored loading icon: a single arc that
    /// rotates continuously while shown, in place of literal "Running" text.
    /// The rotation is a scene-side sprite animation
    /// (`TimedTransformation::rotation`): later frames move the already-painted
    /// sprite instead of re-rendering this view, and GPUI renders the static
    /// start pose when motion is reduced — the same handling as the typing
    /// indicator's pulse. One full clockwise turn per period, at a constant
    /// rate.
    fn render_busy_spinner(size: gpui::Pixels, color: u32) -> impl IntoElement {
        gpui::svg()
            .data(LOADING_SPINNER_ICON_SVG)
            .size(size)
            .text_color(rgb(color))
            .flex_none()
            .with_timed_transformation(
                gpui::TimedTransformation::rotation(
                    Duration::from_millis(900),
                    gpui::Transformation::default(),
                )
                .with_max_fps(30.),
            )
    }

    /// One transcript row: the sender bubble aligned to the outgoing (right)
    /// or incoming (left) side, with the local clock time inside the bubble's
    /// bottom-right corner. Long text bubbles also grow a Show more/Show less
    /// toggle that shrinks or restores the collapsed height cap. The sender's
    /// role label stays in the accessibility tree but is not painted, so the
    /// `WhatsApp` bubbles carry the visual identity while screen readers keep
    /// the bare role.
    #[allow(clippy::too_many_lines)] // 171-line transcript row renderer; splitting it would fragment a single cohesive render path.
    fn render_message_row(
        chat: &Chat,
        message: &ChatMessage,
        index: usize,
        outgoing: bool,
        margin: gpui::Pixels,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let row = div()
            .id(format!("message-{index}"))
            .debug_selector(move || format!("transcript-message-{index}"))
            .flex_none()
            .w_full()
            .min_w_0()
            .mt(margin)
            .flex()
            .flex_col()
            .when(outgoing, gpui::Styled::items_end);
        match &message.entry {
            TranscriptEntry::Text(value) => {
                let role_label = if message.role.starts_with("Pi · ") {
                    "Pi".to_owned()
                } else {
                    message.role.clone()
                };
                let collapsible = message.is_collapsible_text();
                let expanded = collapsible && chat.expanded_messages.contains(&index);
                let mut bubble = div()
                    .max_w(px(640.))
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1();
                bubble = if outgoing {
                    bubble
                        .bg(rgb(0x0036_5782))
                        .rounded_lg()
                        .rounded_br_sm()
                        .self_end()
                } else {
                    bubble
                        .bg(rgb(0x002f_3138))
                        .rounded_lg()
                        .rounded_bl_sm()
                        .self_start()
                };
                row.child(
                    div()
                        .h(px(0.))
                        .overflow_hidden()
                        .text_color(rgb(TEXT_SECONDARY))
                        .child(text!(role_label)),
                )
                .child(
                    bubble
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .when(collapsible && !expanded, |text| {
                                    text.max_h(px(COLLAPSE_MAX_TEXT_HEIGHT)).overflow_hidden()
                                })
                                .child(text!(value.clone())),
                        )
                        .children(Self::text_file_links(chat, value, index, cx))
                        .when(collapsible, |bubble| {
                            bubble.child(
                                div()
                                    .id(format!("message-expand-{index}"))
                                    .debug_selector(move || format!("message-expand-{index}"))
                                    .self_end()
                                    .role(gpui::Role::Button)
                                    .aria_label(if expanded {
                                        "Collapse message"
                                    } else {
                                        "Expand message"
                                    })
                                    .aria_expanded(expanded)
                                    .cursor_pointer()
                                    .px_1()
                                    .rounded_sm()
                                    .text_sm()
                                    .text_color(rgb(ACCENT_BLUE))
                                    .tab_index(0)
                                    .tab_stop(true)
                                    .focus_visible(|style| {
                                        style.border_1().border_color(rgb(TEXT_PRIMARY))
                                    })
                                    .child(text!(if expanded { "Show less" } else { "Show more" }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_message_expansion(index, cx);
                                    })),
                            )
                        })
                        .when_some(
                            message.sent_at.and_then(timestamps::clock_label),
                            |bubble, clock| {
                                bubble.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .justify_end()
                                        .text_sm()
                                        .text_color(rgb(if outgoing {
                                            TEXT_SECONDARY
                                        } else {
                                            TEXT_QUIET
                                        }))
                                        .child(text!(clock)),
                                )
                            },
                        ),
                )
            }
            TranscriptEntry::Tool(tool) => {
                let details = chat
                    .tool_details
                    .get(&index)
                    .filter(|details| details.expanded);
                let expanded = details.is_some();
                // The internal tool identity stays in the accessible label;
                // the painted disclosure is plain WhatsApp-language text.
                let aria_label = format!(
                    "{} {} tool {}",
                    if expanded { "Collapse" } else { "Expand" },
                    tool.name,
                    tool.id
                );
                // Tool history keeps the chat language: one compact incoming
                // bubble instead of a full-width developer panel.
                let mut bubble = div()
                    .max_w(px(640.))
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .bg(rgb(0x002f_3138))
                    .rounded_lg()
                    .self_start();
                bubble = bubble
                    .child(div().id(format!("tool-toggle-{index}"))
                        .debug_selector(move || format!("tool-toggle-{index}"))
                        .role(gpui::Role::Button).aria_label(aria_label).aria_expanded(expanded)
                        .aria_description("Show or hide the complete Pi-reported arguments, exposed progress updates, and final output. Enter or Space toggles details.")
                        .tab_index(0).tab_stop(true).cursor_pointer().px_1().rounded_sm().self_start()
                        .text_sm()
                        .text_color(rgb(ACCENT_BLUE))
                        .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                        .child(text!(if expanded { "Hide details" } else { "Show details" }))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_tool(index, cx))))
                    // A running tool paints the rotating busy spinner beside its
                    // name instead of literal "Running" text; other statuses keep
                    // their text labels. The aria label keeps conveying the status
                    // to screen readers now that the indicator is an icon.
                    .child(match tool.status {
                        ToolStatus::Running => div()
                            .id(format!("tool-status-{index}"))
                            .role(gpui::Role::Status)
                            .aria_label(format!("{} running", tool.name))
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(text!(tool.name.clone()))
                            .child(Self::render_busy_spinner(px(12.), TEXT_SECONDARY)),
                        status => div()
                            .id(format!("tool-status-{index}"))
                            .role(gpui::Role::Status)
                            .child(text!(format!("{} · {}", tool.name, status.label()))),
                    })
                    .children(Self::tool_file_links(chat, tool, index, cx))
                    .when_some(
                        message.sent_at.and_then(timestamps::clock_label),
                        |bubble, clock| {
                            bubble.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .justify_end()
                                    .text_sm()
                                    .text_color(rgb(TEXT_QUIET))
                                    .child(text!(clock)),
                            )
                        },
                    );
                row.child(bubble.when_some(details, |bubble, details| bubble.child(
                        div().id(format!("tool-details-{index}"))
                            .debug_selector(move || format!("tool-details-{index}"))
                            .role(gpui::Role::Group).aria_label(format!("Details for {} tool {}", tool.name, tool.id))
                            .aria_description("Full content. Scroll with arrow keys, Page Up, Page Down, Home or End. Tab returns to other controls.")
                            .tab_index(0).tab_stop(true)
                            .focus_visible(|style| style.border_1().border_color(rgb(TEXT_PRIMARY)))
                            .track_focus(&details.focus)
                            .key_context("ToolDetails")
                            .on_action(cx.listener(move |this, _: &ToolUp, _, cx| this.scroll_tool(index, "up", cx)))
                            .on_action(cx.listener(move |this, _: &ToolDown, _, cx| this.scroll_tool(index, "down", cx)))
                            .on_action(cx.listener(move |this, _: &ToolLeft, _, cx| this.scroll_tool(index, "left", cx)))
                            .on_action(cx.listener(move |this, _: &ToolRight, _, cx| this.scroll_tool(index, "right", cx)))
                            .on_action(cx.listener(move |this, _: &ToolPageUp, _, cx| this.scroll_tool(index, "pageup", cx)))
                            .on_action(cx.listener(move |this, _: &ToolPageDown, _, cx| this.scroll_tool(index, "pagedown", cx)))
                            .on_action(cx.listener(move |this, _: &ToolHome, _, cx| this.scroll_tool(index, "home", cx)))
                            .on_action(cx.listener(move |this, _: &ToolEnd, _, cx| this.scroll_tool(index, "end", cx)))
                            .track_scroll(&details.scroll)
                            .max_h(px(180.)).w_full().min_w_0().overflow_scroll()
                            .flex().flex_col().gap_2().font_family("Menlo")
                            .child(div().flex_none().child(text!("Arguments (Pi-reported)")))
                            .child(div().flex_none().child(text!(tool.args.clone())))
                            .children(tool.progress.iter().enumerate().map(|(update, blocks)| {
                                div().id(format!("progress-{update}")).flex_none().flex().flex_col().gap_1()
                                    .child(text!(format!("Progress update {}", update + 1)))
                                    .children(blocks.iter().enumerate().map(|(block_index, block)| div().id(format!("content-{block_index}")).flex_none().child(text!(block.clone()))))
                            }))
                            .when_some(tool.output.as_ref(), |details, blocks| details
                                .child(div().flex_none().child(text!(if tool.status == crate::pi::ToolStatus::Error { "Error output" } else { "Output" })))
                                .when(blocks.is_empty(), |details| details.child(div().flex_none().child(text!("(No content returned by Pi)"))))
                                .children(blocks.iter().enumerate().map(|(block_index, block)| div().id(format!("content-{block_index}")).flex_none().child(text!(block.clone())))))
                    )))
            }
        }
    }
}

impl Render for RootView {
    // GPUI root render; splitting would fragment the element tree. (strict-lint policy: [lints] in Cargo.toml).
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.quit_dialog.is_some() {
            if !self.quit_focus.contains_focused(window, cx) {
                self.quit_focus.focus(window, cx);
            }
            return self.render_quit_dialog(cx);
        }
        if self.resume_chooser.is_some() {
            return self.render_resume(window, cx);
        }
        if self.session_info_dialog.is_some() {
            return self.render_session_info(window, cx);
        }
        if self.tree_dialog.is_some() {
            return self.render_tree(window, cx);
        }
        if self.compact_dialog.is_some() {
            return self.render_compact(window, cx);
        }
        if self.fork_dialog.is_some() {
            return self.render_fork(window, cx);
        }
        // The inline rename draft is focus-local: losing its field or moving
        // selection away discards it. A pending save settles on its own chat
        // regardless; the quit flow owns recovery rather than stealing the
        // draft, and the delete overlay keeps the draft until it closes.
        if let Some(edit) = &self.rename_edit
            && !edit.pending
            && self.delete_dialog.is_none()
        {
            let still_selected =
                self.selected_chat.as_ref() == Some(&(edit.project.clone(), edit.id));
            if !still_selected || !edit.input.read(cx).focus.contains_focused(window, cx) {
                self.rename_edit = None;
                // Refocus the composer only when the draft's own chat is
                // still selected; never move focus across a chat change.
                if still_selected {
                    self.composer_focus.focus(window, cx);
                }
                cx.notify();
            }
        }
        // The discovery shortcut must also work before any chat is selected,
        // when there is no composer focus node in the rendered tree.
        if self.selected_chat.is_none() && !self.workspace_focus.contains_focused(window, cx) {
            self.workspace_focus.focus(window, cx);
        }
        div().relative().track_focus(&self.workspace_focus)
            .on_action(cx.listener(|this, _: &BrowseSavedSessions, _, cx| {
                if this.delete_dialog.is_none() { this.show_resume(cx); }
            }))
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &StopRun, _, cx| this.stop_run(cx)))
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(0x001e_1f22))
            .child(
                // Sidebar: the project list (SPI-009) and the Add Project
                // action, rendered as a plus icon beside the "Projects"
                // header.
                div()
                    .w(px(260.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .bg(rgb(0x0024_252a))
                    .border_r_1()
                    .border_color(rgb(0x0033_343a))
                    .when(self.drafts_unavailable(), |sidebar| sidebar.child(
                        div().id("draft-storage-warning").text_xs().text_color(rgb(TEXT_SECONDARY)).role(gpui::Role::Status)
                            .child(text!("Draft storage unreadable. Autosave disabled; check drafts.json and restart."))
                    ))
                    .child(
                        // Chat and Projects are sibling sections in one scroll
                        // area; standalone sessions never belong to Projects.
                        div().flex().flex_col().flex_1().min_h_0().w_full().gap_4()
                            .id("project-list")
                            .debug_selector(|| "project-list".to_string())
                            .overflow_y_scroll()
                            .child(
                                div().id("chat-section").role(gpui::Role::Group)
                                    .aria_label("Standalone Chat")
                                    .flex().flex_col().flex_none().w_full().gap_1()
                                    .children(self.sidebar_entries(true, cx))
                            )
                            .child(
                                div().id("projects-section").role(gpui::Role::Group)
                                    .aria_label("Projects")
                                    .flex().flex_col().flex_none().w_full().gap_1()
                                    .child(
                                        // The sidebar header: the "Projects" label with the
                                        // Add Project action as a plus icon beside it, drawn
                                        // the same way as the bin icon on project rows.
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(rgb(TEXT_SECONDARY))
                                                    .child(text!("Projects")),
                                            )
                                            // The icon keeps the established accessible
                                            // "Add Project" name and the "add-project" id;
                                            // `.id(..)` makes the div stateful so the fluent
                                            // `on_click` is available.
                                            .child(
                                                div()
                                                    .flex_none()
                                                    // Same line-box asymmetry as the project
                                                    // rows: exact box centering reads as the
                                                    // icon floating high against the header
                                                    // text, so nudge it onto the visual center.
                                                    .mt(px(2.))
                                                    .cursor_pointer()
                                                    .child(
                                                        gpui::svg()
                                                            .data(PLUS_ICON_SVG)
                                                            .size(px(16.))
                                                            .text_color(rgb(TEXT_SECONDARY)),
                                                    )
                                                    .id("add-project")
                                                    .role(gpui::Role::Button)
                                                    .aria_label("Add Project")
                                                    .debug_selector(|| "add-project-control".to_string())
                                                    .on_click(cx.listener(
                                                        |this, _, _window, cx| this.add_project(cx),
                                                    )),
                                            ),
                                    )
                                    .when_some(self.project_load_warning.as_ref(), |list, warning| list.child(
                                        div().text_sm().text_color(rgb(TEXT_SECONDARY))
                                            .child(text!(format!("Project storage warning: {warning}")))
                                    ))
                                    .child(self.render_project_save_status(cx))
                                    .children(self.sidebar_entries(false, cx))
                                    .when(self.projects.is_empty() && !self.project_restore_failed, |list| list.child(
                                        div().text_sm().text_color(rgb(TEXT_QUIET)).child(text!("No projects yet"))
                                    ))
                            )
                    ),
            )
            .child(div().flex_1().min_w_0().h_full().flex()
                .child(self.workspace(window, cx))
                .children(self.render_file_pane(cx)))
            .when(self.delete_dialog.is_some(), |view| view.child(self.render_delete(window, cx)))
            .into_any_element()
    }
}

fn byte_offset_for_utf16(text: &str, target: usize) -> usize {
    let mut utf16 = 0;
    let mut byte = 0;
    for character in text.chars() {
        if utf16 >= target {
            break;
        }
        utf16 += character.len_utf16();
        byte += character.len_utf8();
    }
    byte
}

fn utf16_offset_for_byte(text: &str, target: usize) -> usize {
    text.get(..target).unwrap_or(text).encode_utf16().count()
}

impl Focusable for RootView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.composer_focus.clone()
    }
}

// GPUI hit testing uses f32 pixels; extremely large wrap counts may lose precision.
#[allow(clippy::cast_precision_loss)]
fn composer_index_for_point(
    message: &str,
    layout: Option<&(Bounds<gpui::Pixels>, gpui::Font, gpui::Pixels, gpui::Pixels)>,
    point: gpui::Point<gpui::Pixels>,
    window: &Window,
) -> Option<usize> {
    let (bounds, font, font_size, line_height) = layout?;
    let text_width = (bounds.size.width - px(24.)).max(px(1.));
    // Bounds come from the text content and already include its scroll offset.
    let text_point = gpui::point(
        (point.x - bounds.origin.x - px(12.)).max(px(0.)),
        (point.y - bounds.origin.y - px(12.)).max(px(0.)),
    );
    let run = gpui::TextRun {
        len: message.len(),
        font: font.clone(),
        color: window.text_style().color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let lines = window
        .text_system()
        .shape_text(
            message.to_owned().into(),
            *font_size,
            &[run],
            Some(text_width),
            None,
        )
        .ok()?;
    let mut y = text_point.y;
    let mut byte_offset = 0;
    for (index, line) in lines.iter().enumerate() {
        let line_height_total = *line_height * (line.wrap_boundaries().len() + 1) as f32;
        if y < line_height_total || index + 1 == lines.len() {
            let index = line
                .closest_index_for_position(gpui::point(text_point.x, y), *line_height)
                .unwrap_or(line.len());
            return Some(utf16_offset_for_byte(message, byte_offset + index));
        }
        y -= line_height_total;
        byte_offset += line.len();
        if byte_offset < message.len() && message.as_bytes()[byte_offset] == b'\n' {
            byte_offset += 1;
        }
    }
    Some(utf16_offset_for_byte(message, message.len()))
}

impl EntityInputHandler for RootView {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        actual_range: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let message = self.active_message()?;
        let start = byte_offset_for_utf16(message, range.start);
        let end = byte_offset_for_utf16(message, range.end);
        actual_range
            .replace(utf16_offset_for_byte(message, start)..utf16_offset_for_byte(message, end));
        Some(message.get(start..end)?.to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let message = self.active_message()?;
        let start = utf16_offset_for_byte(message, self.composer_selection.start);
        let end = utf16_offset_for_byte(message, self.composer_selection.end);
        Some(UTF16Selection {
            range: start..end,
            reversed: self.composer_selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        let message = self.active_message()?;
        self.composer_marked_range.as_ref().map(|range| {
            utf16_offset_for_byte(message, range.start)..utf16_offset_for_byte(message, range.end)
        })
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer_marked_range = None;
        window.notify_text_input_changed(&self.composer_focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(inserted) = self.replace_composer_text(range, replacement) else {
            return;
        };
        self.composer_selection = inserted.end..inserted.end;
        self.composer_selection_reversed = false;
        self.composer_selection_anchor = None;
        self.composer_marked_range = None;
        let focus = self.composer_focus.clone();
        window.notify_text_input_changed(&focus);
        self.composer_reveal_caret = true;
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        replacement: &str,
        selected: Option<std::ops::Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(inserted) = self.replace_composer_text(range, replacement) else {
            return;
        };
        self.composer_marked_range = (!inserted.is_empty()).then_some(inserted.clone());
        let selection = selected
            .map(|range| {
                // setMarkedText's selection is relative to the replacement, not
                // to the document. Clamp through the same UTF-16 boundary rules.
                inserted.start + byte_offset_for_utf16(replacement, range.start)
                    ..inserted.start + byte_offset_for_utf16(replacement, range.end)
            })
            .unwrap_or(inserted.end..inserted.end);
        self.composer_selection =
            selection.start.min(selection.end)..selection.start.max(selection.end);
        self.composer_selection_reversed = selection.start > selection.end;
        self.composer_selection_anchor = None;
        window.notify_text_input_changed(&self.composer_focus);
        self.composer_reveal_caret = true;
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range: std::ops::Range<usize>,
        _bounds: Bounds<gpui::Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<gpui::Pixels>> {
        None
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let message = self.active_message()?;
        composer_index_for_point(message, self.composer_layout.as_ref(), point, window)
    }

    fn set_selected_text_range(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(message) = self.active_message() {
            let start = byte_offset_for_utf16(message, range.start);
            let end = byte_offset_for_utf16(message, range.end);
            self.composer_selection = start.min(end)..start.max(end);
            self.composer_selection_reversed = start > end;
            self.composer_selection_anchor = None;
            self.composer_goal_x = None;
            let focus = self.composer_focus.clone();
            window.notify_text_selection_changed(&focus);
            self.composer_reveal_caret = true;
            cx.notify();
        }
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.active_message()
            .map(|message| message.encode_utf16().count())
    }
}

/// Opens the single IDE window through the production path.
///
/// The project list is restored from the app-local state directory
/// ([`app_state_dir`]) with nothing selected (SPI-010). Returns the gpui
/// task that resolves to the window handle; the binary detaches it and logs
/// errors, exactly as the inline launch code did before this module existed.
pub fn open_main_window(cx: &mut App) -> gpui::Task<gpui::Result<gpui::WindowHandle<RootView>>> {
    open_main_window_with_state_dir(&app_state_dir(), cx)
}

/// Opens the single IDE window with the project list stored in (and
/// restored from) `state_dir`.
///
/// This is the same window-open path the production binary uses; the state
/// directory is a parameter so the behavior tests can inject a disposable
/// directory instead of the real app-local state (SPI-010).
pub fn open_main_window_with_state_dir(
    state_dir: &Path,
    cx: &mut App,
) -> gpui::Task<gpui::Result<gpui::WindowHandle<RootView>>> {
    open_main_window_with_pi(state_dir, PiLaunch::default(), cx)
}

/// Production open path with an explicit child environment for isolated Pi
/// and Git integration fixtures. Normal windows inherit configuration unchanged.
// Window-open launch sequence with isolated fixtures, kept whole. (strict-lint policy: [lints] in Cargo.toml).
#[allow(clippy::too_many_lines)]
pub fn open_main_window_with_pi(
    state_dir: &Path,
    pi_launch: PiLaunch,
    cx: &mut App,
) -> gpui::Task<gpui::Result<gpui::WindowHandle<RootView>>> {
    if !cx.has_global::<ComposerKeyBindings>() {
        cx.bind_keys([
            gpui::KeyBinding::new("cmd-q", Quit, None),
            gpui::KeyBinding::new("cmd-shift-o", BrowseSavedSessions, None),
            gpui::KeyBinding::new("cmd-w", Quit, None),
            gpui::KeyBinding::new("tab", FocusNext, None),
            gpui::KeyBinding::new("shift-tab", FocusPrevious, None),
            gpui::KeyBinding::new("up", ToolUp, Some("ToolDetails")),
            gpui::KeyBinding::new("down", ToolDown, Some("ToolDetails")),
            gpui::KeyBinding::new("left", ToolLeft, Some("ToolDetails")),
            gpui::KeyBinding::new("right", ToolRight, Some("ToolDetails")),
            gpui::KeyBinding::new("pageup", ToolPageUp, Some("ToolDetails")),
            gpui::KeyBinding::new("pagedown", ToolPageDown, Some("ToolDetails")),
            gpui::KeyBinding::new("home", ToolHome, Some("ToolDetails")),
            gpui::KeyBinding::new("end", ToolEnd, Some("ToolDetails")),
            gpui::KeyBinding::new("up", ToolUp, Some("FilePane")),
            gpui::KeyBinding::new("down", ToolDown, Some("FilePane")),
            gpui::KeyBinding::new("left", ToolLeft, Some("FilePane")),
            gpui::KeyBinding::new("right", ToolRight, Some("FilePane")),
            gpui::KeyBinding::new("pageup", ToolPageUp, Some("FilePane")),
            gpui::KeyBinding::new("pagedown", ToolPageDown, Some("FilePane")),
            gpui::KeyBinding::new("home", ToolHome, Some("FilePane")),
            gpui::KeyBinding::new("end", ToolEnd, Some("FilePane")),
            gpui::KeyBinding::new("backspace", Backspace, Some("ChatComposer")),
            gpui::KeyBinding::new("delete", Delete, Some("ChatComposer")),
            gpui::KeyBinding::new("left", Left, Some("ChatComposer")),
            gpui::KeyBinding::new("right", Right, Some("ChatComposer")),
            gpui::KeyBinding::new("shift-left", SelectLeft, Some("ChatComposer")),
            gpui::KeyBinding::new("shift-right", SelectRight, Some("ChatComposer")),
            gpui::KeyBinding::new("cmd-a", SelectAll, Some("ChatComposer")),
            gpui::KeyBinding::new("cmd-i", InspectPiChoices, Some("ChatComposer")),
            gpui::KeyBinding::new("cmd-c", CopyDraft, Some("ChatComposer")),
            gpui::KeyBinding::new("cmd-x", CutDraft, Some("ChatComposer")),
            gpui::KeyBinding::new("cmd-v", PasteDraft, Some("ChatComposer")),
            gpui::KeyBinding::new("up", Up, Some("ChatComposer")),
            gpui::KeyBinding::new("down", Down, Some("ChatComposer")),
            gpui::KeyBinding::new("shift-up", SelectUp, Some("ChatComposer")),
            gpui::KeyBinding::new("shift-down", SelectDown, Some("ChatComposer")),
            gpui::KeyBinding::new("enter", SendPrompt, Some("ChatComposer")),
            gpui::KeyBinding::new("cmd-enter", SendPrompt, Some("ChatComposer")),
            gpui::KeyBinding::new("ctrl-enter", SendPrompt, Some("ChatComposer")),
            gpui::KeyBinding::new("shift-enter", InsertNewline, Some("ChatComposer")),
            gpui::KeyBinding::new("enter", HoldDraft, Some("ChatComposer && PiBusy")),
            gpui::KeyBinding::new("cmd-enter", HoldDraft, Some("ChatComposer && PiBusy")),
            gpui::KeyBinding::new("ctrl-enter", HoldDraft, Some("ChatComposer && PiBusy")),
            gpui::KeyBinding::new("up", SlashUp, Some("ChatComposer && SlashDraft")),
            gpui::KeyBinding::new("down", SlashDown, Some("ChatComposer && SlashDraft")),
            gpui::KeyBinding::new("home", SlashHome, Some("ChatComposer && SlashOpen")),
            gpui::KeyBinding::new("end", SlashEnd, Some("ChatComposer && SlashOpen")),
            gpui::KeyBinding::new("enter", SlashActivate, Some("ChatComposer && SlashDraft")),
            gpui::KeyBinding::new(
                "cmd-enter",
                SlashActivate,
                Some("ChatComposer && SlashDraft"),
            ),
            gpui::KeyBinding::new(
                "ctrl-enter",
                SlashActivate,
                Some("ChatComposer && SlashDraft"),
            ),
            gpui::KeyBinding::new("ctrl-space", SlashOpen, Some("ChatComposer && SlashDraft")),
            gpui::KeyBinding::new("backspace", Backspace, Some("RenameInput")),
            gpui::KeyBinding::new("delete", Delete, Some("RenameInput")),
            gpui::KeyBinding::new("left", Left, Some("RenameInput")),
            gpui::KeyBinding::new("right", Right, Some("RenameInput")),
            gpui::KeyBinding::new("shift-left", SelectLeft, Some("RenameInput")),
            gpui::KeyBinding::new("shift-right", SelectRight, Some("RenameInput")),
            gpui::KeyBinding::new("cmd-a", SelectAll, Some("RenameInput")),
            // Esc requests the selected chat's stop outside the file pane;
            // the scoped pane dismissal below takes precedence there.
            gpui::KeyBinding::new("escape", StopRun, None),
            gpui::KeyBinding::new("escape", CloseFilePane, Some("FilePane")),
            gpui::KeyBinding::new("escape", CancelSettingsPicker, Some("SettingsPicker")),
            gpui::KeyBinding::new("enter", PickerConfirm, Some("SettingsPicker")),
            gpui::KeyBinding::new("space", PickerConfirm, Some("SettingsPicker")),
            gpui::KeyBinding::new("up", PickerUp, Some("SettingsPicker")),
            gpui::KeyBinding::new("down", PickerDown, Some("SettingsPicker")),
            gpui::KeyBinding::new("home", PickerHome, Some("SettingsPicker")),
            gpui::KeyBinding::new("end", PickerEnd, Some("SettingsPicker")),
            gpui::KeyBinding::new("escape", SlashDismiss, Some("ChatComposer && SlashOpen")),
        ]);
        cx.set_menus([gpui::Menu {
            name: "Simple Pi IDE".into(),
            disabled: false,
            items: vec![gpui::MenuItem::action("Quit Simple Pi IDE", Quit)],
        }]);
        cx.set_global(ComposerKeyBindings);
    }
    let bounds = Bounds::centered(None, size(px(960.0), px(640.0)), cx);
    let state_dir = state_dir.to_path_buf();
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        move |window, cx| {
            let root = cx.new(|cx| RootView::new(state_dir, pi_launch, window, cx));
            let weak = root.downgrade();
            cx.on_action(move |_: &Quit, cx| {
                let _ = weak.update(cx, RootView::request_quit);
            });
            let weak = root.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |this, cx| {
                    // Even idle conversations may take time to exit. Veto
                    // native close until the asynchronous child barrier settles.
                    this.request_quit(cx);
                    false
                })
                .unwrap_or(true)
            });
            root
        },
    )
}

#[cfg(test)]
#[path = "app/tests.rs"]
mod tests;
