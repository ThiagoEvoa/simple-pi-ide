#!/usr/bin/env python3
"""SPI-030 actual macOS/Pi UI: project-scoped CLI and saved IDE session listing.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi030.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi030-actual
Add --shared to cover a non-Git project. Default is a nested Git project.
Uses a disposable Pi profile and loopback model; requires GUI/Accessibility.
Uses real UUID/custom-ID Pi CLI sessions, IDE Send, Resume/Cancel and native remove/readd.
Custom stores also contain an unrelated custom-ID session that must not block listing.
Opening/resuming a listed session remains out of scope (SPI-031).
"""
import argparse
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from native_spi014 import alive, wait_for
from native_spi022 import stop_owned_process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path, required=True)
    parser.add_argument('--shared', action='store_true')
    parser.add_argument('--custom-store', choices=['environment', 'settings'])
    parser.add_argument('--check-cancellation', action='store_true',
                        help='Also exercise loading focus and cancellation/close with a scripted stalled Node boundary')
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='spi030-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'repository/nested-project']:
            (root / name).mkdir(parents=True)
        project = root / 'repository/nested-project'
        session_store = (root / 'home/custom-session-store' if args.custom_store == 'environment'
                         else root / 'custom-session-store' if args.custom_store else root / 'agent/sessions')
        marker = 'SPI030 disposable content'
        (project / 'marker.txt').write_text(marker)
        if not args.shared:
            def git(*argv):
                return subprocess.check_output(['/usr/bin/git', '-C', str(root / 'repository'), *argv], text=True).strip()
            git('init', '-b', 'fixture')
            git('add', '.')
            git('-c', 'user.name=SPI030 fixture', '-c', 'user.email=fixture@example.invalid',
                '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([{'name': project.name, 'path': str(project)}]))
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        node = Path(shutil.which('node')).resolve(strict=True)
        if args.check_cancellation:
            # Transparent for all normal Pi/SDK calls; only an explicit fixture
            # marker stalls the owned helper. No installed executable is edited.
            (root / 'bin/node').write_text(f"""#!/usr/bin/python3
import os, sys, time
from pathlib import Path
if '--eval' in sys.argv and Path({str(root / 'stall-helper')!r}).exists():
    Path({str(root / 'helper.pid')!r}).write_text(str(os.getpid()))
    deadline = time.monotonic() + 120
    while Path({str(root / 'stall-helper')!r}).exists() and time.monotonic() < deadline:
        time.sleep(0.01)
os.execv({str(node)!r}, [{str(node)!r}, *sys.argv[1:]])
""")
            (root / 'bin/node').chmod(0o755)
        else:
            (root / 'bin/node').symlink_to(node)
        # Keep the actual Pi run active while exercising nested modal returns.
        # Only the disposable loopback model is gated; Pi/SDK remain real.
        gate = root / 'provider-gate'
        gate.touch()
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi015_provider.py'),
                                     'marker.txt', str(gate), '600'],
                                    stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi030-local', 'defaultModel': 'fixture-reader', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False},
            **({'sessionDir': str(session_store)} if args.custom_store == 'settings' else {})}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi030-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [{'id': 'fixture-reader', 'reasoning': False,
                'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir()}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '1200'])
        processes.callback(stop_owned_process, sentinel)
        observations = []
        env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
               'PI_CODING_AGENT_DIR': str(root / 'agent')}
        if args.custom_store == 'environment':
            env['PI_CODING_AGENT_SESSION_DIR'] = '~/custom-session-store'
        app = None

        def save():
            (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))

        def start():
            nonlocal app
            log = processes.enter_context((args.evidence_dir / f'app-{len(observations)}.log').open('wb'))
            app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')], env=env, stdout=log, stderr=log)
            processes.callback(stop_owned_process, app)

        def action(op, arg=''):
            return subprocess.check_output([str(driver), str(app.pid), op, arg], text=True)

        def observe(stage, predicate):
            last = ''
            def probe():
                nonlocal last
                last = action('window-tree')
                return last if predicate(last) else None
            try:
                result = wait_for(probe, stage, timeout=30)
            except AssertionError:
                observations.append({'stage': 'FAILED: ' + stage, 'tree': last})
                save()
                raise
            observations.append({'stage': stage, 'tree': result})
            save()
            return result

        def close():
            action('close')
            app.wait(timeout=8)
            assert app.returncode == 0

        cli_histories = {}

        def check_list(stage):
            action('click', project.name)
            action('click', 'Resume Pi Session')
            tree = observe(stage, lambda t: binding['session_id'] in t and 'SPI030 CLI A' in t
                           and 'SPI030 Custom CLI A' in t)
            assert 'SPI030 CLI B' not in tree and cli_b['id'] not in tree, tree
            assert 'SPI030 Custom CLI B' not in tree and custom_b['id'] not in tree, tree
            assert cli_a['id'] in tree and custom_a['id'] in tree, tree
            assert f'Working folder: {project}' in tree, tree
            assert 'Could not list Pi sessions' not in tree, tree
            assert f"Working folder: {cwd}" in tree, tree
            assert 'Saved IDE association' in tree
            assert tree.count('Session: ') == 3, tree
            action('click', 'Cancel')
            after = observe(stage + ' cancel without imports', lambda t: 'Resume Pi Session' in t
                            and 'Project: ' not in t)
            assert 'SPI030 CLI A' not in after and 'SPI030 CLI B' not in after
            assert 'SPI030 Custom CLI A' not in after and 'SPI030 Custom CLI B' not in after
            assert 'Chat 2' not in after

        def check_retained(stage):
            for path, data in cli_histories.items():
                assert path.read_bytes() == data, 'CLI history changed during listing/removal'
            assert (project / 'marker.txt').read_text() == marker
            assert cwd.is_dir() and (cwd / 'marker.txt').read_text() == marker
            assert record_path.read_bytes() == binding_bytes
            assert session_file.read_bytes() == history_bytes
            assert all((root / 'agent' / key).read_bytes() == value for key, value in config.items())
            assert sentinel.poll() is None
            observations.append({'stage': stage, 'binding': binding, 'history_unchanged': True})
            save()

        def keys(*codes):
            # Native keyboard events, sent only while our disposable app is active.
            script = ['osascript', '-e', 'tell application "System Events"']
            for code in codes:
                script += ['-e', f'key code {code}', '-e', 'delay 0.2']
            subprocess.run([*script, '-e', 'end tell'], check=True, capture_output=True)

        def dismiss_chooser(stage, dismiss, failed=False):
            if dismiss == 'Escape':
                keys(53)
            elif failed:
                keys(48, 48, 48, 36)  # list, Retry, Cancel, Enter
            else:
                keys(48, 48, 36)  # list, Cancel, Enter
            after = observe(stage + ' dismissed without pointer',
                            lambda t: 'Project: ' not in t and 'Resume Pi Session' in t)
            assert 'SPI030 CLI A' not in after and 'SPI030 CLI B' not in after
            assert 'SPI030 Custom CLI A' not in after and 'SPI030 Custom CLI B' not in after
            assert 'Chat 2' not in after
            return after

        start()
        observe('production window', lambda t: project.name in t)
        action('click', project.name)
        for dismiss in ['Escape', 'keyboard Cancel']:
            action('click', 'Resume Pi Session')
            observe('actual SDK empty state / ' + dismiss,
                    lambda t: 'No Pi sessions associated with this project.' in t)
            assert not session_store.exists(), 'empty enumeration must not create a store'
            dismiss_chooser('initial empty / ' + dismiss, dismiss)
        other = root / 'folder-b'
        other.mkdir()
        (other / 'marker.txt').write_text('SPI030 CLI B content')

        def create_cli(folder, name, session_id=None):
            before = set(session_store.rglob('*.jsonl'))
            result = subprocess.run([str(args.actual_pi), '--print', '--name', name,
                                     *(['--session-id', session_id] if session_id else []), 'Read marker.txt'],
                                    cwd=folder, env=env, capture_output=True, timeout=90)
            (args.evidence_dir / (name.replace(' ', '-') + '.log')).write_bytes(result.stdout + result.stderr)
            assert result.returncode == 0, 'disposable Pi CLI failed; see evidence'
            added = set(session_store.rglob('*.jsonl')) - before
            assert len(added) == 1, added
            path = added.pop()
            data = path.read_bytes()
            header = json.loads(data.splitlines()[0])
            assert header['cwd'] == str(folder)
            if session_id:
                assert header['id'] == session_id
            observations.append({'stage': 'actual CLI-created history', 'header': header})
            save()
            cli_histories[path] = data
            return header

        cli_a = create_cli(project, 'SPI030 CLI A')
        cli_b = create_cli(other, 'SPI030 CLI B')
        custom_a = create_cli(project, 'SPI030 Custom CLI A', 'spi030-Custom.id_1')
        custom_b = create_cli(other, 'SPI030 Custom CLI B', 'spi030-unrelated-id')
        action('click', 'Resume Pi Session')
        tree = observe('actual UUID/custom CLI A listed without unrelated UUID/custom CLI B',
                       lambda t: 'SPI030 CLI A' in t and 'SPI030 Custom CLI A' in t)
        assert cli_a['id'] in tree and cli_b['id'] not in tree and 'SPI030 CLI B' not in tree
        assert custom_a['id'] in tree and custom_b['id'] not in tree and 'SPI030 Custom CLI B' not in tree
        assert 'Could not list Pi sessions' not in tree
        assert tree.count('Session: ') == 2, tree
        action('click', 'Cancel')
        tree = observe('cancel CLI listing without sidebar import', lambda t: 'No chat selected' in t)
        assert 'SPI030 CLI A' not in tree and 'SPI030 Custom CLI A' not in tree and 'Unsent chat' not in tree
        action('click', 'New Chat')
        tree = observe('prepared working context and Pi defaults', lambda t:
                       'Next prompt model: spi030-local/fixture-reader' in t and
                       ('Shared · isolation unavailable' if args.shared else '\nIsolated\n') in t)
        cwd = Path(next(line.removeprefix('Effective working path: ') for line in tree.splitlines()
                        if line.startswith('Effective working path: ')))
        assert cwd == project if args.shared else cwd != project and cwd.name == project.name
        assert not (state / 'session-associations').exists(), 'preview must not bind or save a session'
        assert len(list(session_store.rglob('*.jsonl'))) == 4, 'preview must not save history'
        action('click', 'Message composer')
        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "Read marker.txt"'],
                       check=True, capture_output=True)
        observe('editable draft', lambda t: 'Read marker.txt' in t)
        gate.unlink()
        gate.with_suffix('.ready').unlink(missing_ok=True)
        action('click', 'Send')
        wait_for(lambda: gate.with_suffix('.ready').exists(), 'actual Pi model response held')
        paths = list((state / 'session-associations').glob('*.json'))
        assert len(paths) == 1, paths
        record_path = paths[0]
        binding_bytes = record_path.read_bytes()
        binding = json.loads(binding_bytes)

        def show_chooser(stage, mode):
            failed = mode == 'initial error' or 'repeated failure' in mode
            retry = 'Retry' in mode
            if failed or retry:
                record_path.write_text('{}')
            else:
                record_path.write_bytes(binding_bytes)
            action('click', 'Resume Pi Session')
            observe(stage + ' opened', lambda t: 'Could not list Pi sessions' in t
                    if failed or retry else binding['session_id'] in t)
            if retry:
                if not failed:
                    record_path.write_bytes(binding_bytes)
                if mode.startswith('keyboard'):
                    keys(48, 48, 36)
                else:
                    action('click', 'Retry listing')
                observe(stage + ' retried', lambda t: 'Could not list Pi sessions' in t
                        if failed else binding['session_id'] in t)
            return failed

        # All creation/replacement paths must own focus even before a quit guard.
        modes = ['initial list', 'initial error', 'mouse Retry recovery',
                 'mouse Retry repeated failure', 'keyboard Retry recovery',
                 'keyboard Retry repeated failure']
        for mode in modes:
            for dismiss in ['Escape', 'keyboard Cancel']:
                stage = mode + ' during active run / ' + dismiss
                failed = show_chooser(stage, mode)
                after = dismiss_chooser(stage, dismiss, failed)
                assert 'Running…' in after, 'chooser dismissal must not stop Pi'

        # Native Close is the reported trigger. Cover every chooser path with
        # pointer, keyboard-Enter and Escape returns, and both dismiss actions.
        # The other native/menu/keyboard quit entries share the same guard;
        # cover each too, including Space activation of Stay Open.
        cases = [('close', mode, stay, dismiss)
                 for mode in modes
                 for stay in ['pointer', 'keyboard Enter', 'Escape']
                 for dismiss in ['Escape', 'keyboard Cancel']]
        cases += [(entry, mode, 'keyboard Space', dismiss)
                  for entry in ['cmd-q', 'cmd-w', 'menu', 'terminate']
                  for mode in ['initial list', 'initial error']
                  for dismiss in ['Escape', 'keyboard Cancel']]
        for entry, mode, stay, dismiss in cases:
            stage = f'{entry} / {mode} / Stay Open {stay} / {dismiss}'
            failed = show_chooser(stage, mode)
            if entry in ['close', 'terminate']:
                action(entry)
            elif entry == 'menu':
                subprocess.run(['osascript', '-e', f'tell application "System Events" to tell first process whose unix id is {app.pid} to click menu item "Quit Simple Pi IDE" of menu 1 of menu bar item 2 of menu bar 1'],
                               check=True, capture_output=True)
            else:
                subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke "{entry[-1]}" using command down'],
                               check=True, capture_output=True)
            observe(stage + ' quit guard', lambda t: 'Stay Open' in t and 'Project: ' not in t)
            if entry == 'close':
                action('close')  # a repeated quit request must retain the modal
                observe(stage + ' repeated close guarded', lambda t: 'Stay Open' in t)
            if stay == 'pointer':
                action('click', 'Stay Open')
            elif stay == 'Escape':
                keys(53)
            else:
                keys(48, 49 if stay == 'keyboard Space' else 36)
            observe(stage + ' chooser restored', lambda t: 'Could not list Pi sessions' in t
                    if failed else binding['session_id'] in t)
            after = dismiss_chooser(stage, dismiss, failed)
            assert 'Running…' in after, 'Stay Open/dismissal must not abort the held run'
            assert app.poll() is None and sentinel.poll() is None
        record_path.write_bytes(binding_bytes)
        if args.check_cancellation:
            # Explicit scripted delay only at the external Node launch seam;
            # released enumeration still executes the real installed Pi SDK.
            for result_under_quit in [False, True]:
                for stay in ['pointer', 'Escape']:
                    for dismiss in ['Escape', 'keyboard Cancel']:
                        stage = f'loading / result under Quit={result_under_quit} / Stay Open {stay} / {dismiss}'
                        (root / 'stall-helper').touch()
                        (root / 'helper.pid').unlink(missing_ok=True)
                        action('click', 'Resume Pi Session')
                        child = int(wait_for(lambda: (root / 'helper.pid').read_text()
                                             if (root / 'helper.pid').exists() else None, 'held SDK helper'))
                        observe(stage + ' opened', lambda t: 'Listing Pi sessions…' in t)
                        action('close')
                        observe(stage + ' quit guard', lambda t: 'Stay Open' in t)
                        if result_under_quit:
                            (root / 'stall-helper').unlink()
                            wait_for(lambda: not alive(child), 'actual SDK enumeration finishes under Quit')
                            # Read-only result notification must not steal Quit focus.
                            observe(stage + ' result keeps Quit visible', lambda t: 'Stay Open' in t)
                        if stay == 'pointer':
                            action('click', 'Stay Open')
                        else:
                            keys(53)
                        observe(stage + ' restored', lambda t: binding['session_id'] in t
                                if result_under_quit else 'Listing Pi sessions…' in t)
                        after = dismiss_chooser(stage, dismiss)
                        assert 'Running…' in after and sentinel.poll() is None
                        wait_for(lambda: not alive(child), 'dismissal reaps only owned listing helper')
                        (root / 'stall-helper').unlink(missing_ok=True)
        gate.touch()
        observe('actual Pi read and settled reply', lambda t: 'Actual Pi read result:' in t
                and marker in t and 'Pi response complete.' in t)
        paths = list((state / 'session-associations').glob('*.json'))
        assert len(paths) == 1, paths
        record_path = paths[0]
        binding_bytes = record_path.read_bytes()
        binding = json.loads(binding_bytes)
        assert binding['project_path'] == str(project)
        assert binding['effective_cwd'] == str(cwd)
        session_file = Path(binding['session_file'])
        assert session_file.is_relative_to(session_store)
        history_bytes = session_file.read_bytes()
        header = json.loads(history_bytes.splitlines()[0])
        assert header['type'] == 'session' and header['id'] == binding['session_id']
        assert header['cwd'] == str(cwd), header
        (args.evidence_dir / 'binding.json').write_bytes(binding_bytes)
        (args.evidence_dir / 'session.jsonl').write_bytes(history_bytes)
        check_retained('Pi identity matches app-owned original parent/cwd')
        check_list('actual CLI A and IDE session scoped to A')
        for retry in ['mouse', 'keyboard']:
            for recover in [True, False]:
                for dismiss in ['Escape', 'keyboard Cancel']:
                    stage = f'{retry} Retry / {"recovery" if recover else "repeated failure"} / {dismiss}'
                    record_path.write_text('{}')
                    action('click', 'Resume Pi Session')
                    tree = observe(stage + ' initial error', lambda t: 'Could not list Pi sessions' in t)
                    assert 'No Pi sessions associated with this project.' not in tree
                    if recover:
                        record_path.write_bytes(binding_bytes)
                    if retry == 'keyboard':
                        keys(48, 48, 36)  # Tab to list, Tab to Retry, Enter
                    else:
                        action('click', 'Retry listing')
                    if recover:
                        observe(stage + ' restored sessions', lambda t: binding['session_id'] in t)
                    else:
                        observe(stage + ' error again', lambda t: 'Could not list Pi sessions' in t)
                    if dismiss == 'Escape':
                        keys(53)
                    elif recover:
                        keys(48, 48, 36)  # list, Cancel, Enter
                    else:
                        keys(48, 48, 48, 36)  # list, Retry, Cancel, Enter
                    after = observe(stage + ' dismissed without pointer',
                                    lambda t: 'Project: ' not in t and 'Resume Pi Session' in t)
                    assert 'SPI030 CLI A' not in after and 'SPI030 CLI B' not in after
                    assert 'Chat 2' not in after
        record_path.write_bytes(binding_bytes)
        check_retained('all retry keyboard paths retain histories and associations')
        close()
        start()
        observe('process restart without implicit chat resume', lambda t: project.name in t and 'No chat selected' in t)
        check_list('actual Resume listing after process restart')
        check_retained('restart retains association and Pi history')
        action('click', 'Remove Project')
        observe('project removed visibly', lambda t: 'No projects yet' in t)
        assert json.loads((state / 'projects.json').read_text()) == []
        check_retained('project removal retains association and worktree')
        close()
        start()
        observe('restart while project absent', lambda t: 'No projects yet' in t)
        check_retained('association survives restart without parent in sidebar')
        action('click', 'Add Project')
        # Drive the native NSOpenPanel via its normal Go to Folder keyboard flow.
        subprocess.run(['osascript', '-e', 'tell application "System Events"', '-e', 'delay 0.5',
                        '-e', 'keystroke "g" using {command down, shift down}', '-e', 'delay 0.4',
                        '-e', f'keystroke {json.dumps(str(project))}', '-e', 'key code 36', '-e', 'delay 0.6',
                        '-e', 'key code 36', '-e', 'end tell'], check=True, capture_output=True)
        observe('project readded through native folder picker', lambda t: project.name in t and 'No projects yet' not in t)
        projects = json.loads((state / 'projects.json').read_text())
        assert len(projects) == 1 and projects[0]['path'] == str(project), projects
        check_list('surviving IDE session discoverable after remove/readd')
        check_retained('readd retains original association without extra working-folder projects')
        if args.check_cancellation:
            # Keep list focus while loading completes: the result notification
            # must not reset Tab back to the list. Quit/Stay Open during
            # loading is separately covered above during the held actual run.
            for failed in [False, True]:
                for focus in ['list', 'Cancel']:
                    for dismiss in ['Escape', 'keyboard Cancel']:
                        stage = f'async result / failed={failed} / focus={focus} / {dismiss}'
                        (root / 'stall-helper').touch()
                        (root / 'helper.pid').unlink(missing_ok=True)
                        record_path.write_bytes(binding_bytes)
                        action('click', 'Resume Pi Session')
                        wait_for(lambda: (root / 'helper.pid').exists(), 'held listing helper')
                        observe(stage + ' loading', lambda t: 'Listing Pi sessions…' in t)
                        if focus == 'list':
                            keys(48)
                        else:
                            keys(48, 48)
                        if failed:
                            record_path.write_text('{}')
                        (root / 'stall-helper').unlink()
                        observe(stage + ' result', lambda t: 'Could not list Pi sessions' in t
                                if failed else binding['session_id'] in t)
                        if dismiss == 'Escape':
                            keys(53)
                        elif focus == 'Cancel':
                            keys(36)  # result must not steal focus from Cancel
                        elif failed:
                            keys(48, 48, 36)  # skip newly displayed Retry
                        else:
                            keys(48, 36)
                        observe(stage + ' dismissed without pointer',
                                lambda t: 'Project: ' not in t and 'Resume Pi Session' in t)
            record_path.write_bytes(binding_bytes)
            check_retained('all async focus paths preserve histories and associations')
            (root / 'stall-helper').touch()
            def stalled_listing():
                (root / 'helper.pid').unlink(missing_ok=True)
                action('click', 'Resume Pi Session')
                child = int(wait_for(lambda: (root / 'helper.pid').read_text() if (root / 'helper.pid').exists() else None,
                                     'scripted stalled helper PID'))
                parent = subprocess.check_output(['/bin/ps', '-o', 'ppid=', '-p', str(child)], text=True).strip()
                assert int(parent) == app.pid and alive(child)
                observe('scripted Node stall leaves listing UI responsive', lambda t: 'Listing Pi sessions…' in t)
                return child
            child = stalled_listing()
            action('click', 'Cancel')
            observe('cancel during scripted Node stall restores workspace', lambda t: 'No chat selected' in t)
            wait_for(lambda: not alive(child), 'cancel terminates and reaps only owned helper')
            observations.append({'stage': 'scripted Node cancellation reaped owned helper', 'pid': child})
            assert sentinel.poll() is None
            child = stalled_listing()
            close()
            assert not alive(child), 'window close must reap owned listing helper'
            assert sentinel.poll() is None
            observations.append({'stage': 'native close reaped scripted stalled Node helper', 'pid': child})
        else:
            close()
        observations.append({'stage': 'PASS', 'pi': subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip(),
                             'mode': 'shared' if args.shared else 'nested-isolated', 'store': args.custom_store or 'default',
                             'limits': 'Listing only; session opening remains SPI-031. No remote-provider or VoiceOver claim'})
        save()
        print(f'PASS SPI030 actual Pi/native {"shared" if args.shared else "nested-isolated"}: session identity, '
              f'UUID/custom CLI A/B scoping, IDE listing, keyboard initial/retry/quit-return, '
              f'cancel/no imports, native remove/readd, unchanged histories; evidence {args.evidence_dir}')


if __name__ == '__main__':
    main()
