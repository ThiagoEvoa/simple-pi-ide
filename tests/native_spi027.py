#!/usr/bin/env python3
"""SPI-027 production macOS UI: A/B stream, change A's next model, send A again.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi027.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi027-actual
python3 tests/native_spi027.py --evidence-dir /tmp/spi027-scripted
Actual Pi uses only a disposable profile and loopback model endpoint, no credentials.
Requires macOS GUI/Accessibility. Not a VoiceOver walkthrough or remote-provider test.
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
from support.session_assertions import assert_bound_sessions
from native_spi014 import alive, wait_for
from native_spi022 import stop_owned_process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path)
    parser.add_argument('--recover-selection', choices=['remove-model', 'reject-model'],
                        help='Exercise explicit recovery while the scripted failure remains active')
    args = parser.parse_args()
    if args.recover_selection and args.actual_pi:
        parser.error('--recover-selection requires the scripted RPC boundary')
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi027-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project-a', 'project-b', 'children']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': f'SPI027 project {owner}', 'path': str(root / f'project-{owner.lower()}')}
            for owner in ['A', 'B']]))
        if args.actual_pi:
            provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi027_provider.py'), str(root)],
                                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            processes.callback(stop_owned_process, provider)
            port = int(provider.stdout.readline())
            executable = args.actual_pi.resolve(strict=True)
            (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
            (root / 'agent/settings.json').write_text(json.dumps({
                'defaultProvider': 'spi027-local', 'defaultModel': 'original',
                'defaultThinkingLevel': 'off', 'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
            (root / 'agent/auth.json').write_text('{}')
            (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi027-local': {
                'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
                'apiKey': 'fixture-not-a-secret', 'models': [
                    {'id': name, 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                     'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}
                    for name in ['original', 'next-model']]}}}))
        else:
            executable = root / 'scripted-pi'
            shutil.copy(repo / 'tests/support/spi027_rpc.py', executable)
            executable.chmod(0o755)
        (root / 'bin/pi').write_text(
            '#!/usr/bin/python3\nimport os, sys\nfrom pathlib import Path\n' +
            f'Path({str(root / "children")!r}, str(os.getpid())).write_text(os.getcwd())\n' +
            f'os.execv({str(executable)!r}, [{str(executable)!r}] + sys.argv[1:])\n')
        (root / 'bin/pi').chmod(0o755)
        before = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '300'])
        processes.callback(stop_owned_process, sentinel)
        observations = []

        def save():
            if args.evidence_dir:
                args.evidence_dir.mkdir(parents=True, exist_ok=True)
                (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))
                shutil.copy(root / 'app.log', args.evidence_dir / 'app.log')
                for inbox in root.glob('*-request.json'):
                    shutil.copy(inbox, args.evidence_dir / inbox.name)

        env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'SPI027_CONTROL_DIR': str(root)}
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

            def send(turn):
                action('click', 'Message composer')
                subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke "SPI027 {turn}"'],
                               check=True, capture_output=True)
                observe(f'{turn} draft', lambda t: f'SPI027 {turn}' in t)
                action('click', 'Send')
                observe(f'{turn} streaming original', lambda t: f'{turn} response from original' in t and 'Running…' in t)

            def inbox(turn, expected):
                data = json.loads((root / (turn + '-request.json')).read_text())
                assert data['model'] == expected, data
                return data

            try:
                observe('production window', lambda t: 'SPI027 project A' in t)
                if args.recover_selection:
                    action('click', 'SPI027 project A')
                    action('click', 'New Chat in SPI027 project A')
                    observe('A original offered', lambda t: 'Next prompt model: spi027-local/original' in t)
                    send('A1')
                    inbox('A1', 'original')
                    (root / 'A1-release').touch()
                    observe('A original settled', lambda t: 'Pi response complete.' in t)
                    action('click', 'Choose next prompt model')
                    observe('two offered choices', lambda t: 'Use spi027-local/original for next prompt' in t
                            and 'Use spi027-local/next-model for next prompt' in t)
                    action('click', 'Use spi027-local/next-model for next prompt')
                    failure = root / args.recover_selection
                    failure.touch()
                    action('click', 'Message composer')
                    subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "SPI027 A2"'],
                                   check=True, capture_output=True)
                    for attempt in range(2):
                        action('click', 'Send')
                        observe(f'rejection {attempt + 1}, original conversation/draft/intent retained', lambda t:
                                'Pi has no usable configured provider/model' in t
                                and 'Next prompt model unverified: spi027-local/next-model' in t
                                and 'SPI027 A2' in t and 'A1 response from original' in t)
                        assert not (root / 'A2-request.json').exists(), 'No silent substitution'
                    action('click', 'Choose next prompt model')
                    tree = observe('remaining original is selectable after rejection', lambda t:
                                   'Use spi027-local/original for next prompt' in t)
                    assert 'No models offered by Pi.' not in tree
                    if args.recover_selection == 'remove-model':
                        assert 'Use spi027-local/next-model for next prompt' not in tree, 'Catalog must be fresh'
                    action('click', 'Use spi027-local/original for next prompt')
                    assert failure.exists(), 'Do not restore the external cause'
                    action('click', 'Send')
                    observe('explicit original choice recovers retained conversation', lambda t:
                            'A2 response from original' in t and 'Running…' in t
                            and 'Next prompt model: spi027-local/original' in t)
                    assert inbox('A2', 'original')['previous'] == ['SPI027 A1']
                    (root / 'A2-release').touch()
                    observe('recovered second turn settled', lambda t: 'Pi response complete.' in t
                            and 'A1 response from original' in t and 'A2 response from original' in t)
                    assert failure.exists()
                    observations.append({'stage': 'PASS: explicit original recovery with external failure still active; no silent substitution; latest catalog and conversation retained',
                                         'failure': args.recover_selection})
                else:
                    for owner in ['A', 'B']:
                        action('click', f'SPI027 project {owner}')
                        action('click', f'New Chat in SPI027 project {owner}')
                        observe(f'{owner} Pi defaults', lambda t: 'Next prompt model: spi027-local/original' in t)
                        send(owner + '1')
                    action('click', 'Chat 1 in SPI027 project A')
                    observe('A and B concurrently running', lambda t:
                            'A1 response from original' in t and 'Running · Chat 1' in t and 'Running · Chat 2' in t)
                    action('click', 'Choose next prompt model')
                    observe('offered picker', lambda t: 'Use spi027-local/next-model for next prompt' in t)
                    action('click', 'Use spi027-local/next-model for next prompt')
                    observe('A next selection changed, current response original', lambda t:
                            'Next prompt model: spi027-local/next-model' in t and 'Pi' in t.splitlines()
                            and 'A1 response from original' in t and 'A2 response from next-model' not in t)
                    inbox('A1', 'original')
                    action('click', 'Chat 2 in SPI027 project B')
                    observe('B selection and current response unchanged', lambda t:
                            'Next prompt model: spi027-local/original' in t and 'B1 response from original' in t)
                    inbox('B1', 'original')
                    (root / 'B1-release').touch()
                    observe('B settled independently', lambda t: 'Pi response complete.' in t)
                    action('click', 'Chat 1 in SPI027 project A')
                    (root / 'A1-release').touch()
                    observe('A selection survives settlement', lambda t:
                            'Pi response complete.' in t and 'Next prompt model: spi027-local/next-model' in t)
                    action('click', 'Message composer')
                    subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "SPI027 A2"'], check=True, capture_output=True)
                    action('click', 'Send')
                    observe('A next response uses new model', lambda t:
                            'A2 response from next-model' in t and 'Pi' in t.splitlines()
                            and 'Pi' in t.splitlines())
                    inbox('A2', 'next-model')
                    (root / 'A2-release').touch()
                    observe('A second turn settled', lambda t: 'Pi response complete.' in t)
                assert all((root / 'agent' / name).read_bytes() == value for name, value in before.items())
                assert_bound_sessions(state, root / 'agent', actual_pi=bool(args.actual_pi))
                assert sentinel.poll() is None
                action('close')
                app.wait(timeout=10)
                assert app.returncode == 0
                children = [int(p.name) for p in (root / 'children').iterdir()]
                assert children and all(not alive(pid) for pid in children), children
                observations.append({'stage': 'PASS: ' + ('selection recovery' if args.recover_selection else 'original A/B models, next A model, immutable response labels') + '; profile unchanged; no saved session; clean close; owned Pi children reaped; unrelated sentinel survives',
                                     'boundary': 'actual Pi + loopback SSE' if args.actual_pi else 'scripted RPC'})
                print('PASS SPI-027 ' + ((args.recover_selection + ' recovery; ') if args.recover_selection else '') + ('actual Pi + macOS UI + loopback model' if args.actual_pi else 'scripted RPC + macOS UI'))
            finally:
                # Release owned fixture requests before stopping only our app.
                for turn in ['A1', 'B1', 'A2']:
                    (root / (turn + '-release')).touch()
                stop_owned_process(app)
                save()


if __name__ == '__main__':
    main()
