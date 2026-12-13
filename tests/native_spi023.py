#!/usr/bin/env python3
"""SPI-023 native production composer/Send/Enter/navigation acceptance.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi023.py --evidence-dir /tmp/spi023-native

macOS GUI + Accessibility required. Scripted Pi only; no credentials or user
state. Running and post-agent_end/pre-settlement are externally gated. Actual
Stop is SPI-024; controlled stopping-state coverage lives in app unit tests.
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


RUN_REASON = ('Send unavailable while Pi is running. Keep editing; your draft stays in this chat. '
              'Nothing is sent, steered, or queued. Send it manually after the run finishes.')
DRAFT = '  Keep exact SPI023 draft  '
OTHER = 'Independent B draft'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi023-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project', 'children']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': 'SPI023 fixture', 'path': str(root / 'project')}]))
        executable = repo / 'tests/support/spi023_rpc.py'
        (root / 'bin/pi').write_text(
            '#!/usr/bin/python3\nimport os, sys\nfrom pathlib import Path\n' +
            f'Path({str(root / "children")!r}, str(os.getpid())).touch()\n' +
            f'os.execv("/usr/bin/python3", ["/usr/bin/python3", {str(executable)!r}] + sys.argv[1:])\n')
        (root / 'bin/pi').chmod(0o755)
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '300'])
        processes.callback(stop_owned_process, sentinel)
        observations = []
        started = time.monotonic()
        app = None

        def save():
            if args.evidence_dir:
                args.evidence_dir.mkdir(parents=True, exist_ok=True)
                (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))
                for name in ['app.log', 'inbox.json']:
                    if (root / name).exists():
                        shutil.copy(root / name, args.evidence_dir / name)

        try:
            env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
                   'PI_CODING_AGENT_DIR': str(root / 'agent'), 'SPI023_CONTROL_DIR': str(root)}
            with (root / 'app.log').open('wb') as log:
                app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')],
                                       env=env, stdout=log, stderr=log)
                processes.callback(stop_owned_process, app)

                def action(operation, argument=''):
                    return subprocess.check_output([str(driver), str(app.pid), operation, argument], text=True)

                def observe(label, predicate):
                    tree = wait_for(lambda: (t if predicate(t := action('tree')) else None), label)
                    observations.append({'stage': label, 'tree': tree,
                                         'at_seconds': round(time.monotonic() - started, 3)})
                    save()
                    return tree

                def type_text(value):
                    action('click', 'Message composer')
                    subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(value)}'],
                                   check=True, capture_output=True)

                def inbox():
                    return json.loads((root / 'inbox.json').read_text())

                def unchanged():
                    assert inbox() == [{'kind': 'prompt', 'message': 'Initial SPI023 prompt',
                                        'cwd': str((root / 'project').resolve())}], inbox()

                def attempt_keys():
                    action('click', 'Message composer')
                    for modifiers in ['', ' using command down', ' using control down']:
                        subprocess.run(['osascript', '-e', 'tell application "System Events" to key code 36' + modifiers],
                                       check=True, capture_output=True)
                    observe('Enter/shortcuts leave exact draft', lambda t: DRAFT in t.splitlines())

                def release(name):
                    wait_for(lambda: (root / (name + '.ready')).exists(), 'boundary at ' + name)
                    (root / name).touch()

                observe('production window', lambda t: 'SPI023 fixture' in t)
                action('click', 'SPI023 fixture')
                action('click', 'New Chat in SPI023 fixture')
                observe('context ready', lambda t: 'Shared · isolation unavailable' in t)
                type_text('Initial SPI023 prompt')
                observe('initial prompt entered', lambda t: 'Initial SPI023 prompt' in t)
                action('click', 'Send')
                observe('stream held active', lambda t: 'Turn 1 streaming' in t and 'Running…' in t)
                type_text(DRAFT)
                tree = observe('draft editable during run', lambda t: DRAFT in t.splitlines())
                assert RUN_REASON in tree, 'explicit visible/accessibility Send rationale missing: ' + tree
                action('click', 'Running…')
                attempt_keys()
                # A and B in the same project exercise chat-keyed, not project-keyed drafts.
                action('click', 'New Chat in SPI023 fixture')
                type_text(OTHER)
                observe('B owns its draft', lambda t: OTHER in t and DRAFT not in t)
                for _ in range(2):
                    action('click', 'Chat 1 in SPI023 fixture')
                    observe('A restores exact running draft', lambda t: DRAFT in t.splitlines() and OTHER not in t)
                    attempt_keys()
                    unchanged()
                    action('click', 'Unsent chat 2 in SPI023 fixture')
                    observe('B restores independent draft', lambda t: OTHER in t and DRAFT not in t)
                # Completion while B is selected never clears/auto-sends A or B.
                release('1-end')
                wait_for(lambda: (root / '1-settle.ready').exists(), 'agent_end before settlement')
                action('click', 'Chat 1 in SPI023 fixture')
                observe('agent_end is still active, not settled', lambda t: 'Turn 1 complete' in t and 'Running…' in t)
                attempt_keys()
                unchanged()
                action('click', 'Unsent chat 2 in SPI023 fixture')
                release('1-settle')
                observe('A finished while B stays unchanged', lambda t:
                        OTHER in t and 'Running · Chat 1' not in t and DRAFT not in t)
                action('click', 'Chat 1 in SPI023 fixture')
                observe('completion preserves draft and enables explicit Send', lambda t:
                        DRAFT in t.splitlines() and 'Pi response complete.' in t and 'Send' in t.splitlines())
                unchanged()
                # Next turn must be the exact original draft, including surrounding spaces.
                action('click', 'Send')
                observe('manual Send alone starts second turn', lambda t: 'Turn 2 streaming' in t)
                assert inbox() == [
                    {'kind': 'prompt', 'message': text, 'cwd': str((root / 'project').resolve())}
                    for text in ['Initial SPI023 prompt', DRAFT]], inbox()
                release('2-end')
                release('2-settle')
                observe('second turn settles without duplicates', lambda t: 'Turn 2 complete' in t and 'Pi response complete.' in t)
                assert len(inbox()) == 2, inbox()
                action('click', 'Unsent chat 2 in SPI023 fixture')
                observe('B unchanged after explicit A send', lambda t: OTHER in t and DRAFT not in t)
                children = [int(p.name) for p in (root / 'children').iterdir()]
                action('close')
                app.wait(timeout=5)
                for child in children:
                    wait_for(lambda: not alive(child), 'owned Pi reaped')
                assert sentinel.poll() is None, 'unrelated process survives'
                assert app.returncode == 0, (root / 'app.log').read_text()
                print(json.dumps({'result': 'PASS SPI023 native acceptance', 'mode': 'scripted Pi',
                                  'observations': len(observations), 'delivered': inbox(),
                                  'owned_children_reaped': children, 'sentinel_alive': True}, indent=2))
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
