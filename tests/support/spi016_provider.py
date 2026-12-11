#!/usr/bin/python3
"""Controlled model endpoint; actual Pi owns RPC, cwd and bash tool execution.

Never reads/writes the fixture itself. Every reported byte is returned by Pi's
actual tool. Static inspection code is supplied by the test. No remote model,
personal auth, or trust approvals are involved.
"""
import http.server
import json
import shlex
import sys

inspection = sys.argv[1]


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
            record = {'id': 'spi016-local', 'object': 'chat.completion.chunk',
                      'created': 0, 'model': 'fixture-filesystem',
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())

        chunk({'role': 'assistant'})
        if not tools:
            prompt = messages[last_user]['content']
            if not isinstance(prompt, str):
                prompt = '\n'.join(part.get('text', '') for part in prompt)
            code = 'mutate = ' + repr(prompt.strip() == 'mutate A') + '\n' + inspection
            command = '/usr/bin/python3 -c ' + shlex.quote(code)
            chunk({'tool_calls': [{'index': 0, 'id': f'fixture-check-{last_user}',
                                   'type': 'function', 'function': {'name': 'bash',
                                   'arguments': json.dumps({'command': command, 'timeout': 10})}}]})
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


server = http.server.HTTPServer(('127.0.0.1', 0), Provider)
print(server.server_port, flush=True)
server.serve_forever()
