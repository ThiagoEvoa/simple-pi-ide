#!/usr/bin/python3
"""Disposable RPC boundary for SPI-027; inbox reflects delivered model/prompt."""
import json
import os
from pathlib import Path
import sys
import uuid
session_id = str(uuid.uuid4())
identity = {'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}
import time

root = Path(os.environ['SPI027_CONTROL_DIR'])
selected = {'provider': 'spi027-local', 'id': 'original'}
models = [dict(selected, id=name) for name in ['original', 'next-model']]
history = []
assert sys.argv[1:] in [['--mode', 'rpc'], ['--mode', 'rpc', '--no-session']]
for line in sys.stdin:
    r = json.loads(line)
    kind = r['type']
    success = True
    if kind == 'get_state':
        data = {**identity, 'model': selected, 'thinkingLevel': 'off'}
    elif kind == 'get_available_models':
        data = {'models': models if not (root / 'remove-model').exists() else models[:1]}
    elif kind == 'get_available_thinking_levels':
        data = {'levels': ['off']}
    elif kind == 'set_model':
        desired = {'provider': r['provider'], 'id': r['modelId']}
        success = desired in models and not (root / 'reject-model').exists()
        if success:
            selected = desired
        data = selected
    elif kind == 'prompt':
        data = {'disposition': 'started'}
    else:
        sys.exit(4)
    print(json.dumps({'id': r['id'], 'type': 'response', 'command': kind,
                      'success': success, 'data': data}), flush=True)
    if kind != 'prompt':
        continue
    turn = r['message'].removeprefix('SPI027 ')
    (root / (turn + '-request.json')).write_text(json.dumps({'model': selected['id'], 'prompt': r['message'], 'previous': list(history)}))
    history.append(r['message'])
    print(json.dumps({'type': 'agent_start'}), flush=True)
    print(json.dumps({'type': 'message_start', 'message': {'role': 'assistant', 'content': []}}), flush=True)
    text = f'{turn} response from {selected["id"]}'
    print(json.dumps({'type': 'message_update', 'assistantMessageEvent': {
        'type': 'text_delta', 'contentIndex': 0, 'delta': text}}), flush=True)
    deadline = time.monotonic() + 90
    while not (root / (turn + '-release')).exists():
        if time.monotonic() >= deadline:
            sys.exit(5)
        time.sleep(0.01)
    print(json.dumps({'type': 'message_end', 'message': {'role': 'assistant',
        'content': [{'type': 'text', 'text': text}], 'stopReason': 'stop'}}), flush=True)
    print(json.dumps({'type': 'agent_settled', 'aborted': False}), flush=True)
