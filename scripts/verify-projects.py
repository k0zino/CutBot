#!/usr/bin/env python3
"""Verify project-scoped writes and bounded exports with real local engines."""
import hashlib
import io
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import Request, urlopen
import wave

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / 'target/debug/cutbot-harness'
TICKS = 254_016_000_000


def request(base, path, *, method='GET', body=None, headers=None, expect=200):
    headers = dict(headers or {})
    if isinstance(body, dict):
        body = json.dumps(body).encode()
        headers['Content-Type'] = 'application/json'
    try:
        response = urlopen(Request(base + path, data=body, method=method, headers=headers), timeout=90)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == expect, (path, response.status, data[:2000])
        return json.loads(data) if response.headers.get_content_type() == 'application/json' else data


def upload(base, wav, kind):
    query = urlencode({'kind': kind, 'name': f'{kind} regression fixture', 'extension': 'wav'})
    return request(base, '/api/library/upload?' + query, method='POST', body=wav)


def native_sequence(project):
    cli = os.environ.get('FILMCRAFT_CLI') or ('filmcraft-cli' if shutil.which('filmcraft-cli') else 'filmcraft.cli')
    return json.loads(subprocess.check_output([cli, '--project', project['native']['filmcraft']['path'], 'inspect', 'sequence']))


