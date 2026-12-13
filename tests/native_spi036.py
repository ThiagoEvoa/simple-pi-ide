#!/usr/bin/env python3
"""SPI-036 actual macOS/Pi, production Send + reported-tool links + file pane.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi036.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi036-native

Disposable HOME/profile/Git fixture; real Pi tools, controlled loopback model.
No remote-model, VoiceOver, file watching or custom-tool-schema claim.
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
    parser.add_argument('--path-case', choices=['plain', 'symlink-parent', 'missing-parent', 'absolute-parent', 'root-and-dots'], default='plain')
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi036-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'edited.txt').write_text('SPI036 before\nRetained line')
        def git(*args):
            return subprocess.check_output(['/usr/bin/git', '-C', str(project), *args], text=True).strip()
        git('init', '-b', 'fixture')
        git('add', '.')
        git('-c', 'user.name=SPI036 fixture', '-c', 'user.email=fixture@example.invalid',
            '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        # Different from the committed worktree version: no project-root fallback.
        (project / 'edited.txt').write_text('SPI036 WRONG parent content')
        (project / 'untracked.txt').write_text('SPI036 unrelated untracked sentinel')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI036 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi036_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi036-local', 'defaultModel': 'tools', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models-store.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi036-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': 'tools', 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        before = {p: p.read_bytes() for p in project.iterdir() if p.is_file()}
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

        observe('native window', lambda t: 'SPI036 project' in t)
        action('click', 'SPI036 project')
        action('click', 'New Chat in SPI036 project')
        tree = observe('isolated effective cwd ready', lambda t: 'Isolated' in t and 'Next prompt model: spi036-local/tools' in t)
        cwd = Path(next(line.removeprefix('Effective working path: ') for line in tree.splitlines()
                        if line.startswith('Effective working path: ')))
        assert cwd != project and cwd.is_dir(), cwd
        assert (cwd / 'edited.txt').read_text() == 'SPI036 before\nRetained line'
        outside = root / 'outside'
        (outside / 'deep').mkdir(parents=True)
        (cwd / 'link').symlink_to(outside / 'deep', target_is_directory=True)
        names = ['created [one].txt', 'edited.txt']
        for name in names:
            (outside / name).write_text('SPI036 WRONG SYMLINK TARGET')
        assert not (cwd / 'missing').exists()
        def reported_path(name):
            if args.path_case == 'plain':
                return name
            if args.path_case == 'symlink-parent':
                return 'link/../' + name
            if args.path_case == 'missing-parent':
                return 'missing/../' + name
            if args.path_case == 'absolute-parent':
                return str(cwd) + '/link/../' + name
            return '/../../' + str(cwd).lstrip('/') + '/missing/.././' + name + '//'
        paths = {name: reported_path(name) for name in names}
        (root / 'tool-paths.json').write_text(json.dumps(paths))
        action('click', 'Message composer')
        text('Create and edit the disposable fixture')
        action('click', 'Send')
        wait_for(lambda: (root / 'allow-tools.ready').exists(), 'model tool-call candidate', timeout=30)
        tree = observe('no file links before tool execution success', lambda t: 'Running' in t)
        assert 'Open file:' not in tree
        assert not (cwd / 'created [one].txt').exists()
        (root / 'allow-tools').touch()
        tree = observe('actual Pi write/edit paths linked while turn runs', lambda t: all(s in t for s in [
            'Open file: ' + paths['created [one].txt'], 'Open file: ' + paths['edited.txt'], 'write · Completed', 'edit · Completed', 'Running']))
        assert not (root / 'finish').exists()
        for name, expected in [('created [one].txt', 'SPI036 PI CREATED contents\nSecond line'),
                               ('edited.txt', 'SPI036 PI EDITED contents\nRetained line')]:
            assert (cwd / name).read_text() == expected
            click_visible('Open file: ' + paths[name])
            # SPI-037/038 render tracked/new contents as aligned rows, not
            # one multiline text node; absent-HEAD files are explicitly new.
            tree = observe('live Pi tool file opens: ' + name, lambda t:
                           all(line in t for line in expected.splitlines()) and
                           'Resolved path: ' + str(cwd / name) in t)
            if name == 'edited.txt':
                assert 'Working tree changes' in tree
                assert '1 − SPI036 before' in tree and '1 + SPI036 PI EDITED contents' in tree
            else:
                assert 'New file (not in HEAD)' in tree
                assert '1 + SPI036 PI CREATED contents' in tree
            assert tree.count('Read-only file pane') == 1
            assert 'SPI036 WRONG parent content' not in tree
            assert 'SPI036 WRONG SYMLINK TARGET' not in tree
            text('MUST_NOT_EDIT_SPI036')
            assert 'MUST_NOT_EDIT_SPI036' not in action('window-tree')
            assert (cwd / name).read_text() == expected
            close_pane()
        (root / 'finish').touch()
        observe('Pi turn settled', lambda t: 'Pi response complete.' in t)
        # Reopening must read current contents, not write args or old snapshots.
        (cwd / 'created [one].txt').write_text('SPI036 LIVE after Pi completion')
        click_visible('Open file: ' + paths['created [one].txt'])
        observe('reopened link reads current bytes', lambda t: 'SPI036 LIVE after Pi completion' in t)
        close_pane()
        action('click', 'Message composer')
        text('SPI036 retained draft')
        click_visible('Open file: ' + paths['edited.txt'])
        observe('pane preserves selected-chat draft', lambda t:
                'SPI036 retained draft' in t and 'SPI036 PI EDITED contents' in t)
        action('click', 'New Chat in SPI036 project')
        tree = observe('new chat has no inherited links or pane', lambda t: 'New chat · not sent' in t)
        assert 'Open file:' not in tree and 'Read-only file pane' not in tree
        action('click', 'Chat 1 in SPI036 project')
        observe('selecting original chat restores own pane and draft', lambda t:
                'Read-only file pane' in t and 'SPI036 PI EDITED contents' in t and 'SPI036 retained draft' in t)
        # Pi's own persisted records substantiate the real tool integration.
        histories = list((root / 'agent/sessions').rglob('*.jsonl'))
        assert len(histories) == 1, histories
        records = [json.loads(line) for line in histories[0].read_text().splitlines()]
        results = [r['message'] for r in records if r.get('message', {}).get('role') == 'toolResult']
        assert {r['toolName'] for r in results} == {'write', 'edit'}, results
        assert all(r['isError'] is False for r in results)
        (args.evidence_dir / 'pi-tool-results.json').write_text(json.dumps(results, indent=2))
        calls = [block for record in records if record.get('message', {}).get('role') == 'assistant'
                 for block in record['message'].get('content', []) if block.get('type') == 'toolCall']
        assert {call['arguments']['path'] for call in calls} == set(paths.values()), calls
        (args.evidence_dir / 'pi-tool-calls.json').write_text(json.dumps(calls, indent=2))
        for name in names:
            assert (outside / name).read_text() == 'SPI036 WRONG SYMLINK TARGET'
        assert not (cwd / 'missing').exists()
        for path, content in before.items():
            assert path.read_bytes() == content, path
        assert (state / 'projects.json').read_bytes() == projects
        assert {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()} == config
        assert sentinel.poll() is None
        action('close')
        app.wait(timeout=10)
        assert app.returncode == 0
        observations.append({'stage': 'PASS', 'mode': 'actual macOS/Pi 1.9.0 + controlled loopback tool-call model',
                             'path_case': args.path_case, 'app_exit': app.returncode, 'unrelated_sentinel_alive': sentinel.poll() is None,
                             'unrelated_files_and_config_unchanged': True})
        save()
        print(json.dumps(observations[-1]), flush=True)


if __name__ == '__main__':
    main()
