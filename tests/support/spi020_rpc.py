#!/usr/bin/python3
"""Disposable Pi RPC boundary; controller releases each delayed text update."""
import json
import os
from pathlib import Path
import sys
import uuid
session_id = str(uuid.uuid4())
identity = {'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}
import time

root = Path(os.environ['SPI020_CONTROL_DIR'])
launch_args = sys.argv[1:]
# SPI-044: every launch additionally loads the bundled internal
# tree-navigation extension. The boundary still pins the exact launch
# contract: at most one trailing --extension argument naming the bundled
# file, and nothing else may change.
if len(launch_args) >= 2 and launch_args[-2] == '--extension':
    assert launch_args[-1].endswith('ide-tree-navigate.js')
    launch_args = launch_args[:-2]
assert launch_args in [['--mode', 'rpc'], ['--mode', 'rpc', '--no-session']]
(root / 'child.pid').write_text(str(os.getpid()))
selected = {'provider': 'fixture', 'id': 'streaming'}


def emit(record):
    print(json.dumps(record), flush=True)


def gate(name):
    (root / (name + '.ready')).touch()
    deadline = time.monotonic() + 30
    while not (root / name).exists():
        if time.monotonic() >= deadline:
            sys.exit(5)
        time.sleep(0.01)


def message(text, stop='stop'):
    parts = text.split('\n')
    content = [{'type': 'text', 'text': parts[0]}]
    if len(parts) > 1:
        content += [{'type': 'thinking', 'thinking': 'SPI020-secret-diagnostic'},
                    {'type': 'text', 'text': parts[1]}]
    return {'role': 'assistant', 'content': content,
            'stopReason': stop, 'errorMessage': 'SPI020-secret-diagnostic'}


turn = 0
for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state':
        data = {**identity, 'model': selected, 'thinkingLevel': 'off'}
    elif kind == 'get_available_thinking_levels':
        data = {'levels': ['off']}
    elif kind == 'get_available_models':
        data = {'models': [selected]}
    elif kind == 'prompt':
        turn += 1
        # A previous/unrelated response and buffered text must not affect this turn.
        emit({'id': 'not-this-prompt', 'type': 'response', 'command': kind, 'success': True})
        emit({'type': 'message_end', 'message': message('STALE-SPI020')})
        data = {'disposition': 'started'}
    else:
        sys.exit(4)
    emit({'id': request['id'], 'type': 'response', 'command': kind, 'success': True, 'data': data})
    if kind != 'prompt':
        continue
    emit({'type': 'agent_start'})
    emit({'type': 'message_start', 'message': message('')})
    chunks = ['First ', 'second ', 'third.'] if turn == 1 else ['Error ', 'partial.']
    text = ''
    for index, delta in enumerate(chunks, 1):
        gate(f'{turn}-chunk-{index}')
        separate_block = (root / 'blocks-mode').exists() and turn == 1 and index == 3
        text += ('\n' if separate_block else '') + delta
        # Pi 1.9 wire events strip SDK message/partial snapshots (json.md).
        update = {'type': 'message_update',
                  'assistantMessageEvent': {'type': 'text_delta', 'contentIndex': 2 if separate_block else 0, 'delta': delta}}
        if (root / 'snapshot-mode').exists():
            update['message'] = message(text)
            update['assistantMessageEvent']['partial'] = message(text)
        emit(update)
        emit({'type': 'message_update',
              'assistantMessageEvent': {'type': 'thinking_delta', 'contentIndex': 1,
                                        'delta': 'SPI020-secret-diagnostic'}})
    # Cumulative block text must replace, not append to, the reconstructed block.
    emit({'type': 'message_update',
          'assistantMessageEvent': {'type': 'text_end', 'contentIndex': 2 if '\n' in text else 0,
                                    'content': text.split('\n')[-1]}})
    gate(f'{turn}-end')
    if turn != 1 and (root / 'error-mode').exists():
        if (root / 'error-mode').read_text() == 'malformed':
            print('SPI020-secret-diagnostic', flush=True)
        sys.exit(3)
    stop = 'stop' if turn == 1 else 'error'
    emit({'type': 'message_end', 'message': message(text, stop)})
    emit({'type': 'agent_end'})
    gate(f'{turn}-settle')
    emit({'type': 'agent_settled', 'aborted': False})
