#!/usr/bin/python3
"""Disposable Pi boundary for session-binding failure and lifecycle coverage."""
import json
import os
from pathlib import Path
import sys
import uuid

launch_args = sys.argv[1:]
# SPI-044: every launch additionally loads the bundled internal
# tree-navigation extension. The boundary still pins the exact launch
# contract: at most one trailing --extension argument naming the bundled
# file, and nothing else may change.
if len(launch_args) >= 2 and launch_args[-2] == '--extension':
    assert launch_args[-1].endswith('ide-tree-navigate.js')
    launch_args = launch_args[:-2]
assert launch_args in [['--mode', 'rpc'], ['--mode', 'rpc', '--no-session']]
root = Path(__file__).resolve().parents[1]
selected = {'provider': 'fixture', 'id': 'configured'}
session_id = str(uuid.uuid4())
session_file = Path(os.environ['PI_CODING_AGENT_DIR']) / 'sessions' / (session_id + '.jsonl')
identity = {'sessionId': session_id, 'sessionFile': str(session_file)}
if '--no-session' in sys.argv:
    identity = {'sessionId': session_id}
for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state':
        data = dict(identity, model=selected, thinkingLevel='off')
        if (root / 'missing-identity').exists():
            data.pop('sessionId')
        if (root / 'invalid-identity').exists():
            data['sessionId'] = '../escape'
        if (root / 'relative-session-file').exists():
            data['sessionFile'] = 'relative.jsonl'
    elif kind == 'get_available_models':
        data = {'models': [selected]}
    elif kind == 'get_available_thinking_levels':
        data = {'levels': ['off']}
    elif kind == 'prompt':
        assert '--no-session' not in sys.argv, 'conversation must be durable'
        session_file.parent.mkdir(parents=True, exist_ok=True)
        with session_file.open('a') as saved:
            if session_file.stat().st_size == 0:
                saved.write(json.dumps({'type': 'session', 'id': session_id, 'cwd': os.getcwd()}) + '\n')
            saved.write(json.dumps({'type': 'message', 'message': request['message']}) + '\n')
        binding_path = root / 'state/session-associations' / (session_id + '.json')
        at_delivery = json.loads(binding_path.read_bytes()) if binding_path.exists() else None
        (root / 'delivered.json').write_text(json.dumps(dict(identity, cwd=os.getcwd(),
            prompt=request['message'], binding_at_delivery=at_delivery)))
        data = {'disposition': 'started'}
    else:
        sys.exit(4)
    print(json.dumps({'id': request['id'], 'type': 'response', 'command': kind,
                      'success': True, 'data': data}), flush=True)
    if kind == 'prompt':
        print(json.dumps({'type': 'message_end', 'message': {'role': 'assistant',
            'content': [{'type': 'text', 'text': 'SPI029 saved ' + session_id}], 'stopReason': 'stop'}}), flush=True)
        print(json.dumps({'type': 'agent_settled', 'aborted': False}), flush=True)