def mcp_call(env, name, arguments):
    messages = [
        {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2025-11-25'}},
        {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
        {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call', 'params': {'name': name, 'arguments': arguments}},
    ]
    result = subprocess.run([str(BINARY), 'mcp'], env=env, check=True, capture_output=True, text=True, timeout=90,
                            input=''.join(json.dumps(message) + '\n' for message in messages))
    return next(reply['result'] for reply in map(json.loads, result.stdout.splitlines()) if reply['id'] == 2)


def verify(base, env):
    health = request(base, '/api/health')['cutecube']
    assert health['configured'] and not health['available'] and health['status'] == 'unchecked'
    assert request(base, '/api/cutecube/health')['status'] == 'unreachable'

    with io.BytesIO() as fixture:
        with wave.open(fixture, 'wb') as wav:
            wav.setparams((1, 2, 48000, 0, 'NONE', 'not compressed'))
            wav.writeframes(bytes(9 * 48000 * 2))
        audio = fixture.getvalue()
    music = upload(base, audio, 'music')
    sfx = upload(base, audio, 'sfx')
    fields = {'title': 'Regression', 'brief': 'Isolated acceptance', 'preset_id': 'minecraft-fast'}
    a = request(base, '/api/project/demo', method='POST', body={**fields, 'name': 'Project A', 'music_id': music['id'], 'sfx_id': sfx['id']})
    assert a['status'] == 'ready' and a['duration_ticks'] == 6 * TICKS
    a_path = f'/api/projects/{a["id"]}'
    a_dir = Path(a['native']['filmcraft']['path']).parent
    sequence = native_sequence(a)
    assert sequence['durationFrames'] == 180
    film_view = request(base, a_path + '/inspect/filmcraft')
    assert film_view['revision'] == a['revision'] and film_view['sequence'] == sequence
    effect_view = request(base, a_path + '/inspect/effectcraft')
    assert effect_view['editable_title'] == fields['title']
    assert {layer['name'] for layer in effect_view['info']['activeComp']['layers']} >= {'Title', 'Subtitle'}
    for track, start in zip(sequence['audio'][1:3], [0, TICKS // 2], strict=True):
        clip = track['items'][0]
        assert (clip['start'], clip['end']) == (start, 6 * TICKS), clip
    ffprobe = os.environ.get('FFPROBE', 'ffprobe')
    streams = json.loads(subprocess.check_output([
        ffprobe, '-v', 'error', '-show_entries', 'stream=codec_type,nb_frames', '-of', 'json', a_dir / 'final.mp4',
    ]))['streams']
    assert next(stream for stream in streams if stream['codec_type'] == 'video')['nb_frames'] == '180'

    b = request(base, '/api/project/demo', method='POST', body={**fields, 'name': 'Project B'})
    assert request(base, '/api/bootstrap')['project']['id'] == b['id']
    selected = request(base, '/api/bootstrap?' + urlencode({'project_id': a['id']}))
    assert selected['project']['id'] == a['id'] and {item['id'] for item in selected['projects']} >= {a['id'], b['id']}
    chunk = request(base, a_path + '/artifact/preview_video', headers={'Range': 'bytes=0-1023'}, expect=206)
    with (a_dir / 'final.mp4').open('rb') as movie:
        assert chunk == movie.read(1024) and len(chunk) == 1024

    marker = {'name': 'A only', 'ticks': 2 * TICKS + 1}
    request(base, '/api/project/marker', method='POST', body=marker, expect=404)
    request(base, a_path + '/marker', method='POST', body=marker, expect=422)
    revision = a['revision']
    updated = request(base, a_path + '/marker', method='POST', body={**marker, 'expected_revision': revision})
    assert updated['id'] == a['id'] and updated['revision'] == revision + 1
    saved = [entry for entry in native_sequence(a)['markers'] if entry['name'] == marker['name']]
    assert len(saved) == 1 and saved[0]['start'] == marker['ticks']
    for suffix, body in [('/marker', marker), ('/sync/effectcraft', {})]:
        error = request(base, a_path + suffix, method='POST', body={**body, 'expected_revision': revision}, expect=409)
        assert error['code'] == 'revision_conflict' and error['current_revision'] == updated['revision']
    assert not any(entry['name'] == marker['name'] for entry in native_sequence(b)['markers'])
    assert sum(entry['name'] == marker['name'] for entry in native_sequence(a)['markers']) == 1

    for item in [music, sfx]:
        error = request(base, '/api/library/' + item['id'], method='DELETE', expect=409)
        assert error['code'] == 'audio_in_use' and a['id'] in error['error']
        assert Path(item['path']).is_file()
    unused = upload(base, audio, 'sfx')
    request(base, '/api/library/' + unused['id'], method='DELETE', expect=204)
    assert not Path(unused['path']).exists()

    # A separate CLI process cannot write using a stale revision from before the HTTP marker.
    args = [str(BINARY), 'sync', '--project-id', a['id'], '--expected-revision']
    stale = subprocess.run([*args, str(revision)], env=env, capture_output=True, text=True, timeout=60)
    assert stale.returncode != 0 and 'revision conflict' in stale.stderr

    # A failed QA check must not activate a draft or leave the previous render half replaced.
    broken_probe = str(Path(env['CUTBOT_DATA_DIR']) / 'missing-ffprobe')
    broken_env = {**env, 'FFPROBE': broken_probe}
    artifacts = [a_dir / name for name in ('title.ecproj', 'title-alpha.mov', 'title-preview.png', 'preview.png', 'final.mp4')]

    def hashes():
        return [hashlib.sha256(path.read_bytes()).digest() for path in artifacts]

    before = hashes()
    bad_sync = subprocess.run([*args, str(updated['revision'])], env=broken_env, capture_output=True, text=True, timeout=90)
    assert bad_sync.returncode != 0 and 'missing-ffprobe' in bad_sync.stderr
    assert hashes() == before and not any(a_dir.glob('.render-*'))
    selected = request(base, '/api/bootstrap?' + urlencode({'project_id': a['id']}))
    assert selected['project']['revision'] == updated['revision']
    bad_demo = subprocess.run([str(BINARY), 'demo', '--name', 'Failed candidate'], env=broken_env, capture_output=True, text=True, timeout=90)
    assert bad_demo.returncode != 0 and 'missing-ffprobe' in bad_demo.stderr
    assert request(base, '/api/bootstrap')['project']['id'] == b['id']

    target = {'project_id': a['id'], 'expected_revision': updated['revision']}
    rendered = mcp_call(env, 'refresh_timeline_outputs', target)
    assert not rendered['isError'], rendered
    revision = rendered['structuredContent']['revision']
    assert rendered['structuredContent']['project_id'] == a['id'] and revision == updated['revision'] + 1
    assert (a_dir / f'history/revision-{revision}/final.mp4').is_file()
    assert request(base, '/api/bootstrap')['project']['id'] == b['id']
    conflict = mcp_call(env, 'sync_effectcraft', target)
    assert conflict['isError'] and conflict['structuredContent'] == {'code': 'revision_conflict', 'current_revision': revision}

    # Title edits must verify the native property, not just the submitted text.
    title_route = a_path + '/effectcraft/title'
    change = {'expected_revision': revision, 'expected_title': fields['title'], 'title': 'Human edit'}
    original = hashes()
    conflict = request(base, title_route, method='POST', body={**change, 'expected_title': 'wrong'}, expect=409)
    assert conflict['code'] == 'native_conflict' and hashes() == original
    failed = mcp_call(broken_env, 'set_effectcraft_title', {**change, 'project_id': a['id']})
    assert failed['isError'] and 'missing-ffprobe' in failed['content'][0]['text']
    assert hashes() == original and request(base, a_path + '/revision') == {'revision': revision}
    assert not any(a_dir.glob('.cutbot-title-*')) and not any(a_dir.glob('.render-*'))

    human = request(base, title_route, method='POST', body=change)
    assert human['revision'] == revision + 1
    assert request(base, a_path + '/inspect/effectcraft')['editable_title'] == 'Human edit'
    assert hashlib.sha256((a_dir / f'history/revision-{human["revision"]}/title.ecproj').read_bytes()).digest() == original[0]
    assert hashes()[-1] != original[-1]
    native = mcp_call(env, 'inspect_effectcraft_project', {'project_id': a['id']})['structuredContent']
    assert native['editable_title'] == 'Human edit' and native['revision'] == human['revision']
    agent = {'project_id': a['id'], 'expected_revision': native['revision'], 'expected_title': native['editable_title'], 'title': 'Agent edit'}
    changed = mcp_call(env, 'set_effectcraft_title', agent)
    assert not changed['isError'], changed
    selected = request(base, '/api/bootstrap?' + urlencode({'project_id': a['id']}))
    operation = selected['operations'][-1]
    assert operation['actor'] == 'ai' and operation['kind'] == 'effectcraft.title.edit'
    assert operation['revision'] == human['revision'] + 1 == changed['structuredContent']['revision']
    assert operation['payload']['title_change'] == {'before': 'Human edit', 'after': 'Agent edit'}
    assert request(base, a_path + '/inspect/effectcraft')['editable_title'] == 'Agent edit'
    assert request(base, f'/api/projects/{b["id"]}/inspect/effectcraft')['editable_title'] == fields['title']


def main():
    subprocess.run(['cargo', 'build', '--quiet', '--locked'], cwd=ROOT, check=True)
    (ROOT / '.cache').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='project-acceptance-', dir=ROOT / '.cache') as data:
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        base = f'http://127.0.0.1:{port}'
        env = {**os.environ, 'CUTBOT_ROOT': str(ROOT), 'CUTBOT_DATA_DIR': data,
               'CUTECUBE_MCP_URL': base + '/not-a-cute-endpoint', 'CUTECUBE_MCP_TOKEN': secrets.token_hex(32)}
        with subprocess.Popen([str(BINARY), 'serve', '--port', str(port)], cwd=ROOT, env=env, stdout=subprocess.DEVNULL) as server:
            try:
                for _ in range(100):
                    if server.poll() is not None:
                        raise RuntimeError('CutBot exited before startup')
                    try:
                        with urlopen(base + '/api/health', timeout=1):
                            break
                    except URLError:
                        time.sleep(0.1)
                else:
                    raise RuntimeError('CutBot did not start')
                verify(base, env)
            finally:
                server.terminate()
                server.wait(timeout=10)
    print(json.dumps({'pass': True, 'both_audio_tracks_bounded': True, 'historical_project_targeting': True,
                      'revision_conflicts': True, 'referenced_audio_protected': True, 'failed_qa_preserves_outputs': True,
                      'mcp_targets_history_and_rejects_stale_revision': True,
                      'native_title_and_media_rollback': True, 'native_views_and_agent_title_receipts': True}, indent=2))


if __name__ == '__main__':
    main()
