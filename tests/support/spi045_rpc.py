#!/usr/bin/python3
"""Disposable Pi RPC boundary for SPI-045/046/047/048; NOT actual Pi.

Models Pi 1.9/1.10's fork/clone/get_state and manual compact contracts. A fork switches
this RPC process to a new persisted session before the selected user turn,
without touching the source file or changing cwd. Marker files control
external rejection, cancellation, and a held model response. Tests assert
session contents and UI, not request counts/order.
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
header = entries[0] if file else {'id': str(uuid.uuid4()), 'cwd': str(Path.cwd())}
model = {'provider': 'fixture', 'id': 'reasoner'}
thinking = 'high' if file else 'off'


def emit(request, data):
    print(json.dumps({'id': request['id'], 'type': 'response', 'command': request['type'],
                      'success': True, 'data': data}), flush=True)


def fail(request):
    print(json.dumps({'id': request['id'], 'type': 'response', 'command': request['type'],
                      'success': False, 'error': 'synthetic-private-diagnostic'}), flush=True)


def event(kind, **data):
    print(json.dumps({'type': kind, **data}), flush=True)


for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state':
        if header.get('parentSession') and (root / 'fork-state-fail').exists():
            fail(request)
            continue
        emit(request, {'sessionId': header['id'], 'model': model, 'thinkingLevel': thinking,
                       'sessionName': header.get('name'),
                       **({'sessionFile': str(file)} if file else {})})
    elif kind == 'get_available_models':
        emit(request, {'models': [model]})
    elif kind == 'get_available_thinking_levels':
        emit(request, {'levels': ['off', 'high']})
    elif kind in ['set_model', 'set_thinking_level']:
        emit(request, model if kind == 'set_model' else {'thinkingLevel': thinking})
    elif kind == 'get_messages':
        if header.get('parentSession') and (root / 'fork-history-fail').exists():
            fail(request)
        else:
            emit(request, {'messages': [e['message'] for e in entries if e.get('type') == 'message']})
    elif kind == 'get_session_stats':
        messages = [e['message'] for e in entries if e.get('type') == 'message']
        emit(request, {'sessionId': header['id'], 'sessionFile': str(file),
                       'totalMessages': len(messages),
                       'userMessages': sum(m['role'] == 'user' for m in messages),
                       'assistantMessages': sum(m['role'] == 'assistant' for m in messages),
                       'toolCalls': 0, 'toolResults': 0, 'cost': 0,
                       'tokens': dict.fromkeys(['input', 'output', 'cacheRead', 'cacheWrite', 'total'], 0)})
    elif kind == 'get_fork_messages':
        if (root / 'fork-fail').exists():
            fail(request)
        else:
            emit(request, {'messages': [{'entryId': e['id'], 'text': e['message']['content']}
                                       for e in entries if e.get('type') == 'message'
                                       and e['message']['role'] == 'user']})
    elif kind == 'get_last_assistant_text':
        if (root / 'copy-fail').exists():
            fail(request)
        elif (root / 'copy-disconnect').exists():
            sys.exit(0)
        elif (root / 'copy-malformed').exists():
            emit(request, {'text': 42})
        elif (root / 'copy-null').exists():
            emit(request, {'text': None})
        elif (root / 'copy-whitespace').exists():
            emit(request, {'text': ' \n\t'})
        elif (root / 'copy-empty').exists():
            emit(request, {})  # Pi omits undefined text on the wire.
        else:
            emit(request, {'text': 'SPI048 last reply\n**raw Markdown** — café 🦀'})
    elif kind == 'compact':
        if (root / 'compact-fail').exists():
            fail(request)
        elif (root / 'compact-disconnect').exists():
            sys.exit(0)
        elif (root / 'compact-malformed').exists():
            emit(request, {})
        else:
            summary = 'SPI047 actual boundary summary: ' + request.get('customInstructions', '')
            with file.open('a') as saved:
                saved.write(json.dumps({'type': 'compaction', 'summary': summary,
                                       'firstKeptEntryId': 'turn-2', 'tokensBefore': 1234}) + '\n')
            emit(request, {'summary': summary, 'firstKeptEntryId': 'turn-2', 'tokensBefore': 1234})
    elif kind in ['fork', 'clone']:
        if (root / 'fork-fail').exists():
            fail(request)
        elif (root / 'fork-cancel').exists():
            emit(request, {'cancelled': True})
        else:
            selected = len(entries) if kind == 'clone' else next(i for i, e in enumerate(entries) if e.get('id') == request['entryId'])
            if kind == 'fork':
                assert entries[selected]['message']['role'] == 'user'
            assert str(Path.cwd()) == header['cwd']
            text = '' if kind == 'clone' else entries[selected]['message']['content']
            source = file
            header = {**header, 'id': str(uuid.uuid4()), 'parentSession': str(source), 'name': 'SPI045 fork'}
            entries = [header, *entries[1:selected]]
            file = source.parent / (header['id'] + '.jsonl')
            file.write_text(''.join(json.dumps(e) + '\n' for e in entries))
            if (root / 'fork-disconnect').exists():
                sys.exit(0)  # Side effect committed, acknowledgement lost.
            if (root / 'fork-error-after-effect').exists():
                fail(request)  # Runtime replacement failed after file creation.
            else:
                emit(request, {'text': text, 'cancelled': False})
    elif kind == 'prompt':
        assert file and str(Path.cwd()) == header['cwd']
        user = {'role': 'user', 'content': request['message']}
        entry = {'type': 'message', 'id': str(uuid.uuid4()), 'message': user}
        entries.append(entry)
        with file.open('a') as saved:
            saved.write(json.dumps(entry) + '\n')
        emit(request, {'disposition': 'started'})
        event('agent_start')
        deadline = time.monotonic() + 30
        while (root / 'run-hold').exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        assistant = {'role': 'assistant', 'provider': 'fixture', 'model': 'reasoner',
                     'content': [{'type': 'text', 'text': 'SPI045 completed in ' + str(Path.cwd())}],
                     'stopReason': 'stop'}
        entry = {'type': 'message', 'id': str(uuid.uuid4()), 'message': assistant}
        entries.append(entry)
        with file.open('a') as saved:
            saved.write(json.dumps(entry) + '\n')
        event('message_end', message=assistant)
        event('agent_end')
        event('agent_settled', aborted=False)
    else:
        sys.exit(4)
