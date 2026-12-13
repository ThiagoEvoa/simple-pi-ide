#!/usr/bin/env python3
"""SPI-039 open-pane refresh: native macOS UI, actual Pi and Git.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi039.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi039-native

Requires GUI/Accessibility. Uses only disposable projects/profile/files; never
closes other apps or kills processes not created by this fixture. Observations
persist incrementally. No remote model or VoiceOver claim. Refresh uses bounded periodic reads.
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
    parser.add_argument('--case', choices=['git', 'non-git'], default='git')
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi039-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        unchanged = 'SPI039 HEAD contents\n'
        (project / 'unchanged.txt').write_text(unchanged)
        def git(*args):
            return subprocess.check_output(['/usr/bin/git', '-C', str(project), *args], text=True).strip()
        if args.case == 'git':
            git('init', '-b', 'fixture')
            git('add', '.')
            git('-c', 'user.name=SPI039 fixture', '-c', 'user.email=fixture@example.invalid',
                '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI039 project', 'path': str(project)}]).encode()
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
        # Actual Git when needed; no shell shim. Pi's env-node shebang
        # resolves through the disposable node link in both cases.
        if args.case == 'git':
            (root / 'bin/git').symlink_to('/usr/bin/git')
        env = {'HOME': str(root / 'home'), 'PATH': str(root / 'bin'),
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

        def git_at(cwd, *arguments):
            return subprocess.check_output(['/usr/bin/git', '-C', str(cwd), *arguments], text=True)

        def cwd_from(tree):
            return Path(next(line.removeprefix('Effective working path: ') for line in tree.splitlines()
                             if line.startswith('Effective working path: ')))

        def send_paths():
            action('click', 'Message composer')
            text('Open unchanged.txt other.txt')
            action('click', 'Send')
            observe('paths linked via actual Pi turn', lambda t: 'Pi response complete.' in t and
                    'Open file: unchanged.txt' in t and 'Open file: other.txt' in t)

        def current(marker):
            return observe('current on-disk contents: ' + marker, lambda t:
                           ('1 + ' + marker in t if args.case == 'git' else marker + '\n' in t) and
                           'Loading current' not in t)

        observe('native window', lambda t: 'SPI039 project' in t)
        action('click', 'SPI039 project')
        action('click', 'New Chat in SPI039 project')
        tree = observe('effective cwd A ready', lambda t: 'Effective working path: /' in t and
                       'Next prompt model: spi035-local/plain' in t)
        cwd_a = cwd_from(tree)
        assert (cwd_a != project) == (args.case == 'git')
        path = cwd_a / 'unchanged.txt'
        other = cwd_a / 'other.txt'
        other.write_text('SPI039 other file current\n')
        (root / 'response.txt').write_text('Pi response complete.')
        (root / 'finish').touch()
        send_paths()
        click_visible('Open file: unchanged.txt')
        observe('initial plain contents', lambda t: unchanged in t and 'Working tree changes' not in t)
        # No clicks, reactivation or selection changes between these disk
        # operations and their external accessibility assertions.
        path.write_text('SPI039 external edit\n')
        tree = current('SPI039 external edit')
        if args.case == 'git':
            assert '1 − SPI039 HEAD contents' in tree
            git_at(cwd_a, 'add', 'unchanged.txt')
            index = git_at(cwd_a, 'show', ':unchanged.txt')
        else:
            index = None
        path.write_text(unchanged)
        tree = observe('revert to HEAD clears change view without reopening', lambda t:
                       unchanged in t and 'Working tree changes' not in t and 'On disk' not in t)
        assert 'SPI039 external edit' not in tree
        if index is not None:
            assert git_at(cwd_a, 'show', ':unchanged.txt') == index
        path.unlink()
        tree = observe('removed file replaces stale contents with error', lambda t: 'no longer exists' in t)
        assert unchanged not in tree and 'Baseline: HEAD' not in tree and 'On disk' not in tree
        path.write_text('SPI039 recovered\n')
        tree = current('SPI039 recovered')
        assert 'no longer exists' not in tree
        path.write_bytes(b'broken\0data')
        tree = observe('binary replacement removes previous contents', lambda t: 'binary data' in t)
        assert 'SPI039 recovered' not in tree and 'Baseline: HEAD' not in tree
        replacement = cwd_a / 'replacement.tmp'
        replacement.write_text('SPI039 atomic replacement\n')
        replacement.replace(path)
        current('SPI039 atomic replacement')
        if args.case == 'git':
            # Disk unchanged; advance only HEAD and verify the diff disappears.
            git_at(cwd_a, 'add', 'unchanged.txt')
            git_at(cwd_a, '-c', 'user.name=SPI039 fixture', '-c', 'user.email=fixture@example.invalid',
                   '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable updated HEAD')
            tree = observe('HEAD-only change clears diff', lambda t: 'SPI039 atomic replacement\n' in t and
                           'Working tree changes' not in t)
            head_a = git_at(cwd_a, 'rev-parse', 'HEAD').strip()
            index = git_at(cwd_a, 'ls-files', '--stage', '-z')
            # Keep A open while selecting B's separate worktree and same path.
            action('click', 'New Chat in SPI039 project')
            tree = observe('effective cwd B ready', lambda t: 'New chat · not sent' in t and
                           'Next prompt model: spi035-local/plain' in t)
            cwd_b = cwd_from(tree)
            assert cwd_b != cwd_a and cwd_b != project
            path_b = cwd_b / 'unchanged.txt'
            (cwd_b / 'other.txt').write_text('SPI039 other B\n')
            send_paths()
            click_visible('Open file: unchanged.txt')
            path_b.write_text('SPI039 worktree B refresh\n')
            tree = current('SPI039 worktree B refresh')
            path.write_text('SPI039 worktree A while hidden\n')
            assert 'SPI039 worktree A while hidden' not in action('window-tree')
            action('click', 'Chat 1 in SPI039 project')
            tree = current('SPI039 worktree A while hidden')
            assert 'SPI039 worktree B refresh' not in tree and 'Baseline: HEAD ' + head_a in tree
            assert 'Resolved path: ' + str(path) in tree
            assert git_at(cwd_a, 'ls-files', '--stage', '-z') == index
            assert (project / 'unchanged.txt').read_text() == unchanged
        # At the default 960x640 size the diff leaves this second link clipped;
        # close to reach it. Scripted GPUI coverage switches files while open.
        close_pane()
        click_visible('Open file: other.txt')
        current('SPI039 other file current')
        path.unlink()
        other.write_text('SPI039 other after switch\n')
        tree = current('SPI039 other after switch')
        assert 'no longer exists' not in tree and 'SPI039 worktree A while hidden' not in tree
        close_pane()
        other.write_text('SPI039 changed after close\n')
        action('click', 'Message composer')
        text('SPI039 composer still usable')
        tree = observe('closed pane stays closed and composer usable', lambda t:
                       'SPI039 composer still usable' in t and 'Read-only file pane' not in t)
        assert (state / 'projects.json').read_bytes() == projects
        assert {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()} == config
        assert sentinel.poll() is None
        (args.evidence_dir / 'fixture-evidence.json').write_text(json.dumps({
            'case': args.case, 'worktree_a': str(cwd_a), 'original_project_contents': unchanged,
            'index_preserved_at_validation': index}, indent=2))
        action('close')
        app.wait(timeout=10)
        assert app.returncode == 0
        observations.append({'stage': 'PASS', 'case': args.case,
                             'mode': 'actual macOS/Pi + controlled loopback text model, real Git/filesystem',
                             'app_exit': app.returncode, 'unrelated_sentinel_alive': sentinel.poll() is None,
                             'unrelated_config_unchanged': True})
        save()
        print(json.dumps(observations[-1]), flush=True)


if __name__ == '__main__':
    main()
