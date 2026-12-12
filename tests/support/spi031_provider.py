#!/usr/bin/python3
"""Loopback model only: actual Pi owns sessions, RPC, bash, cwd and history."""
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
        messages = request['messages']
        last_user = max(i for i, message in enumerate(messages) if message['role'] == 'user')
        prompt = messages[last_user]['content']
        if not isinstance(prompt, str):
            prompt = '\n'.join(part.get('text', '') for part in prompt)
        turn = prompt.strip().split()[-1]
        assert turn in ['CLIseed', 'IDEseed', 'IDEresume', 'CLIresume', 'CLIopen']
        tools = [m for m in messages[last_user + 1:] if m.get('role') == 'tool']
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Connection', 'close')
        self.end_headers()

        def chunk(delta, finish=None):
            record = {'id': 'spi031-local', 'object': 'chat.completion.chunk', 'created': 0,
                      'model': request['model'],
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())
            self.wfile.flush()

        chunk({'role': 'assistant'})
        if not tools:
            # This code executes through Pi's real bash tool, not this server.
            code = "import os,json; from pathlib import Path; print(json.dumps({'cwd':os.getcwd(),'marker':Path('marker.txt').read_text()}))"
            import shlex
            chunk({'tool_calls': [{'index': 0, 'id': f'check-{last_user}', 'type': 'function',
                                   'function': {'name': 'bash', 'arguments': json.dumps({
                                       'command': '/usr/bin/python3 -c ' + shlex.quote(code), 'timeout': 10})}}]})
            chunk({}, 'tool_calls')
        else:
            content = tools[-1]['content']
            if not isinstance(content, str):
                content = '\n'.join(part.get('text', '') for part in content)
            result = json.loads(content.strip())
            (root / f'{turn}-result.json').write_text(json.dumps({
                **result, 'model': request['model'], 'thinking': request.get('reasoning_effort', 'off'),
                'messages': messages}))
            chunk({'content': f'SPI031 {turn} result: ' + json.dumps(result)})
            deadline = time.monotonic() + 90
            while (root / f'{turn}-hold').exists():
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
