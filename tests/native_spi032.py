#!/usr/bin/env python3
"""SPI-032 production macOS UI + actual Pi: a worktree deleted outside the IDE
keeps its surviving history inspectable and can never reach Pi.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi032.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi032-native
Requires GUI/Accessibility. Never opens personal histories or stops other apps.

Phase 1 seeds a real-Pi history inside a disposable idle worktree, deletes the
worktree outside the IDE, and opens the history through the production UI: the
shown path stays the deleted worktree, sending is disabled, and nothing is
recreated or written. Phase 2 repeats the production flow behind a scripted Pi
boundary that logs every launch, proving no prompt can reach Pi.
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
from native_spi014 import wait_for
from native_spi022 import stop_owned_process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path)
    parser.add_argument('--projected-history', action='store_true',
                        help='Exercise SDK branch, saved replacement and custom-message projection')
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi032-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'repository/nested-project']:
            (root / name).mkdir(parents=True)
        project = root / 'repository/nested-project'
        marker = 'SPI032 disposable original folder'
        # The marker must survive into the worktree checkout: the real-Pi
        # receipt reads it from the worktree cwd.
        (root / 'repository/marker.txt').write_text(marker)
        (project / 'marker.txt').write_text(marker)

        def git(*argv):
            return subprocess.check_output(['/usr/bin/git', '-C', str(root / 'repository'), *argv], text=True).strip()

        git('init', '-b', 'fixture')
        git('add', '.')
        git('-c', 'user.name=SPI032 fixture', '-c', 'user.email=fixture@example.invalid',
            '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([{'name': 'SPI032 project', 'path': str(project)}]))
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi032_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi032-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi032-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': name, 'reasoning': name == 'reasoner', 'compat': {'supportsReasoningEffort': True},
                 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}
                for name in ['plain', 'reasoner']]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        env = {'HOME': str(root / 'home'), 'PATH': f"{root / 'bin'}:/usr/bin:/bin",
               'PI_CODING_AGENT_DIR': str(root / 'agent')}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        sentinel = subprocess.Popen(['/bin/sleep', '1200'])
        processes.callback(stop_owned_process, sentinel)
        app = None

        def save():
            (args.evidence_dir / 'observations.json').write_text(json.dumps(observations, indent=2))
            for path in root.glob('*-result.json'):
                shutil.copy(path, args.evidence_dir / path.name)

        def start():
            nonlocal app
            log = processes.enter_context((args.evidence_dir / f'app-{len(observations)}.log').open('wb'))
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
                result = wait_for(probe, stage, timeout=35)
            except AssertionError:
                observations.append({'stage': 'FAILED: ' + stage, 'tree': last})
                save()
                raise
            observations.append({'stage': stage, 'tree': result})
            save()
            return result

        def close():
            action('close')
            app.wait(timeout=10)
            assert app.returncode == 0

        def cli(folder, prompt, *extra):
            result = subprocess.run([str(args.actual_pi), '--print', *extra, prompt], cwd=folder,
                                    env=env, capture_output=True, timeout=90)
            (args.evidence_dir / (prompt.split()[-1] + '.log')).write_bytes(result.stdout + result.stderr)
            assert result.returncode == 0, result.stderr.decode(errors='replace')

        def type_draft(text):
            action('click', 'Message composer')
            subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke "{text}"'],
                           check=True, capture_output=True)

        # Phase 1: actual Pi writes a history inside an idle test worktree
        # created outside the IDE, then the folder is deleted the same way.
        worktree = root / 'idle-worktree'
        git('worktree', 'add', '--quiet', '--detach', str(worktree), 'HEAD')
        cli(worktree, 'SPI032 native SPI032seed', '--name', 'SPI032 native worktree history',
            '--provider', 'spi032-local', '--model', 'reasoner', '--thinking', 'high')
        receipt_path = root / 'SPI032seed-result.json'
        wait_for(receipt_path.exists, 'SPI032seed actual Pi bash result')
        receipt = json.loads(receipt_path.read_text())
        assert receipt['cwd'] == str(worktree), receipt
        assert receipt['marker'] == marker, receipt
        assert receipt['model'] == 'reasoner' and receipt['thinking'] == 'high', receipt
        observations.append({'stage': 'actual Pi seeded the idle worktree history', 'cwd': receipt['cwd'],
                             'model': receipt['model'], 'thinking': receipt['thinking']})
        save()
        cli_file = next((root / 'agent/sessions').rglob('*.jsonl'))
        if args.projected_history:
            # Resolve the SDK belonging to the supplied executable, not another
            # global installation. Only this disposable fixture is rewritten.
            package = next(parent for parent in args.actual_pi.resolve().parents
                           if (parent / 'package.json').is_file()
                           and json.loads((parent / 'package.json').read_text()).get('name')
                           == '@earendil-works/pi-coding-agent')
            subprocess.run([str(root / 'bin/node'), str(repo / 'tests/support/spi032_projected_history.mjs'),
                            str(package / 'dist/index.js'), str(cli_file),
                            str(args.evidence_dir / 'sdk-expected-context.json')], check=True)
        cli_header = json.loads(cli_file.read_text().splitlines()[0])
        cli_bytes = cli_file.read_bytes()
        # Saved IDE association (SPI-029/030 ownership record) ties the
        # worktree-cwd history to the project, exactly as the IDE saves it.
        (state / 'session-associations').mkdir(parents=True, exist_ok=True)
        (state / 'session-associations' / f"{cli_header['id']}.json").write_text(json.dumps({
            'version': 1, 'session_id': cli_header['id'], 'session_file': str(cli_file),
            'project_path': str(project), 'effective_cwd': str(worktree)}))
        contexts = set(state.joinpath('worktrees').glob('*/context.json'))
        start()
        observe('launch selects no chat', lambda t: 'No chat selected' in t)
        action('click', 'SPI032 project')
        action('click', 'Resume Pi Session')
        observe('worktree history listed while folder exists', lambda t:
                'Open session SPI032 native worktree history' in t and f'Working folder: {worktree}' in t)
        # Delete the idle worktree outside the IDE before opening the history.
        shutil.rmtree(worktree)
        assert not worktree.exists()
        action('click', 'Open session SPI032 native worktree history')
        observe('deleted folder shown missing, never replaced', lambda t:
                f'Working folder: {worktree} (missing)' in t
                and 'The saved working folder no longer exists.' in t)
        action('click', 'CLI writer closed — Open session')
        expected = ['SPI032 revised saved question', 'SPI032 alternate branch chosen',
                    'SPI032 visible extension notice'] if args.projected_history else [
                    'SPI032 native SPI032seed', 'SPI032 SPI032seed result:']
        tree = observe('deleted worktree history opens read-only', lambda t:
                       all(text in t for text in expected)
                       and f'Effective working path: {worktree}' in t and 'Missing working folder' in t)
        if args.projected_history:
            for absent in ['SPI032 native SPI032seed', 'SPI032 SPI032seed result:',
                           'SPI032 hidden extension state']:
                assert absent not in tree, f'Non-visible or abandoned history rendered: {absent}'
            assert tree.index(expected[0]) < tree.index(expected[1]) < tree.index(expected[2])
        # A draft cannot reach Pi: guidance appears and Send changes nothing.
        type_draft('SPI032 draft that must not send')
        observe('missing-folder send guidance', lambda t: 'saved working folder is missing' in t)
        action('click', 'Send')
        observe('draft retained, nothing sent', lambda t: 'SPI032 draft that must not send' in t)
        # External assertions: nothing recreated, nothing written, no worktrees.
        assert not worktree.exists()
        assert cli_file.read_bytes() == cli_bytes
        assert json.loads((state / 'projects.json').read_text()) == [{'name': 'SPI032 project', 'path': str(project)}]
        assert all((root / 'agent' / name).read_bytes() == value for name, value in config.items())
        assert set(state.joinpath('worktrees').glob('*/context.json')) == contexts
        assert sentinel.poll() is None
        close()

        # Phase 2: the same production flow behind a scripted Pi boundary that
        # logs every launch. A missing launch log proves no prompt reached Pi.
        controlled = root / 'controlled'
        for name in ['home', 'agent', 'bin', 'dist', 'project']:
            (controlled / name).mkdir(parents=True)
        scripted_project = controlled / 'project'
        scripted_state = controlled / 'home/Library/Application Support/simple-pi-ide'
        scripted_state.mkdir(parents=True)
        (scripted_state / 'projects.json').write_text(json.dumps([{'name': 'SPI032 controlled', 'path': str(scripted_project)}]))
        (controlled / 'package.json').write_text(json.dumps({'name': '@earendil-works/pi-coding-agent', 'version': '1.9.0', 'type': 'module'}))
        shutil.copy(repo / 'tests/support/spi030_sdk.mjs', controlled / 'dist/index.js')
        shutil.copy(repo / 'tests/support/spi032_rpc.py', controlled / 'bin/pi')
        (controlled / 'bin/pi').chmod(0o755)
        (controlled / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        encoded = '--' + str(scripted_project).lstrip('/').replace('/', '-') + '--'
        scripted_worktree = controlled / 'idle-worktree'
        scripted_worktree.mkdir()
        scripted_file = controlled / 'agent/sessions' / encoded / 'held.jsonl'
        scripted_file.parent.mkdir(parents=True)
        scripted_entries = [
            {'type': 'session', 'id': '00000000-0000-4000-8000-000000000032', 'cwd': str(scripted_worktree),
             'name': 'SPI032 scripted worktree history'},
            {'type': 'message', 'message': {'role': 'user', 'content': 'SPI032 scripted saved question'}},
            {'type': 'message', 'message': {'role': 'assistant', 'provider': 'fixture', 'model': 'reasoner',
                                            'content': [{'type': 'text', 'text': 'SPI032 scripted saved answer'}]}},
        ]
        scripted_file.write_text(''.join(json.dumps(e) + '\n' for e in scripted_entries))
        scripted_bytes = scripted_file.read_bytes()
        (scripted_state / 'session-associations').mkdir(parents=True, exist_ok=True)
        (scripted_state / 'session-associations' / '00000000-0000-4000-8000-000000000032.json').write_text(json.dumps({
            'version': 1, 'session_id': '00000000-0000-4000-8000-000000000032', 'session_file': str(scripted_file),
            'project_path': str(scripted_project), 'effective_cwd': str(scripted_worktree)}))
        # Delete the idle worktree outside the IDE before any launch.
        scripted_worktree.rmdir()
        env = {'HOME': str(controlled / 'home'), 'PATH': f"{controlled / 'bin'}:/usr/bin:/bin",
               'PI_CODING_AGENT_DIR': str(controlled / 'agent')}
        start()
        observe('scripted profile launch', lambda t: 'SPI032 controlled' in t and 'No chat selected' in t)
        action('click', 'SPI032 controlled')
        action('click', 'Resume Pi Session')
        observe('scripted deleted-worktree history listed', lambda t:
                'Open session SPI032 scripted worktree history' in t and f'Working folder: {scripted_worktree}' in t)
        action('click', 'Open session SPI032 scripted worktree history')
        observe('scripted missing-folder selection', lambda t:
                f'Working folder: {scripted_worktree} (missing)' in t)
        action('click', 'CLI writer closed — Open session')
        observe('scripted read-only history', lambda t:
                'SPI032 scripted saved question' in t and 'SPI032 scripted saved answer' in t
                and f'Effective working path: {scripted_worktree}' in t and 'Missing working folder' in t)
        type_draft('SPI032 scripted draft')
        observe('scripted send guidance', lambda t: 'saved working folder is missing' in t)
        action('click', 'Send')
        observe('scripted draft retained', lambda t: 'SPI032 scripted draft' in t)
        assert scripted_file.read_bytes() == scripted_bytes
        assert not (controlled / 'spi032-pi-launches').exists(), 'no Pi process may launch for a missing-folder history'
        assert not scripted_worktree.exists()
        assert sentinel.poll() is None
        close()
        observations.append({'stage': 'PASS', 'pi': subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip(),
                             'shown_path': 'deleted worktree, never the project root',
                             'prompt_reached_pi': False, 'worktree_recreated': False,
                             'history_written': False,
                             'limits': 'Actual Pi and macOS with controlled model endpoint; no remote-provider or VoiceOver claim.'})
        save()
        print(f'PASS SPI032 actual Pi/native; evidence {args.evidence_dir}')


if __name__ == '__main__':
    main()