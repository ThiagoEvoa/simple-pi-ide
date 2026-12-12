#!/usr/bin/python3
"""Disposable external Pi RPC boundary for resume rejection/recovery scenarios."""
import json
import os
from pathlib import Path
import sys
import time
import uuid

root = Path(os.environ['PI_CODING_AGENT_DIR']).parent
args = sys.argv[1:]
assert args[:2] == ['--mode', 'rpc']
file = Path(args[args.index('--session') + 1]) if '--session' in args else None
entries = [json.loads(line) for line in file.read_text().splitlines()] if file else []
header = entries[0] if file else {'id': str(uuid.uuid4())}
if file:
    (root / 'resume-active').write_text(str(os.getpid()))
model = {'provider': 'fixture', 'id': args[args.index('--model') + 1] if '--model' in args else 'reasoner'}
thinking = 'high' if file else 'off'


def emit(request, data):
    print(json.dumps({'id': request['id'], 'type': 'response', 'command': request['type'],
                      'success': True, 'data': data}), flush=True)


for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state':
        if file:
            deadline = time.monotonic() + 20
            while (root / 'resume-hold').exists() and time.monotonic() < deadline:
                time.sleep(0.01)
        data = {'sessionId': header['id'], 'model': model, 'thinkingLevel': thinking}
        if file:
            data['sessionFile'] = str(file)
            if (root / 'resume-wrong-id').exists():
                data['sessionId'] = 'another-session'
            if (root / 'resume-clamp').exists():
                data['thinkingLevel'] = 'off'
        emit(request, data)
    elif kind == 'get_available_models':
        emit(request, {'models': [{'provider': 'fixture', 'id': name,
                                 **({'api': 'pi-virtual'} if name == 'reasoner' and (root / 'virtual-reasoner').exists() else {})}
                                for name in ['reasoner', 'other-reasoner']]})
    elif kind == 'get_available_thinking_levels':
        emit(request, {'levels': ['off', 'high']})
    elif kind == 'get_messages':
        emit(request, {'messages': [e['message'] for e in entries if e.get('type') == 'message']})
    elif kind in ['set_model', 'set_thinking_level']:
        emit(request, model if kind == 'set_model' else {'thinkingLevel': thinking})
    elif kind == 'prompt':
        assert file and Path.cwd() == Path(header['cwd'])
        user = {'role': 'user', 'content': request['message']}
        assistant = {'role': 'assistant', 'provider': 'fixture', 'model': 'reasoner',
                     'content': [{'type': 'text', 'text': 'SPI031 resumed response'}], 'stopReason': 'stop'}
        with file.open('a') as saved:
            for message in [user, assistant]:
                saved.write(json.dumps({'type': 'message', 'message': message}) + '\n')
        emit(request, {'disposition': 'started'})
        print(json.dumps({'type': 'message_end', 'message': assistant}), flush=True)
        print(json.dumps({'type': 'agent_settled', 'aborted': False}), flush=True)
    else:
        sys.exit(4)
