#!/usr/bin/python3
"""Disposable Pi boundary with independent per-chat chunk/settlement gates."""
import json
import os
from pathlib import Path
import sys
import uuid
session_id = str(uuid.uuid4())
identity = {'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}
import time

root = Path(os.environ['SPI022_CONTROL_DIR'])
launch_args = sys.argv[1:]
# SPI-044: every launch additionally loads the bundled internal
# tree-navigation extension. The boundary still pins the exact launch
# contract: at most one trailing --extension argument naming the bundled
# file, and nothing else may change.
if len(launch_args) >= 2 and launch_args[-2] == '--extension':
    assert launch_args[-1].endswith('ide-tree-navigate.js')
    launch_args = launch_args[:-2]
assert launch_args in [['--mode', 'rpc'], ['--mode', 'rpc', '--no-session']]
selected = {'provider': 'spi022-fixture', 'id': 'concurrent-streams'}


def emit(record):
    print(json.dumps(record), flush=True)


def gate(name):
    (root / (name + '.ready')).touch()
    deadline = time.monotonic() + 90
    while not (root / name).exists():
        if time.monotonic() >= deadline:
            sys.exit(5)
        time.sleep(0.01)


for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state':
        gate(Path.cwd().name + '-startup')
        data = {**identity, 'model': selected, 'thinkingLevel': 'off'}
    elif kind == 'get_available_thinking_levels':
        data = {'levels': ['off']}
    elif kind == 'get_available_models':
        data = {'models': [selected]}
    elif kind == 'prompt':
        data = {'disposition': 'started'}
    else:
        sys.exit(4)
    emit({'id': request['id'], 'type': 'response', 'command': kind, 'success': True, 'data': data})
    if kind != 'prompt':
        continue
    owner = request['message'].removeprefix('SPI022 run ')
    assert owner in ['A', 'B']
    emit({'type': 'agent_start'})
    emit({'type': 'message_start', 'message': {'role': 'assistant', 'content': []}})
    text = ''
    for index, chunk in enumerate([f'{owner}-first ', f'{owner}-second ', f'{owner}-last.'], 1):
        gate(f'{owner}-chunk-{index}')
        text += chunk
        emit({'type': 'message_update', 'assistantMessageEvent': {
            'type': 'text_delta', 'contentIndex': 0, 'delta': chunk}})
    gate(f'{owner}-end')
    if owner == 'B' and (root / 'fail-B').exists():
        sys.exit(3)
    emit({'type': 'message_end', 'message': {'role': 'assistant',
        'content': [{'type': 'text', 'text': text}], 'stopReason': 'stop'}})
    emit({'type': 'agent_end'})
    gate(f'{owner}-settle')
    emit({'type': 'agent_settled', 'aborted': False})
