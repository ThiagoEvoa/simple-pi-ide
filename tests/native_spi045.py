#!/usr/bin/env python3
"""SPI-045 production macOS UI + actual Pi, disposable profile/loopback model.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi045.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi045-native
# Delayed successful fork / uncertain binding outcome during Quit:
# add --quit-during-fork verified (or unconfirmed) with a separate evidence dir.
# Escape regression: --dismiss-pending-fork [--quit-during-fork unconfirmed].

Physical slash/selector/send actions, native accessibility, actual session files
and provider-delivered effects. Only owned processes/temporary state; no remote
provider, personal sessions, or VoiceOver claim. Evidence saved incrementally.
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--fork-input', choices=['arrows', 'tab-enter', 'tab-space'], default='tab-enter',
                        help='how to select and confirm Row 2 (default: Tab twice, Enter)')
    parser.add_argument('--quit-during-fork', choices=['verified', 'unconfirmed', 'unconfirmed-before-stop'],
                        help='hold a post-effect fork, then request Quit; optionally obstruct binding')
    parser.add_argument('--dismiss-pending-fork', action='store_true',
                        help='Escape during a held fork; assert recovery with or without Quit')
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    if args.dismiss_pending_fork and args.quit_during_fork == 'verified':
        parser.error('--dismiss-pending-fork exercises uncertain outcomes only')
    delayed = args.quit_during_fork or ('unconfirmed-no-quit' if args.dismiss_pending_fork else None)
    actual_version = subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip()
    if not actual_version.startswith('1.9.'):
        parser.error(f'the existing session catalog requires Pi 1.9.x; got {actual_version}. '
                     'Pass --actual-pi pointing at a supported executable; this test does not install Pi.')
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi045-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'sentinel.txt').write_text('SPI045 keep project unchanged\n')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI045 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi035_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi045-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models-store.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi045-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': 'plain', 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        env = {'HOME': str(root / 'home'), 'PATH': str(root / 'bin'),
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'LANG': 'en_US.UTF-8'}
        (root / 'finish').touch()
        (root / 'response.txt').write_text('SPI045 first answer')
        seed = subprocess.run([str(args.actual_pi), '--print', '--name', 'SPI045 source',
                               'SPI045 first question'], cwd=project, env=env, capture_output=True, timeout=90)
        assert seed.returncode == 0, seed.stderr.decode(errors='replace')
        source = next((root / 'agent/sessions').rglob('*.jsonl'))
        (root / 'response.txt').write_text('SPI045 second answer')
        seed = subprocess.run([str(args.actual_pi), '--print', '--session', str(source),
                               'SPI045 second question'], cwd=project, env=env, capture_output=True, timeout=90)
        assert seed.returncode == 0, seed.stderr.decode(errors='replace')
        original = source.read_bytes()
        source_header = json.loads(original.splitlines()[0])
        if delayed:
            # Actual Pi persists the distinct fork before its session_start
            # extension returns. This controls the external boundary, never
            # session-history bytes or the IDE's production completion path.
            extensions = root / 'agent/extensions'
            extensions.mkdir()
            (extensions / 'slow-fork.js').write_text(
                "import fs from 'node:fs'; export default function(pi) { pi.on('session_start', async e => { "
                "if (e.reason !== 'fork') return; " +
                f"fs.writeFileSync({json.dumps(str(root / 'fork-pending'))}, 'pending'); " +
                f"while (!fs.existsSync({json.dumps(str(root / 'release-fork'))})) " +
                "await new Promise(r=>setTimeout(r,50)); }); }")
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '1200'])
        processes.callback(stop_owned_process, sentinel)
        log = processes.enter_context((args.evidence_dir / 'app.log').open('wb'))
        app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')], env=env, stdout=log, stderr=log)
        processes.callback(stop_owned_process, app)

        def action(op, arg=''):
            return subprocess.check_output([str(driver), str(app.pid), op, arg], text=True, timeout=15)

        def save():
            (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))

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

        def key(code):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to key code {code}'],
                           check=True, capture_output=True, timeout=10)

        def draft(text):
            action('click', 'Message composer')
            subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down'],
                           check=True, capture_output=True, timeout=10)
            subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(text)}'],
                           check=True, capture_output=True, timeout=10)

        def slash(text):
            draft(text)
            observe(text + ' offered', lambda t: 'Built-in commands' in t)
            key(36)

        def sessions():
            return sorted((root / 'agent/sessions').rglob('*.jsonl'))

        def invariant():
            assert not list(state.joinpath('worktrees').glob('*/context.json'))
            assert (state / 'projects.json').read_bytes() == projects
            assert (project / 'sentinel.txt').read_text() == 'SPI045 keep project unchanged\n'
            assert sorted(p.name for p in project.iterdir()) == ['sentinel.txt']
            assert sentinel.poll() is None
            assert all((root / 'agent' / name).read_bytes() == value for name, value in config.items())

        observe('native window', lambda t: 'SPI045 project' in t)
        action('click', 'SPI045 project')
        action('click', 'Resume Pi Session')
        observe('source is listed', lambda t: 'Open session SPI045 source' in t)
        action('click', 'Open session SPI045 source')
        observe('source handoff', lambda t: 'CLI writer closed — Open session' in t)
        action('click', 'CLI writer closed — Open session')
        observe('source history ready', lambda t: 'SPI045 second answer' in t and 'Next prompt model:' in t)
        if delayed:
            # A completed run leaves completed_pi=true: it must not stand in
            # for the pending fork's own reconciliation result.
            draft('SPI045 completed turn before delayed fork')
            action('click', 'Send')
            observe('source run completed before fork', lambda t: 'Pi response complete.' in t)
            before_fork = source.read_bytes()
            if delayed.startswith('unconfirmed'):
                # Obstruct real IDE persistence, not a mock of binding.
                (state / 'session-associations').rename(state / 'source-associations')
                (state / 'session-associations').write_text('external obstruction')
            slash('/fork')
            observe('fork selector ready', lambda t: 'Row 2: fork point.' in t)
            key(48)
            key(48)
            key(36)
            wait_for(lambda: (root / 'fork-pending').exists(), 'extension holds post-effect fork')
            assert len(sessions()) == 2
            fork = next(p for p in sessions() if p != source)
            fork_before = fork.read_bytes()
            header = json.loads(fork_before.splitlines()[0])
            association = state / 'session-associations' / (header['id'] + '.json')
            assert not association.exists()
            observe('fork visibly pending', lambda t: 'Forking through Pi' in t)
            if args.dismiss_pending_fork:
                key(53)
                observe('pending selector dismissed with Escape', lambda t:
                        'Forking through Pi' not in t and 'Fork from selected message' not in t)
            if args.quit_during_fork:
                action('close')
                observe('quit guard appears', lambda t: 'Quit Simple Pi IDE?' in t)
                settled_before_stop = args.quit_during_fork == 'unconfirmed-before-stop'
                if settled_before_stop:
                    (root / 'release-fork').touch()
                    observe('fork settles behind quit guard', lambda t: 'Pi returned a fork result.' in t)
                action('click', 'Stop Runs and Quit')
                if not settled_before_stop:
                    # No exit while Pi's post-effect acknowledgement is held.
                    try:
                        app.wait(timeout=1)
                    except subprocess.TimeoutExpired:
                        pass
                    else:
                        raise AssertionError('Quit bypassed pending fork verification/binding')
                    observe('quit waits for fork reconciliation', lambda t: 'waiting for Pi to finish the fork' in t)
                    assert source.read_bytes() == before_fork
                    assert not association.exists()
                    (root / 'release-fork').touch()
            else:
                (root / 'release-fork').touch()
            if args.quit_during_fork == 'verified':
                app.wait(timeout=30)
                assert app.returncode == 0
                binding = json.loads(association.read_text())
                assert binding['session_id'] == header['id'] != source_header['id']
                assert binding['session_file'] == str(fork)
                assert binding['project_path'] == binding['effective_cwd'] == header['cwd'] == str(project)
                (args.evidence_dir / 'fork-association.json').write_text(json.dumps(binding, indent=2))
                assert b'SPI045 first answer' in fork_before
                assert b'SPI045 second question' not in fork_before
            else:
                if args.quit_during_fork:
                    observe('unconfirmed fork blocks quit', lambda t: 'Could not confirm the fork' in t)
                    assert app.poll() is None
                    action('click', 'Stay Open')
                observe('uncertain-result recovery notice retained', lambda t:
                        'Pi may have created a new session. This connection was closed' in t)
                assert not association.exists()
                if args.dismiss_pending_fork:
                    observe('closed connection replaces stale completion guidance', lambda t:
                            'Pi response complete.' not in t and
                            'Send unavailable: this connection was closed.' in t)
                    draft('SPI045 uncertain fork must not send')
                    action('click', 'Send')
                    observe('recovery persists after blocked Send', lambda t:
                            'inspect saved sessions and reopen the intended one before continuing' in t)
                    assert len(sessions()) == 2
                    assert app.poll() is None
            assert source.read_bytes() == before_fork
            assert fork.read_bytes() == fork_before
            invariant()
            observations.append({'stage': 'PASS delayed fork recovery: ' + delayed,
                                 'source_unchanged': True, 'fork_unchanged': True,
                                 'binding_verified_before_exit': args.quit_during_fork == 'verified',
                                 'uncertain_result_kept_open': delayed.startswith('unconfirmed')})
            save()
            (args.evidence_dir / 'source-before-fork.jsonl').write_bytes(before_fork)
            (args.evidence_dir / 'fork-after.jsonl').write_bytes(fork_before)
            print('PASS SPI-045 delayed fork recovery: ' + delayed +
                  (' (selector dismissed)' if args.dismiss_pending_fork else ''))
            return
        slash('/fork')
        observe('actual Pi fork points', lambda t: 'Row 1: fork point. SPI045 first question' in t and
                'Row 2: fork point. SPI045 second question' in t)
        key(125)
        key(53)
        observe('cancel returns to source', lambda t: 'Fork session\n' not in t and 'SPI045 second answer' in t)
        assert sessions() == [source]
        assert source.read_bytes() == original
        invariant()
        slash('/fork')
        observe('fork selector reopened', lambda t: 'Row 2: fork point. SPI045 second question' in t)
        if args.fork_input == 'arrows':
            key(125)
        else:
            # Focus Row 2 without a pointer click or cursor movement: regression
            # for activating a tabbable row while the dialog cursor is Row 1.
            key(48)
            key(48)
        key(49 if args.fork_input == 'tab-space' else 36)
        observe('confirmed fork closes selector via ' + args.fork_input,
                lambda t: 'Row 1: fork point.' not in t and 'Message composer' in t)
        observe('fork displays only its retained history', lambda t: 'SPI045 first answer' in t and
                'SPI045 second question' not in t and 'SPI045 second answer' not in t)
        wait_for(lambda: len(sessions()) == 2, 'distinct persisted fork')
        fork = next(p for p in sessions() if p != source)
        fork_before_send = fork.read_bytes()
        fork_header = json.loads(fork_before_send.splitlines()[0])
        assert fork_header['id'] != source_header['id']
        assert fork_header['cwd'] == source_header['cwd'] == str(project)
        assert fork_header['parentSession'] == str(source)
        assert b'SPI045 first question' in fork_before_send and b'SPI045 first answer' in fork_before_send
        assert b'SPI045 second question' not in fork_before_send and b'SPI045 second answer' not in fork_before_send
        assert source.read_bytes() == original
        binding = json.loads((state / 'session-associations' / (fork_header['id'] + '.json')).read_text())
        assert binding['project_path'] == binding['effective_cwd'] == str(project)
        assert binding['session_file'] == str(fork)
        slash('/session')
        observe('UI holds fork identity', lambda t: f"Session ID: {fork_header['id']}" in t and str(fork) in t)
        key(53)
        slash('/name')
        observe('fork rename dialog', lambda t: 'Rename Pi session' in t)
        # The rename field owns focus; use physical select-all/type there.
        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down'], check=True)
        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "SPI045 fork"'], check=True)
        key(36)
        observe('fork stays under original project/cwd', lambda t: 'SPI045 fork in SPI045 project' in t and
                f'Effective working path: {project}' in t)
        assert source.read_bytes() == original
        fork_before_run = fork.read_bytes()
        invariant()
        # Open the untouched source as a separate session, then hold its model
        # response. Attempting to Send the fork must warn before any append.
        action('click', 'Resume Pi Session')
        observe('original remains independently resumable', lambda t: 'Open session SPI045 source' in t)
        action('click', 'Open session SPI045 source')
        observe('original second handoff', lambda t: 'CLI writer closed — Open session' in t)
        action('click', 'CLI writer closed — Open session')
        observe('original history reopened', lambda t: 'SPI045 second answer' in t and 'Message composer' in t)
        (root / 'finish').unlink()
        (root / 'stream.ready').unlink(missing_ok=True)
        (root / 'response.txt').write_text('SPI045 held source response')
        draft('SPI045 running source')
        action('click', 'Send')
        observe('source actually running', lambda t: 'SPI045 held source response' in t and 'Running' in t)
        action('click', 'SPI045 fork in SPI045 project')
        draft('SPI045 blocked fork continuation')
        action('click', 'Send')
        observe('shared-folder warning before fork run', lambda t: 'Another IDE run is active in this working folder:' in t and
                str(project) in t and 'Continue with the captured message' in t)
        assert fork.read_bytes() == fork_before_run
        action('click', 'Cancel')
        observe('warning cancellation keeps fork draft', lambda t: 'SPI045 blocked fork continuation' in t and
                'Another IDE run is active' not in t)
        slash('/fork')
        observe('fork selector while source is running', lambda t: 'Row 1: fork point.' in t)
        key(36)
        observe('shared-folder warning before another fork', lambda t: 'Continue with the fork' in t and
                'Another IDE run is active in this working folder:' in t)
        key(36)
        assert len(sessions()) == 2
        action('click', 'Cancel')
        key(53)
        assert fork.read_bytes() == fork_before_run
        (root / 'finish').touch()
        observe('source settles independently', lambda t: 'Running · SPI045 source' not in t)
        draft('SPI045 fork continuation after source settled')
        (root / 'response.txt').write_text('SPI045 fork completed')
        source_after_run = source.read_bytes()
        action('click', 'Send')
        observe('fork runs after guard release', lambda t: 'SPI045 fork completed' in t and 'Pi response complete.' in t)
        assert source.read_bytes() == source_after_run
        assert b'SPI045 fork continuation after source settled' in fork.read_bytes()
        bindings = [json.loads(p.read_text()) for p in (state / 'session-associations').glob('*.json')]
        fork_binding = next(b for b in bindings if b['session_id'] == fork_header['id'])
        assert fork_binding['project_path'] == fork_binding['effective_cwd'] == str(project)
        assert fork_binding['session_file'] == str(fork)
        invariant()
        observations.append({'stage': 'PASS external assertions', 'actual_pi': actual_version,
            'fork_input': args.fork_input,
            'source_id': source_header['id'],
            'fork_id': fork_header['id'], 'cwd': str(project), 'no_new_worktree': True,
            'source_unchanged_by_fork': True, 'guard_cancel_no_fork_append': True})
        for name, data in [('source-before.jsonl', original), ('fork-before-send.jsonl', fork_before_send),
                           ('source-after.jsonl', source.read_bytes()), ('fork-after.jsonl', fork.read_bytes())]:
            (args.evidence_dir / name).write_bytes(data)
        save()
        action('close')
        app.wait(timeout=15)
        assert app.returncode == 0
        print(json.dumps({'result': 'PASS', 'stages': len(observations), 'evidence': str(args.evidence_dir)}))


if __name__ == '__main__':
    main()
