#!/usr/bin/python3
"""Loopback model: installed Pi executes two harmless bash tools, not this model."""
import http.server
import json
from pathlib import Path
import shlex
import sys

root = Path(sys.argv[1])


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        tools = [m for m in request['messages'] if m.get('role') == 'tool']
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Connection', 'close')
        self.end_headers()

        def chunk(delta, finish=None):
            record = {'id': 'spi021-local', 'object': 'chat.completion.chunk',
                      'created': 0, 'model': 'tool-fixture',
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())

        chunk({'role': 'assistant'})
        if len(tools) < 2:
            label = 'long' if not tools else 'fail'
            if not tools:
                chunk({'content': 'Before tools'})
            command = '/usr/bin/python3 ' + shlex.quote(str(root / 'effect.py')) + ' ' + label
            chunk({'tool_calls': [{'index': 0, 'id': label, 'type': 'function',
                                   'function': {'name': 'bash', 'arguments': json.dumps({
                                       'command': command, 'timeout': 60})}}]})
            chunk({}, 'tool_calls')
        else:
            chunk({'content': 'After tools'})
            chunk({}, 'stop')
        self.wfile.write(b'data: [DONE]\n\n')
        self.wfile.flush()
        self.close_connection = True


server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
print(server.server_port, flush=True)
server.serve_forever()
