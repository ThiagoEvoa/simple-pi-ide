//! Explicit text paths (SPI-035) and confirmed Pi write/edit targets (SPI-036).
//! HEAD-to-disk net changes (SPI-037), new files/content fallback (SPI-038).
//! Open panes refresh periodically (SPI-039). No prose inference, editor, shell expansion, or
//! writes. Filesystem work stays off UI.
use super::*;
use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Files {
    pub dirty: bool,
    scanning: bool,
    // Keep an established link when its target disappears: activation must
    // report that failure rather than silently making the path unclickable.
    links: BTreeMap<String, PathBuf>,
    pane: Option<FilePane>,
    generation: u64,
}

impl Files {
    pub fn new() -> Self {
        Self {
            dirty: true,
            ..Default::default()
        }
    }
}

struct FilePane {
    generation: u64,
    path: PathBuf,
    content: Option<Result<FileSnapshot, String>>,
    focus: FocusHandle,
    scroll: gpui::ScrollHandle,
    // Dropping/replacing/closing the pane cancels its refresh loop.
    _refresh: Option<gpui::Task<()>>,
}

/// Kept only in this chat's in-memory pane. Both snapshots are read off UI.
#[derive(PartialEq)]
struct FileSnapshot {
    text: String,
    changes: Result<Option<WorkingChanges>, String>,
}

#[derive(PartialEq)]
struct WorkingChanges {
    head: String,
    new_file: bool,
    rows: Vec<ChangeRow>,
    truncated: bool,
}

#[derive(PartialEq)]
struct ChangeRow {
    left: String,
    right: String,
    changed: bool,
}

impl WorkingChanges {
    fn new(head: String, baseline: Option<&str>, disk: &str) -> Self {
        let new_file = baseline.is_none();
        let baseline = baseline.unwrap_or_default();
        let diff = similar::TextDiff::configure()
            .timeout(Duration::from_millis(250))
            .diff_lines(baseline, disk);
        let old: Vec<_> = baseline.split_inclusive('\n').collect();
        let new: Vec<_> = disk.split_inclusive('\n').collect();
        let mut rows = Vec::new();
        let mut truncated = false;
        'groups: for (group_index, group) in diff.grouped_ops(3).iter().enumerate() {
            if group_index > 0 {
                rows.push(ChangeRow {
                    left: "…".into(),
                    right: "…".into(),
                    changed: false,
                });
            }
            for op in group {
                let left = op.old_range();
                let right = op.new_range();
                let changed = op.tag() != similar::DiffTag::Equal;
                for offset in 0..left.len().max(right.len()) {
                    if rows.len() >= 1000 {
                        truncated = true;
                        break 'groups;
                    }
                    let mut cell = |lines: &[&str], range: &std::ops::Range<usize>, sign: &str| {
                        if offset >= range.len() {
                            return String::new();
                        }
                        let index = range.start + offset;
                        let raw = lines[index];
                        let line = raw.strip_suffix('\n').unwrap_or(raw);
                        let mut visible: String = line
                            .chars()
                            .take(2000)
                            .map(|c| if c == '\r' { '␍' } else { c })
                            .collect();
                        if line.chars().count() > 2000 {
                            visible.push_str("… [line clipped]");
                            truncated = true;
                        }
                        if !raw.ends_with('\n') {
                            visible.push_str(" ⟪no newline⟫");
                        }
                        format!("{} {sign} {visible}", index + 1)
                    };
                    let left = cell(&old, &left, if changed { "−" } else { " " });
                    let right = cell(&new, &right, if changed { "+" } else { " " });
                    rows.push(ChangeRow {
                        left,
                        right,
                        changed,
                    });
                }
            }
        }
        Self {
            head,
            new_file,
            rows,
            truncated,
        }
    }

    fn render(&self) -> gpui::Stateful<gpui::Div> {
        // Fit both revisions into the viewport. Each shared row grows to the
        // taller wrapped cell, keeping subsequent lines aligned vertically.
        div().id("working-changes").role(gpui::Role::Group).aria_label("Working tree changes")
            .flex().flex_col().w_full().min_w_0().whitespace_normal()
            .when(self.new_file, |d| d.child(text!("New file (not in HEAD)")))
            // Baseline provenance remains accessible without a visible metadata row.
            .child(div().id("diff-column-headings").role(gpui::Role::Group).aria_label(format!("Baseline: HEAD {}", self.head)).flex().w_full()
                .child(div().flex_1().min_w_0().child(text!("HEAD")))
                .child(div().flex_1().min_w_0().child(text!("On disk"))))
            .when(self.new_file && self.rows.is_empty(), |d| d.child(text!("(Empty file)")))
            .when(self.truncated, |d| d.child(text!("Diff display limited to 1000 rows and 2000 characters per line. Use an external viewer for the complete changes.")))
            .children(self.rows.iter().enumerate().map(|(index, row)| {
                div().id(("working-change-row", index)).debug_selector(move || format!("working-change-row-{index}")).flex().flex_none().w_full().items_stretch()
                    .child(div().id("head-cell").debug_selector(move || format!("head-cell-{index}")).flex_1().min_w_0().px_1()
                        .bg(rgb(if row.changed && !row.left.is_empty() { 0x0048_2c32 } else { 0x0020_2127 }))
                        .child(text!(row.left.clone())))
                    .child(div().id("disk-cell").debug_selector(move || format!("disk-cell-{index}")).flex_1().min_w_0().px_1().border_l_1().border_color(rgb(0x0044_464d))
                        .bg(rgb(if row.changed && !row.right.is_empty() { 0x0024_4237 } else { 0x0020_2127 }))
                        .child(text!(row.right.clone())))
            }))
    }
}

