#!/usr/bin/env python3
"""SPI-037 production macOS UI, actual Pi + loopback text model, real files.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi037.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi037-native

Requires GUI/Accessibility. Uses only disposable projects/profile/files; never
closes other apps or kills processes not created by this fixture. Observations
persist incrementally. No remote model, VoiceOver or file-watching claim.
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
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi037-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'relative.txt').write_text('first HEAD\nretained\nlast HEAD\n')
        def git(*args):
            return subprocess.check_output(['/usr/bin/git', '-C', str(project), *args], text=True).strip()
        git('init', '-b', 'fixture')
        git('add', '.')
        git('-c', 'user.name=SPI037 fixture', '-c', 'user.email=fixture@example.invalid',
            '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI037 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi035_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi035-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models-store.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi035-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': 'plain', 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'LANG': 'en_US.UTF-8'}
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

        def text(value):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(value)}'],
                           check=True, capture_output=True, timeout=10)

        def click_visible(label):
            # Native window stays its production 960x640 size. Scroll the
            # transcript through actual wheel input if a link is clipped.
            transcript = json.loads(action('bounds', 'Chat transcript'))
            for _ in range(20):
                bounds = json.loads(action('bounds', label))
                midpoint = bounds[1] + bounds[3] / 2
                if transcript[1] + 2 < midpoint < transcript[1] + transcript[3] - 2:
                    action('click', label)
                    return
                action('scroll', 'Chat transcript\t' + ('-100' if midpoint > transcript[1] else '100'))
            raise AssertionError('Cannot reach transcript link: ' + label)

        def close_pane():
            action('click', 'Close file pane')
            observe('file pane closed', lambda t: 'Read-only file pane' not in t)

        baseline = 'first HEAD\nretained\nlast HEAD\n'
        def git_at(cwd, *arguments):
            return subprocess.check_output(['/usr/bin/git', '-C', str(cwd), *arguments], text=True)

        def open_relative():
            click_visible('Open file: relative.txt')

        def send_path():
            action('click', 'Message composer')
            text('Open relative.txt')
            action('click', 'Send')
            observe('path linked after actual Pi response', lambda t: 'Open file: relative.txt' in t and 'Pi response complete.' in t)

        observe('native window', lambda t: 'SPI037 project' in t)
        action('click', 'SPI037 project')
        action('click', 'New Chat in SPI037 project')
        tree = observe('isolated effective cwd A ready', lambda t: 'Isolated' in t and 'Next prompt model: spi035-local/plain' in t)
        cwd_a = Path(next(line.removeprefix('Effective working path: ') for line in tree.splitlines()
                          if line.startswith('Effective working path: ')))
        assert cwd_a != project
        target_a = cwd_a / 'relative.txt'
        target_a.write_text('first STAGED\nretained\nlast HEAD\n')
        git_at(cwd_a, 'add', 'relative.txt')
        target_a.write_text('first STAGED\nretained\nlast UNSTAGED\n')
        index_a = git_at(cwd_a, 'show', ':relative.txt')
        head_a = git_at(cwd_a, 'rev-parse', 'HEAD').strip()
        (root / 'response.txt').write_text('Open relative.txt')
        (root / 'finish').touch()
        send_path()
        open_relative()
        tree = observe('net staged and unstaged edits side by side against HEAD', lambda t: all(s in t for s in [
            'Working tree changes', 'Baseline: HEAD ' + head_a, 'HEAD', 'On disk',
            '1 − first HEAD', '1 + first STAGED', '3 − last HEAD', '3 + last UNSTAGED']))
        # External geometry assertions substantiate side-by-side, not stacked.
        left = json.loads(action('bounds', '1 − first HEAD'))
        right = json.loads(action('bounds', '1 + first STAGED'))
        assert left[0] < right[0] and abs(left[1] - right[1]) < 3, (left, right)
        observations.append({'stage': 'aligned side-by-side geometry', 'HEAD': left, 'on_disk': right})
        save()
        text('MUST_NOT_EDIT_SPI037')
        assert target_a.read_text() == 'first STAGED\nretained\nlast UNSTAGED\n'
        assert 'MUST_NOT_EDIT_SPI037' not in action('window-tree')
        close_pane()
        target_a.write_text(baseline)
        open_relative()
        tree = observe('staged edit reversed on disk shows current contents without a diff',
                       lambda t: baseline in t and 'Working tree changes' not in t)
        assert 'STAGED' not in tree and 'UNSTAGED' not in tree
        assert git_at(cwd_a, 'show', ':relative.txt') == index_a
        close_pane()
        target_a.write_text('first WORKTREE A\nretained\nlast HEAD\n')
        open_relative()
        observe('A snapshot ready', lambda t: '1 + first WORKTREE A' in t)
        action('click', 'Message composer')
        text('SPI037 retained A draft')
        action('click', 'New Chat in SPI037 project')
        tree = observe('isolated effective cwd B ready', lambda t: 'New chat · not sent' in t and 'Next prompt model: spi035-local/plain' in t)
        cwd_b = Path(next(line.removeprefix('Effective working path: ') for line in tree.splitlines()
                          if line.startswith('Effective working path: ')))
        assert cwd_b != cwd_a and cwd_b != project
        assert (cwd_b / 'relative.txt').read_text() == baseline
        target_b = cwd_b / 'relative.txt'
        target_b.write_text('first WORKTREE B\nretained\nlast HEAD\n')
        git_at(cwd_b, 'add', 'relative.txt')
        git_at(cwd_b, '-c', 'user.name=SPI037 fixture', '-c', 'user.email=fixture@example.invalid',
               '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable B baseline')
        head_b = git_at(cwd_b, 'rev-parse', 'HEAD').strip()
        assert head_b != head_a
        target_b.write_text('first B DISK\nretained\nlast HEAD\n')
        send_path()
        open_relative()
        tree = observe('B uses its own HEAD and disk rather than A or project', lambda t: all(s in t for s in [
            'Working tree changes', '1 − first WORKTREE B', '1 + first B DISK', 'Baseline: HEAD ' + head_b]))
        assert 'WORKTREE A' not in tree and 'SPI037 retained A draft' not in tree
        action('click', 'Chat 1 in SPI037 project')
        tree = observe('A retains its own pane, baseline, disk snapshot and draft', lambda t: all(s in t for s in [
            '1 − first HEAD', '1 + first WORKTREE A', 'Baseline: HEAD ' + head_a, 'SPI037 retained A draft']))
        assert 'WORKTREE B' not in tree and 'B DISK' not in tree
        assert git_at(cwd_a, 'show', ':relative.txt') == index_a
        assert (project / 'relative.txt').read_text() == baseline
        assert (state / 'projects.json').read_bytes() == projects
        assert {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()} == config
        assert sentinel.poll() is None
        (args.evidence_dir / 'git-evidence.json').write_text(json.dumps({
            'head_a': head_a, 'head_b': head_b, 'index_a_unchanged': index_a,
            'disk_a': target_a.read_text(), 'disk_b': target_b.read_text(),
            'worktree_a': str(cwd_a), 'worktree_b': str(cwd_b)}, indent=2))
        action('close')
        app.wait(timeout=10)
        assert app.returncode == 0
        observations.append({'stage': 'PASS', 'mode': 'actual macOS/Pi + controlled loopback text model, real Git',
                             'app_exit': app.returncode, 'unrelated_sentinel_alive': sentinel.poll() is None,
                             'unrelated_files_and_config_unchanged': True})
        save()
        print(json.dumps(observations[-1]), flush=True)


if __name__ == '__main__':
    main()
