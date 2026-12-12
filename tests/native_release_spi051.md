# SPI-051 — release behavior evidence

Task: https://github.com/ThiagoEvoa/simple-pi-ide/issues/51

**Release decision: BLOCKED, not a release approval.** This card publishes a
verification result, not feature fixes or a waiver of failing prerequisites.
The production source inputs are pinned to
`8d98145215590861bbac7cc6d53f0c51277a9120` (SPI-050 merged on main), but the primary
run's native executable provenance is **unverified**; see the retained runtime
provenance blocker below. Only release coverage, runner regression tests, and
evidence are changed here.

## Reproduce safely

Use an actual macOS GUI session with Accessibility and System Events Automation
permission for the invoking terminal. Do not interact with keyboard/mouse during
native checks. No Pi installation, credential changes, remote model requests,
deployment, VoiceOver toggling, or system configuration changes are performed.
Native copy checks temporarily use the system clipboard (see SPI-048 fixture).
All projects, histories, model settings and loopback model servers are disposable;
fixtures reap owned app/Pi/provider processes and preserve an unrelated sentinel.
Deletion checks use actual macOS Trash for their disposable histories, not unlink.

```sh
python3 -B tests/native_release_spi051.py \
  --actual-pi /path/to/pi-1.9/package/dist/bundle/cli.js \
  --revision 8d98145215590861bbac7cc6d53f0c51277a9120 \
  --evidence-dir /tmp/spi051-release-new > /tmp/spi051-release-new.log 2>&1
# Exit 1 is expected while a release blocker remains. Inspect results.json.
python3 -B tests/test_release_spi051.py > /tmp/spi051-runner-tests.log 2>&1
```

The evidence destination must be empty. The runner checks exact Pi **1.9.0**,
compares shipped inputs and preexisting fixtures with the pinned Git tree,
builds the app, records its SHA-256, executes fixtures **sequentially**, and checks
source/binary provenance again afterward. Every command has a bounded timeout;
a timeout terminates its owned process group and records failure, not success.
`results.json` is atomically updated before and after each command, so interrupted
`RUNNING` entries remain visibly incomplete. `--only` always leaves a partial run
blocked. Local model fixture responses are deliberate test doubles at the external
model boundary; Pi, the production app, filesystem, Git, tools, CLI and OS remain
real where labeled. Native fixtures assert visible AX text, persisted history,
CLI output, files and process cleanup through clicks/keys, not private app helpers.

## Evidence and environment

The checked-in `evidence/spi051/` artifact contains command results, environment,
observed UI stage names, test result names, hashes, log tails, and archived raw
check/AX evidence. It contains only disposable fixture data, not personal chats.
See its manifest for exact archive contents and SHA-256 values.

The run used macOS **27.2.1 (26B131)**, arm64, actual Pi **1.9.0**, Node
**26.15.0**, Rust **1.100.1**, Cargo **1.100.1**, production GPUI **0.3** and
configured loopback model providers. Worker: GPT-6.1-Sol (`gpt-6.1-sol`), provider
`openai-codex`. No claim is made for remote-provider authentication/model quality,
other Pi versions, packaged release builds, or concurrent CLI/IDE writers.
The supported CLI handoff is settle/stop, close one writer, then open the other
with explicit saved session path and effective working directory.

## Scenario-to-evidence map

The commands and stage names in the JSON are the executed steps; each linked
fixture contains the exact click/key sequence and observable assertions. A check
marked FAIL remains failed even if earlier assertions in that fixture succeeded.
Primary native PASS/FAIL labels describe observed outcomes, **not verification of
the pinned production binary**: Cargo tests ran after the build hash and before
native fixtures launched the same mutable executable path. The partial supplements
do not reverify all affected primary results or establish cross-run binary equality.

