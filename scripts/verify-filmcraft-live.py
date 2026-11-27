#!/usr/bin/env python3
"""Verify the real FilmCraft desktop bridge on Linux with a visible desktop.

Build with `cargo build --locked` first. All projects and FilmCraft profiles are
created under a disposable directory; no installed preferences are changed.
"""
import hashlib
import json
import os
from pathlib import Path
import secrets
import selectors
import signal
import socket
import subprocess
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / 'target/debug/cutbot-harness'
TICKS = 254_016_000_000
PNG = b'\x89PNG\r\n\x1a\n'


class Native:
    def __init__(self, core_pid, copy):
        self.copy = copy
        children = subprocess.check_output(['ps', '--ppid', str(core_pid), '-o', 'pid='], text=True)
        for pid in map(int, children.split()):
            proc = Path('/proc') / str(pid)
            args = (proc / 'cmdline').read_bytes().split(b'\0')
            if os.fsencode(copy) in args and b'--control' in args:
                self.pid = pid
                self.port = int(args[args.index(b'--control') + 1])
                # This is exclusively our test child. Do not print or persist its ephemeral key.
                prefix = b'FILMCRAFT_CONTROL_TOKEN='
                self.token = next(item[len(prefix):].decode() for item in (proc / 'environ').read_bytes().split(b'\0') if item.startswith(prefix))
                return
        raise AssertionError('Test FilmCraft process not found')

    def rpc(self, method, **params):
        with socket.create_connection(('127.0.0.1', self.port), timeout=12) as connection, connection.makefile('rb') as stream:
            connection.sendall(json.dumps({'id': 1, 'method': method, 'params': params, 'token': self.token}).encode() + b'\n')
            reply = json.loads(stream.readline())
            assert reply.get('ok') is True and reply['id'] == 1, f'Native request failed: {method}'
            return reply['result']

    def engine(self, command, **params):
        return self.rpc('engine.execute', command=command, params=params)

    def close(self):
        args = Path(f'/proc/{self.pid}/cmdline')
        try:
            if os.fsencode(self.copy) in args.read_bytes().split(b'\0'):
                os.kill(self.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        except FileNotFoundError:
            pass


def request(base, key, path, *, body=None, expect=200):
    headers = {'x-cutbot-desktop-session': key} if key else {}
    data = None
    if body is not None:
        headers['Content-Type'] = 'application/json'
        data = json.dumps(body).encode()
    try:
        response = urlopen(Request(base + path, data=data, headers=headers), timeout=95)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == expect, (path, response.status, data[:1000])
        if response.headers.get_content_type() == 'image/png':
            assert response.headers['Cache-Control'] == 'no-store' and data.startswith(PNG)
            return json.loads(response.headers['x-cutbot-live-state']), data
        return json.loads(data) if response.headers.get_content_type() == 'application/json' else data


def picture(png):
    # Check the interior of the picture, not the toolbar or timecode of the panel.
    return subprocess.check_output([
        os.environ.get('FFMPEG', 'ffmpeg'), '-v', 'error', '-i', 'pipe:',
        '-vf', 'crop=iw*0.6:ih*0.32:iw*0.2:ih*0.2,scale=64:36',
        '-frames:v', '1', '-f', 'rawvideo', '-pix_fmt', 'rgb24', 'pipe:',
    ], input=png, timeout=10)


def verify(core, base, key, natives):
    def api(path, **options):
        return request(base, key, path, **options)

    def project(name):
        return api('/api/project/demo', body={'name': name, 'title': 'PROGRAM', 'brief': 'Isolated native bridge test', 'preset_id': 'minecraft-fast'})

    def start(item):
        path = f'/api/projects/{item["id"]}/live'
        status = api(path, body={'expected_revision': item['revision']})
        original = Path(item['native']['filmcraft']['path'])
        copy = original.with_name(f'cutbot-preview-{status["session_id"]}.fcproj')
        app = Native(core.pid, copy)
        natives.append(app)
        assert status['project_id'] == item['id'] and status['base_revision'] == item['revision']
        assert app.engine('project.inspect')['path'] == str(copy)
        return status, app, f'{path}/{status["session_id"]}'

    assert api('/api/bootstrap')['live_filmcraft']
    a, b = project('FilmCraft live A'), project('FilmCraft live B')
    a_path = f'/api/projects/{a["id"]}'
    b_path = f'/api/projects/{b["id"]}'
    request(base, None, a_path + '/live', body={'expected_revision': a['revision']}, expect=401)
    assert api(a_path + '/live', body={'expected_revision': a['revision'] + 1}, expect=409)['code'] == 'revision_conflict'
    status, native, live = start(a)
    request(base, None, live + '/frame', expect=401)
    assert api(b_path + '/live', body={'expected_revision': b['revision']}, expect=409)['code'] == 'live_occupied'
    assert api(live.replace(a_path, b_path) + '/frame', expect=409)['code'] == 'live_closed'
    assert api(a_path + '/live', body={'expected_revision': a['revision']})['session_id'] == status['session_id']
    original = Path(a['native']['filmcraft']['path'])
    digest = hashlib.sha256(original.read_bytes()).digest()
    assert native.copy.read_bytes() == original.read_bytes()

    def transport(action, expect=200, expected_sequence=status['active_sequence'], **params):
        return api(live + '/transport', body={'expected_sequence': expected_sequence, 'transport': {'action': action, **params}}, expect=expect)

    assert transport('seek', expected_sequence=0, expect=409, ticks=TICKS)['code'] == 'live_sequence_changed'
    assert transport('seek', expect=400, ticks=-1)['code'] == 'live_seek_outside'
    ticks = TICKS // 2
    landed = transport('seek', ticks=ticks + 1)
    assert landed['playhead_ticks'] == ticks == native.rpc('ui.inspect')['playhead']  # native frame snap
    assert not landed['playing']
    # Native input is queued; wait for the selection receipt before checking the pixels.
    clip = api(live + '/timeline')['sequence']['video'][0]['items'][0]['clip']
    for _ in range(5):
        native.rpc('ui.click', id=f'timeline.clip.{clip}')
        if clip in native.rpc('ui.inspect')['selection']:
            break
        time.sleep(0.15)
    else:
        raise AssertionError('Native click did not select the requested clip')
    assert transport('seek', ticks=ticks)['playhead_ticks'] == ticks
    before_state, before = api(live + '/frame')
    assert before_state['session_id'] == status['session_id'] and not before_state['dirty']

    # Native-side unsaved edits are visible while the playhead stays still.
    native.engine('clip.enable', clips=[clip])
    modified, after = api(live + '/frame')
    assert modified['dirty'] and modified['native_revision'] > before_state['native_revision']
    assert clip in modified['selected_clips'] and modified['playhead_ticks'] == ticks
    assert any(item['clip'] == clip and item['enabled'] is False for item in api(live + '/timeline')['sequence']['video'][0]['items'])
    left, right = picture(before), picture(after)
    assert sum(abs(x-y) for x, y in zip(left, right, strict=True)) / len(left) > 8, 'Program pixels must change, not just status'
    assert original.read_bytes() == native.copy.read_bytes(), 'unsaved edit appeared on disk'
    saved = native.engine('file.save')
    assert Path(saved['path']) == native.copy and native.copy.read_bytes() != original.read_bytes()
    assert not api(live + '/timeline')['status']['dirty']
    assert api(a_path + '/revision') == {'revision': a['revision']}
    assert hashlib.sha256(original.read_bytes()).digest() == digest

    # Native-side transport changes move the CutBot playhead too.
    native.engine('playhead.set', time=2 * TICKS)
    assert api(live + '/frame')[0]['playhead_ticks'] == 2 * TICKS
    assert transport('play')['playing']
    started = time.monotonic()
    frames = [api(live + '/frame') for _ in range(4)]
    elapsed = time.monotonic() - started
    assert len({s['playhead_ticks'] for s, _ in frames}) == 4
    assert len({hashlib.sha256(png).digest() for _, png in frames}) == 4
    assert not transport('pause')['playing'] and not native.rpc('ui.inspect')['playback']['playing']
    print(f'Native Program capture: {len(frames)} distinct snapshots in {elapsed:.2f}s (HTTP, not a video stream).')

    # The CutBot original and the active preview copy can diverge without cross-file writes.
    # A fresh start request must not silently give the new revision the old session.
    marker = api(a_path + '/marker', body={'name': 'Original only', 'ticks': TICKS, 'expected_revision': a['revision']})
    assert marker['revision'] == a['revision'] + 1
    assert api(a_path + '/live', body={'expected_revision': a['revision']}, expect=409)['code'] == 'revision_conflict'
    assert api(a_path + '/live', body={'expected_revision': marker['revision']}, expect=409)['code'] == 'live_stale_copy'
    still_old = api(live + '/timeline')
    assert still_old['status']['base_revision'] == a['revision']
    assert not any(pin['name'] == 'Original only' for pin in still_old['sequence']['markers'])

    # An open native editor can save its copy, but Save As / project switches detach from CutBot.
    other = native.copy.with_name('other.fcproj')
    native.engine('file.saveAs', path=str(other))
    assert api(live + '/frame', expect=409)['code'] == 'live_switched'
    assert transport('play', expect=409)['code'] == 'live_switched'
    native.close()
    for _ in range(30):
        if not Path(f'/proc/{native.pid}').exists():
            break
        time.sleep(0.1)
    assert api(live + '/frame', expect=409)['code'] == 'live_closed'
    _, other_native, _ = start(b)
    core.stdin.close()
    assert core.wait(timeout=16) == 0
    assert other_native.engine('project.inspect')['path'] == str(other_native.copy), 'CutBot close must leave the editor alone'


if __name__ == '__main__':
    assert Path('/proc/self').exists() and (os.environ.get('DISPLAY') or os.environ.get('WAYLAND_DISPLAY')), 'Run this on a Linux desktop with FilmCraft installed'
    cache = ROOT / '.cache'
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='verify-filmcraft-live-', dir=cache) as tmp:
        natives = []
        key = secrets.token_hex(32)
        env = {**os.environ, 'CUTBOT_ROOT': str(ROOT), 'CUTBOT_DATA_DIR': str(Path(tmp) / 'data')}
        with subprocess.Popen([BINARY, 'serve-desktop'], cwd=ROOT, env=env, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as core:
            try:
                core.stdin.write(key + '\n')
                core.stdin.flush()
                with selectors.DefaultSelector() as selector:
                    selector.register(core.stdout, selectors.EVENT_READ)
                    assert selector.select(timeout=20), 'Timed out waiting for the desktop core'
                    ready = core.stdout.readline().split()
                assert len(ready) == 2 and ready[0] == 'CUTBOT_DESKTOP_READY', 'Desktop core did not start'
                verify(core, f'http://127.0.0.1:{int(ready[1])}', key, natives)
            finally:
                if not core.stdin.closed:
                    core.stdin.close()
                for native in natives:
                    native.close()
                try:
                    core.wait(timeout=16)
                except subprocess.TimeoutExpired:
                    core.terminate()
    print('FilmCraft live session verified: authorization, identity, frame snap, selection, unsaved pixels, copy-only save, playback, disconnect.')
