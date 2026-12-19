# Behavior and verification notes

[← Back to the README](../README.md)

These notes preserve the implementation details, acceptance checks, and known
limitations previously documented in the README. Run commands from the repository root.
For the implementation invariants behind these behaviors (ownership, process
lifecycle, persistence, transport, cwd identity, storage), see the
[Architecture guide](architecture.md).

# simple-pi-ide

Simple Pi IDE for macOS, built with [GPUI](https://gpui.rs) (Rust-only UI, no WebView).

## Run on macOS

```sh
cargo run
```

This opens the Simple Pi IDE window with a sidebar placeholder and an empty
workspace (no chat selected). Dependencies are pinned in `Cargo.lock`.

Requires the Rust toolchain (rustup) and the Xcode command line tools. The app
uses GPUI's `runtime_shaders` mode, so no separate Metal Toolchain component is
needed.

## Standalone Chat

The permanent **Chat** section appears above and separate from **Projects**.
Its plus button creates sessions without adding or selecting a project. It collapses independently and
uses the same compact session rows as projects; it cannot be removed. Create
new sessions with the section plus buttons; there is no duplicate New Chat
footer.

Standalone chats run in the app-managed `chat-workspace` folder inside the app
state directory, not in the last selected project. The folder is created only
when starting a new chat or explicitly retrying setup. Drafts and sent Pi
sessions restore under **Chat**, with nothing selected on launch. Missing saved
working folders remain unavailable; reopening the app does not recreate them.

```sh
cargo test --locked --test behavior standalone_chat
```

## Delete a project and all its sessions

The project's trash button opens **Delete project and all sessions?**. Cancel
keeps everything. Confirm permanently discards that project's unsent drafts and
moves all its saved Pi histories to macOS Trash, including unopened sessions and
sessions in associated worktrees. The permanent Chat section and other projects
are not deleted. Project files, working folders and worktree edits are retained.

Deletion is blocked while affected IDE sessions are running/busy. The app
refreshes the complete session list and validates ownership before deleting,
then closes its idle writers before moving histories. Discovery or storage
failures keep the dialog open; partially completed Trash operations are reported
explicitly and retry only targets the remaining sessions. The project is removed
from the sidebar only after its draft and project-list changes are saved.

```sh
cargo test --locked --test behavior project_delete
cargo test --locked --lib project_delete
```

## Chats survive relaunch and rebuilds

The trash button also deletes unsent chats (including empty ones), after
confirmation. This permanently removes only the local draft; working folders,
project files and saved Pi histories are retained. The draft stays visible if
its removal cannot be saved, so storage failures can be retried safely.

Unsent chats now save their text and original working folder to app-local
`drafts.json`, alongside `projects.json`. Changes are written atomically off the
UI thread, with a final flush on normal quit. Sent histories remain owned by Pi.
On launch, saved Pi sessions are discovered under their original projects and
shown in the sidebar without opening a writer or selecting a chat. Click a saved
row to open it directly in the workspace; loading and retryable failures stay
inline in the sidebar, without a confirmation dialog. Already-open histories
select their existing chat instead of opening another writer. Missing working
folders are never silently recreated. Pi cannot detect external writers: close
the same session in other IDE/CLI instances before opening it here. The separate
`/resume` chooser retains its explicit external-writer handoff. The redundant
Resume Pi Session sidebar button is removed; **Command-Shift-O** opens session
discovery without changing the current draft, including when no chat is selected.

Discovery supports the verified Pi **1.9.x and 1.10.x** Node SDK contracts.
Previously the 1.9-only guard rejected installed Pi 1.10, hiding saved histories.
If discovery fails, use **Command-Shift-O** (or `/resume` in a chat) for recovery
details and **Retry listing**.
Previously discarded unsent drafts cannot be recovered retroactively. Text typed
for a subsequent turn in an already-sent chat remains runtime-only. An unreadable
or malformed draft store is preserved, with a warning and autosave disabled for
that launch; repair the file and restart. Disk-write failures are logged to stderr.

Verification:

```sh
cargo test --locked --test behavior persisted_chats
python3 tests/native_chat_persistence.py --evidence-dir /tmp/chat-persistence
python3 tests/native_spi031.py --actual-pi /opt/homebrew/bin/pi --check-sidebar-open --evidence-dir /tmp/chat-resume
```

## Copy the last response (SPI-048)

Enter `/copy` in an idle chat (or click its slash-chooser row). Pi selects the
last eligible assistant reply through `get_last_assistant_text`; the IDE writes
that exact text to the macOS system clipboard. This copies plain text/raw
Markdown, not rendered formatting, thinking, tools or the user's prompt. Pi owns
eligibility, concatenation and trimming, including replies with no text.

A visible notice confirms copying or explains that there is no assistant text;
no-content and failed reads leave the clipboard unchanged. Unsent chats never
borrow another chat's response. Reads run off the UI thread, block repeated
activation/Send, and have a 15-second deadline. A failed/malformed read closes
that Pi connection with reopen guidance rather than reusing an uncertain stream.
No slash text is sent as a prompt; `/quit` remains a separate later card.

Acceptance (disposable native macOS UI, actual Pi, local loopback model):

```sh
cargo build --locked --bin simple-pi-ide
cargo test --locked --test behavior spi048
python3 -B tests/native_spi048.py --actual-pi /path/to/pi --evidence-dir /tmp/spi048-native
```

The native check pastes multiline Unicode/raw Markdown into a separate AppKit
scratch field using Cmd-V. It checks unchanged pasteboard data/types/change
count for unsent chats and an actual Pi session whose latest normal reply has
no text, plus busy activation. Original clipboard data is restored on cleanup.
Verified with Pi 1.9.0 and 1.10.0 for this new-chat copy flow only; this does not
extend the existing saved-session catalog's Pi 1.9 compatibility. Scripted
production-action coverage additionally checks malformed/rejected/lost replies.
No remote-provider or VoiceOver claim.

## Compact a session (SPI-047)

In an idle open Pi session, enter `/compact`, optionally enter summary
instructions in the graphical field, then confirm **Compact session now**.
Blank input uses Pi's default. Escape/Close cancels before confirmation.
The existing shared-folder run guard requires explicit Continue if another IDE
run is active there. While compaction runs, Send/session actions and dismissal
are blocked; Quit waits for the actual result. The RPC has a five-minute deadline.

Completion displays only Pi's validated summary and reported tokens-before,
not invented savings or a replacement transcript. Pi errors (including an empty
or already compacted session) never become success. If the result is uncertain,
the connection closes: reopen the saved session in Pi before retrying. Outcomes
remain visible after closing the dialog. Pi alone writes compaction history.

Acceptance (native macOS UI, actual **Pi 1.9.x**, disposable loopback model):

```sh
cargo build --locked --bin simple-pi-ide
cargo test --locked --test behavior spi047
python3 -B tests/native_spi047.py --actual-pi /path/to/pi-1.9 --evidence-dir /tmp/spi047-native
```

Native assertions cover optional input delivered to the real model adapter,
forced provider failure without success, shared-folder cancel/explicit approval,
progress/Escape/Quit/Stay Open, an actual saved compaction, and CLI export plus
`--print --session` reopening with the saved summary in model context. Scripted
production-action tests additionally cover blank input, unavailable sessions,
malformed/lost replies, closed uncertain connections, and retry after rejection.
No remote-provider, VoiceOver or Pi 1.10 catalog compatibility claim.

## Clone a session (SPI-046)

In an idle populated Pi session, enter `/clone`, then confirm **Clone session
now** (or Enter). Escape/Close cancels before any operation. Pi clones the
saved session at its **current history position**; the current chat adopts the
clone's distinct identity and retained transcript under the same project.
`/session` shows its separate ID and file. The source remains independently
resumable and its history is untouched. The clone keeps the effective cwd
(including an existing worktree); no new worktree or model prompt is created.

The existing shared-folder warning guards both cloning and subsequent Send.
Continue explicitly approves concurrency; Cancel leaves the source/clone and
history unchanged. Pi's own cancellation is visible even after closing the
dialog. An uncertain Pi result or failed identity/history/project binding closes
the connection with recovery guidance, never retries or sends as the source.

Acceptance (disposable native macOS UI, actual **Pi 1.9.x**, local model):

```sh
cargo build --locked --bin simple-pi-ide
cargo test --locked --test behavior spi046
python3 -B tests/native_spi046.py --actual-pi /path/to/pi-1.9 --evidence-dir /tmp/spi046-native
# Optional native wrapper:
SPI_ACTUAL_PI=/path/to/pi-1.9 cargo test --locked --test behavior spi046_actual -- --ignored --nocapture
```

Native assertions cover populated history, separate session file/ID and project
association, same cwd/no worktree, independent continuation, Escape and actual
Pi veto, and shared-folder Send/Clone warnings during a held source run.
Scripted-Pi GPUI coverage additionally exercises uncertain responses/disconnects,
failed history/identity reads, real association-directory obstruction, blocked
Send after failure, and a source cwd different from its project. No Pi 1.10
catalog compatibility, remote-provider or VoiceOver claim.

## Fork a session (SPI-045)

In an idle open Pi session, enter `/fork`, select a user turn with Up/Down,
Home/End or a click, then press Enter to confirm. Escape/Close cancels without
creating a session. Pi forks **before** the selected turn into a distinct
session; the current chat adopts that session's identity, retained transcript,
model/thinking and saved project association. The source history remains
unchanged. No prompt is sent automatically and no worktree is created: the
fork keeps the source's effective cwd, even when it differs from the project.

An active IDE run in that folder requires explicit Continue before another
fork or Send; Cancel preserves the fork/draft without sending. Pi can also veto
a fork. If a fork may have happened but its result, history or project binding
cannot be verified, the connection closes with recovery guidance instead of
retrying or labeling an uncertain session as the source.

Acceptance (disposable native macOS UI, actual **Pi 1.9.x** and loopback model):

```sh
cargo build --locked --bin simple-pi-ide
cargo test --locked --test behavior spi045
SPI_ACTUAL_PI=/path/to/pi-1.9 cargo test --locked --test behavior spi045_actual -- --ignored --nocapture
# Or run directly with a persistent evidence destination:
python3 -B tests/native_spi045.py --actual-pi /path/to/pi-1.9 --evidence-dir /tmp/spi045-native
```

The native scenario cancels and confirms through the production selector,
asserts actual source/fork files and UI identity/transcript/cwd, holds a real Pi
source run to assert both concurrency warnings, cancels and then continues the
fork after settlement. GPUI coverage additionally checks Pi veto/rejection,
partial failures, a blocked real association directory, distinct project/cwd,
and an 80-turn selector. The existing session catalog supports Pi 1.9.x only;
Pi 1.10 compatibility is not added here. No remote-provider or VoiceOver claim.

## Composer slash chooser (SPI-040/SPI-041)

Start a draft with `/` to open the built-in selector. Type a prefix to filter;
Up/Down wrap through matches, Home/End reach the first/last match, and Enter
activates the highlighted entry. Esc dismisses without changing the draft;
Down/Up or Ctrl-Space reopens it. Focus stays in the composer, and the selected
row scrolls into view. Dismissal and draft state belong to each chat.

The fixed list is `/model`, `/thinking`, `/new`, `/resume`, `/name`, `/session`,
`/tree`, `/fork`, `/clone`, `/compact`, `/copy`, `/quit`. `/new` uses the
**same New Chat action** as the sidebar, opening one unsent chat in the selected
project. `/model` and `/thinking` open the **existing graphical next-prompt
pickers**, focused with the current value selected. Up/Down and Home/End browse;
Enter/Space or clicking an option confirms. Only confirmation changes settings
and consumes the originating slash draft. Esc cancels, preserving settings and
the exact draft, and returns focus to the composer; Ctrl-Space reopens the slash
chooser. A newer draft edited while the picker is open is never consumed.
`/resume`, `/name`, `/session`, `/tree`, `/fork`, `/clone` and `/compact` open their dedicated
graphical flows (SPI-042–047). `/copy` writes Pi’s last eligible response to
the system clipboard (SPI-048); only `/quit` still says **not wired yet**. There is no terminal emulator or arbitrary
extension-command execution.

Leading-slash drafts, including unknown commands and dismissed selectors, are
never sent to Pi. Remove the initial slash or begin with ordinary prose to send
literal slash-prefixed text. While Pi is busy, command activation is paused;
Enter/Cmd-Enter/Ctrl-Enter cannot send, steer or queue the draft. Esc first
closes an open selector rather than stopping the run; the usual Stop/Esc flow
remains available after dismissal.

Acceptance (disposable project/profile; actual macOS UI and installed Pi with
a controlled loopback model, not a remote provider):

```sh
cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi040.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi040-native
python3 -B tests/native_spi041.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi041-native
cargo test --locked --test behavior spi040
cargo test --locked --test behavior spi041
```

Native assertions cover the twelve entries, keyboard navigation/dismiss/reopen,
one New Chat without sent history, unavailable/unsupported input, guarded draft
Enter and slash activation during a held real Pi run, and unchanged config and
project files. They inspect Pi's saved user messages and native accessibility
text, not private command helpers. Scripted-Pi GPUI action tests additionally
cover pointer activation, Home/End/wrap scroll geometry, Ctrl-Space and per-chat
chooser isolation. SPI-041 additionally confirms model/thinking through keyboard
slash commands, browses and cancels second selections, reopens with the current
values selected, and checks the next prompt's delivered model and reasoning
effort at the loopback provider plus Pi's saved user message. Scripted action
coverage adds pointer selection, per-chat picker ownership, and newer-draft
preservation. No VoiceOver or remote-provider claim is made.

## Open-file refresh (SPI-039)

Leave a file pane open: its current contents and net HEAD-to-disk changes
refresh automatically after outside edits, saves/replacements, and HEAD changes.
Reverting disk to HEAD clears the change view even if the index still differs.
A missing/unreadable/unsupported file replaces old contents with an error;
restoring a readable file recovers without reopening the link.

Refresh reads run off the UI thread, sequentially, with a one-second delay
between reads. This is periodic refresh, not an instantaneous filesystem-event
watcher; slow filesystem/Git reads add latency. Only the selected chat starts
reads; returning to another chat refreshes its retained pane on the next tick. Each
pane keeps its original link, chat/worktree identity, focus and scroll, follows
symlink retargeting, and uses the resolved file's own HEAD. Closing or replacing
a pane cancels its refresh loop. An in-flight read may finish off-thread, but
cannot update a replacement/closed pane. Existing 4 MiB/diff limits and content
fallback remain; nothing edits, stages or attributes changes to a chat.

Acceptance (disposable projects/profile; actual macOS UI, Git and installed Pi
with a controlled loopback text model, not a remote provider):

```sh
cargo build --locked --bin simple-pi-ide
for case in git non-git; do
  python3 -B tests/native_spi039.py --actual-pi /opt/homebrew/bin/pi --case "$case" --evidence-dir "/tmp/spi039-native-$case"
done
cargo test --locked --test behavior spi039
```

Native checks externally assert live edits, revert-to-HEAD clearing, removal,
recovery, binary rejection, atomic replacement, HEAD-only changes, separate
chat/worktree contexts and closed-pane behavior. Scripted-Pi GPUI action checks
also cover symlink retargeting, directory/non-UTF-8 replacement, switching files
while open and controlled refresh time. Native checks close the pane to reach
a second link clipped by the default narrow layout; they do not establish
VoiceOver behavior or remote model quality.

## New files and content fallback (SPI-038)

Open an untracked file through an **Open file: …** link. When its own checkout
has an applicable HEAD commit, the read-only pane shows **New file (not in
HEAD)** and its current lines as additions against an absent baseline. Empty
new files are explicitly labeled. As with tracked changes, the comparison is
against HEAD, not the index: a staged addition is also new relative to HEAD.

Unchanged files show their full current contents, without an empty diff. Files
outside Git, files in unborn repositories, and files opened when Git or an
applicable commit is unavailable also show current contents without a diff or
new-file label. A failed baseline lookup can include a local diagnostic. An
external path or nested checkout uses its own repository, never the chat's HEAD.
This adds no editing or staging. SPI-039 supplies automatic refresh as described above.

Acceptance (disposable projects/profile; actual macOS UI, Git and installed Pi
with a controlled loopback text model, not a remote provider):

```sh
cargo build --locked --bin simple-pi-ide
for case in git non-git no-git unborn; do
  python3 -B tests/native_spi038.py --actual-pi /opt/homebrew/bin/pi --case "$case" --evidence-dir "/tmp/spi038-native-$case"
done
cargo test --locked --test behavior spi038
```

Native checks open untracked/empty-new, unchanged, non-Git, missing-Git and
unborn files through production transcript links. They also cover an external
non-Git file and a nested unborn repository from a chat with a valid HEAD,
check new-file column geometry, and assert unchanged file bytes/index/config
and a surviving sentinel process. Scripted-Pi GPUI checks add a literal
pathspec-like new filename in a new subdirectory. No VoiceOver claim is made.

## Tracked working tree changes (SPI-037)

Open a tracked file through any **Open file: …** link. Its read-only pane shows
**Working tree changes**, with **HEAD** on the left and **On disk** on the right.
This is the net difference between the pinned HEAD blob and the current file,
not staged and unstaged diffs stacked together. Changes are not attributed to
the selected chat. The baseline SHA and resolved file path identify the snapshot.

Staging one edit and leaving another unstaged shows both net edits once.
Staging an edit then reversing it on disk shows the full current contents
without a diff (SPI-038), even while the index still differs. Each file's resolved checkout supplies its
own HEAD, including linked worktrees and absolute paths into other checkouts;
no fallback to the parent project's HEAD or the IDE process cwd is used.

Red/minus rows are baseline lines; green/plus rows are on-disk lines, aligned
with three context lines around each changed region. Line numbers belong to
each side. `␍` exposes carriage returns, and `⟪no newline⟫` marks a missing final
newline. Both sides scroll together with the existing pane controls. Reads and
line alignment run off the UI thread, never invoking filters, external diffs,
or a shell. The index and project files are not changed.

SPI-039 now refreshes this snapshot while the pane remains open. There is
no editor or staging control. SPI-038 adds new-file classification
and current-content fallback as described above; a baseline read failure is
explained alongside current contents, never shown as a clean diff. Each input is limited to 4 MiB; the diff
display is explicitly capped at 1000 rows and 2000 characters per line. Very
expensive alignments may be coarser after a 250 ms alignment deadline, without
omitting changes except the explicitly labeled display cap.

Acceptance (disposable projects/profile; actual macOS UI, Git and installed Pi
with the existing controlled loopback text model):

```sh
cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi037.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi037-native
cargo test --locked --test behavior spi037
```

The native check asserts net staged+unstaged changes, staged edits reversed on
disk, and equivalent paths in two worktrees with distinct HEADs and contents.
It checks native side-by-side geometry, read-only behavior, per-chat pane/draft
retention, unchanged indexes/project/config and a surviving sentinel process.
Scripted-Pi GPUI checks use real Git and add literal pathspec-like filenames,
insert/delete/empty files, newline/CRLF changes, baselines beyond 64 KiB,
binary/non-UTF-8/oversize baseline errors and explicit display limits. No remote
model, VoiceOver or automatic-refresh claim is made.

## Open files reported by Pi tools (SPI-036)

Successful built-in Pi **write** and **edit** actions show **Open file: …**
beneath the tool status, even with tool details collapsed. The target comes
from the execution's explicit `path` argument, confirmed by its successful
final result, not a guess from result prose. `write` can create **or overwrite**;
the IDE does not invent a created/modified classification.

Click the link, or Tab to it and press Enter/Space. It uses the **same read-only
file pane** described below, with the selected chat's effective working folder
(including isolated worktrees) for relative targets. Absolute targets and exact
filenames containing spaces/punctuation are supported. Tool targets use Pi's
lexical `.`/`..` resolution before filesystem access: `link/../file.txt` names
the working folder's `file.txt`, not a symlink target's parent, and
`missing/../file.txt` does not require `missing` to exist. Ordinary text links
keep their separate filesystem-path semantics. Each activation reads
current contents; a removed/unreadable target opens the existing error/retry
view. The pane, draft and links stay with their chat. Saved successful tool
history exposes the same links on resume.

Running, failed or incomplete tool calls, `read`, shell/custom tools, and opaque
metadata do not establish changed files. There is no generic changed-file
schema or arbitrary-prose inference. This slice supports literal relative and
absolute target paths up to 4096 UTF-8 bytes, not Pi's `@`/`~`/file-URL or
Unicode-space normalization syntax; unsupported targets remain inspectable in
tool details without a potentially misresolved link. Tracked files also use the HEAD-to-disk view above. There is no automatic
refresh, second viewer, editor or write-back.

Acceptance (disposable projects/profile; actual installed Pi executes real
write/edit tools, controlled loopback model):

```sh
cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi036.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi036-native
cargo test --locked --test behavior spi036
# Path-resolution regressions, each running actual Pi write + edit:
for case in symlink-parent missing-parent absolute-parent root-and-dots; do
  python3 -B tests/native_spi036.py --actual-pi /opt/homebrew/bin/pi --path-case "$case" --evidence-dir "/tmp/spi036-native-$case"
done
```

The native check sends via the production UI, asserts no link for a speculative
model tool call, opens both confirmed paths **while the turn still runs**, and
checks their actual live contents/resolved paths in an isolated chat versus a
conflicting parent file. It checks read-only behavior, current bytes on reopen,
chat/draft isolation, unchanged unrelated files/config and a surviving sentinel
process. Saved Pi tool-result records substantiate actual tool execution.
Scripted-Pi GPUI checks add saved-history/keyboard activation, absolute targets,
removed files, and no links for failed/incomplete/unknown/pathless operations or
prose/private metadata. No remote-provider, VoiceOver or file-watching claim.

## Open explicit chat paths (SPI-035)

Existing file paths in sent user text and streamed/saved Pi text expose a
labeled **Open file: …** link beneath that message. Relative paths resolve from
that chat's **Effective working path**, including its isolated worktree, never
from the parent project or the IDE process cwd. Readable absolute paths outside
the project are supported. Whitespace/punctuation delimit ordinary paths;
backticks or quotes preserve spaces and punctuation (for example
`"/tmp/outside file.txt"`). Extensionless names and Markdown destinations also
work. URLs, shell/environment expansion, and inferred edits are not handled
by this text-path slice. Confirmed Pi tool targets are handled separately above.

Click a link, or Tab to it and press Enter/Space. A read-only side pane shows
its resolved absolute path and current UTF-8 contents. It is not an editor and
never writes the target. Arrow keys, Page Up/Down, Home/End and the wheel scroll
contents. **Close file pane** or Escape in its contents returns focus to the
composer without clearing the draft. The pane belongs to its chat.

If a linked file disappears or becomes unreadable, its link remains available
and activation explains the failure; restore the file/permissions and activate
it again to retry. Directories/special files, non-UTF-8/binary data, and files
over 4 MiB show an explanatory error instead of being silently truncated.
Metadata discovery and reads run off the UI thread; file contents are read only
on activation, never sent to Pi or persisted in IDE state. This is a snapshot
on open: tracked files now use the HEAD-to-disk view above; automatic refresh
remains a later card.

Acceptance (disposable files/profile, production native UI, actual installed
Pi with a controlled loopback text model rather than a remote provider):

```sh
cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi035.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi035-native
cargo test --locked --test behavior spi035
```

The native check observes links **before streaming completes**, opens an
isolated relative path versus a conflicting parent-project file and a readable
external absolute path containing spaces, checks path/content/no editing,
removes/chmods files **after linking** and asserts helpful activation errors,
repairs permissions and retries, and checks draft/focus and unchanged unrelated
files/config plus a surviving sentinel process. Scripted-Pi GPUI checks add
keyboard link activation, Unicode/empty contents, extensionless/Markdown names,
symlinks, invalid UTF-8/binary/oversize errors and regular files replaced by a
directory or FIFO. No remote-model, VoiceOver or file-watching claim is made.

## Delete a saved session (SPI-034)

Open the saved chat by clicking its sidebar row, then
choose **Delete session** in its header. A compact, centered confirmation popup
overlays the existing chat instead of replacing the workspace. The dimmed
backdrop blocks background input, and Tab/Shift-Tab stay within the popup.
The reference-style dark popup has a **Delete chat?** heading, a top-right close
icon, a muted description naming the session, and right-aligned **Cancel** and
red **Delete** buttons with blue keyboard-focus borders. Unlike the reference's
permanent-deletion wording, the description accurately explains the Trash operation.
**Cancel**, the close icon, or Escape returns to the unchanged chat and leaves
its history untouched.
Blocking or storage-failure details appear in the chat's status, not in the popup. A running/busy IDE session
cannot be deleted: cancel, **Stop**, and wait for settlement first. Close the
same history in Pi CLI and any other IDE instance before confirming; Pi cannot
reliably detect external writers, and the IDE never stops them.

**Delete** closes/reaps this history's owned idle Pi writer,
then asks macOS Foundation to move **only the history file** to Trash. There is
no permanent-delete fallback. The chat disappears only on success. Project
files, edits, working folders, Git worktrees and IDE ownership metadata are
not removed. Worktree cleanup remains a Git CLI task. A missing working folder
does not prevent deleting its surviving read-only history.

A Trash/storage failure shows an error and retains the chat, transcript and
draft. Repair storage/permissions and retry Delete session. Because its idle
writer was closed before attempting Trash, sending stays disabled after a
failure: restart the IDE and reopen the saved history to resume sending.
Cancellation is unavailable once a confirmed Trash operation starts; native
close/Quit waits for the operation or lets you Stay Open.

Acceptance (disposable profile and isolated Git worktree; actual macOS/Pi,
controlled loopback model):

```sh
cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi034.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi034-native
cargo test --locked --test behavior spi034
```

The native test cancels, blocks deletion during an actual running turn, stops
through production UI, forces a real Foundation Trash failure with an immutable
disposable history, repairs it and retries. It checks the sidebar, IDE Resume
and actual interactive Pi CLI `--resume` lists; verifies the exact saved bytes
in the real account's Trash, then absence after restart; and asserts unchanged
project/worktree files, an untracked working sentinel, unrelated history/config
and a surviving sentinel process. Only that verified disposable Trash item is
cleaned afterward. GPUI checks cover mouse/keyboard cancellation and replaced
history identity/directory/symlink failures retaining the chat and draft. They
use a scripted Pi boundary; no VoiceOver, remote-provider, external-writer lock
or external-volume Trash integration claim is made.

## Rename a saved chat (SPI-033)

Open the chat and wait for Pi to settle, then choose **Rename chat** in its
header. The name field starts with the existing sidebar name, selected for
replacement. **Save name** (or Enter) trims whitespace and saves a non-empty,
single-line name through Pi; names are limited to 1024 UTF-8 bytes and cannot
contain control characters. Tab reaches Save/Cancel; **Cancel rename** or
Escape leaves the old name and message draft unchanged. Unsent chats and
missing-folder, read-only histories cannot be renamed.

The IDE uses the chat's existing idle Pi writer (`set_session_name`, followed
by identity/name confirmation with `get_state`). It does not rewrite JSONL,
change session filenames/IDs, store a separate local name, or start a second
writer. Only Pi's confirmed value updates the sidebar and header. Pi persists
the name so it appears in Resume, after an IDE restart, and in the CLI footer
when you hand the session back to Pi CLI using the steps below.

