#!/usr/bin/env python3
"""SPI-031 production macOS UI + actual Pi, disposable profile/loopback model.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi031.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi031-worktree
Add --shared for non-Git cwd; --custom-id covers a supported CLI history ID.
Requires GUI/Accessibility. Never opens personal histories or stops other apps.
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
    parser.add_argument('--evidence-dir', type=Path, required=True)
    parser.add_argument('--shared', action='store_true')
    parser.add_argument('--check-sidebar-open', action='store_true', help='Verify one-click sidebar opening after relaunch')
    parser.add_argument('--custom-id', action='store_true')
    parser.add_argument('--symlink-store', action='store_true')
    parser.add_argument('--check-cancellation', action='store_true', help='Also exercise a scripted held Pi startup on macOS')
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi031-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'repository/nested-project']:
            (root / name).mkdir(parents=True)
        if args.symlink_store:
            (root / 'history-store').mkdir()
            (root / 'agent/sessions').symlink_to(root / 'history-store', target_is_directory=True)
        project = root / 'repository/nested-project'
        marker = 'SPI031 disposable original folder'
        (project / 'marker.txt').write_text(marker)
        if not args.shared:
            def git(*argv):
                return subprocess.check_output(['/usr/bin/git', '-C', str(root / 'repository'), *argv], text=True).strip()
            git('init', '-b', 'fixture')
            git('add', '.')
            git('-c', 'user.name=SPI031 fixture', '-c', 'user.email=fixture@example.invalid',
                '-c', 'commit.gpgsign=false', 'commit', '-m', 'Disposable baseline')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        (state / 'projects.json').write_text(json.dumps([{'name': 'SPI031 project', 'path': str(project)}]))
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi031_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi031-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi031-local': {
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

        def receipt(turn, cwd):
            path = root / f'{turn}-result.json'
            wait_for(path.exists, turn + ' actual Pi bash result')
            data = json.loads(path.read_text())
            assert data['cwd'] == str(cwd), data
            assert data['marker'] == marker, data
            assert data['model'] == 'reasoner' and data['thinking'] == 'high', data
            observations.append({'stage': turn + ' actual tool cwd and model/thinking', 'cwd': data['cwd'],
                                 'model': data['model'], 'thinking': data['thinking']})
            save()
            return data

        def send(turn):
            action('click', 'Message composer')
            subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke "SPI031 {turn}"'],
                           check=True, capture_output=True)
            action('click', 'Send')

        def list_and_choose(title, bottom=False):
            action('resume')
            observe('chooser lists ' + title, lambda t: 'Open session ' + title in t)
            if bottom:
                action('scroll', 'Associated Pi sessions\t-3000')
            action('click', 'Open session ' + title)

        def no_new_contexts():
            assert set(state.joinpath('worktrees').glob('*/context.json')) == contexts
            if not args.shared:
                assert git('worktree', 'list', '--porcelain') == worktrees
            assert json.loads((state / 'projects.json').read_text()) == [{'name': 'SPI031 project', 'path': str(project)}]
            assert sentinel.poll() is None
            assert all((root / 'agent' / name).read_bytes() == value for name, value in config.items())

        # Actual CLI writer exits before the IDE ever opens this history.
        cli(project, 'SPI031 CLIseed', '--name', 'SPI031 CLI history', '--provider', 'spi031-local',
            '--model', 'reasoner', '--thinking', 'high', *(['--session-id', 'spi031-custom.id'] if args.custom_id else []))
        cli_file = next((root / 'agent/sessions').rglob('*.jsonl'))
        cli_header = json.loads(cli_file.read_text().splitlines()[0])
        receipt('CLIseed', project)
        cli_bytes = cli_file.read_bytes()
        start()
        observe('launch selects no chat', lambda t: 'No chat selected' in t)
        action('click', 'SPI031 project')
        action('click', 'New Chat in SPI031 project')
        observe('new chat defaults differ from saved intent', lambda t: 'Next prompt model: spi031-local/plain' in t)
        action('click', 'Choose next prompt model')
        observe('reasoner offered', lambda t: 'Use spi031-local/reasoner for next prompt' in t)
        action('click', 'Use spi031-local/reasoner for next prompt')
        observe('reasoner selected', lambda t: 'Next prompt model: spi031-local/reasoner' in t and 'Next thinking: off' in t)
        action('click', 'Choose next prompt thinking')
        observe('high offered', lambda t: 'Use thinking high for next prompt' in t)
        action('scroll', 'Available thinking for next prompt\t-500')
        action('click', 'Use thinking high for next prompt')
        observe('high selected explicitly', lambda t: 'Next thinking: high' in t)
        send('IDEseed')
        observe('IDE seed settled', lambda t: 'SPI031 IDEseed result:' in t and 'Pi response complete.' in t)
        mapping = next((state / 'session-associations').glob('*.json'))
        binding_bytes = mapping.read_bytes()
        binding = json.loads(binding_bytes)
        cwd = Path(binding['effective_cwd'])
        assert (cwd == project) == args.shared
        receipt('IDEseed', cwd)
        list_and_choose('SPI031 IDEseed')
        tree = observe('already-open IDE-created history selects original chat', lambda t:
                       'SPI031 IDEseed result:' in t and 'CLI writer closed — Open session' not in t)
        assert 'Chat 2 in SPI031 project' not in tree
        ide_file = Path(binding['session_file'])
        ide_bytes = ide_file.read_bytes()
        contexts = set(state.joinpath('worktrees').glob('*/context.json'))
        worktrees = git('worktree', 'list', '--porcelain') if not args.shared else None
        # Deliberately named histories avoid guessing SDK first-message titles.
        sdk = next(p / 'dist/index.js' for p in args.actual_pi.resolve().parents if (p / 'package.json').is_file())
        name_script = "const {SessionManager}=await import(process.argv[1]); SessionManager.open(process.argv[2]).appendSessionInfo('SPI031 IDE history');"
        close()
        subprocess.run([str(root / 'bin/node'), '--input-type=module', '-e', name_script, sdk.as_uri(), str(ide_file)],
                       env=env, check=True)
        ide_bytes = ide_file.read_bytes()
        if args.check_sidebar_open:
            start()
            observe('sidebar saved row restored without selecting a chat', lambda t:
                    'Open saved session SPI031 IDE history' in t and 'No chat selected' in t)
            action('click', 'Open saved session SPI031 IDE history')
            observe('sidebar click directly opens actual Pi history without confirmation', lambda t:
                    'SPI031 IDEseed result:' in t and 'CLI writer closed — Open session' not in t
                    and 'Next prompt model: spi031-local/reasoner' in t and 'Next thinking: high' in t)
            assert ide_file.read_bytes() == ide_bytes and mapping.read_bytes() == binding_bytes
            close()
        start()
        observe('restart never implicitly resumes', lambda t: 'No chat selected' in t)
        action('click', 'SPI031 project')
        list_and_choose('SPI031 IDE history')
        observe('explicit handoff before opening', lambda t: 'CLI writer closed — Open session' in t)
        assert ide_file.read_bytes() == ide_bytes and cli_file.read_bytes() == cli_bytes
        action('click', 'Cancel')
        observe('cancel creates no sidebar chat', lambda t: 'No chat selected' in t)
        list_and_choose('SPI031 IDE history')
        observe('confirm available again', lambda t: 'CLI writer closed — Open session' in t)
        # SPI-032 supersedes the missing-worktree rejection: import read-only,
        # never recreate/fall back. A missing project itself still blocks discovery.
        moved = root / 'temporarily-moved-cwd'
        cwd.rename(moved)
        try:
            action('click', 'CLI writer closed — Open session')
            if args.shared:
                observe('missing project blocks discovery without fallback', lambda t: 'Could not open Pi session' in t)
            else:
                observe('missing original worktree opens read-only without fallback', lambda t:
                        'SPI031 IDEseed result:' in t and 'Missing working folder' in t
                        and f'Effective working path: {cwd}' in t)
                assert not cwd.exists()
                close()
            assert ide_file.read_bytes() == ide_bytes and mapping.read_bytes() == binding_bytes
        finally:
            moved.rename(cwd)
        if not args.shared:
            start()
            observe('restart after restoring original worktree', lambda t: 'No chat selected' in t)
            action('click', 'SPI031 project')
            list_and_choose('SPI031 IDE history')
            observe('restored worktree handoff', lambda t: 'CLI writer closed — Open session' in t)
        models_path = root / 'agent/models.json'
        unavailable = json.loads(config['models.json'])
        unavailable['providers']['spi031-local']['models'] = [unavailable['providers']['spi031-local']['models'][0]]
        models_path.write_text(json.dumps(unavailable))
        try:
            action('click', 'CLI writer closed — Open session')
            observe('unavailable saved model remains explicit intent, not fallback', lambda t:
                    'Next prompt model unavailable: spi031-local/reasoner' in t and 'Next thinking: high' in t)
            send('IDEresume')
            observe('unavailable saved model blocks delivery and retains draft', lambda t:
                    'Pi has no usable configured provider/model' in t and 'SPI031 IDEresume' in t)
            assert not (root / 'IDEresume-result.json').exists()
            assert ide_file.read_bytes() == ide_bytes and mapping.read_bytes() == binding_bytes
        finally:
            models_path.write_bytes(config['models.json'])
        close()
        start()
        observe('restart after repairing model availability', lambda t: 'No chat selected' in t)
        action('click', 'SPI031 project')
        list_and_choose('SPI031 IDE history')
        observe('handoff after repairing model', lambda t: 'CLI writer closed — Open session' in t)
        action('click', 'CLI writer closed — Open session')
        tree = observe('history/settings/original cwd restored', lambda t:
                       'SPI031 IDEseed result:' in t and 'Next prompt model: spi031-local/reasoner' in t
                       and 'Next thinking: high' in t and f'Effective working path: {cwd}' in t)
        assert 'Chat 2 in SPI031 project' not in tree
        assert ide_file.read_bytes() == ide_bytes and mapping.read_bytes() == binding_bytes
        no_new_contexts()
        list_and_choose('SPI031 IDE history')
        tree = observe('duplicate open selects existing chat without handoff', lambda t:
                       'SPI031 IDEseed result:' in t and 'CLI writer closed — Open session' not in t)
        assert 'Chat 2 in SPI031 project' not in tree
        (root / 'IDEresume-hold').touch()
        send('IDEresume')
        observe('resumed actual Pi turn running', lambda t: 'SPI031 IDEresume result:' in t and 'Running' in t)
        receipt('IDEresume', cwd)
        list_and_choose('SPI031 IDE history')
        tree = observe('duplicate while running still selects one writer', lambda t:
                       'SPI031 IDEresume result:' in t and 'Running' in t and 'CLI writer closed — Open session' not in t)
        assert 'Chat 2 in SPI031 project' not in tree
        (root / 'IDEresume-hold').unlink()
        observe('resumed turn settled', lambda t: 'Pi response complete.' in t)
        entries = [json.loads(line) for line in ide_file.read_text().splitlines()]
        users = [e['message'] for e in entries if e.get('type') == 'message' and e['message'].get('role') == 'user']
        assert sum('SPI031 IDEresume' in json.dumps(m) for m in users) == 1, users
        assert ide_file.read_bytes().startswith(ide_bytes)
        assert len(list((root / 'agent/sessions').rglob('*.jsonl'))) == 2
        no_new_contexts()
        close()  # documented IDE -> CLI handoff: stop/settle, close and wait.
        cli(cwd, 'SPI031 CLIresume', '--session', str(ide_file))
        restored = receipt('CLIresume', cwd)
        assert 'SPI031 IDEseed' in json.dumps(restored['messages']) and 'SPI031 IDEresume' in json.dumps(restored['messages'])
        no_new_contexts()
        start()
        observe('restart for original CLI history', lambda t: 'No chat selected' in t)
        action('click', 'SPI031 project')
        list_and_choose('SPI031 CLI history', bottom=True)
        observe('CLI -> IDE handoff confirmation', lambda t: 'CLI writer closed — Open session' in t)
        action('click', 'CLI writer closed — Open session')
        observe('CLI history restores saved values rather than global defaults', lambda t:
                'SPI031 CLIseed result:' in t and 'Next prompt model: spi031-local/reasoner' in t
                and 'Next thinking: high' in t and f'Effective working path: {project}' in t)
        send('CLIopen')
        observe('CLI history resumed in IDE', lambda t: 'SPI031 CLIopen result:' in t and 'Pi response complete.' in t)
        receipt('CLIopen', project)
        entries = [json.loads(line) for line in cli_file.read_text().splitlines()]
        assert sum(e.get('type') == 'message' and e['message'].get('role') == 'user'
                   and 'SPI031 CLIopen' in json.dumps(e['message']) for e in entries) == 1
        no_new_contexts()
        close()
        if args.check_cancellation:
            from native_spi014 import alive
            controlled = root / 'scripted-cancellation'
            for name in ['home', 'agent', 'bin', 'dist', 'project']:
                (controlled / name).mkdir(parents=True)
            scripted_project = controlled / 'project'
            scripted_state = controlled / 'home/Library/Application Support/simple-pi-ide'
            scripted_state.mkdir(parents=True)
            (scripted_state / 'projects.json').write_text(json.dumps([{'name': 'SPI031 controlled', 'path': str(scripted_project)}]))
            (controlled / 'package.json').write_text(json.dumps({'name': '@earendil-works/pi-coding-agent', 'version': '1.9.0', 'type': 'module'}))
            shutil.copy(repo / 'tests/support/spi030_sdk.mjs', controlled / 'dist/index.js')
            shutil.copy(repo / 'tests/support/spi031_rpc.py', controlled / 'bin/pi')
            (controlled / 'bin/pi').chmod(0o755)
            (controlled / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
            encoded = '--' + str(scripted_project).lstrip('/').replace('/', '-') + '--'
            scripted_file = controlled / 'agent/sessions' / encoded / 'held.jsonl'
            scripted_file.parent.mkdir(parents=True)
            scripted_entries = [
                {'type': 'session', 'id': '00000000-0000-4000-8000-000000000031', 'cwd': str(scripted_project), 'name': 'Held history'},
                {'type': 'model_change', 'provider': 'fixture', 'modelId': 'reasoner'},
                {'type': 'thinking_level_change', 'thinkingLevel': 'high'},
                {'type': 'message', 'message': {'role': 'user', 'content': 'Scripted saved question'}},
            ]
            scripted_file.write_text(''.join(json.dumps(e) + '\n' for e in scripted_entries))
            scripted_bytes = scripted_file.read_bytes()
            env = {'HOME': str(controlled / 'home'), 'PATH': f"{controlled / 'bin'}:/usr/bin:/bin",
                   'PI_CODING_AGENT_DIR': str(controlled / 'agent')}
            start()
            observe('scripted cancellation profile launch', lambda t: 'SPI031 controlled' in t)
            action('click', 'SPI031 controlled')
            hold = controlled / 'resume-hold'
            active = controlled / 'resume-active'

            def held_open():
                active.unlink(missing_ok=True)
                hold.touch()
                list_and_choose('Held history')
                observe('scripted handoff confirmation', lambda t: 'CLI writer closed — Open session' in t)
                action('click', 'CLI writer closed — Open session')
                observe('scripted Pi startup held; UI responsive', lambda t: 'Opening Pi session…' in t)
                pid = int(wait_for(lambda: active.read_text() if active.exists() else None, 'owned held Pi PID'))
                assert alive(pid)
                return pid

            pid = held_open()
            action('click', 'Cancel')
            observe('cancel dismisses held opening without a chat', lambda t: 'No chat selected' in t)
            list_and_choose('Held history')
            observe('new handoff shown while old child closing', lambda t: 'CLI writer closed — Open session' in t)
            action('click', 'CLI writer closed — Open session')
            observe('overlap blocked until cancelled child finishes', lambda t: 'A prior handoff is still finishing' in t)
            assert scripted_file.read_bytes() == scripted_bytes
            hold.unlink()
            wait_for(lambda: not alive(pid), 'cancelled owned child reaped')
            action('click', 'CLI writer closed — Open session')
            observe('retry after cancellation imports one chat', lambda t: 'Scripted saved question' in t and 'CLI writer closed — Open session' not in t)
            send('CLIopen')
            tree = observe('scripted single resumed append', lambda t: 'SPI031 resumed response' in t and 'Pi response complete.' in t)
            assert 'Chat 2 in SPI031 controlled' not in tree
            assert scripted_file.read_text().count('SPI031 CLIopen') == 1
            close()
            start()
            observe('scripted second launch', lambda t: 'SPI031 controlled' in t and 'No chat selected' in t)
            action('click', 'SPI031 controlled')
            pid = held_open()
            close()
            assert not alive(pid), 'native close must reap owned starting Pi'
            hold.unlink()
            assert sentinel.poll() is None
            observations.append({'stage': 'scripted SDK/RPC cancellation PASS', 'checks': 'responsive Cancel; overlap guard; unchanged history until explicit retry; one resumed append; native close reaps only owned Pi'})
            save()
        observations.append({'stage': 'PASS', 'pi': subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip(),
                             'mode': 'shared' if args.shared else 'nested-worktree', 'cli_id': cli_header['id'], 'symlink_store': args.symlink_store,
                             'binding': binding, 'one_resumed_user_append': True, 'new_worktrees': False,
                             'limits': 'Actual Pi and macOS with controlled model endpoint; no remote-provider or VoiceOver claim.'})
        save()
        print(f'PASS SPI031 actual Pi/native {"shared" if args.shared else "nested-worktree"}; evidence {args.evidence_dir}')


if __name__ == '__main__':
    main()
