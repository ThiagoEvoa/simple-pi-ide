#!/usr/bin/python3
"""Loopback model only: installed Pi executes real built-in write and edit."""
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
            raise TimeoutError('native controller did not release ' + name)
        time.sleep(0.01)


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        tools = [m for m in request['messages'] if m.get('role') == 'tool']
        # External observable provider context, no credentials/config capture.
        with (root / 'model-requests.jsonl').open('a') as log:
            log.write(json.dumps({'tool_results': tools}) + '\n')
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Connection', 'close')
        self.end_headers()

        def chunk(delta, finish=None):
            record = {'id': 'spi036-local', 'object': 'chat.completion.chunk', 'created': 0,
                      'model': request['model'],
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())
            self.wfile.flush()

        chunk({'role': 'assistant'})
        paths_file = root / 'tool-paths.json'
        paths = json.loads(paths_file.read_text()) if paths_file.exists() else {}
        if len(tools) < 2:
            name, args = ('write', {'path': paths.get('created [one].txt', 'created [one].txt'), 'content': 'SPI036 PI CREATED contents\nSecond line'}) if not tools else (
                'edit', {'path': paths.get('edited.txt', 'edited.txt'), 'edits': [{'oldText': 'SPI036 before', 'newText': 'SPI036 PI EDITED contents'}]})
            chunk({'tool_calls': [{'index': 0, 'id': name + '-fixture', 'type': 'function',
                                   'function': {'name': name, 'arguments': json.dumps(args)}}]})
            if not tools:
                # A model tool-call candidate is not yet a successful write.
                gate('allow-tools')
            chunk({}, 'tool_calls')
        else:
            chunk({'content': 'Fixture operations complete.'})
            gate('finish')
            chunk({}, 'stop')
        self.wfile.write(b'data: [DONE]\n\n')
        self.wfile.flush()
        self.close_connection = True


server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
server.daemon_threads = True
print(server.server_port, flush=True)
server.serve_forever()
