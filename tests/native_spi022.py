#!/usr/bin/env python3
"""SPI-022 production native multi-project Send/switch/stream acceptance.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi022.py --evidence-dir /tmp/spi022-scripted
python3 tests/native_spi022.py --actual-pi /opt/homebrew/bin/pi
python3 tests/native_spi022.py --fail-b

Requires macOS GUI + Accessibility. Only the external Pi executable (default)
or model endpoint (--actual-pi) is controlled. Independent gates hold each
chunk and settlement until native visible assertions permit it. No user state,
credentials, or pre-existing processes are used. Not a VoiceOver session.
"""
import argparse
import contextlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from support.session_assertions import assert_bound_sessions
from native_spi014 import alive, wait_for


NAMES = {'A': 'SPI022 project A', 'B': 'SPI022 project B'}
ROWS = {'A': 'Chat 1 in SPI022 project A', 'B': 'Chat 3 in SPI022 project B'}
IDLE = 'Unsent chat 2 in SPI022 project A'


def stop_owned_process(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--actual-pi', type=Path)
    parser.add_argument('--fail-b', action='store_true')
    parser.add_argument('--evidence-dir', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi022-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project-a', 'project-b', 'children']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': NAMES[owner], 'path': str(root / f'project-{owner.lower()}')}
            for owner in ['A', 'B']]))
        if args.fail_b:
            (root / 'fail-B').touch()
        provider = None
        if args.actual_pi:
            executable = args.actual_pi.resolve(strict=True)
            (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
            provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi022_provider.py'), str(root)],
                                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            processes.callback(stop_owned_process, provider)
            port = int(provider.stdout.readline())
            (root / 'agent/settings.json').write_text(json.dumps({
                'defaultProvider': 'spi022-local', 'defaultModel': 'concurrent-streams',
                'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
            (root / 'agent/auth.json').write_text('{}')
            (root / 'agent/models-store.json').write_text('{}')
            (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi022-local': {
                'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
                'apiKey': 'fixture-not-a-secret', 'models': [{'id': 'concurrent-streams',
                    'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                    'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        else:
            executable = repo / 'tests/support/spi022_rpc.py'
        (root / 'bin/pi').write_text(
            '#!/usr/bin/python3\nimport os, sys\nfrom pathlib import Path\n' +
            f'Path({str(root / "children")!r}, str(os.getpid())).write_text(os.getcwd())\n' +
            f'os.execv({str(executable)!r}, [{str(executable)!r}] + sys.argv[1:])\n')
        (root / 'bin/pi').chmod(0o755)
        config_before = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        # Scripted startup gates also establish that checking activity belongs
        # to A after navigation; actual Pi startup is not artificially delayed.
        (root / 'project-b-startup').touch()
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '300'])
        processes.callback(stop_owned_process, sentinel)
        app = None
        started = time.monotonic()
        observations = []

        def save():
            if args.evidence_dir:
                args.evidence_dir.mkdir(parents=True, exist_ok=True)
                (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))
                if (root / 'app.log').exists():
                    shutil.copy(root / 'app.log', args.evidence_dir / 'app.log')

        try:
            env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
                   'PI_CODING_AGENT_DIR': str(root / 'agent'), 'SPI022_CONTROL_DIR': str(root)}
            with (root / 'app.log').open('wb') as log:
                app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')],
                                       env=env, stdout=log, stderr=log)
                processes.callback(stop_owned_process, app)

                def action(operation, argument=''):
                    return subprocess.check_output([str(driver), str(app.pid), operation, argument], text=True)

                def observe(label, predicate):
                    tree = wait_for(lambda: (t if predicate(t := action('tree')) else None), label)
                    # Inspect actual native row subtrees, not only a flat
                    # globally qualified label that could be placed elsewhere.
                    lines = tree.splitlines()
                    rows = {}
                    for owner, number in [('A', 1), ('B', 3)]:
                        row = next((name for name in [ROWS[owner], f'Unsent chat {number} in {NAMES[owner]}']
                                    if name in lines), None)
                        if row:
                            rows[row] = action('tree', row)
                            for status in ['Checking Pi', 'Running']:
                                scoped = f'{status} · {row}'
                                assert (scoped in rows[row].splitlines()) == (scoped in lines), rows
                    if IDLE in lines:
                        rows[IDLE] = action('tree', IDLE)
                        assert not any(status in rows[IDLE] for status in ['Checking Pi', 'Running'])
                    observations.append({'at_seconds': round(time.monotonic() - started, 3),
                                         'stage': label, 'tree': tree, 'sidebar_rows': rows})
                    save()
                    return tree

                def indicators(tree, running):
                    lines = tree.splitlines()
                    for owner in ['A', 'B']:
                        if (f'Running · {ROWS[owner]}' in lines) != (owner in running):
                            return False
                    return all(f'{status} · {IDLE}' not in lines for status in ['Running', 'Checking Pi'])

                def visible(owner, text, running):
                    def matches(tree):
                        lines = tree.splitlines()
                        other = 'B' if owner == 'A' else 'A'
                        return (indicators(tree, running) and lines.count(text) == 1 and
                                f'SPI022 run {owner}' in lines and f'SPI022 run {other}' not in lines and
                                not any(line.startswith(f'{other}-first') for line in lines))
                    return observe(f'{owner}: {text}; running {sorted(running)}', matches)

                def release(name):
                    wait_for(lambda: (root / (name + '.ready')).exists(), f'boundary waiting at {name}')
                    (root / name).touch()

                def send(owner):
                    observe('working context prepared', lambda t: 'Shared · isolation unavailable' in t)
                    action('click', 'Message composer')
                    subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke "SPI022 run {owner}"'],
                                   check=True, capture_output=True)
                    observe(f'{owner} prompt entered', lambda t: f'SPI022 run {owner}' in t)
                    action('click', 'Send')

                observe('owned production window', lambda t: all(name in t for name in NAMES.values()))
                action('click', NAMES['A'])
                action('click', f"New Chat in {NAMES['A']}")
                send('A')
                if not args.actual_pi:
                    observe('A checking before navigation', lambda t: f'Checking Pi · Unsent chat 1 in {NAMES["A"]}' in t)
                    action('click', NAMES['B'])
                    observe('A checking stays on A in empty B view', lambda t:
                            f'Checking Pi · Unsent chat 1 in {NAMES["A"]}' in t and 'No chat selected' in t)
                    release('project-a-startup')
                    action('click', NAMES['A'])
                release('A-chunk-1')
                visible('A', 'A-first ', {'A'})
                action('click', f"New Chat in {NAMES['A']}")
                observe('idle chat has no run and no A transcript', lambda t:
                        IDLE in t and indicators(t, {'A'}) and 'A-first ' not in t and 'SPI022 run A' not in t)
                action('click', NAMES['B'])
                action('click', f"New Chat in {NAMES['B']}")
                send('B')
                release('B-chunk-1')
                visible('B', 'B-first ', {'A', 'B'})
                # Deliver each chat's next chunk while its peer is selected.
                release('A-chunk-2')
                wait_for(lambda: (root / 'A-chunk-3.ready').exists(), 'A second emitted in background')
                visible('B', 'B-first ', {'A', 'B'})
                action('click', ROWS['A'])
                visible('A', 'A-first A-second ', {'A', 'B'})
                release('B-chunk-2')
                wait_for(lambda: (root / 'B-chunk-3.ready').exists(), 'B second emitted in background')
                visible('A', 'A-first A-second ', {'A', 'B'})
                # Repeat both chat-row and project-header switches, including idle C.
                for _ in range(2):
                    action('click', NAMES['B'])
                    visible('B', 'B-first B-second ', {'A', 'B'})
                    action('click', IDLE)
                    observe('idle C remains empty with A/B running', lambda t:
                            indicators(t, {'A', 'B'}) and 'SPI022 run A' not in t and 'SPI022 run B' not in t)
                    action('click', ROWS['A'])
                    visible('A', 'A-first A-second ', {'A', 'B'})
                action('click', ROWS['B'])
                release('A-chunk-3')
                release('A-end')
                if not args.actual_pi:
                    wait_for(lambda: (root / 'A-settle.ready').exists(), 'A end is not settlement')
                    visible('B', 'B-first B-second ', {'A', 'B'})
                    release('A-settle')
                tree = visible('B', 'B-first B-second ', {'B'})
                assert 'Pi response complete.' not in tree, 'A completion must not mark B complete'
                action('click', NAMES['A'])
                # Header restores A, not C (A was most recently selected).
                tree = visible('A', 'A-first A-second A-last.', {'B'})
                assert 'Pi response complete.' in tree and 'Running…' in tree, tree
                action('click', ROWS['B'])
                release('B-chunk-3')
                visible('B', 'B-first B-second B-last.', {'B'})
                action('click', ROWS['A'])
                release('B-end')
                if not args.actual_pi and not args.fail_b:
                    wait_for(lambda: (root / 'B-settle.ready').exists(), 'B settlement gate')
                    visible('A', 'A-first A-second A-last.', {'B'})
                    release('B-settle')
                visible('A', 'A-first A-second A-last.', set())
                action('click', ROWS['B'])
                tree = visible('B', 'B-first B-second B-last.', set())
                outcome = ('Pi could not complete the response.' if args.actual_pi else
                           'Pi stopped or returned an invalid response.') if args.fail_b else 'Pi response complete.'
                assert outcome in tree and 'Running…' not in tree, tree
                action('click', IDLE)
                observe('idle C remains empty after both runs', lambda t:
                        indicators(t, set()) and 'SPI022 run A' not in t and 'SPI022 run B' not in t and
                        'Pi response complete.' not in t and 'Pi stopped' not in t)
                assert {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()} == config_before
                assert_bound_sessions(state, root / 'agent', actual_pi=bool(args.actual_pi))
                receipts = list((root / 'children').iterdir())
                children = [int(p.name) for p in receipts]
                # New Chat's read-only previews are already reaped. Only the
                # two persistent conversations should remain live after runs.
                retained = [p for p in receipts if alive(int(p.name))]
                assert len(retained) == 2, [p.name for p in retained]
                assert {Path(p.read_text()).resolve() for p in retained} == {
                    (root / 'project-a').resolve(), (root / 'project-b').resolve()}
                action('close')
                app.wait(timeout=5)
                for child in children:
                    wait_for(lambda: not alive(child), 'owned Pi reaped')
                assert sentinel.poll() is None, 'unrelated process survives'
                assert app.returncode == 0, (root / 'app.log').read_text()
                print(json.dumps({'result': 'PASS SPI022 native acceptance',
                                  'mode': 'actual Pi + concurrent loopback model' if args.actual_pi else 'scripted Pi',
                                  'fail_b': args.fail_b, 'observations': len(observations),
                                  'close_exit': app.returncode, 'owned_children_reaped': children,
                                  'sentinel_alive': True}, indent=2), flush=True)
        finally:
            if app and app.poll() is None:
                try:
                    action('close')
                    app.wait(timeout=5)
                except (subprocess.SubprocessError, OSError):
                    app.kill()
                    app.wait(timeout=5)
            for receipt in (root / 'children').iterdir():
                wait_for(lambda: not alive(int(receipt.name)), 'fixture child cleanup')
            save()


if __name__ == '__main__':
    main()
