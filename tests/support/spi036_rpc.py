#!/usr/bin/python3
"""Scripted Pi boundary for success-only file links; effects are disposable."""
import json
import os
from pathlib import Path
import sys
import uuid

root = Path(os.environ['PI_CODING_AGENT_DIR']).parent
identity = {'sessionId': str(uuid.uuid4()), 'sessionFile': str(Path(os.environ['PI_CODING_AGENT_DIR']) / 'sessions/test.jsonl')}
model = {'provider': 'fixture', 'id': 'configured'}


def emit(value):
    print(json.dumps(value), flush=True)


def start(id, name, args):
    emit({'type': 'tool_execution_start', 'toolCallId': id, 'toolName': name, 'args': args})


def end(id, name, error=False, text='Operation completed', **extra):
    emit({'type': 'tool_execution_end', 'toolCallId': id, 'toolName': name,
          'isError': error, 'result': {'content': [{'type': 'text', 'text': text}], **extra}})


for line in sys.stdin:
    request = json.loads(line)
    kind = request['type']
    data = {'get_state': {**identity, 'model': model, 'thinkingLevel': 'off'},
            'get_available_models': {'models': [model]},
            'get_available_thinking_levels': {'levels': ['off']},
            'prompt': {'disposition': 'started'}}[kind]
    emit({'type': 'response', 'id': request['id'], 'command': kind, 'success': True, 'data': data})
    if kind != 'prompt':
        continue
    start('create', 'write', {'path': 'created [one].txt', 'content': 'SPI036 created'})
    Path('created [one].txt').write_text('SPI036 created')
    end('create', 'write', text='Successfully wrote to created [one].txt')
    start('edit', 'edit', {'path': 'edited.txt', 'edits': [{'oldText': 'before', 'newText': 'after'}]})
    Path('edited.txt').write_text('SPI036 edited after')
    end('edit', 'edit', text='Successfully replaced 1 block(s) in edited.txt.')
    start('absolute', 'write', {'path': str(root / 'outside file.txt'), 'content': 'external'})
    (root / 'outside file.txt').write_text('SPI036 absolute')
    end('absolute', 'write')
    start('removed', 'edit', {'path': 'removed-before-render.txt'})
    Path('removed-before-render.txt').write_text('removed immediately after edit')
    Path('removed-before-render.txt').unlink()
    end('removed', 'edit')
    # Existing paths alone do not prove these tools changed anything.
    for id, name, args, error in [
        ('failed', 'write', {'path': 'failed.txt'}, True),
        ('read', 'read', {'path': 'read.txt'}, False),
        ('shell', 'bash', {'command': 'echo wrote prose.txt'}, False),
        ('custom', 'extension_tool', {'path': 'custom.txt'}, False),
        ('missing', 'write', {'content': 'no path'}, False),
        ('wrong-type', 'edit', {'path': ['prose.txt']}, False),
        ('blank', 'write', {'path': ''}, False),
        ('url', 'write', {'path': 'https://example.invalid/prose.txt'}, False),
        ('control', 'edit', {'path': 'bad\npath'}, False),
        ('tilde', 'write', {'path': '~/prose.txt'}, False),
        ('at-prefix', 'write', {'path': '@prose.txt'}, False),
        ('unicode-space', 'write', {'path': 'space\u00a0name.txt'}, False),
        ('oversize', 'write', {'path': 'x' * 4097}, False),
    ]:
        start(id, name, args)
        end(id, name, error, text='Created prose.txt', details={'createdFiles': ['custom.txt']})
    start('incomplete', 'edit', {'path': 'incomplete.txt'})
    emit({'type': 'agent_settled', 'aborted': False})