A rejected write retains the old name; repair session-storage permissions/free
space and retry or Cancel. While saving, cancellation is unavailable; native
close/Quit can wait for the save or return to the dialog via Stay Open. If the
RPC acknowledgement/state is lost, the displayed name stays unchanged but Pi
**may have saved it**. The IDE blocks further writes on that unverified
conversation: Cancel, close the IDE, and reopen the saved session to verify
before retrying. This is not a guarantee against concurrent external writers
or Pi/filesystem partial-write failures.

Acceptance (disposable profiles; actual macOS/Pi, loopback model only for seeding):

```sh
cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi033.py --actual-pi /opt/homebrew/bin/pi --check-pending --evidence-dir /tmp/spi033-native
python3 -B tests/native_spi033.py --actual-pi /opt/homebrew/bin/pi --ide-created --evidence-dir /tmp/spi033-native-ide
cargo test --locked --test behavior spi033
```

Both native variants rename through the production UI, retain the composer
draft, cancel a second rename, cause an actual Pi append rejection with a
read-only disposable history, repair storage and retry, then reopen in the IDE
and actual interactive Pi CLI and observe the name. Assertions check persisted
entries, valid parent links, unchanged unrelated history/settings/association
and a surviving sentinel process. `--check-pending` additionally uses an
explicitly **scripted external RPC boundary** to hold saves while exercising
Escape/Cancel, native Close, Stay Open and wait-and-quit with owned-child reaping;
normal discovery still uses the installed Pi's real SDK. GPUI scripted checks
cover Unicode, blank/oversized names, keyboard controls, rejected writes and
acknowledgement loss/name/identity mismatches. No remote-provider or VoiceOver
claim is made.

