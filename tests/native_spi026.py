#!/usr/bin/env python3
"""SPI-026 native new-chat defaults/options through the production binary.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi026.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi026-actual
python3 tests/native_spi026.py --evidence-dir /tmp/spi026-scripted
Actual Pi uses a disposable profile, local model definitions and no network calls.
Scripted mode also offers a different model when the selected one is removed.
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
    parser.add_argument('--actual-pi', type=Path)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi026-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': 'SPI026 defaults fixture', 'path': str(root / 'project')}]))
        settings = {'defaultProvider': 'spi026-local', 'defaultModel': 'distinct-reasoner',
                    'defaultThinkingLevel': 'high', 'defaultProjectTrust': 'ask'}
        (root / 'agent/settings.json').write_text(json.dumps(settings))
        (root / 'agent/auth.json').write_text('{}')
        models = {'providers': {'spi026-local': {'baseUrl': 'http://127.0.0.1:1/v1',
            'api': 'openai-completions', 'apiKey': 'disposable-not-a-secret',
            'models': [{'id': 'distinct-reasoner', 'reasoning': True, 'input': ['text'],
                        'contextWindow': 32768, 'maxTokens': 1024,
                        'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}
        model_file = root / 'agent/models.json'
        model_file.write_text(json.dumps(models))
        if args.actual_pi:
            (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
            (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        else:
            (root / 'bin/pi').write_text('''#!/usr/bin/python3
import json, os, sys
from pathlib import Path
launch_args = sys.argv[1:]
# SPI-044: every launch additionally loads the bundled internal
# tree-navigation extension. The boundary still pins the exact launch
# contract: at most one trailing --extension argument naming the bundled
# file, and nothing else may change.
if len(launch_args) >= 2 and launch_args[-2] == '--extension':
    assert launch_args[-1].endswith('ide-tree-navigate.js')
    launch_args = launch_args[:-2]
assert launch_args == ['--mode', 'rpc', '--no-session']
agent = Path(os.environ['PI_CODING_AGENT_DIR'])
settings = json.loads((agent / 'settings.json').read_text())
selected = {'provider': settings['defaultProvider'], 'id': settings['defaultModel']}
models = json.loads((agent / 'models.json').read_text())['providers']['spi026-local']['models']
choices = [dict(m, provider='spi026-local') for m in models]
# An unrelated option must never replace a missing reported selection.
choices.append({'provider': 'spi026-local', 'id': 'other-choice'})
for line in sys.stdin:
    r = json.loads(line)
    data = {'get_state': {'model': selected, 'thinkingLevel': settings['defaultThinkingLevel']},
            'get_available_models': {'models': choices},
            'get_available_thinking_levels': {'levels': ['off', 'high']}}.get(r['type'])
    if data is None: sys.exit(4)
    print(json.dumps({'id': r['id'], 'type': 'response', 'command': r['type'], 'success': True, 'data': data}), flush=True)
''')
            (root / 'bin/pi').chmod(0o755)
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        observations = []

        def save():
            if args.evidence_dir:
                args.evidence_dir.mkdir(parents=True, exist_ok=True)
                (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))
                shutil.copy(root / 'app.log', args.evidence_dir / 'app.log')

        env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
               'PI_CODING_AGENT_DIR': str(root / 'agent')}
        with (root / 'app.log').open('wb') as log:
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
                    result = wait_for(probe, stage, timeout=25)
                except AssertionError:
                    observations.append({'stage': 'FAILED: ' + stage, 'tree': last})
                    save()
                    raise
                observations.append({'stage': stage, 'tree': result})
                save()
                return result

            try:
                observe('production window', lambda t: 'SPI026 defaults fixture' in t)
                action('click', 'SPI026 defaults fixture')
                action('click', 'New Chat in SPI026 defaults fixture')
                initial = observe('actual defaults before any Send', lambda t:
                    'Next prompt model: spi026-local/distinct-reasoner' in t and 'Next thinking: high' in t)
                assert 'Recommended' not in initial
                action('click', 'Inspect Pi choices')
                offered = observe('Pi choices inspected', lambda t:
                    'Available models (Pi)' in t and 'spi026-local/distinct-reasoner' in t and 'Available thinking levels (Pi)' in t)
                assert 'high' in offered and 'off' in offered
                if not args.actual_pi:
                    assert 'other-choice' in offered
                # Remove the configured model from this disposable profile.
                models['providers']['spi026-local']['models'] = []
                model_file.write_text(json.dumps(models))
                action('click', 'New Chat in SPI026 defaults fixture')
                missing = observe('removed selection explicitly unavailable', lambda t:
                    'Next prompt model unavailable' in t and 'No replacement was selected by the IDE' in t)
                assert 'Recommended' not in missing
                if not args.actual_pi:
                    assert 'distinct-reasoner' in missing
                    assert 'Next prompt model: spi026-local/other-choice' not in missing
                assert json.loads((root / 'agent/settings.json').read_text()) == settings
                assert (root / 'agent/auth.json').read_text() == '{}'
                # No prompt/session or provider network request is needed to inspect defaults.
                assert not list((root / 'agent').glob('sessions/**/*.jsonl'))
                observations.append({'stage': 'profile unchanged; no saved conversation created',
                                     'boundary': 'actual Pi' if args.actual_pi else 'scripted RPC'})
                print('PASS SPI-026 ' + ('actual Pi' if args.actual_pi else 'scripted RPC'))
            finally:
                save()


if __name__ == '__main__':
    main()
