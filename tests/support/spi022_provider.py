#!/usr/bin/python3
"""Concurrent loopback-only SSE model for the actual installed Pi adapter."""
import http.server
import json
from pathlib import Path
import sys
import time

root = Path(sys.argv[1])


def gate(name):
    (root / (name + '.ready')).touch()
    deadline = time.monotonic() + 90
    while not (root / name).exists():
        if time.monotonic() >= deadline:
            raise TimeoutError(name)
        time.sleep(0.01)


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        prompt = [m for m in request['messages'] if m.get('role') == 'user'][-1]['content']
        owner = 'A' if 'SPI022 run A' in str(prompt) else 'B'
        assert f'SPI022 run {owner}' in str(prompt)
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Connection', 'close')
        self.end_headers()

        def chunk(delta, finish=None):
            record = {'id': f'spi022-{owner}', 'object': 'chat.completion.chunk',
                      'created': 0, 'model': 'concurrent-streams',
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())
            self.wfile.flush()

        chunk({'role': 'assistant'})
        for index, text in enumerate([f'{owner}-first ', f'{owner}-second ', f'{owner}-last.'], 1):
            gate(f'{owner}-chunk-{index}')
            chunk({'content': text})
        gate(f'{owner}-end')
        if owner == 'B' and (root / 'fail-B').exists():
            self.wfile.write(b'data: SPI022 deliberately invalid SSE\n\n')
        else:
            chunk({}, 'stop')
            self.wfile.write(b'data: [DONE]\n\n')
        self.wfile.flush()
        self.close_connection = True


server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
server.daemon_threads = True
print(server.server_port, flush=True)
server.serve_forever()
