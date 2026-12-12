#!/usr/bin/env python3
"""SPI-050: production macOS keyboard + VoiceOver journey verification.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi050.py --actual-pi /tmp/spi045-scratch/pi-1.9/package/dist/bundle/cli.js --evidence-dir /tmp/spi050-native

Verification spike: exercise every landmark of the finished journey, record
expected-vs-observed per landmark, and LOG accessibility gaps as structured
findings (findings.json) instead of waiving them. Keyboard-blocked landmarks
are completed with labeled fallback clicks so the journey finishes. The
VoiceOver phase enables VO, repeats key landmarks, observes AXFocusedUIElement,
and guarantees VO is disabled in finally (plus a defensive exit callback).

Disposable profile + loopback spi035 provider + actual Pi 1.9. Only owned app/
provider processes and temporary state; no remote provider or personal state.
VoiceOver is the deliberate system-wide exception: this opt-in script enables
then disables it. Requires GUI, Accessibility, Automation and Screen Recording
permission. Do not interact with the keyboard/mouse while the script runs.
"""
import argparse
import contextlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from native_spi014 import wait_for
from native_spi022 import stop_owned_process

PROJECT = 'SPI050 project'
SEED = 'SPI050 seed'
SEED_QUESTION = 'SPI050 seed question'
SEED_ANSWER = 'SPI050 seed answer'
PROMPT = 'SPI050 journey prompt'
ANSWER = 'SPI050 journey answer'
VO_APP = '/System/Library/CoreServices/VoiceOver.app'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    actual_version = subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip()
    if not actual_version.startswith('1.9.'):
        parser.error(f'the existing session catalog requires Pi 1.9.x; got {actual_version}. '
                     'Pass --actual-pi pointing at a supported executable; this test does not install Pi.')
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    findings = []
    with tempfile.TemporaryDirectory(prefix='spi050-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', PROJECT]:
            (root / name).mkdir()
        project = root / PROJECT
        (project / 'sentinel.txt').write_text('SPI050 keep project unchanged\n')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': PROJECT, 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi035_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi050-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models-store.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi050-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': 'plain', 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        env = {'HOME': str(root / 'home'), 'PATH': str(root / 'bin'),
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'LANG': 'en_US.UTF-8'}
        # One external session seeds the resume flow (spi045 pattern) while the
        # loopback model is already released to finish.
        (root / 'finish').touch()
        (root / 'response.txt').write_text(SEED_ANSWER)
        seed = subprocess.run([str(args.actual_pi), '--print', '--name', SEED, SEED_QUESTION],
                              cwd=project, env=env, capture_output=True, timeout=90)
        assert seed.returncode == 0, seed.stderr.decode(errors='replace')
        source = next((root / 'agent/sessions').rglob('*.jsonl'))
        original = source.read_bytes()
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        keyboard = root / 'keyboard'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/spi050_keyboard.swift'), '-o', str(keyboard)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '1200'])
        processes.callback(stop_owned_process, sentinel)

        def vo_running():
            result = subprocess.run(['/usr/bin/pgrep', '-x', 'VoiceOver'], capture_output=True)
            if result.returncode not in (0, 1):
                raise RuntimeError('Cannot determine VoiceOver process state')
            return result.returncode == 0

        def vo_off():
            # Prefer clean quit; retry SIGTERM if needed. Do not SIGKILL or
            # change launchd settings. Check pgrep's exit status, not bytes
            # against a string (b'' != '' incorrectly reports a live process).
            for attempt in range(1, 5):
                if not vo_running():
                    return
                if attempt % 2:
                    subprocess.run(['osascript', '-e', 'tell application "VoiceOver" to quit'],
                                   capture_output=True, timeout=15)
                    signal = 'quit'
                else:
                    subprocess.run(['/usr/bin/pkill', '-x', 'VoiceOver'], capture_output=True)
                    signal = 'term'
                try:
                    wait_for(lambda: not vo_running(),
                             f'VoiceOver stopped via {signal} (attempt {attempt})', timeout=10)
                    return
                except AssertionError:
                    continue
            raise AssertionError('VoiceOver survived all disable attempts')

        # Defensive net: VoiceOver must never survive this script on any
        # exit path, including failures inside the VoiceOver phase.
        processes.callback(vo_off)
        log = processes.enter_context((args.evidence_dir / 'app.log').open('wb'))
        app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')], env=env, stdout=log, stderr=log)
        processes.callback(stop_owned_process, app)

        def action(op, arg=''):
            return subprocess.check_output([str(driver), str(app.pid), op, arg], text=True, timeout=15)

        def kbd(op, arg=''):
            return subprocess.check_output([str(keyboard), str(app.pid), op, arg], text=True, timeout=15)

        def save():
            (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))
            (args.evidence_dir / 'findings.json').write_text(json.dumps(findings, indent=2))

        def observe(stage, predicate):
            last = ''
            def probe():
                nonlocal last
                last = action('window-tree')
                return last if predicate(last) else None
            try:
                tree = wait_for(probe, stage, timeout=30)
            except AssertionError:
                observations.append({'stage': 'FAILED: ' + stage, 'tree': last})
                save()
                raise
            observations.append({'stage': stage, 'tree': tree})
            save()
            return tree

        def key(code, modifiers=''):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to key code {code}{modifiers}'],
                           check=True, capture_output=True, timeout=10)

        def text(value):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(value)}'],
                           check=True, capture_output=True, timeout=10)

        def draft(value):
            action('click', 'Message composer')
            subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down'],
                           check=True, capture_output=True, timeout=10)
            text(value)

        def screenshot(name):
            # Capture only the disposable app's window, not the user's desktop.
            subprocess.run(['/usr/sbin/screencapture', '-x', '-l', kbd('window-id').strip(),
                            str(args.evidence_dir / (name + '.png'))],
                           check=True, capture_output=True, timeout=15)

        def frontmost():
            # NSRunningApplication.activate is deprecated/ineffective on macOS
            # 14+; the osascript frontmost toggle is the reliable path.
            subprocess.run(['osascript', '-e',
                            'tell application "System Events" to set frontmost of process "simple-pi-ide" to true'],
                           check=True, capture_output=True, timeout=10)

        def record(landmark, expected, observed, gap, severity=None, keyboard_blocked=False,
                   fallback=None, note=None):
            entry = {'id': 'SPI050-' + landmark.lower().replace(' ', '-').replace('/', '-'),
                     'landmark': landmark, 'expected': expected, 'observed': observed, 'gap': gap,
                     'keyboard_blocked': keyboard_blocked, 'fallback': fallback}
            if severity:
                entry['severity'] = severity
            if note:
                entry['note'] = note
            findings.append(entry)
            save()
            return entry

        def blocked(landmark, label):
            observed = kbd('describe', label)
            gap = 'role=AXButton' not in observed
            record(landmark, 'AXButton role, tab stop, keyboard activation',
                   observed, gap, severity='major' if gap else None, keyboard_blocked=gap,
                   fallback=f'labeled click {json.dumps(label)}' if gap else None,
                   note='AXStaticText exposes no button role/tab stop: not keyboard reachable '
                        'and not announced as actionable by VoiceOver.' if gap else None)
            return gap

        observe('native window', lambda t: PROJECT in t)
        blocked('project row', PROJECT)
        action('click', PROJECT)
        blocked('New Chat', 'New Chat')
        action('click', 'New Chat')
        observe('chat ready with Pi defaults', lambda t: 'Next prompt model: spi050-local/plain' in t)
        composer = kbd('describe', 'Message composer')
        record('Message composer', 'AXTextArea with identifier chat.composer, tab stop',
               composer, 'role=AXTextArea' not in composer or 'chat.composer' not in composer)
        send = kbd('describe', 'Send')
        record('Send', 'AXButton role, tab stop, keyboard activation', send, 'role=AXButton' not in send)
        # Tab journey: the chooser opens from the composer, Escape dismisses it
        # with the slash intact, then Tab must move internal focus off the
        # composer (a second slash no longer reopens the chooser).
        draft('/')
        observe('slash chooser opens from composer', lambda t: 'Built-in commands' in t)
        key(125)
        observe('arrow moves chooser selection', lambda t: '/thinking · Thinking picker · selected' in t)
        screenshot('slash-selection')
        key(53)
        observe('Esc dismisses with slash intact', lambda t: 'Built-in commands' not in t and '\n/\n' in t)
        key(48)
        text('/')
        observe('Tab moved focus off composer', lambda t: 'Built-in commands' not in t)
        draft('/model')
        key(36)
        observe('slash selected by Enter', lambda t: 'Available models for next prompt' in t)
        key(36)
        observe('model command consumed without sending', lambda t: 'Write a message…' in t and
                'Available models for next prompt' not in t)
        record('slash command selection', 'Down changes selection; Enter opens and confirms /model',
               'Observed /thinking selected after Down; /model Enter opens picker and Enter consumes command', False)
        # Verify native text selection by replacing it with a single character.
        draft('SPI050 selection')
        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down'],
                       check=True, capture_output=True, timeout=10)
        screenshot('composer-selection')
        text('X')
        observe('keyboard selection replacement', lambda t: '\nX\n' in t and 'SPI050 selection' not in t)
        record('composer selection', 'Cmd-A selects all; typing replaces selection',
               'Selection screenshot captured; replacement produced exactly X', False)
        # Hold the real Pi run to observe Stop, stop via Escape, then complete
        # another turn to supply a real transcript link for the file-pane phase.
        (root / 'response.txt').write_text(ANSWER + ' sentinel.txt')
        (root / 'finish').unlink()
        draft(PROMPT)
        key(48)  # Composer -> Send, now enabled by a nonempty draft.
        screenshot('send-keyboard-focus')
        key(36)
        observe('actual Pi turn running with Stop', lambda t: ANSWER in t and '\nStop\n' in t)
        stop = kbd('describe', 'Stop')
        key(53)
        observe('Escape stops actual Pi run', lambda t: 'Run stopped.' in t and
                ANSWER in t and '\nStop\n' not in t)
        record('Stop', 'Escape stops the active Pi run; partial response retained',
               stop + '; Run stopped notice observed with partial answer retained', False)
        (root / 'finish').touch()
        draft(PROMPT + ' completed')
        key(48)
        key(36)
        observe('turn settled and Stop absent at idle', lambda t: 'Pi response complete.' in t and
                '\nStop\n' not in t and '\n' + PROMPT + ' completed\n' in t)
        link = kbd('describe', 'Open file: sentinel.txt')
        draft('')
        # The selection ribbon has three preceding stops: Inspect Pi choices,
        # thinking, model; then the final transcript link.
        for _ in range(4):
            key(48, ' using shift down')
        screenshot('file-link-keyboard-focus')
        bounds = json.loads(action('bounds-last', 'Open file: sentinel.txt'))
        viewport = json.loads(action('bounds', 'Chat transcript'))
        visible = (viewport[1] <= bounds[1] and
                   bounds[1] + bounds[3] <= viewport[1] + viewport[3])
        record('focused link visibility', 'Keyboard-focused final transcript link is within the viewport',
               f'last_link_bounds={bounds}; transcript_bounds={viewport}; visible={visible}',
               not visible, severity='major' if not visible else None,
               note='Four reverse tabs target the final link; Enter opens it below. '
                    'Window-only screenshot permits checking the visible focus cue.')
        key(36)
        tree = action('window-tree')
        opened_by_key = 'Read-only file pane' in tree
        record('file link / open pane', 'Labeled AXLink; four Shift-Tabs from composer then Enter opens file pane',
               link + f'; keyboard_opened={opened_by_key}', not opened_by_key or 'role=AXLink' not in link,
               severity='major' if not opened_by_key else None,
               fallback=None if opened_by_key else 'labeled click Open file: sentinel.txt',
               note='Visible Open file: prefix distinguishes the link without color alone.')
        if not opened_by_key:
            action('click', 'Open file: sentinel.txt')
        observe('file pane current contents', lambda t: 'Read-only file pane' in t and
                'SPI050 keep project unchanged' in t)
        screenshot('file-pane-focus')
        key(53)
        text('SPI050 returned composer')  # No click: Escape should restore focus.
        observe('Escape leaves file pane and returns to composer', lambda t:
                'Read-only file pane' not in t and '\nSPI050 returned composer\n' in t)
        record('leave file pane', 'Escape closes pane and restores composer keyboard focus',
               'Pane absent; typing without a click reached composer', False)
        # VoiceOver phase: enable, repeat key landmarks, observe the focused
        # element, and guarantee disablement in finally.
        vo = {}
        try:
            subprocess.run(['/usr/bin/open', VO_APP], check=True, capture_output=True, timeout=15)
            wait_for(vo_running, 'VoiceOver running', timeout=30)
            action('click', 'Message composer')  # Explicit pointer anchor, not VO success.
            vo['running_verified'] = vo_running()
            vo['focused'] = kbd('focus')
            key(48)
            vo['focused_after_tab'] = kbd('focus')
            # Actually attempt VO navigation/activation, rather than treating
            # an AX inventory as interaction coverage. Start each bounded probe
            # at the same pointer-anchored composer; navigate with VO keys only.
            # Never activate an unidentified cursor (could hit a destructive action).
            vo['landmarks'] = []
            for label, outcome in [
                    ('Message composer', 'typing reaches composer'),
                    ('Send', 'Pi response complete.'),
                    ('Open file: sentinel.txt', 'Read-only file pane'),
                    ('Resume Pi Session', 'Associated Pi sessions')]:
                draft('SPI050 VoiceOver probe' if label == 'Send' else '')
                steps = [{'setup': 'labeled pointer click composer; Cmd-A; replace draft'}]
                key(124, ' using {control down, option down}')  # VO-Right
                key(125, ' using {control down, option down, shift down}')  # VO-Shift-Down
                steps.append({'keys': 'VO-Right; VO-Shift-Down (interact)'})
                key(3, ' using {control down, option down}')  # VO-F (find landmark)
                text(label)
                key(36)
                steps.append({'keys': 'VO-F; type exact landmark label; Return', 'query': label})
                reached = False
                for index in range(12):
                    try:
                        cursor = subprocess.run(
                            ['osascript', '-e', 'tell application "VoiceOver" to get text under cursor of vo cursor'],
                            capture_output=True, text=True, timeout=3)
                    except subprocess.TimeoutExpired:
                        steps.append({'step': index, 'cursor_query_error': 'timed out after 3s',
                                      'ax_focus': kbd('focus')})
                        break  # Verification limit, not evidence that the control is inaccessible.
                    steps.append({'step': index, 'vo_cursor': cursor.stdout.strip(),
                                  'cursor_query_status': cursor.returncode,
                                  'cursor_query_error': cursor.stderr.strip(),
                                  'ax_focus': kbd('focus')})
                    if cursor.returncode != 0:
                        break
                    if cursor.returncode == 0 and label.lower() in cursor.stdout.lower():
                        reached = True
                        break
                    key(124, ' using {control down, option down}')
                activated = False
                if reached:
                    key(49, ' using {control down, option down}')  # VO-Space
                    steps.append({'keys': 'VO-Space (activate verified target)'})
                    if label == 'Message composer':
                        text('SPI050 VO composer marker')
                    def activated_target():
                        tree = action('window-tree')
                        if label == 'Message composer':
                            return '\nSPI050 VO composer marker\n' in tree
                        if label == 'Send':
                            return '\nSPI050 VoiceOver probe\n' in tree and outcome in tree
                        return outcome in tree
                    try:
                        wait_for(activated_target, 'VO activates ' + label, timeout=8)
                        activated = True
                    except AssertionError:
                        pass  # A spike logs an attempted failure; it must not waive it.
                tree = action('window-tree')
                cursor_limit = any(step.get('cursor_query_error') for step in steps)
                entry = record('VoiceOver ' + label,
                               'VO navigation reaches labeled control; VO-Space activates: ' + outcome,
                               {'running_verified': vo_running(), 'steps': steps,
                                'target_reached': reached, 'activation_observed': activated},
                               not activated, severity='major' if not activated and not cursor_limit else None,
                               keyboard_blocked=not activated,
                               note='VO-Right/VO-Shift-Down, VO-F exact-label search, then up to 12 cursor probes. '
                                    'No activation unless VO cursor identifies the target. '
                                    'An unsuccessful probe is a logged gap, not proof that every '
                                    'possible VoiceOver route is unavailable; cursor-query errors '
                                    'are verification limits, not product defects.')
                entry['gap_kind'] = ('verification limit' if cursor_limit else
                                     'interaction gap' if not activated else None)
                vo['landmarks'].append(entry['id'])
                observations.append({'stage': 'VoiceOver interaction: ' + label, 'tree': tree})
                save()
                if not reached or 'Read-only file pane' in tree or 'Associated Pi sessions' in tree:
                    key(53)  # Dismiss only the non-destructive overlay opened by the probe.
                if '\nStop\n' in action('window-tree'):
                    key(53)
            # Separately repeat real keyboard interaction paths while VO is
            # running. Do not equate these with successful VO-cursor navigation.
            draft('/model')  # Labeled pointer setup, then keys only for each path.
            key(36)
            observe('VO enabled: keyboard model picker opens', lambda t: 'Available models for next prompt' in t)
            key(36)
            observe('VO enabled: keyboard model choice consumed', lambda t:
                    'Available models for next prompt' not in t and 'Write a message…' in t)
            record('VoiceOver enabled slash selection', 'Enter opens /model and confirms picker while VO runs',
                   {'running_verified': vo_running(), 'picker_opened_and_consumed': True}, False)
            (root / 'finish').unlink()
            text('SPI050 VoiceOver keyboard turn')
            key(48)
            key(36)
            observe('VO enabled: keyboard Send starts turn', lambda t: ANSWER in t and '\nStop\n' in t)
            key(53)
            observe('VO enabled: Escape stops turn', lambda t: 'Run stopped.' in t and '\nStop\n' not in t)
            record('VoiceOver enabled Send and Stop', 'Tab/Enter sends; Escape stops with VO running',
                   {'running_verified': vo_running(), 'run_started_then_stopped': True}, False)
            (root / 'finish').touch()
            draft('')  # Pointer anchor disclosed, then keyboard link activation.
            for _ in range(4):
                key(48, ' using shift down')
            key(36)
            observe('VO enabled: keyboard file pane opens', lambda t:
                    'Read-only file pane' in t and 'SPI050 keep project unchanged' in t)
            key(53)
            text('SPI050 VO keyboard restored')
            observe('VO enabled: Escape restores composer', lambda t:
                    'Read-only file pane' not in t and '\nSPI050 VO keyboard restored\n' in t)
            record('VoiceOver enabled file pane', 'Four Shift-Tabs/Enter opens file; Escape restores composer',
                   {'running_verified': vo_running(), 'file_opened_and_composer_restored': True}, False)
            # No click: replace the just-typed composer marker with /resume.
            subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down'],
                           check=True, capture_output=True, timeout=10)
            text('/resume')
            key(36)
            observe('VO enabled: keyboard resume opens', lambda t: 'Associated Pi sessions' in t)
            key(53)
            observe('VO enabled: resume cancel closes chooser', lambda t: 'Associated Pi sessions' not in t)
            record('VoiceOver enabled resume', 'Keyboard /resume opens chooser; Escape cancels with VO running',
                   {'running_verified': vo_running(), 'chooser_opened_and_canceled': True}, False)
            text('SPI050 VO resume returned')  # No click: probe cancellation focus, do not assume it.
            tree = action('window-tree')
            restored = '\nSPI050 VO resume returned\n' in tree
            record('VoiceOver enabled resume cancel focus', 'After Escape, typing reaches the chat composer',
                   {'running_verified': vo_running(), 'typed_marker_in_composer': restored,
                    'ax_focus': kbd('focus')}, not restored, severity='major' if not restored else None,
                   note='Separate observed focus result; failure is logged, not fixed or treated as '
                        'a failed chooser dismissal. Composer is explicitly pointer-anchored below.')
            observations.append({'stage': 'VO enabled: resume cancel typing probe', 'tree': tree})
            save()
        except BaseException as e:
            vo['landmark_error'] = repr(e)
            raise
        finally:
            # Persist the phase result and guarantee disablement reporting
            # even when the landmarks or the disablement itself fail.
            disable_error = None
            try:
                vo_off()
            except AssertionError as e:
                disable_error = str(e)
            vo['disabled_verified'] = not vo_running()
            if disable_error:
                vo['disable_error'] = disable_error
            observations.append({'stage': 'VoiceOver phase', **vo})
            save()
            if disable_error:
                raise AssertionError('VoiceOver disablement failed: ' + disable_error)
        focused = vo.get('focused', '')
        focus_gap = not (focused.startswith('AXTextArea') and 'id=chat.composer' in focused)
        record('VoiceOver focus tracking', 'AXFocusedUIElement reports the focused control '
               '(AXTextArea chat.composer) while VoiceOver is active',
               focused, focus_gap, severity='critical' if focus_gap else None,
               note='With VoiceOver running, AXFocusedUIElement reports the window instead of the '
                    'composer. This prevents correct AX focus tracking; spoken announcements were '
                    'not recorded. A gpui/accesskit_macos bridge issue is suspected, not proven. '
                    'A fix belongs in a follow-up card, not here.'
               if focus_gap else
               'Focused element now reports the actual control; re-verify the bridge gap.',
               keyboard_blocked=False, fallback=None)
        # Resume flow (spi045 pattern): the seeded external session is listed,
        # handed off through the CLI-writer-closed confirm, and its history
        # becomes ready without altering the source bytes.
        # Existing /resume is the same user-facing opener, not a private
        # helper or pointer opener. Re-anchor the composer after the independent
        # VO probes; this setup click does not open the chooser.
        draft('')
        text('/resume')
        observe('resume slash command available', lambda t: '/resume · Resume session · selected' in t)
        key(36)
        observe('source is listed through keyboard resume command', lambda t:
                'Associated Pi sessions' in t and 'Open session ' + SEED in t)
        record('Resume Pi Session', 'Keyboard /resume then Enter opens associated-session chooser',
               'Pointer-anchored empty composer; then typed /resume, observed selected slash entry, '
               'pressed Enter; associated-session chooser and seed row observed (no opener click)', False,
               note='Uses the existing keyboard user-facing command. Sidebar button tab-order '
                    'reachability is not inferred from its role and is not claimed.')
        key(48)  # Chooser root -> associated-session list.
        key(119)  # Oldest (seed) session; the newer IDE turn sorts first.
        key(36)
        observe('source handoff', lambda t: 'CLI writer closed — Open session' in t and SEED in t)
        key(48)  # List -> CLI-writer-closed confirmation.
        key(36)
        observe('source history ready', lambda t: SEED_ANSWER in t and 'Next prompt model:' in t)
        record('resume session selection', 'Tab enters list; End/Enter selects seed; Tab/Enter confirms handoff',
               'Seed answer loaded through keyboard list and confirmation; source bytes verified below', False)
        # Delete-dialog flow (spi034 pattern): open the confirmation for the
        # open session, record its controls, then cancel. Nothing is deleted.
        action('click', 'Delete session')
        tree = observe('delete dialog confirmation', lambda t: 'Delete Pi session?' in t and SEED in t and
                       'both IDE and CLI history' in t)
        assert str(source) in tree, tree
        cancel = kbd('describe', 'Cancel deletion')
        confirm = kbd('describe', 'Move session to Trash')
        record('delete dialog controls', 'AXButton tab stops for confirm and cancel',
               f'cancel: {cancel}; confirm: {confirm}',
               'role=AXButton' not in cancel or 'role=AXButton' not in confirm)
        key(53)
        observe('cancel retains sidebar and history', lambda t: SEED in t and 'Delete Pi session?' not in t)
        record('cancel destructive dialog', 'Escape cancels without changing source history or Trash',
               'Dialog dismissed; sidebar/history retained and source bytes verified below', False)
        assert source.read_bytes() == original
        trash = Path.home() / '.Trash' / source.name
        assert not trash.exists(), 'canceled deletion must not trash the fixture history'
        # Remove Project (spi029 pattern): restart to the idle sidebar, then
        # remove the project through the labeled fallback click.
        action('close')
        app.wait(timeout=8)
        assert app.returncode == 0
        log2 = processes.enter_context((args.evidence_dir / 'app-2.log').open('wb'))
        app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')], env=env, stdout=log2, stderr=log2)
        processes.callback(stop_owned_process, app)
        observe('restart selects no chat', lambda t: 'No chat selected' in t and PROJECT in t)
        blocked('Remove Project', 'Remove Project')
        action('click', 'Remove Project')
        observe('project removed visibly', lambda t: 'No projects yet' in t)
        assert json.loads((state / 'projects.json').read_text()) == []
        # Add Project (spi029 picker pattern): readd through the native
        # NSOpenPanel Go-to-Folder keyboard flow with the app frontmost.
        blocked('Add Project', 'Add Project')
        frontmost()
        action('click', 'Add Project')
        subprocess.run(['osascript', '-e', 'tell application "System Events"', '-e', 'delay 0.5',
                        '-e', 'keystroke "g" using {command down, shift down}', '-e', 'delay 0.4',
                        '-e', f'keystroke {json.dumps(str(project))}', '-e', 'key code 36', '-e', 'delay 0.6',
                        '-e', 'key code 36', '-e', 'end tell'], check=True, capture_output=True, timeout=20)
        observe('project readded through native folder picker', lambda t: PROJECT in t and 'No projects yet' not in t)
        readded = json.loads((state / 'projects.json').read_text())
        assert len(readded) == 1 and readded[0]['path'] == str(project), readded
        action('close')
        app.wait(timeout=8)
        assert app.returncode == 0
        # Invariants: config, project, sentinel, and seed history untouched.
        assert all((root / 'agent' / name).read_bytes() == value for name, value in config.items())
        assert (project / 'sentinel.txt').read_text() == 'SPI050 keep project unchanged\n'
        assert sorted(p.name for p in project.iterdir()) == ['sentinel.txt']
        assert source.read_bytes() == original
        assert sentinel.poll() is None
        assert not trash.exists()
        observations.append({'stage': 'PASS', 'pi': actual_version, 'landmarks': len(findings),
                             'gaps': sum(1 for f in findings if f['gap']),
                             'voiceover_disabled_verified': vo.get('disabled_verified', False),
                             'config_and_project_unchanged': True,
                             'limits': 'Exit 0 means the verification completed, NOT accessibility passed. '
                                       'Screenshots require human visual review; spoken VoiceOver output '
                                       'is not captured. Sidebar clicks and opening Delete dialog '
                                       'are labeled pointer setup, not an all-keyboard success. '
                                       'Verification spike: gaps are logged, not waived; the focus '
                                       'tracking and AXStaticText gaps belong in follow-up cards. '
                                       'Loopback model; no remote provider.'})
        save()
        print(f'PASS SPI050 keyboard/VoiceOver journey; landmarks={len(findings)} '
              f'gaps={sum(1 for f in findings if f["gap"])}; evidence {args.evidence_dir}')


if __name__ == '__main__':
    main()