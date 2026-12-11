#!/usr/bin/python3
"""Disposable loopback provider for actual Pi's built-in read tool.

This is not a Pi adapter fake: Pi owns startup, trust, RPC, tool dispatch,
filesystem reads and tool-result serialization. Only the model endpoint is
controlled. The provider never opens the fixture or knows its contents; its
final response is derived exclusively from the tool result Pi sends it.
"""
import http.server
import json
from pathlib import Path
import sys
import time

filename = sys.argv[1]


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass  # No prompts, headers, or credentials in server diagnostics.

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        tools = [m for m in request['messages'] if m.get('role') == 'tool']
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Connection', 'close')
        self.end_headers()

        def chunk(delta, finish=None):
            record = {'id': 'spi015-local', 'object': 'chat.completion.chunk',
                      'created': 0, 'model': 'fixture-reader',
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())

        chunk({'role': 'assistant'})
        if not tools:
            # Relative basename intentionally tests Pi's effective cwd.
            chunk({'tool_calls': [{'index': 0, 'id': 'fixture-read', 'type': 'function',
                                   'function': {'name': 'read', 'arguments': json.dumps({'path': filename})}}]})
            chunk({}, 'tool_calls')
        else:
            content = tools[-1]['content']
            if not isinstance(content, str):
                content = '\n'.join(part.get('text', '') for part in content)
            if len(sys.argv) > 2:
                gate = Path(sys.argv[2])
                gate.with_suffix('.ready').touch()
                deadline = time.monotonic() + (float(sys.argv[3]) if len(sys.argv) > 3 else 30)
                while not gate.exists() and time.monotonic() < deadline:
                    time.sleep(0.01)
            chunk({'content': 'Actual Pi read result: ' + content})
            chunk({}, 'stop')
        self.wfile.write(b'data: [DONE]\n\n')
        self.wfile.flush()
        self.close_connection = True


server = http.server.HTTPServer(('127.0.0.1', 0), Provider)
print(server.server_port, flush=True)
server.serve_forever()
