#!/usr/bin/python3
"""Disposable Pi boundary: held turn, delivered-message inbox, explicit settlement."""
import json
import os
from pathlib import Path
import sys
import uuid
session_id = str(uuid.uuid4())
identity = {'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}
import threading
import time

root = Path(os.environ['SPI023_CONTROL_DIR'])
launch_args = sys.argv[1:]
# SPI-044: every launch additionally loads the bundled internal
# tree-navigation extension. The boundary still pins the exact launch
# contract: at most one trailing --extension argument naming the bundled
# file, and nothing else may change.
if len(launch_args) >= 2 and launch_args[-2] == '--extension':
    assert launch_args[-1].endswith('ide-tree-navigate.js')
    launch_args = launch_args[:-2]
assert launch_args in [['--mode', 'rpc'], ['--mode', 'rpc', '--no-session']]
model = {'provider': 'spi023-fixture', 'id': 'drafts'}
lock = threading.Lock()
inbox = []


def emit(record):
    with lock:
        print(json.dumps(record), flush=True)


def gate(name):
    (root / (name + '.ready')).touch()
    deadline = time.monotonic() + 90
    while not (root / name).exists():
        if time.monotonic() >= deadline:
            os._exit(5)
        time.sleep(0.01)


def run(turn):
    emit({'type': 'agent_start'})
    emit({'type': 'message_start', 'message': {'role': 'assistant', 'content': []}})
    emit({'type': 'message_update', 'assistantMessageEvent': {
        'type': 'text_delta', 'contentIndex': 0, 'delta': f'Turn {turn} streaming'}})
    gate(f'{turn}-end')
    emit({'type': 'message_end', 'message': {'role': 'assistant',
        'content': [{'type': 'text', 'text': f'Turn {turn} complete'}], 'stopReason': 'stop'}})
    emit({'type': 'agent_end'})
    gate(f'{turn}-settle')
    emit({'type': 'agent_settled', 'aborted': False})


for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state':
        data = {**identity, 'model': model, 'thinkingLevel': 'off'}
    elif kind == 'get_available_thinking_levels':
        data = {'levels': ['off']}
    elif kind == 'get_available_models':
        data = {'models': [model]}
    elif kind in ['prompt', 'steer', 'follow_up']:
        # External delivered effects, not observations of app-private calls.
        inbox.append({'kind': kind, 'message': request['message'], 'cwd': os.getcwd()})
        temporary = root / 'inbox.tmp'
        temporary.write_text(json.dumps(inbox))
        temporary.replace(root / 'inbox.json')
        data = {'disposition': 'started'}
    else:
        sys.exit(4)
    emit({'id': request['id'], 'type': 'response', 'command': kind, 'success': True, 'data': data})
    if kind == 'prompt':
        threading.Thread(target=run, args=(len(inbox),), daemon=True).start()
