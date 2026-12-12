# SPI-050: keyboard and VoiceOver verification

Task: https://github.com/ThiagoEvoa/simple-pi-ide/issues/50

This is a **verification spike, not an accessibility fix or an accessibility
pass**. Exit 0 means the journey and evidence collection completed. Confirmed
gaps remain open for follow-up; no SPI-051+ behavior is implemented.

## Reproduce

On macOS with a GUI, grant the invoking terminal Accessibility, Automation
(System Events), and Screen Recording permission. Leave the keyboard/mouse alone
while it runs. The script intentionally enables VoiceOver, then verifies it is
disabled in `finally` and a defensive cleanup callback. Other app/provider
processes are PID-owned; profiles, projects, and credentials are disposable.

```sh
cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi050.py \
  --actual-pi /path/to/pi-1.9/package/dist/bundle/cli.js \
  --evidence-dir /tmp/spi050-c1-verified-native
```

The existing saved-session catalog requires Pi **1.9.x**. This script checks the
version and does not install or change Pi. The run used actual Pi **1.9.0** on
macOS **27.2.1 (26B131)**, with the production GPUI binary and a local loopback
model. It does not substantiate remote-provider behavior or Pi 1.10 catalog
compatibility.

Artifacts are written incrementally to the requested directory:

- `findings.json`: stable IDs, expected/observed results, gap/severity, fallback.
- `observations.json`: stage-by-stage native AX trees, live VoiceOver status and
  focused-element queries, attempted VO keys/cursor queries and resulting trees, final invariants and counts.
- Five window-only PNGs: slash selection, composer selection, Send focus, final
  file-link focus, file-pane focus. No desktop screenshot is taken.
- App and local provider logs.

## Expected versus observed

| Landmark | Expected | Observed |
| --- | --- | --- |
| Project row | Actionable role and keyboard selection | `AXStaticText`; no tab stop in the current sidebar rendering; labeled-click fallback |
| New Chat | Button and keyboard activation | `AXStaticText`; labeled-click fallback |
| Composer | Labeled text area with focus/selection | `AXTextArea`, `chat.composer`; slash input, Cmd-A and replacement work |
| Send | Button, keyboard focus and activation | `AXButton`; Tab from populated composer and Enter starts actual Pi |
| Slash selection | Down changes selection; Enter activates | `/thinking … selected` observed after Down; `/model` Enter opens picker, Enter consumes command without a prompt |
| Selection/focus cues | Discernible selection and focus | Composer selection highlight, Send outline, file-pane outline and textual slash `selected` marker captured and visually inspected |
| Stop | Escape stops active Pi, retaining partial output | `AXButton`; Escape produces `Run stopped`, partial answer remains, Stop disappears |
| File link/open pane | Labeled link; keyboard opens current file | `AXLink`, visible `Open file: sentinel.txt` prefix; four Shift-Tabs from composer and Enter open current file |
| Focused link visibility | Focused final link scrolls into view | **Gap:** final link remains below the transcript viewport; keyboard activation still works |
| Leave file pane | Escape closes and restores composer focus | Pane disappears; typing without a click reaches composer |
| Resume | Keyboard opener, list selection and explicit confirmation | From a pointer-anchored empty composer, type `/resume`, observe selected command, Enter opens associated-session chooser **without an opener click**; Tab/End/Enter selects seed and Tab/Enter confirms; seed answer loads |
| Destructive dialog | Labeled actions; keyboard cancel preserves history | Both actions `AXButton`; labeled click opens dialog, Escape cancels; original history bytes and Trash unchanged |
| Remove Project | Button and keyboard activation | `AXStaticText`; labeled-click fallback; visible removal and persisted empty list verified |
| Pick folder/Add Project | Keyboard-accessible opener and native folder choice | Opener `AXStaticText` (gap), labeled-click fallback; native Cmd-Shift-G/path/Return/Return readds and persists correct folder |
| VO cursor: composer, Send, file link, Resume | VO navigation reaches each named target; VO-Space activates it | Four individually recorded attempts: pointer-anchor composer, VO-Right, VO-Shift-Down, VO-F, exact label, Return, cursor query. **Blocked verification:** queries time out or return `-1728`; target identity cannot be verified, so no untargeted VO-Space. Each remains `gap=true`, `gap_kind=verification limit` |
| VO enabled: slash selection | Keyboard opens and confirms `/model` | Enter opens picker, Enter consumes command; VO running verified |
| VO enabled: Send/Stop | Keyboard starts and stops actual Pi | Tab/Enter starts held actual Pi turn; Escape produces `Run stopped` and removes Stop; VO running verified |
| VO enabled: file pane | Keyboard opens file and leaves pane | Four Shift-Tabs/Enter opens current file; Escape closes it; marker typed without click reaches composer; VO running verified |
| VO enabled: Resume/cancel | Keyboard opens and cancels chooser | `/resume`/Enter opens chooser; Escape removes it; VO running verified |
| VO enabled: Resume cancellation focus | Typing after Escape reaches chat composer | **Gap:** typed marker is absent; focused AX element remains `AXWindow`. Subsequent independent resume probe explicitly re-anchors composer |
| VoiceOver focused control | `AXFocusedUIElement` reports composer then subsequent Tab target | Composer and subsequent Tab both report `AXWindow`, not the focused control |

