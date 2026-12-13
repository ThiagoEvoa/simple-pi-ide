#!/usr/bin/env python3
"""SPI-048 native macOS /copy and external AppKit scratch paste, actual Pi.

cargo build --locked --bin simple-pi-ide
python3 -B tests/native_spi048.py --actual-pi /opt/homebrew/bin/pi --evidence-dir /tmp/spi048-native

Only disposable profile/projects and owned processes. Production 960x640 UI,
physical keys/clicks, native AX observations and Pi's saved user messages.
No remote-provider or VoiceOver claim. Evidence persisted after each stage.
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
    repo = Path(__file__).resolve().parents[1]
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix='spi048-native.') as temporary, contextlib.ExitStack() as processes:
        root = Path(temporary).resolve()
        for name in ['home', 'agent', 'bin', 'project']:
            (root / name).mkdir()
        project = root / 'project'
        (project / 'sentinel.txt').write_text('SPI048 keep project unchanged\n')
        state = root / 'home/Library/Application Support/simple-pi-ide'
        state.mkdir(parents=True)
        projects = json.dumps([{'name': 'SPI048 project', 'path': str(project)}]).encode()
        (state / 'projects.json').write_bytes(projects)
        (root / 'bin/pi').symlink_to(args.actual_pi.resolve(strict=True))
        (root / 'bin/node').symlink_to(Path(shutil.which('node')).resolve(strict=True))
        provider_log = processes.enter_context((args.evidence_dir / 'provider.log').open('wb'))
        provider = subprocess.Popen(['/usr/bin/python3', str(repo / 'tests/support/spi035_provider.py'), str(root)],
                                    stdout=subprocess.PIPE, stderr=provider_log, text=True)
        processes.callback(stop_owned_process, provider)
        port = int(provider.stdout.readline())
        (root / 'agent/settings.json').write_text(json.dumps({
            'defaultProvider': 'spi035-local', 'defaultModel': 'plain', 'defaultThinkingLevel': 'off',
            'defaultProjectTrust': 'ask', 'retry': {'enabled': False}}))
        (root / 'agent/auth.json').write_text('{}')
        (root / 'agent/models-store.json').write_text('{}')
        (root / 'agent/models.json').write_text(json.dumps({'providers': {'spi035-local': {
            'baseUrl': f'http://127.0.0.1:{port}/v1', 'api': 'openai-completions',
            'apiKey': 'fixture-not-a-secret', 'models': [
                {'id': 'plain', 'reasoning': False, 'input': ['text'], 'contextWindow': 32768, 'maxTokens': 1024,
                 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0}}]}}}))
        config = {p.name: p.read_bytes() for p in (root / 'agent').iterdir() if p.is_file()}
        env = {'HOME': str(root / 'home'), 'PATH': str(root / 'bin'),
               'PI_CODING_AGENT_DIR': str(root / 'agent'), 'LANG': 'en_US.UTF-8'}
        driver = root / 'driver'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/native_spi014.swift'), '-o', str(driver)], check=True)
        clipboard = root / 'clipboard'
        subprocess.run(['xcrun', 'swiftc', str(repo / 'tests/support/spi048_clipboard.swift'), '-o', str(clipboard)], check=True)
        original_clipboard = root / 'original-clipboard.json'
        original_clipboard.write_bytes(subprocess.check_output([str(clipboard), 'snapshot']))
        def restore_clipboard():
            subprocess.run([str(clipboard), 'restore', str(original_clipboard)], check=True)
            restored = json.loads(subprocess.check_output([str(clipboard), 'snapshot']))
            assert restored['items'] == json.loads(original_clipboard.read_bytes())['items'], 'original clipboard restoration failed'
        processes.callback(restore_clipboard)
        scratch_file = root / 'pasted.txt'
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

        def text(value):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to keystroke {json.dumps(value)}'],
                           check=True, capture_output=True, timeout=10)

        def key(code, modifiers=''):
            subprocess.run(['osascript', '-e', f'tell application "System Events" to key code {code}{modifiers}'],
                           check=True, capture_output=True, timeout=10)

        def draft(value):
            action('click', 'Message composer')
            subprocess.run(['osascript', '-e', 'tell application "System Events" to keystroke "a" using command down'],
                           check=True, capture_output=True, timeout=10)
            text(value)

        def users():
            entries = []
            for path in (root / 'agent/sessions').rglob('*.jsonl'):
                for line in path.read_text().splitlines():
                    record = json.loads(line)
                    message = record.get('message', {})
                    if record.get('type') == 'message' and message.get('role') == 'user':
                        entries.append(message['content'])
            return entries

        def only_prompt():
            entries = users()
            assert len(entries) == 1, entries
            content = entries[0]
            assert content == [{'type': 'text', 'text': 'SPI048 real prompt'}], entries

        def clipboard_snapshot():
            return json.loads(subprocess.check_output([str(clipboard), 'snapshot']))

        def paste_and_assert(expected):
            scratch_file.unlink(missing_ok=True)
            scratch = subprocess.Popen([str(clipboard), 'scratch', str(scratch_file)])
            processes.callback(stop_owned_process, scratch)
            wait_for(scratch_file.exists, 'scratch field ready')
            subprocess.check_output([str(driver), str(scratch.pid), 'click', 'SPI048 scratch field'], text=True, timeout=15)
            key(0, ' using command down')  # Select all in external native scratch.
            key(9, ' using command down')  # Actual macOS Paste, not injected text.
            try:
                wait_for(lambda: scratch_file.read_text() == expected, 'external scratch paste equals expected response')
            except AssertionError:
                observations.append({'stage': 'FAILED scratch paste', 'actual': scratch_file.read_text(),
                                     'tree': subprocess.check_output([str(driver), str(scratch.pid), 'window-tree'], text=True)})
                save()
                raise
            observations.append({'stage': 'external AppKit scratch paste verified', 'text': scratch_file.read_text()})
            save()
            stop_owned_process(scratch)

        observe('native window', lambda t: 'SPI048 project' in t)
        action('click', 'SPI048 project')
        action('click', 'New Chat in SPI048 project')
        observe('Pi default preview ready', lambda t: 'Next prompt model: spi035-local/plain' in t)
        subprocess.run(['/usr/bin/pbcopy'], input=b'SPI048 preexisting clipboard sentinel', check=True)
        before = clipboard_snapshot()
        draft('/copy')
        key(36)
        observe('no-content outcome on unsent chat', lambda t: 'No assistant response to copy' in t)
        assert clipboard_snapshot() == before, 'empty copy must not even replace the pasteboard'
        assert not users(), users()
        paste_and_assert('SPI048 preexisting clipboard sentinel')

        expected = 'SPI048 actual Pi answer\n**raw Markdown**, café 🦀\nlast line'
        (root / 'response.txt').write_text(expected)
        draft('SPI048 real question')
        action('click', 'Send')
        observe('actual Pi streamed response held busy', lambda t: 'SPI048 actual Pi answer' in t and '\nStop\n' in t)
        draft('/copy')
        key(36)
        observe('busy copy paused', lambda t: 'Commands paused while Pi is busy' in t)
        assert clipboard_snapshot() == before
        (root / 'finish').touch()
        observe('actual Pi response complete', lambda t: 'Pi response complete.' in t and '\nStop\n' not in t)
        key(36)
        observe('copy completed through production slash activation', lambda t: 'Copied last assistant response to the system clipboard.' in t)
        assert subprocess.check_output(['/usr/bin/pbpaste']).decode('utf-8') == expected
        paste_and_assert(expected)
        # Pi's most recent normally-ended reply has no eligible text. The
        # supported RPC must decide this, not a scan of our older transcript.
        (root / 'response.txt').write_text(' \n\t')
        draft('SPI048 blank reply question')
        action('click', 'Send')
        observe('actual Pi blank reply completed', lambda t: 'SPI048 blank reply question' in t and 'Pi response complete.' in t)
        before_empty_reply = clipboard_snapshot()
        draft('/copy')
        key(36)
        observe('Pi reports no eligible text in open session', lambda t: 'No assistant response to copy' in t)
        assert clipboard_snapshot() == before_empty_reply
        paste_and_assert(expected)
        # A new empty chat must not copy a previous chat's response or clear it.
        action('click', 'New Chat in SPI048 project')
        observe('second empty chat ready', lambda t: 'Unsent chat 2 in SPI048 project' in t)
        after_copy = clipboard_snapshot()
        draft('/copy')
        key(36)
        observe('empty second chat no-content outcome', lambda t: 'No assistant response to copy' in t)
        assert clipboard_snapshot() == after_copy
        paste_and_assert(expected)
        saved = list((root / 'agent/sessions').rglob('*.jsonl'))
        assert len(saved) == 1, saved
        entries = [json.loads(line) for line in saved[0].read_text().splitlines()]
        assistants = [e['message'] for e in entries if e.get('message', {}).get('role') == 'assistant']
        assert ''.join(c['text'] for c in assistants[-2]['content'] if c['type'] == 'text').strip() == expected
        assert not ''.join(c['text'] for c in assistants[-1]['content'] if c['type'] == 'text').strip()
        assert users() == [[{'type': 'text', 'text': prompt}] for prompt in ['SPI048 real question', 'SPI048 blank reply question']], users()
        for name, original in config.items():
            assert (root / 'agent' / name).read_bytes() == original, name
        assert (state / 'projects.json').read_bytes() == projects
        assert (project / 'sentinel.txt').read_text() == 'SPI048 keep project unchanged\n'
        assert sentinel.poll() is None
        observations.append({'stage': 'PASS', 'pi': subprocess.check_output([str(args.actual_pi), '--version'], text=True).strip(),
                             'saved_user_messages': users(), 'clipboard_exact_text': expected,
                             'empty_clipboard_content_types_and_change_count_unchanged': True,
                             'config_and_project_unchanged': True, 'sentinel_alive': True,
                             'limits': 'Actual Pi, controlled loopback model. Native macOS paste to separate AppKit scratch field. No remote-provider or VoiceOver claim.'})
        save()
        print('PASS SPI048 native macOS, actual Pi, system clipboard and external scratch paste; evidence:', args.evidence_dir)


if __name__ == '__main__':
    main()
