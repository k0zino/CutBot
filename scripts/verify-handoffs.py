#!/usr/bin/env python3
"""Exercise editor handoff downloads with real local engines and synthetic media."""
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / 'target/debug' / ('cutbot-harness.exe' if os.name == 'nt' else 'cutbot-harness')


def request(origin, path, body=None, expect=200):
    options = {} if body is None else {
        'data': json.dumps(body).encode('utf-8'), 'headers': {'Content-Type': 'application/json'},
    }
    try:
        response = urlopen(Request(origin + path, **options), timeout=90)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == expect, (path, response.status, data[:1000])
        return data, response.headers


def digest(path):
    return hashlib.sha256(path.read_bytes()).digest()


def verify(origin):
    body, _ = request(origin, '/api/project/demo', {
        'name': '剪辑交接验收', 'brief': 'Synthetic media only', 'title': 'HANDOFF', 'preset_id': 'cinematic',
    })
    project = json.loads(body)
    revision = project['revision']
    scope = f'/api/projects/{project["id"]}'
    native = Path(project['native']['filmcraft']['path']).parent
    tracked_files = ('project.json', 'operations.jsonl', 'timeline.fcproj', 'title.ecproj', 'title-alpha.mov', 'final.mp4')
    before = {name: digest(native / name) for name in tracked_files}
    xml_route = scope + '/handoff/premiere_xml'
    request(origin, f'{xml_route}?expected_revision={revision}', expect=404)
    error, _ = request(origin, xml_route, {'expected_revision': revision - 1}, expect=409)
    assert json.loads(error)['code'] == 'revision_conflict'
    request(origin, scope + '/handoff/unknown', {'expected_revision': revision}, expect=400)

    downloads = {}
    for format_, extension in (
        ('premiere_xml', '.xml'), ('after_effects_aep', '.aep'),
        ('after_effects_alpha', '.mov'), ('capcut_mp4', '.mp4'),
    ):
        route = f'{scope}/handoff/{format_}'
        receipt, _ = request(origin, route, {'expected_revision': revision})
        receipt = json.loads(receipt)
        assert receipt['filename'].endswith(extension)
        assert isinstance(receipt['warnings'], list)
        data, headers = request(origin, f'{route}?expected_revision={revision}')
        assert headers['Content-Disposition'] == f'attachment; filename="{receipt["filename"]}"'
        assert headers['Cache-Control'] == 'no-store'
        downloads[format_] = data

    timeline = ElementTree.fromstring(downloads['premiere_xml'])
    assert timeline.tag == 'xmeml'
    assert timeline.findtext('sequence/rate/timebase') == '24'
    assert timeline.findtext('sequence/duration') == '144'
    assert len(list(timeline.iter('pathurl'))) == 4
    assert downloads['after_effects_aep'].startswith(b'RIFX')
    assert hashlib.sha256(downloads['after_effects_alpha']).digest() == before['title-alpha.mov']
    assert hashlib.sha256(downloads['capcut_mp4']).digest() == before['final.mp4']
    assert {name: digest(native / name) for name in tracked_files} == before

    request(origin, scope + '/marker', {
        'expected_revision': revision, 'name': 'Check stale download', 'ticks': 0,
    })
    error, _ = request(origin, f'{xml_route}?expected_revision={revision}', expect=409)
    assert json.loads(error)['code'] == 'revision_conflict'
    print(json.dumps({'pass': True, 'formats': list(downloads)}, indent=2))


def main():
    cache = ROOT / '.cache'
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='handoffs-', dir=cache) as directory:
        workspace = Path(directory)
        env = {
            **os.environ, 'CUTBOT_ROOT': str(ROOT), 'CUTBOT_DATA_DIR': str(workspace / 'data'),
            'CUTBOT_PROVIDERS_CONFIG': str(workspace / 'no-providers.toml'),
        }
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        origin = f'http://127.0.0.1:{port}'
        with subprocess.Popen([BINARY, 'serve', '--port', str(port)], cwd=ROOT, env=env, stdout=subprocess.DEVNULL) as core:
            try:
                for _ in range(80):
                    try:
                        request(origin, '/api/health')
                        break
                    except URLError:
                        if core.poll() is not None:
                            raise RuntimeError('core exited at startup')
                        time.sleep(.1)
                else:
                    raise RuntimeError('core did not become ready')
                verify(origin)
            finally:
                core.terminate()
                core.wait(timeout=10)


if __name__ == '__main__':
    main()
