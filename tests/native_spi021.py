#!/usr/bin/env python3
"""SPI-021 production native Send/disclosure/progress/error + actual CLI comparison.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi021.py
python3 tests/native_spi021.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi021-actual

macOS GUI + terminal Accessibility required. Only external Pi/model boundaries
are controlled. Actual mode executes installed Pi's bash tool with a loopback
model, then compares its tool trace to installed Pi CLI --mode json --print.
No inherited credentials, personal Pi config, or project resources.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from native_spi014 import alive, wait_for

EFFECT = '''import sys, time
from pathlib import Path
root = Path(__file__).parent
if sys.argv[1] == 'fail':
    print('SPI021 deliberate harmless failure', flush=True)
    sys.exit(7)
def gate(name):
    (root / (name + '.ready')).touch()
    deadline = time.monotonic() + 30
    while not (root / name).exists():
        if time.monotonic() > deadline: sys.exit(5)
        time.sleep(0.01)
gate('progress')
print('SPI021 exposed progress: first batch', flush=True)
gate('finish')
for i in range(120): print(f'SPI021 line {i:03d} ' + 'safe-output-' * 8)
print('OUTPUT-END', flush=True)
'''


def canonical_tools(events):
    starts = {e['toolCallId']: e for e in events if e['type'] == 'tool_execution_start'}
    return [{'id': e['toolCallId'], 'name': e['toolName'], 'args': starts[e['toolCallId']]['args'],
             'content': e['result'].get('content', []), 'isError': e['isError']}
            for e in events if e['type'] == 'tool_execution_end']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--actual-pi', type=Path)
    parser.add_argument('--evidence-dir', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi021-native.') as temporary:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': 'SPI021 tools fixture', 'path': str(root / 'project')}
        ]))
        provider = None
        if args.actual_pi:
            (root / 'effect.py').write_text(EFFECT)
            (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
            (root / 'bin/pi').write_text('#!/bin/sh\necho $$ > ' + str(root / 'child.pid') + '\nexec "' +
                                        str(args.actual_pi.resolve(strict=True)) + '" "$@"\n')
            (root / 'bin/pi').chmod(0o755)
            provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi021_provider.py'), str(root)],
                                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            port = int(provider.stdout.readline())
            (root / 'agent/settings.json').write_text(json.dumps({
                'defaultProvider': 'spi021-local', 'defaultModel': 'tool-fixture',
                'defaultProjectTrust': 'ask', 'retry': {'enabled': False},
            }))
            (root / 'agent/auth.json').write_text('{}')
            (root / 'agent/models-store.json').write_text('{}')
            (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi021-local': {
                'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
                'apiKey': 'fixture-not-a-secret', 'models': [{'id': 'tool-fixture', 'reasoning': False,
                    'input': ['text'], 'contextWindow': 32768, 'maxTokens': 2048,
                    'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}],
            }}}))
            extensions = root / 'agent/extensions'
            extensions.mkdir()
            # Trusted disposable agent extension records actual Pi lifecycle events.
            # Tool events pass unchanged through Pi 1.9's toJsonEvent/RPC adapter.
            (extensions / 'trace.js').write_text(
                "import fs from 'node:fs';\nexport default function(pi) {\n" +
                "for (const type of ['tool_execution_start','tool_execution_update','tool_execution_end']) {\n" +
                f"pi.on(type, e => {{ fs.appendFileSync({json.dumps(str(root / 'trace.jsonl'))}, JSON.stringify(e) + '\\n'); }});\n" +
                "}\n}\n")
        else:
            (root / 'bin/pi').symlink_to(repo / 'tests/support/spi021_rpc.py')
        config_before = {str(p.relative_to(root / 'agent')): p.read_bytes()
                         for p in (root / 'agent').rglob('*') if p.is_file()}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '180'])
        app = None
        child = None
        observations = []
        try:
            env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
                   'PI_CODING_AGENT_DIR': str(root / 'agent'), 'SPI021_CONTROL_DIR': str(root)}
            with (root / 'app.log').open('wb') as log:
                app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')],
                                       env=env, stdout=log, stderr=log)
                def action(operation, argument=''):
                    return subprocess.check_output([str(driver), str(app.pid), operation, argument], text=True)

                def observe(expected, label):
                    tree = wait_for(lambda: (t if expected in (t := action('tree')) else None), label)
                    assert all(s not in tree for s in ['STALE-SPI021', 'SPI021-INTERNAL', 'SPI021-INCOMPLETE']), tree
                    observations.append(label)
                    return tree

                def release(name):
                    wait_for(lambda: (root / (name + '.ready')).exists(), f'waiting at {name}')
                    (root / name).touch()

                def records():
                    return [json.loads(line) for line in (root / 'trace.jsonl').read_text().splitlines()]

                wait_for(lambda: 'SPI021 tools fixture' in action('tree'), 'owned native window')
                action('click', 'SPI021 tools fixture')
                action('click', 'New Chat in SPI021 tools fixture')
                action('click', 'Message composer')
                subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "Harmless long tool and error"'],
                               check=True, capture_output=True)
                observe('Harmless long tool and error', 'composer input')
                action('click', 'Send')
                wait_for(lambda: (root / 'child.pid').exists(), 'owned Pi child')
                child = int((root / 'child.pid').read_text())
                tree = observe('bash · Running', 'running before any output')
                assert 'OUTPUT-END' not in tree and 'Arguments (Pi-reported)' not in tree
                collapsed_state = action('expanded', 'Expand bash tool long').strip()
                assert collapsed_state in ['false', 'unavailable']
                action('click', 'Expand bash tool long')
                expanded_state = action('expanded', 'Collapse bash tool long').strip()
                assert expanded_state in ['true', 'unavailable']
                tree = observe('Arguments (Pi-reported)', 'inspect running arguments')
                start = next(e for e in records() if e['type'] == 'tool_execution_start' and e['toolCallId'] == 'long')
                # Match all reported args, not a shortened header/command preview.
                expected_args = json.dumps(start['args'], indent=2, ensure_ascii=False, sort_keys=True)
                assert expected_args in tree, (expected_args, tree)
                release('progress')
                observe('SPI021 exposed progress: first batch', 'inspect exposed partial content while running')
                assert 'bash · Running' in action('tree')
                # Space closes, Enter reopens using the focused native disclosure.
                action('click', 'Collapse bash tool long')
                subprocess.run(['osascript', '-e', 'tell application "System Events" to key code 36'], check=True, capture_output=True)
                observe('Collapse bash tool long', 'native keyboard Enter expands')
                subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke space'], check=True, capture_output=True)
                observe('Expand bash tool long', 'native keyboard Space collapses')
                release('finish')
                if not args.actual_pi:
                    release('settle')
                tree = observe('Pi response complete.', 'turn complete despite individual tool error')
                assert 'bash · Completed' in tree and 'bash · Error' in tree and 'Running…' not in tree
                assert 'OUTPUT-END' not in tree, 'long output collapsed after finishing'
                # Each disclosure is reachable by scrolling the transcript, rather
                # than clicking clipped/out-of-window accessibility coordinates.
                action('scroll', 'Chat transcript\t-10000')
                action('click', 'Expand bash tool fail')
                tree = observe('SPI021 deliberate harmless failure', 'inspect error and final status')
                assert 'Command exited with code 7' in tree and 'Error output' in tree
                error_events = [e for e in records() if e.get('toolCallId') == 'fail']
                error_tool = canonical_tools(error_events)[0]
                assert json.dumps(error_tool['args'], indent=2, ensure_ascii=False, sort_keys=True) in tree
                for block in error_tool['content']:
                    assert block['text'] in tree, 'exact full error content must be inspectable'
                for event in error_events:
                    if event['type'] == 'tool_execution_update':
                        for block in event['partialResult'].get('content', []):
                            assert block['text'] in tree, 'exposed error-tool progress retained'
                action('click', 'Collapse bash tool fail')
                action('scroll', 'Chat transcript\t10000')
                action('click', 'Expand bash tool long')
                tree = observe('OUTPUT-END', 'inspect complete long output')
                assert expected_args in tree, 'arguments survive terminal result and disclosure changes'
                trace = records()
                tools = canonical_tools(trace)
                assert [t['isError'] for t in tools] == [False, True]
                for block in tools[0]['content']:
                    assert block['text'] in tree, 'exact full final result must be accessible'
                # Focus the details scroll region, then End/Home. Geometry proves
                # visible content moves; AX alone also exposes clipped full text.
                output = tools[0]['content'][0]['text']
                action('scroll', 'Chat transcript\t-10000')
                viewport = json.loads(action('bounds', 'Chat transcript'))
                details = json.loads(action('bounds', 'Details for bash tool long'))
                action('scroll', 'Chat transcript\t' + str(round(viewport[1] - details[1] + 8)))
                action('click', 'Details for bash tool long')
                before = json.loads(action('bounds-last', output))
                subprocess.run(['osascript', '-e', 'tell application "System Events" to key code 119'], check=True, capture_output=True)
                after = wait_for(lambda: (b if (b := json.loads(action('bounds-last', output)))[1] < before[1] else None), 'keyboard End scrolls full output')
                details = json.loads(action('bounds', 'Details for bash tool long'))
                assert abs(after[1] + after[3] - details[1] - details[3]) < 4, (after, details)
                observations.append('keyboard End reaches final output line without truncation')
                subprocess.run(['osascript', '-e', 'tell application "System Events" to key code 115'], check=True, capture_output=True)
                wait_for(lambda: json.loads(action('bounds-last', output))[1] > after[1], 'keyboard Home returns to args')
                for event in trace:
                    if event['type'] == 'tool_execution_update' and event['toolCallId'] == 'long':
                        for block in event['partialResult'].get('content', []):
                            assert block['text'] in tree, 'every exposed progress content snapshot retained'
                native_trace = trace
                cli_result = None
                if args.actual_pi:
                    # Same built-in tool command, same disposable project/config,
                    # actual CLI JSON event mode; completion timings may differ.
                    result = subprocess.run([str(args.actual_pi.resolve()), '--mode', 'json', '--print', '--no-session',
                                             'Harmless long tool and error'], cwd=root / 'project', env=env,
                                            capture_output=True, text=True, timeout=90)
                    assert result.returncode == 0, result.stderr
                    (root / 'cli.jsonl').write_text(result.stdout)
                    cli_trace = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]
                    assert canonical_tools(cli_trace) == tools, 'native Pi tool args/full outputs/errors differ from actual CLI'
                    cli_result = {'command': 'pi --mode json --print --no-session "Harmless long tool and error"',
                                  'exit': result.returncode, 'exact_tool_records_matched': len(tools),
                                  'native_tool_events': len(native_trace),
                                  'cli_tool_events': sum(e['type'].startswith('tool_execution_') for e in cli_trace),
                                  'output_sha256': hashlib.sha256(output.encode()).hexdigest()}
                    observations.append('actual Pi CLI exact tool IDs/names/args/full output/isError match production native transcript')
                config_after = {str(p.relative_to(root / 'agent')): p.read_bytes()
                                for p in (root / 'agent').rglob('*') if p.is_file()}
                assert config_after == config_before, 'disposable Pi configuration changed/session persisted'
                report = {'result': 'PASS SPI021 native Send/tool/progress/error acceptance',
                          'mode': 'installed Pi + loopback model' if args.actual_pi else 'scripted external Pi',
                          'observations': observations, 'cli_comparison': cli_result,
                          'native_AXExpanded': {'collapsed': collapsed_state, 'expanded': expanded_state},
                          'accessibility_limit': 'GPUI/accesskit macOS does not export AXExpanded; Expand/Collapse labels convey state. No VoiceOver walkthrough.' if 'unavailable' in [collapsed_state, expanded_state] else 'No VoiceOver walkthrough.'}
                print(json.dumps(report, indent=2), flush=True)
                if args.evidence_dir:
                    args.evidence_dir.mkdir(parents=True, exist_ok=True)
                    (args.evidence_dir / 'acceptance.json').write_text(json.dumps(report, indent=2))
                    (args.evidence_dir / 'native-trace.jsonl').write_text('\n'.join(json.dumps(e) for e in native_trace) + '\n')
                    if args.actual_pi:
                        shutil.copyfile(root / 'cli.jsonl', args.evidence_dir / 'cli.jsonl')
                action('close')
                app.wait(timeout=5)
                wait_for(lambda: not alive(child), 'owned Pi reaped')
                assert sentinel.poll() is None, 'unrelated process survives'
                print(f'Native close: exit {app.returncode}; owned child reaped; sentinel alive', flush=True)
                if args.evidence_dir:
                    (args.evidence_dir / 'close.json').write_text(json.dumps({
                        'exit_code': app.returncode, 'owned_child_reaped': True, 'unrelated_sentinel_alive': True}, indent=2))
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
