#!/usr/bin/python3
"""Loopback-only model for installed Pi's actual RPC streaming adapter.

No tools or remote model. Holds each SSE chunk until the native controller
releases it, then ends normally or emits a deliberate malformed SSE error.
"""
import http.server
import json
from pathlib import Path
import sys
import time

root = Path(sys.argv[1])


def gate(name):
    (root / (name + '.ready')).touch()
    deadline = time.monotonic() + 30
    while not (root / name).exists():
        if time.monotonic() >= deadline:
            raise TimeoutError(name)
        time.sleep(0.01)


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        users = [m for m in request['messages'] if m.get('role') == 'user']
        turn = len(users)
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Connection', 'close')
        self.end_headers()

        def chunk(delta, finish=None):
            record = {'id': 'spi020-stream', 'object': 'chat.completion.chunk',
                      'created': 0, 'model': 'stream-fixture',
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())
            self.wfile.flush()

        chunk({'role': 'assistant'})
        chunks = ['First ', 'second ', 'third.'] if turn == 1 else ['Error ', 'partial.']
        for index, text in enumerate(chunks, 1):
            gate(f'{turn}-chunk-{index}')
            chunk({'content': text})
        gate(f'{turn}-end')
        if turn == 1:
            chunk({}, 'stop')
            self.wfile.write(b'data: [DONE]\n\n')
        else:
            # Pi's real SDK raises a stream parsing error after two text deltas.
            self.wfile.write(b'data: SPI020-secret-diagnostic\n\n')
        self.wfile.flush()
        self.close_connection = True


server = http.server.HTTPServer(('127.0.0.1', 0), Provider)
print(server.server_port, flush=True)
server.serve_forever()