/// A candidate's source span lets rendering prefer an existing quoted filename
/// over its fragments, without discarding fallback paths in quoted prose.
struct ExplicitPath {
    value: String,
    span: std::ops::Range<usize>,
}

/// Syntax is transparent: always retain plain tokens, then add single-line
/// quoted/inline-code/Markdown destinations as whole-filename alternatives.
/// Never consume delimited bodies: they may be prose, fences, or incomplete
/// streamed text. Discovery and rendering use exactly the same candidates.
fn explicit_paths(text: &str) -> Vec<ExplicitPath> {
    let mut candidates = BTreeMap::new();
    let mut add = |span: std::ops::Range<usize>| {
        let value = &text[span.clone()];
        if !value.is_empty()
            && value.len() <= 4096
            && !value.chars().any(char::is_control)
            && !value.contains("://")
            && !value.starts_with(['~', '$'])
        {
            candidates.insert((span.start, span.end), value.to_owned());
        }
    };
    // Preserve exact punctuation-bearing filenames as well as prose-trimmed
    // alternatives. Split syntax inside each token too (a.txt,b.txt, lists,
    // adjacent inline code), but never turn URL components into local links.
    let mut start = 0;
    for (end, ch) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        if !ch.is_whitespace() {
            continue;
        }
        let token = &text[start..end];
        if !token.contains("://") {
            add(start..end);
            let mut part = start;
            for (offset, delimiter) in token
                .char_indices()
                .chain(std::iter::once((token.len(), ' ')))
            {
                if delimiter.is_whitespace() || "`\"'()[]<>,;:!?*_".contains(delimiter) {
                    let stop = start + offset;
                    add(part..stop);
                    let trimmed = text[part..stop].trim_end_matches('.');
                    add(part..part + trimmed.len());
                    part = stop + delimiter.len_utf8();
                }
            }
        }
        start = end + ch.len_utf8();
    }
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        for (start, open) in line.char_indices() {
            let prefix = &line[..start];
            let markdown = open == '(' && prefix.ends_with(']');
            if !markdown
                && (!("`\"'<".contains(open))
                    || !prefix
                        .chars()
                        .next_back()
                        .is_none_or(|c| c.is_whitespace() || "[(:=<>]*_".contains(c)))
            {
                continue;
            }
            let tail = &line[start..];
            let width = if open == '`' {
                tail.chars().take_while(|c| *c == '`').count()
            } else {
                open.len_utf8()
            };
            let close = match open {
                '(' => ")",
                '<' => ">",
                _ => &tail[..width],
            };
            let body_start = start + width;
            // Bound lookahead as well as accepted values. A long line of
            // unmatched delimiters must not repeatedly scan the entire tail.
            let body = &line[body_start..];
            let mut limit = body.len().min(4096 + close.len());
            while !body.is_char_boundary(limit) {
                limit -= 1;
            }
            let body = &body[..limit];
            let end = if markdown {
                let mut depth = 1;
                body.char_indices().find_map(|(i, c)| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => (),
                    }
                    (depth == 0).then_some(i)
                })
            } else {
                body.find(close)
            };
            if let Some(end) = end {
                add(line_start + body_start..line_start + body_start + end);
            }
        }
        line_start += line.len();
    }
    let mut paths: Vec<_> = candidates
        .into_iter()
        .map(|((start, end), value)| ExplicitPath {
            value,
            span: start..end,
        })
        .collect();
    // Enclosing candidates come first; rendering can suppress only fragments
    // whose enclosing candidate actually exists (including retained links).
    paths.sort_by_key(|p| (p.span.start, std::cmp::Reverse(p.span.end)));
    paths
}

