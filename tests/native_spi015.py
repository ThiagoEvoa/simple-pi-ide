#!/usr/bin/env python3
"""Opt-in SPI-015 native Send/draft/close acceptance on macOS.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi015.py
python3 tests/native_spi015.py --actual-pi /opt/homebrew/bin/pi

Requires GUI + Accessibility permission. All state, project files and model
configuration are disposable. Actual Pi uses a loopback fixture model, not
personal credentials or a remote model. Targets only its own app/child PIDs.
"""
import argparse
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi015-native.') as temporary:
        root = Path(temporary)
        project = root / 'selected-non-git'
        for directory in [root / 'home', root / 'agent', root / 'bin', project]:
            directory.mkdir()
        fixture_name = f'selected-only-{root.name}.txt'
        fixture_text = f'SPI015-NATIVE-READ-{root.name}'
        (project / fixture_name).write_text(fixture_text)
        assert not (repo / fixture_name).exists()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': 'SPI015 non-Git fixture', 'path': str(project.resolve())}
        ]))
        gate = root / 'release-response'
        provider = None
        if args.actual_pi:
            (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
            (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
            provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi015_provider.py'),
                                         fixture_name, str(gate)], stdout=subprocess.PIPE,
                                        stderr=subprocess.DEVNULL, text=True)
            port = int(provider.stdout.readline())
            (root / 'agent/settings.json').write_text(json.dumps({
                'defaultProvider': 'spi015-local', 'defaultModel': 'fixture-reader',
                'defaultProjectTrust': 'ask',
            }))
            (root / 'agent/auth.json').write_text('{}')
            (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi015-local': {
                'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
                'apiKey': 'fixture-not-a-secret', 'models': [{'id': 'fixture-reader',
                    'reasoning': False, 'input': ['text'], 'contextWindow': 32768,
                    'maxTokens': 1024, 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}],
            }}}))
        else:
            (root / 'bin/pi').write_text(f'''#!/usr/bin/python3
import json, os, sys, time
import uuid
session_id = str(uuid.uuid4())
identity = {{'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}}
from pathlib import Path
launch_args = sys.argv[1:]
# SPI-044: every launch additionally loads the bundled internal
# tree-navigation extension. The boundary still pins the exact launch
# contract: at most one trailing --extension argument naming the bundled
# file, and nothing else may change.
if len(launch_args) >= 2 and launch_args[-2] == '--extension':
    assert launch_args[-1].endswith('ide-tree-navigate.js')
    launch_args = launch_args[:-2]
assert launch_args in [['--mode', 'rpc'], ['--mode', 'rpc', '--no-session']]
selected = {{'provider':'fixture','id':'configured'}}
for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state': data = {{**identity, 'model':selected, 'thinkingLevel': 'off'}}
    elif kind == 'get_available_thinking_levels': data = {{'levels':['off']}}
    elif kind == 'get_available_models': data = {{'models':[selected]}}
    else: data = {{'disposition':'started'}}
    print(json.dumps({{'id':request['id'],'type':'response','command':kind,'success':True,'data':data}}), flush=True)
    if kind == 'prompt':
        Path({str(gate.with_suffix('.ready'))!r}).touch()
        deadline = time.monotonic() + 30
        while not Path({str(gate)!r}).exists() and time.monotonic() < deadline: time.sleep(0.01)
        answer = 'Scripted Pi read result: ' + Path({fixture_name!r}).read_text() + ' | cwd=' + os.getcwd()
        print(json.dumps({{'type':'message_end','message':{{'role':'assistant','content':[{{'type':'text','text':answer}}], 'stopReason':'stop'}}}}), flush=True)
        print(json.dumps({{'type':'agent_settled','aborted':False}}), flush=True)
''')
            (root / 'bin/pi').chmod(0o755)
        config_before = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        sentinel = subprocess.Popen(['/bin/sleep', '90'])
        app = None
        try:
            driver = root / 'driver'
            subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'),
                            '-o', str(driver)], check=True)
            env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
                   'PI_CODING_AGENT_DIR': str(root / 'agent')}
            with (root / 'app.log').open('wb') as log:
                app = subprocess.Popen([str(repo / 'target/debug/simple-pi-ide')], env=env, stdout=log, stderr=log)
                def action(operation, argument=''):
                    return subprocess.check_output([str(driver), str(app.pid), operation, argument], text=True)
                def type_text(text):
                    subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(text)}'],
                                   check=True, capture_output=True)
                wait_for(lambda: 'SPI015 non-Git fixture' in action('tree'), 'owned native window')
                for label in ['SPI015 non-Git fixture', 'New Chat in SPI015 non-Git fixture', 'Message composer']:
                    action('click', label)
                prompt = f'Read {fixture_name} using the read tool. Report contents; do not modify files.'
                type_text(prompt)
                wait_for(lambda: prompt in action('tree'), 'prompt in composer')
                action('click', 'Send')
                wait_for(lambda: gate.with_suffix('.ready').exists(), 'pending response barrier')
                wait_for(lambda: 'Running…' in action('tree'), 'running status')
                processes = subprocess.check_output(['/bin/ps', '-axo', 'pid=,ppid='], text=True)
                children = [int(pid) for pid, parent in (line.split() for line in processes.splitlines())
                            if int(parent) == app.pid]
                assert children, 'app must own a real RPC child'
                action('click', 'Message composer')
                type_text('next-turn-draft')
                wait_for(lambda: 'next-turn-draft' in action('tree'), 'editable draft while running')
                action('click', 'Running…')  # Disabled Send must not queue or consume the draft.
                gate.touch()
                tree = wait_for(lambda: (t if fixture_text in (t := action('tree')) else None), 'completed fixture read')
                assert 'Shared · isolation unavailable' in tree
                assert f'Effective working path: {project.resolve()}' in tree
                assert tree.index(prompt) < tree.index(fixture_text), 'user before assistant'
                assert tree.count('next-turn-draft') == 1, 'draft must not be sent/duplicated'
                assert 'Write a message…' not in tree, 'new draft must survive completion'
                assert (project / fixture_name).read_text() == fixture_text
                assert all((root / 'agent' / name).read_bytes() == value for name, value in config_before.items())
                assert not (root / 'agent/trust.json').exists()
                assert_bound_sessions(state, root / 'agent', actual_pi=bool(args.actual_pi))
                mode = 'actual Pi + loopback model' if args.actual_pi else 'scripted Pi'
                print(f"PASS SPI015 native Send acceptance ({mode}): cwd={project.resolve()}; "
                      f"fixture={fixture_text}; ordered transcript; edited draft retained; "
                      "auth/trust unchanged; sent sessions bound", flush=True)
                action('close')
                app.wait(timeout=5)
                assert all(not alive(pid) for pid in children), 'owned Pi must be reaped'
                assert sentinel.poll() is None, 'unrelated process survives'
                print(f"Native close: app exit {app.returncode}; owned children {children} reaped; "
                      "sentinel alive", flush=True)
                assert app.returncode == 0, f'app exit {app.returncode}; log: {(root / "app.log").read_text()}'
                print(f"PASS SPI015 full native check ({mode})", flush=True)
        finally:
            if app and app.poll() is None:
                try:
                    action('close')
                    app.wait(timeout=5)
                except (subprocess.SubprocessError, OSError):
                    app.kill()
                    app.wait(timeout=5)
            if provider:
                provider.terminate()
                provider.wait(timeout=5)
            sentinel.terminate()
            sentinel.wait(timeout=5)


if __name__ == '__main__':
    main()