## Open a saved session (SPI-031)

Select its parent project → **Command-Shift-O** → **Open session**. Before
confirming **CLI writer closed — Open session**, finish/stop the turn in Pi CLI,
exit with `/quit` or Ctrl-D, and wait for that process to exit. Also close the
same history in any other IDE instance. **Pi provides no reliable external
writer detection or lock** (SPI-007); the confirmation is a user handoff, not
proof that another writer is absent. Never keep two writers on one history.
The IDE does not kill, inspect, or take ownership from external processes.

Opening refreshes the selected file's project association/cwd and saved model
and thinking values through Pi 1.9's read-only, in-memory SDK projection. It
starts Pi with `--session <absolute-history-file>` in the **original effective
cwd**, including the original nested worktree directory; it never creates a new
worktree, changes the history header, adds the cwd as a project, or falls back
to another folder. History comes from Pi's `get_messages` active session context
(text and tool results, not private thinking/opaque metadata). The composer
restores saved next-prompt model/thinking, independently of global defaults;
historical responses are labeled as saved history rather than inventing a
per-turn thinking level. Unavailable saved intent stays visible and blocks Send
without substituting another model. Choose an offered value explicitly or
repair Pi configuration and reopen after closing the writer.

An already-open session selects its existing sidebar chat, including while its
turn is running; it does not open a second writer or discard its draft. Cancel
also works during startup. A cancelled startup must finish/reap before another
handoff can start; retry once it closes. Missing/moved cwd/history, changed
ownership/identity, startup/trust failures or altered saved values show safe
recovery guidance without importing a chat or sending a prompt. Opening is
bounded to a 32 MiB source history and a 4 MiB Pi RPC record; oversized sessions
fail rather than silently truncating history. UUID sessions
retain the durable project mapping; Pi's supported custom CLI IDs remain scoped
to their original project cwd without widening the UUID-only IDE mapping format.

### Hand a session back to Pi CLI

1. Settle the IDE turn (or **Stop** and wait for settlement).
2. Copy the absolute history path from the Resume chooser's row and the
   **Effective working path** from the chat. Close the IDE and wait for it to
   exit/reap its owned Pi processes. Removing a project is **not** a handoff.
3. In a terminal, with the same Pi profile/configuration:

   ```sh
   cd '/absolute/original/effective/cwd'
   pi --session '/absolute/history-file.jsonl'
   ```

4. Pi restores its saved history/settings. When returning to the IDE, exit that
   CLI writer first, then use Resume and confirm the handoff again.

Acceptance (disposable profiles; actual macOS/Pi, controlled loopback model):

```sh
cargo build --locked --bin simple-pi-ide
python3 tests/native_spi031.py --actual-pi /opt/homebrew/bin/pi --symlink-store --evidence-dir /tmp/spi031-worktree-symlink
python3 tests/native_spi031.py --actual-pi /opt/homebrew/bin/pi --shared --custom-id --check-cancellation --evidence-dir /tmp/spi031-shared
cargo test --locked --test behavior spi031
```

Native tests create CLI and IDE histories (including a symlinked history store),
restart, open/cancel/resume through the production UI, select both IDE-created and imported duplicates (also while
running), and assert the actual Pi bash result's original cwd/content, saved
model/high thinking despite different defaults, one resumed user append, no
extra history/worktree/project, unchanged config and an unrelated sentinel.
They exercise missing cwd, unavailable saved-model intent with blocked Send,
and a sequential IDE → CLI `--session` turn retaining prior context/settings.
`--check-cancellation` additionally uses a **scripted SDK/RPC boundary** held at
startup to verify responsive Cancel, overlap prevention, retry and native close
reaping only the owned child. GPUI scripted tests cover keyboard Open/confirm,
restored text/tool output, duplicate selection, one append and recovery after
missing file/cwd, changed owner/identity, clamped thinking and storage failures,
plus distinct histories in different projects that reuse a custom CLI ID.
Scripted model-boundary coverage also distinguishes the SDK's latest physical
model from a still-registered logical virtual selection; actual virtual-provider
integration is not claimed. No remote-provider, VoiceOver or concurrent-external-writer safety claim is made.

## Resume Pi Session listing (SPI-030)

Select a project, then press **Command-Shift-O**, or use `/resume` from an idle
chat. There is no separate Resume button in the sidebar. The project-level chooser lists
Pi sessions whose canonical cwd is exactly that project, plus surviving
IDE sessions bound to that original parent by the saved SPI-029 mapping
(including isolated/nested worktree cwd paths). Each row shows Pi's name or
first message, identity, working folder, updated time, message count and history
path. Saved parent ownership takes precedence over cwd; folders merely nested
inside a project are not implicitly its sessions. Missing histories do not
become ghost entries, and equivalent paths are deduplicated.

Choose a row's **Open session**, or Tab into the list and use Up/Down,
Page Up/Down, Home/End then Enter/Space. SPI-031 opens the selected history after
the explicit writer handoff below. **Cancel** or Escape leaves the sidebar and
current draft unchanged. Removing/re-adding the parent project or restarting
the app does not erase saved worktree/session associations. Launch still
selects no chat.

Discovery runs off the UI thread through the **Node SDK bundled with the
PATH-selected Pi 1.9/1.10 installation** (`SessionManager.listAll`), not a second
history parser or a writable RPC conversation. `node` must also be on that
PATH. The adapter checks the package’s 1.9.x/1.10.x version before relying on its
store convention. Other versions, standalone binaries or wrappers without a
discoverable SDK report an error; the IDE never guesses their session store. Pi's startup session-dir
precedence is retained (`PI_CODING_AGENT_SESSION_DIR`, then Pi's `sessionDir`
setting, then the default per-cwd store). Saved mappings also locate histories
outside the current default store. No auth, extensions or prompts are loaded.

The chooser distinguishes **Listing…**, **No Pi sessions associated with this
project**, and **Could not list Pi sessions** with **Retry listing**. Invalid
mappings/settings, unreadable stores, skipped/corrupt histories and SDK/startup
failures are errors, never a successful empty result. It does not expose raw
SDK diagnostics. Discovery is cancelled on dismissal and window-owned children
are reaped on close; results are bounded to 15 seconds, 2,000 associated rows
and 4 MiB rather than silently truncating. Tab into the list and use arrows,
Page Up/Down, Home/End to choose and reveal rows; Enter/Space opens the chosen
row, while Tab to Cancel and Enter/Space dismisses.
The visible chooser owns keyboard focus on initial display, Retry and return
from Quit → Stay Open. Listing updates retain focus within its controls; Escape
dismisses the chooser without stopping a running chat.

Acceptance (disposable profiles; actual macOS/Pi + loopback model):

```sh
cargo build --locked --bin simple-pi-ide
python3 tests/native_spi030.py --actual-pi /opt/homebrew/bin/pi --check-cancellation --evidence-dir /tmp/spi030-actual
python3 tests/native_spi030.py --actual-pi /opt/homebrew/bin/pi --shared --custom-store environment --evidence-dir /tmp/spi030-shared
python3 tests/native_spi030.py --actual-pi /opt/homebrew/bin/pi --custom-store settings --evidence-dir /tmp/spi030-settings
cargo test --locked --test behavior spi030
```

The native tests create named CLI sessions in A/B and an IDE session using
actual Pi, then drive Resume/Cancel, process restarts and native Remove/re-add.
External assertions check A-only identities, the retained IDE cwd/parent,
no sidebar imports, unchanged histories/mappings/configuration and an unrelated
sentinel process. They also exercise empty state, mouse/keyboard Retry after
recovery and repeated failure, and keyboard dismissal after native Close,
Cmd-Q/Cmd-W, menu Quit or native termination → Stay Open (pointer, Enter,
Space and Escape). The actual Pi response is held at the disposable loopback
model during the quit-return matrix, then released to settle normally.
Scripted SDK-boundary GPUI tests additionally cover corrupt/skipped history,
SDK failures, invalid directories, saved-parent precedence, missing history,
keyboard scrolling and unchanged drafts. `--check-cancellation` additionally
uses a scripted stalled Node boundary to verify loading/quit-return focus,
list/Cancel focus retention when results or errors arrive, and responsive Cancel
and native close reaping only the owned discovery child. Normal enumeration still
uses the actual Pi SDK. No remote-provider, VoiceOver or
session-opening claim is made.

## Persistent session ownership (SPI-029)

Send opens a **persistent Pi conversation**, reads Pi 1.9's `get_state`
`sessionId`/`sessionFile`, and saves an app-owned association **before delivering
a prompt**. Read-only New Chat/model previews remain `--no-session` and create
neither a binding nor saved history. Pi alone writes its normal JSONL history;
the IDE never rewrites its header, cwd, or messages.

Each app-local `session-associations/<Pi-session-UUID>.json` contains `version: 1`,
`session_id`, `session_file`, the original canonical `project_path`, and the
chat's `effective_cwd` (including the nested directory in an isolated worktree,
or the source directory for Shared chats). This metadata is separate from
`projects.json` and `worktrees/*/context.json`. Confirmed project deletion keeps
these ownership records and all working folders/edits, but now moves the
project's saved Pi histories to Trash and deletes its local drafts. Re-adding a
project does not resurrect those deleted sessions. Working folders are not
added as projects. Resume lists associated sessions (SPI-030) and opens a
selected history after the SPI-031 handoff. Relaunch still selects nothing.
Older memory-only conversations cannot be recovered or retroactively associated by guessing from a cwd.

Writes run off the UI thread. A complete, synced temporary file is atomically
published without replacement; per-session files avoid losing another chat's
binding. Repeated Sends verify the same binding rather than rewriting it. A
missing/invalid Pi identity, storage error, or corrupt/conflicting existing
binding blocks delivery, retains the draft and idle conversation for retry, and
shows safe guidance. Check app-state storage permissions/free space first; Pi
must expose a UUID `sessionId` and absolute `sessionFile`. Never delete or change
an association merely to resolve a conflict without checking its original owner.
A lazily allocated Pi session file need not exist before its first conversation
entry; metadata can therefore precede saved history after a rejected Send.

Acceptance (disposable profiles; actual macOS/Pi + loopback model):

```sh
cargo build --locked --bin simple-pi-ide
python3 tests/native_spi029.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi029-actual
python3 tests/native_spi029.py --actual-pi /opt/homebrew/bin/pi --shared --evidence-dir /tmp/spi029-shared
cargo test --locked --test behavior spi029
```

The native tests drive New Chat/Send, process restarts, Remove Project, and
re-add via the native folder picker. External assertions match the real Pi
history's identity/cwd to the original parent binding and verify byte-unchanged
history/metadata across removal/re-add. Supplemental actual Pi RPC resumes use
the retained file/cwd and recover the same identity/messages after restart and
re-add; this is **not** a claim of an unavailable IDE resume UI. Scripted GPUI
action-path checks additionally cover two isolated chats, Shared retry after
storage failure, missing/invalid identities, and corrupt/conflicting bindings.
No remote-provider, VoiceOver, or later-card session-listing claim is made.

## Pi defaults, choices, and next-prompt settings (SPI-026–SPI-028)

