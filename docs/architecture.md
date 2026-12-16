# Architecture guide

[← Back to the README](../README.md)

This guide records the invariants that the implementation actually honors, for
developers changing the app or the behavior tests. Each claim below is pinned
by the named module and the SPI sections in
[Behavior and verification](behavior-and-verification.md); where the two
disagree, the implementation and its tests win.

## View and runtime ownership

- The binary launches one window through the library's production open path
  (`app::open_main_window_with_state_dir`, `src/app.rs`); the behavior tests
  drive the identical path with a disposable state directory, so there is no
  duplicated view or open sequence outside production code.
- `RootView` is the single window entity. Each chat owns exactly one persistent
  Pi RPC conversation (`PiSession`); `&mut PiSession` prevents a second
  reader/request from competing on its pipes (`src/pi/request.rs`).
- `src/app/chat_runtime.rs` (SPI-053) owns per-chat operation lifecycle for
  migrated operations (copy, statistics, rename, tree, fork/clone, compact):
  acquisition and busy-marking are atomic, and completion tokens identify the
  owning chat and generation — not whichever chat is currently selected.
  Stale or duplicate tokens are rejected. The UI thread coordinates all state
  transitions; background work carries operation-specific deadlines and
  cleanup contracts.

## Process lifecycle completion

- `src/pi/children.rs` (SPI-057) owns the window's child registry and one
  reaper. A child is complete only when `Child::try_wait` has actually
  returned `Some(ExitStatus)`; the registry entry survives ownership transfer
  and is removed only after that wait, with the exit status retained by the
  completion handle. Keys are window-local monotonic IDs, never PIDs; no
  process-group or descendant killing is used.
- Dropping session pipes requests EOF; dropping the guard only queues cleanup.
  The reaper allows one second of EOF grace, then kills and polls until the
  owned handle has really been waited for. A successful kill alone never
  publishes completion.
- Quit and native window-close begin closure on the foreground, await
  `shutdown` on GPUI's background executor, and only then allow AppKit
  termination. A transport deadline is never cancellation, rollback, or
  completion.

## Persistence revisions and flushes

- App-owned state writes go through one bounded revision mailbox per store
  (`src/app/state_writer.rs`): snapshots are coherent UI captures, and encoding
  plus atomic replacement happen only on the background executor.
- Submitting returns the **submitted revision, not a durable acknowledgment**;
  a durability-sensitive caller must `await` its `flush(revision)`. Pending or
  failed changes are never promised durable; Retry retains the latest intent.
  Quit waits for acknowledgment or keeps recovery open.
- A synced temporary file is atomically renamed over the state file, so a
  failed publish preserves the previous complete state. An unreadable or
  corrupt store disables autosave for that store (`restore_failed`) instead of
  replacing it with a partial restoration.

## Transport versus command semantics

- `PiSession::request` (`src/pi/request.rs`, SPI-061/062) is the private,
  serial request/response primitive: request-ID allocation
  (`ide-<namespace>-<n>`), envelope construction, the `MAX_RECORD` bound
  before any pipe side effect, deadline/IO bounds, correlation by ID,
  envelope validation, and the outcome split `Accepted`/`Rejected` versus
  `NotSent`/`PossiblySent`.
- Each command boundary keeps payload construction, per-command deadline
  selection, post-answer validation, and its own error/retry policy. Mutations
  map both `NotSent` and `PossiblySent` to an uncertain outcome; a valid
  `success:false` keeps its command-specific meaning and is never globally
  mapped to safe rejection. Nothing is transparently retried.
- Deliberately retained special protocols (not reducible to the primitive):
  the streaming event loop with its abort writer (`run_inner`), the batched
  readiness probe (`read_selections`), the model/thinking readiness state
  machines, and fixed-id `get_messages` resume. Idle feature requests ignore
  unrelated IDs/events under one deadline; streaming keeps its own loop and
  polls stop requests between records.

## Effective cwd versus project identity

- A project's identity is its absolute folder path as stored in
  `projects.json`; the effective working folder is separate per-chat runtime
  state (isolated worktree or shared folder) and is shown to the user.
  Worktrees are never extra sidebar projects.
- `src/session_association.rs` (SPI-029) persists ownership metadata: one
  immutable `session-associations/<sessionId>.json` per Pi session binding
  `session_id`, `session_file`, `project_path`, and `effective_cwd`. Binding
  completes before submitting a prompt, is idempotent for repeated Sends, and
  fails closed on a conflicting or malformed existing binding. Parent
  ownership never comes from navigation state or Pi's cwd history.

## Pi-owned versus app-owned storage

- **Pi owns** configuration, available models, trust, and session history
  (its JSONL files). The IDE never edits session JSONL; app-owned session
  associations never modify Pi history. Discovery previews are memory-only.
- **The app owns** `~/Library/Application Support/simple-pi-ide/`:
  `projects.json` (versioned `{ "path", "name" }` envelope in sidebar order),
  `drafts.json`, and `session-associations/`. The state directory is a
  parameter of the production open path so tests inject a disposable
  directory and never touch real app state.
- Standalone chats (the permanent Chat section) run in the app-managed
  `chat-workspace` folder inside the app state directory, created only when
  starting a new chat or explicitly retrying setup.

## Behavior test layout (SPI-063)

- `tests/behavior.rs` is a thin entry point that declares capability modules
  under `tests/behavior/` (`chat_actions`, `chat_run`, `chat_send`, `commands`,
  `composer`, `files`, `harness`, `model_settings`, `pi_connection`,
  `projects`, `quit_pending`, `sessions`, `sidebar`) plus `shared` helpers and
  the existing `support` fixtures. There is still exactly one `behavior` test
  binary; the module files are not separate cargo test targets.
- Test names keep their pre-split names; the module path is a prefix only.
  Documented substring filters (`spi01`, `standalone_chat`, `project_delete`,
  …) therefore select the same tests as before; no documented command uses
  `--exact`.
- Shared helpers and cross-module utilities live in `tests/behavior/shared.rs`
  and are `pub`; `include_str!` fixture paths were rewritten relative to the
  new location.

## Outdated planning documents (untracked)

The repository's untracked `SPEC.md` and `BACKLOG.md` predate two shipped
behaviors and are kept untracked and unmodified:

- `SPEC.md` P1.2 ("New Chat belongs to a project") and its out-of-scope list
  ("global New Chat") predate the permanent **Standalone Chat** section, which
  creates sessions without a project in the app-managed `chat-workspace`
  folder (see [Behavior and verification](behavior-and-verification.md#standalone-chat)).
- `BACKLOG.md` SPI-011 ("do not delete … Pi session history") predates the
  confirmed **Delete project and all its sessions** flow, which moves the
  project's saved Pi histories to Trash and discards its drafts while
  retaining working directories.

Do not treat either file as current guidance; the behavior notes above and
`docs/behavior-and-verification.md` reflect the implementation.