| Scenario | Executed coverage / boundary |
| --- | --- |
| Two isolated chats, dirty source/index, independent writes | native-016, native-019: actual Pi, Git and UI |
| Subfolder cwd; dirty-only, no Git, non-Git, unborn, failed worktree creation | real-pi-behavior SPI-017/018 public GPUI Send path; see failures below |
| Concurrent project/chat switching and output | native-022: actual Pi + loopback; native-023: scripted drafts |
| Tool arguments, complete output, errors, CLI parity | native-021: actual Pi + CLI; see failure below |
| Stop/Esc including rejected cancellation | native-024 and rejected variant: scripted Pi; supplementary native-commands: real Pi |
| Quit, Stay Open, failure/retry, child cleanup | native-025 terminate and native-049: scripted Pi; supplementary native-commands: real Pi |
| Model/thinking isolation and changes during A/B runs | native-026/027/028: actual Pi + configured loopback models |
| Shared and isolated CLI ↔ IDE, restored cwd/model/thinking | native-031 and shared variant: actual Pi + real CLI |
| Remove/re-add, surviving isolated sessions discoverable | supplementary native-030: actual Pi + native folder chooser |
| Rename persists through real interactive CLI reopen | supplementary native-033: actual Pi + native UI + CLI PTY |
| Cancel, actual Trash failure, successful deletion, IDE + CLI absence, files retained | native-034: actual Pi + Foundation Trash |
| Explicit and tool-reported file paths, missing/unreadable errors | native-035/036: actual Pi + real files/tools |
| HEAD-to-disk staged + unstaged/untracked/live diff, reversed staged edit | native-037/038/039: actual Pi + Git + UI |
| File fallback: non-Git, absent Git, unborn, unchanged | native-038 variants; native-039 non-Git live refresh |
| Slash selection, unsupported/busy states, editable/inactive drafts | native-040: actual Pi; behavior and native-023: scripted boundary |
| `/model`, `/thinking`: graphical select + cancel | native-041: actual Pi |
| `/name`, `/session`, `/fork`: graphical select + cancel, durable identity | native-045: actual Pi + CLI history |
| `/clone`, `/compact`, `/copy` | native-046/047/048: actual Pi; real persisted history/CLI/AppKit paste |
| `/new`, `/resume`, `/session`, `/tree`, `/quit` | supplementary native-commands: actual Pi, branch navigation + cancellation, concurrent stop/quit |
| Keyboard / VoiceOver | Inherited SPI-050 findings, **not rerun or waived**; see [native_spi050.md](native_spi050.md) |

## Results and comparison

The primary run completed **37 command checks: 35 PASS, 2 FAIL**, exit **1**.
The scripted GPUI behavior suite passed **125 tests**, with **10 opt-in tests
ignored**; the explicit real-Pi replay ran five of those opt-in tests and returned
**1 PASS / 4 FAIL**. Unit/bin checks passed **23 tests**; doctests, formatting and
Clippy completed with exit 0. Clippy emitted **26 warnings** on the unchanged
pinned production tree; no warning policy or assertions were weakened.

### Blocking results (not waived)

- **SPI051-REAL-PI-HISTORY** — `real-pi-behavior`, exit 101. SPI-015/016/017/018
  each fail `!fixture.root().join("pi-agent/sessions").exists()` at
  `tests/behavior.rs:2782,3329,3769,4324` (see archived diagnostics for exact
  locations). These older opt-in checks expect no saved-session directory;
  the pinned app now persists Pi histories. This is a demonstrated difference
  from the passing default scripted suite, not evidence that real-Pi verification
  passed. The native isolation/cwd scenarios provide separate evidence; they do
  not erase these failures. Reconcile the historical invariant with accepted
  session persistence and rerun before claiming a clean gate.
- **SPI051-NATIVE-TOOL-PERSISTENCE** — `native-021`, exit 1, at
  `tests/native_spi021.py:234`: `config_after == config_before` fails with
  “disposable Pi configuration changed/session persisted.” The assertion scans
  every file recursively under the disposable Pi agent directory, including
  histories. CLI tool-record parity is asserted earlier in that fixture, but
  the complete fixture **failed** and does not publish its success report.
  The failing fixture does not retain the before/after directory delta, so its
  precise changed-file attribution remains unverified; do not infer a provider
  settings mutation or waive the failure from the message alone.
- **SPI051-INHERITED-A11Y** — the SPI-050 report still records sidebar keyboard
  reachability/AX-role gaps, offscreen focused link, VoiceOver focus tracking,
  resume-cancel focus and blocked VoiceOver-cursor probes. Those findings were
  **not revalidated or fixed here**. Passing ordinary keyboard/native checks is
  not an accessibility or VoiceOver pass.
