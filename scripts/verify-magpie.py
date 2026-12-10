#!/usr/bin/env python3
"""Check Magpie auto-discovery without sending a model request.

The Magpie gateway is optional: when it is not running this check reports
`skipped` and succeeds. Only /api/hello and /v1/models are read, so the check
does not spend subscription credits.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
from urllib.error import URLError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parent.parent
MAGPIE = 'http://127.0.0.1:3425'


def read_json(url: str, headers: dict[str, str] | None = None):
    request = Request(url, headers=headers or {})
    with urlopen(request, timeout=3) as response:
        return json.load(response)


def magpie_models():
    try:
        hello = read_json(MAGPIE + '/api/hello')
    except (URLError, OSError, TimeoutError):
        return None, []
    if hello.get('name') != 'magpie':
        return None, []
    listing = read_json(MAGPIE + '/v1/models?kind=chat', {'authorization': 'Bearer magpie-cutbot'})
    return hello, listing.get('data', [])


def free_port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def main():
    hello, models = magpie_models()
    if hello is None:
        print(json.dumps({'pass': True, 'skipped': 'Magpie is not running on 127.0.0.1:3425'}, indent=2))
        return

    with tempfile.TemporaryDirectory(prefix='cutbot-magpie-') as directory:
        work = Path(directory)
        config = work / 'providers.toml'
        config.write_text(
            '[[providers]]\n'
            'id = "placeholder"\n'
            'protocol = "openai-compatible"\n'
            'enabled = true\n'
            f'base_url = "http://127.0.0.1:{free_port()}/v1"\n'
        )
        env = os.environ.copy()
        env['CUTBOT_PROVIDERS_CONFIG'] = str(config)
        env['CUTBOT_DATA_DIR'] = str(work / 'data')
        env.pop('CUTBOT_MAGPIE_DISABLE', None)
        output = subprocess.run(
            ['cargo', 'run', '--quiet', '--', 'providers'],
            cwd=ROOT, env=env, check=True, capture_output=True, text=True, timeout=180,
        )
        statuses = json.loads(output.stdout)

    magpie = [status for status in statuses if status['id'].startswith('magpie-')]
    assert magpie, 'Magpie is running but discovery returned no providers'
    assert all(status['configured'] for status in magpie), 'a discovered provider is not configured'
    assert any(status.get('display_name') for status in magpie), 'discovered providers have no display name'
    qoder = [status for status in magpie if (status.get('default_model') or '').startswith('qoder-cn/')]
    if any(model.get('id', '').startswith('qoder-cn/') for model in models):
        assert qoder, 'Magpie lists Qoder CN models but CutBot did not discover them'
    assert all('api_key' not in json.dumps(status) for status in magpie), 'discovery exposed a credential'

    print(json.dumps({
        'pass': True,
        'skipped': False,
        'magpie_version': hello.get('version'),
        'magpie_chat_models': len(models),
        'discovered_providers': len(magpie),
        'qoder_cn_models': len(qoder),
        'model_requests': 0,
    }, indent=2))


if __name__ == '__main__':
    try:
        main()
    except (AssertionError, OSError, URLError, subprocess.SubprocessError, json.JSONDecodeError) as error:
        print(f'VERIFICATION FAILED: {error}', file=sys.stderr)
        sys.exit(1)
