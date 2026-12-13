#!/usr/bin/env python3
"""SPI-024 native production Stop/Esc acceptance (macOS GUI + Accessibility).

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi024.py --evidence-dir /tmp/spi024-native
python3 tests/native_spi024.py --scenario ack-first --evidence-dir /tmp/spi024-ack-first
python3 tests/native_spi024.py --scenario delayed-ack --evidence-dir /tmp/spi024-delayed-ack
python3 tests/native_spi024.py --scenario ack-timeout --evidence-dir /tmp/spi024-ack-timeout
python3 tests/native_spi024.py --scenario rejected --evidence-dir /tmp/spi024-rejected
python3 tests/native_spi024.py --scenario silent --evidence-dir /tmp/spi024-silent
python3 tests/native_spi024.py --scenario timeout --evidence-dir /tmp/spi024-timeout
python3 tests/native_spi024.py --scenario dead --evidence-dir /tmp/spi024-dead

Scripted external Pi only; real production window/actions and filesystem effects.
The silent, timeout and ack-timeout cases exercise the actual 60-second confirmation window.
No credentials, personal state, or pre-existing processes are used or terminated.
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
from native_spi014 import alive, wait_for
from native_spi022 import stop_owned_process

WAITING = 'Stopping — waiting for Pi to confirm. Partial output and file writes are retained.'
FAILED = 'Stop could not be confirmed — the run stays visible. Press Esc or click Stop to retry.'
CONFIRMED = 'Run stopped. Partial output and file writes are retained.'
DRAFT = '  SPI024 exact retained draft  '
PARTIAL = 'SPI024 sentinel A partial A output'
NAMES = {'A': 'SPI024 project A', 'B': 'SPI024 project B'}
ROWS = {'A': 'Chat 1 in SPI024 project A', 'B': 'Chat 2 in SPI024 project B'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--scenario', choices=['delayed', 'ack-first', 'delayed-ack', 'ack-timeout', 'rejected', 'silent', 'timeout', 'dead'], default='delayed')
    parser.add_argument('--evidence-dir', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi024-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project-a', 'project-b', 'children']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': NAMES[o], 'path': str(root / f'project-{o.lower()}')} for o in ['A', 'B']]))
        mode = {'rejected': 'fail-first', 'silent': 'silent-first', 'dead': 'die-on-abort'}.get(args.scenario)
        if args.scenario in ['ack-first', 'timeout']:
            (root / 'A-ack-first').touch()
        if args.scenario in ['delayed-ack', 'ack-timeout']:
            (root / 'A-hold-ack').touch()
        if mode:
            (root / f'A-{mode}').touch()
        executable = repo / 'tests/support/spi024_rpc.py'
        (root / 'bin/pi').write_text(
            '#!/usr/bin/python3\nimport os, sys\nfrom pathlib import Path\n' +
            f'Path({str(root / "children")!r}, str(os.getpid())).write_text(os.getcwd())\n' +
            f'os.execv("/usr/bin/python3", ["/usr/bin/python3", {str(executable)!r}] + sys.argv[1:])\n')
        (root / 'bin/pi').chmod(0o755)
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        unrelated = subprocess.Popen(['/bin/sleep', '600'])
        processes.callback(stop_owned_process, unrelated)
        observations = []
        started = time.monotonic()
        app = None

        def save():
            if args.evidence_dir:
                args.evidence_dir.mkdir(parents=True, exist_ok=True)
                (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))
                for name in ['app.log', 'inbox-A.json', 'inbox-B.json']:
                    if (root / name).exists():
                        shutil.copy(root / name, args.evidence_dir / name)
                for owner in ['a', 'b']:
                    sentinel = root / f'project-{owner}/spi024-sentinel.txt'
                    if sentinel.exists():
                        shutil.copy(sentinel, args.evidence_dir / f'sentinel-{owner}.txt')

        try:
            env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
                   'PI_CODING_AGENT_DIR': str(root / 'agent'), 'SPI024_CONTROL_DIR': str(root)}
            with (root / 'app.log').open('wb') as log:
                app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')],
                                       env=env, stdout=log, stderr=log)
                processes.callback(stop_owned_process, app)

                def action(operation, argument=''):
                    return subprocess.check_output([str(driver), str(app.pid), operation, argument], text=True)

                def observe(label, predicate, timeout=10):
                    tree = wait_for(lambda: (t if predicate(t := action('tree')) else None), label, timeout=timeout)
                    observations.append({'stage': label, 'tree': tree,
                                         'at_seconds': round(time.monotonic() - started, 3)})
                    save()
                    return tree

                def key(code, modifiers=''):
                    subprocess.run(['osascript', '-e', f'tell application "System Events" to key code {code}{modifiers}'],
                                   check=True, capture_output=True)

                def type_text(text):
                    action('click', 'Message composer')
                    subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(text)}'],
                                   check=True, capture_output=True)

                def release(name):
                    wait_for(lambda: (root / (name + '.ready')).exists(), 'boundary at ' + name)
                    (root / name).touch()

                def inbox(owner):
                    return json.loads((root / f'inbox-{owner}.json').read_text())

                def unchanged():
                    for owner in ['A', 'B']:
                        assert inbox(owner) == [{'message': f'SPI024 run {owner}',
                            'cwd': str((root / f'project-{owner.lower()}').resolve())}], inbox(owner)
                    assert (root / 'project-a/spi024-sentinel.txt').read_text() == 'SPI024 file retained for A\n'

                def blocked(label):
                    tree = observe(label, lambda t: DRAFT in t.splitlines() and 'Stopping…' in t)
                    assert PARTIAL in tree and CONFIRMED not in tree, tree
                    assert 'Send unavailable while Pi is stopping.' in tree, tree
                    action('click', 'Stopping…')
                    action('click', 'Message composer')
                    for modifiers in ['', ' using command down', ' using control down']:
                        key(36, modifiers)
                    unchanged()

                observe('owned production window', lambda t: all(n in t for n in NAMES.values()))
                for owner in ['A', 'B']:
                    action('click', NAMES[owner])
                    action('click', f'New Chat in {NAMES[owner]}')
                    observe(f'{owner} context ready', lambda t: 'Shared · isolation unavailable' in t)
                    type_text(f'SPI024 run {owner}')
                    if owner == 'A':
                        # Exercise the native editor shortcuts, not AX Send.
                        key(123)  # left
                        key(124)  # right
                        key(0, ' using command down')  # select all
                        key(8, ' using command down')  # copy
                        assert subprocess.check_output(['/usr/bin/pbpaste'], text=True) == f'SPI024 run {owner}'
                        key(9, ' using command down')  # paste over selection
                        key(36)  # Enter sends
                    else:
                        action('click', 'Send')
                    observe(f'{owner} active', lambda t: f'SPI024 sentinel {owner}' in t and 'Running…' in t)
                action('click', ROWS['A'])
                release('A-t1-chunk')
                observe('A partial output before Stop', lambda t: PARTIAL in t)
                type_text(DRAFT)
                observe('draft entered during run', lambda t: DRAFT in t.splitlines())
                stop_started = time.monotonic()
                action('click', 'Stop')
                if args.scenario == 'dead':
                    tree = observe('dead Pi is unconfirmed', lambda t: 'Pi stopped or returned an invalid response.' in t)
                    assert PARTIAL in tree and DRAFT in tree and CONFIRMED not in tree, tree
                    assert "This chat's connection is closed; open New Chat to retry." in tree, tree
                    action('click', 'Send')
                    action('click', 'Message composer')
                    key(36)
                    unchanged()
                else:
                    attempt = 1
                    if args.scenario in ['rejected', 'silent']:
                        observe('failed attempt remains visible and retryable', lambda t: FAILED in t,
                                timeout=70 if args.scenario == 'silent' else 10)
                        if args.scenario == 'silent':
                            assert time.monotonic() - stop_started >= 60
                        blocked('failed stop keeps draft sending gated')
                        # Esc from the focused composer uses the production binding.
                        key(53)
                        attempt = 2
                    wait_for(lambda: (root / f'A-t1-abort-{attempt}-settle.ready').exists(), 'abort held before settlement')
                    observe('abort pending confirmation', lambda t: WAITING in t)
                    blocked('delayed confirmation keeps draft sending gated')
                    action('click', ROWS['B'])
                    tree = observe('B unaffected by A stop', lambda t: 'SPI024 sentinel B' in t and 'Running…' in t)
                    assert 'Stopping · ' + ROWS['A'] in tree and 'Running · ' + ROWS['B'] in tree, tree
                    # B produces another chunk while A remains stopping.
                    release('B-t1-chunk')
                    observe('B continues streaming while A stops', lambda t: 'SPI024 sentinel B partial B output' in t)
                    action('click', ROWS['A'])
                    if args.scenario == 'timeout':
                        observe('abort still needs confirmation within 60 seconds', lambda t: FAILED in t, timeout=70)
                        assert time.monotonic() - stop_started >= 60
                        blocked('expired confirmation still cannot send')
                        # Retry races the first accepted attempt's late settle.
                        # Either accepted attempt can confirm this run, and the
                        # queued idle abort must not settle the following turn.
                        key(53)
                    release(f'A-t1-abort-{attempt}-settle')
                    if args.scenario in ['delayed-ack', 'ack-timeout']:
                        # This gate is reached only AFTER the aborted settlement
                        # is emitted. Until its correlated ack arrives, the real
                        # UI must retain Stop/retry and block every Send path.
                        ack_gate = f'A-t1-abort-{attempt}-ack'
                        wait_for(lambda: (root / (ack_gate + '.ready')).exists(), 'settled agent awaiting abort acknowledgement')
                        assert not (root / ack_gate).exists()
                        observe('settlement alone does not confirm Stop', lambda t: WAITING in t)
                        blocked('held acknowledgement keeps draft sending gated')
                        if args.scenario == 'ack-timeout':
                            observe('missing acknowledgement fails confirmation window', lambda t: FAILED in t, timeout=70)
                            assert time.monotonic() - stop_started >= 60
                            blocked('expired acknowledgement still cannot send')
                            key(53)
                            observe('Esc retries after settlement without unlocking draft', lambda t: WAITING in t)
                        release(ack_gate)
                    tree = observe('only confirmed stop enables Send', lambda t: CONFIRMED in t and 'Send' in t.splitlines())
                    assert PARTIAL in tree and DRAFT in tree.splitlines() and WAITING not in tree, tree
                    assert 'Pi response complete.' not in tree, tree
                    unchanged()
                    # No idle abort command is sent by Esc after confirmation.
                    key(53)
                    observe('idle Escape retains confirmed state and draft', lambda t: CONFIRMED in t and DRAFT in t.splitlines())
                    unchanged()
                    action('click', 'Send')
                    wait_for(lambda: len(inbox('A')) == 2, 'retained draft delivered after explicit Send')
                    assert inbox('A')[1] == {'message': DRAFT, 'cwd': str((root / 'project-a').resolve())}, inbox('A')
                    for gate in ['chunk', 'end', 'settle']:
                        release('A-t2-' + gate)
                    tree = observe('new turn completes without stale stopped status', lambda t: 'Pi response complete.' in t)
                    assert CONFIRMED not in tree and tree.splitlines().count(PARTIAL) == 2, tree
                    assert len(inbox('A')) == 2
                action('click', ROWS['B'])
                if args.scenario == 'dead':
                    release('B-t1-chunk')
                for gate in ['end', 'settle']:
                    release('B-t1-' + gate)
                observe('B completes independently', lambda t: 'Pi response complete.' in t and 'Running…' not in t)
                assert len(inbox('B')) == 1
                assert not list((root / 'agent').iterdir()), 'fixture must not create credential/config state'
                children = [int(p.name) for p in (root / 'children').iterdir()]
                action('close')
                app.wait(timeout=5)
                for child in children:
                    wait_for(lambda: not alive(child), 'owned Pi reaped')
                assert unrelated.poll() is None, 'unrelated process survives'
                assert app.returncode == 0, (root / 'app.log').read_text()
                print(json.dumps({'result': 'PASS SPI024 native acceptance', 'mode': 'scripted Pi',
                    'scenario': args.scenario, 'observations': len(observations),
                    'owned_children_reaped': children, 'unrelated_process_alive': True,
                    'elapsed_seconds': round(time.monotonic() - started, 3)}, indent=2))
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
