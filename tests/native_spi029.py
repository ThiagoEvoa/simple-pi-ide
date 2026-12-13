#!/usr/bin/env python3
"""SPI-029 actual macOS/Pi UI: saved identity -> parent project/effective cwd.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi029.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi029-actual
Add --shared to cover a non-Git project. Default is a nested Git project.
Uses a disposable Pi profile and loopback model; requires GUI/Accessibility.
Session listing/resume UI is SPI-030+, so this verifies retained external
ownership metadata and Pi history, not an unavailable IDE resume control.
"""
import argparse
import contextlib
import json
import os
import selectors
import time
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
    parser.add_argument('--evidence-dir', type=Path, required=True)
    parser.add_argument('--shared', action='store_true')
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='spi029-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'repository/nested-project']:
            (root / name).mkdir(parents=True)
        project = root / 'repository/nested-project'
        marker = 'SPI029 disposable content'
        (project / 'marker.txt').write_text(marker)
        if not args.shared:
            def git(*argv):
                return subprocess.check_output(['/usr/bin/git', '-C', str(root / 'repository'), *argv], text=True).strip()
            git('init', '-b', 'fixture')
            git('add', '.')
            git('-c', 'user.name=SPI029 fixture', '-c', 'user.email=fixture@example.invalid',
                '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([{'name': project.name, 'path': str(project)}]))
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi015_provider.py'), 'marker.txt'],
                                    stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi029-local', 'defaultModel': 'fixture-reader', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi029-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [{'id': 'fixture-reader', 'reasoning': False,
                'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir()}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '300'])
        processes.callback(stop_owned_process, sentinel)
        observations = []
        env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
               'PI_CODING_AGENT_DIR': str(root / 'agent')}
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

        def check_pi_resume(stage):
            # Supplemental real Pi resume path, not an IDE resume UI claim.
            # Resolve both launch cwd and file from retained app metadata.
            retained = json.loads(record_path.read_bytes())
            child = subprocess.Popen([str(args.actual_pi), '--mode', 'rpc', '--session', retained['session_file']],
                                     cwd=retained['effective_cwd'], env=env, stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            with contextlib.ExitStack() as owned:
                owned.callback(stop_owned_process, child)
                poll = owned.enter_context(selectors.DefaultSelector())
                poll.register(child.stdout, selectors.EVENT_READ)
                pending = b''
                def query(kind):
                    nonlocal pending
                    child.stdin.write((json.dumps({'id': kind, 'type': kind}) + '\n').encode())
                    child.stdin.flush()
                    deadline = time.monotonic() + 25
                    while time.monotonic() < deadline:
                        if b'\n' not in pending:
                            if not poll.select(max(0, deadline - time.monotonic())):
                                break
                            block = os.read(child.stdout.fileno(), 65536)
                            assert block, 'Pi resume exited without its RPC response'
                            pending += block
                        while b'\n' in pending:
                            line, pending = pending.split(b'\n', 1)
                            response = json.loads(line)
                            if response.get('id') == kind:
                                assert response['success'], response
                                return response['data']
                    raise AssertionError('Pi resume RPC timed out: ' + kind)
                resumed = query('get_state')
                assert resumed['sessionId'] == retained['session_id']
                assert resumed['sessionFile'] == retained['session_file']
                messages = query('get_messages')['messages']
                assert any(marker in json.dumps(m) for m in messages)
                observations.append({'stage': stage, 'session_id': resumed['sessionId'],
                                     'effective_cwd': retained['effective_cwd'], 'messages_restored': True})
                save()

        def check_retained(stage):
            assert (project / 'marker.txt').read_text() == marker
            assert cwd.is_dir() and (cwd / 'marker.txt').read_text() == marker
            assert record_path.read_bytes() == binding_bytes
            assert session_file.read_bytes() == history_bytes
            assert all((root / 'agent' / key).read_bytes() == value for key, value in config.items())
            assert sentinel.poll() is None
            observations.append({'stage': stage, 'binding': binding, 'history_unchanged': True})
            save()

        start()
        observe('production window', lambda t: project.name in t)
        action('click', project.name)
        action('click', f'New Chat in {project.name}')
        tree = observe('prepared working context and Pi defaults', lambda t:
                       'Next prompt model: spi029-local/fixture-reader' in t and
                       ('Shared · isolation unavailable' if args.shared else '\nIsolated\n') in t)
        cwd = Path(next(line.removeprefix('Effective working path: ') for line in tree.splitlines()
                        if line.startswith('Effective working path: ')))
        assert cwd == project if args.shared else cwd != project and cwd.name == project.name
        assert not (state / 'session-associations').exists(), 'preview must not bind or save a session'
        assert not (root / 'agent/sessions').exists(), 'preview must remain memory-only'
        action('click', 'Message composer')
        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "Read marker.txt"'],
                       check=True, capture_output=True)
        observe('editable draft', lambda t: 'Read marker.txt' in t)
        action('click', 'Send')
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
        assert session_file.is_relative_to(root / 'agent/sessions')
        history_bytes = session_file.read_bytes()
        header = json.loads(history_bytes.splitlines()[0])
        assert header['type'] == 'session' and header['id'] == binding['session_id']
        assert header['cwd'] == str(cwd), header
        (args.evidence_dir / 'binding.json').write_bytes(binding_bytes)
        (args.evidence_dir / 'session.jsonl').write_bytes(history_bytes)
        check_retained('Pi identity matches app-owned original parent/cwd')
        close()
        start()
        observe('process restart without implicit chat resume', lambda t: project.name in t and 'No chat selected' in t)
        check_pi_resume('actual Pi resumes retained identity/history after app restart')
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
        check_pi_resume('actual Pi resumes retained identity/history after project readd')
        check_retained('readd retains original association without extra working-folder projects')
        close()
        observations.append({'stage': 'PASS', 'pi': subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip(),
                             'mode': 'shared' if args.shared else 'nested-isolated',
                             'limits': 'IDE resume/listing UI not implemented (SPI-030+); no remote-provider or VoiceOver claim'})
        save()
        print(f'PASS SPI029 actual Pi/native {"shared" if args.shared else "nested-isolated"}: session identity, '
              f'original parent/cwd, process restarts, native remove/readd, unchanged Pi history; evidence {args.evidence_dir}')


if __name__ == '__main__':
    main()
