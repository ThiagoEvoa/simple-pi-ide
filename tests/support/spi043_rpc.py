#!/usr/bin/python3
"""Scripted external Pi RPC boundary for SPI-043 scenarios (not actual Pi).

Extends the SPI-033 scripted boundary with the verified `/session` command
result (get_session_stats), computed with Pi 1.9.0's own counting rules:
every message entry counts toward the total, toolResult messages count as
tool results, toolCall content blocks count as tool calls, and usage totals
come from usage-bearing entries. A `stats-fail` marker makes the read fail so
tests can assert the honest failure view.
"""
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
name = next((e['name'] for e in reversed(entries) if e.get('type') == 'session_info'), header.get('name'))


def emit(request, data):
    print(json.dumps({'id': request['id'], 'type': 'response', 'command': request['type'],
                      'success': True, 'data': data}), flush=True)


def stats(request):
    if (root / 'stats-fail').exists():
        print(json.dumps({'id': request['id'], 'type': 'response', 'command': request['type'],
                          'success': False, 'error': 'synthetic-private-diagnostic'}), flush=True)
        return
    # Re-read so a rename or a recorded turn never leaves stale counts.
    live = [json.loads(line) for line in file.read_text().splitlines()] if file else []
    user = sum(1 for e in live if e.get('type') == 'message'
               and e.get('message', {}).get('role') == 'user')
    assistant = sum(1 for e in live if e.get('type') == 'message'
                    and e.get('message', {}).get('role') == 'assistant')
    results = sum(1 for e in live if e.get('type') == 'message'
                  and e.get('message', {}).get('role') == 'toolResult')
    calls = sum(1 for e in live if e.get('type') == 'message'
                and e.get('message', {}).get('role') == 'assistant'
                for c in (e.get('message', {}).get('content') or [])
                if isinstance(c, dict) and c.get('type') == 'toolCall')
    emit(request, {
        'sessionFile': str(file) if file else None,
        'sessionId': header['id'],
        'userMessages': user,
        'assistantMessages': assistant,
        'toolCalls': calls,
        'toolResults': results,
        'totalMessages': user + assistant + results,
        'tokens': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0, 'total': 0},
        'cost': 0,
    })


for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state':
        if file:
            deadline = time.monotonic() + 20
            while (root / 'resume-hold').exists() and time.monotonic() < deadline:
                time.sleep(0.01)
        data = {'sessionId': header['id'], 'model': model, 'thinkingLevel': thinking, 'sessionName': name}
        if file:
            data['sessionFile'] = str(file)
            if (root / 'resume-wrong-id').exists():
                data['sessionId'] = 'another-session'
            if (root / 'resume-clamp').exists():
                data['thinkingLevel'] = 'off'
        emit(request, data)
    elif kind == 'set_session_name':
        deadline = time.monotonic() + 20
        while (root / 'rename-hold').exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        if (root / 'rename-fail').exists():
            print(json.dumps({'id': request['id'], 'type': 'response', 'command': kind,
                              'success': False, 'error': 'synthetic-private-diagnostic'}), flush=True)
        else:
            name = request['name'].strip()
            with file.open('a') as saved:
                saved.write(json.dumps({'type': 'session_info', 'name': name}, ensure_ascii=False) + '\n')
            if (root / 'rename-disconnect').exists():
                sys.exit(0)  # Write committed, acknowledgement lost.
            if (root / 'rename-wrong-name').exists():
                name = 'Unexpected state name'
            emit(request, {})
    elif kind == 'get_session_stats':
        stats(request)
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