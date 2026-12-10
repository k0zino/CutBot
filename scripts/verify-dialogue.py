#!/usr/bin/env python3
"""Offline dialogue regression. Real FilmCraft and FFmpeg, no model Provider."""
import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import runpy
import socket
import subprocess as sp
import tempfile
import time
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
helpers = runpy.run_path(str(ROOT / 'scripts/verify-rough-cut.py'))
Mcp = runpy.run_path(str(ROOT / 'scripts/verify-mcp.py'))['Mcp']
T = helpers['TICKS_PER_FRAME']


def fixture(work):
    path = work / 'voice.mp4'
    sp.run(['ffmpeg', '-v', 'error', '-nostdin',
            '-f', 'lavfi', '-i', 'testsrc2=size=480x270:rate=30:duration=6',
            '-f', 'lavfi', '-i', "flite=text='Welcome to CutBot.':voice=slt",
            '-f', 'lavfi', '-i', "flite=text='Maya found twelve diamonds.':voice=slt",
            '-filter_complex', '[1:a]apad,atrim=end=3[a];[2:a]apad,atrim=end=3[b];[a][b]concat=n=2:v=0:a=1[voice]',
            '-map', '0:v', '-map', '[voice]', '-c:v', 'libx264', '-pix_fmt', 'yuv420p',
            '-c:a', 'aac', '-ar', '48000', str(path)], check=True)
    return path


def pictures(file):
    raw = sp.check_output(['ffmpeg','-v','error','-i',str(file),'-an','-vf','scale=48:27,format=gray',
                           '-f','rawvideo','pipe:1'])
    n = 48 * 27
    return [raw[i:i+n] for i in range(0,len(raw),n)]


