#!/usr/bin/env python3
"""SPI-028 production macOS UI: frozen A1 thinking, next A2 setting, incompatible model.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi028.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi028-actual
python3 tests/native_spi028.py --evidence-dir /tmp/spi028-scripted
Actual Pi uses only a disposable profile/loopback model, no personal credentials.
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
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix='spi028-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary)
        for name in ['home', 'agent', 'bin', 'project-a', 'project-b', 'children']:
            (root / name).mkdir()
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([
            {'name': f'SPI028 project {owner}', 'path': str(root / f'project-{owner.lower()}')}
            for owner in ['A', 'B']]))
        if args.actual_pi:
            provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi028_provider.py'), str(root)],
                                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            processes.callback(stop_owned_process, provider)
            port = int(provider.stdout.readline())
            executable = args.actual_pi.resolve(strict=True)
            (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
            (root / 'agent/settings.json').write_text(json.dumps({
                'defaultProvider': 'spi028-local', 'defaultModel': 'reasoner',
                'defaultThinkingLevel': 'off', 'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
            (root / 'agent/auth.json').write_text('{}')
            (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi028-local': {
                'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
                'apiKey': 'fixture-not-a-secret', 'models': [
                    {'id': name, 'reasoning': name == 'reasoner', 'compat': {'supportsReasoningEffort': True}, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                     'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}
                    for name in ['reasoner', 'plain']]}}}))
        else:
            executable = root / 'scripted-pi'
            shutil.copy(repo / 'tests/support/spi028_rpc.py', executable)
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
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'SPI028_CONTROL_DIR': str(root)}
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

            def send(turn, model='reasoner'):
                action('click', 'Message composer')
                subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke "SPI028 {turn}"'],
                               check=True, capture_output=True)
                observe(f'{turn} draft', lambda t: f'SPI028 {turn}' in t)
                action('click', 'Send')
                observe(f'{turn} streaming {model}', lambda t: f'{turn} response from {model}' in t and 'Running…' in t)

            def inbox(turn, expected_model, expected_thinking):
                data = json.loads((root / (turn + '-request.json')).read_text())
                assert data['model'] == expected_model, data
                assert data['thinking'] == expected_thinking, data
                return data

            try:
                observe('production window', lambda t: 'SPI028 project A' in t)
                for owner in ['A', 'B']:
                    action('click', f'SPI028 project {owner}')
                    action('click', 'New Chat')
                    observe(f'{owner} Pi defaults', lambda t: 'Next prompt model: spi028-local/reasoner' in t
                            and 'Next thinking: off' in t)
                    send(owner + '1')
                action('click', 'Chat 1 in SPI028 project A')
                observe('A and B concurrently running', lambda t:
                        'A1 response from reasoner' in t and 'Running · Chat 1' in t and 'Running · Chat 2' in t)
                action('click', 'Choose next prompt thinking')
                observe('Pi offers high for reasoner', lambda t: 'Use thinking high for next prompt' in t)
                # Pi's high may be below the scroll viewport; the opened
                # control focuses its keyboard list. End browses, Enter selects.
                subprocess.run(['osascript', '-e', 'tell application "System Events" to key code 119',
                                '-e', 'tell application "System Events" to key code 36'],
                               check=True, capture_output=True)
                observe('A future thinking changed, current response remains off', lambda t:
                        'Next thinking: high' in t and 'Pi · spi028-local/reasoner · thinking off' in t
                        and 'A1 response from reasoner' in t and 'thinking high' not in t)
                inbox('A1', 'reasoner', 'off')
                action('click', 'Chat 2 in SPI028 project B')
                observe('B thinking and current response unchanged', lambda t:
                        'Next thinking: off' in t and 'B1 response from reasoner' in t)
                inbox('B1', 'reasoner', 'off')
                (root / 'B1-release').touch()
                observe('B settled independently', lambda t: 'Pi response complete.' in t)
                action('click', 'Chat 1 in SPI028 project A')
                (root / 'A1-release').touch()
                observe('A high intent survives settlement', lambda t:
                        'Pi response complete.' in t and 'Next thinking: high' in t)
                send('A2')
                observe('A second response captures high, first label remains off', lambda t:
                        'A2 response from reasoner' in t and 'Pi · spi028-local/reasoner · thinking high' in t
                        and 'Pi · spi028-local/reasoner · thinking off' in t)
                inbox('A2', 'reasoner', 'high')
                if not args.actual_pi:
                    # Hold an external support response, select a newer model,
                    # then release. A stale preview must not replace its choices.
                    (root / 'preview-block').touch()
                    action('click', 'Choose next prompt model')
                    observe('race: plain offered', lambda t: 'Use spi028-local/plain for next prompt' in t)
                    action('click', 'Use spi028-local/plain for next prompt')
                    wait_for(lambda: (root / 'preview-paused').exists(), 'external support preview paused')
                    observe('race: pending choices are unverified', lambda t:
                            'Next thinking unverified (reading Pi choices): high' in t)
                    action('click', 'Choose next prompt model')
                    observe('race: reasoner offered', lambda t: 'Use spi028-local/reasoner for next prompt' in t)
                    action('click', 'Use spi028-local/reasoner for next prompt')
                    (root / 'preview-release').touch()
                    observe('race: newest model owns thinking choices', lambda t:
                            'Next thinking: high' in t and 'Next prompt model: spi028-local/reasoner' in t)
                    inbox('A2', 'reasoner', 'high')
                    (root / 'preview-block').unlink()
                action('click', 'Choose next prompt model')
                observe('plain offered', lambda t: 'Use spi028-local/plain for next prompt' in t)
                action('click', 'Use spi028-local/plain for next prompt')
                observe('plain cannot silently replace high with off', lambda t:
                        'Next thinking unavailable: high' in t and 'Next prompt model: spi028-local/plain' in t
                        and 'Pi · spi028-local/reasoner · thinking high' in t)
                action('click', 'Choose next prompt thinking')
                tree = observe('plain support queried from Pi: only off', lambda t:
                               'Use thinking off for next prompt' in t)
                assert 'Use thinking high for next prompt' not in tree
                assert 'Use thinking low for next prompt' not in tree
                action('click', 'Choose next prompt thinking')  # Close without changing intent.
                (root / 'A2-release').touch()
                observe('A2 settled without changing incompatible future intent', lambda t:
                        'Pi response complete.' in t and 'Next thinking unavailable: high' in t)
                action('click', 'Message composer')
                subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "SPI028 A3"'],
                               check=True, capture_output=True)
                for attempt in range(2):
                    action('click', 'Send')
                    observe(f'incompatible Send {attempt + 1} retains draft without delivery', lambda t:
                            "Pi's selected thinking level is unavailable" in t and 'SPI028 A3' in t
                            and 'A2 response from reasoner' in t and 'Next thinking unverified: high' in t)
                    assert not (root / 'A3-request.json').exists(), 'No silent substitution or delivery'
                action('click', 'Choose next prompt thinking')
                observe('explicit recovery offers off', lambda t: 'Use thinking off for next prompt' in t)
                action('click', 'Use thinking off for next prompt')
                action('click', 'Send')
                observe('explicit off permits plain next turn', lambda t:
                        'A3 response from plain' in t and 'Pi · spi028-local/plain · thinking off' in t)
                delivered = inbox('A3', 'plain', 'off')
                if args.actual_pi:
                    assert 'SPI028 A1' in str(delivered['messages']) and 'SPI028 A2' in str(delivered['messages'])
                else:
                    assert delivered['previous'] == ['SPI028 A1', 'SPI028 A2']
                (root / 'A3-release').touch()
                observe('A third turn settled', lambda t: 'Pi response complete.' in t)
                assert all((root / 'agent' / name).read_bytes() == value for name, value in before.items())
                assert_bound_sessions(state, root / 'agent', actual_pi=bool(args.actual_pi))
                assert sentinel.poll() is None
                action('close')
                app.wait(timeout=10)
                assert app.returncode == 0
                children = [int(p.name) for p in (root / 'children').iterdir()]
                assert children and all(not alive(pid) for pid in children), children
                observations.append({'stage': 'PASS: A1/B1 off; next A2 high; incompatible plain/high blocked twice; explicit off recovery retains history; profile unchanged; no saved session; clean close; owned children reaped; unrelated sentinel survives',
                                     'boundary': 'actual Pi 1.9.0 + loopback SSE' if args.actual_pi else 'scripted RPC'})
                print('PASS SPI-028 ' + ('actual Pi + macOS UI + loopback model' if args.actual_pi else 'scripted RPC + macOS UI'))
            finally:
                # Release owned fixture requests before stopping only our app.
                for turn in ['A1', 'B1', 'A2', 'A3']:
                    (root / (turn + '-release')).touch()
                stop_owned_process(app)
                save()


if __name__ == '__main__':
    main()
