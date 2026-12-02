#!/usr/bin/env python3
"""Exercise EditOp v1 with a real FilmCraft CLI and an isolated synthetic project."""
from __future__ import annotations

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
BINARY = ROOT / 'target/debug' / ('cutbot-harness.exe' if os.name == 'nt' else 'cutbot-harness')
TICKS = 254_016_000_000


def command(*args, env):
    return json.loads(subprocess.check_output([str(arg) for arg in args], cwd=ROOT, env=env, timeout=200))


def request(origin, path, body=None, expect=200):
    options = {} if body is None else {
        'data': json.dumps(body).encode('utf-8'), 'headers': {'Content-Type': 'application/json'},
    }
    try:
        response = urlopen(Request(origin + path, **options), timeout=195)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == expect, (response.status, data[:1200])
        return json.loads(data)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify(origin, directory, env):
    core = lambda *args: command(BINARY, *args, env=env)
    health = core('doctor')
    project = core('demo', '--preset', 'cinematic', '--name', 'EditOp 验收')
    native = Path(project['native']['filmcraft']['path'])
    tracked = ('project.json', 'operations.jsonl', native.name, 'title.ecproj', 'preview.png', 'final.mp4')

    def snapshot():
        return {name: digest(native.parent / name) for name in tracked}

    def inspect():
        return command(health['filmcraft']['path'], '--project', native, 'inspect', 'sequence', env=env)

    def names():
        saved = json.loads(native.read_bytes())['project']
        return saved['name'], saved['root']['name']

    def verify_movie(sequence):
        streams = command(health['ffprobe']['path'], '-v', 'error', '-show_streams', '-of', 'json',
                          native.parent / 'final.mp4', env=env)['streams']
        assert any(s['codec_name'] == 'h264' and int(s['nb_frames']) == sequence['durationFrames'] for s in streams)
        assert any(s['codec_name'] == 'aac' for s in streams)

    before = snapshot()
    original = inspect()
    original_names = names()
    path = f'/api/projects/{project["id"]}/edit-ops'
    context = request(origin, path)
    assert context == core('edit-context', project['id'])
    assert context['adapter'] == 'filmcraft' and context['sequence_id'] == str(original['id'])
    assert set(context['supported_ops']) == {'add_marker', 'trim_clip_end', 'split_clip', 'trim_clip_start'}
    assert context['frame_rate'] == {'num': 24, 'den': 1}
    clip = original['video'][0]['items'][0]
    cut_ticks = 12 * TICKS // 24
    trim = {'op': 'trim_clip_end', 'clip_id': str(clip['clip']), 'expected_end_ticks': clip['end'], 'end_ticks': clip['end'] - cut_ticks}
    marker = {'op': 'add_marker', 'ticks': TICKS, 'name': '验收标记', 'comment': 'EditOp v1'}
    batch = {
        'schema_version': 1, 'project_id': project['id'], 'expected_revision': context['revision'],
        'idempotency_key': str(uuid4()), 'sequence_id': context['sequence_id'], 'ops': [marker, trim],
    }

    def post(batch, expect=200, confirmed=True):
        return request(origin, path, {'batch': batch, 'confirm_native_closed': confirmed}, expect=expect)

    assert post(batch, expect=409, confirmed=False)['code'] == 'edit_confirmation_required'
    assert post({**batch, 'schema_version': 2}, expect=400)['code'] == 'edit_ops_invalid'
    assert post({**batch, 'sequence_id': '999999'}, expect=409)['code'] == 'edit_native_conflict'
    assert post({**batch, 'expected_revision': context['revision'] - 1}, expect=409)['code'] == 'revision_conflict'
    off_frame = {**trim, 'end_ticks': trim['end_ticks'] + 1}
    assert post({**batch, 'ops': [marker, off_frame]}, expect=400)['code'] == 'edit_ops_invalid'
    assert post({**batch, 'ops': [marker, {**trim, 'expected_end_ticks': clip['end'] + 1}]}, expect=409)['code'] == 'edit_native_conflict'
    assert snapshot() == before

    # An offline asset makes rendering fail after edits on the staging copy. None of
    # the changes, including the marker, may reach the registered project.
    footage = next(item for item in project['artifacts'] if item['role'] == 'source_video')
    source = Path(footage['path'])
    offline = source.with_suffix('.offline')
    source.rename(offline)
    try:
        post(batch, expect=500)
        assert snapshot() == before
    finally:
        offline.rename(source)

    revision = project['revision'] + 1
    history = native.parent / 'history' / f'revision-{revision}'
    history.mkdir(parents=True)  # A failed older render may have left an empty directory.
    batch_file = directory / 'batch.json'
    batch_file.write_text(json.dumps(batch), encoding='utf-8')
    receipt = core('apply-edit-ops', batch_file, '--confirm-native-closed')
    assert receipt['revision'] == revision and receipt['previous_revision'] == project['revision']
    assert receipt['actor'] == 'human' and receipt['media_refreshed'] and not receipt['replayed']
    marker_result, trim_result = receipt['results']
    assert trim_result['end_ticks'] == trim['end_ticks'] and trim_result['before_end_ticks'] == clip['end']
    after = inspect()
    saved = after['video'][0]['items'][0]
    assert saved['clip'] == clip['clip'] and saved['start'] == clip['start'] and saved['sourceIn'] == clip['sourceIn']
    assert saved['endFrame'] == clip['endFrame'] - 12 and saved['sourceOut'] == clip['sourceOut'] - cut_ticks
    assert saved['end'] == trim['end_ticks'] and after['audio'] == original['audio']
    assert after['video'][1:] == original['video'][1:]
    matching = [m for m in after['markers'] if str(m['id']) == marker_result['marker_id']]
    assert len(matching) == 1 and matching[0]['start'] == TICKS and matching[0]['name'] == marker['name']
    assert [m for m in after['markers'] if m not in matching] == original['markers']
    after_commit = snapshot()
    for name in (native.name, 'preview.png', 'final.mp4'):
        assert digest(history / name) == before[name]
    assert after_commit['title.ecproj'] == before['title.ecproj']
    assert after_commit['final.mp4'] != before['final.mp4']
    verify_movie(after)

    assert post(batch) == {**receipt, 'replayed': True}
    assert post({**batch, 'ops': [trim]}, expect=409)['code'] == 'edit_key_conflict'
    assert post({**batch, 'idempotency_key': str(uuid4())}, expect=409)['code'] == 'revision_conflict'
    assert snapshot() == after_commit
    next_batch = {**batch, 'idempotency_key': str(uuid4()), 'expected_revision': revision, 'ops': [{**marker, 'name': '补充标记'}]}
    next_receipt = post(next_batch)
    assert next_receipt['revision'] == revision + 1 and not next_receipt['media_refreshed']
    assert snapshot()['final.mp4'] == after_commit['final.mp4']
    assert core('apply-edit-ops', batch_file, '--confirm-native-closed') == {**receipt, 'replayed': True}
    # Exercise both linked and unlinked targets; the linked A1 partner must stay whole.
    before_split = inspect()
    linked = before_split['video'][0]['items'][0]
    music = before_split['audio'][1]['items'][0]
    assert linked['link'] == before_split['audio'][0]['items'][0]['link'] and linked['link'] is not None
    assert music['link'] is None

    def split(clip, at):
        return {'op': 'split_clip', 'clip_id': str(clip['clip']), 'expected_start_ticks': clip['start'],
                'expected_end_ticks': clip['end'], 'at_ticks': at}

    split_video = split(linked, 5 * TICKS // 2)
    split_music = split(music, 2 * TICKS)
    split_batch = {**batch, 'idempotency_key': str(uuid4()), 'expected_revision': next_receipt['revision'],
                   'ops': [split_video, split_music]}
    before = snapshot()
    for rejected, status, code in [
        ({**split_video, 'at_ticks': linked['end']}, 400, 'edit_ops_invalid'),
        ({**split_video, 'at_ticks': split_video['at_ticks'] + 1}, 400, 'edit_ops_invalid'),
        ({**split_video, 'expected_start_ticks': linked['start'] + TICKS // 24}, 409, 'edit_native_conflict'),
    ]:
        assert post({**split_batch, 'ops': [split_music, rejected]}, expect=status)['code'] == code
        assert snapshot() == before

    split_receipt = post(split_batch)
    after_split = inspect()
    assert split_receipt['media_refreshed'] and split_receipt['revision'] == next_receipt['revision'] + 1
    assert split_receipt['duration_ticks'] == before_split['duration'] == after_split['duration']
    assert after_split['durationFrames'] == before_split['durationFrames']
    assert after_split['markers'] == before_split['markers'] and names() == original_names
    assert after_split['audio'][0] == before_split['audio'][0]
    assert after_split['audio'][2:] == before_split['audio'][2:] and after_split['video'][1:] == before_split['video'][1:]
    for k, track, old, op, result in zip(['video', 'audio'], [0, 1], [linked, music], split_batch['ops'], split_receipt['results']):
        left, right = after_split[k][track]['items']
        at = op['at_ticks']
        source_cut = old['sourceIn'] + at - old['start']
        assert [left['start'], left['end'], right['start'], right['end']] == [old['start'], at, at, old['end']]
        assert [left['sourceIn'], left['sourceOut'], right['sourceIn'], right['sourceOut']] == [old['sourceIn'], source_cut, source_cut, old['sourceOut']]
        assert left['clip'] == old['clip'] and right['clip'] != left['clip']
        assert left['item'] == right['item'] == old['item'] and left['link'] == old['link']
        if old['link'] is None:
            assert right['link'] is None
        else:
            assert right['link'] is not None and right['link'] != left['link']
        assert result == {'op': 'split_clip', 'clip_id': str(old['clip']), 'left_clip_id': str(left['clip']),
                          'right_clip_id': str(right['clip']), 'at_ticks': at, 'source_cut_ticks': source_cut}
    assert len(split_receipt['results']) == 2
    verify_movie(after_split)
    split_snapshot = snapshot()
    assert post(split_batch) == {**split_receipt, 'replayed': True}
    assert snapshot() == split_snapshot

    # Shorten the head of the original linked video clip after the split. Its
    # right-hand neighbor and the linked audio must retain their original spans.
    left = after_split['video'][0]['items'][0]
    head_ticks = 6 * TICKS // 24
    trim_start = {'op': 'trim_clip_start', 'clip_id': str(left['clip']),
                  'expected_start_ticks': left['start'], 'start_ticks': left['start'] + head_ticks}
    head_batch = {**batch, 'idempotency_key': str(uuid4()), 'expected_revision': split_receipt['revision'],
                  'ops': [trim_start]}
    for rejected, status, code in [
        ({**trim_start, 'start_ticks': left['start']}, 400, 'edit_ops_invalid'),
        ({**trim_start, 'start_ticks': left['end']}, 400, 'edit_ops_invalid'),
        ({**trim_start, 'start_ticks': trim_start['start_ticks'] + 1}, 400, 'edit_ops_invalid'),
        ({**trim_start, 'expected_start_ticks': left['start'] + TICKS // 24}, 409, 'edit_native_conflict'),
    ]:
        assert post({**head_batch, 'ops': [rejected]}, expect=status)['code'] == code
        assert snapshot() == split_snapshot
    head_receipt = post(head_batch)
    after_head = inspect()
    assert head_receipt['media_refreshed'] and head_receipt['revision'] == split_receipt['revision'] + 1
    assert head_receipt['duration_ticks'] == after_split['duration'] == after_head['duration']
    assert after_head['durationFrames'] == after_split['durationFrames']
    expected_left = {**left, 'start': trim_start['start_ticks'], 'startFrame': left['startFrame'] + 6,
                     'sourceIn': left['sourceIn'] + head_ticks, 'duration': left['duration'] - head_ticks,
                     'durationFrames': left['durationFrames'] - 6}
    expected_video = [{**after_split['video'][0], 'items': [expected_left, *after_split['video'][0]['items'][1:]]},
                      *after_split['video'][1:]]
    assert after_head['video'] == expected_video
    assert after_head['audio'] == after_split['audio'] and after_head['markers'] == after_split['markers']
    assert names() == original_names
    assert head_receipt['results'] == [{'op': 'trim_clip_start', 'clip_id': str(left['clip']),
                                        'before_start_ticks': left['start'], 'start_ticks': expected_left['start'],
                                        'source_in_ticks': expected_left['sourceIn']}]
    verify_movie(after_head)
    head_snapshot = snapshot()
    assert head_snapshot['final.mp4'] != split_snapshot['final.mp4']
    batch_file.write_text(json.dumps(head_batch), encoding='utf-8')
    assert core('apply-edit-ops', batch_file, '--confirm-native-closed') == {**head_receipt, 'replayed': True}
    assert snapshot() == head_snapshot

    log = [json.loads(line) for line in (native.parent / 'operations.jsonl').read_text(encoding='utf-8').splitlines()]
    assert [op['kind'] for op in log] == ['project.compile'] + ['timeline.edit_batch'] * 4
    assert [op['payload']['receipt'] for op in log[1:]] == [receipt, next_receipt, split_receipt, head_receipt]
    assert not list(native.parent.glob('.cutbot-edit-*.fcproj'))
    print(json.dumps({'pass': True, 'adapter': 'filmcraft', 'trimmed_frames': 12, 'split_frame': 60,
                      'first_edit_revision': revision, 'split_revision': split_receipt['revision'],
                      'start_trimmed_frames': 6, 'start_trim_revision': head_receipt['revision']}, indent=2))


def main():
    cache = ROOT / '.cache'
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='edit-ops-', dir=cache) as work:
        directory = Path(work)
        env = {**os.environ, 'CUTBOT_ROOT': str(ROOT), 'CUTBOT_DATA_DIR': str(directory / 'data'),
               'CUTBOT_PROVIDERS_CONFIG': str(directory / 'no-providers.toml')}
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        origin = f'http://127.0.0.1:{port}'
        with subprocess.Popen([BINARY, 'serve', '--port', str(port)], cwd=ROOT, env=env, stdout=subprocess.DEVNULL) as process:
            try:
                for _ in range(80):
                    try:
                        request(origin, '/api/health')
                        break
                    except URLError:
                        if process.poll() is not None:
                            raise RuntimeError('CutBot exited at startup')
                        time.sleep(.1)
                else:
                    raise RuntimeError('CutBot did not start')
                verify(origin, directory, env)
            finally:
                process.terminate()
                process.wait(timeout=10)


if __name__ == '__main__':
    main()
