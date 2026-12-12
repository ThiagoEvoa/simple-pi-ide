#!/usr/bin/env python3
"""SPI-047 native macOS production compact UI with actual Pi 1.9 and local model.
Disposable profile/projects only; saved compaction, CLI reopen and failure
assertions. No remote-provider, VoiceOver or Pi 1.10 compatibility claim.
"""
import argparse
import base64
import contextlib
import json
from pathlib import Path
import re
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
    with tempfile.TemporaryDirectory(prefix='spi047-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'sentinel.txt').write_text('SPI047 keep project unchanged\n')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI047 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi047_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi047-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'compaction': {'enabled': False, 'keepRecentTokens': 256, 'reserveTokens': 1024}, 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models-store.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi047-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': 'plain', 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        env = {'HOME': str(root / 'home'), 'PATH': str(root / 'bin'),
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'LANG': 'en_US.UTF-8'}
        (root / 'finish').touch()
        (root / 'response.txt').write_text('SPI047 first answer')
        seed = subprocess.run([str(args.actual_pi), '--print', '--name', 'SPI047 source',
                               'SPI047 first question'], cwd=project, env=env, capture_output=True, timeout=90)
        assert seed.returncode == 0, seed.stderr.decode(errors='replace')
        source = next((root / 'agent/sessions').rglob('*.jsonl'))
        (root / 'response.txt').write_text('SPI047 second answer')
        seed = subprocess.run([str(args.actual_pi), '--print', '--session', str(source),
                               'SPI047 second question ' + 'Harmless disposable compaction context. ' * 500], cwd=project, env=env, capture_output=True, timeout=90)
        assert seed.returncode == 0, seed.stderr.decode(errors='replace')
        original = source.read_bytes()
        seed_guard = subprocess.run([str(args.actual_pi), '--print', '--name', 'SPI047 guard session',
                                     'SPI047 guard seed'], cwd=project, env=env, capture_output=True, timeout=90)
        assert seed_guard.returncode == 0, seed_guard.stderr.decode(errors='replace')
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

        def invariant():
            assert not list(state.joinpath('worktrees').glob('*/context.json'))
            assert (state / 'projects.json').read_bytes() == projects
            assert (project / 'sentinel.txt').read_text() == 'SPI047 keep project unchanged\n'
            assert sorted(p.name for p in project.iterdir()) == ['sentinel.txt']
            assert sentinel.poll() is None
            assert all((root / 'agent' / name).read_bytes() == value for name, value in config.items())

        observe('native window', lambda t: 'SPI047 project' in t)
        action('click', 'SPI047 project')
        action('click', 'Resume Pi Session')
        observe('source is listed', lambda t: 'Open session SPI047 source' in t)
        action('click', 'Open session SPI047 source')
        observe('source handoff', lambda t: 'CLI writer closed — Open session' in t)
        action('click', 'CLI writer closed — Open session')
        observe('populated source ready', lambda t: 'SPI047 second answer' in t and 'Next prompt model:' in t)
        slash('/compact')
        observe('optional graphical instructions', lambda t: 'Optional compaction instructions' in t)
        key(53)
        observe('escape cancels before compaction', lambda t: 'Compact session now' not in t and 'SPI047 second answer' in t)
        assert source.read_bytes() == original

        # Real provider failure through actual Pi must never become UI success.
        (root / 'provider-error').touch()
        slash('/compact')
        action('click', 'Compact session now')
        observe('actual Pi compaction error', lambda t: 'Pi could not compact' in t)
        tree = action('window-tree')
        assert 'Pi completed compaction.' not in tree, tree
        assert not any(json.loads(line).get('type') == 'compaction' for line in source.read_text().splitlines())
        action('click', 'Close compaction')
        (root / 'provider-error').unlink()

        # Hold another actual IDE run in the same folder and check the guard.
        action('click', 'Resume Pi Session')
        observe('guard session available', lambda t: 'Open session SPI047 guard session' in t)
        action('click', 'Open session SPI047 guard session')
        observe('guard session handoff', lambda t: 'CLI writer closed — Open session' in t)
        action('click', 'CLI writer closed — Open session')
        observe('guard session ready', lambda t: 'SPI047 guard seed' in t and 'Next prompt model:' in t)
        (root / 'finish').unlink()
        (root / 'response.txt').write_text('SPI047 held guard response')
        draft('SPI047 held guard run')
        action('click', 'Send')
        observe('real same-folder run active', lambda t: 'SPI047 held guard response' in t and 'Running' in t)
        action('click', 'SPI047 source in SPI047 project')
        before_guard = source.read_bytes()
        slash('/compact')
        action('click', 'Compact session now')
        observe('shared-folder compact warning', lambda t: 'Another IDE run is active in this working folder.' in t and 'Continue compaction' in t)
        action('click', 'Close compaction')
        assert source.read_bytes() == before_guard
        observe('guard cancellation unchanged', lambda t: 'Compact session now' not in t)

        # Confirm explicitly while the other run remains active.

        (root / 'response.txt').write_text('SPI047 preserved actual summary marker')
        slash('/compact')
        action('click', 'Optional compaction instructions')
        subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "Preserve SPI047 custom instruction marker"'], check=True, capture_output=True)
        action('click', 'Compact session now')
        observe('explicit approval required', lambda t: 'Continue compaction' in t)
        action('click', 'Continue compaction')
        observe('native progress, no fabricated success', lambda t: 'Compacting through Pi' in t and 'Pi completed compaction.' not in t)
        key(53)
        observe('Escape cannot abandon pending compact', lambda t: 'Compacting through Pi' in t)
        action('close')
        observe('quit guards pending compact', lambda t: 'Quit Simple Pi IDE?' in t and 'compact' in t)
        action('click', 'Stay Open')
        observe('pending compact survives Stay Open', lambda t: 'Compacting through Pi' in t)
        (root / 'finish').touch()
        observe('actual Pi confirmed compaction', lambda t: 'Pi completed compaction.' in t and 'SPI047 preserved actual summary marker' in t)
        compactions = [json.loads(line) for line in source.read_text().splitlines() if json.loads(line).get('type') == 'compaction']
        assert len(compactions) == 1, compactions
        compact = compactions[0]
        assert compact['summary'] == 'SPI047 preserved actual summary marker', compact
        assert compact['tokensBefore'] > 0 and compact['firstKeptEntryId'], compact
        requests = [json.loads(line) for line in (root / 'provider-requests.jsonl').read_text().splitlines()]
        assert 'Preserve SPI047 custom instruction marker' in json.dumps(requests), requests
        invariant()
        action('click', 'Close compaction')
        observe('completion persists outside dialog', lambda t: 'Pi completed compaction.' in t)
        # Release the IDE writer before reopening the same actual session in CLI.
        stop_owned_process(app)
        exported = args.evidence_dir / 'compacted.html'
        cli = subprocess.run([str(args.actual_pi), '--export', str(source), str(exported)],
                             cwd=project, env=env, capture_output=True, timeout=30)
        assert cli.returncode == 0, cli.stderr.decode(errors='replace')
        export_data = re.search(r'<script[^>]*id="session-data"[^>]*>(.*?)</script>', exported.read_text(), re.S).group(1).strip()
        assert 'SPI047 preserved actual summary marker' in base64.b64decode(export_data).decode()
        (root / 'response.txt').write_text('SPI047 CLI continuity confirmed')
        resumed = subprocess.run([str(args.actual_pi), '--print', '--session', str(source), 'SPI047 CLI continuity check'],
                                 cwd=project, env=env, capture_output=True, timeout=90)
        assert resumed.returncode == 0 and b'SPI047 CLI continuity confirmed' in resumed.stdout, resumed.stderr.decode(errors='replace')
        final_request = json.loads((root / 'provider-requests.jsonl').read_text().splitlines()[-1])
        assert 'SPI047 preserved actual summary marker' in json.dumps(final_request), final_request
        (args.evidence_dir / 'saved-compaction.json').write_text(json.dumps(compact, indent=2))
        (args.evidence_dir / 'cli-reopen.txt').write_text('Actual Pi --export <saved session> <HTML>: exit 0; saved summary marker present. Then --print --session <saved session>: exit 0; provider receives compacted context and CLI continuity response observed.\n')
        observations.append({'stage': 'CLI reopen/export verified actual saved compaction', 'compaction': compact})
        save()
        print(json.dumps({'result': 'PASS', 'pi': actual_version, 'stages': len(observations), 'evidence': str(args.evidence_dir)}))


if __name__ == '__main__':
    main()
