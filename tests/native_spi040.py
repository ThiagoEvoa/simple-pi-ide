#!/usr/bin/env python3
"""SPI-040 native macOS composer keys, real Pi, controlled loopback model.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi040.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi040-native

Only disposable profile/projects and owned processes. Production 960x640 UI,
physical keys/clicks, native AX observations and Pi's saved user messages.
No remote-provider or VoiceOver claim. Evidence persisted after each stage.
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

COMMANDS = ['/model', '/thinking', '/new', '/resume', '/name', '/session',
            '/tree', '/fork', '/clone', '/compact', '/copy', '/quit']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi040-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'sentinel.txt').write_text('SPI040 keep project unchanged\n')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI040 project', 'path': str(project)}]).encode()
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

        def key(code, modifiers=''):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to key code {code}{modifiers}'],
                           check=True, capture_output=True, timeout=10)

        def draft(value):
            action('click', 'Message composer')
            subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down'],
                           check=True, capture_output=True, timeout=10)
            text(value)

        def users():
            entries = []
            for path in (root / 'agent/sessions').rglob('*.jsonl'):
                for line in path.read_text().splitlines():
                    record = json.loads(line)
                    message = record.get('message', {})
                    if record.get('type') == 'message' and message.get('role') == 'user':
                        entries.append(message['content'])
            return entries

        def only_prompt():
            entries = users()
            assert len(entries) == 1, entries
            content = entries[0]
            assert content == [{'type': 'text', 'text': 'SPI040 real prompt'}], entries

        observe('native window', lambda t: 'SPI040 project' in t)
        action('click', 'SPI040 project')
        action('click', 'New Chat in SPI040 project')
        observe('Pi default preview ready', lambda t: 'Next prompt model: spi035-local/plain' in t)
        draft('/')
        tree = observe('slash shows exactly twelve built-ins', lambda t: 'Built-in commands' in t)
        offered = {line.split(' · ')[0] for line in tree.splitlines() if line.startswith('/') and ' · ' in line}
        assert offered == set(COMMANDS), offered
        key(125)
        observe('Down selects thinking', lambda t: '/thinking · Thinking picker · selected' in t)
        key(53)
        observe('Esc dismisses with slash intact', lambda t: 'Built-in commands' not in t and '\n/\n' in t)
        key(125)
        observe('Down reopens without sending', lambda t: 'Built-in commands' in t)
        key(115)
        key(125)
        key(125)
        observe('keyboard selects New Chat', lambda t: '/new · New Chat · selected' in t)
        key(36)
        tree = observe('one activation creates one unsent chat', lambda t: 'Unsent chat 2 in SPI040 project' in t and
                       'Write a message…' in t and 'Built-in commands' not in t)
        assert 'Unsent chat 3 in SPI040 project' not in tree
        assert not users(), users()
        assert not list((root / 'agent/sessions').rglob('*.jsonl')), 'command must not create sent history'
        # SPI-042: /resume opens the project-scoped chooser without sending;
        # unsupported input still cannot fall through as Pi prompts.
        draft('/resume')
        observe('prefix filters built-ins', lambda t: '/resume ·' in t and '/thinking ·' not in t)
        key(36)
        observe('resume opens project chooser and sends nothing', lambda t: 'Project: SPI040 project' in t and not users())
        key(53)
        observe('Esc closes chooser without sending', lambda t: 'Project: ' not in t and not users())
        draft('/unsupported')
        observe('unknown command has no built-in', lambda t: 'No matching built-in' in t)
        key(36)
        key(53)
        observe('dismissed unknown preserves input', lambda t: 'Built-in commands' not in t and '\n/unsupported\n' in t)
        key(36)
        action('click', 'Send')
        tree = action('window-tree')
        assert not users() and '\n/unsupported\n' in tree
        assert 'Unsent chat 3 in SPI040 project' not in tree
        # Real Pi streams from a fixture model until controller releases finish.
        (root / 'response.txt').write_text('SPI040 actual Pi streaming response')
        draft('SPI040 real prompt')
        action('click', 'Send')
        observe('actual Pi turn held running', lambda t: 'SPI040 actual Pi streaming response' in t and '\nStop\n' in t)
        wait_for(lambda: (root / 'stream.ready').exists(), 'provider stream gate')
        draft('SPI040 retained running draft')
        for modifiers in ['', ' using command down', ' using control down']:
            key(36, modifiers)
            observe('running draft Enter held' + modifiers, lambda t: '\nSPI040 retained running draft\n' in t and
                    '\nStop\n' in t and 'Stopping' not in t)
            only_prompt()
        draft('/new')
        observe('busy selector is paused', lambda t: 'Commands paused while Pi is busy' in t)
        key(36)
        tree = observe('busy slash Enter cannot create chat or send', lambda t: '\n/new\n' in t and '\nStop\n' in t)
        assert 'Unsent chat 3 in SPI040 project' not in tree
        only_prompt()
        key(53)
        observe('busy Esc only dismisses selector, not run', lambda t: 'Built-in commands' not in t and
                '\nStop\n' in t and 'Stopping' not in t)
        draft('SPI040 retained running draft')
        (root / 'finish').touch()
        observe('real Pi settled, draft retained', lambda t: 'Pi response complete.' in t and
                '\nSPI040 retained running draft\n' in t and '\nStop\n' not in t)
        only_prompt()
        for name, original in config.items():
            assert (root / 'agent' / name).read_bytes() == original, name
        assert (state / 'projects.json').read_bytes() == projects
        assert (project / 'sentinel.txt').read_text() == 'SPI040 keep project unchanged\n'
        assert sentinel.poll() is None
        observations.append({'stage': 'PASS', 'pi': subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip(),
                             'saved_user_messages': users(), 'config_and_project_unchanged': True,
                             'sentinel_alive': True, 'limits': 'Controlled loopback model; no remote provider or VoiceOver claim.'})
        save()
        print('PASS SPI040 native macOS, actual Pi, keyboard chooser, single New Chat and guarded Enter; evidence:', args.evidence_dir)


if __name__ == '__main__':
    main()