New Chat reads Pi's effective startup model and thinking level in the chat's
prepared working folder, before any Send. The composer shows **Next prompt model** and
**Next thinking**; **Inspect Pi choices** opens a read-only list of the models and
thinking levels Pi offers. No catalog, ranking, or Recommended choice is
invented by the IDE. Tab/Space opens the disclosure; Tab into its list and use
arrows, Page Up/Down, Home/End to inspect long lists without changing selections.
**Model…** opens the models Pi offers for this chat. Click an option,
or Tab into the picker and use Up/Down, Home/End to browse and Enter/Space to
select. The selected model is used on this chat's next explicit Send and remains
selected for subsequent Sends until changed. It never changes or steers a
response already running, even if selected mid-stream; other chats are untouched.
Each response's **Pi · provider/model · thinking level** label retains the settings
captured for that turn, distinct from the composer's next-prompt selections.

Click **Next thinking** to choose from Pi's supported levels for the selected
next-prompt model. The picker focuses its list when opened: Up/Down, Home/End
browse and scroll; Enter/Space selects. Choosing thinking while a response runs
changes only this chat's next explicit Send, never the active turn or another
chat. Switching models preserves the thinking intent, even if Pi would reset or
clamp it. A disposable Pi preview reads that model's supported choices without
touching the running conversation. While discovery is pending, choices are
unverified; incompatible intent stays visible as **unavailable**. Explicitly
choose an offered level to recover; no substitute is silently selected.

Send captures the draft and explicit model/thinking intent, including before a
concurrency warning or readiness check. Later edits remain for a future Send. Before delivery, the
adapter rereads Pi's available models, applies the captured selection via
`set_model`, and verifies Pi's effective state. A removed/rejected selection
submits nothing and retains the draft for retry; no substitute is chosen.
The latest validated model catalog remains available after rejection: explicitly
choose another offered model to continue the same chat, even if the rejected
model remains unavailable. Retrying without changing the choice never substitutes
another model.
Thinking support is reread from the actual conversation after applying a model
change. Before any prompt, the adapter validates the captured thinking intent,
applies it with `set_thinking_level`, and rereads effective state: RPC success
alone is insufficient because Pi may clamp a level. Rejected, removed, or clamped
levels retain the draft and conversation without delivery. Newer edits during
readiness remain future intent. Without an explicit selection the chat still
uses Pi's freshly resolved defaults. Settings are per-chat/in-memory, not global
Pi settings or restored chat preferences. Slash-command wiring remains SPI-041.

Discovery uses the SPI-003/SPI-004 Pi 1.9 RPC contract: `get_state`,
`get_available_models`, and `get_available_thinking_levels`. It runs off the UI
thread in a temporary window-owned `pi --mode rpc --no-session` child, with the
same inherited profile/trust rules as Send, and never submits a prompt or
reserves an active-writer slot. Quit/close reaps these owned discovery children.
Each Send rereads the actual conversation's selections. An earlier preview
cannot overwrite that session or newer model/thinking intent. Model-support
previews coalesce rapid changes to the latest choice, with at most one active
support preview per chat.

If a reported model or thinking level is absent from Pi's offered choices, the
composer explicitly says **unavailable**. No IDE replacement is chosen, Send
retains the draft without submitting it, and the disclosure explains how to
configure Pi and open a new chat or retry Send. Startup/protocol failures also
show unavailable defaults and safe guidance; raw diagnostics and credentials
are never displayed. Pi owns upstream default resolution: RPC reports its
**effective** selections, not the original settings file or an upstream
fallback reason. The IDE does not read settings/auth files to second-guess Pi.

Native acceptance (macOS GUI + Accessibility permission; disposable profiles):

```sh
cargo build --locked --bin simple-pi-ide
python3 tests/native_spi026.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi026-actual
python3 tests/native_spi026.py --evidence-dir /tmp/spi026-scripted
cargo test --locked --test behavior spi026
python3 tests/native_spi027.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi027-actual
python3 tests/native_spi027.py --evidence-dir /tmp/spi027-scripted
python3 tests/native_spi027.py --recover-selection remove-model --evidence-dir /tmp/spi027-recover-removed
python3 tests/native_spi027.py --recover-selection reject-model --evidence-dir /tmp/spi027-recover-rejected
cargo test --locked --test behavior spi027
python3 tests/native_spi028.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi028-actual
python3 tests/native_spi028.py --evidence-dir /tmp/spi028-scripted
cargo test --locked --test behavior spi028
```

The actual-Pi run checks a distinct local model / `high` default before Send,
inspects choices, removes that model, then opens another chat and observes
explicit unavailability with no model request, saved session or settings/auth
changes. The scripted RPC run additionally offers an unrelated model and proves
it never replaces a missing reported selection. GPUI action-path checks cover
unavailable thinking, malformed choice data, draft retention/no delivery,
changed profile values at first Send, and keyboard scrolling. These checks are
not a VoiceOver walkthrough or a remote-provider authentication test.

SPI-027 native acceptance streams chats A and B concurrently, changes A's model
while its first response is held, checks A's original response model and B's
unchanged selection, then sends A again. External provider request records prove
A1/B1 used the original model and A2 the selected model. GPUI checks additionally
cover keyboard browsing of long lists, removed/rejected selections, draft
retention/no delivery, and retry without losing the retained conversation. The
scripted native recovery scenarios leave a removal or rejection active while the
user explicitly selects the still-offered original model; they assert the fresh
picker catalog, no silent substitution, and retained conversation history.
Actual Pi uses disposable profiles and a
loopback SSE endpoint, not personal credentials or a remote provider.

SPI-028 native acceptance streams A1 and B1 at `off`, changes A to `high`
while A1 runs, and verifies immutable response labels and unchanged B. Provider
request inboxes prove A1/B1 stayed `off` and A2 used `high`. While A2 runs,
selecting a non-reasoning model exposes only Pi's offered `off`; retained `high`
is explicitly unavailable. Two Sends deliver nothing and retain the draft;
explicit `off` recovers the same conversation for A3. The actual-Pi run uses
Pi 1.9.0, disposable profiles and loopback SSE, including external request
assertions and unchanged settings/auth/model files. Scripted GPUI checks also
cover removed/rejected levels, a success response with clamped effective state,
keyboard selection, fresh catalogs, and retained history. These are not remote
provider, VoiceOver, or chat-restoration claims.

## Per-chat working folders, streaming, tools, activity and Stop (SPI-015–SPI-025)

In an available project, open **New Chat**, write a draft, and choose **Send**
(Tab from the composer; Space/Enter to activate, Shift-Tab to return).
New Chat prepares its working context before enabling Send and previews Pi's
defaults; the first Send validates Pi configuration, then submits the captured
prompt. The workspace
shows the working state, effective path, and user/assistant messages in order.
On an unsent chat whose context is a healthy isolated allocation, the working
context lines and the “New chat · not sent” marker collapse out of view until
the first message; they stay in the accessibility tree and stay visible in
diagnostic and shared-folder states.

For an eligible **Git project** (a repository root or nested folder, including
inside a linked worktree), New Chat resolves its checked-out `HEAD` to a commit
and creates a separate, detached Git worktree from that exact commit. A nested
project keeps its canonical repository-relative directory: selecting
`repo/packages/my-app` starts Pi at `<chat-worktree>/packages/my-app`, not at
the checkout root. Each chat displays **Isolated** and its own effective
working path. Staged/unstaged changes and staged-only, untracked, or ignored
files are **not copied**. A later Send reuses the same
worktree and Pi conversation, even if the original repository's HEAD changes.
This is independent working-copy isolation, not a filesystem security sandbox;
Git history/configuration remain shared. Automatic checkout hooks, fsmonitor,
and recursive submodule checkout are disabled during worktree creation.

Worktrees live under app-local `worktrees/chat-<unique>/worktree`; their atomic
`context.json` records persist the project path, effective path, Isolated state,
and creation commit. Quit and Remove Project **never delete these directories
or chat edits**. No automatic cleanup is performed: preserve any edits before
manually removing a retained worktree with Git. Chat/transcript/session restore
is not implemented by this card; relaunch still selects nothing, and New Chat
allocates a fresh context rather than reusing an old chat's directory.

Missing Git on the app's `PATH`, ordinary non-Git folders, and **unborn Git
repositories** (a symbolic HEAD whose branch has no first commit) use
**Shared · isolation unavailable**, explain why isolation is unavailable, and
run directly in the canonical selected folder. This choice stays attached to
the chat; open a new chat after installing Git or creating a first commit if
you want isolation. Git lookup uses the window's child environment. Relative
and empty `PATH` entries are anchored to the canonical selected project for
all Git setup commands, including commands run at an enclosing repository
root. An unset `PATH` retains native OS default lookup; it is not assumed to
mean Git is missing. Only a failed launch with confirmed absent candidates
on an explicit `PATH` selects the missing-Git Shared case; uncertain lookup
or installed-but-unlaunchable tools block instead.

Unexpected setup failures **block Send**, keep **Effective working path: Not
ready**, and retain the editable draft. The original local Git diagnostic is
shown in a scrollable status area, not app logs; output is bounded to 64 KiB
per pipe with an explicit truncation marker. Fix the cause and choose **Retry
working context** to prepare the same chat again without sending/clearing its
draft. Then choose Send explicitly. An installed but unlaunchable Git, corrupt
HEAD, failed worktree creation, or failed context-state write is never silently
Shared. Likewise, if a nested directory is absent from the creation commit
(for example, an untracked/dirty-only folder), is a file, or traverses a symlink
in the new checkout, setup fails before Pi launches. It never falls back to
the repository root, source folder, or app cwd. Git work runs off the UI
thread, bounded to 60 seconds per command. Partial worktrees are preserved on
failure; retry allocates a fresh context rather than erasing a partial checkout.

The app discovers `pi` on its inherited `PATH` and starts
`pi --mode rpc` in the chat's effective working directory, never in
the app's cwd. Relative/missing saved paths cannot send. A retained conversation
also rejects a moved/replaced folder rather than continuing at a stale cwd.
Pi retains control of inherited settings, providers, and project trust; the IDE
never adds approval flags, reads credentials, or starts its own sign-in flow.
Readiness checks configured availability, not remote credential validity.
Missing/unlaunchable Pi, unavailable provider/model, startup/protocol failure,
and timeout show distinct guidance and leave the draft editable for retry.

Each chat keeps one live Pi process until quit; Pi saves sent conversations in
its normal session store. Read-only previews still use `--no-session`. On submission the
captured draft is cleared; newer edits made during readiness or a run remain
editable and are never queued or sent automatically. A rejected prompt is
retained, with acceptance status shown; provider errors use safe guidance rather
than raw diagnostics. A lost connection requires New Chat (the transcript is
still inspectable). Readiness is bounded to 15 seconds and a response to five
minutes. Quit/close uses the active-run guard below (SPI-025). Only window-owned Pi
children are reaped after confirmation; unrelated processes are never targeted.

Before starting another run in the **same canonical effective folder**, Send
shows an inline **Continue / Cancel** warning. Cancel starts no Pi child and
sends nothing; the draft stays editable. Continue sends the original captured
message, preserving any newer draft edits. The warning stays with its chat when
you navigate away. While it is open, Send is disabled; retry after Cancel checks
again. Different worktree directories do not conflict, even in the same repo.
The folder is atomically reserved **before readiness/child startup** through
settlement or failure cleanup, so simultaneous Sends cannot both pass an empty
check. Continuing one run does not release another's reservation. Idle retained
Pi conversations are not active runs. Reservations are runtime-only and removed
on failure, settlement, or window-owned process shutdown; no filesystem marker
can become stale after termination.

This guard tracks this IDE window's runs, not other app instances or external
CLI writers. Both first launches and later turns require the same effective-cwd
reservation at the production RPC boundary. Resume/fork/clone launch actions
are not implemented yet; they must reuse the guarded Send path with the
session's effective directory (including a shared source worktree), not bypass
it or infer isolation from a chat flag. This card does not add those features.

Assistant text appears incrementally in the active turn without replacing
previous turns. Pi 1.9 RPC `text_delta` updates append to their indexed text
block; cumulative `text_end` content and authoritative `message_end` reconcile
the same displayed message, never append a second accumulated copy. Cumulative
SDK-style message snapshots are also reconciled without adding their delta
twice. Thinking, unvalidated tool-call deltas, and raw provider diagnostics are not rendered.
Updates remain attached to their owning chat and turn even when another draft
is selected. Foreground notifications coalesce bounded snapshots rather than
queueing every token. Safety bounds apply to text and tools together (see below).

Send becomes available after `agent_settled`, not merely `agent_end`; success
shows **Pi response complete.** Provider failure, malformed output, or process
exit retains already received text and shows safe failure guidance. Session
association is persisted as described above; Resume lists sessions, while
session opening/history restore remain later work.
The displayed live transcript is runtime-only; Pi history, unsent-chat drafts,
project lists, working-context metadata, and session associations are persisted.

Sidebar chats show **Checking Pi…** during readiness and **Running…** until
settlement or failure, including when another chat or project is selected.
Activity, the retained Pi conversation, and incoming output belong to the
original project/chat and turn, not the selected view. Switching via project
headers or chat rows never cancels a run or redirects its events. Returning to
a chat after background completion shows its full accumulated transcript and
completion/error state; its activity indicator clears independently of other
runs. Session restore is not implemented.

