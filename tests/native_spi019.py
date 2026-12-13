#!/usr/bin/env python3
"""SPI-019 native macOS acceptance, real Send/Continue/Cancel and owned children.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi019.py [--actual-pi /opt/homebrew/bin/pi]
Requires GUI + terminal Accessibility permission. No inherited keys/config.
"""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from support.session_assertions import assert_bound_sessions
from native_spi014 import alive, wait_for


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi019-native.') as temporary:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'shared', 'git', 'starts']:
            (root / name).mkdir()
        for name in ['shared', 'git']:
            (root / name / 'MARKER.txt').write_text('SPI019-' + name)
        alias = root / 'shared-alias'
        alias.symlink_to(root / 'shared', target_is_directory=True)
        def git(*arguments):
            subprocess.run(['/usr/bin/git', '-C', str(root / 'git'), *arguments], check=True,
                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        git('init', '-b', 'fixture')
        git('add', '.')
        git('-c', 'user.name=SPI019', '-c', 'user.email=fixture@example.invalid',
            '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': 'SPI019 shared', 'path': str(alias)},
            {'name': 'SPI019 Git', 'path': str(root / 'git')},
        ]))
        provider = None
        if args.actual_pi:
            provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi019_provider.py'),
                                         str(root)], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                        text=True)
            port = int(provider.stdout.readline())
            (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
            (root / 'agent/settings.json').write_text(json.dumps({
                'defaultProvider': 'spi019-local', 'defaultModel': 'fixture-concurrency',
                'defaultProjectTrust': 'ask'}))
            (root / 'agent/auth.json').write_text('{}')
            (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi019-local': {
                'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
                'apiKey': 'fixture-not-a-secret', 'models': [{'id': 'fixture-concurrency',
                    'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                    'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        # Startup receipt is an OS-process effect before RPC/configuration. It
        # establishes that Send/Cancel cannot secretly launch a writer child.
        # SPI-026's allowed read-only New Chat preview is awaited separately.
        executable = root / 'bin/pi'
        script = f'''#!/usr/bin/python3
import json, os, sys
import uuid
session_id = str(uuid.uuid4())
identity = {{'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}}
from pathlib import Path
Path({str(root / 'starts')!r}, str(os.getpid()) + '.json').write_text(json.dumps(
    {{'pid':os.getpid(), 'cwd':os.getcwd()}}))
'''
        if args.actual_pi:
            script += f'os.execv({str(args.actual_pi.resolve(strict=True))!r}, ["pi", *sys.argv[1:]])\n'
        else:
            inspection = (repo / 'tests/support/spi019_effect.py').read_text()
            script += f'''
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
def emit(record): print(json.dumps(record), flush=True)
for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state': data = {{**identity, 'model':selected, 'thinkingLevel': 'off'}}
    elif kind == 'get_available_thinking_levels': data = {{'levels':['off']}}
    elif kind == 'get_available_models': data = {{'models':[selected]}}
    elif kind == 'prompt': data = {{'disposition':'started'}}
    else: raise RuntimeError('unexpected command')
    emit({{'id':request['id'],'type':'response','command':kind,'success':True,'data':data}})
    if kind == 'prompt':
        import contextlib, io
        result = io.StringIO()
        with contextlib.redirect_stdout(result):
            exec({inspection!r}, {{'EVIDENCE_ROOT':{str(root)!r},'LABEL':request['message']}})
        emit({{'type':'message_end','message':{{'role':'assistant','content':[{{'type':'text','text':result.getvalue().strip()}}], 'stopReason':'stop'}}}})
        emit({{'type':'agent_settled','aborted':False}})
'''
        executable.write_text(script)
        executable.chmod(0o755)
        before = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'),
                        '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '600'])
        app = None
        try:
            env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
                   'PI_CODING_AGENT_DIR': str(root / 'agent')}
            with (root / 'app.log').open('wb') as log:
                app = subprocess.Popen([str(repo / 'target/debug/simple-pi-ide')], env=env,
                                       stdout=log, stderr=log)
                def action(operation, argument=''):
                    return subprocess.check_output([str(driver), str(app.pid), operation, argument], text=True)
                def tree(): return action('tree')
                def click(label): action('click', label)
                def type_text(text):
                    subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(text)}'],
                                   check=True, capture_output=True)
                def draft(label, replace=False):
                    click('Message composer')
                    if replace:
                        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down',
                                        '-e', 'tell application "System Events" to key code 51'],
                                       check=True, capture_output=True)
                    type_text(label)
                    wait_for(lambda: label in tree(), 'draft ' + label)
                def new_chat(project):
                    click(project)
                    click(f'New Chat in {project}')
                    wait_for(lambda: 'Effective working path: Not ready' not in tree(), 'working context')
                    wait_for(lambda: 'Next prompt model: ' in tree(), 'read-only defaults preview completed')
                def active(label):
                    return wait_for(lambda: json.loads(p.read_text()) if (p := root / f'active-{label}.json').exists() else None,
                                    'active ' + label)
                def release(label):
                    (root / ('release-' + label)).touch()
                def complete(label):
                    release(label)
                    # Another chat can still show Running in the sidebar (SPI-022).
                    # Observe this chat's completion and idle composer instead.
                    return wait_for(lambda: (t if 'SPI019 completed ' + label in (t := tree())
                                            and 'Pi response complete.' in t and '\nSend\n' in t else None),
                                    'completed ' + label)
                def starts(): return sorted(p.name for p in (root / 'starts').iterdir())
                wait_for(lambda: 'SPI019 shared' in tree(), 'owned native window')
                new_chat('SPI019 shared')
                draft('A')
                click('Send')
                a = active('A')
                assert a['cwd'] == str(root / 'shared')
                initial = starts()
                assert len(initial) == 2, 'one reaped preview and one live conversation'
                new_chat('SPI019 shared')
                initial = starts()  # Include B's completed, allowed defaults preview.
                draft('B')
                click('Send')
                warning = wait_for(lambda: (t if 'Another IDE run is active' in (t := tree()) else None),
                                   'same-folder warning before second child')
                assert 'Continue' in warning and 'Cancel' in warning
                assert starts() == initial and not (root / 'active-B.json').exists()
                click('Chat 1 in SPI019 shared')
                assert 'Another IDE run is active' not in tree()
                click('Unsent chat 2 in SPI019 shared')
                assert 'Another IDE run is active' in tree(), 'warning belongs to its chat'
                click('Cancel')
                cancelled = tree()
                assert 'Another IDE run is active' not in cancelled
                assert 'New chat · not sent' in cancelled and 'B' in cancelled
                assert starts() == initial and not (root / 'shared/.spi019-B.txt').exists()
                click('Send')
                wait_for(lambda: 'Another IDE run is active' in tree(), 'warning on retry')
                # Continue uses the captured B, not a newer editable draft.
                draft('Z')
                click('Continue')
                b = active('B')
                assert b['cwd'] == a['cwd'] and len(starts()) == len(initial) + 1
                assert 'Running…' in tree() and not (root / 'finished-A.json').exists()
                completed_b = complete('B')
                assert 'BZ' in completed_b, 'newer draft survives Continue'
                assert not (root / 'active-BZ.json').exists()
                assert (root / 'shared/.spi019-B.txt').read_text() == 'B'
                # A canonical alias is the same working folder, not an isolated context.
                new_chat('SPI019 shared')
                before_c_send = starts()
                draft('C')
                click('Send')
                wait_for(lambda: 'Another IDE run is active' in tree(), 'symlink alias warning')
                assert starts() == before_c_send
                click('Cancel')
                assert not (root / 'active-C.json').exists()
                click('Chat 1 in SPI019 shared')
                complete('A')
                # Idle retained children must not be mistaken for active runs.
                click('Chat 2 in SPI019 shared')
                draft('D', replace=True)
                release('D')
                click('Send')
                wait_for(lambda: 'SPI019 completed D' in tree(), 'retained conversation after cleanup')
                assert 'Another IDE run is active' not in tree() and starts() == before_c_send
                new_chat('SPI019 Git')
                draft('E')
                click('Send')
                e = active('E')
                new_chat('SPI019 Git')
                draft('F')
                click('Send')
                f = active('F')
                assert e['cwd'] != f['cwd'] and e['cwd'] != str(root / 'git')
                assert 'Another IDE run is active' not in tree() and 'Isolated' in tree()
                complete('F')
                click('Chat 4 in SPI019 Git')
                complete('E')
                for label in ['E', 'F']:
                    receipt = json.loads((root / ('active-' + label + '.json')).read_text())
                    assert (Path(receipt['cwd']) / ('.spi019-' + label + '.txt')).read_text() == label
                assert not (root / 'git/.spi019-E.txt').exists()
                assert not (root / 'git/.spi019-F.txt').exists()
                assert all((root / 'agent' / name).read_bytes() == value for name, value in before.items())
                assert not (root / 'agent/trust.json').exists()
                assert_bound_sessions(state, root / 'agent', actual_pi=bool(args.actual_pi))
                mode = 'actual Pi + loopback model' if args.actual_pi else 'controlled executable + production RPC'
                print(f'PASS SPI019 native acceptance ({mode}): A active; B Cancel no child/no run; '
                      'retry Continue concurrent; canonical alias warns; settled/idle releases guard; '
                      f'E/F concurrent isolated cwd={e["cwd"]}, {f["cwd"]}; auth/trust unchanged; sent sessions bound', flush=True)
                children = [json.loads(p.read_text())['pid'] for p in (root / 'starts').iterdir()]
                action('close')
                app.wait(timeout=10)
                assert all(not alive(pid) for pid in children), 'owned Pi children must be reaped'
                assert sentinel.poll() is None, 'unrelated process survives'
                print(f'Native close: exit {app.returncode}; owned children {children} reaped; sentinel alive', flush=True)
                assert app.returncode == 0, f'app exit {app.returncode}; log: {(root / "app.log").read_text()}'
        except Exception:
            if app and app.poll() is None:
                print('Failure UI tree:\n' + action('tree'), file=sys.stderr)
                print('Fixture effects: ' + repr(sorted(p.name for p in root.iterdir())), file=sys.stderr)
            raise
        finally:
            if app and app.poll() is None:
                try:
                    action('close')
                    app.wait(timeout=10)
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
