#!/usr/bin/python3
"""Disposable Pi boundary for SPI-024. Each process owns a project, turn-scoped
hold gates, delivered inbox, and real sentinel file. No credentials/model calls.
"""
import json
import os
from pathlib import Path
import sys
import uuid
session_id = str(uuid.uuid4())
identity = {'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}
import threading
import time

root = Path(os.environ['SPI024_CONTROL_DIR'])
launch_args = sys.argv[1:]
# SPI-044: every launch additionally loads the bundled internal
# tree-navigation extension. The boundary still pins the exact launch
# contract: at most one trailing --extension argument naming the bundled
# file, and nothing else may change.
if len(launch_args) >= 2 and launch_args[-2] == '--extension':
    assert launch_args[-1].endswith('ide-tree-navigate.js')
    launch_args = launch_args[:-2]
assert launch_args in [['--mode', 'rpc'], ['--mode', 'rpc', '--no-session']]
owner = 'B' if Path.cwd().name == 'project-b' else 'A'
model = {'provider': 'spi024-fixture', 'id': 'stop-confirmation'}
lock = threading.Lock()
inbox = []
turn = 0
attempt = 0
worker = None
active = False
cancelled = threading.Event()


def emit(record):
    with lock:
        print(json.dumps(record), flush=True)


def gate(name, abortable=True):
    (root / (name + '.ready')).touch()
    deadline = time.monotonic() + 180
    while not (root / name).exists():
        if abortable and cancelled.is_set():
            return False
        if time.monotonic() >= deadline:
            os._exit(5)
        time.sleep(0.01)
    return not (abortable and cancelled.is_set())


def run(turn):
    global active
    prefix = f'{owner}-t{turn}'
    emit({'type': 'agent_start'})
    emit({'type': 'message_start', 'message': {'role': 'assistant', 'content': []}})
    # This file is a real effect in the chat's effective cwd, not just text.
    Path('spi024-sentinel.txt').write_text(f'SPI024 file retained for {owner}\n')
    emit({'type': 'message_update', 'assistantMessageEvent': {
        'type': 'text_delta', 'contentIndex': 0, 'delta': f'SPI024 sentinel {owner}'}})
    if not gate(prefix + '-chunk'):
        return
    emit({'type': 'message_update', 'assistantMessageEvent': {
        'type': 'text_delta', 'contentIndex': 0, 'delta': f' partial {owner} output'}})
    if not gate(prefix + '-end'):
        return
    emit({'type': 'message_end', 'message': {'role': 'assistant',
        'content': [{'type': 'text', 'text': f'SPI024 sentinel {owner} partial {owner} output'}],
        'stopReason': 'stop'}})
    emit({'type': 'agent_end'})
    if gate(prefix + '-settle'):
        if (root / 'unsolicited-abort').exists():
            # Unrelated/stale command success must never confirm this turn.
            emit({'id': 'stale-abort', 'type': 'response', 'command': 'abort', 'success': True})
            emit({'type': 'agent_settled', 'aborted': True})
        else:
            emit({'type': 'agent_settled', 'aborted': False})
        active = False


for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    if kind == 'get_state':
        data = {**identity, 'model': model, 'thinkingLevel': 'off'}
    elif kind == 'get_available_thinking_levels':
        data = {'levels': ['off']}
    elif kind == 'get_available_models':
        data = {'models': [model]}
    elif kind == 'prompt':
        if worker:
            worker.join(timeout=2)
            assert not worker.is_alive(), 'previous turn still active'
        turn += 1
        active = True
        attempt = 0
        cancelled.clear()
        inbox.append({'message': request['message'], 'cwd': os.getcwd()})
        temporary = root / f'inbox-{owner}.tmp'
        temporary.write_text(json.dumps(inbox))
        temporary.replace(root / f'inbox-{owner}.json')
        # Acceptance is authoritative and precedes this turn's events.
        emit({'id': request['id'], 'type': 'response', 'command': kind,
              'success': True, 'data': {'disposition': 'started'}})
        worker = threading.Thread(target=run, args=(turn,), daemon=True)
        worker.start()
        continue
    elif kind == 'abort':
        # A queued retry can arrive after the previous attempt settled. The
        # validated Pi contract returns success but emits no new idle settle.
        if not active:
            emit({'id': request['id'], 'type': 'response', 'command': kind,
                  'success': True, 'data': {}})
            continue
        attempt += 1
        prefix = f'{owner}-t{turn}-abort-{attempt}'
        if (root / f'{owner}-fail-first').exists() and attempt == 1:
            emit({'id': request['id'], 'type': 'response', 'command': kind,
                  'success': False, 'error': 'SPI024 simulated abort rejection'})
            continue
        if (root / f'{owner}-die-on-abort').exists():
            sys.exit(6)
        # Silent first attempt permits a retry; the stdin loop stays available.
        if (root / f'{owner}-silent-first').exists() and attempt == 1:
            (root / (prefix + '-silent.ready')).touch()
            continue
        # Installed Pi 1.9 settles the agent before resolving abort. Retain
        # the opposite order too, to exercise both halves of confirmation.
        ack_first = (root / f'{owner}-ack-first').exists()
        if ack_first:
            emit({'id': request['id'], 'type': 'response', 'command': kind,
                  'success': True, 'data': {}})
        cancelled.set()
        worker.join(timeout=2)
        assert not worker.is_alive(), 'aborted turn still producing output'
        gate(prefix + '-settle', abortable=False)
        emit({'type': 'agent_settled', 'aborted': True})
        active = False
        if not ack_first:
            if (root / f'{owner}-hold-ack').exists():
                gate(prefix + '-ack', abortable=False)
            emit({'id': request['id'], 'type': 'response', 'command': kind,
                  'success': True, 'data': {}})
        # Never emit the common response tail twice for an abort.
        continue
    else:
        sys.exit(4)
    emit({'id': request['id'], 'type': 'response', 'command': kind,
          'success': True, 'data': data})
