#!/usr/bin/env python3
"""SPI-049: /quit from an idle chat routes through the application quit guard.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi049.py --evidence-dir /tmp/spi049-native

Run A is started in project A; chat B stays idle. /quit is typed and activated
from chat B through the production composer. Stay Open must let A continue; a
repeated /quit plus Stop Runs and Quit must first latch a failed stop (the
app remains open), then wait for settlement and exit only after confirmation.
The external RPC boundary reuses SPI-024's controllable stop/settle gates.
No credentials, personal state, or pre-existing processes are touched.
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

NAMES = {o: f'SPI049 project {o}' for o in ['A', 'B']}
# Chat A has a run so it reads "Chat 1"; idle chat B has no messages yet so it
# reads "Unsent chat 2" (the sidebar labels an empty chat by its id + 1).
ROWS = {'A': f'Chat 1 in {NAMES["A"]}', 'B': f'Unsent chat 2 in {NAMES["B"]}'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi049-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project-a', 'project-b', 'children']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': NAMES[o], 'path': str(root / f'project-{o.lower()}')} for o in ['A', 'B']]))
        # The first stop attempt fails, so the guard must remain open on
        # failure; the held ack keeps settlement separate from confirmation.
        (root / 'A-fail-first').touch()
        (root / 'A-hold-ack').touch()
        executable = repo / 'tests/support/spi024_rpc.py'
        (root / 'bin/pi').write_text(
            '#!/usr/bin/python3\nimport os, sys, time\nfrom pathlib import Path\n' +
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
                for name in ['app.log', 'inbox-A.json']:
                    if (root / name).exists():
                        shutil.copy(root / name, args.evidence_dir / name)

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
                    last_tree = ''
                    def probe():
                        nonlocal last_tree
                        last_tree = action('window-tree')
                        return last_tree if predicate(last_tree) else None
                    try:
                        tree = wait_for(probe, label, timeout=timeout)
                    except AssertionError:
                        observations.append({'stage': 'FAILED: ' + label, 'tree': last_tree})
                        save()
                        raise
                    observations.append({'stage': label, 'tree': tree,
                                         'at_seconds': round(time.monotonic() - started, 3)})
                    save()
                    return tree

                def type_and_activate_quit():
                    # The production composer and slash chooser, not an internal
                    # action call: type /quit and activate it with Enter.
                    action('click', 'Message composer')
                    subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "/quit"'], check=True, capture_output=True)
                    subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke return'], check=True, capture_output=True)

                observe('owned production window', lambda t: all(n in t for n in NAMES.values()))
                # Chat A runs and stays active behind the held chunk gate.
                action('click', NAMES['A'])
                action('click', f"New Chat in {NAMES['A']}")
                observe('A context ready', lambda t: 'Shared · isolation unavailable' in t)
                observe('A defaults preview complete', lambda t: 'Next prompt model: spi024-fixture/stop-confirmation' in t)
                action('click', 'Message composer')
                subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "SPI049 run A"'], check=True, capture_output=True)
                action('click', 'Send')
                observe('A active', lambda t: 'SPI024 sentinel A' in t and 'Running…' in t)
                # Chat B stays idle.
                action('click', NAMES['B'])
                action('click', f"New Chat in {NAMES['B']}")
                observe('B context ready', lambda t: 'Shared · isolation unavailable' in t)
                assert not (root / 'inbox-B.json').exists(), 'B received no prompt'
                # /quit from idle chat B opens the same quit guard as the menu.
                type_and_activate_quit()
                observe('quit guarded from idle chat B', lambda t: 'Runs are active. Stay Open to let them continue' in t
                        and 'Stay Open' in t and 'Stop Runs and Quit' in t)
                assert not (root / 'inbox-B.json').exists(), 'the command draft was never sent to Pi'
                # Stay Open: A continues.
                action('click', 'Stay Open')
                (root / 'A-t1-chunk').touch()
                action('click', ROWS['A'])
                observe('A continued after Stay Open', lambda t: 'partial A output' in t and 'Running…' in t)
                child_pids = [int(p.name) for p in (root / 'children').iterdir() if alive(int(p.name))]
                assert child_pids, 'owned children must be alive while A runs'
                # Repeat /quit from idle chat B, then Stop Runs and Quit.
                action('click', ROWS['B'])
                type_and_activate_quit()
                observe('second quit guarded', lambda t: 'Runs are active. Stay Open to let them continue' in t)
                action('click', 'Stop Runs and Quit')
                failed = observe('failed stop keeps the app open', lambda t: 'Could not confirm stop' in t and ROWS['A'] in t)
                assert app.poll() is None, 'the app must remain open on failure'
                assert all(alive(pid) for pid in child_pids), failed
                # Retry: the second attempt is confirmed, but settlement is held.
                action('click', 'Stop Runs and Quit')
                wait_for(lambda: (root / 'A-t1-abort-2-settle.ready').exists(), 'retry settlement pending')
                observe('quit waits for every chat', lambda t: 'Stopping runs — waiting for every chat' in t and ROWS['A'] in t)
                assert app.poll() is None, 'the app must wait while settlement is held'
                assert all(alive(pid) for pid in child_pids)
                (root / 'A-t1-abort-2-settle').touch()
                wait_for(lambda: (root / 'A-t1-abort-2-ack.ready').exists(), 'confirmation acknowledgment held')
                assert app.poll() is None, 'settlement alone must not exit'
                (root / 'A-t1-abort-2-ack').touch()
                wait_for(lambda: app.poll() is not None, 'confirmed stop exits the app')
                assert app.returncode == 0, app.returncode
                wait_for(lambda: all(not alive(pid) for pid in child_pids), 'owned children exit')
                assert alive(unrelated.pid), 'quit affected an unrelated process'
                assert json.loads((root / 'inbox-A.json').read_text()) == [
                    {'message': 'SPI049 run A', 'cwd': str((root / 'project-a').resolve())}]
                assert not (root / 'inbox-B.json').exists(), 'the command draft was never sent to Pi'
                assert (root / 'project-a/spi024-sentinel.txt').read_text() == 'SPI024 file retained for A\n'
                observations.append({'stage': 'confirmed stop exited the app; children reaped; draft never sent',
                                     'exit': app.returncode, 'children': child_pids})
                save()
                print('PASS SPI-049 quit guard via /quit from idle chat B')
        finally:
            save()
            for record in (root / 'children').iterdir():
                pid = int(record.name)
                # Only this disposable fixture owns these PID records.
                if alive(pid):
                    import os
                    import signal
                    with contextlib.suppress(ProcessLookupError):
                        os.kill(pid, signal.SIGTERM)


if __name__ == '__main__':
    main()