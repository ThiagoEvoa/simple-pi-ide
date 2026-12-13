#!/usr/bin/env python3
"""SPI-051 real-Pi native /new /resume /session /tree confirmation and cancel.
Disposable profile and loopback provider; no remote authentication claim.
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
from native_spi014 import alive, wait_for
from native_spi022 import stop_owned_process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    actual_version = subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip()
    if not actual_version.startswith('1.9.'):
        parser.error(f'the existing session catalog requires Pi 1.9.x; got {actual_version}. '
                     'Pass --actual-pi pointing at a supported executable; this test does not install Pi.')
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi051-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'sentinel.txt').write_text('SPI051 keep project unchanged\n')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI051 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi035_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi051-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models-store.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi051-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': 'plain', 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        env = {'HOME': str(root / 'home'), 'PATH': str(root / 'bin'),
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'LANG': 'en_US.UTF-8'}
        (root / 'finish').touch()
        (root / 'response.txt').write_text('SPI051 first answer')
        seed = subprocess.run([str(args.actual_pi), '--print', '--name', 'SPI051 source',
                               'SPI051 first question'], cwd=project, env=env, capture_output=True, timeout=90)
        assert seed.returncode == 0, seed.stderr.decode(errors='replace')
        source = next((root / 'agent/sessions').rglob('*.jsonl'))
        (root / 'response.txt').write_text('SPI051 second answer')
        seed = subprocess.run([str(args.actual_pi), '--print', '--session', str(source),
                               'SPI051 second question'], cwd=project, env=env, capture_output=True, timeout=90)
        assert seed.returncode == 0, seed.stderr.decode(errors='replace')
        original = source.read_bytes()
        source_header = json.loads(original.splitlines()[0])
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '1200'])
        processes.callback(stop_owned_process, sentinel)
        log = processes.enter_context((args.evidence_dir / 'app.log').open('wb'))
        app = subprocess.Popen([str(args.app_binary or repo / 'target/debug/simple-pi-ide')], env=env, stdout=log, stderr=log)
        processes.callback(stop_owned_process, app)

        def action(op, arg=''):
            return subprocess.check_output([str(driver), str(app.pid), op, arg], text=True, timeout=15)

        def save():
            (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))

        def observe(stage, predicate):
            last = ''
            def probe():
                nonlocal last
                last = action('window-tree')
                return last if predicate(last) else None
            try:
                tree = wait_for(probe, stage, timeout=30)
            except AssertionError:
                observations.append({'stage': 'FAILED: ' + stage, 'tree': last})
                save()
                raise
            observations.append({'stage': stage, 'tree': tree})
            save()
            return tree

        def key(code):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to key code {code}'],
                           check=True, capture_output=True, timeout=10)

        def draft(text):
            action('click', 'Message composer')
            subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down'],
                           check=True, capture_output=True, timeout=10)
            subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(text)}'],
                           check=True, capture_output=True, timeout=10)

        def slash(text):
            draft(text)
            observe(text + ' offered', lambda t: 'Built-in commands' in t)
            key(36)

        def sessions():
            return sorted((root / 'agent/sessions').rglob('*.jsonl'))

        def invariant():
            assert not list(state.joinpath('worktrees').glob('*/context.json'))
            assert (state / 'projects.json').read_bytes() == projects
            assert (project / 'sentinel.txt').read_text() == 'SPI051 keep project unchanged\n'
            assert sorted(p.name for p in project.iterdir()) == ['sentinel.txt']
            assert sentinel.poll() is None
            assert all((root / 'agent' / name).read_bytes() == value for name, value in config.items())

        observe('native window', lambda t: 'SPI051 project' in t)
        action('click', 'SPI051 project')
        action('click', 'New Chat in SPI051 project')
        observe('unsent real Pi defaults', lambda t: 'Next prompt model: spi051-local/plain' in t)
        slash('/resume')
        observe('slash resume lists CLI source', lambda t: 'Open session SPI051 source' in t)
        key(53)
        observe('resume cancellation leaves unsent chat', lambda t: 'Open session SPI051 source' not in t and 'Message composer' in t)
        assert source.read_bytes() == original
        slash('/resume')
        observe('resume reopens CLI source', lambda t: 'Open session SPI051 source' in t)
        action('click', 'Open session SPI051 source')
        observe('source handoff', lambda t: 'CLI writer closed — Open session' in t)
        action('click', 'CLI writer closed — Open session')
        observe('populated source ready', lambda t: 'SPI051 second answer' in t and 'Next prompt model:' in t)
        slash('/session')
        observe('session reports actual CLI identity', lambda t: f"Session ID: {source_header['id']}" in t and str(source) in t)
        key(53)
        slash('/tree')
        tree = observe('actual Pi history tree', lambda t: 'History tree' in t and 'current position:' in t and 'SPI051 first question' in t)
        initial_position = next(line for line in tree.splitlines() if 'entries · current position:' in line)
        key(53)
        observe('tree cancel returns conversation', lambda t: 'History tree' not in t and 'SPI051 second answer' in t)
        assert source.read_bytes() == original
        slash('/tree')
        tree = observe('tree cancel preserves actual position', lambda t: 'History tree' in t and initial_position in t)
        # Home selects the first entry. Confirm via the same keyboard user path.
        key(115)
        key(36)
        tree = observe('real Pi confirms tree move', lambda t: 'Moved the current position to the selected entry' in t)
        moved_position = next(line for line in tree.splitlines() if 'entries · current position:' in line)
        assert moved_position != initial_position, (initial_position, moved_position)
        key(53)
        (root / 'response.txt').write_text('SPI051 branch answer')
        draft('SPI051 branch question')
        action('click', 'Send')
        observe('new turn follows navigated actual Pi branch', lambda t: 'SPI051 branch answer' in t and 'Pi response complete.' in t)
        branched = source.read_bytes()
        slash('/tree')
        observe('actual Pi exposes original and new branches', lambda t: 'branching history' in t
                and 'branch point' in t and 'SPI051 first question' in t and 'SPI051 branch question' in t)
        key(53)
        observe('branch tree cancellation restores conversation', lambda t: 'History tree' not in t and 'SPI051 branch answer' in t)
        assert source.read_bytes() == branched
        (args.evidence_dir / 'branched-history.jsonl').write_bytes(branched)
        # /new must create an unsent chat without modifying or cloning the source.
        before_new = source.read_bytes()
        count = len(sessions())
        slash('/new')
        observe('slash new creates an unsent same-project chat', lambda t: 'Unsent chat' in t and 'Next prompt model: spi051-local/plain' in t and 'SPI051 second answer' not in t)
        assert source.read_bytes() == before_new and len(sessions()) == count
        invariant()
        (root / 'finish').unlink()
        (root / 'response.txt').write_text('SPI051 held partial answer')
        draft('SPI051 active A')
        action('click', 'Send')
        tree = observe('actual Pi A streaming', lambda t: 'SPI051 held partial answer' in t and 'Running · Chat ' in t)
        a_row = next(line.removeprefix('Running · ') for line in tree.splitlines() if line.startswith('Running · Chat '))
        draft('SPI051 retained A draft')
        key(36)
        observe('running draft Enter never sends', lambda t: '\nSPI051 retained A draft\n' in t and '\nStop\n' in t)
        action('click', 'New Chat in SPI051 project')
        observe('B unsent real Pi defaults', lambda t: 'Write a message…' in t and 'Next prompt model:' in t)
        draft('SPI051 active B')
        action('click', 'Send')
        observe('actual Pi shared-folder warning', lambda t: 'Another IDE run is active in this working folder:' in t)
        action('click', 'Continue')
        tree = observe('actual Pi A and B concurrent', lambda t: 'SPI051 held partial answer' in t and
                       sum(line.startswith('Running · Chat ') for line in t.splitlines()) == 2)
        b_row = next(line.removeprefix('Running · ') for line in tree.splitlines()
                     if line.startswith('Running · Chat ') and line.removeprefix('Running · ') != a_row)
        action('click', a_row)
        observe('inactive A draft survived B', lambda t: '\nSPI051 retained A draft\n' in t)
        action('click', 'Stop')
        observe('real Pi A stop retains output and draft while B runs', lambda t:
                'Run stopped' in t and 'SPI051 held partial answer' in t and '\nSPI051 retained A draft\n' in t
                and 'Running · ' + b_row in t and 'Running · ' + a_row not in t)
        slash('/quit')
        observe('actual Pi quit guard from idle A', lambda t: 'Quit Simple Pi IDE?' in t and 'Stop Runs and Quit' in t)
        action('click', 'Stay Open')
        observe('Stay Open preserves running B', lambda t: 'Quit Simple Pi IDE?' not in t and 'Running · ' + b_row in t)
        processes_before_quit = subprocess.check_output(['/bin/ps', '-axo', 'pid=,ppid='], text=True)
        children = [int(pid) for pid, parent in (line.split() for line in processes_before_quit.splitlines())
                    if int(parent) == app.pid]
        assert children, 'expected retained actual Pi children'
        slash('/quit')
        observe('second actual Pi quit guard', lambda t: 'Stop Runs and Quit' in t)
        action('click', 'Stop Runs and Quit')
        app.wait(timeout=20)
        assert app.returncode == 0
        for child in children:
            wait_for(lambda child=child: not alive(child), 'actual Pi child reaped')
        invariant()
        observations.append({'stage': 'PASS', 'pi': actual_version,
                             'initial_position': initial_position, 'moved_position': moved_position,
                             'new_history_unchanged': True, 'config_and_project_unchanged': True,
                             'real_pi_children_reaped': children, 'real_pi_stop_quit': True})
        save()
        print('PASS SPI051 native actual-Pi commands, concurrent stop/quit, inactive draft, child cleanup')


if __name__ == '__main__':
    main()