fn read_file(path: &Path) -> Result<(PathBuf, String), String> {
    let resolved = path.canonicalize().map_err(|error| file_error(&error))?;
    if !resolved
        .metadata()
        .map_err(|error| file_error(&error))?
        .is_file()
    {
        return Err("This path is not a regular file. Choose an existing text file.".to_owned());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // A linked regular file could have been replaced with a FIFO. Never wait
    // for a writer, and check the opened handle rather than trusting discovery.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(&resolved)
        .map_err(|error| file_error(&error))?;
    let metadata = file.metadata().map_err(|error| file_error(&error))?;
    if !metadata.is_file() {
        return Err("This path is not a regular file. Choose an existing text file.".to_owned());
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(
            "This file exceeds the read-only pane's 4 MiB limit. Open it in an external viewer."
                .to_owned(),
        );
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| file_error(&error))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(
            "This file exceeds the read-only pane's 4 MiB limit. Open it in an external viewer."
                .to_owned(),
        );
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| "This file is not UTF-8 text. Open it in an external viewer.".to_owned())?;
    if text.contains('\0') {
        return Err("This file contains binary data. Open it in an external viewer.".to_owned());
    }
    Ok((resolved, text))
}

fn file_error(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "The file or a parent folder no longer exists. Check the path or restore it. The pane retries automatically; you can also activate the link again.".to_owned(),
        std::io::ErrorKind::PermissionDenied => "Permission denied: this file or a parent folder is unreadable. Check its permissions. The pane retries automatically; you can also activate the link again.".to_owned(),
        _ => format!("Cannot read this file: {error}. Check the path and access. The pane retries automatically; you can also activate the link again."),
    }
}

