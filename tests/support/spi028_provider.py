#!/usr/bin/python3
"""Loopback SSE provider for actual Pi; model/prompt delivery inbox + gates."""
import http.server
import json
from pathlib import Path
import sys
import time

root = Path(sys.argv[1])


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        prompt = [m for m in request['messages'] if m.get('role') == 'user'][-1]['content']
        turn = next(t for t in ['A1', 'A2', 'A3', 'B1'] if f'SPI028 {t}' in str(prompt))
        model = request['model']
        (root / (turn + '-request.json')).write_text(json.dumps({'model': model, 'thinking': request.get('reasoning_effort', 'off'), 'prompt': prompt, 'messages': request['messages']}))
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Connection', 'close')
        self.end_headers()

        def chunk(delta, finish=None):
            record = {'id': f'spi028-{turn}', 'object': 'chat.completion.chunk',
                      'created': 0, 'model': model,
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())
            self.wfile.flush()

        chunk({'role': 'assistant'})
        chunk({'content': f'{turn} response from {model}'})
        deadline = time.monotonic() + 90
        while not (root / (turn + '-release')).exists():
            if time.monotonic() >= deadline:
                raise TimeoutError(turn)
            time.sleep(0.01)
        chunk({}, 'stop')
        self.wfile.write(b'data: [DONE]\n\n')
        self.wfile.flush()
        self.close_connection = True


server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
server.daemon_threads = True
print(server.server_port, flush=True)
server.serve_forever()
