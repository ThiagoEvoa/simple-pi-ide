#!/usr/bin/env python3
"""SPI-025: native production Quit guard, with disposable scripted Pi children.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi025.py --entry cmd-q --evidence-dir /tmp/spi025-cmd-q
Repeat with --entry close or menu. --idle checks prompt-free quit.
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

NAMES = {o: f'SPI025 project {o}' for o in ['A', 'B']}
ROWS = {o: f'Chat {i} in {NAMES[o]}' for i, o in enumerate(['A', 'B'], 1)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--entry', choices=['cmd-q', 'close', 'menu', 'terminate'], default='cmd-q')
    parser.add_argument('--idle', action='store_true')
    parser.add_argument('--both-fail', action='store_true')
    parser.add_argument('--readiness', action='store_true')
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi025-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project-a', 'project-b', 'children']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': NAMES[o], 'path': str(root / f'project-{o.lower()}')} for o in ['A', 'B']]))
        if not args.readiness:
            (root / 'A-fail-first').touch()
        (root / 'A-hold-ack').touch()
        if args.both_fail:
            (root / 'B-fail-first').touch()
        executable = repo / 'tests/support/spi024_rpc.py'
        (root / 'bin/pi').write_text(
            '#!/usr/bin/python3\nimport os, sys, time\nfrom pathlib import Path\n' +
            f'Path({str(root / "children")!r}, str(os.getpid())).write_text(os.getcwd())\n' +
            (f'while not Path({str(root / "readiness-release")!r}).exists(): time.sleep(0.01)\n' if args.readiness else '') +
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

                def quit_app():
                    if args.entry == 'close':
                        action('close', 'mouse')
                    elif args.entry == 'terminate':
                        action('terminate')
                    elif args.entry == 'menu':
                        # Native menu traversal/AXPress, not an internal action call.
                        subprocess.run(['osascript', '-e', f'tell application "System Events" to tell first process whose unix id is {app.pid} to click menu item "Quit Simple Pi IDE" of menu 1 of menu bar item 2 of menu bar 1'], check=True, capture_output=True)
                    else:
                        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "q" using command down'], check=True, capture_output=True)

                def release(name):
                    wait_for(lambda: (root / (name + '.ready')).exists(), 'boundary at ' + name)
                    (root / name).touch()

                observe('owned production window', lambda t: all(n in t for n in NAMES.values()))
                if args.idle:
                    quit_app()
                    wait_for(lambda: app.poll() is not None, 'idle prompt-free quit')
                    assert app.returncode == 0, app.returncode
                    observations.append({'stage': 'idle quit exited without dialog', 'exit': app.returncode})
                else:
                    for owner in ['A', 'B']:
                        action('click', NAMES[owner])
                        action('click', f'New Chat in {NAMES[owner]}')
                        observe(f'{owner} context ready', lambda t: 'Shared · isolation unavailable' in t)
                        if not args.readiness:
                            observe(f'{owner} defaults preview complete', lambda t: 'Next prompt model: spi024-fixture/stop-confirmation' in t)
                        action('click', 'Message composer')
                        subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke "SPI025 run {owner}"'], check=True, capture_output=True)
                        action('click', 'Send')
                        if args.readiness:
                            # SPI-026 also owns a read-only preview child. Both are
                            # held by this fixture; only Send belongs to the run guard.
                            wait_for(lambda: len(list((root / 'children').iterdir())) == 2, 'owned preview and Send startup children')
                            quit_app()
                            observe('readiness guarded', lambda t: 'Stop Runs and Quit' in t)
                            action('click', 'Stop Runs and Quit')
                            observe('quit awaits readiness instead of dropping a launch', lambda t: 'Stopping runs' in t and ROWS['A'] in t)
                            (root / 'readiness-release').touch()
                            release('A-t1-abort-1-settle')
                            wait_for(lambda: (root / 'A-t1-abort-1-ack.ready').exists(), 'started run cancellation waits for ack')
                            assert app.poll() is None
                            release('A-t1-abort-1-ack')
                            wait_for(lambda: app.poll() is not None, 'readiness then confirmed stop exits')
                            assert app.returncode == 0, app.returncode
                            child_pids = [int(p.name) for p in (root / 'children').iterdir()]
                            wait_for(lambda: all(not alive(p) for p in child_pids), 'startup child reaped')
                            assert alive(unrelated.pid)
                            observations.append({'stage': 'pending readiness became a confirmed stopped run before exit', 'exit': app.returncode})
                            save()
                            print(f'PASS SPI-025 {args.entry} readiness')
                            return
                        observe(f'{owner} active', lambda t: f'SPI024 sentinel {owner}' in t and 'Running…' in t)
                    all_child_pids = [int(p.name) for p in (root / 'children').iterdir()]
                    child_pids = [pid for pid in all_child_pids if alive(pid)]
                    assert len(all_child_pids) == 4, 'each chat has a reaped preview plus its live conversation'
                    assert len(child_pids) == 2 and all(alive(p) for p in child_pids)
                    quit_app()
                    observe('quit guarded for concurrent A and B', lambda t: 'Stay Open' in t and 'Stop Runs and Quit' in t)
                    action('click', 'Stay Open')
                    for owner in ['A', 'B']:
                        release(f'{owner}-t1-chunk')
                        action('click', ROWS[owner])
                        observe(f'{owner} continued after Stay Open', lambda t: f'partial {owner} output' in t and 'Running…' in t)
                    assert all(alive(p) for p in child_pids)
                    quit_app()
                    observe('second quit guarded', lambda t: 'Stop Runs and Quit' in t)
                    action('click', 'Stop Runs and Quit')
                    failed = observe('failed stop identifies A and keeps app open', lambda t: 'Could not confirm stop' in t and ROWS['A'] in t)
                    assert app.poll() is None and all(alive(p) for p in child_pids), failed
                    # B is independently stopped even though A failed. Keep its
                    # confirmation held across retry to prove we await *every* run.
                    if args.both_fail:
                        observe('both failed chats identified', lambda t: 'Could not confirm stop' in t and all(row in t for row in ROWS.values()))
                    else:
                        wait_for(lambda: (root / 'B-t1-abort-1-settle.ready').exists(), 'B stop pending despite A failure')
                    action('click', 'Stop Runs and Quit')
                    wait_for(lambda: (root / 'A-t1-abort-2-settle.ready').exists(), 'A retry is pending')
                    assert app.poll() is None and all(alive(p) for p in child_pids)
                    release('A-t1-abort-2-settle')
                    # Settlement alone must not exit: matching successful abort response is also required.
                    wait_for(lambda: (root / 'A-t1-abort-2-ack.ready').exists(), 'A retry acknowledgment held')
                    assert app.poll() is None and all(alive(p) for p in child_pids)
                    release('A-t1-abort-2-ack')
                    observe('A confirmed but B still prevents exit', lambda t: 'Stopping runs — waiting for every chat' in t and ROWS['B'] in t and ROWS['A'] not in t)
                    assert app.poll() is None and all(alive(p) for p in child_pids)
                    release(f'B-t1-abort-{2 if args.both_fail else 1}-settle')
                    wait_for(lambda: app.poll() is not None, 'successful retry quits app')
                    assert app.returncode == 0, app.returncode
                    wait_for(lambda: all(not alive(p) for p in all_child_pids), 'owned preview and conversation children exit')
                    assert alive(unrelated.pid), 'quit affected an unrelated process'
                    for owner in ['A', 'B']:
                        assert json.loads((root / f'inbox-{owner}.json').read_text()) == [
                            {'message': f'SPI025 run {owner}', 'cwd': str((root / f'project-{owner.lower()}').resolve())}]
                        assert (root / f'project-{owner.lower()}/spi024-sentinel.txt').read_text() == f'SPI024 file retained for {owner}\n'
                    observations.append({'stage': 'successful retry exited app and both owned children; unrelated process and writes preserved', 'exit': app.returncode, 'children': child_pids})
                save()
                print(f'PASS SPI-025 {args.entry} {"idle" if args.idle else "concurrent/failure/retry"}')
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
