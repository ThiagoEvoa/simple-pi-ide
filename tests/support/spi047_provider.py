#!/usr/bin/python3
"""SPI-047 loopback model: actual Pi owns compaction, RPC and history."""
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
        with (root / 'provider-requests.jsonl').open('a') as log:
            log.write(json.dumps(request) + '\n')
        if (root / 'provider-error').exists():
            self.send_error(500, 'SPI047 forced model error')
            return
        response = (root / 'response.txt').read_text()
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Connection', 'close')
        self.end_headers()

        def chunk(delta, finish=None):
            record = {'id': 'spi035-local', 'object': 'chat.completion.chunk', 'created': 0,
                      'model': request['model'],
                      'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
            self.wfile.write(('data: ' + json.dumps(record) + '\n\n').encode())
            self.wfile.flush()

        chunk({'role': 'assistant'})
        chunk({'content': response})
        # Controller observes links before releasing completion; exercises the
        # SPI-020 production streaming path rather than just final history.
        (root / 'stream.ready').touch()
        deadline = time.monotonic() + 90
        while not (root / 'finish').exists():
            if time.monotonic() >= deadline:
                raise TimeoutError('native controller did not observe streamed text')
            time.sleep(0.01)
        chunk({}, 'stop')
        self.wfile.write(b'data: [DONE]\n\n')
        self.wfile.flush()
        self.close_connection = True


server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
server.daemon_threads = True
print(server.server_port, flush=True)
server.serve_forever()