Tool execution entries (SPI-021) follow Pi's `tool_execution_start/update/end`
lifecycle, correlated by `toolCallId`, in call-start order among assistant text.
Each shows **Running**, **Completed**, or **Error** independently of the overall
turn. Disconnected/invalid unfinished calls show **Incomplete (no final tool
result)**, not a forever-running or falsely completed action. Pi may recover
from a tool error and still complete its turn normally. Tool history renders
inside compact incoming bubbles; while a chat is busy and the turn has not
started writing, the transcript tail also shows a WhatsApp-style incoming
bubble pulsing the vendored message-processing icon with the accessible label
**Pi is working**. It disappears as soon as the assistant starts writing this
turn — tool-only work keeps showing it — and settlement always clears it;
reduced motion renders the pulse static.

Details start **collapsed** inside the compact bubble. Click the **Show
details** / **Hide details** disclosure (its accessible name keeps the tool
identity) or focus it with Tab and press Enter/Space to inspect complete
Pi-reported arguments, each distinct
exposed `partialResult.content` progress update, and final `result.content`
(including tool error text). Expanded regions scroll with the pointer or, when
focused, arrows, Page Up/Down, Home/End. No UI string truncation is applied;
status remains outside the scroll region. Pi's own upstream tool truncation
notices/file paths remain intact, but the IDE does not automatically read those
files. Image content is inspectable as its full JSON MIME/data representation,
not an image preview. No synthetic image descriptions or progress summaries are
created. Opaque `details`/`structuredContent` and provider diagnostics are not
generic display content. Pi 1.9 has no dedicated progress-summary field.

Pi emits execution-start arguments **before** its tool-specific validation;
these are complete reported arguments, not a claim that execution succeeded.
Pi validation/rejection errors arrive through the tool error result. Tool
content can itself be sensitive: the IDE does not copy it into app logs or
association metadata, but Pi's normal saved history can contain it. The app
never reads credentials to fill these entries. RPC safety limits are explicit: 4 MiB per record,
8 MiB per turn (including retained progress), and 4096 entries/updates/blocks.
Exceeding a limit closes the connection with visible guidance and retains
previously admitted content without silently truncating it. IDE whole-session
restoration and a command chooser remain later work; Stop is described below.

### Behavior checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo test --locked --workspace
cargo test --locked --test behavior
cargo test --locked --test behavior spi016 -- --nocapture
cargo test --locked --test behavior spi017 -- --nocapture
cargo test --locked --test behavior spi018 -- --nocapture
cargo test --locked spi019 -- --nocapture
cargo test --locked --test behavior spi020 -- --nocapture
cargo test --locked --test behavior spi021 -- --nocapture
cargo test --locked --test behavior spi022 -- --nocapture
cargo test --locked --lib spi023 -- --nocapture
# Installed Pi, disposable HOME/config, no inherited keys, no remote model:
cargo test --locked --test behavior spi015_actual_pi_reads_fixture_only_in_selected_directory -- --ignored --nocapture
cargo test --locked --test behavior spi016_actual_pi_reads_and_changes_only_its_chat_worktree -- --ignored --nocapture
cargo test --locked --test behavior spi017_actual_pi_uses_nested_cwd_and_dirty_only_folder_never_launches -- --ignored --nocapture
cargo test --locked --test behavior spi018_actual_pi_shared_cases_and_worktree_failure_never_launches -- --ignored --nocapture
cargo test --locked --test behavior spi014_actual_pi_without_credentials_respects_trust_and_retains_draft -- --ignored --nocapture
# Actual macOS UI + Send click; requires GUI and terminal Accessibility permission:
cargo build --locked --bin simple-pi-ide
python3 tests/native_spi015.py
python3 tests/native_spi015.py --actual-pi /opt/homebrew/bin/pi
python3 tests/native_spi016.py --actual-pi /opt/homebrew/bin/pi
python3 tests/native_spi019.py
python3 tests/native_spi019.py --actual-pi /opt/homebrew/bin/pi
python3 tests/native_spi020.py
python3 tests/native_spi020.py --actual-pi /opt/homebrew/bin/pi
python3 tests/native_spi021.py
python3 tests/native_spi021.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi021-actual
python3 tests/native_spi022.py --evidence-dir /tmp/spi022-scripted
python3 tests/native_spi022.py --fail-b
python3 tests/native_spi022.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi022-actual
python3 tests/native_spi023.py --evidence-dir /tmp/spi023-native
# Existing pending-readiness native close regression:
python3 tests/native_spi014.py
python3 tests/native_spi014.py --actual-pi /opt/homebrew/bin/pi
```

The default suite drives production GPUI folder/composer/Send actions and the
real subprocess adapter using disposable executable fixtures. It asserts the
selected cwd, ordered turns and retained conversation, rejection/provider/exit
handling, draft retries, relative/missing/replaced folder guards, and existing
composer behavior. The opt-in real Pi test uses a **controlled loopback model
endpoint**, not a Pi fake: it asks Pi's built-in `read` tool to read a unique
harmless file that exists only in the selected folder, and derives its response
only from the tool result Pi returns. This verifies actual Pi/RPC/tool/cwd
integration, **not remote model quality or provider authentication**.

The native SPI-015 checks additionally exercise the real macOS window and Send
click, pause the response at a controlled barrier, edit a new draft while Pi is
running, click disabled Send, then verify the draft survives completion. Native
close must reap the retained Pi child while an unrelated sentinel stays alive.
All app/project/Pi state is disposable; personal auth/config is not used.
The SPI-014 opt-in checks separately verify untrusted extensions are skipped,
explicit saved Pi trust is respected, and pending readiness children are reaped.
VoiceOver usability remains separate from AX tree/action assertions.

The SPI-016 scenarios drive production New Chat/composer/Send actions with a
dirty disposable Git repository and two actual worktrees. They assert committed
content, absence of every dirty-only category, A-only edits, unchanged B/original
(including the source index bytes), stable cwd on subsequent Sends, and durable
metadata/edit preservation across close/removal/relaunch. They also move the
original HEAD after chat creation, verify linked-root support and checkout-hook
suppression, and verify failures cannot fall back to Shared. Scripted Pi checks
replace only the executable boundary. The opt-in SPI-016 check and native script
use **actual Pi's bash tool** with a controlled loopback model endpoint; only Pi
executes the inspection/writes, and the endpoint reports only Pi's tool result.
This verifies actual Pi/RPC/tool/cwd behavior, not remote model/auth quality.

SPI-017 drives the same production picker/New Chat/composer/Send actions with a
tracked nested folder (including spaces and a linked-checkout variant). The
relative file has different source/root/committed contents, so the returned
cwd and file bytes establish the nested worktree context. A second Send reuses
that cwd and its chat edits; persisted metadata keeps the selected nested
project association. Dirty-only, file, and leaf/ancestor symlink variants block
setup, preserve the draft/source/index, and leave no Pi process-start receipt.
The opt-in actual-Pi check verifies the positive relative read through Pi's bash
tool, then repeats the dirty-only rejection with the same actual-Pi launcher.
Its disposable launcher records cwd/PID before execing Pi unchanged; the
positive child is reaped on close, and the negative case never starts one.
These are GPUI-backend action-path checks on macOS, not a native-window or
VoiceOver walkthrough. No later-card behavior is implemented.

SPI-018 drives production New Chat/composer/Send with a missing-Git child PATH,
a plain folder, and an unborn repo; each shows its Shared explanation and its
actual response confirms cwd and a relative fixture read. A real Git
`worktree add` failure (a disposable `.git/worktrees` file obstruction) shows
its original fatal diagnostic, leaves no Pi process-start receipt or sent
message, and retains the draft. Removing the obstruction and clicking Retry
working context prepares isolation; only a subsequent Send submits that same
draft. Additional failures cover an unlaunchable/non-executable Git, a corrupt
HEAD, and a Git shim emitting oversized worktree-error stderr (bounded without
blocking or hiding the composer). The opt-in actual-Pi test repeats all three
Shared cases through Pi's real bash tool/loopback model, then confirms the real
Git failure never launches actual Pi. Relative/empty Git PATH regressions send
in isolation (including nested projects whose Git cwd changes to the root);
unset PATH still uses native Git lookup. The actual-Pi check also sends with
project-relative Git PATH in an isolated worktree and blocks the real Git
failure under that same PATH. Its child PATH/HOME/config are disposable,
no credential variables are inherited, and fixture Pi children are reaped on
close. These are macOS GPUI-backend action-path checks, not a native-window or
VoiceOver walkthrough; no concurrency warning or later-card behavior is added.

SPI-019's native script drives the real macOS Send/Continue/Cancel controls
with a barrier-controlled executable or **actual Pi 1.9.0 + a loopback model**.
It holds A active in a symlink-selected Shared folder, checks that B's warning
and Cancel produce no second process-start receipt or file effect, retries with
Continue and holds both runs concurrently, then confirms two separate Git
worktrees run concurrently without warning. Replies and relative writes come
from the subprocess / actual Pi's bash tool, not from the model endpoint. A
later turn verifies settled claims are released and idle children don't warn;
close verifies owned children are reaped while an unrelated sentinel survives.
Auth/trust configuration remains unchanged; sent sessions now persist (SPI-029). Supplemental Cargo checks
exercise eight simultaneous canonical/alias claims, independent Continue lease
cleanup, invalid paths/shutdown, and the production GPUI Send path after missing
Pi, prompt rejection, provider error, and process exit. The native script still
fails on a nonzero native close exit, separately from its acceptance report.

SPI-020's native script clicks production Send and holds each of three chunks
until the preceding partial text is visible through native macOS accessibility.
It holds completion separately, checks that the combined response appears once,
then fails a second response after two chunks and checks both retained partial
text and visible failure. It also selects another unsent chat during a stream:
that chat's draft stays unchanged, while the originating chat receives its own
updates. Both the scripted RPC executable and **installed Pi 1.9.0 + a loopback
streaming model** passed these acceptance assertions. The actual-Pi model emits
three SSE text chunks, then a second response with two chunks and a deliberate
SSE parsing error; this verifies real Pi wire events, not remote model quality.
Disposable settings/auth/trust remain unchanged; sent sessions now persist (SPI-029). Supplemental
Cargo Send-path checks cover wire deltas, cumulative snapshots, multiple text
blocks separated by hidden thinking, provider failure, child exit, and malformed
output. No tool actions, persistence, or new run-switching controls are added.

SPI-021's native script drives production Send, verifies a tool's running
arguments and exposed progress before releasing completion, then expands the
completed long-output and error entries. Exact full args/output are checked via
native accessibility, Enter/Space disclosure keys are exercised, and output
geometry after keyboard End proves the final line is visually reachable (Home
returns to the arguments). Both the scripted executable and **installed Pi
1.9.0 + a loopback model** passed. The loopback model requests two harmless
built-in bash calls; Pi, not the model fixture, executes the commands and returns the
13,608-byte output and deliberate exit-7 error. The same installed Pi CLI's
`--mode json --print --no-session` trace matches both calls' exact IDs, names,
arguments, full output and `isError` values. This is a CLI JSON-event comparison,
not an interactive TUI or VoiceOver walkthrough. The current GPUI/accesskit
macOS adapter does not export `AXExpanded`; changing Expand/Collapse labels
convey state instead (the internal accessibility tree retains `aria_expanded`).
Disposable config stays unchanged; owned children were reaped and an unrelated
sentinel survived.
Native exit-0 runs passed all checks. A later actual-Pi run passed tool/CLI
acceptance but failed normal close with the known `nextResponder` AppKit abort
below (exit -6). This was freshly reproduced on unchanged main `053a2c4`
using `native_spi020.py` (two normal passes, then the identical abort). It is
not fixed by SPI-021, and the script still fails on abnormal close. Optional
`--evidence-dir` saves the harmless native/CLI traces and comparison report
outside the source tree. Backend action-path
checks also cover interleaved/nested call IDs, image JSON/empty results,
malformed events, mismatched identity, child exit, missing terminal results,
and transcript limits. No personal credentials or remote model calls are used.

SPI-022's native script starts A and B in different disposable projects through
production **New Chat / Send**, independently gates their streamed chunks, and
repeatedly switches via both chat rows and project headers. Native accessibility
asserts the scoped activity labels next to the correct chats (including readiness
while another project is selected), no activity/output on a third unsent chat,
and no cross-chat text or completion state. A finishes while B is selected;
returning to A shows its entire response once while B still runs. B then settles
or, with `--fail-b`, fails in the background without changing A's outcome. The
scripted executable and **installed Pi 1.9.0 + a concurrent loopback SSE model**
passed both the success and background-failure scenarios (scripted child exit,
actual Pi SSE parsing failure). The backend behavior test covers
completed/failed transcripts and navigation with
pre-released gates, not concurrent timing. Optional `--evidence-dir` saves native
accessibility observations and app logs outside the source tree. Config/auth/
trust stay unchanged; sent sessions now persist (SPI-029). Both owned Pi children are reaped on native
close (exit 0), and an unrelated sentinel survives. No remote model/auth-quality
or VoiceOver claim is made; the known native close limitation below is not fixed.

SPI-023 keeps the composer editable while this chat is checking/running/stopping,
but Send is unavailable with a visible status explanation and the same reason
in its accessible description. Enter, Command-Enter, and Control-Enter in a busy
composer leave its exact draft unchanged; Shift-Enter remains an editing key.
Idle Enter retains its existing newline behavior (no new Send shortcut).
Drafts remain keyed to their chat; unsent-chat drafts now survive app restarts
(see above), while drafts in already-sent chats remain runtime-only. Settlement
never auto-sends them. A later explicit Send uses the exact text,
including whitespace.

The SPI-023 native script drives the production composer/Send and same-project
A/B chat rows against a **scripted Pi executable**. It holds a streaming turn
and its post-`agent_end`/pre-settlement interval, attempts disabled Send and
Enter/shortcuts, switches A/B repeatedly, finishes A while B is selected, then
manually sends A's unchanged draft. Native accessibility trees and the external
fixture's delivered-message inbox verify that only the initial prompt and the
later explicit draft arrive: no steering or queued messages. The owned child is
reaped on normal native close and an unrelated sentinel survives. Optional
`--evidence-dir` saves the trees, inbox, and app log outside the source tree.
The focused GPUI test additionally checks Unicode/whitespace, the control's
accessible reason, and **controlled internal Running/Stopping → Idle lifecycle
states** through the same composer/navigation/Send paths. This is not a native
confirmed-Stop test; SPI-024's native scenario below covers cancellation.
No actual-Pi, remote-provider, or VoiceOver claim is made for SPI-023.

### Stop the selected chat (SPI-024)

Choose **Stop** or press **Esc** in the running chat. Other chats keep running.
The selected chat stays **Stopping** and draft Send stays unavailable until Pi
accepts its abort and emits a new aborted settlement, in either order. Settlement
alone never unlocks Send while the matching acknowledgement is pending. Partial
output and existing file writes are retained, never rolled back. A rejected abort
or 60-second confirmation timeout keeps the run visible and offers **Stop / Esc** retry;
a late confirmation can still settle it. A disconnected Pi is not a confirmed
stop and requires New Chat. Esc in an idle chat does nothing. Stop does not
cancel readiness checks; app quit safeguards are described below (SPI-025).

After `cargo build --locked --bin simple-pi-ide`, run:

```sh
python3 tests/native_spi024.py --evidence-dir /tmp/spi024-native
# Also run with --scenario ack-first, delayed-ack, ack-timeout,
# rejected, silent, timeout, or dead.
```

This scripted-Pi scenario drives native production New Chat / Send / Stop / Esc
in concurrent A/B chats. The default models Pi 1.9's settlement-before-ack order;
`ack-first` covers the opposite order. Independent gates force delayed settlement
or acknowledgement, rejection and retry, silence, confirmation timeout (three
wall-clock 60-second scenarios), and child exit. Assertions check B's continued
streaming, A's retained partial output and real sentinel file, unchanged exact
drafts/inboxes while Send/Enter are blocked, and explicit draft delivery only
after confirmation. Both timeout orderings retry before late confirmation,
covering queued idle aborts without spurious settlement of the next turn.
Earlier runs hit the known AppKit close limitation below after passing card
assertions; the scripts still require successful cleanup. GPUI coverage
additionally rejects unsolicited/stale abort events as confirmed stops. No
actual-Pi/provider, credential, or VoiceOver claim is made for SPI-024.

### Quit with active runs (SPI-025)

**Cmd+Q**, **Quit Simple Pi IDE** in the app menu, **Cmd+W**, the window close
button, and native macOS termination requests share one quit guard. With active
runs, the modal offers **Stay Open** (Esc also dismisses it without requesting
cancellation) or **Stop Runs and Quit**. It covers every chat/project, including
an in-flight readiness/launch, and prevents new UI work while quit is pending.
Pending readiness finishes its bounded check before any newly started run is
stopped; it is not force-killed as a substitute for run confirmation.

Stop Runs and Quit requests each run's existing SPI-024 cancellation and waits
for **all** settlements and matching successful abort acknowledgements. Pending
chats remain listed. Failure keeps the window open, names affected chats with
project/path context, and offers the same action to retry. A failure remains
latched even if a late confirmation arrives; only an explicit retry can quit.
Stay Open during stopping does not undo stops already requested. Partial output,
file writes, and worktrees are retained. With no active run/readiness check,
quit is prompt-free and reaps idle retained conversations normally.

GPUI 0.3's will-quit callback cannot veto termination. A small macOS-only AppKit
`applicationShouldTerminate:` bridge cancels premature native termination and
routes it to the same guard; GPUI's existing cleanup runs only after approval.
This adds no `/quit` chat command (SPI-049) or worktree cleanup. Explicit session
restore is available through the SPI-031 Resume handoff above.
Force Quit, signals, crashes, and OS-forced shutdown cannot promise confirmation.

```sh
cargo build --locked --bin simple-pi-ide
for entry in cmd-q menu close terminate; do
  python3 tests/native_spi025.py --entry "$entry" --evidence-dir "/tmp/spi025-$entry"
  python3 tests/native_spi025.py --entry "$entry" --idle
