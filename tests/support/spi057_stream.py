#!/usr/bin/python3
"""Disposable RPC streaming boundary; no provider/configuration/history access."""
import json
import sys


def emit(value):
    print(json.dumps(value), flush=True)


for line in sys.stdin:
    request = json.loads(line)
    assert request['type'] == 'prompt'
    emit(dict(id=request['id'], type='response', command='prompt',
              success=True, data=dict(disposition='started')))
    emit(dict(type='message_start', message=dict(role='assistant', content=[])))
    for chunk in ['unrelated ', 'chat ', 'streams']:
        emit(dict(type='message_update', assistantMessageEvent=dict(
            type='text_delta', contentIndex=0, delta=chunk)))
    emit(dict(type='message_end', message=dict(role='assistant', stopReason='stop',
              content=[dict(type='text', text='unrelated chat streams')])))
    emit(dict(type='agent_end'))
    emit(dict(type='agent_settled', aborted=False))
