#!/usr/bin/env python3
"""SPI-016 native macOS New Chat/Send isolation with actual Pi + loopback model.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi016.py --actual-pi /opt/homebrew/bin/pi

Requires GUI + Accessibility permission. All files/config are disposable and
cleanup targets only owned processes. The endpoint controls model tool requests;
actual Pi executes filesystem operations. No remote model/auth-quality claim.
"""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from support.session_assertions import assert_bound_sessions
from native_spi014 import alive, wait_for


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    inspection = (repo / 'tests/support/spi016_inspect.py').read_text()
    with tempfile.TemporaryDirectory(prefix='spi016-native.') as temporary:
        root = Path(temporary).resolve()
        project = root / 'dirty repo'
        for path in [root / 'home', root / 'agent', root / 'bin', project]:
            path.mkdir()

        def git(*args):
            return subprocess.check_output(['/usr/bin/git', '-C', str(project), *args], text=True).strip()

        git('init', '-b', 'fixture')
        git('config', 'user.name', 'Disposable SPI016')
        git('config', 'user.email', 'fixture@example.invalid')
        for name, content in [('committed.txt', 'committed content'),
                              ('staged-tracked.txt', 'committed staged baseline'),
                              ('removed.txt', 'committed removed baseline'),
                              ('.gitignore', 'ignored-only.txt\n')]:
            (project / name).write_text(content)
        git('add', '.')
        git('-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        head = git('rev-parse', 'HEAD')
        for name, content in [('committed.txt', 'UNSTAGED DIRTY'),
                              ('staged-tracked.txt', 'STAGED DIRTY'),
                              ('staged-only.txt', 'STAGED ONLY'),
                              ('untracked-only.txt', 'UNTRACKED ONLY'),
                              ('ignored-only.txt', 'IGNORED ONLY')]:
            (project / name).write_text(content)
        git('add', 'staged-tracked.txt', 'staged-only.txt')
        (project / 'removed.txt').unlink()
        original_status = git('status', '--porcelain', '--ignored')
        original_index = (project / '.git/index').read_bytes()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        name = 'SPI016 dirty fixture'
        (state / 'projects.json').write_text(json.dumps([{'name': name, 'path': str(project)}]))
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi016_provider.py'), inspection],
                                    stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        app = None
        sentinel = subprocess.Popen(['/bin/sleep', '120'])
        try:
            port = int(provider.stdout.readline())
            (root / 'agent/settings.json').write_text(json.dumps({
                'defaultProvider': 'spi016-local', 'defaultModel': 'fixture-filesystem', 'defaultProjectTrust': 'ask'}))
            (root / 'agent/auth.json').write_text('{}')
            (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi016-local': {
                'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
                'apiKey': 'fixture-not-a-secret', 'models': [{'id': 'fixture-filesystem',
                    'reasoning': False, 'input': ['text'], 'contextWindow': 32768,
                    'maxTokens': 2048, 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
            config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
            driver = root / 'driver'
            subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
            with (root / 'app.log').open('wb') as log:
                app = subprocess.Popen([str(repo / 'target/debug/simple-pi-ide')], stdout=log, stderr=log,
                    env={'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
                         'PI_CODING_AGENT_DIR': str(root / 'agent')})

                def action(operation, argument=''):
                    return subprocess.check_output([str(driver), str(app.pid), operation, argument], text=True)

                def tree():
                    return action('tree')

                def context():
                    text = wait_for(lambda: (t if '\nIsolated\n' in (t := tree()) else None), 'Isolated state')
                    path = next(line.removeprefix('Effective working path: ') for line in text.splitlines()
                                if line.startswith('Effective working path: '))
                    path = Path(path)
                    assert path.is_relative_to(root) and path != project
                    return path

                def send(prompt, previous_count):
                    action('click', 'Message composer')
                    subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(prompt)}'],
                                   check=True, capture_output=True)
                    wait_for(lambda: prompt in tree(), 'editable prompt')
                    action('click', 'Send')
                    text = wait_for(lambda: (t if (t := tree()).count('SPI016 snapshot: ') > previous_count else None), 'Pi filesystem result')
                    # Wait for the settled turn, not just text arrival.
                    wait_for(lambda: '\nSend\n' in tree() and 'Running…' not in tree(), 'settled Send')
                    return json.loads([line.split('SPI016 snapshot: ', 1)[1] for line in text.splitlines()
                                       if line.startswith('SPI016 snapshot: ')][-1])

                wait_for(lambda: name in tree(), 'native window')
                action('click', name)
                action('click', f'New Chat in {name}')
                a = context()
                action('click', f'New Chat in {name}')
                b = context()
                assert a != b
                first_b = send('inspect B', 0)
                action('click', f'Unsent chat 1 in {name}')
                first_a = send('inspect A', 0)
                for snapshot, path in [(first_a, a), (first_b, b)]:
                    assert snapshot['cwd'] == str(path) and snapshot['head'] == head
                    assert snapshot['committed.txt'] == 'committed content'
                    assert snapshot['staged-tracked.txt'] == 'committed staged baseline'
                    assert snapshot['removed.txt'] == 'committed removed baseline'
                    assert all(snapshot[f] is None for f in ['staged-only.txt', 'untracked-only.txt', 'ignored-only.txt'])
                edited_a = send('mutate A', 1)
                assert edited_a['committed.txt'] == 'chat A edit' and edited_a['cwd'] == str(a)
                action('click', f'Chat 2 in {name}')
                assert send('inspect B again', 1) == first_b
                action('click', f'Chat 1 in {name}')
                assert send('inspect A again', 2) == edited_a
                assert (project / 'committed.txt').read_text() == 'UNSTAGED DIRTY'
                assert git('status', '--porcelain', '--ignored') == original_status
                assert (project / '.git/index').read_bytes() == original_index
                records = [json.loads(p.read_text()) for p in (state / 'worktrees').glob('*/context.json')]
                assert {r['effective_path'] for r in records} == {str(a), str(b)}
                assert all(r['state'] == 'Isolated' and r['commit'] == head for r in records)
                assert all((root / 'agent' / key).read_bytes() == value for key, value in config.items())
                assert not (root / 'agent/trust.json').exists()
                assert_bound_sessions(state, root / 'agent', actual_pi=bool(args.actual_pi))
                print(f'PASS SPI016 native actual Pi: A={first_a}; B={first_b}; A edited/reused={edited_a}; '
                      'B/original unchanged; dirty/index preserved; durable context records', flush=True)
                processes = subprocess.check_output(['/bin/ps', '-axo', 'pid=,ppid='], text=True)
                children = [int(pid) for pid, parent in (line.split() for line in processes.splitlines()) if int(parent) == app.pid]
                assert len(children) == 2, f'two retained Pi children: {children}'
                action('close')
                app.wait(timeout=5)
                assert all(not alive(pid) for pid in children)
                assert sentinel.poll() is None
                assert (a / 'committed.txt').read_text() == 'chat A edit'
                print(f'Native close: exit {app.returncode}, children reaped, worktrees preserved, sentinel alive', flush=True)
                assert app.returncode == 0, f'app exit {app.returncode}: {(root / "app.log").read_text()}'
        finally:
            if app and app.poll() is None:
                try:
                    action('close')
                    app.wait(timeout=5)
                except (subprocess.SubprocessError, OSError):
                    app.kill()
                    app.wait(timeout=5)
            provider.terminate()
            provider.wait(timeout=5)
            sentinel.terminate()
            sentinel.wait(timeout=5)


if __name__ == '__main__':
    main()