done
python3 tests/native_spi025.py --entry terminate --both-fail
python3 tests/native_spi025.py --readiness
python3 tests/native_spi014.py  # stalled readiness failure stays open, then retry exits
```

These are **real macOS production UI / AppKit actions with scripted Pi**, not
actual Pi/provider verification. Disposable A/B processes expose independent
settlement/acknowledgement gates. Assertions prove both runs continue after
Stay Open, rejected stops identify their chats, retry cannot exit while another
chat or acknowledgement is pending, and final exit reaps all IDE-owned children
while an unrelated process survives. Exact delivered prompts/cwds and real file
writes remain intact. Extra cases cover both chats failing, quit during startup,
and prompt-free idle exit. Native observations/app logs can be saved outside
the repository. The shared native close driver now physically clicks the native
close button: AXPress can lose its synchronous reply when the target exits;
exit-code and child-reaping assertions are unchanged. This does not claim to
fix the separate intermittent AppKit close abort below or establish VoiceOver
usability. Existing SPI-022/SPI-024 native scenarios also remain applicable.

SPI-020 native runs reproduced the intermittent AppKit abort below after
passing streaming acceptance and reaping the owned child while the unrelated
sentinel survived. Those runs failed the separate normal-close assertion;
subsequent scripted and actual-Pi runs passed the complete checks with exit 0.
The identical close abort was freshly reproduced with unchanged `main`
(`8ff9ced`) using the SPI-015 native script in an exported disposable base
checkout. It is not a streaming regression, and passing later runs do not
establish that this existing native close limitation is fixed.

**Known native baseline limitation on macOS 27.2.1 / GPUI 0.3:** repeated native
close checks can abort in AppKit with `NSRangeException` in
`_NSTouchBarFinderObservation` while removing `nextResponder` observation.
This was also reproduced with the unchanged SPI-014 base `7eed599`; it is not
fixed here. The native script reports Send acceptance and child cleanup
separately, and still fails if the app does not exit normally. Cargo/GPUI-backend
checks do not establish that this intermittent native close issue is resolved.
SPI-016's native actual-Pi isolation acceptance also passed, followed by this
same close abort (exit -6); both Pi children were reaped, the unrelated sentinel
survived, and worktrees were preserved. The unchanged SPI-015 base `08eacac`
reproduced the same exception in a disposable exported checkout (two normal
close passes followed by one abort). The native script deliberately still
fails on a nonzero exit; this card does not fix that AppKit/GPUI limitation.

## Release behavior gate (SPI-051)

[The pinned real-Pi release report](../tests/native_release_spi051.md) records the
macOS/Pi environment, scenario results, reproduction steps and published evidence.
The report is **not a release approval**: failing checks and inherited accessibility
blockers remain explicit. Run `python3 -B tests/native_release_spi051.py --help`
for the sequential disposable-fixture runner; it never installs Pi or waives gaps.

## Fast verification gate (SPI-052)

`scripts/fast-checks.sh` is the single documented fast verification entry point.
It runs every required automated check, aggregates **all** failures (it does not
stop at the first), and exits non-zero if any check fails. The macOS release
workflow runs this gate as a `validate` job before the `release` job, so a public
snapshot cannot be published unless the fast checks for that exact checked-out
SHA pass.

Exact local commands (run from the repository root):

```sh
bash scripts/fast-checks.sh
```

The gate runs, in order:

| Check | Command |
| --- | --- |
| Locked library tests | `cargo test --locked --lib` |
| Behavior suite (non-ignored) | `cargo test --locked --test behavior` |
| Dev-probes tests (independent configuration) | `cargo test --locked --features dev-probes --lib --test behavior` |
| Python packaging tests | `python3 -m unittest discover -s tests -p test_macos_package.py -v` |
| Release-runner regression | `python3 -m unittest discover -s tests -p test_release_spi051.py -v` |
| Clippy (all targets) | `cargo clippy --locked --all-targets` |
| Clippy (dev-probes targets) | `cargo clippy --locked --all-targets --features dev-probes` |

The default and `dev-probes` configurations run as separate cargo invocations
(SPI-064), so feature unification cannot hide a missing default dependency or
a probe visibility problem.

**Configured Rust selection.** The gate uses the repository's default `cargo` on
`PATH` (the same `cargo test --locked` baseline the card specifies). In CI both
the `validate` and `release` jobs install the `stable` toolchain via `rustup`
first, so the gate and the release build use the same stable Rust. Locally the
gate uses whatever stable/default toolchain `rustup` resolves; no toolchain file
is committed, so no pinned version is enforced beyond `--locked` dependency
resolution.

**Formatting is intentionally excluded.** `cargo fmt --all -- --check` reports
pre-existing diffs at the SPI-052 baseline (89 measured diffs); bringing it to
clean is out of scope for this gate and must not be silently introduced as
warning-as-error cleanup. Clippy is included because its baseline is clean
(0 errors).

**Scripted checks vs. real-Pi/native evidence.** A green fast gate proves only
the scripted, disposable-state checks above. It does **not** establish native
AppKit behavior, an actual installed Pi, clipboard behavior, VoiceOver, or
packaged-runtime success. The 10 ignored behavior checks require a real locally
installed Pi and are never run by the gate; they remain explicit gaps. Since
SPI-064 the five ignored checks that depend on the probe modules
(`spi014`–`spi018` actual-Pi) additionally compile only with the explicit
`dev-probes` feature (see below); the default gate still compiles the other
five ignored checks, and the real-Pi evidence runner requests
`--features dev-probes` explicitly so the gated checks are never silently
skipped. Real-Pi
and native/VoiceOver evidence is recorded separately (see the SPI-051 release
report above) and is never substituted by a scripted CI pass.

## SPI-056: authoritative chat activity contract

`Chat.chat_runtime` (in `src/app/chat_runtime.rs`) is the single authoritative
source of a chat's activity. Every consumer reads and transitions activity
through this contract; no parallel booleans (`checking_pi`, `deleting`,
`closing_for_project_delete`, `connection_lost`) or enums (`RunState`) remain.

```
                 ┌────────────────────────────────────────────────┐
                 │              Chat.chat_runtime                │
                 │                                                │
  Send press ───▶│ begin_preparing ──▶ Preparing                  │
                 │   │ settle_preparing      │ begin_run          │
                 │   │                       ▼                    │
                 │   │                    Running ◀── request_stop│
                 │   │                       │        │          │
                 │   │                       ▼        ▼          │
                 │   │                    (settle_run) Stopping  │
                 │   │                       │                   │
                 │   ▼                       ▼                   │
                 │  Idle ◀──────────────── Idle/Stopping         │
                 │   │                                           │
                 │   │ begin / settle (token-checked)            │
                 │   ▼                                           │
                 │  Operation(kind) ── settle ──▶ Idle | Closed  │
                 │                                                │
                 │  begin_deleting / end_deleting   (Idle|Closed) │
                 │  begin_project_closing / end_project_closing   │
                 │                                  (Idle|Closed) │
                 │  mark_closed (writer reaped) ──▶ Closed       │
                 └────────────────────────────────────────────────┘
