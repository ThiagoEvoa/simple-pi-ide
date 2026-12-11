#!/usr/bin/python3
"""Loopback model only; actual Pi owns RPC, tools, cwd, and fixture effects."""
import http.server
import json
from pathlib import Path
import shlex
import sys

root = sys.argv[1]
inspection = Path(__file__).with_name('spi019_effect.py').read_text()


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        messages = request['messages']
        last_user = max(i for i, message in enumerate(messages) if message['role'] == 'user')
        tools = [m for m in messages[last_user + 1:] if m.get('role') == 'tool']
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Connection', 'close')
        self.end_headers()

        def chunk(delta, finish=None):
            record = {'id': 'spi019-local', 'object': 'chat.completion.chunk',
                      'created': 0, 'model': 'fixture-concurrency',
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())

        chunk({'role': 'assistant'})
        if not tools:
            label = messages[last_user]['content']
            if not isinstance(label, str):
                label = ''.join(part.get('text', '') for part in label)
            assert label.isalpha() and len(label) == 1, 'fixture accepts single-letter labels only'
            code = f'EVIDENCE_ROOT = {root!r}\nLABEL = {label!r}\n' + inspection
            command = '/usr/bin/python3 -c ' + shlex.quote(code)
            chunk({'tool_calls': [{'index': 0, 'id': f'check-{last_user}', 'type': 'function',
                                   'function': {'name': 'bash', 'arguments': json.dumps({
                                       'command': command, 'timeout': 240})}}]})
            chunk({}, 'tool_calls')
        else:
            content = tools[-1]['content']
            if not isinstance(content, str):
                content = '\n'.join(part.get('text', '') for part in content)
            chunk({'content': content.strip()})
            chunk({}, 'stop')
        self.wfile.write(b'data: [DONE]\n\n')
        self.wfile.flush()
        self.close_connection = True


server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
print(server.server_port, flush=True)
server.serve_forever()
