#!/usr/bin/python3
"""Scripted external Pi RPC boundary for the SPI-044 tree selector (not actual Pi).

Extends the SPI-043 scripted boundary with the tree operations verified for
SPI-044 against live Pi 1.9.0: get_tree/get_entries report the validated tree
and the live leafId, get_commands lists the IDE's internal ide-tree-navigate
extension command only when the launch actually loaded it, and the documented
supported navigation route dispatches /ide-tree-navigate <entryId> through the
prompt command. Navigation only moves the scripted leaf (root/'tree-leaf');
this boundary never edits session history, mirroring Pi's own behavior. A
`tree-fail` marker makes the tree reads fail so tests can assert the honest
failure view.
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
# SPI-044: the launch additionally loads the bundled internal extension. The
# command list reports it only when the launch actually loaded it, so a
# successful navigation proves the supported operation was available.
extension_loaded = '--extension' in args
file = Path(args[args.index('--session') + 1]) if '--session' in args else None
entries = [json.loads(line) for line in file.read_text().splitlines()] if file else []
header = entries[0] if file else {'id': str(uuid.uuid4())}
if file:
    (root / 'resume-active').write_text(str(os.getpid()))
model = {'provider': 'fixture', 'id': args[args.index('--model') + 1] if '--model' in args else 'reasoner'}
thinking = 'high' if file else 'off'
name = next((e['name'] for e in reversed(entries) if e.get('type') == 'session_info'), header.get('name'))

# SPI-044 fixture tree: a branching history. The scripted leaf starts on the
# main branch's answer; confirming a selection moves it, and only that.
ROOT_ID = '00000000-0000-4000-8000-000000000041'
ANSWER_ID = '00000000-0000-4000-8000-000000000042'
BRANCH_ID = '00000000-0000-4000-8000-000000000043'
leaf_file = root / 'tree-leaf'
if not leaf_file.exists():
    leaf_file.write_text(ANSWER_ID)
TREE = {'tree': [{
    'entry': {'type': 'message', 'id': ROOT_ID, 'parentId': None,
              'timestamp': '2026-02-10T00:00:00.000Z',
              'message': {'role': 'user', 'content': 'SPI044 first question'}},
    'children': [
        {'entry': {'type': 'message', 'id': ANSWER_ID, 'parentId': ROOT_ID,
                   'timestamp': '2026-02-10T00:00:01.000Z',
                   'message': {'role': 'assistant', 'provider': 'fixture', 'model': 'reasoner',
                               'content': [{'type': 'text', 'text': 'SPI044 first answer'}],
                               'stopReason': 'stop'}},
         'children': []},
        {'entry': {'type': 'message', 'id': BRANCH_ID, 'parentId': ROOT_ID,
                   'timestamp': '2026-02-10T00:00:02.000Z',
                   'message': {'role': 'user', 'content': 'SPI044 branched question'}},
         'children': []},
    ]}]}
ENTRY_MESSAGES = [
    {'role': 'user', 'content': 'SPI044 first question'},
    {'role': 'assistant', 'provider': 'fixture', 'model': 'reasoner',
     'content': [{'type': 'text', 'text': 'SPI044 first answer'}], 'stopReason': 'stop'},
    {'role': 'user', 'content': 'SPI044 branched question'},
]


def emit(request, data):
    print(json.dumps({'id': request['id'], 'type': 'response', 'command': request['type'],
                      'success': True, 'data': data}), flush=True)


def fail(request):
    print(json.dumps({'id': request['id'], 'type': 'response', 'command': request['type'],
                      'success': False, 'error': 'synthetic-private-diagnostic'}), flush=True)


def stats(request):
    if (root / 'stats-fail').exists():
        fail(request)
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


def normal_prompt(request):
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
            fail(request)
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
    elif kind == 'get_tree':
        if (root / 'tree-fail').exists():
            fail(request)
        else:
            # The live leaf is re-read so a confirmed navigation is observed.
            emit(request, {**TREE, 'leafId': leaf_file.read_text()})
    elif kind == 'get_entries':
        if (root / 'tree-fail').exists():
            fail(request)
        else:
            emit(request, {'entries': [{'type': 'message', 'message': m} for m in ENTRY_MESSAGES],
                           'leafId': leaf_file.read_text()})
    elif kind == 'get_commands':
        commands = []
        if extension_loaded:
            commands.append({'name': 'ide-tree-navigate',
                             'description': 'Simple Pi IDE internal: move the session tree leaf.',
                             'source': 'extension'})
        emit(request, {'commands': commands})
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
        message = request['message']
        if message.startswith('/ide-tree-navigate') and extension_loaded:
            # The documented supported navigation route: an extension command
            # dispatched through prompt. It only moves the scripted leaf; an
            # unknown target leaves the position unchanged (the IDE verifies
            # the move against get_entries and reports it honestly).
            target = message[len('/ide-tree-navigate'):].strip()
            if target in (ROOT_ID, ANSWER_ID, BRANCH_ID):
                leaf_file.write_text(target)
            emit(request, {'disposition': 'handled'})
        else:
            # Without the loaded extension the command text is an ordinary
            # prompt, exactly as Pi itself would treat it.
            normal_prompt(request)
    else:
        sys.exit(4)
