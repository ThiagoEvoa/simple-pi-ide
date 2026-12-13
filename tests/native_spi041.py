#!/usr/bin/env python3
"""SPI-041 native macOS slash settings pickers, real Pi, loopback reasoning model.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi041.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi041-native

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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi041-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'sentinel.txt').write_text('SPI041 keep project unchanged\n')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI041 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi028_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi041-local', 'defaultModel': 'reasoner', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models-store.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi041-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': name, 'reasoning': True, 'compat': {'supportsReasoningEffort': True}, 'input': ['text'],
                 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}
                for name in ['reasoner', 'reasoner-next']]}}}))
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
            assert content == [{'type': 'text', 'text': 'SPI028 A1'}], entries

        observe('native window', lambda t: 'SPI041 project' in t)
        action('click', 'SPI041 project')
        action('click', 'New Chat in SPI041 project')
        observe('Pi default preview ready', lambda t: 'Next prompt model: spi041-local/reasoner' in t
                and 'Next thinking: off' in t)
        draft('/m')
        observe('keyboard prefix chooses model command', lambda t: '/model · Model picker · selected' in t)
        key(36)
        observe('slash opens existing model picker without changing draft or settings', lambda t:
                'Available models for next prompt' in t and 'Built-in commands' not in t
                and '\n/m\n' in t and 'Next prompt model: spi041-local/reasoner' in t)
        key(125)
        observe('browsing alone does not confirm model', lambda t: 'Next prompt model: spi041-local/reasoner' in t)
        key(36)
        observe('model confirmed and command consumed', lambda t: 'Next prompt model: spi041-local/reasoner-next' in t
                and 'Available models for next prompt' not in t and 'Write a message…' in t
                and 'Next thinking: off' in t)
        # Focus returns to the composer: no click before the next slash command.
        text('/thinking')
        observe('thinking command typed with keyboard focus restored', lambda t: '/thinking · Thinking picker · selected' in t)
        key(36)
        observe('slash opens existing thinking picker', lambda t: 'Available thinking for next prompt' in t
                and 'Use thinking high for next prompt' in t and '\n/thinking\n' in t)
        # High is supported by Pi for this loopback reasoner, not inferred by IDE.
        key(119)
        observe('browsing alone does not confirm thinking', lambda t: 'Next thinking: off' in t)
        key(36)
        observe('thinking confirmed and command consumed', lambda t: 'Next thinking: high' in t
                and 'Available thinking for next prompt' not in t and 'Write a message…' in t)
        for command, picker in [('/model', 'Available models for next prompt'),
                                ('/thinking', 'Available thinking for next prompt')]:
            text(command)
            observe(command + ' ready for second selection', lambda t: command + ' ·' in t)
            key(36)
            observe(command + ' second picker opens', lambda t: picker in t)
            key(115)  # browse to Home, but do not confirm
            key(53)   # Escape cancels and restores focus
            observe(command + ' cancel preserves exact draft and settings', lambda t: picker not in t
                    and '\n' + command + '\n' in t and 'Built-in commands' not in t
                    and 'Next prompt model: spi041-local/reasoner-next' in t and 'Next thinking: high' in t)
            # Reopen and immediately confirm: the current value is selected,
            # not the Home cursor left by the cancelled second selection.
            subprocess.run(['osascript', '-e', 'tell application "System Events" to key code 49 using control down'],
                           check=True, capture_output=True, timeout=10)
            observe(command + ' selector reopens', lambda t: 'Built-in commands' in t)
            key(36)
            observe(command + ' picker reopens', lambda t: picker in t)
            key(36)
            observe(command + ' current selection confirmed without change', lambda t:
                    picker not in t and 'Write a message…' in t and 'Next prompt model: spi041-local/reasoner-next' in t
                    and 'Next thinking: high' in t)
        assert not users(), users()
        assert not list((root / 'agent/sessions').rglob('*.jsonl')), 'commands must not create sent history'
        text('SPI028 A1')  # Existing disposable reasoning provider's recognized prompt.
        observe('ordinary prompt ready', lambda t: '\nSPI028 A1\n' in t)
        action('click', 'Send')
        observe('actual Pi uses confirmed settings', lambda t: 'A1 response from reasoner-next' in t
                and 'Pi · spi041-local/reasoner-next · thinking high' in t and '\nStop\n' in t)
        delivered = json.loads((root / 'A1-request.json').read_text())
        assert delivered['model'] == 'reasoner-next', delivered
        assert delivered['thinking'] == 'high', delivered
        assert delivered['prompt'] == [{'type': 'text', 'text': 'SPI028 A1'}], delivered
        shutil.copy(root / 'A1-request.json', args.evidence_dir / 'delivered-prompt.json')
        (root / 'A1-release').touch()
        observe('real Pi settled', lambda t: 'Pi response complete.' in t and '\nStop\n' not in t)
        only_prompt()
        for name, original in config.items():
            assert (root / 'agent' / name).read_bytes() == original, name
        assert (state / 'projects.json').read_bytes() == projects
        assert (project / 'sentinel.txt').read_text() == 'SPI041 keep project unchanged\n'
        assert sentinel.poll() is None
        observations.append({'stage': 'PASS', 'pi': subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip(),
                             'saved_user_messages': users(), 'config_and_project_unchanged': True,
                             'sentinel_alive': True, 'limits': 'Controlled loopback model; no remote provider or VoiceOver claim.'})
        save()
        print('PASS SPI041 native macOS, actual Pi, keyboard model/thinking confirm/cancel and delivered settings; evidence:', args.evidence_dir)


if __name__ == '__main__':
    main()