impl RootView {
    /// A single coalesced discovery task per chat. Text updates during a scan
    /// leave dirty set, so the next render scans the latest snapshot. Render
    /// itself never stats files (including external/network-mounted paths).
    pub(super) fn discover_file_links(&mut self, cx: &Context<Self>) {
        let Some((owner, id)) = self.selected_chat.clone() else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(&owner)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        if !chat.files.dirty || chat.files.scanning {
            return;
        }
        let Some(cwd) = chat
            .working_context
            .as_ref()
            .and_then(|c| c.as_ref().ok())
            .map(|c| c.path.clone())
        else {
            return;
        };
        let messages: Vec<_> = chat
            .messages
            .iter()
            .filter_map(|m| match &m.entry {
                TranscriptEntry::Text(text) => Some(text.clone()),
                TranscriptEntry::Tool(_) => None,
            })
            .collect();
        let known = chat.files.links.clone();
        chat.files.dirty = false;
        chat.files.scanning = true;
        let scan = cx.background_spawn(async move {
            let mut links = known;
            let mut considered = std::collections::BTreeSet::new();
            for text in messages {
                for candidate in explicit_paths(&text) {
                    let candidate = candidate.value;
                    if links.contains_key(&candidate) || !considered.insert(candidate.clone()) {
                        continue;
                    }
                    let path = Path::new(&candidate);
                    let path = if path.is_absolute() {
                        path.to_owned()
                    } else {
                        cwd.join(path)
                    };
                    if path.is_file() {
                        links.insert(candidate, path);
                    }
                }
            }
            links
        });
        cx.spawn(async move |this, cx| {
            let links = scan.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(chat) = this
                    .chats
                    .get_mut(&owner)
                    .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
                {
                    chat.files.links = links;
                    chat.files.scanning = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn text_file_links(
        chat: &Chat,
        text: &str,
        message: usize,
        cx: &Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let mut covered_until = 0;
        let mut displayed = std::collections::BTreeSet::new();
        explicit_paths(text)
            .into_iter()
            .filter_map(|candidate| {
                let path = chat.files.links.get(&candidate.value)?.clone();
                if candidate.span.end <= covered_until {
                    return None;
                }
                covered_until = candidate.span.end;
                let candidate = candidate.value;
                if !displayed.insert(candidate.clone()) {
                    return None;
                }
                Some(Self::file_link(&candidate, path, message, cx))
            })
            .collect()
    }

    pub(super) fn tool_file_links(
        chat: &Chat,
        tool: &crate::pi::ToolAction,
        message: usize,
        cx: &Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let Some(candidate) = tool.reported_file_path() else {
            return Vec::new();
        };
        let Some(cwd) = chat.working_context.as_ref().and_then(|c| c.as_ref().ok()) else {
            return Vec::new();
        };
        // Pi's resolveToCwd uses Node path.resolve: collapse dot components
        // lexically BEFORE accessing the filesystem. Canonicalizing a raw
        // `link/../file` instead can follow the symlink to an unrelated file;
        // `missing/../file` must not require that intermediate folder either.
        // The working context is absolute, so parents at the root clamp there.
        // Keep ordinary text-path discovery's filesystem semantics separate.
        let mut path = PathBuf::new();
        for component in cwd.path.join(candidate).components() {
            match component {
                std::path::Component::CurDir => (),
                std::path::Component::ParentDir => {
                    path.pop();
                }
                component => path.push(component.as_os_str()),
            }
        }
        // An explicitly reported target remains actionable even if removed
        // before rendering; the existing pane explains errors on activation.
        vec![Self::file_link(candidate, path, message, cx)]
    }

    fn file_link(
        candidate: &str,
        path: PathBuf,
        message: usize,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let keyboard_path = path.clone();
        let selector = format!("file-link-{candidate}");
        let label = format!("Open file: {candidate}");
        div().id(format!("file-link-{message}-{candidate}"))
                .role(gpui::Role::Link).aria_label(label.clone())
                .aria_description("Open current contents in the read-only side pane. Enter or Space opens; Escape in the pane returns to the composer.")
                .tab_index(0).tab_stop(true).cursor_pointer().text_color(rgb(0x009f_c5ff))
                .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                .debug_selector(move || selector)
                .child(text!(label))
                .on_click(cx.listener(move |this, _, window, cx| this.open_file(path.clone(), window, cx)))
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.open_file(keyboard_path.clone(), window, cx);
                        cx.stop_propagation();
                    }
                })).into_any_element()
    }

