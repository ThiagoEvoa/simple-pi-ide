#!/usr/bin/env python3
"""SPI-035 production macOS UI, actual Pi + loopback text model, real files.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi035.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi035-native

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
    with tempfile.TemporaryDirectory(prefix='spi035-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project', 'external']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'relative.txt').write_text('SPI035 HEAD baseline')
        def git(*args):
            return subprocess.check_output(['/usr/bin/git', '-C', str(project), *args], text=True).strip()
        git('init', '-b', 'fixture')
        git('add', '.')
        git('-c', 'user.name=SPI035 fixture', '-c', 'user.email=fixture@example.invalid',
            '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        # SPI-037 legitimately renders HEAD. Keep the wrong parent-worktree
        # sentinel out of the committed baseline so it still detects misrouting.
        (project / 'relative.txt').write_text('SPI035 ORIGINAL parent content -- must not open')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI035 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        external = root / 'external/outside file.txt'
        external.write_text('SPI035 EXTERNAL absolute contents\nOutside project, no editor')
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

        def key(code, modifiers=''):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to key code {code} {modifiers}'],
                           check=True, capture_output=True, timeout=10)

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

        observe('native window', lambda t: 'SPI035 project' in t)
        action('click', 'SPI035 project')
        action('click', 'New Chat in SPI035 project')
        tree = observe('isolated effective cwd ready', lambda t: 'Isolated' in t and 'Next prompt model: spi035-local/plain' in t)
        cwd = Path(next(line.removeprefix('Effective working path: ') for line in tree.splitlines()
                        if line.startswith('Effective working path: ')))
        assert cwd != project and cwd.is_dir(), cwd
        relative = cwd / 'relative.txt'
        relative.write_text('SPI035 ISOLATED relative contents\nRead-only second line')
        (cwd / 'gone.txt').write_text('SPI035 vanished content -- must not render')
        private = cwd / 'private.txt'
        private.write_text('SPI035 restricted contents')
        before = {p: p.read_bytes() for p in [relative, external, private, project / 'relative.txt']}
        # Each context owns distinct paths so another occurrence cannot hide
        # an extraction gap. Keep both review regressions in the native UI.
        contexts = {
            'prose.txt': 'SPI035 prose contents',
            'parenthetical.txt': 'SPI035 parenthetical contents',
            'list.txt': 'SPI035 list contents',
            'inline.txt': 'SPI035 inline contents',
            'space name.txt': 'SPI035 spaced contents',
            'mixed.txt': 'SPI035 mixed contents',
        }
        for name, content in contexts.items():
            (cwd / name).write_text(content)
            before[cwd / name] = (cwd / name).read_bytes()
        (root / 'response.txt').write_text(
            'Read prose.txt. Open (please read parenthetical.txt before continuing).\n'
            '- list.txt\nInline `inline.txt` and "space name.txt". Mixed (read `mixed.txt`).\n'
            'Open these explicit files:\n```text\nrelative.txt\ngone.txt\n```\n'
            'Also `private.txt`, and `' + str(external) + '`; not `missing.txt`.')
        action('click', 'Message composer')
        text('Show the explicit fixture paths')
        action('click', 'Send')
        tree = observe('paths linked during actual Pi streaming', lambda t: all(s in t for s in [
            'Open file: relative.txt', 'Open file: gone.txt', 'Open file: private.txt', 'Open file: ' + str(external),
            *('Open file: ' + name for name in contexts), 'Running']))
        assert 'Open file: missing.txt' not in tree
        assert not (root / 'finish').exists()
        click_visible('Open file: relative.txt')
        observe('fenced relative path opens while streaming', lambda t:
                'SPI035 ISOLATED relative contents' in t and 'Resolved path: ' + str(relative) in t and 'Running' in t)
        assert not (root / 'finish').exists()
        close_pane()
        (root / 'finish').touch()
        observe('Pi turn settled with fenced and context links retained', lambda t: 'Pi response complete.' in t and all(
            'Open file: ' + name in t for name in ['relative.txt', 'gone.txt', *contexts]))
        for name, content in contexts.items():
            click_visible('Open file: ' + name)
            observe('context opens after completion: ' + name, lambda t:
                    content in t and 'Resolved path: ' + str(cwd / name) in t)
            close_pane()
        click_visible('Open file: gone.txt')
        observe('second fenced file opens after completion before removal', lambda t:
                'SPI035 vanished content -- must not render' in t and 'Resolved path: ' + str(cwd / 'gone.txt') in t)
        close_pane()
        # Mutate only after the links were exposed; link activation must re-read.
        (cwd / 'gone.txt').unlink()
        private.chmod(0)
        try:
            click_visible('Open file: relative.txt')
            tree = observe('relative file from effective cwd, not project root', lambda t:
                           'SPI035 ISOLATED relative contents' in t and 'Resolved path: ' + str(relative) in t)
            assert 'SPI035 ORIGINAL parent content' not in tree
            assert 'Working tree changes' in tree
            assert '1 − SPI035 HEAD baseline' in tree and '1 + SPI035 ISOLATED relative contents' in tree
            # Open focuses the read-only region. Typing cannot edit it or the
            # underlying file; Escape returns to the composer without stopping.
            text('MUST_NOT_EDIT_SPI035')
            tree = action('window-tree')
            assert 'MUST_NOT_EDIT_SPI035' not in tree
            assert relative.read_bytes() == before[relative]
            key(53)
            observe('Escape leaves pane', lambda t: 'Read-only file pane' not in t)
            text('SPI035 retained composer draft')
            observe('Escape returned focus to composer', lambda t: 'SPI035 retained composer draft' in t)
            click_visible('Open file: ' + str(external))
            tree = observe('external absolute file contents and resolved path', lambda t:
                           'SPI035 EXTERNAL absolute contents' in t and 'Resolved path: ' + str(external) in t)
            assert 'SPI035 retained composer draft' in tree
            text('MUST_NOT_EDIT_EXTERNAL_SPI035')
            assert external.read_bytes() == before[external]
            assert 'MUST_NOT_EDIT_EXTERNAL_SPI035' not in action('window-tree')
            close_pane()
            for filename, expected in [('gone.txt', 'no longer exists'), ('private.txt', 'Permission denied')]:
                click_visible('Open file: ' + filename)
                tree = observe(filename + ' helpful activation error', lambda t: expected in t and
                               'Resolved path: ' + str(cwd / filename) in t)
                assert 'SPI035 EXTERNAL absolute contents' not in tree
                assert 'SPI035 vanished content -- must not render' not in tree
                assert 'SPI035 restricted contents' not in tree
                close_pane()
        finally:
            private.chmod(0o600)
        click_visible('Open file: private.txt')
        observe('retry after repairing permissions', lambda t: 'SPI035 restricted contents' in t)
        for path, content in before.items():
            assert path.read_bytes() == content, path
        assert not (cwd / 'gone.txt').exists()
        assert (state / 'projects.json').read_bytes() == projects
        assert {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()} == config
        assert sentinel.poll() is None
        action('close')
        app.wait(timeout=10)
        assert app.returncode == 0
        observations.append({'stage': 'PASS', 'mode': 'actual macOS/Pi 1.9.0 + controlled loopback model',
                             'app_exit': app.returncode, 'unrelated_sentinel_alive': sentinel.poll() is None,
                             'files_and_config_unchanged': True})
        save()
        print(json.dumps(observations[-1]), flush=True)


if __name__ == '__main__':
    main()
