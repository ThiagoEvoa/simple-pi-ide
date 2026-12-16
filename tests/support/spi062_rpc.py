#!/usr/bin/python3
"""Disposable Pi RPC boundary for SPI-062 mutation characterization; never real Pi.

Models the Pi 1.9/1.10 fork/clone/compact wire contract at the transport
seam. Mode-driven failure behavior lets tests pin outcome mapping and
side-effect preservation. Every received request is appended to
received.jsonl so tests can prove a mutation was not automatically retried.
"""
import json
import sys
import time
from pathlib import Path

mode = sys.argv[1]
root = Path(sys.argv[2])
history = root / 'history'
SIDE_EFFECT = root / 'forked-session.jsonl'


def respond(request, data):
    print(json.dumps({'id': request['id'], 'type': 'response',
                      'command': request['type'], 'success': True, 'data': data}),
          flush=True)


def reject(request, error):
    print(json.dumps({'id': request['id'], 'type': 'response',
                      'command': request['type'], 'success': False, 'error': error}),
          flush=True)


def noise_response(wrong_id):
    print(json.dumps({'id': wrong_id, 'type': 'response', 'command': 'noise',
                      'success': True, 'data': {}}), flush=True)


def event(kind):
    print(json.dumps({'type': kind}), flush=True)


def commit_fork_side_effect():
    """An external effect a mutation may commit before its acknowledgement."""
    SIDE_EFFECT.write_text(json.dumps({'type': 'header', 'id': 'forked'}) + '\n')


def commit_compaction():
    with history.open('a') as saved:
        saved.write(json.dumps({'type': 'compaction', 'summary': 'SPI062 boundary summary',
                                'firstKeptEntryId': 'turn-2', 'tokensBefore': 1234}) + '\n')


if mode == 'blocked-write':
    # Never read stdin: a bounded write cannot complete delivery.
    (root / 'ready').touch()
    while True:
        time.sleep(0.01)

if mode == 'silent':
    # Consume requests but never answer: the operation deadline must settle.
    for line in sys.stdin:
        pass
    sys.exit(0)

for line in sys.stdin:
    request = json.loads(line)
    with (root / 'received.jsonl').open('a') as received:
        received.write(line)
    kind = request['type']
    if kind == 'get_fork_messages':
        if mode == 'read-negative':
            reject(request, 'credential=synthetic-private-diagnostic')
        elif mode == 'stale-then-valid':
            event('agent_start')
            noise_response('ide-fork-999')
            respond(request, {'messages': [{'entryId': 'e1', 'text': 'first'}]})
        else:
            respond(request, {'messages': [{'entryId': 'e1', 'text': 'first'}]})
    elif kind in ('fork', 'clone'):
        if mode in ('success', 'fork-negative-after-effect', 'fork-lost-ack',
                    'fork-malformed-result', 'fork-wrong-command',
                    'stale-then-valid'):
            commit_fork_side_effect()
        if mode == 'fork-negative-after-effect':
            reject(request, 'credential=synthetic-private-diagnostic')
        elif mode == 'fork-lost-ack':
            sys.exit(0)  # Side effect committed, acknowledgement lost.
        elif mode == 'fork-malformed-result':
            respond(request, {'cancelled': 'yes', 'text': 42})
        elif mode == 'fork-wrong-command':
            print(json.dumps({'id': request['id'], 'type': 'response',
                              'command': 'get_state', 'success': True,
                              'data': {}}), flush=True)
        elif mode == 'stale-then-valid':
            event('agent_start')
            noise_response('ide-fork-999')
            respond(request, {'cancelled': False, 'text': 't'})
        else:
            respond(request, {'cancelled': False, 'text': 't'})
    elif kind == 'compact':
        if mode == 'compact-malformed':
            commit_compaction()  # Side effect committed before the answer.
            respond(request, {'summary': 'SPI062 boundary summary',
                              'tokensBefore': 1234})  # firstKeptEntryId missing.
        elif mode == 'compact-lost-ack':
            commit_compaction()
            sys.exit(0)  # Side effect committed, acknowledgement lost.
        elif mode == 'compact-negative-allowlisted':
            reject(request, 'Nothing to compact (session too small)')
        elif mode == 'compact-negative-already':
            reject(request, 'Already compacted')
        elif mode == 'compact-negative-cancelled':
            reject(request, 'Compaction cancelled')
        elif mode == 'compact-negative-private':
            reject(request, 'credential=synthetic-private-diagnostic')
        elif mode == 'stale-then-valid':
            commit_compaction()
            event('agent_end')
            noise_response('ide-compact-999')
            respond(request, {'summary': 'SPI062 boundary summary',
                              'firstKeptEntryId': 'turn-2', 'tokensBefore': 1234})
        else:
            commit_compaction()
            respond(request, {'summary': 'SPI062 boundary summary',
                              'firstKeptEntryId': 'turn-2', 'tokensBefore': 1234})
    else:
        sys.exit(4)
