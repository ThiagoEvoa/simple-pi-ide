#!/usr/bin/env python3
"""Native unsent-draft relaunch regression, using a disposable Pi profile.

Build first: cargo build --locked --bin simple-pi-ide
Run: python3 tests/native_chat_persistence.py --evidence-dir /tmp/chat-persistence
Requires macOS GUI/Accessibility, Pi and node on PATH. Sends no prompts.
"""
import argparse
import contextlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from native_spi014 import wait_for
from native_spi022 import stop_owned_process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='chat-persistence.') as temporary, contextlib.ExitStack() as cleanup:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        for name in ['pi', 'node']:
            (root / 'bin' / name).symlink_to(Path(shutil.which(name)).resolve(strict=True))
        (root / 'agent/settings.json').write_text('{}')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([{'name': 'Persistence project', 'path': str(root / 'project')}]))
        env = {'HOME': str(root / 'home'), 'PATH': f'{root / "bin"}:/usr/bin:/bin',
               'PI_CODING_AGENT_DIR': str(root / 'agent')}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        observations = []
        draft = 'Retain this exact unsent draft after rebuilding'
        for launch in range(2):
            log = cleanup.enter_context((args.evidence_dir / f'app-{launch}.log').open('wb'))
            app = subprocess.Popen([str(repo / 'target/debug/simple-pi-ide')], env=env, stdout=log, stderr=log)
            cleanup.callback(stop_owned_process, app)

            def action(op, argument=''):
                return subprocess.check_output([str(driver), str(app.pid), op, argument], text=True)

            def observe(stage, predicate):
                def probe():
                    tree = action('tree')
                    return tree if predicate(tree) else None
                tree = wait_for(probe, stage, timeout=30)
                observations.append({'stage': stage, 'tree': tree})
                (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))
                return tree

            observe('launch selects no chat', lambda t: 'No chat selected' in t)
            if launch == 0:
                action('click', 'Persistence project')
                action('click', 'New Chat in Persistence project')
                observe('working folder prepared', lambda t: 'Effective working path:' in t)
                action('click', 'Message composer')
                subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke "{draft}"'], check=True, capture_output=True)
                observe('draft entered', lambda t: draft in t)
            else:
                observe('unsent row restored before selection', lambda t: 'Unsent chat 1 in Persistence project' in t)
                action('click', 'Unsent chat 1 in Persistence project')
                observe('exact draft restored in original folder', lambda t: draft in t and str(root / 'project') in t)
            action('close')
            app.wait(timeout=10)
            assert app.returncode == 0
            saved = json.loads((state / 'drafts.json').read_text())
            assert len(saved) == 1 and saved[0]['message'] == draft
            assert saved[0]['cwd'] == str(root / 'project')
            assert not state.joinpath('session-associations').exists(), 'unsent drafts must not open persistent Pi writers'
        print(f'PASS native draft relaunch; evidence {args.evidence_dir}')


if __name__ == '__main__':
    main()
