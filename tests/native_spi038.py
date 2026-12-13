#!/usr/bin/env python3
"""SPI-038 new-file/content fallback: native macOS UI, actual Pi and Git.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi038.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi038-native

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
    parser.add_argument('--case', choices=['git', 'non-git', 'no-git', 'unborn'], default='git')
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi038-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        unchanged = 'SPI038 unchanged current contents\nsecond unchanged line\n'
        (project / 'unchanged.txt').write_text(unchanged)
        def git(*args):
            return subprocess.check_output(['/usr/bin/git', '-C', str(project), *args], text=True).strip()
        if args.case != 'non-git':
            git('init', '-b', 'fixture')
        if args.case in ['git', 'no-git']:
            git('add', '.')
            git('-c', 'user.name=SPI038 fixture', '-c', 'user.email=fixture@example.invalid',
                '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI038 project', 'path': str(project)}]).encode()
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
        # A truly missing Git executable, not a fake returning a failure. Pi's
        # env-node shebang still resolves through the disposable node link.
        if args.case != 'no-git':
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

        observe('native window', lambda t: 'SPI038 project' in t)
        action('click', 'SPI038 project')
        action('click', 'New Chat in SPI038 project')
        tree = observe('effective cwd ready', lambda t: 'Effective working path: /' in t and
                       'Next prompt model: spi035-local/plain' in t)
        cwd = Path(next(line.removeprefix('Effective working path: ') for line in tree.splitlines()
                        if line.startswith('Effective working path: ')))
        assert (cwd != project) == (args.case == 'git')
        if args.case == 'no-git':
            assert 'Git executable not found on PATH' in tree
        if args.case == 'unborn':
            assert 'no first commit' in tree
        new_text = 'SPI038 new current contents\nsecond new line\n'
        (cwd / 'untracked.txt').write_text(new_text)
        (cwd / 'empty-new.txt').write_text('')
        cases = [('untracked.txt', cwd / 'untracked.txt', new_text, args.case == 'git'),
                 ('unchanged.txt', cwd / 'unchanged.txt', unchanged, False)]
        if args.case == 'git':
            cases.append(('empty-new.txt', cwd / 'empty-new.txt', '', True))
            # External/non-Git and a nested unborn repository cannot borrow the
            # selected chat worktree's valid HEAD to misclassify either as new.
            outside = root / 'outside.txt'
            outside.write_text('SPI038 external current contents\n')
            cases.append((str(outside), outside, outside.read_text(), False))
            nested = cwd / 'nested-unborn'
            nested.mkdir()
            git_at(nested, 'init', '-b', 'fixture')
            target = nested / 'visible.txt'
            target.write_text('SPI038 nested unborn current contents\n')
            cases.append(('nested-unborn/visible.txt', target, target.read_text(), False))
        expected_files = {str(path): path.read_bytes() for _, path, _, _ in cases}
        index_before = git_at(cwd, 'ls-files', '--stage', '-z') if args.case != 'non-git' else None
        head = git_at(cwd, 'rev-parse', 'HEAD').strip() if args.case in ['git', 'no-git'] else None
        (root / 'response.txt').write_text('Pi response complete.')
        (root / 'finish').touch()
        action('click', 'Message composer')
        text('Open ' + ' '.join('`' + link + '`' for link, _, _, _ in cases))
        action('click', 'Send')
        observe('paths linked via actual Pi turn', lambda t: 'Pi response complete.' in t and
                all('Open file: ' + link in t for link, _, _, _ in cases))
        for link, path, contents, is_new in cases:
            click_visible('Open file: ' + link)
            if is_new:
                tree = observe('new with applicable HEAD: ' + link, lambda t:
                               'New file (not in HEAD)' in t and 'Baseline: HEAD ' + head in t and
                               ('1 + SPI038 new current contents' in t if contents else '(Empty file)' in t))
                assert 'Working tree changes' in tree
                assert '− SPI038' not in tree
                if contents:
                    assert '2 + second new line' in tree
                    left = json.loads(action('bounds', 'HEAD'))
                    right = json.loads(action('bounds', 'On disk'))
                    assert left[0] < right[0] and abs(left[1] - right[1]) < 3, (left, right)
                    observations.append({'stage': 'new file side-by-side headers', 'head': left, 'disk': right})
                    save()
            else:
                tree = observe('plain current contents: ' + link, lambda t:
                               contents in t and 'Read-only file contents' in t and 'Loading current' not in t)
                assert 'New file (not in HEAD)' not in tree
                assert 'Baseline: HEAD' not in tree and 'On disk' not in tree
                # Error diagnostics can explain Git failure but are not a diff.
                assert '\nWorking tree changes\n' not in tree
            text('MUST_NOT_EDIT_SPI038')
            assert path.read_bytes() == expected_files[str(path)]
            assert 'MUST_NOT_EDIT_SPI038' not in action('window-tree')
            assert 'Stage file' not in tree and 'Save file' not in tree
            close_pane()
        if index_before is not None:
            assert git_at(cwd, 'ls-files', '--stage', '-z') == index_before
        assert all(Path(path).read_bytes() == contents for path, contents in expected_files.items())
        assert (project / 'unchanged.txt').read_text() == unchanged
        assert (state / 'projects.json').read_bytes() == projects
        assert {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()} == config
        assert sentinel.poll() is None
        (args.evidence_dir / 'fixture-evidence.json').write_text(json.dumps({
            'case': args.case, 'head': head, 'cwd': str(cwd), 'index_preserved': index_before,
            'cases': [{'link': link, 'path': str(path), 'contents': contents, 'new': new}
                      for link, path, contents, new in cases]}, indent=2))
        action('close')
        app.wait(timeout=10)
        assert app.returncode == 0
        observations.append({'stage': 'PASS', 'case': args.case,
                             'mode': 'actual macOS/Pi + controlled loopback text model, real Git',
                             'app_exit': app.returncode, 'unrelated_sentinel_alive': sentinel.poll() is None,
                             'unrelated_files_and_config_unchanged': True})
        save()
        print(json.dumps(observations[-1]), flush=True)


if __name__ == '__main__':
    main()