```

**Invariants**

1. **One source of truth.** `Chat::is_busy()` delegates to
   `chat_runtime.activity().is_active()`; send/stop guidance, the sidebar
   activity label, quit gating, and deletion gating all derive from the same
   `Activity` view. `Idle` and `Closed` are not busy.
2. **Token/generation-checked transitions.** Session operations settle with an
   `OperationToken` (chat id + generation + kind); runs settle with a run
   `generation`. A stale or foreign settlement is rejected and cannot disturb
   a newer attempt (stale streaming completion, delayed completion after chat
   switch, rejected stale tokens).
3. **Snapshots are immutable per attempt.** Prompt/model/thinking/cwd captured
   at Send press are held by the attempt, not by mutable chat fields; a later
   selection change cannot alter an in-flight run.
4. **Deletion never interrupts live activity.** `begin_deleting` /
   `begin_project_closing` are accepted from `Idle` or `Closed` only; a live
   run or session operation must settle first. `Closed` (writer already reaped)
   may still be trashed or cascaded.
5. **Bounded mailbox / per-chat updates.** The runtime keeps the bounded
   latest-snapshot mailbox and per-chat/turn-serial update checks; runtime
   settlement applies to the chat identified by the token, never to whichever
   chat is currently selected.
6. **Recovery-notice fields are not activity sources.** `delete_failed` and
   `rename_unconfirmed` record that recovery is required; they never duplicate
   activity. A reaped connection is represented solely by `Activity::Closed`.
7. **UI editing/navigation state stays separate.** Drafts, focus, selection,
   and dialogs are owned by the view and are never written by the runtime.

## SPI-057: child ownership and asynchronous shutdown

`src/pi/children.rs` owns the window's child registry and reaper. Compared with
one cleanup thread per child (unbounded during rapid discovery), one worker per
window polls all cleanup handles together. Unlike simply removing a child and
unlocking before waiting, its registry entry survives ownership transfer:

| State | Registry / authority | Completion |
| --- | --- | --- |
| Registered | Entry holds the `Child` | Pending |
| Cleanup queued | Entry holds `Child`, cleanup requested | Pending |
| Cleanup in progress | Entry stays present; single reaper holds `Child` | Pending |
| Fully reaped | `Child::try_wait` returned `Some(ExitStatus)`; entry removed | Exit status retained by completion handle |

Child/run keys are window-local monotonic IDs, **not PIDs**. No process-name,
process-group or descendant killing is used. Already-exited children are reaped
without signalling. Dropping session pipes requests EOF, and dropping its guard
only queues cleanup. The worker allows one second of EOF grace, then calls
`Child::kill` and polls until the owned handle has actually been waited for.
Shutdown may skip grace; a successful kill alone never publishes completion.
The worker exits when drained, and retains the registry independently of the
root view while cleanup remains. There is at most one active reaper per window,
not one worker per stream token or cleanup request.

### Synchronization and reservations

- `PiChecks::is_closed` is an atomic load; foreground status does not take the
  registry mutex. Runtime/chat activity remains the SPI-056 UI-owned contract.
- The registry lock serializes spawn/registration, closure, cleanup requests,
  ownership transfer and completion publication. No registry lock spans child
  polling, kill, sleep, RPC, or a completion wait. Spawn itself stays inside the
  registration transaction: shutdown either includes the child or rejects it.
- Lock order is **registry → completion status** when publishing a reap.
  Completion waiters hold only the completion lock (released by the condition
  variable), never acquire the registry while holding it, and perform no UI
  callbacks. Registry-barrier waits also release their mutex while waiting.
- Run tokens released during uncertain writer cleanup retain their canonical
  effective-cwd claims until reap. The cleaning writer itself also reserves its
  canonical cwd (including aliases). Read-only preview/catalog children never
  create writer reservations. Explicit Continue retains the existing permission
  to override a cwd warning; no new implicit concurrency is introduced.
- Background readiness failures, unusable turns and uncertain mutations use
  `PiSession::close` to settle only after reaping. Successful first-connection
  preparation that cannot dispatch (unavailable model/thinking or working
  folder) also stays Preparing until the discarded connection is closed in
  background and its run token is released. Send stays gated during cleanup;
  an immediate retry must not conflict with its own previous writer. Existing
  idle conversations are retained where appropriate rather than discarded.
  Resume uses the same completion rule: every post-open rejection explicitly
  closes/reaps in its background worker. The application handoff slot remains
  owned through disposal of cancelled, stale or duplicate successful results,
  including loss of the original window. Reopening a chooser or navigating
  the sidebar cannot open another same-history writer before that barrier.
  No wait is performed inside a GPUI update and no real cwd claim is removed.
  Single-session, unsent-draft
  and project deletion wait for cleanup even when a failed session's slot is
  already empty. That conservative deletion barrier may wait for unrelated
  cleanup, but does not close unrelated live chats or block their UI/streaming.

### Quit, teardown and failures

After existing Stop/operation confirmation, Quit and native window-close begin
closure on the foreground, await `shutdown` on GPUI's background executor, and
only then allow AppKit termination. The UI shows an irreversible closing phase;
Stay Open remains available **before** committing this phase, not after. The
awaiting task retains its barrier even if the root entity disappears.
`on_app_quit` repeats the barrier in background cleanup and flushes drafts;
RootView Drop/window-closed fallback only queues shutdown. GPUI 0.3's will-quit
hook has a 200 ms timeout, so it is not the normal child-termination gate.
Abrupt OS/process termination cannot be made graceful by Drop.

Spawn failure creates no child record. Pipe/setup failures retain an owning
guard. Failed kill or wait retains the actual `Child`, registry entry and cwd
claim; the worker retries and shutdown/deletion remains pending rather than
claiming success or forgetting a possible writer. A wait error does not permit
signalling a possibly recycled PID; kill is attempted only after `try_wait`
confirms the owned child is still running. A worker-start failure keeps
pending ownership, reports a sanitized diagnostic, and subsequent cleanup or
shutdown requests retry starting the worker. Persistent OS failure deliberately
prevents completion; it is not converted into a successful close. Multiple
cleanup/shutdown callers share the same reaped result, never double-waiting.

### Verification and limits

- `cargo test --locked --lib spi057`: disposable Python children coordinate
  startup/EOF/release; covers nonblocking status/drop, unrelated production RPC
  streaming, normal EOF, forced kill, already-exited child, cwd aliases,
  concurrent cleanup/shutdown, 24 spawn/shutdown races, and spawn failure.
  `try_wait` exit evidence, not process searches, establishes reaping.
- `cargo test --locked --test behavior spi057_first_connection_retry`:
  a socket handshake holds the discarded first writer at EOF for unavailable
  provider, thinking and working-folder cases. The UI remains Checking with
  Send gated (including an attempted retry); a child acknowledgement proves
  it remained alive through those assertions. Releasing exit then allows the
  retained draft to send without a false self-concurrency warning.
- `cargo test --locked --test behavior spi057_resume_retry`: chooser and
  sidebar readiness, missing/mismatched identity, history canonicalization,
  saved model/thinking, history, working-folder, binding and cancellation
  failures hold an external writer at EOF. Retry remains unavailable until
  release/reap, then opens the unchanged history. A child socket acknowledgement
  proves it stayed alive during the gate assertions, without PID polling.
- `cargo test --locked --lib spi057_stale_resume`: an already-successful
  result at the application completion seam is cancelled, superseded or made
  duplicate before import; an existing history is retained. Its real child is
  held at EOF; the handoff slot stays occupied through disposal and becomes available after reap. This explicitly covers the race
  after the background worker's last cancellation check.
- The initial slow-EOF regression measured a **953.6 ms** foreground status
  block on the old implementation. The fixed regression bounds that status
  access below 200 ms while exit is held. This is controlled-subprocess
  evidence, **not** a measurement of native UI stall duration.
- `bash scripts/fast-checks.sh`: complete library/behavior/packaging/release-runner
  suites and repository-policy Clippy. Focused Stop/Quit/project-delete paths
  remain part of those suites. Scripted Quit tests no longer attempt to send
  after the test platform's no-op native quit; they verify the closing phase
  and preserved applicable drafts instead.
- Native macOS `tests/native_spi025.py` passed with `--entry terminate --idle`,
  `--entry close` (concurrent chats, failed Stop and retry), and
  `--entry terminate --readiness`, using only disposable scripted Pi children.
  These checks do not establish actual-provider, VoiceOver or packaged-runtime
  behavior, nor inject OS kill/wait failures. Slow-EOF responsiveness itself is
  covered by the controlled subprocess/transport regression, not a native
  latency benchmark.

An additional `tests/native_spi022.py` run timed out at its first
`A-first`/running-sidebar assertion, and its failure cleanup timed out after
force-closing the app. It is not counted as passing native streaming evidence;
the cause was not established. The bounded disposable child fixture exits on
its own deadline. The production-transport streaming regression and native
SPI-025 concurrent-chat checks above are the verified evidence.

## SPI-058: versioned app-owned local state

`projects.json` and `drafts.json` accept the original unversioned JSON arrays
(legacy version 0) and the explicit version 1 envelope:

```json
{"version": 1, "records": []}
```

Project records have required string `path` and `name` fields. Project array
order is sidebar order; paths are restored exactly, not canonicalized or created
by decoding. Draft records have required string `project` (the owning project
path, or the app-state `chat-workspace` path for standalone Chat) and `message`.
Optional `title` and `cwd` default to null when absent. Non-null values must be
strings; draft project/cwd paths must be absolute. Missing cwd means working
context setup did not complete, **not** permission to allocate a replacement.
A saved cwd whose directory no longer exists remains unavailable. Text and
multiline Unicode are preserved. Draft array order is authoritative; legacy
numeric `order` is accepted but new saves omit that runtime-ID hint. Runtime
chat IDs, selection, GPUI focus/entities, credentials, and Pi history/transcripts
are not part of either schema. A restart selects no chat and does not open a
live Pi writer while loading.

Loading is read-only. Launch and session-discovery notifications do not require
migration. The next ordinary successful project change or draft save (including
the final quit flush) lazily publishes version 1 using a same-directory,
create-new temporary file, file sync, and atomic rename. Failure before rename
leaves the destination intact and removes the temporary file. This is not a
multi-process transaction, a merge policy, or a power-loss durability guarantee;
the last supported writer still wins. No database or debounce policy is added.

Compatibility and preservation policy:

- Missing files mean fresh state. Invalid JSON, unreadable files, invalid
  envelopes, any unsupported version (including a future version), and unknown
  envelope fields protect the original from ordinary saves.
- Projects retain the legacy tolerant-row contract: entries with absent or
  non-string `path`/`name`, including non-object entries, are skipped with indexed
  diagnostics. Valid entries retain order. **These malformed rows may be omitted
  by the next ordinary rewrite**, in both legacy and version 1 stores. Unknown
  record fields are different: known project fields can still be displayed, but
  the entire original store is protected so extension data is not discarded.
  The sidebar reports load warnings instead of presenting a failed restore as
  an empty fresh install. A protected startup project restore stays write-blocked
  for the lifetime of that window, even if the file is repaired meanwhile.
- Draft restore validates the entire snapshot before creating runtime chats.
  Any malformed row, invalid path, unknown record field, or failed load disables
  draft autosave (and the final flush); a valid prefix cannot replace the
  original. This is at least as conservative as the previous draft policy.
  New runtime edits can remain in memory but are **not durable** while the
  existing “Draft storage unreadable” warning is shown.
- Error results include the file/entry context; diagnostics do not log draft
  contents. Project save also rechecks the on-disk compatibility policy before
  replacing a file. This does not claim coordination with concurrent instances.

Repair/retry: stop editing and copy any new in-memory text somewhere safe before
closing a window with storage warnings. Back up the affected file before manual
repair. Restore a complete supported legacy array or version 1 envelope; for a
future version, reopen with a compatible newer app rather than downgrading or
stripping fields. Correct filesystem permissions/free-space failures, then
restart to reload the full store and clear startup protection. A publish-only
failure does not latch restore protection: after fixing storage, another ordinary
save/deletion retry can succeed. No automatic corrupt-file repair is attempted.

Privacy: app state is local plaintext, not encrypted. Newly replaced project and
draft files and their temporary files use owner-only Unix mode `0600`; containing
directories retain the existing umask-based creation policy. Existing files are
not chmod-ed merely by loading. Pi keeps ownership of its own configuration and
history. `session-associations/*.json` remains the separate immutable version 1
format: idempotent bind is allowed, but conflicting, malformed, or future records
are never replaced. Its existing hard-link publish/permissions policy is unchanged.

Verification uses disposable filesystem fixtures only: `cargo test --locked
--lib local_state`, the library's association compatibility tests, and behavior
filters `persisted_chats`, `standalone_chat`, `unsent_chat`, `project_delete`.
These checks cover legacy/versioned round trips, lazy migration, null defaults,
Unicode/order/ownership, missing context, corrupt/partial/future/unreadable state,
atomic-publish failure/retry, and original-byte preservation. The shared
`bash scripts/fast-checks.sh` remains the required scripted gate. Scripted GPUI
coverage does not establish native AppKit, actual-Pi, clipboard, VoiceOver, or
packaged-runtime success.

## SPI-059 — revision-aware draft scheduling

Draft autosave is triggered by durable mutations, not RootView notifications.
The mutation inventory is:

| Producer | Durable capture |
| --- | --- |
| New project/standalone chat | New unsent row, before working-context preparation |
| Composer native/IME insertion, replacement and deletion | Updated text |
| Slash command/picker consumption and Copy | Cleared command draft |
| Working-context completion/retry | Effective cwd, or `null` for incomplete/error setup (unchanged v1 schema) |
| Send/history adoption, failed-acceptance recovery | Draft-to-history removal or recovered unsent text |
| Rename/fork settlement | Updated title/history identity, including uncertain fork recovery |
| Confirmed draft deletion / project cascade | Pending deletion excluded, retained through subsequent captures |
| Failed deletion | Explicit recovery capture after restoring the retained chat's flags |
| Normal Quit | Final coherent capture and revision-specific barrier |

Focus, hover, scroll, selection, sidebar discovery, stream tokens and ordinary
render notifications do not capture or encode drafts. Captures contain owned
`StoredDraft` values sorted by runtime chat ID; schema v1 and legacy-read safety
remain unchanged. Equal captures do not create a revision or rewrite the file.

Each store owns one background-executor drain job and one replaceable latest
snapshot. The job holds at most its in-flight capture plus that mailbox; edits
while it is queued/in flight replace obsolete pending work instead of spawning
more jobs. Encoding and the existing private, synced temporary-file/atomic-rename
operation run off the UI. No debounce timer is needed: queued/in-flight work is
the coalescing window. A global store revision captures all chats coherently;
it is not a Pi/session generation and is not stored in the disk schema.

`flush(r)` returns an acknowledgment only after a successful atomic replacement
at revision `>= r`. Duplicate/concurrent flushes share the owned writer and do
not rewrite an acknowledged revision. Dropping a flush future cancels only its
acknowledgment, not the save. Failed writes leave the durable revision unchanged,
fail pending acknowledgments, retain the newest dirty capture, and stop (no
retry spin). A subsequent durable mutation or explicit flush retries it.
Ordinary autosave failures are logged; failed deletion and Quit also expose
recovery in the UI.

Deletion keeps the chat in its deleting state until its flush succeeds. All
newer captures exclude that chat, so an unrelated chat update cannot resurrect
it or falsely satisfy the deletion barrier. Only after a failed acknowledgment
may the UI restore the retained draft and publish a recovery revision. Project
cascades await draft removal before saving project-list removal; partial Trash
outcomes retain the existing recovery behavior.

Normal Quit first waits for the latest required draft revision, rechecking for
working-context completions while pending, then closes Pi admissions and awaits
owned child cleanup. A failed/protected draft store keeps the app open with
Stay Open/retry recovery rather than reporting save success. Late preparation
results are not adopted after shutdown admissions close. The application quit
hook retains a final flush as a fallback; the writer's owned job can outlive the
view, but abrupt process termination is not a per-keystroke durability guarantee.
Storage ownership/locks are separate from the process registry, and no mailbox
lock crosses disk work or a UI callback.

Verification uses disposable real storage and one-shot gates at the writer IO
seam: 1,000 queued edits/two chats, held old/new writes, deletion plus another
chat's edit and restart, duplicate/simultaneous flushes, invalid future targets,
failed rename/retry, canceled acknowledgment, and Quit pending/failure/retry.
Test-only persisted-revision instrumentation checks coalescing/duplicate-write
bounds alongside reopened state. Scripted GPUI close/reopen is exercised; native
AppKit close/relaunch, packaged runtime, VoiceOver and actual-provider Pi are not
established by these checks.

## SPI-060 — acknowledged asynchronous project metadata

The project mutation/durability inventory is:

| Producer | Snapshot / acknowledgment policy |
| --- | --- |
| Folder-picker result inserting a canonical project | Capture ordered projects; queue a background save; select immediately as runtime-only state |
| Picker cancel / duplicate canonical path / permanent Chat | No metadata change or new save; retain existing navigation behavior |
| Public metadata-only `remove_project` | Forget metadata immediately, capture the remainder; never touch files, worktrees, histories or drafts |
| Confirmed sidebar cascade | Trash first; await draft deletion acknowledgment; then capture the **current** project list excluding the deleted project |
| Retry project changes / cascade metadata-only retry | Flush latest retained project intent, not an old captured list |
| Normal Quit / titlebar close / native termination guard | Flush required latest draft **and** project revisions; recheck revisions before closing admissions |

Project snapshots use the same `StateWriter<T>` bounded mailbox/drain algorithm
as drafts, with independent typed `StoredProject`/`StoredDraft` file owners. No
second scheduling framework, disk schema, debounce timer or foreground JSON
encoding/fsync is introduced. One owner serializes all ordinary and cascading
project writes in this app window; at most an in-flight capture and the latest
pending capture need encoding. Completion observers are generation-checked;
old acknowledgments cannot mark a newer intent saved or alter selection by an
outdated list index. Equal snapshots share revisions, including Retry. All
runtime list cleanup uses canonical project paths, not captured indices.

The sidebar shows `Saving project changes… Not yet confirmed saved.`,
`Project changes saved.`, or `Project changes not saved.` with keyboard/click
Retry. A failed addition stays visible and usable in memory (including its
project-scoped drafts), but is **not** promised to survive restart. Retry uses
the latest ordered list, including intervening adds/removes. Draft storage is
separate: if an unsaved project does not survive an abrupt exit, re-adding its
original folder makes any independently saved drafts reachable again. Quit does
not report success or close normally when required metadata cannot be saved.

The final successful revision check and `begin_shutdown` close project mutation
admissions together on the foreground thread, before asynchronous child cleanup.
A folder picker that resolves **after** this boundary is explicitly rejected:
it cannot insert/select a project or submit a new save. The closing status and
stderr report that the addition was not accepted and can be retried after
reopening. New Add Project, public metadata-only removal, cascade confirmation,
and project Retry callbacks also reject work after admissions close. Selections
received **before** that boundary are still accepted and covered by the latest
revision barrier. Failed saves do not close admissions: Stay Open and Retry
remain usable, including a pending picker response. The app-quit cleanup hook
is only a fallback, not the normal-exit durability guarantee.

Cascade outcomes remain distinct: incomplete Trash retains the remaining
histories/drafts; failed draft deletion retains recoverable drafts; acknowledged
draft deletion followed by failed project metadata retains an **empty project
pending removal**. That entry cannot accept new drafts/resumes until the removal
is resolved. Its failed dialog, sidebar Retry, a subsequent metadata save, or
Quit can finish the pending metadata intent. Retrying this last phase never
rediscovers or re-Trashes histories (including new external histories created
since the initial deletion). Cancelling the dialog does not undo completed
external effects or discard the pending metadata intent. Project/worktree files
remain unchanged. A late folder-picker completion is included in the current
snapshot rather than overwritten by a pre-cascade captured list.

Failed publishes keep the previous complete file and latest dirty in-memory
snapshot; no automatic retry loop or corrupt-file repair is added. Legacy
arrays, tolerant malformed-project entries, unknown-field/future-version
protection, and repair-then-restart policy remain as documented above. Back up
protected originals before repair. The shared writer does **not** solve
cross-process last-writer-wins: simultaneous app instances can still overwrite
each other's whole project lists. There is no hidden single-instance policy,
merge algorithm or cross-process lock. Abrupt termination is not an unsaved
change durability guarantee.

Verification: `cargo test --locked --lib spi060` uses one-shot-held old/latest
writes for rapid add/remove/re-add, navigation and standalone draft independence,
latest-revision Quit, a held child-cleanup completion with the actual pending
path-prompt callback delivered after Quit's final revision check (and a held,
unwritable project store), rejection of public mutation/Retry callbacks after
shutdown, failed-Quit Stay Open/picker/Retry recovery, a cascade draft barrier
plus late picker results, and a
controlled ENOSPC filesystem seam with unchanged durable baseline and latest
Retry, plus protected-store repair/Retry/Quit without a false acknowledgment. Behavior filters `spi060`, `project_delete`, project restart/remove and
standalone Chat exercise user-visible failure/Retry, reopened unselected state,
all cascade partial outcomes, metadata-only retries preserving later external
histories, and unchanged project/worktree files. Full library/behavior suites and
`bash scripts/fast-checks.sh` are the scripted gate. These are GPUI test-context
and disposable-storage checks, not native AppKit, VoiceOver, actual-provider Pi
or packaged-runtime verification. CLI/packaging interfaces are unchanged.

## SPI-062: consolidated mutating RPC envelope

SPI-061 extracted the private request primitive (`src/pi/request.rs`) for the
read/rename/tree helpers; SPI-062 completes the bounded extraction for the
mutating fork/clone/compact loops and records the final transport-versus-
feature boundary.

### Transport layer (the primitive)

`PiSession::request` owns request-ID allocation (`ide-<namespace>-<n>`,
monotonic and checked), envelope construction (`id`/`type` fields), the
`MAX_RECORD` request bound before any pipe side effect, deadline/IO bounds for
write and read, response correlation by ID, envelope validation (`type` is
`response`, `command` matches, `success` is a JSON boolean) and the outcome
split: `RequestReply::Accepted(Value)` / `Rejected(Option<String>)` against
`RequestFailure::NotSent` / `PossiblySent`. The raw `error` diagnostic is
carried only inside the crate so a command boundary can match it against its
own allowlist; it is never surfaced verbatim as user text.

### Feature layer (command boundaries)

Each command keeps payload construction, per-command deadline selection,
post-answer validation and the error/retry policy:

- Migrated in SPI-062: `fork_command` (backs `fork_messages`, `fork`,
  `clone_session` and the `get_state` step of `refresh_forked_identity`) and
  `compact` (via `compact_with_deadline`, keeping the 300-second window and
  the validated summary / first-kept-entry / token-count checks and the
  allowlisted notices). `NotSent` and `PossiblySent` both stay uncertain for
  mutations: fork/clone map to `ForkFailure::Unconfirmed`, read-only fork
  queries to `Unavailable`, compact to its uncertain tuple. A valid
  `success:false` keeps its command-specific meaning (compact's allowlist,
  rename's rejection); negatives are never globally mapped to safe rejection
  and nothing is transparently retried.
- Already on the primitive (SPI-061): `rename`, `session_info`,
  `last_assistant_text`, `tree`, `navigate_tree`.

### Deliberately retained special protocols

- `run_inner` + `drain_stop_request` (SPI-015/024/025): the streaming event
  loop and abort writer. They own interleaved `message_*`, `tool_execution_*`
  and `agent_settled` records, stop-attempt bookkeeping and prompt
  acceptance; they are not request/response and were not reduced to one.
- `read_selections` (SPI-026–028): a batched three-request readiness probe
  with fixed IDs, interleaved response collection and identity validation;
  the primitive correlates one request at a time.
- `select_model` / `select_thinking` (SPI-026–028): readiness state-machine
  loops that map a transport failure onto `Readiness::TimedOut` vs
  `CheckFailed` and re-validate selections as a post-condition; the
  primitive's `RequestFailure` does not carry that distinction.
- `resume_messages` (SPI-031/045): fixed-id `get_messages` whose `()` error
  is the feature's own outcome.

### Version assumptions and interleaved events

The wire contract modeled is Pi 1.9/1.10: responses are
`{id, type:"response", command, success, data|error}`; Pi owns history,
configuration and the fork/clone runtime switch, and the IDE never edits
session JSONL. Idle feature requests ignore unrelated IDs/events under one
deadline; streaming keeps its own event loop and polls stop requests between
records, so interleaved replies/events cannot be mistaken for a correlated
answer. Long operations keep holding their runtime/cwd reservations until
real settlement or completed uncertain-child cleanup; a transport deadline is
never cancellation or rollback.

### Verification

`src/pi/mutation_tests.rs` with `tests/support/spi062_rpc.py` characterizes
the migrated loops at the PiSession seam: mutation negative reply after a
committed side effect, lost acknowledgement, malformed success payload,
wrong-command reply, stale correlation and interleaved noise, read-only
rejection staying `Unavailable`, and scaled operation/partial-write deadline
bounds. The existing `spi045`/`spi046`/`spi047` behavior suites pin the same
contracts through the UI with the `spi045_rpc.py` boundary. No real provider
requests, credentials or personal histories are touched.

## SPI-064: dev-probes build boundary

The retained SPI-002–SPI-007 spike/probe implementations are development-only
validation tools. Since SPI-064 normal default production builds exclude them
at Rust compilation time, not by linker dead-code elimination:

- `src/lib.rs` declares the `spike`, `pi_probe`, `session_probe`, `run_probe`,
  `pi_command_probe` and `session_handoff_probe` modules only under the
  explicit `dev-probes` feature.
- Each probe `[[bin]]` target in `Cargo.toml` declares
  `required-features = ["dev-probes"]`. Selecting a gated binary without the
  feature is a clear Cargo error (`target ... requires the features:
  dev-probes`), not a silent skip; an ungated `cargo build`/`cargo test`
  simply does not compile the probe binaries.
- The five ignored actual-Pi behavior checks that use `pi_probe::discover_pi`
  (`spi014`–`spi018`) compile only with `--features dev-probes`. They were
  already `#[ignore]`d and never ran in the default suite; the explicit
  developer validation path below is where their coverage now lives.

Default production builds, `cargo test --locked`, and the default fast-gate
checks never compile probe implementation code. Production `app`/`pi`
behavior, library tests and the release binary are unchanged; no production
dependency, trust behavior or user-visible app change is introduced.

### Explicit developer commands

Build every retained probe/spike (the `dev-probes` feature is required):

```sh
cargo build --locked --features dev-probes --bin spike
cargo build --locked --features dev-probes --bin pi-probe
cargo build --locked --features dev-probes --bin session-probe
cargo build --locked --features dev-probes --bin run-probe
cargo build --locked --features dev-probes --bin pi-command-probe
cargo build --locked --features dev-probes --bin session-handoff-probe
```

Run a probe the way its binary documents, preserving the probe CLI flags,
output/exit semantics, environment isolation and real-Pi prerequisites
(installed Pi on `PATH`, disposable fixtures, no credentials):

```sh
cargo run --locked --features dev-probes --bin <probe-name> -- [probe-flags]
```

Developer validation path (probe unit tests plus the gated actual-Pi behavior
checks; the ignored real-Pi checks still require a real locally installed Pi,
so a compile pass is not a runtime pass):

```sh
cargo test --locked --features dev-probes --lib --test behavior
cargo test --locked --features dev-probes --test behavior spi01 -- --ignored --nocapture --test-threads=1
```

The fast verification gate (`scripts/fast-checks.sh`) runs the default and
`dev-probes` configurations as independent cargo invocations, so feature
unification cannot hide a missing default dependency or a probe visibility
problem. The SPI-051 real-Pi evidence runner (`tests/native_release_spi051.py`)
requests `--features dev-probes` for its build, unit-and-doc and
real-pi-behavior checks so it never silently stops building or running a
required tool.

### Route trade-off

The probe binaries share probe modules (`session_probe` reuses `pi_probe`;
`pi_command_probe` and `session_handoff_probe` reuse `session_probe`), so
moving each implementation out of the library into its own binary would
duplicate that shared code, and a separate tools crate would add
workspace/dependency wiring without a concrete sharing need beyond same-crate
module reuse. The smallest supported change is therefore the explicit
`dev-probes` feature plus binary `required-features`; no workspace split is
required.
