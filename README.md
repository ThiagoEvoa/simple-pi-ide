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

## Shared-folder chat (SPI-015)

In an available project, open **New Chat**, write a draft, and choose **Send**
(Tab from the composer; Space/Enter to activate, Shift-Tab to return).
The first Send validates Pi configuration, then submits the captured prompt.
The workspace shows **Shared · isolation unavailable**, the effective working
path, and user/assistant messages in order. This milestone is validated with
non-Git folders; Git worktree isolation is not implemented yet.

The app discovers `pi` on its inherited `PATH` and starts
`pi --mode rpc --no-session` in the exact selected project directory, never in
the app's cwd. Relative/missing saved paths cannot send. A retained conversation
also rejects a moved/replaced folder rather than continuing at a stale cwd.
Pi retains control of inherited settings, providers, and project trust; the IDE
never adds approval flags, reads credentials, or starts its own sign-in flow.
Readiness checks configured availability, not remote credential validity.
Missing/unlaunchable Pi, unavailable provider/model, startup/protocol failure,
and timeout show distinct guidance and leave the draft editable for retry.

Each chat keeps one in-memory Pi conversation until quit. On submission the
captured draft is cleared; newer edits made during readiness or a run remain
editable and are never queued or sent automatically. A rejected prompt is
retained, with acceptance status shown; provider errors use safe guidance rather
than raw diagnostics. A lost connection requires New Chat (the transcript is
still inspectable). Readiness is bounded to 15 seconds and a response to five
minutes. Normal close/Quit stops and reaps only window-owned Pi children.

Completed assistant text is rendered from authoritative `message_end` records,
and Send becomes available after `agent_settled`, not merely `agent_end`.
Live text deltas, tool presentation, saved-session association, worktrees,
concurrent-folder warnings and stop/resume controls belong to later cards.
Chats/drafts are runtime-only; only the project list is currently persisted.

### Behavior checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo test --locked --workspace
cargo test --locked --test behavior
# Installed Pi, disposable HOME/config, no inherited keys, no remote model:
cargo test --locked --test behavior spi015_actual_pi_reads_fixture_only_in_selected_directory -- --ignored --nocapture
cargo test --locked --test behavior spi014_actual_pi_without_credentials_respects_trust_and_retains_draft -- --ignored --nocapture
# Actual macOS UI + Send click; requires GUI and terminal Accessibility permission:
cargo build --locked --bin simple-pi-ide
python3 tests/native_spi015.py
python3 tests/native_spi015.py --actual-pi /opt/homebrew/bin/pi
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

**Known native baseline limitation on macOS 27.2.1 / GPUI 0.3:** repeated native
close checks can abort in AppKit with `NSRangeException` in
`_NSTouchBarFinderObservation` while removing `nextResponder` observation.
This was also reproduced with the unchanged SPI-014 base `7eed599`; it is not
fixed here. The native script reports Send acceptance and child cleanup
separately, and still fails if the app does not exit normally. Cargo/GPUI-backend
checks do not establish that this intermittent native close issue is resolved.
