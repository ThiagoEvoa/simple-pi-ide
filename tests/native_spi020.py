#!/usr/bin/env python3
"""SPI-020 native Send/stream/error checks. Requires macOS GUI + Accessibility.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi020.py
python3 tests/native_spi020.py --actual-pi /opt/homebrew/bin/pi

By default only the Pi executable is scripted. --actual-pi uses installed Pi
and a controlled loopback model instead. Production Send, RPC adapter,
transcript rendering and native accessibility are real. No personal Pi state.
Each next chunk/completion is held until the preceding render was observed.
"""
import argparse
import json
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from support.session_assertions import assert_bound_sessions
from native_spi014 import alive, wait_for


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--actual-pi', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi020-native.') as temporary:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': 'SPI020 stream fixture', 'path': str(root / 'project')}
        ]))
        provider = None
        if args.actual_pi:
            (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
            (root / 'bin/pi').write_text(
                '#!/bin/sh\necho $$ > ' + str(root / 'child.pid') + '\nexec "' +
                str(args.actual_pi.resolve(strict=True)) + '" "$@"\n')
            (root / 'bin/pi').chmod(0o755)
            provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi020_provider.py'), str(root)],
                                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            port = int(provider.stdout.readline())
            (root / 'agent/settings.json').write_text(json.dumps({
                'defaultProvider': 'spi020-local', 'defaultModel': 'stream-fixture',
                'defaultProjectTrust': 'ask', 'retry': {'enabled': False},
            }))
            (root / 'agent/auth.json').write_text('{}')
            # Pi's model registry initializes this harmless local cache on lookup.
            (root / 'agent/models-store.json').write_text('{}')
            (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi020-local': {
                'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
                'apiKey': 'fixture-not-a-secret', 'models': [{'id': 'stream-fixture',
                    'reasoning': False, 'input': ['text'], 'contextWindow': 32768,
                    'maxTokens': 1024, 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}],
            }}}))
        else:
            (root / 'bin/pi').symlink_to(repo / 'tests/support/spi020_rpc.py')
        config_before = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'),
                        '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '180'])
        app = None
        child = None
        started = time.monotonic()
        observations = []
        try:
            env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
                   'PI_CODING_AGENT_DIR': str(root / 'agent'), 'SPI020_CONTROL_DIR': str(root)}
            with (root / 'app.log').open('wb') as log:
                app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')],
                                       env=env, stdout=log, stderr=log)
                def action(operation, argument=''):
                    return subprocess.check_output([str(driver), str(app.pid), operation, argument], text=True)

                def observe(expected, label):
                    tree = wait_for(lambda: (t if expected in (t := action('tree')) else None), label)
                    assert 'SPI020-secret-diagnostic' not in tree and 'STALE-SPI020' not in tree, tree
                    observations.append({'at_seconds': round(time.monotonic() - started, 3),
                                         'stage': label, 'displayed': expected})
                    return tree

                def send(prompt):
                    action('click', 'Message composer')
                    subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(prompt)}'],
                                   check=True, capture_output=True)
                    observe(prompt, 'composer prompt')
                    action('click', 'Send')

                def release(name):
                    wait_for(lambda: (root / (name + '.ready')).exists(), f'waiting at {name}')
                    (root / name).touch()

                wait_for(lambda: 'SPI020 stream fixture' in action('tree'), 'owned native window')
                action('click', 'SPI020 stream fixture')
                action('click', 'New Chat in SPI020 stream fixture')
                for turn, prompt, pieces in [(1, 'Stream three pieces', ['First ', 'second ', 'third.']),
                                             (2, 'Fail after two pieces', ['Error ', 'partial.'])]:
                    send(prompt)
                    wait_for(lambda: (root / 'child.pid').exists(), 'owned RPC child')
                    child = int((root / 'child.pid').read_text())
                    combined = ''
                    for index, piece in enumerate(pieces, 1):
                        if turn == 1 and index == 2:
                            # Updates must follow their owning chat, not whatever
                            # transcript/draft happens to be selected when they arrive.
                            action('click', 'New Chat in SPI020 stream fixture')
                            action('click', 'Message composer')
                            subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "Other chat draft"'],
                                           check=True, capture_output=True)
                        release(f'{turn}-chunk-{index}')
                        if turn == 1 and index == 2:
                            wait_for(lambda: (root / '1-chunk-3.ready').exists(), 'second chunk emitted')
                            tree = observe('Other chat draft', 'unrelated selected chat retains its draft')
                            assert 'First ' not in tree and 'Stream three pieces' not in tree, tree
                            action('click', 'Chat 1 in SPI020 stream fixture')
                        combined += piece
                        tree = observe(combined, f'turn {turn} partial {index} before completion')
                        assert tree.count(combined) == 1, tree
                        assert 'Running…' in tree, tree
                        assert 'Pi response complete.' not in tree, tree
                        assert not (root / f'{turn}-end').exists()
                        if turn == 2:
                            assert tree.count('First second third.') == 1 and 'Stream three pieces' in tree, tree
                    release(f'{turn}-end')
                    if not args.actual_pi:
                        # Even message_end/agent_end must not complete the run early.
                        wait_for(lambda: (root / f'{turn}-settle.ready').exists(), 'settlement barrier')
                        tree = observe(combined, f'turn {turn} message_end before settlement')
                        assert 'Running…' in tree and tree.count(combined) == 1, tree
                        release(f'{turn}-settle')
                    outcome = 'Pi response complete.' if turn == 1 else 'Pi could not complete the response.'
                    tree = observe(outcome, f'turn {turn} terminal outcome')
                    assert tree.count(combined) == 1 and prompt in tree, tree
                    assert 'Running…' not in tree, tree
                    if turn == 2:
                        assert tree.count('First second third.') == 1 and 'Stream three pieces' in tree, tree
                action('click', 'Unsent chat 2 in SPI020 stream fixture')
                tree = observe('Other chat draft', 'unrelated chat still unchanged after both turns')
                assert 'First second third.' not in tree and 'Error partial.' not in tree, tree
                config_after = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
                assert config_after == config_before, 'Disposable config/auth changed'
                assert_bound_sessions(state, root / 'agent', actual_pi=bool(args.actual_pi))
                print(json.dumps({'result': 'PASS SPI020 native Send/stream/error acceptance',
                                  'mode': 'actual Pi + loopback model' if args.actual_pi else 'scripted Pi',
                                  'observations': observations}, indent=2), flush=True)
                action('close')
                app.wait(timeout=5)
                wait_for(lambda: not alive(child), 'owned Pi reaped')
                assert sentinel.poll() is None, 'unrelated process survives'
                print(f'Native close: exit {app.returncode}; owned child reaped; sentinel alive', flush=True)
                assert app.returncode == 0, (root / 'app.log').read_text()
        finally:
            if app and app.poll() is None:
                try:
                    action('close')
                    app.wait(timeout=5)
                except (subprocess.SubprocessError, OSError):
                    app.kill()
                    app.wait(timeout=5)
            if child:
                wait_for(lambda: not alive(child), 'fixture child cleanup')
            if provider:
                provider.terminate()
                provider.wait(timeout=5)
            sentinel.terminate()
            sentinel.wait(timeout=5)


if __name__ == '__main__':
    main()