    // The underscore marks the retained cancellation handle, which is intentionally assigned.
    #[allow(clippy::used_underscore_binding)]
    fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some((owner, id)) = self.selected_chat.clone() else {
            return;
        };
        let Some(chat) = self
            .chats
            .get_mut(&owner)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
        else {
            return;
        };
        chat.files.generation += 1;
        let generation = chat.files.generation;
        let focus = cx.focus_handle().tab_index(0).tab_stop(true);
        focus.focus(window, cx);
        chat.files.pane = Some(FilePane {
            generation,
            path: path.clone(),
            content: None,
            focus,
            scroll: gpui::ScrollHandle::new(),
            _refresh: None,
        });
        let launch = self.pi_launch.clone();
        let task_owner = owner.clone();
        let refresh = cx.spawn(async move |this, cx| {
            loop {
                // Hidden chats keep their pane, but do no filesystem/Git work.
                // Capture identity/path/tool context at activation, never from
                // whichever chat happens to be selected when a read completes.
                let Ok(visible) = this.update(cx, |this, _| {
                    this.selected_chat
                        .as_ref()
                        .is_some_and(|(owner, chat)| owner == &task_owner && *chat == id)
                }) else {
                    break;
                };
                if visible {
                    let read_path = path.clone();
                    let tools_base = task_owner.clone();
                    let launch = launch.clone();
                    let read = cx.background_spawn(async move {
                        let (resolved, text) = read_file(&read_path)?;
                        let changes = crate::worktree::head_file(
                            &resolved,
                            &tools_base,
                            &launch,
                            MAX_FILE_BYTES,
                        )
                        .map(|baseline| {
                            baseline.and_then(|baseline| {
                                if baseline.text.as_deref() == Some(text.as_str()) {
                                    None
                                } else {
                                    Some(WorkingChanges::new(
                                        baseline.head,
                                        baseline.text.as_deref(),
                                        &text,
                                    ))
                                }
                            })
                        });
                        Ok::<_, String>((resolved, FileSnapshot { text, changes }))
                    });
                    let result = read.await;
                    let current = this
                        .update(cx, |this, cx| {
                            let Some(pane) = this
                                .chats
                                .get_mut(&task_owner)
                                .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
                                .and_then(|chat| chat.files.pane.as_mut())
                                .filter(|p| p.generation == generation)
                            else {
                                return false;
                            };
                            let (resolved, content) = match result {
                                Ok((resolved, snapshot)) => (resolved, Ok(snapshot)),
                                // Replace old text/diff with the error; keep retrying
                                // the original link path so replacement and symlink
                                // retargeting recover without another activation.
                                Err(error) => (path.clone(), Err(error)),
                            };
                            if pane.content.as_ref() != Some(&content) || pane.path != resolved {
                                pane.path = resolved;
                                pane.content = Some(content);
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !current {
                        break;
                    }
                }
                // Await each read before scheduling another: no overlapping
                // reads or out-of-order results, even on a slow filesystem.
                cx.background_executor().timer(REFRESH_INTERVAL).await;
            }
        });
        if let Some(pane) = self
            .chats
            .get_mut(&owner)
            .and_then(|chats| chats.iter_mut().find(|c| c.id == id))
            .and_then(|chat| chat.files.pane.as_mut())
        {
            pane._refresh = Some(refresh);
        }
        cx.notify();
    }

    fn close_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((owner, id)) = &self.selected_chat
            && let Some(chat) = self
                .chats
                .get_mut(owner)
                .and_then(|chats| chats.iter_mut().find(|c| c.id == *id))
        {
            chat.files.pane = None;
        }
        self.composer_focus.focus(window, cx);
        cx.notify();
    }

    fn scroll_file(&self, key: &str, cx: &mut Context<Self>) {
        if let Some(pane) = self
            .selected_chat
            .as_ref()
            .and_then(|(owner, id)| self.chats.get(owner)?.iter().find(|c| c.id == *id))
            .and_then(|c| c.files.pane.as_ref())
        {
            let scroll = &pane.scroll;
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
            cx.notify();
        }
    }

    pub(super) fn render_file_pane(&self, cx: &Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let pane = self
            .selected_chat
            .as_ref()
            .and_then(|(owner, id)| self.chats.get(owner)?.iter().find(|c| c.id == *id))?
            .files
            .pane
            .as_ref()?;
        let changes = pane
            .content
            .as_ref()
            .and_then(|c| c.as_ref().ok())
            .and_then(|s| s.changes.as_ref().ok())
            .and_then(|c| c.as_ref());
        let content = match &pane.content {
            None => "Loading current file contents…".to_owned(),
            Some(Ok(_)) if changes.is_some() => String::new(),
            Some(Ok(snapshot)) if snapshot.text.is_empty() => "(Empty file)".to_owned(),
            Some(Ok(snapshot)) => snapshot.text.clone(),
            Some(Err(error)) => error.clone(),
        };
        let git_error = pane
            .content
            .as_ref()
            .and_then(|c| c.as_ref().ok())
            .and_then(|s| s.changes.as_ref().err());
        // The parent contains only chat + file pane, excluding the sidebar.
        // Use an explicit half so their different padding cannot skew the split.
        Some(div().id("file-pane").role(gpui::Role::Group).aria_label("Read-only file pane").debug_selector(|| "file-pane".to_owned()).w(gpui::relative(0.5)).flex_none().min_w_0().h_full().min_h_0().flex().flex_col().gap_2().p_3()
            .border_l_1().border_color(rgb(0x0044_464d)).text_color(rgb(TEXT_PRIMARY)).text_sm()
            .child(div().id("file-pane-header").debug_selector(|| "file-pane-header".to_owned()).flex_none().flex().items_start().gap_2()
                .role(gpui::Role::Group).aria_label(format!("Resolved path: {}", pane.path.display()))
                .child(div().flex_1().min_w_0().truncate()
                    .child(text!(pane.path.file_name().unwrap_or_default().to_string_lossy().into_owned())))
                .child(div().id("close-file-pane").flex_none().size(px(28.)).flex().items_center().justify_center().rounded_sm().debug_selector(|| "close-file-pane".to_owned())
                    .role(gpui::Role::Button).aria_label("Close file pane").tab_index(0).tab_stop(true).cursor_pointer()
                    .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                    .hover(|s| s.bg(rgb(0x0034_363d)))
                    .child(gpui::svg().data(include_bytes!("../../assets/close-panel.svg")).size(px(18.)).text_color(rgb(TEXT_SECONDARY)))
                    .on_click(cx.listener(|this, _, w, cx| this.close_file(w, cx)))
                    .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, w, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space" | "escape") { this.close_file(w, cx); cx.stop_propagation(); }
                    }))))
            .children(git_error.map(|e| div().id("file-pane-git-error").max_h(px(100.)).overflow_y_scroll().flex_none()
                .child(text!(format!("Working tree changes unavailable: {e}")))))
            .child(div().id("file-pane-content").debug_selector(|| "file-pane-content".to_owned())
                .role(gpui::Role::Group).aria_label(if changes.is_some() { "Working tree changes: HEAD and on-disk contents" } else { "Read-only file contents" })
                .aria_description("Current UTF-8 contents, not an editor. Arrow keys, Page Up/Down, Home/End scroll. Escape closes and returns to the composer; Tab reaches other controls.")
                .tab_index(0).tab_stop(true).track_focus(&pane.focus).key_context("FilePane")
                .focus_visible(|s| s.border_1().border_color(rgb(TEXT_PRIMARY)))
                .track_scroll(&pane.scroll).overflow_scroll().flex_1().min_h_0().min_w_0().font_family("Menlo")
                .on_action(cx.listener(|this, _: &CloseFilePane, w, cx| { this.close_file(w, cx); cx.stop_propagation(); }))
                .on_action(cx.listener(|this, _: &ToolUp, _, cx| this.scroll_file("up", cx)))
                .on_action(cx.listener(|this, _: &ToolDown, _, cx| this.scroll_file("down", cx)))
                .on_action(cx.listener(|this, _: &ToolLeft, _, cx| this.scroll_file("left", cx)))
                .on_action(cx.listener(|this, _: &ToolRight, _, cx| this.scroll_file("right", cx)))
                .on_action(cx.listener(|this, _: &ToolPageUp, _, cx| this.scroll_file("pageup", cx)))
                .on_action(cx.listener(|this, _: &ToolPageDown, _, cx| this.scroll_file("pagedown", cx)))
                .on_action(cx.listener(|this, _: &ToolHome, _, cx| this.scroll_file("home", cx)))
                .on_action(cx.listener(|this, _: &ToolEnd, _, cx| this.scroll_file("end", cx)))
                .child(changes.map_or_else(
                    || div().id("file-contents").child(text!(content)),
                    WorkingChanges::render,
                ).flex_none().debug_selector(|| "file-pane-text".to_owned()))))
    }
}
