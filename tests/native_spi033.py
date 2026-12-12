#!/usr/bin/env python3
"""SPI-033: production macOS UI + actual Pi rename, disposable profile.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi033.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi033-native
Requires GUI/Accessibility. Uses a loopback model for seeding only. Rename is
actual Pi RPC; chmod of the disposable history causes a real append failure.
"""
import argparse
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time

sys.dont_write_bytecode = True
from native_spi014 import alive, wait_for
from native_spi022 import stop_owned_process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--ide-created', action='store_true', help='Rename a session first sent in the IDE instead of a named CLI session')
    parser.add_argument('--check-pending', action='store_true', help='Also exercise pending-save quit paths with a scripted RPC boundary')
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi033-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project', 'other-project']:
            (root / name).mkdir(parents=True)
        project = root / 'project'
        (project / 'marker.txt').write_text('SPI033 disposable original folder')
        (root / 'other-project/marker.txt').write_text('SPI033 unrelated folder')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI033 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi031_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi031-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi031-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': 'plain', 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'TERM': 'xterm-256color',
               'COLORTERM': 'truecolor', 'LANG': 'en_US.UTF-8'}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '1200'])
        processes.callback(stop_owned_process, sentinel)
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
                tree = wait_for(probe, stage, timeout=30)
            except AssertionError:
                observations.append({'stage': 'FAILED: ' + stage, 'tree': last})
                save()
                raise
            observations.append({'stage': stage, 'tree': tree})
            save()
            return tree

        def key(code, modifiers=''):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to key code {code} {modifiers}'],
                           check=True, capture_output=True)

        def text(value):
            # Target is focused by the production rename action. Unicode input
            # is covered by the GPUI boundary test; this native case uses ASCII.
            subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(value)}'],
                           check=True, capture_output=True)

        def replace(value):
            key(0, 'using command down')
            text(value)

        def close():
            action('close')
            app.wait(timeout=10)
            assert app.returncode == 0

        def reopen(title):
            start()
            observe('launch selects no chat', lambda t: 'No chat selected' in t)
            action('click', 'SPI033 project')
            action('click', 'Resume Pi Session')
            observe('chooser reads persisted ' + title, lambda t: 'Open session ' + title in t)
            action('click', 'Open session ' + title)
            observe('explicit CLI handoff', lambda t: 'CLI writer closed — Open session' in t)
            action('click', 'CLI writer closed — Open session')
            observe('IDE reopened ' + title, lambda t: title + ' in SPI033 project' in t and 'Rename chat' in t)

        def invariants():
            assert (state / 'projects.json').read_bytes() == projects
            assert all((root / 'agent' / name).read_bytes() == value for name, value in config.items())
            assert unrelated.read_bytes() == unrelated_bytes
            assert sentinel.poll() is None
            assert set((root / 'agent/sessions').rglob('*.jsonl')) == histories
            assert not (state / 'worktrees').exists()

        # Actual CLI creates both histories and exits before the IDE opens one.
        seeds = [(root / 'other-project', 'SPI033 unrelated')]
        if not args.ide_created:
            seeds.append((project, 'SPI033 original'))
        for folder, title in seeds:
            result = subprocess.run([str(args.actual_pi), '--print', '--name', title, 'SPI031 CLIseed'],
                                    cwd=folder, env=env, capture_output=True, timeout=90)
            assert result.returncode == 0, result.stderr.decode(errors='replace')
        if args.ide_created:
            start()
            observe('launch selects no chat', lambda t: 'No chat selected' in t)
            action('click', 'SPI033 project')
            action('click', 'New Chat')
            observe('new chat ready', lambda t: 'Next prompt model: spi031-local/plain' in t)
            action('click', 'Message composer')
            text('SPI031 IDEseed')
            action('click', 'Send')
            observe('IDE created session settled', lambda t: 'Pi response complete.' in t)
        histories = set((root / 'agent/sessions').rglob('*.jsonl'))
        assert len(histories) == 2
        history = next(p for p in histories if json.loads(p.read_text().splitlines()[0])['cwd'] == str(project))
        unrelated = next(p for p in histories if p != history)
        unrelated_bytes = unrelated.read_bytes()
        original = history.read_bytes()
        if not args.ide_created:
            reopen('SPI033 original')
        association = next((state / 'session-associations').glob('*.json'))
        association_bytes = association.read_bytes()
        # Preserve a real unsent composer draft through rename and cancellation.
        action('click', 'Message composer')
        text('SPI033 untouched draft')
        action('click', 'Rename chat')
        observe('rename initialized with existing name', lambda t: 'Rename Pi session' in t and ('Chat 1' if args.ide_created else 'SPI033 original') in t)
        replace('  SPI033 confirmed name  ')
        action('click', 'Save name')
        observe('sidebar refreshed from Pi confirmed name', lambda t:
                'SPI033 confirmed name in SPI033 project' in t and 'SPI033 untouched draft' in t)
        confirmed = history.read_bytes()
        assert confirmed.startswith(original)
        entries = [json.loads(line) for line in confirmed.splitlines()]
        assert entries[-1]['type'] == 'session_info' and entries[-1]['name'] == 'SPI033 confirmed name'
        action('click', 'Rename chat')
        observe('second rename initialized with confirmed name', lambda t: 'Rename Pi session' in t and 'SPI033 confirmed name' in t)
        replace('SPI033 cancelled replacement')
        action('click', 'Cancel rename')
        observe('cancel retains old sidebar and draft', lambda t:
                'SPI033 confirmed name in SPI033 project' in t and 'SPI033 untouched draft' in t)
        assert history.read_bytes() == confirmed
        # Real Pi append rejection, not a scripted RPC response.
        history.chmod(0o444)
        try:
            action('click', 'Rename chat')
            replace('SPI033 failed replacement')
            action('click', 'Save name')
            observe('actual Pi failed append retains previous name', lambda t: 'Pi could not save the name' in t)
            assert history.read_bytes() == confirmed
            action('click', 'Cancel rename')
            observe('failed rename leaves sidebar and draft unchanged', lambda t:
                    'SPI033 confirmed name in SPI033 project' in t and 'SPI033 untouched draft' in t)
        finally:
            history.chmod(0o644)
        # Same live Pi writer remains usable after a rejected append. Saving
        # the previous value again must attach to the last persisted entry,
        # never to a phantom failed entry in Pi's in-memory tree.
        action('click', 'Rename chat')
        replace('SPI033 confirmed name')
        action('click', 'Save name')
        observe('actual Pi retry after storage repair retains valid history', lambda t:
                'SPI033 confirmed name in SPI033 project' in t and 'SPI033 untouched draft' in t)
        repaired = history.read_bytes()
        assert repaired.startswith(confirmed)
        latest = json.loads(repaired.splitlines()[-1])
        assert latest['type'] == 'session_info' and latest['name'] == 'SPI033 confirmed name'
        assert latest['parentId'] == entries[-1]['id']
        assert b'SPI033 failed replacement' not in repaired and b'SPI033 cancelled replacement' not in repaired
        confirmed = repaired
        assert association.read_bytes() == association_bytes
        invariants()
        close()
        # IDE restart re-reads the name through Pi; opening never rewrites it.
        reopen('SPI033 confirmed name')
        assert history.read_bytes() == confirmed
        close()
        # Actual interactive Pi CLI reopens the same history after the IDE
        # writer exited. Observe its terminal footer, not a private SDK helper.
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 140, 0, 0))
        cli = subprocess.Popen([str(args.actual_pi), '--session', str(history)], cwd=project, env=env,
                               stdin=slave, stdout=slave, stderr=slave, start_new_session=True)
        os.close(slave)
        processes.callback(stop_owned_process, cli)
        output = bytearray()
        try:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                if select.select([master], [], [], 0.1)[0]:
                    output.extend(os.read(master, 65536))
                    if b'SPI033 confirmed name' in output:
                        break
                assert cli.poll() is None, bytes(output).decode(errors='replace')
            assert b'SPI033 confirmed name' in output, 'actual CLI footer did not expose persisted name'
            # Keep draining the real terminal during startup/shutdown: a full
            # PTY output buffer would otherwise stall Pi before it reads Quit.
            ready_at = time.monotonic() + 2
            quit_sent = False
            deadline = time.monotonic() + 20
            while cli.poll() is None and time.monotonic() < deadline:
                if select.select([master], [], [], 0.1)[0]:
                    try:
                        output.extend(os.read(master, 65536))
                    except OSError:
                        break
                if not quit_sent and time.monotonic() >= ready_at:
                    os.write(master, b'/quit\r')
                    quit_sent = True
            (args.evidence_dir / 'cli-reopen-terminal.log').write_bytes(output)
            cli.wait(timeout=5)
            assert cli.returncode == 0
        finally:
            stop_owned_process(cli)
            os.close(master)
        assert history.read_bytes() == confirmed
        observations.append({'stage': 'actual interactive CLI reopened confirmed name and exited without append'})
        invariants()
        shutil.copy(history, args.evidence_dir / 'renamed-disposable-history.jsonl')
        if args.check_pending:
            # This extra responsiveness/quit matrix is explicitly SCRIPTED RPC.
            # The normal UI + actual Pi scenarios above are already complete.
            # Discovery still uses the installed Pi's real read-only SDK.
            package = root / 'scripted-pi'
            package.mkdir()
            actual_package = next(p for p in args.actual_pi.resolve().parents if (p / 'package.json').is_file())
            (package / 'package.json').write_bytes((actual_package / 'package.json').read_bytes())
            (package / 'dist').symlink_to(actual_package / 'dist', target_is_directory=True)
            boundary = (repo / 'tests/support/spi033_rpc.py').read_text().replace("'fixture'", "'spi031-local'")
            boundary = boundary.replace("'reasoner'", "'plain'").replace("thinking = 'high' if file else 'off'", "thinking = 'off'")
            (package / 'pi').write_text(boundary)
            (package / 'pi').chmod(0o755)
            (root / 'bin/pi').unlink()
            (root / 'bin/pi').symlink_to(package / 'pi')
            reopen('SPI033 confirmed name')
            for index in [1, 2]:
                before = history.read_bytes()
                (root / 'rename-hold').touch()
                action('click', 'Rename chat')
                replace(f'SPI033 scripted held {index}')
                action('click', 'Save name')
                observe(f'SCRIPTED pending save {index} remains responsive', lambda t: 'Saving name…' in t)
                key(53)  # Escape cannot pretend to cancel a write already begun.
                action('click', 'Cancel rename')
                observe(f'SCRIPTED pending save {index} cannot be cancelled', lambda t: 'Saving name…' in t)
                assert history.read_bytes() == before
                action('close')
                observe(f'SCRIPTED pending save {index} native close guarded', lambda t: 'Pi is saving a session name' in t)
                if index == 1:
                    action('click', 'Stay Open')
                    observe('SCRIPTED Stay Open restores pending modal', lambda t: 'Saving name…' in t)
                    (root / 'rename-hold').unlink()
                    observe('SCRIPTED released save settles normally', lambda t: 'SPI033 scripted held 1 in SPI033 project' in t)
                else:
                    action('click', 'Stop Runs and Quit')
                    observe('SCRIPTED quit waits for name save', lambda t: 'Pi is saving a session name' in t)
                    (root / 'rename-hold').unlink()
                    app.wait(timeout=10)
                    assert app.returncode == 0
                    pid = int((root / 'resume-active').read_text())
                    wait_for(lambda: not alive(pid), 'SCRIPTED owned Pi child reaped')
                    observations.append({'stage': 'SCRIPTED save completed before quit; owned writer reaped'})
            invariants()
        save()
        print(json.dumps({'result': 'PASS', 'stages': len(observations), 'actual_pi': str(args.actual_pi),
                          'evidence': str(args.evidence_dir)}))


if __name__ == '__main__':
    main()
