#!/usr/bin/python3
"""Scripted Pi wire boundary: two tools, full output, error, progress barriers."""
import json
import os
from pathlib import Path
import sys
import uuid
session_id = str(uuid.uuid4())
identity = {'sessionId': session_id, 'sessionFile': os.path.join(os.environ['PI_CODING_AGENT_DIR'], 'sessions', session_id + '.jsonl')}
import time

root = Path(os.environ['SPI021_CONTROL_DIR'])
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
selected = {'provider': 'fixture', 'id': 'tools'}
ARGS = {'command': 'printf harmless-output', 'fixture': 'argument-' * 80 + 'ARGS-END'}
OUTPUT = '\n'.join(f'SPI021 line {i:03d} ' + 'safe-output-' * 8 for i in range(120)) + '\nOUTPUT-END'
ERROR = 'SPI021 deliberate harmless failure\nCommand exited with code 7'


def emit(record):
    with (root / 'trace.jsonl').open('a') as trace:
        trace.write(json.dumps(record) + '\n')
    print(json.dumps(record), flush=True)


def gate(name):
    (root / (name + '.ready')).touch()
    deadline = time.monotonic() + 30
    while not (root / name).exists():
        if time.monotonic() >= deadline:
            sys.exit(5)
        time.sleep(0.01)


def content(text):
    return {'content': [{'type': 'text', 'text': text}],
            'details': {'summary': 'SPI021-INTERNAL-NOT-USER-FACING'}}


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
        # Unaccepted and model-streamed tool arguments are never execution entries.
        emit({'type': 'tool_execution_start', 'toolCallId': 'stale', 'toolName': 'STALE-SPI021', 'args': {}})
        data = {'disposition': 'started'}
    else:
        sys.exit(4)
    emit({'id': request['id'], 'type': 'response', 'command': kind, 'success': True, 'data': data})
    if kind != 'prompt':
        continue
    emit({'type': 'message_start', 'message': {'role': 'assistant', 'content': []}})
    emit({'type': 'message_update', 'assistantMessageEvent': {'type': 'toolcall_delta', 'contentIndex': 0,
                                                            'delta': 'SPI021-INCOMPLETE-ARGS'}})
    emit({'type': 'message_end', 'message': {'role': 'assistant', 'content': [{'type': 'text', 'text': 'Before tools'}], 'stopReason': 'toolUse'}})
    emit({'type': 'tool_execution_start', 'toolCallId': 'long', 'toolName': 'bash', 'args': ARGS})
    gate('progress')
    emit({'type': 'tool_execution_update', 'toolCallId': 'long', 'toolName': 'bash', 'args': ARGS,
          'partialResult': content('SPI021 exposed progress: first batch')})
    gate('finish')
    if (root / 'failure-mode').exists():
        mode = (root / 'failure-mode').read_text()
        if mode == 'exit':
            sys.exit(3)
        if mode == 'malformed':
            emit({'type': 'tool_execution_end', 'toolCallId': 'long', 'toolName': 'bash', 'isError': 'false', 'result': content('UNVALIDATED-SPI021')})
        if mode == 'mismatched':
            emit({'type': 'tool_execution_update', 'toolCallId': 'long', 'toolName': 'wrong-name', 'args': ARGS,
                  'partialResult': content('UNVALIDATED-SPI021')})
        if mode == 'settled':
            emit({'type': 'agent_settled', 'aborted': False})
        if mode == 'limit':
            for i in range(9):
                emit({'type': 'tool_execution_update', 'toolCallId': 'long', 'toolName': 'bash', 'args': ARGS,
                      'partialResult': content(str(i) + 'x' * (1024 * 1024))})
        continue
    emit({'type': 'tool_execution_update', 'toolCallId': 'long', 'toolName': 'bash', 'args': ARGS,
          'partialResult': content('SPI021 exposed progress: last batch')})
    emit({'type': 'tool_execution_end', 'toolCallId': 'long', 'toolName': 'bash', 'result': content(OUTPUT), 'isError': False, 'durationMs': 42})
    emit({'type': 'tool_execution_start', 'toolCallId': 'fail', 'toolName': 'bash', 'args': {'command': 'exit 7'}})
    emit({'type': 'tool_execution_end', 'toolCallId': 'fail', 'toolName': 'bash', 'result': content(ERROR), 'isError': True, 'durationMs': 1})
    emit({'type': 'message_end', 'message': {'role': 'toolResult', 'toolCallId': 'long', 'content': [{'type': 'text', 'text': OUTPUT}], 'isError': False}})
    emit({'type': 'message_end', 'message': {'role': 'assistant', 'content': [{'type': 'text', 'text': 'After tools'}], 'stopReason': 'stop'}})
    gate('settle')
    emit({'type': 'agent_settled', 'aborted': False})
