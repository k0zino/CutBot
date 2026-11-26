#!/usr/bin/env python3
"""End-to-end provider API acceptance using only a local mock model server."""
from __future__ import annotations

import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parent.parent
SECRET = 'cutbot-mock-secret-never-print'
CAPTURED = []


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers.get('content-length', '0'))
        body = json.loads(self.rfile.read(length))
        CAPTURED.append({'path': self.path, 'authorization': self.headers.get('authorization'), 'body': body})
        response = json.dumps({
            'choices': [{
                'message': {
                    'content': 'Mock plan ready',
                    'tool_calls': [{'id': 'call-1', 'function': {'name': 'apply_edit_ops', 'arguments': '{"ops":[]}'}}],
                },
                'finish_reason': 'tool_calls',
            }],
            'usage': {'prompt_tokens': 10, 'completion_tokens': 5},
        }).encode()
        self.send_response(200)
        self.send_header('content-type', 'application/json')
        self.send_header('content-length', str(len(response)))
        self.send_header('x-request-id', 'local-mock-request')
        self.end_headers()
        self.wfile.write(response)

    def log_message(self, *_):
        pass


def get(url):
    with urlopen(url, timeout=2) as response:
        return json.load(response)


def post(url, payload):
    request = Request(url, data=json.dumps(payload).encode(), headers={'content-type': 'application/json'}, method='POST')
    with urlopen(request, timeout=15) as response:
        return json.load(response)


def free_port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def main():
    mock = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    work = ROOT / '.cache' / 'provider-api-acceptance'
    work.mkdir(parents=True, exist_ok=True)
    secret = work / 'credential'
    secret.write_text(SECRET + '\n')
    os.chmod(secret, 0o600)
    config = work / 'providers.toml'
    config.write_text(f'''[[providers]]
id = "mock"
protocol = "openai-compatible"
enabled = true
base_url = "http://127.0.0.1:{mock.server_address[1]}"
api_key = {{ file = "{secret}" }}
max_concurrency = 1

[routing.planner]
providers = ["mock"]
allow_fallback = false
''')
    port = free_port()
    env = os.environ.copy()
    env['CUTBOT_PROVIDERS_CONFIG'] = str(config)
    env['CUTBOT_DATA_DIR'] = str(work / 'data')
    log = (work / 'service.log').open('w')
    service = subprocess.Popen(
        ['cargo', 'run', '--quiet', '--', 'serve', '--port', str(port)],
        cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT,
    )
    base = f'http://127.0.0.1:{port}'
    try:
        for _ in range(120):
            if service.poll() is not None:
                raise RuntimeError(f'CutBot exited early; see {work / "service.log"}')
            try:
                get(base + '/api/health')
                break
            except Exception:
                time.sleep(0.25)
        else:
            raise RuntimeError('CutBot did not become ready')

        statuses = get(base + '/api/providers')
        assert len(statuses) == 1
        assert statuses[0]['configured'] and statuses[0]['credential_present']
        assert statuses[0]['protocol'] == 'openai-compatible'
        assert SECRET not in json.dumps(statuses)

        response = post(base + '/api/model/generate', {
            'provider': 'mock',
            'model': 'mock-editor',
            'messages': [{'role': 'user', 'content': [{'type': 'text', 'text': 'make a plan'}]}],
            'tools': [{
                'name': 'apply_edit_ops',
                'description': 'Apply edit operations',
                'parameters': {'type': 'object', 'properties': {'ops': {'type': 'array'}}, 'required': ['ops']},
            }],
            'max_output_tokens': 1024,
            'budget': {'max_provider_calls': 1, 'max_output_tokens': 128},
        })
        assert response['text'] == 'Mock plan ready'
        assert response['tool_calls'][0]['arguments'] == {'ops': []}
        assert response['usage'] == {'input_tokens': 10, 'output_tokens': 5}
        assert response['request_id'] == 'local-mock-request'
        assert SECRET not in json.dumps(response)
        assert len(CAPTURED) == 1
        assert CAPTURED[0]['authorization'] == 'Bearer ' + SECRET
        assert CAPTURED[0]['path'] == '/chat/completions'
        assert CAPTURED[0]['body']['max_tokens'] == 128
        assert CAPTURED[0]['body']['tools'][0]['function']['name'] == 'apply_edit_ops'

        response = post(base + '/api/model/generate', {
            'task': 'planner',
            'model': 'mock-editor',
            'messages': [{'role': 'user', 'content': [{'type': 'text', 'text': 'route test'}]}],
            'budget': {'max_provider_calls': 1, 'max_output_tokens': 128},
        })
        assert response['text'] == 'Mock plan ready'
        assert len(CAPTURED) == 2

        try:
            post(base + '/api/model/generate', {
                'provider': 'mock', 'model': 'mock-editor',
                'messages': [{'role': 'user', 'content': [{'type': 'text', 'text': 'must not send'}]}],
                'budget': {'max_provider_calls': 0},
            })
            raise AssertionError('zero-call budget unexpectedly succeeded')
        except HTTPError as error:
            assert error.code >= 400
        assert len(CAPTURED) == 2

        print(json.dumps({
            'pass': True,
            'configured_status': True,
            'direct_provider_call': True,
            'task_route_call': True,
            'tool_call_normalized': True,
            'usage_normalized': True,
            'budget_blocked_before_http': True,
            'secrets_in_api': False,
            'external_model_calls': 0,
        }, indent=2))
    finally:
        service.terminate()
        try:
            service.wait(timeout=10)
        except subprocess.TimeoutExpired:
            service.kill()
        log.close()
        mock.shutdown()
        mock.server_close()


if __name__ == '__main__':
    try:
        main()
    except (AssertionError, RuntimeError, HTTPError, TimeoutError) as error:
        print(f'VERIFICATION FAILED: {error}', file=sys.stderr)
        sys.exit(1)