Sidebar reachability conclusions combine the observed AX inventory with source
inspection of its missing tab stops; an AX role alone is not proof of keyboard
reachability. Labeled clicks are explicitly fallbacks/setup, **not** evidence of
an all-keyboard success. Resume uses the existing `/resume` user-facing command;
sidebar Resume button tab-order reachability is **not** inferred or claimed.
Delete-dialog opening remains a labeled pointer setup; cancellation is keyboard.
VO-enabled ordinary keyboard interactions are reported separately from VO-cursor
navigation: passing the former does not turn the four blocked probes into passes.

## Reproducible gaps (not fixed)

- **SPI050-voiceover-focus-tracking — critical:** With VoiceOver enabled, click
  the composer, query application `AXFocusedUIElement`, Tab and query again.
  Both return `AXWindow | title=Simple Pi IDE`, not the focused control. This
  prevents correct AX focus tracking. A GPUI/accesskit_macos bridge problem is
  suspected, **not proven**; no spoken announcement was recorded.
- **SPI050-project-row, SPI050-new-chat, SPI050-remove-project,
  SPI050-add-project — major:** Inventory each labeled control through native
  AX. Each exposes `AXStaticText`, not an actionable control, and the sidebar
  has no corresponding tab stops. The fixture labels every fallback click.
- **SPI050-focused-link-visibility — major:** Complete the stopped turn and a
  second turn containing `sentinel.txt`, clear the composer, then Shift-Tab four
  times. The final transcript link takes keyboard activation but lies below
  the viewport (recorded link y=778..801 versus viewport y=510..651 in the
  captured run). The screenshot shows no visible focused link. Do not waive
  this because Enter can still open the file.

- **SPI050-voiceover-enabled-resume-cancel-focus — major:** While VO is running,
  enter `/resume`, Return, Escape, then type `SPI050 VO resume returned` without
  clicking. The chooser closes, but the marker does not reach the composer;
  the focused AX element still reports `AXWindow`. This is a separate observed
  focus gap, not a reason to waive the chooser-cancel result or fix production.

## Blocked VoiceOver probes (not product diagnoses)

For **Message composer**, **Send**, **Open file: sentinel.txt**, and
**Resume Pi Session**, `findings.json` persists the exact search label, keys,
`running_verified`, cursor-query result, AX focus, `target_reached=false`, and
`activation_observed=false`. `observations.json` includes each resulting app tree.
The final run's composer/Send cursor queries timed out after 3 seconds;
file-link/Resume queries returned `Can't get text under cursor of vo cursor. (-1728)`. Unknown
cursor identity is not proof of product inaccessibility, so these four records
are **verification limits**, not four additional product defects. No VoiceOver
scripting setting/permission was changed. Activation of an unidentified cursor
is deliberately skipped for safety; these are reproducibly attempted blocked
landmarks, **not** successful VO activation or full navigation coverage.

## Correction evidence (SPI050-R1-001 / SPI050-R1-002)

- R1-001: removed the role-only Resume success record. The replacement requires
  the selected `/resume` entry, keyboard Return and the visible associated-session
  chooser/seed row before recording success. There is no Resume opener click.
- R1-002: replaced the VO role inventory with the four targeted VO navigation
  attempts above, including their unresolved limits; independently repeated
  slash selection, Send/Stop, file-pane open/leave and resume/cancel using real
  keyboard events while VO is verified running. No focus-bridge fix is made.
- Earlier exploratory runs stopped on an unhandled cursor-query timeout and on
  a newly attempted resume-cancel focus assertion. Both cleaned up VoiceOver.
  The final fixture retains query failures as verification limits and the
  observed cancellation-focus failure as a gap; neither is waived to exit 0.

## Verification and limits

The complete correction run finishes with **26 landmark records and 11 gaps**:
the six previously reproduced product gaps, the additional resume-cancel focus
gap, and four explicitly classified VO cursor-query verification limits. Build,
Python syntax/help, Swift helper compilation and the end-to-end native run pass.
The script verifies source session bytes, project sentinel contents, Pi settings,
no canceled-deletion Trash entry, persisted folder changes, and an unrelated
owned sentinel remaining alive. VoiceOver is verified disabled at exit.

The previous cleanup blocker was a fixture bug: empty `pgrep` byte output was
compared to the text string `''`, so `b'' != ''` always reported VoiceOver alive.
Checking `pgrep` exit status fixes the false blocker; clean quit succeeds. No
launchd configuration change, SIGKILL workaround, or product fix is needed.

No Rust source, dependencies, or Rust test wrapper changed; fmt/clippy/cargo test
were not rerun for this Python/Swift-only fixture. Screenshots are evidence for
visual inspection, not automated pixel/contrast assertions. VoiceOver process
state, targeted VO navigation attempts, native AX attributes and the separately
reported VO-enabled keyboard paths were exercised live. Successful VO-cursor
activation, spoken output, full rotor navigation and every possible focus order
were not verified. Independent PR
review and human accessibility validation remain separate gates.