def verify(work, origin, whisper, ui, desktop):
    def req(*args, **kwargs):
        return helpers['request'](origin, *args, **kwargs)

    cli = req('/api/health')['filmcraft']['path']
    project = req('/api/projects', {'name':'口播验收'}, status=201)['id']
    base = f'/api/projects/{project}'
    video = fixture(work)
    role = json.loads(sp.check_output(['curl','-fsS','-F',f'file=@{video}',origin+base+'/media']))['role']
    url = base + '/dialogue'
    req(url, dict(action='seed',role=role,expected_revision=2))
    req(url, dict(action='seed',role=role,expected_revision=2), status=409)
    p = req(f'/api/bootstrap?project_id={project}')['project']
    assert p['id'] == project and p['status'] == 'ready'
    native = Path(p['native']['filmcraft']['path'])
    files = [native.parent / name for name in ['timeline.fcproj', 'preview.png', 'final.mp4']]
    revision = p['revision']

    def post(action, status=200, **params):
        return req(url, {'action': action, 'expected_revision': revision, **params}, status=status)

    def status():
        return req(url + '?expected_revision=' + str(revision))

    def snapshot():
        return tuple(hashlib.sha256(f.read_bytes()).hexdigest() for f in files)

    def native_cmd(*args):
        return json.loads(sp.check_output([cli, '--project', str(native), *args]))

    def edit(command, **params):
        return native_cmd('--save', 'exec', command, json.dumps(params))

    if whisper:
        private = post('prepare', transcribe=True, import_captions=True, share=False)
        assert private['whisper_model'] and private['cues']
        seg = max(private['pauses'], key=lambda r: r['end_frame'] - r['start_frame'])
        start = (seg['start_frame'] + seg['end_frame']) // 2
        rendered = post('propose', task_id=private['id'], start_frame=start, end_frame=start+3)['preview']
        before = snapshot()
        args = dict(preview_id=rendered['id'], confirmed=True, confirm_native_closed=True)
        revision = post('apply', **args, accept_warnings=True)['revision']
        assert native_cmd('exec', 'captions.list')['tracks'][0]['captions'][0]['text'] == private['cues'][0]['text']
        revision = post('undo', **args)['revision']
        assert snapshot() == before

    # Original is closed. Add an overlapping music cue and native captions through
    # the engine only, then publish a fresh baseline before preparing the task.
    bgm = work / 'music.wav'
    sp.run(['ffmpeg','-v','error','-f','lavfi','-i','sine=frequency=220:duration=4',str(bgm)], check=True)
    item = native_cmd('--save', 'import', str(bgm))['items'][0]
    edit('timeline.place', item=item, track='A2', video=False, time=0, duration=120*T)
    edit('captions.newTrack', name='Dialogue')
    for text, start in [('Welcome to CutBot.', 0), ('Maya found twelve diamonds.', 90)]:
        edit('captions.add', track='C1', text=text, time=start*T, durationSeconds=2)
    with closing(Mcp(work/'data')) as agent:
        def call(name, **kw):
            return agent.call(name, {'project_id':project, 'expected_revision':revision, **kw})
        revision = call('refresh_timeline_outputs')['structuredContent']['revision']
        music = native_cmd('inspect', 'sequence')['audio'][1]
        before = snapshot()
        if ui:
            print(origin, flush=True)
            input('Isolated UI sample ready. Press Enter to finish. ')
            return
        original_frames = pictures(files[2])
        t = post('prepare', transcribe=False, import_captions=False, share=True)
        assert t['max_remove'] == 60 and t['protected'] == ['A2']
        assert any(span['start_frame'] <= 65 and span['end_frame'] >= 80 for span in t['pauses']), t
        assert max(t['waveform']) > 0 and t['protected_lanes']['A2'] == [dict(start_frame=0,end_frame=120)]
        shared = {k:v for k,v in t.items() if k not in ('waveform','protected_lanes')}
        assert call('get_dialogue_task', task_id=t['id'])['structuredContent'] == shared
        params = dict(task_id=t['id'], start_frame=65, end_frame=80)
        for bad in [dict(task_id=str(uuid4())), dict(start_frame=0), dict(expected_revision=999), dict(confirmed=True)]:
            assert call('propose_dialogue_cut', **{**params, **bad})['isError']
        reply = call('propose_dialogue_cut', **params)
        assert not reply['isError'], reply
        v = reply['structuredContent']['preview']
        assert v['actor'] == 'ai' and v['quality']['decoded_frames'] == 165 and not v['quality']['black']
        assert v['after_cues'][1]['span']['start_frame'] == 75
        assert call('propose_dialogue_cut', **params)['structuredContent']['preview'] == v
        assert snapshot() == before and status()['task']['preview'] == v
        movie = req(f"{url}/movie/{v['id']}?expected_revision={revision}", decode=False)
        confirm = dict(preview_id=v['id'], confirmed=True, confirm_native_closed=True, accept_warnings=True)
        for bad in [dict(confirmed=False), dict(confirm_native_closed=False), dict(expected_revision=1),dict(preview_id=str(uuid4()))]:
            post('apply', status=409, **{**confirm, **bad})
        if v['warnings']:
            post('apply', status=400, **{**confirm,'accept_warnings':False})
        for path in [bgm, files[1], native.parent / ('.dialogue-preview-' + v['id']) / 'final.mp4']:
            original = path.read_bytes()
            path.write_bytes(original + b'changed')
            post('apply', status=409, **confirm)
            path.write_bytes(original)
        assert snapshot() == before
        applied = post('apply', **confirm)
        assert post('apply', **confirm)['replayed']
        revision = applied['revision']
        first = snapshot()
        assert files[2].read_bytes() == movie
        expected = original_frames[:65] + original_frames[80:]
        output = pictures(files[2])
        assert len(output) == len(expected) == 165
        # H.264 re-encoding is lossy. Compare every frame after spatial downsampling.
        for index, (actual, wanted) in enumerate(zip(output, expected)):
            error = sum(abs(a-b) for a,b in zip(actual,wanted)) / len(wanted)
            assert error < 3, (index, error)
        seq = native_cmd('inspect', 'sequence')
        assert seq['durationFrames'] == 165 and seq['audio'][1] == music
        assert [(c['startFrame'],c['endFrame']) for c in seq['video'][0]['items']] == [(0,65),(65,165)]
        assert b'00:00:02,500' in req(f'{url}/captions?expected_revision={revision}', decode=False)

        # Shorten the same pause again across the new pair boundary.
        t = post('prepare', transcribe=False, import_captions=False, share=False)
        assert call('get_dialogue_task', task_id=t['id'])['isError']
        post('propose',status=400,task_id=t['id'],start_frame=0,end_frame=60)
        second = post('propose',task_id=t['id'],start_frame=63,end_frame=68)['preview']
        revision = post('apply',**{**confirm,'preview_id':second['id']})['revision']
        assert native_cmd('inspect','sequence')['audio'][1] == music
        assert native_cmd('exec','captions.list')['tracks'][0]['captions'][1]['start'] == 70*T
        for identity, expected in [(second['id'],first),(v['id'],before)]:
            assert status()['undo']['preview_id'] == identity
            undo = dict(preview_id=identity,confirmed=True,confirm_native_closed=True)
            applied = post('undo', **undo)
            assert post('undo', **undo)['replayed']
            revision = applied['revision']
            assert snapshot() == expected
        assert not status()['undo']
        log = [json.loads(line) for line in (native.parent/'operations.jsonl').read_text().splitlines()]
        assert [op['actor'] for op in log[-4:]] == ['ai','human','human','human']
        if desktop:
            sp.run(['node', 'scripts/verify-dialogue-ui.cjs', str(work)], cwd=ROOT, check=True, timeout=150)
            assert snapshot() == before
        print(json.dumps(dict(passed=True, desktop=desktop, whisper=whisper, frames=[180,165,160,165,180], protected='A2')))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--whisper',action='store_true',help='Also exercise local ASR and subtitle creation')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--desktop',action='store_true',help='Exercise Electron UI with locally installed playwright-core')
    mode.add_argument('--ui',action='store_true',help='Keep a disposable spoken sample open for manual UI testing')
    opts = parser.parse_args()
    (ROOT/'.cache').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT/'.cache',prefix='dialogue-') as tmp, socket.socket() as sock:
        work = Path(tmp)
        sock.bind(('127.0.0.1',0))
        port = sock.getsockname()[1]
        sock.close()
        origin = f'http://127.0.0.1:{port}'
        env = {**os.environ,'CUTBOT_ROOT':str(ROOT),'CUTBOT_DATA_DIR':str(work/'data'),
               'CUTBOT_PROVIDERS_CONFIG':str(work/'providers.toml')}
        with sp.Popen([helpers['BINARY'],'serve','--port',str(port)],cwd=ROOT,env=env,stdout=sp.DEVNULL) as server:
            try:
                for _ in range(100):
                    try:
                        helpers['request'](origin,'/api/health')
                        break
                    except OSError:
                        time.sleep(.1)
                verify(work,origin,opts.whisper,opts.ui,opts.desktop)
            finally:
                server.terminate()
                server.wait(timeout=10)


if __name__ == '__main__':
    main()
