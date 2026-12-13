#!/usr/bin/env python3
"""SPI-034: production macOS UI + actual Pi deletion, disposable isolated worktree.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi034.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi034-native
Requires GUI/Accessibility. Uses a loopback model for disposable seed/running turns. Actual Foundation Trash; an immutable disposable history forces a real failure.
CLI --resume and IDE Resume lists are both asserted. Trash fixture is cleaned only
after exact bytes have been verified; personal Trash is never enumerated/emptied.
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

sys.dont_write_bytecode = True
from native_spi014 import wait_for
from native_spi022 import stop_owned_process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi034-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project', 'other-project']:
            (root / name).mkdir(parents=True)
        project = root / 'project'
        (project / 'marker.txt').write_text('SPI034 disposable original folder')
        (root / 'other-project/marker.txt').write_text('SPI034 unrelated folder')
        def git(*args):
            return subprocess.check_output(['/usr/bin/git', '-C', str(project), *args], text=True).strip()
        git('init', '-b', 'fixture')
        git('add', '.')
        git('-c', 'user.name=SPI034 fixture', '-c', 'user.email=fixture@example.invalid',
            '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI034 project', 'path': str(project)}]).encode()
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
                           check=True, capture_output=True, timeout=10)

        def text(value):
            # Target is focused by the production rename action. Unicode input
            # is covered by the GPUI boundary test; this native case uses ASCII.
            subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(value)}'],
                           check=True, capture_output=True, timeout=10)

        def close():
            action('close')
            app.wait(timeout=10)
            assert app.returncode == 0

        def cli_history(stage, present):
            # Actual interactive Pi --resume picker; never choose/open a writer.
            master, slave = pty.openpty()
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 180, 0, 0))
            child = subprocess.Popen([str(args.actual_pi), '--resume'], cwd=cwd, env=env,
                                     stdin=slave, stdout=slave, stderr=slave, start_new_session=True)
            os.close(slave)
            data = bytearray()
            try:
                def read():
                    if select.select([master], [], [], 0.1)[0]:
                        try:
                            data.extend(os.read(master, 65536))
                        except OSError:
                            pass
                    value = data.decode(errors='replace')
                    return value if (title in value if present else 'No sessions in current folder' in value) else None
                wait_for(read, stage + ' CLI picker', timeout=30)
                if present:
                    assert title in data.decode(errors='replace')
                else:
                    assert title not in data.decode(errors='replace')
                (args.evidence_dir / (stage + '-cli-resume.txt')).write_bytes(data)
                os.write(master, b'\x1b')
                def exited():
                    # Drain the PTY while Pi flushes terminal restoration.
                    if select.select([master], [], [], 0.1)[0]:
                        try:
                            os.read(master, 65536)
                        except OSError:
                            pass
                    return child.poll() is not None
                wait_for(exited, stage + ' CLI picker exits without opening', timeout=15)
                assert child.returncode == 0
            finally:
                stop_owned_process(child)
                os.close(master)
            observations.append({'stage': stage, 'actual_cli_resume_contains_session': present})
            save()

        def ide_history(stage, present):
            action('resume')
            tree = observe(stage + ' IDE list', lambda t:
                           ('Open session ' + title in t) if present else 'No Pi sessions associated with this project.' in t)
            assert ('Open session ' + title in tree) == present
            action('click', 'Cancel')
            observe(stage + ' sidebar', lambda t: (title + ' in SPI034 project' in t) if present else 'No chat selected' in t)

        def invariants():
            assert project.is_dir() and cwd.is_dir() and cwd != project
            assert (project / 'marker.txt').read_text() == 'SPI034 disposable original folder'
            assert (cwd / 'marker.txt').read_text() == 'SPI034 disposable original folder'
            assert (cwd / 'sentinel.txt').read_text() == 'SPI034 untracked working file'
            assert (state / 'projects.json').read_bytes() == projects
            assert association.read_bytes() == association_bytes
            assert git('worktree', 'list', '--porcelain') == worktrees
            assert unrelated.read_bytes() == unrelated_bytes
            assert all((root / 'agent' / name).read_bytes() == value for name, value in config.items())
            assert sentinel.poll() is None

        # Unrelated real CLI history must survive every deletion outcome.
        result = subprocess.run([str(args.actual_pi), '--print', '--name', 'SPI034 unrelated', 'SPI031 CLIseed'],
                                cwd=root / 'other-project', env=env, capture_output=True, timeout=90)
        assert result.returncode == 0, result.stderr.decode(errors='replace')
        unrelated = next((root / 'agent/sessions').rglob('*.jsonl'))
        unrelated_bytes = unrelated.read_bytes()
        start()
        observe('launch selects no chat', lambda t: 'No chat selected' in t)
        action('click', 'SPI034 project')
        action('click', 'New Chat in SPI034 project')
        observe('isolated chat ready', lambda t: 'Next prompt model: spi031-local/plain' in t and '\nIsolated\n' in t)
        action('click', 'Message composer')
        text('SPI031 IDEseed')
        action('click', 'Send')
        observe('actual Pi seed settled', lambda t: 'Pi response complete.' in t)
        association = next((state / 'session-associations').glob('*.json'))
        association_bytes = association.read_bytes()
        binding = json.loads(association_bytes)
        cwd = Path(binding['effective_cwd'])
        (cwd / 'sentinel.txt').write_text('SPI034 untracked working file')
        worktrees = git('worktree', 'list', '--porcelain')
        history = Path(binding['session_file'])
        title = 'SPI034 disposable ' + binding['session_id'][:8]
        action('click', 'Rename chat')
        key(0, 'using command down')
        text(title)
        action('click', 'Save name')
        observe('actual Pi confirmed disposable name', lambda t: title + ' in SPI034 project' in t)
        original = history.read_bytes()
        trash = Path.home() / '.Trash' / history.name
        assert not trash.exists(), 'unique fixture must not collide with existing Trash'

        action('click', 'Delete session')
        tree = observe('named history impact confirmation', lambda t:
                       'Delete chat?' in t and '\nDelete\n' in t and '\nCancel\n' in t)
        assert 'both IDE and CLI history' not in tree and f'History: {history}' not in tree
        assert 'SPI034 project chats' in tree and 'Chat transcript' in tree, 'popup must retain the underlying workspace'
        assert f'This moves “{title}” to Trash.' in tree and 'Close deletion popup' in tree
        assert 'permanently deletes' not in tree, 'confirmation must describe the actual Trash operation'
        cancel_bounds = json.loads(action('bounds', 'Cancel'))
        delete_bounds = json.loads(action('bounds', 'Delete'))
        assert cancel_bounds[0] + cancel_bounds[2] <= delete_bounds[0], 'Cancel precedes Delete'
        bounds = json.loads(action('bounds', 'Delete chat?'))
        assert 0 < bounds[2] <= 560 and 0 < bounds[3] <= 480, bounds
        observations.append({'stage': 'compact in-window deletion popup', 'bounds': bounds})
        save()
        action('click', 'New Chat in SPI034 project')
        observe('popup backdrop blocks background New Chat', lambda t: 'Delete chat?' in t)
        assert history.read_bytes() == original
        action('click', 'Close deletion popup')
        observe('close icon dismisses popup', lambda t: 'Delete chat?' not in t)
        assert history.read_bytes() == original
        action('click', 'Delete session')
        observe('popup reopened for Cancel', lambda t: 'Delete chat?' in t)
        action('click', 'Cancel')
        observe('cancel retains sidebar', lambda t: title + ' in SPI034 project' in t)
        assert history.read_bytes() == original and not trash.exists()
        ide_history('cancel', True)
        cli_history('cancel', True)
        invariants()

        hold = root / 'IDEresume-hold'
        hold.touch()
        action('click', 'Message composer')
        text('SPI031 IDEresume')
        action('click', 'Send')
        wait_for((root / 'IDEresume-result.json').exists, 'actual Pi response held while running')
        observe('actual Pi running', lambda t: 'Running…' in t)
        running = history.read_bytes()
        action('click', 'Delete session')
        observe('running session blocks deletion', lambda t: 'Deletion blocked:' in t)
        action('click', 'Delete')
        observe('blocked confirm cannot delete', lambda t: 'Deletion blocked:' in t)
        assert history.read_bytes() == running and not trash.exists()
        action('click', 'Cancel')
        observe('blocked delete retains running sidebar', lambda t: title + ' in SPI034 project' in t and 'Running…' in t)
        action('click', 'Stop')
        observe('actual Pi stop confirmed before delete', lambda t: 'Run stopped. Partial output and file writes are retained.' in t)
        hold.unlink()
        stopped = history.read_bytes()
        invariants()
        cli_history('stopped', True)

        # Actual macOS immutable-file flag: Foundation must report a failure.
        subprocess.run(['/usr/bin/chflags', 'uchg', str(history)], check=True)
        try:
            action('click', 'Delete session')
            observe('stopped session can confirm', lambda t: 'Delete chat?' in t and 'Deletion blocked:' not in t)
            action('click', 'Delete')
            observe('actual Trash failure reported', lambda t: 'Could not move the session to macOS Trash.' in t)
            assert history.read_bytes() == stopped and not trash.exists()
            action('click', 'Cancel')
            observe('failed Trash retains sidebar', lambda t: title + ' in SPI034 project' in t)
            ide_history('trash-failure', True)
            cli_history('trash-failure', True)
            invariants()
        finally:
            subprocess.run(['/usr/bin/chflags', 'nouchg', str(history)], check=True)

        # Retry uses the same visible production action; no writer survives.
        try:
            action('click', 'Delete session')
            observe('retry confirmation names retained history', lambda t: 'Delete chat?' in t and title in t)
            action('click', 'Delete')
            observe('successful Trash removes only session sidebar', lambda t: 'No chat selected' in t and title + ' in SPI034 project' not in t)
            assert not history.exists()
            assert trash.read_bytes() == stopped, 'actual macOS Trash must contain exact saved session'
            ide_history('trashed', False)
            cli_history('trashed', False)
            invariants()
            close()
            assert trash.read_bytes() == stopped and not history.exists()
            start()
            observe('restart never restores deleted chat', lambda t: 'No chat selected' in t)
            action('click', 'SPI034 project')
            ide_history('restart', False)
            invariants()
            close()
            observations.append({'stage': 'PASS', 'trash_path': str(trash), 'history_bytes_verified': len(stopped),
                                 'cancel_retained': True, 'running_blocked': True, 'actual_stop': True,
                                 'actual_trash_failure': 'uchg', 'ide_and_actual_cli_history': 'present before, absent after',
                                 'original_worktree_and_files_retained': True, 'unrelated_history_and_process_retained': True})
            save()
        finally:
            # Remove only this exact, previously absent disposable Trash item.
            # Never enumerate/empty personal Trash or delete another file.
            if trash.exists() and trash.read_bytes() == stopped:
                trash.unlink()
        print(f'PASS SPI034 actual macOS Trash/Pi/native UI; evidence {args.evidence_dir}')


if __name__ == '__main__':
    main()
