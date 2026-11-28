#!/usr/bin/env python3
"""Use real FilmCraft, EffectCraft and PhotoCraft in an isolated CutBot workspace."""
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
from uuid import uuid4

ROOT = Path(__file__).resolve().parent.parent
CUTBOT = ROOT / 'target/debug' / ('cutbot-harness.exe' if os.name == 'nt' else 'cutbot-harness')
TICKS = 254_016_000_000


def run(*args, env=None):
    return subprocess.run([str(arg) for arg in args], cwd=ROOT, env=env, check=True, capture_output=True, timeout=120).stdout


def request(origin, route, body=None, expect=200):
    options = {} if body is None else {'data': json.dumps(body).encode(), 'headers': {'Content-Type': 'application/json'}}
    try:
        response = urlopen(Request(origin + route, **options), timeout=90)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == expect, (route, response.status, data[:500])
        return json.loads(data) if response.headers.get_content_type() == 'application/json' else data


def verify(origin, frozen, doctor):
    photo = doctor['photocraft']['path']
    ffmpeg = doctor['ffmpeg']['path']
    project = request(origin, '/api/project/demo', {
        'name': 'Cover acceptance', 'brief': 'Synthetic media only', 'preset_id': 'minecraft-fast', 'title': 'DEMO',
    })
    library = request(origin, '/api/bootstrap')['library']
    assert len(library) == 2 and all(item['built_in'] for item in library)
    scope = f'/api/projects/{project["id"]}'
    native = Path(project['native']['filmcraft']['path']).parent
    session_files = {name: hashlib.sha256((native / name).read_bytes()).digest() for name in ['project.json', 'operations.jsonl', 'timeline.fcproj', 'title.ecproj', 'final.mp4']}
    request_body = {'expected_revision': project['revision'], 'title': '快速剪辑 · 封面', 'ticks': 5 * TICKS}
    assert request(origin, scope + '/covers') == []
    stale = request(origin, scope + '/covers', {**request_body, 'expected_revision': project['revision'] - 1}, expect=409)
    assert stale['code'] == 'revision_conflict'
    assert request(origin, scope + '/covers', {**request_body, 'ticks': 8 * TICKS}, expect=400)['code'] == 'cover_invalid'
    assert request(origin, scope + '/covers') == []

    cover = request(origin, scope + '/covers', request_body, expect=201)
    assert (cover['frame'], cover['ticks'], cover['source_export_revision'], cover['revision'], cover['actor']) == (150, 5 * TICKS, project['revision'], 1, 'human'), cover
    path = f'{scope}/covers/{cover["id"]}'
    initial = request(origin, path + '/file/image?revision=1')
    assert request(origin, f'/api/projects/{uuid4()}/covers/{cover["id"]}/file/image?revision=1', expect=404)['code'] == 'cover_missing'
    document = native / 'covers' / cover['id'] / 'cover.pcraft'
    assert request(origin, path + '/file/project') == document.read_bytes()
    assert not document.with_name('frame.png').exists()
    info = json.loads(run(photo, 'info', '--compact', document))
    assert (info['width'], info['height']) == (1280, 720)
    title, shade, frame = info['layers']
    assert [item['kind'] for item in [title, shade, frame]] == ['Type', 'Fill', 'Pixel']
    assert title['text']['text'] == request_body['title']

    # Compare the saved background with the decoded pixels of precisely frame 150.
    base = frozen / 'base.png'
    run(photo, 'run', document, '--no-gpu', '--cmd', 'layer.setProps', '--params', json.dumps({'layer': title['id'], 'visible': False}),
        '--cmd', 'layer.setProps', '--params', json.dumps({'layer': shade['id'], 'visible': False}), '--out', base)
    def pixels(file, *filters):
        return run(ffmpeg, '-v', 'error', '-i', file, *filters, '-frames:v', '1', '-pix_fmt', 'rgb24', '-c:v', 'rawvideo', '-threads', '1', '-f', 'rawvideo', 'pipe:1')
    expected = pixels(native / 'final.mp4', '-vf', 'trim=start_frame=150,scale=1280:720:force_original_aspect_ratio=increase:flags=lanczos,crop=1280:720,setsar=1')
    assert len(expected) == 1280 * 720 * 3 and pixels(base) == expected
    assert pixels(document.with_name('cover-r1.png')) != expected

    # Simulate a saved human edit through PhotoCraft, not a private-format rewrite.
    edit = document.with_name('edited.pcraft')
    run(photo, 'run', document, '--no-gpu', '--cmd', 'type.edit', '--params', json.dumps({'layer': title['id'], 'text': '人工校对后的封面'}), '--out', edit)
    os.replace(edit, document)
    edited = document.read_bytes()
    result = request(origin, path + '/export', {'expected_revision': 1})
    assert result['revision'] == 2
    assert request(origin, path + '/file/image?revision=1') == initial
    assert request(origin, path + '/file/image?revision=2') != initial
    assert document.read_bytes() == edited
    assert request(origin, path + '/export', {'expected_revision': 1}, expect=409)['current_revision'] == 2

    # A failed decode/inspection must not displace any verified PNG or the receipt.
    damaged = document.with_suffix('.invalid')
    document.rename(damaged)
    try:
        assert request(origin, path + '/export', {'expected_revision': 2}, expect=422)['code'] == 'cover_unverified'
        assert request(origin, scope + '/covers') == [result]
        assert request(origin, path + '/file/image?revision=3', expect=404)['code'] == 'cover_missing'
    finally:
        damaged.rename(document)
    assert all(hashlib.sha256((native / name).read_bytes()).digest() == before for name, before in session_files.items())
    return {'pass': True, 'photo_cli': doctor['photocraft']['version'], 'frame': cover['frame'], 'editable_layers': [title['name'], shade['name'], frame['name']], 'png_revision': result['revision']}


def main():
    cache = ROOT / '.cache'  # An absolute path under home, also visible to the installed Snap CLIs.
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='covers-', dir=cache) as directory:
        workspace = Path(directory)
        env = {**os.environ, 'CUTBOT_ROOT': str(ROOT), 'CUTBOT_DATA_DIR': str(workspace / 'data'),
               'CUTBOT_PROVIDERS_CONFIG': str(workspace / 'no-providers.toml')}
        doctor = json.loads(run(CUTBOT, 'doctor', env=env))
        assert not Path(env['CUTBOT_DATA_DIR']).exists(), 'doctor must not initialize media'
        for key in ['filmcraft', 'effectcraft', 'photocraft', 'ffmpeg', 'ffprobe']:
            assert doctor[key]['available'], doctor[key]
        with socket.socket() as socket_:
            socket_.bind(('127.0.0.1', 0))
            port = socket_.getsockname()[1]
        origin = f'http://127.0.0.1:{port}'
        with subprocess.Popen([str(CUTBOT), 'serve', '--port', str(port)], cwd=ROOT, env=env, stdout=subprocess.DEVNULL) as server:
            try:
                for _ in range(80):
                    try:
                        request(origin, '/api/health')
                        break
                    except URLError:
                        if server.poll() is not None:
                            raise RuntimeError('core exited at startup')
                        time.sleep(.1)
                else:
                    raise RuntimeError('core did not become ready')
                print(json.dumps(verify(origin, workspace, doctor), indent=2, ensure_ascii=False))
            finally:
                server.terminate()
                server.wait(timeout=10)


if __name__ == '__main__':
    main()