- **SPI051-RUNTIME-PROVENANCE** — `primary-results.json` explicitly retains
  “App binary changed during the run or build was omitted; runtime provenance
  unverified.” The build passed, but subsequent Cargo tests precede all primary
  native fixtures and can replace their shared executable path. Matching recorded
  build-time hashes across runs do **not** establish matching executed binaries.
  All primary native results therefore retain their observed outcomes only;
  none establishes pinned production-binary native verification. The partial
  supplement and corrected command replay do not clear this primary blocker.
  Before claiming that verification, rebuild/freeze and verify the production
  executable after Cargo tests and retain a correctly pinned replay of the
  affected scenarios. No such replay was performed for this evidence correction.

The first primary runner started before the extra release cases were added.
Its original JSON deliberately retains the then-missing `/new` and `/tree`
real-Pi evidence blocker. The sequential supplementary run executes the new
command/lifecycle fixture plus native remove/re-add and rename/CLI fixtures;
its result is reported separately rather than rewriting the primary run.
A scripted pass is never used to overwrite a real-Pi/native failure. The runner
continues returning nonzero while these blockers remain; publishing or merging
this verification artifact is **not authorization to ship the application**.

### Supplement and corrected replay

The sequential supplement passed build, **5 runner CLI regressions**, native-030
(**remove/re-add and retained isolated-session discovery**) and native-033
(**rename surviving interactive real CLI reopen**). Its first native command
attempt failed on a **test expectation typo**: the warning correctly contains
`working folder: <path>`, while this new fixture expected `working folder.`.
The original failed attempt, exact fixture source/hash and AX observation are
retained in `supplement-evidence.tar.gz`. Only that literal was corrected; no
production behavior or acceptance criterion changed.

The corrected sequential run rebuilt the pinned source inputs and recorded the
same **build-time** app hash, then passed the entire native command/lifecycle
fixture (**36 observed stages**). This partial replay does not establish binary
equality with the primary native run or clear its runtime provenance blocker.
Observed command coverage: graphical
`/new`, `/resume`, `/session`, `/tree` navigation and cancellation; creation and
inspection of actual branching history; concurrent actual-Pi A/B runs; editable
inactive A draft with Enter blocked; Stop A preserving output/draft while B
continues; `/quit` from idle A, Stay Open, then Stop Runs and Quit with both owned
Pi children reaped. Both commands exited 0; the runner still exits **1** because
the run is partial and the inherited release blockers remain.

Across the three preserved runs: **44 command executions: 41 PASS / 3 FAIL**
(includes duplicate build/provenance checks). One failure is the corrected new
fixture typo; the two original failing command checks, inherited SPI-050
findings, and primary runtime provenance blocker remain open. These command
counts are observed outcomes, not counts of verified production-binary results.
No required scenario is declared passed merely because a related scripted check
passed.

Artifacts: [summary](evidence/spi051/summary.json),
[primary results](evidence/spi051/primary-results.json),
[supplement results](evidence/spi051/supplement-results.json),
[corrected command results](evidence/spi051/corrected-commands-results.json), and
[manifest with archive members/hashes](evidence/spi051/manifest.json).
The exact supplementary commands use the same runner/Pi/revision above with
`--only build runner-regressions native-030 native-033 native-commands`, followed
by a fresh empty evidence destination and `--only build native-commands` for the
corrected replay. The final runner includes all these cases in its default plan.

Recorded **build-time** app SHA-256 in all three runs:
`9f830b7b49f662da625c5143182c484ef8ed8254447707a18415beab25789d10`.
This is not a verified primary native runtime hash; executed-binary equality
across runs is unknown (`same_app_binary_across_runs: null` in the summary).
Pi CLI SHA-256: `e79626f2dd6f94aa45d30f3fa63cd84319a6eefcd150b353cfaf274366926774`.

**Next action:** review the corrected evidence PR; rebuild/freeze and verify the
production executable after Cargo tests, then retain a correctly pinned replay
of affected native scenarios before claiming production-binary verification.
Reconcile and rerun the failing legacy persistence assertions, capture the
SPI-021 directory delta, and resolve or obtain
an explicit product release decision for the existing accessibility gaps. This
verification card does not fix those behaviors, merge itself, close the issue,
mark the card Done, or authorize release.
