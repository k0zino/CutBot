#!/usr/bin/env python3
"""Verify project-scoped writes and bounded exports with real local engines."""
import hashlib
import io
import json
import os
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
import secrets
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import Request, urlopen
import wave
from uuid import uuid4

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / os.environ.get('CARGO_TARGET_DIR', 'target') / 'debug' / (
    'cutbot-harness.exe' if os.name == 'nt' else 'cutbot-harness'
)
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


def filmcraft_cli():
    return os.environ.get('FILMCRAFT_CLI') or ('filmcraft-cli' if shutil.which('filmcraft-cli') else 'filmcraft.cli')


def native_sequence(project):
    return json.loads(subprocess.check_output([filmcraft_cli(), '--project', project['native']['filmcraft']['path'], 'inspect', 'sequence']))


def mcp_call(env, name, arguments):
    messages = [
        {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2025-11-25'}},
        {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
        {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call', 'params': {'name': name, 'arguments': arguments}},
    ]
    result = subprocess.run([str(BINARY), 'mcp'], env=env, check=True, capture_output=True, encoding='utf-8', timeout=90,
                            input=''.join(json.dumps(message) + '\n' for message in messages))
    return next(reply['result'] for reply in map(json.loads, result.stdout.splitlines()) if reply['id'] == 2)


def verify_edit_batch(base, env, a, b, revision):
    directory = Path(a['native']['filmcraft']['path']).parent
    route = f'/api/projects/{a["id"]}/edit-ops'
    revision_route = f'/api/projects/{a["id"]}/revision?native=true'
    original_native = request(base, revision_route)['native_revisions']
    old_sequence = native_sequence(a)
    other_sequence = native_sequence(b)
    batch = {
        'schema_version': 1, 'expected_revision': revision,
        'sequence_id': old_sequence['id'], 'idempotency_key': str(uuid4()), 'transport': 'mcp',
        'expected_native_revision': original_native['filmcraft'],
        'operations': [
            {'op': 'add_review_marker', 'name': 'Agent batch one', 'ticks': TICKS + 1},
            {'op': 'add_review_marker', 'name': 'Agent batch two', 'ticks': 2 * TICKS + 3, 'comment': '复核片段'},
        ],
    }
    tracks = ['timeline.fcproj', 'project.json', 'operations.jsonl']
    original = [(directory / name).read_bytes() for name in tracks]
    invalid = [batch['operations'][0], {**batch['operations'][1], 'ticks': a['duration_ticks'] + 1}]
    request(base, route, method='POST', body={**batch, 'operations': invalid}, expect=400)
    wrong_sequence = request(base, route, method='POST', body={**batch, 'sequence_id': old_sequence['id'] + 1}, expect=409)
    assert wrong_sequence['code'] == 'native_conflict'
    assert original == [(directory / name).read_bytes() for name in tracks]
    media = ['title.ecproj', 'title-alpha.mov', 'preview.png', 'final.mp4']
    original_media = [hashlib.sha256((directory / name).read_bytes()).digest() for name in media]

    agent = {**batch, 'project_id': a['id']}
    with ThreadPoolExecutor(max_workers=2) as workers:
        futures = [workers.submit(mcp_call, env, 'apply_edit_batch', agent) for _ in range(2)]
        replies = [future.result() for future in futures]
    receipts = [reply['structuredContent'] for reply in replies if not reply['isError']]
    assert receipts and all(receipt == receipts[0] for receipt in receipts), replies
    assert all(reply['structuredContent']['code'] == 'data_busy' for reply in replies if reply['isError']), replies
    receipt = receipts[0]
    assert receipt['base_revision'] == revision and receipt['revision'] == revision + 1 and receipt['actor'] == 'ai'
    assert receipt['project_id'] == a['id'] and receipt['sequence_id'] == batch['sequence_id']
    assert [(result['name'], result['start'], result['comment']) for result in receipt['results']] == [
        (op['name'], op['ticks'], op.get('comment', '')) for op in batch['operations']
    ]
    conflict = mcp_call(env, 'apply_edit_batch', {**agent, 'operations': agent['operations'][::-1]})
    assert conflict['isError'] and conflict['structuredContent']['code'] == 'idempotency_conflict'
    wrong_actor = request(base, route, method='POST', body=batch, expect=409)
    assert wrong_actor['code'] == 'idempotency_conflict'
    new_key = {**batch, 'idempotency_key': str(uuid4())}
    stale = request(base, route, method='POST', body=new_key, expect=409)
    assert stale['code'] == 'revision_conflict' and stale['current_revision'] == receipt['revision']

    human = {**new_key, 'expected_revision': receipt['revision'], 'transport': 'cli',
             'expected_native_revision': receipt['native_revision'],
             'operations': [{'op': 'add_review_marker', 'name': 'Human batch', 'ticks': 3 * TICKS}]}
    human_receipt = request(base, route, method='POST', body=human)
    assert human_receipt['actor'] == 'human' and human_receipt['revision'] == receipt['revision'] + 1
    assert request(base, route, method='POST', body=human) == human_receipt
    replay = mcp_call(env, 'apply_edit_batch', agent)
    assert not replay['isError'] and replay['structuredContent'] == receipt, replay
    saved = native_sequence(a)
    assert len(saved['markers']) == len(old_sequence['markers']) + 3
    assert all(marker in saved['markers'] for marker in receipt['results'] + human_receipt['results'])
    assert {key: value for key, value in saved.items() if key != 'markers'} == {
        key: value for key, value in old_sequence.items() if key != 'markers'
    }
    view = request(base, '/api/bootstrap?' + urlencode({'project_id': a['id']}))
    assert [(op['id'], op['revision'], op['kind']) for op in view['operations'][-2:]] == [
        (saved['operation_id'], saved['revision'], 'timeline.marker.batch') for saved in [receipt, human_receipt]
    ]
    assert view['project']['revision'] == human_receipt['revision']
    assert native_sequence(b) == other_sequence
    assert [hashlib.sha256((directory / name).read_bytes()).digest() for name in media] == original_media
    assert not any(directory.glob('*cutbot-batch-*'))
    saved_state = request(base, revision_route)
    assert saved_state['native_revisions']['filmcraft'] == human_receipt['native_revision']
    subprocess.run([filmcraft_cli(), '--project', directory / 'timeline.fcproj', '--save', 'exec', 'markers.add',
                    '{"target":"program","time":0,"name":"External native save"}'],
                   check=True, capture_output=True, timeout=20)
    external = request(base, revision_route)
    assert external['revision'] == saved_state['revision']
    assert external['native_revisions']['filmcraft'] != saved_state['native_revisions']['filmcraft']
    assert external['native_revisions']['effectcraft'] == saved_state['native_revisions']['effectcraft']
    stale_native = request(base, route, method='POST', expect=409, body={
        **human, 'idempotency_key': str(uuid4()), 'expected_revision': external['revision'],
        'expected_native_revision': saved_state['native_revisions']['filmcraft'],
    })
    assert stale_native['code'] == 'native_conflict'
    assert request(base, revision_route) == external
    query = {'expected_revision': external['revision'], 'query': '复核片段',
             'start_ticks': TICKS, 'end_ticks': 2 * TICKS + 3, 'limit': 2}
    moments_route = f'/api/projects/{a["id"]}/moments'
    found = request(base, moments_route + '?' + urlencode(query))
    assert found['native_revision'] == external['native_revisions']['filmcraft']
    assert found['total'] == 1 and found['moments'][0]['start_ticks'] == 2 * TICKS + 3
    assert found['moments'][0]['kind'] == 'marker' and found['moments'][0]['text'] == '复核片段'
    from_agent = mcp_call(env, 'search_moments', {**query, 'project_id': a['id']})
    assert not from_agent['isError'] and from_agent['structuredContent'] == found
    excluded = request(base, moments_route + '?' + urlencode({**query, 'end_ticks': 2 * TICKS}))
    assert excluded['total'] == 0 and excluded['moments'] == []
    request(base, moments_route + '?' + urlencode({**query, 'start_ticks': -1}), expect=400)


def verify_quality(base, env, project):
    scope = f'/api/projects/{project["id"]}'
    route = scope + '/qa'
    assert request(base, route) is None
    subtitle_id = str(uuid4())
    subtitles = Path(env['CUTBOT_DATA_DIR']) / 'subtitles' / subtitle_id
    subtitles.mkdir(parents=True)
    (subtitles / 'review.json').write_text(json.dumps({
        'id': subtitle_id, 'name': 'QA subtitle fixture', 'duration_ticks': project['duration_ticks'],
        'model': 'fixture', 'language': 'zh', 'revision': 2, 'actor': 'human',
        'created_at': '2026-01-01T00:00:00Z', 'raw': [], 'gaps': [],
        'cues': [{'start_ticks': TICKS, 'end_ticks': 2 * TICKS, 'text': '字幕验收样例',
                  'raw_index': None, 'reviewed': True}],
    }), encoding='utf-8')

    def run_job():
        accepted = request(base, route, method='POST',
                           body={'expected_revision': project['revision'], 'subtitle_id': subtitle_id}, expect=202)
        deadline = time.monotonic() + 40
        while time.monotonic() < deadline:
            latest = request(base, route + '/' + accepted['id'])
            if latest['state'] not in ('queued', 'running'):
                assert latest['state'] == 'succeeded', latest
                assert request(base, route)['id'] == accepted['id']
                return latest['report']
            time.sleep(0.15)
        raise AssertionError('QA job timed out in the acceptance test')

    report = run_job()
    assert report['passed'] and report['revision'] == project['revision'], report
    checks = {check['code']: check for check in report['checks']}
    expected = {
        'native_timeline': 'pass', 'offline_media': 'pass', 'video_export': 'pass',
        'alpha': 'pass', 'loudness': 'pass', 'subtitle_boundaries': 'pass', 'export_warnings': 'pass',
    }
    assert {key: check['outcome'] for key, check in checks.items()} == expected, checks
    assert checks['video_export']['details']['expected_frames'] == 180
    assert checks['offline_media']['details']['effectcraft']['missing'] == 0
    assert checks['subtitle_boundaries']['details']['subtitle_revision'] == 2
    assert checks['alpha']['details']['overlays'][0]['observed']['pix_fmt'].startswith('yuva444')
    assert isinstance(checks['loudness']['details']['integrated_lufs'], (float, int))
    cli = subprocess.run([str(BINARY), 'qa', project['id'], str(project['revision']), subtitle_id], env=env,
                         capture_output=True, check=True, encoding='utf-8', timeout=40)
    assert json.loads(cli.stdout) == report
    matches = request(base, scope + '/moments?' + urlencode({
        'expected_revision': project['revision'], 'query': '字幕验收样例', 'subtitle_id': subtitle_id,
        'start_ticks': TICKS + 1, 'end_ticks': 2 * TICKS,
    }))
    assert matches['subtitle_revision'] == 2 and matches['total'] == 1
    assert matches['moments'][0]['kind'] == 'subtitle' and matches['moments'][0]['start_ticks'] == TICKS
    with closing(sqlite3.connect(Path(env['CUTBOT_DATA_DIR']) / 'cutbot.sqlite3')) as db:
        assert db.execute('SELECT count(*) FROM qa_audio_cache').fetchone() == (1,)

    source = Path(env['CUTBOT_DATA_DIR']) / 'media' / 'source.mp4'
    offline = source.with_suffix('.offline')
    source.rename(offline)
    try:
        failed = run_job()
        assert not failed['passed'], failed
        check = next(check for check in failed['checks'] if check['code'] == 'offline_media')
        assert check['outcome'] == 'error' and any(item['name'] == 'source.mp4' for item in check['details']['offline_items'])
    finally:
        offline.rename(source)


def verify_media_proxy(base, env, project):
    prefix = f'/api/projects/{project["id"]}'
    media = prefix + '/media/source_video'
    source = Path(env['CUTBOT_DATA_DIR']) / 'media' / 'source.mp4'
    source_hash = hashlib.sha256(source.read_bytes()).hexdigest()
    revision = {'expected_revision': project['revision']}
    probe = request(base, media + '?' + urlencode(revision))
    assert probe['sha256'] == source_hash and probe['revision'] == project['revision']
    original = next(stream for stream in probe['streams'] if stream['codec_type'] == 'video')
    assert original['nb_frames'] == '180' and original['avg_frame_rate'] == '30/1'

    proxy_route = media + '/proxy'
    proxy = request(base, proxy_route, method='POST', body=revision)
    assert proxy['source_sha256'] == source_hash and proxy['profile'] == 'preview-h264-640x360-v1'
    proxy_file = Path(proxy['path'])
    timestamp = proxy_file.stat().st_mtime_ns
    assert request(base, proxy_route, method='POST', body=revision) == proxy
    assert proxy_file.stat().st_mtime_ns == timestamp
    video = next(stream for stream in proxy['streams'] if stream['codec_type'] == 'video')
    assert (video['codec_name'], video['width'], video['height']) == ('h264', 640, 360)
    assert (video['nb_frames'], video['avg_frame_rate']) == (original['nb_frames'], original['avg_frame_rate'])
    assert request(base, proxy_route + '?' + urlencode({**revision, 'key': proxy['key']}),
                   headers={'Range': 'bytes=0-127'}, expect=206) == proxy_file.read_bytes()[:128]
    request(base, proxy_route + '?' + urlencode({**revision, 'key': '0' * 64}), expect=404)
    request(base, proxy_route, method='POST', body={'expected_revision': project['revision'] - 1}, expect=409)
    assert hashlib.sha256(source.read_bytes()).hexdigest() == source_hash
    assert request(base, prefix + '/revision') == {'revision': project['revision']}


def wait_for_job(base, route, job_id):
    deadline = time.monotonic() + 75
    while time.monotonic() < deadline:
        job = request(base, route + '/' + job_id)
        if job['state'] not in ('queued', 'running'):
            return job
        time.sleep(0.15)
    raise AssertionError(f'Job did not finish at {route}')


def verify_durable_render(base, project):
    project_id = project['id']
    scope = f'/api/projects/{project_id}'
    route = scope + '/render-jobs'
    assert request(base, route) is None
    body = {'expected_revision': project['revision']}
    stale = request(base, route, method='POST', body={'expected_revision': project['revision'] - 1}, expect=409)
    assert stale['code'] == 'revision_conflict'
    directory = Path(project['native']['filmcraft']['path']).parent
    native_files = {name: (directory / name).read_bytes() for name in ['timeline.fcproj', 'title.ecproj', 'title-alpha.mov']}
    published_files = {name: (directory / name).read_bytes() for name in ['preview.png', 'final.mp4']}
    accepted = request(base, route, method='POST', body=body, expect=202)
    assert accepted['kind'] == 'timeline_render'
    request(base, scope + '/qa/' + accepted['id'], expect=404)
    job = wait_for_job(base, route, accepted['id'])
    assert job['state'] == 'succeeded', job
    receipt = job['report']
    revision = project['revision'] + 1
    assert receipt['project_id'] == project_id and receipt['revision'] == revision
    assert receipt['native_revision'] == hashlib.sha256(native_files['timeline.fcproj']).hexdigest()
    assert request(base, route)['id'] == job['id']
    assert request(base, route + '/' + job['id'] + '/cancel', method='POST')['state'] == 'succeeded'
    updated = request(base, '/api/bootstrap?' + urlencode({'project_id': project_id}))
    renders = [op for op in updated['operations'] if op['kind'] == 'timeline.render']
    matching = [op for op in renders if op['payload'].get('job_id') == job['id']]
    assert len(matching) == 1 and matching[0]['id'] == receipt['operation_id']
    assert updated['project']['revision'] == revision
    assert all((directory / name).read_bytes() == media for name, media in native_files.items())
    assert all((Path(receipt['history']) / name).read_bytes() == media for name, media in published_files.items())
    export = Path(receipt['export'])
    assert export == directory / 'final.mp4'
    ffprobe = os.environ.get('FFPROBE', 'ffprobe')
    streams = json.loads(subprocess.check_output([
        ffprobe, '-v', 'error', '-show_entries', 'stream=codec_type,codec_name,nb_frames,avg_frame_rate',
        '-of', 'json', str(export),
    ]))['streams']
    assert any(s['codec_type'] == 'video' and s['nb_frames'] == '180' and s['avg_frame_rate'] == '30/1' for s in streams)
    assert any(s['codec_type'] == 'audio' and s['codec_name'] == 'aac' for s in streams)
    return updated['project']


def verify_durable_sync(base, project):
    scope = f'/api/projects/{project["id"]}'
    route = scope + '/effect-sync-jobs'
    directory = Path(project['native']['filmcraft']['path']).parent
    project_source = directory / 'title.ecproj'
    published = {name: (directory / name).read_bytes() for name in
                 ['title-alpha.mov', 'title-preview.png', 'highlight-alpha.mov', 'preview.png', 'final.mp4']}
    filmcraft_before = (directory / 'timeline.fcproj').read_bytes()
    sequence = native_sequence(project)
    subprocess.run([
        os.environ.get('EFFECTCRAFT_CLI', 'effectcraft-cli'), '--project', str(project_source), '--save',
        'run', 'layer.setText', json.dumps({'layer': 'Title', 'text': 'Saved for sync'}),
        'comp.open', json.dumps({'comp': 'CutBot Highlight'}),
        'layer.setText', json.dumps({'layer': 'Highlight', 'text': 'Saved highlight'}),
        'comp.open', json.dumps({'comp': 'CutBot Title'}), '--json',
    ], check=True, stdout=subprocess.DEVNULL, timeout=35)
    saved_effects = project_source.read_bytes()
    accepted = request(base, route, method='POST', body={'expected_revision': project['revision']}, expect=202)
    assert accepted['kind'] == 'effect_sync' and accepted['effectcraft_revision'] == hashlib.sha256(saved_effects).hexdigest()
    request(base, scope + '/render-jobs/' + accepted['id'], expect=404)
    job = wait_for_job(base, route, accepted['id'])
    assert job['state'] == 'succeeded', job
    receipt = job['report']
    assert receipt['revision'] == project['revision'] + 1
    assert receipt['effectcraft_revision'] == accepted['effectcraft_revision']
    updated = request(base, '/api/bootstrap?' + urlencode({'project_id': project['id']}))
    assert updated['project']['revision'] == receipt['revision']
    operation = updated['operations'][-1]
    assert operation['kind'] == 'effectcraft.sync' and operation['id'] == receipt['operation_id']
    assert operation['payload']['job_id'] == accepted['id']
    assert project_source.read_bytes() == saved_effects
    assert (directory / 'timeline.fcproj').read_bytes() == filmcraft_before and native_sequence(project) == sequence
    assert all((Path(receipt['history']) / name).read_bytes() == media for name, media in published.items())
    assert all((directory / name).read_bytes() != media for name, media in published.items())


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
    film_mcp = request(base, a_path + '/inspect/filmcraft?transport=mcp')
    assert film_mcp['transport'] == 'mcp' and film_mcp['sequence'] == film_view['sequence']
    effect_view = request(base, a_path + '/inspect/effectcraft')
    assert effect_view['editable_title'] == fields['title']
    assert {layer['name'] for layer in effect_view['info']['activeComp']['layers']} >= {'Title', 'Subtitle'}
    effect_mcp = mcp_call(env, 'inspect_effectcraft_project', {'project_id': a['id'], 'transport': 'mcp'})
    assert not effect_mcp['isError'], effect_mcp
    effect_mcp = effect_mcp['structuredContent']
    assert effect_mcp['transport'] == 'mcp' and effect_mcp['editable_title'] == fields['title']
    assert effect_mcp['info']['activeComp'] == effect_view['info']['activeComp']
    for track, start in zip(sequence['audio'][1:3], [0, TICKS // 2], strict=True):
        clip = track['items'][0]
        assert (clip['start'], clip['end']) == (start, 6 * TICKS), clip
    ffprobe = os.environ.get('FFPROBE', 'ffprobe')
    streams = json.loads(subprocess.check_output([
        ffprobe, '-v', 'error', '-show_entries', 'stream=codec_type,nb_frames', '-of', 'json', a_dir / 'final.mp4',
    ]))['streams']
    assert next(stream for stream in streams if stream['codec_type'] == 'video')['nb_frames'] == '180'

    compile_route = '/api/project/demo-jobs'
    assert request(base, compile_route) is None
    accepted_compile = request(base, compile_route, method='POST', body={
        **fields, 'name': 'Project B',
        'motion': {'scene': 'custom', 'choice': {'engine': 'effect_craft', 'text': 'Highlight B'}},
    }, expect=202)
    assert accepted_compile['kind'] == 'project_compile'
    compiled = wait_for_job(base, compile_route, accepted_compile['id'])
    assert compiled['state'] == 'succeeded' and compiled['report']['revision'] == 2, compiled
    workspace = request(base, '/api/bootstrap')
    b = workspace['project']
    assert b['id'] == accepted_compile['project_id'] and b['status'] == 'ready'
    assert [operation['id'] for operation in workspace['operations']] == [compiled['report']['operation_id']]
    assert request(base, compile_route)['id'] == accepted_compile['id']
    assert request(base, '/api/bootstrap')['project']['id'] == b['id']
    with closing(sqlite3.connect(Path(env['CUTBOT_DATA_DIR']) / 'cutbot.sqlite3')) as catalog:
        assert catalog.execute('SELECT project_id FROM project_selection').fetchone() == (b['id'],)
        assert {entry[0] for entry in catalog.execute('SELECT id FROM projects')} == {a['id'], b['id']}
    selected = request(base, '/api/bootstrap?' + urlencode({'project_id': a['id']}))
    assert selected['project']['id'] == a['id'] and {item['id'] for item in selected['projects']} >= {a['id'], b['id']}
    package = request(base, a_path + '/package')
    assert package['format'] == 'cutbot.project-package' and package['schema_version'] == 1
    assert package['project'] == a and package['operations'] == selected['operations']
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
    assert hashes() == before and not any((a_dir / '.render-jobs').iterdir())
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
    assert not any(a_dir.glob('.cutbot-title-*')) and not any(a_dir.glob('.render-????????-????-????-????-????????????'))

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
    verify_edit_batch(base, env, a, b, operation['revision'])
    verify_quality(base, env, b)
    verify_media_proxy(base, env, b)
    verify_durable_sync(base, verify_durable_render(base, b))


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
                      'native_title_and_media_rollback': True, 'native_views_and_agent_title_receipts': True,
                      'verified_edit_batches_and_idempotent_receipts': True,
                      'sqlite_project_catalog_and_export': True, 'headless_mcp_matches_native_readback': True,
                      'external_native_revision_detected': True, 'queued_native_and_media_qa': True,
                      'content_addressed_media_proxy': True, 'bounded_moment_search': True,
                      'durable_timeline_render': True, 'durable_effect_sync': True,
                      'durable_initial_render': True}, indent=2))


if __name__ == '__main__':
    main()
