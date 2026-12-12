#!/usr/bin/env python3
"""SPI-046 native macOS production clone UI with actual Pi 1.9 and local model.
Disposable profile/projects only; external saved-history, identity, cwd and guard
assertions. No remote-provider, VoiceOver or Pi 1.10 compatibility claim.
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
    args = parser.parse_args()
    actual_version = subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip()
    if not actual_version.startswith('1.9.'):
        parser.error(f'the existing session catalog requires Pi 1.9.x; got {actual_version}. '
                     'Pass --actual-pi pointing at a supported executable; this test does not install Pi.')
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi046-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'sentinel.txt').write_text('SPI046 keep project unchanged\n')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI046 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi035_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi046-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models-store.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi046-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': 'plain', 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        env = {'HOME': str(root / 'home'), 'PATH': str(root / 'bin'),
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'LANG': 'en_US.UTF-8'}
        (root / 'finish').touch()
        (root / 'response.txt').write_text('SPI046 first answer')
        seed = subprocess.run([str(args.actual_pi), '--print', '--name', 'SPI046 source',
                               'SPI046 first question'], cwd=project, env=env, capture_output=True, timeout=90)
        assert seed.returncode == 0, seed.stderr.decode(errors='replace')
        source = next((root / 'agent/sessions').rglob('*.jsonl'))
        (root / 'response.txt').write_text('SPI046 second answer')
        seed = subprocess.run([str(args.actual_pi), '--print', '--session', str(source),
                               'SPI046 second question'], cwd=project, env=env, capture_output=True, timeout=90)
        assert seed.returncode == 0, seed.stderr.decode(errors='replace')
        original = source.read_bytes()
        source_header = json.loads(original.splitlines()[0])
        # Actual Pi can veto clone via its supported session_before_fork hook.
        extensions = root / 'agent/extensions'
        extensions.mkdir()
        (extensions / 'cancel-clone.js').write_text(
            "import fs from 'node:fs'; export default function(pi) { "
            "pi.on('session_before_fork', async () => ({cancel: fs.existsSync(" +
            json.dumps(str(root / 'cancel-clone')) + ")})); }")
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
            assert (project / 'sentinel.txt').read_text() == 'SPI046 keep project unchanged\n'
            assert sorted(p.name for p in project.iterdir()) == ['sentinel.txt']
            assert sentinel.poll() is None
            assert all((root / 'agent' / name).read_bytes() == value for name, value in config.items())

        observe('native window', lambda t: 'SPI046 project' in t)
        action('click', 'SPI046 project')
        action('click', 'Resume Pi Session')
        observe('source is listed', lambda t: 'Open session SPI046 source' in t)
        action('click', 'Open session SPI046 source')
        observe('source handoff', lambda t: 'CLI writer closed — Open session' in t)
        action('click', 'CLI writer closed — Open session')
        observe('populated source ready', lambda t: 'SPI046 second answer' in t and 'Next prompt model:' in t)
        slash('/clone')
        observe('clone confirmation', lambda t: 'Clone session now' in t)
        key(53)
        observe('escape preserves source', lambda t: 'Clone session now' not in t and 'SPI046 second answer' in t)
        assert sessions() == [source] and source.read_bytes() == original
        invariant()
        (root / 'cancel-clone').touch()
        slash('/clone')
        observe('clone confirmation before Pi veto', lambda t: 'Clone session now' in t)
        action('click', 'Clone session now')
        observe('actual Pi veto visible', lambda t: 'You canceled the clone at Pi' in t)
        assert sessions() == [source] and source.read_bytes() == original
        action('click', 'Close clone session')
        observe('veto notice survives dismissal', lambda t: 'You canceled the clone at Pi' in t)
        (root / 'cancel-clone').unlink()
        slash('/clone')
        observe('clone reopened', lambda t: 'Clone session now' in t)
        key(36)
        observe('clone ready', lambda t: 'Clone session now' not in t and 'Message composer' in t)
        wait_for(lambda: len(sessions()) == 2, 'distinct persisted clone')
        clone = next(p for p in sessions() if p != source)
        clone_before = clone.read_bytes()
        header = json.loads(clone_before.splitlines()[0])
        assert header['id'] != source_header['id']
        assert header['cwd'] == source_header['cwd'] == str(project)
        assert header['parentSession'] == str(source)
        for content in ['SPI046 first question', 'SPI046 first answer', 'SPI046 second question', 'SPI046 second answer']:
            assert content.encode() in clone_before
        assert source.read_bytes() == original
        observe('all retained history visible', lambda t: all(s in t for s in
                ['SPI046 first question', 'SPI046 first answer', 'SPI046 second question', 'SPI046 second answer']))
        binding = json.loads((state / 'session-associations' / (header['id'] + '.json')).read_text())
        assert binding['project_path'] == binding['effective_cwd'] == str(project)
        assert binding['session_file'] == str(clone)
        slash('/session')
        observe('distinct UI identity', lambda t: f"Session ID: {header['id']}" in t and str(clone) in t)
        key(53)
        slash('/name')
        observe('rename clone', lambda t: 'Rename Pi session' in t)
        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down'], check=True)
        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "SPI046 clone"'], check=True)
        key(36)
        observe('clone under same project and cwd', lambda t: 'SPI046 clone in SPI046 project' in t and
                f'Effective working path: {project}' in t)
        invariant()
        action('click', 'Resume Pi Session')
        observe('source independently resumable', lambda t: 'Open session SPI046 source' in t)
        action('click', 'Open session SPI046 source')
        observe('second source handoff', lambda t: 'CLI writer closed — Open session' in t)
        action('click', 'CLI writer closed — Open session')
        observe('source reopened', lambda t: 'SPI046 second answer' in t and 'Message composer' in t)
        (root / 'finish').unlink()
        (root / 'stream.ready').unlink(missing_ok=True)
        (root / 'response.txt').write_text('SPI046 held source response')
        draft('SPI046 running source')
        action('click', 'Send')
        observe('source running in original cwd', lambda t: 'SPI046 held source response' in t and 'Running' in t)
        action('click', 'SPI046 clone in SPI046 project')
        clone_before_run = clone.read_bytes()
        draft('SPI046 guarded clone continuation')
        action('click', 'Send')
        observe('shared-folder send warning', lambda t: 'Another IDE run is active in this working folder:' in t and
                str(project) in t and 'Continue with the captured message' in t)
        assert clone.read_bytes() == clone_before_run
        action('click', 'Cancel')
        observe('cancel send preserves draft', lambda t: 'SPI046 guarded clone continuation' in t and
                'Another IDE run is active' not in t)
        slash('/clone')
        observe('clone confirmation with source running', lambda t: 'Clone session now' in t)
        key(36)
        observe('shared-folder clone warning', lambda t: 'Continue with the clone' in t and
                'Another IDE run is active in this working folder:' in t)
        key(36)  # Enter cannot silently approve the warning.
        assert len(sessions()) == 2
        action('click', 'Cancel')
        key(53)
        assert clone.read_bytes() == clone_before_run
        (root / 'finish').touch()
        observe('source settles independently', lambda t: 'Running · SPI046 source' not in t)
        source_after_run = source.read_bytes()
        (root / 'response.txt').write_text('SPI046 clone completed')
        draft('SPI046 clone-only continuation')
        action('click', 'Send')
        observe('clone continues independently', lambda t: 'SPI046 clone completed' in t and 'Pi response complete.' in t)
        assert source.read_bytes() == source_after_run
        assert b'SPI046 clone-only continuation' in clone.read_bytes()
        assert b'SPI046 clone-only continuation' not in source.read_bytes()
        invariant()
        observations.append({'stage': 'PASS external assertions', 'actual_pi': actual_version,
                             'source_id': source_header['id'], 'clone_id': header['id'],
                             'cwd': str(project), 'no_new_worktree': True,
                             'source_unchanged_by_clone': True, 'actual_pi_veto_visible': True,
                             'shared_folder_send_and_clone_warnings': True})
        for name, data in [('source-before.jsonl', original), ('clone-before.jsonl', clone_before),
                           ('source-after.jsonl', source.read_bytes()), ('clone-after.jsonl', clone.read_bytes())]:
            (args.evidence_dir / name).write_bytes(data)
        (args.evidence_dir / 'clone-association.json').write_text(json.dumps(binding, indent=2))
        save()
        action('close')
        app.wait(timeout=15)
        assert app.returncode == 0
        print(json.dumps({'result': 'PASS', 'stages': len(observations), 'evidence': str(args.evidence_dir)}))


if __name__ == '__main__':
    main()
