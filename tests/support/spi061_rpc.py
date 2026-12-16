#!/usr/bin/python3
"""Disposable subprocess boundary for the owned Pi request adapter; never real Pi."""
import json
from pathlib import Path
import sys
import time

mode, folder = sys.argv[1:]
root = Path(folder)
name = 'Original'
if mode == 'blocked-write':
    (root / 'ready').touch()
    while not (root / 'release').exists():
        time.sleep(0.001)
    sys.exit(0)

for line in sys.stdin:
    request = json.loads(line)
    if mode == 'record':
        with (root / 'received.jsonl').open('a') as received:
            received.write(line)
    kind = request['type']
    data = {
        'get_session_stats': {
            'sessionId': 'fixture', 'userMessages': 1, 'assistantMessages': 2,
            'toolCalls': 3, 'toolResults': 4, 'totalMessages': 7,
            'tokens': {'input': 11, 'output': 12, 'cacheRead': 13,
                       'cacheWrite': 14, 'total': 50}, 'cost': 0.25,
        },
        'get_last_assistant_text': {'text': 'Exact output\n🦀 **Markdown**'},
        'get_tree': {'tree': [], 'leafId': None},
    }.get(kind, {})
    if kind == 'set_session_name':
        name = request['name']
        if mode != 'negative':
            (root / 'history').write_text(name)
    if kind == 'get_state':
        data = {'sessionId': 'fixture', 'sessionFile': str(root / 'history'),
                'sessionName': name if mode != 'wrong-name' else 'Other'}
    response = {'id': request['id'], 'type': 'response', 'command': kind,
                'success': True, 'data': data}
    if mode == 'negative':
        response.update(success=False, error='credential=synthetic-private-diagnostic')
    elif mode == 'wrong-command':
        response['command'] = 'another-command'
    elif mode == 'wrong-type':
        response['type'] = 'message_end'
    elif mode == 'invalid-success':
        response['success'] = 'true'
    elif mode == 'bad-payload':
        response['data'] = {'text': 42, 'tree': False}
    elif mode == 'null-payload':
        response['data'] = {'text': None}
    elif mode == 'malformed':
        print('{bad json', flush=True)
        continue
    elif mode == 'partial-eof':
        sys.stdout.write('{"id":')
        sys.stdout.flush()
        sys.exit(0)
    elif mode == 'eof':
        sys.exit(0)
    elif mode == 'oversized':
        print('x' * (4 * 1024 * 1024 + 1), flush=True)
        continue
    elif mode == 'noise':
        # Wrong/unknown IDs, unrelated events and non-object JSON are not ours.
        for record in [dict(response, id='unknown'), {'type': 'extension_ui_request'},
                       {'id': 42}, None, [1, 2]]:
            print(json.dumps(record), flush=True)
    elif mode == 'only-noise':
        while True:
            print(json.dumps(dict(response, id='unknown')), flush=True)
    elif mode == 'held-open':
        while True:
            time.sleep(1)
    print(json.dumps(response), flush=True)
