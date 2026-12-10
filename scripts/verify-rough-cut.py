#!/usr/bin/env python3
"""Run the upload, visual decision, approval, native readback and export path."""

import argparse
import base64
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import threading
import time
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / 'target/debug' / ('cutbot-harness.exe' if os.name == 'nt' else 'cutbot-harness')
BRIEF = '根据样帧颜色选材。先播放蓝色画面，再播放红色画面，完全省略绿色。两段均保留各自的中段。'
SHORT_BRIEF = '找到蓝色视频里短暂出现的红色画面。'
DIALOGUE_BRIEF = '根据对白选择片段。'
INVALID_REVIEW_BRIEF = '复看越界检查'
PROTECTED_BRIEF = '必须保留原话：测试音。'
OUTPUT = dict(width=480, height=270, framing="fit", reason="按主素材尺寸保留完整镜头")
TICKS_PER_FRAME = 254_016_000_000 // 30


def request(base, endpoint, payload=None, *, status=200, decode=True):
    options = {} if payload is None else {
        'data': json.dumps(payload).encode(), 'headers': {'Content-Type': 'application/json'},
    }
    try:
        response = urlopen(Request(base + endpoint, **options), timeout=330)
    except HTTPError as error:
        response = error
    with response:
        body = response.read()
        assert response.status == status, (endpoint, response.status, body[:650])
        return json.loads(body) if decode else body


def fixtures(work):
    result = []
    for index, (color, tone) in enumerate([('red', 440), ('green', 550), ('blue', 660)], start=1):
        path = work / f'clip-{index}.mp4'
        subprocess.run([
            os.environ.get('FFMPEG', 'ffmpeg'), '-nostdin', '-loglevel', 'error', '-y',
            '-f', 'lavfi', '-i', f'color={color}:size=480x270:rate=30:duration=3',
            '-f', 'lavfi', '-i', f'sine=frequency={tone}:sample_rate=48000:duration=3',
            '-vf', f'drawbox=x={40 * index}:y=105:w=66:h=60:color=white:t=fill',
            '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-shortest', str(path),
        ], check=True, timeout=25)
        result.append(path)
    return result


def begin(base, sources, provider, brief=BRIEF, *, dialogue=False, status=200, selection=None, skills=None, target=None, fields=None):
    args = ['curl', '-sS', '-w', '\n%{http_code}', '--max-time', '300',
            '-F', 'name=CutBot 粗剪验收', '-F', f'brief={brief}']
    for k,v in (fields or {}).items():
        args += ['--form-string', f'{k}={v}']
    if target:
        args += ["--form-string", "output_size=" + target]
    if provider:
        args += ['-F', f'provider={provider}']
    if dialogue:
        args += ['-F', 'include_dialogue=yes']
    if selection:
        args += ['--form-string', 'bin=' + json.dumps(selection)]
    if skills:
        args += ['--form-string', 'skills=' + json.dumps(skills)]
    for source in sources:
        args += ['-F', f'clips=@{source};type=video/mp4']
    completed = subprocess.run([*args, base + '/api/rough-cuts'], check=True, capture_output=True, timeout=305)
    raw, response_status = completed.stdout.rsplit(b'\n', 1)
    assert int(response_status) == status, (response_status, raw[:650])
    return json.loads(raw)


def verify_assistant(base, root, role):
    endpoint = root + '/assistant'
    payload = {'expected_revision': 3, 'history_revision': 0, 'provider': 'fixture-planner',
               'action': 'footage', 'text': '日落时分'}
    assert request(base, endpoint) == {'revision': 0, 'turns': []}
    assert request(base, endpoint, {**payload, 'provider': 'opencode-go'}, status=400)['code'] == 'assistant_input'
    assert request(base, endpoint, {**payload, 'expected_revision': 2}, status=409)['code'] == 'revision_conflict'
    plan = request(base, endpoint, payload)
    assert plan['turns'][0]['reply'].endswith('晚霞')
    assert request(base, endpoint, payload, status=409)['code'] == 'assistant_stale'
    assert request(base, endpoint) == plan
    chat = request(base, endpoint, {**payload, 'history_revision': 1, 'action': 'chat',
                                    'thumbnail': role, 'text': '用红色开场'})
    assert chat['turns'][-1]['thumbnail'] == role and chat['turns'][-1]['actor'] == 'ai'
    summary = request(base, endpoint, {**payload, 'history_revision': 2, 'action': 'skill', 'text': ''})
    assert summary['turns'][-1]['reply'] == '红色开场\n先选红色画面'
    assert request(base, '/api/prompts') == []
    saved = request(base, '/api/prompts', {'purpose': 'skill', 'title': '颜色', 'body': '先选红色画面'})
    request(base, '/api/prompts', {'purpose': 'skill', 'title': '私人技能', 'body': '未选内容'})
    other = request(base, '/api/projects', {'name': '新片'}, status=201)
    assert not request(base, f'/api/projects/{other["id"]}/assistant')['turns']
    refs = [{'id': saved['id'], 'revision': saved['revision']}]
    args = {**payload, 'history_revision': 3, 'action': 'brief', 'text': ''}
    assert request(base, endpoint, {**args, 'skills': refs * 2}, status=400)['code'] == 'skill_selection'
    assert request(base, endpoint, {**args, 'skills': [{**refs[0], 'revision': 2}]},
                   status=409)['code'] == 'prompt_conflict'
    brief = request(base, endpoint, {**args, 'skills': refs})
    assert brief['turns'][-1]['skills'] == refs and ModelFixture.assistant_calls == 4
    return saved, refs, brief['turns'][-1]['reply']


def verify_project_bin(base, work, video):
    project_id = request(base, '/api/projects', {'name': 'CutBot 粗剪验收'}, status=201)['id']
    root = f'/api/projects/{project_id}'

    def upload(path):
        result = subprocess.check_output(['curl', '-fsS', '-F', f'file=@{path}', base + root + '/media'])
        return json.loads(result)['role']

    role = upload(video)
    assert upload(video) == role
    selection = {'project_id': project_id, 'expected_revision': 2, 'roles': [role]}
    stale = begin(base, [], '', selection=selection)
    proposal = {'expected_revision': 2, 'output': OUTPUT, 'clips': [{'source': 1, 'in_frame': 0, 'out_frame': 30}]}
    request(base, f'/api/rough-cuts/{stale["run_id"]}/proposal', proposal)

    image = work / 'frame.jpg'
    subprocess.run([os.environ.get('FFMPEG', 'ffmpeg'), '-v', 'error', '-i', str(video),
                    '-frames:v', '1', str(image)], check=True)
    still = upload(image)
    for asset in (role, still):
        assert request(base, root + '/thumbnail/' + asset, decode=False).startswith(b'\x89PNG')
    payload = {'expected_revision': 2, 'confirmed': True}
    conflict = request(base, f'/api/rough-cuts/{stale["run_id"]}/apply', payload, status=409)
    assert conflict['code'] == 'revision_conflict'
    selection['expected_revision'] = proposal['expected_revision'] = payload['expected_revision'] = 3
    saved, refs, brief = verify_assistant(base, root, role)
    run = begin(base, [], 'fixture-planner', brief, selection=selection, skills=refs)
    assert run['skills'] == [saved]
    endpoint = f'/api/rough-cuts/{run["run_id"]}'
    assert run['clips'] == proposal['clips']
    result = request(base, endpoint + '/apply', payload)
    assert result['id'] == project_id and result['revision'] == 4 and result['status'] == 'ready'
    assert request(base, endpoint + '/apply', payload) == result
    assert request(base, endpoint)['status'] == 'verified'
    assert request(base, root + '/artifact/' + still, decode=False) == image.read_bytes()
    workspace = request(base, '/api/bootstrap?project_id=' + project_id)
    assert workspace['operations'][-1]['payload']['skills'] == [saved]
    assert request(base, root + '/assistant')['revision'] == 4
    audit = request(base, root + '/cut-review', dict(expected_revision=4,provider='fixture-planner',
                    focus='画面能否铺满方屏'))
    assert audit['status']=='pending_confirmation' and audit['output']['height']==480
    assert audit['review']['original']['output']['height']==270 and audit['planner']['kind']=='provider'
    assert request(base,root + '/cut-review') == audit
    assert request(base, root + '/pending-cut?external=false') is None
    assert [op['kind'] for op in workspace['operations']] == ['project.create', 'media.import', 'media.import', 'project.rough_cut']
    assert {role, still} <= {item['role'] for item in workspace['project']['artifacts']}
    revised = request(base, f'/api/rough-cuts/{audit["run_id"]}/apply',
                      dict(expected_revision=audit['expected_revision'], execution_mode='unattended'))
    assert revised['id'] != project_id and revised['status'] == 'ready'
    assert request(base, '/api/bootstrap?project_id=' + project_id)['project'] == result
    receipt = request(base, '/api/bootstrap?project_id=' + revised['id'])['operations'][-1]['payload']
    assert receipt['parent']['project_id'] == project_id and receipt['quality']['unchanged'] == ['audio']


class ModelFixture(BaseHTTPRequestHandler):
    calls = 0
    planner_calls = 0
    assistant_calls = 0
    truncated_calls = 0

    def do_POST(self):
        try:
            request_body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            if self.path == '/planner/v1/chat/completions' and '截断测试' in json.dumps(request_body, ensure_ascii=False):
                type(self).truncated_calls += 1
                assert request_body['max_tokens'] == 4096
                response = {'choices': [{'message': {'content': 'LOOK 1:15'}, 'finish_reason': 'length'}]}
            elif self.path == '/planner/v1/chat/completions':
                reply = self.plan_reply(request_body)
                response = {'choices': [{'message': {'content': reply}}],
                            'usage': {'prompt_tokens': 45, 'completion_tokens': 8}}
            else:
                choice = self.decision_choice(request_body)
                sizes = request_body['questions']['output']['criteria']
                assert all('×' in label for label in sizes.values())
                response = {'answers': {'edit': {'type': 'choice', 'choice': choice},
                                        'output': {'type': 'choice', 'choice': 'size_0'}},
                            'usage': {'input_tokens': 37, 'output_tokens': 2}}
            body = json.dumps(response).encode()
            self.send_response(200)
        except (AssertionError, KeyError, ValueError, StopIteration) as error:
            body = json.dumps({'error': str(error)}).encode()
            self.send_response(400)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def decision_choice(self, body):
        type(self).calls += 1
        assert self.path == '/systemone/v1/systemone'
        assert self.headers['Authorization'] == 'Bearer fixture-only'
        assert body['model'] == 'gemini-decision-1' and set(body) == {'model', 'state', 'questions'}
        images = [part for part in body['state'] if part['type'] == 'image_url']
        jpegs = []
        for image in images:
            prefix, encoded = image['image_url']['url'].split(',', 1)
            jpeg = base64.b64decode(encoded)
            assert prefix == 'data:image/jpeg;base64' and jpeg.startswith(b'\xff\xd8')
            jpegs.append(jpeg)
        question = body['questions']['edit']
        assert question['type'] == 'choice'
        if SHORT_BRIEF in body['state'][0]['text']:
            assert len(jpegs) == 4 and '素材 1' in question['criteria']['cut_0']
            description = next(part for part in body['state'] if '第 32 帧' in part.get('text', ''))
            assert '第 30 帧起至第 35 帧前' in description['text']
            assert jpeg_color(jpegs[1]) == 'red'
            return 'cut_0'
        assert len(jpegs) == 9 and BRIEF in body['state'][0]['text']
        assert '素材 3' in question['criteria']['cut_7']
        return 'cut_7'

    def plan_reply(self, body):
        assert body['model'] == 'fixture-vision' and 'tools' not in body and 'response_format' not in body
        messages = body['messages']
        raw = json.dumps(messages, ensure_ascii=False)
        assert '未选内容' not in raw
        if '核对主题是否清晰' in raw:
            assert '实际成片第 0 帧' in raw and '原素材 1' in raw and '画面能否铺满方屏' in raw
            assert 'data:image/jpeg;base64,' in raw and '480×270' in raw
            return json.dumps(dict(report=dict(summary='需要方屏',
                findings=[dict(frame=0,problem='当前是横屏',suggestion='方屏居中裁切')]),
                edit=dict(output=dict(width=480,height=480,framing='fill',reason='方屏播放'),
                          clips=[dict(source=1,in_frame=0,out_frame=30)],voice=None,music=[],titles=[])))
        if 'CutBot 剪辑助手' in messages[0]['content'][0]['text']:
            type(self).assistant_calls += 1
            turn = self.assistant_calls
            assert ('data:image/png;base64,' in raw) == (turn == 2)
            assert ('先选红色画面' in raw) == (turn == 4)
            if turn > 1:
                assert '日落时分' in raw
            return ['日落时分 | 红色的天空 | 晚霞', '可以用暖色', '红色开场\n先选红色画面', '剪一秒日落'][turn - 1]
        if '剪一秒日落' in raw:
            assert '先选红色画面' in raw and 'data:image/jpeg;base64,' in raw
            return '{"output":' + json.dumps(OUTPUT) + ',"clips":[{"source":1,"in_frame":0,"out_frame":30}]}'
        type(self).planner_calls += 1
        system, user = body['messages']
        instructions = system['content'][0]['text']
        content = user['content']
        if '检查局部' in content[0]['text']:
            if 'ZOOM' in instructions:
                return 'ZOOM {"source":1,"frames":[0,1],"detail":{"edge":960,"rect":[0,0,460,250]}}'
            assert '高清复看素材 1' in raw and 'delivery' in instructions
            return json.dumps(dict(output=OUTPUT,clips=[dict(source=1,in_frame=0,out_frame=30)],
                                    delivery=dict(duration_ms=1000)))
        if PROTECTED_BRIEF in content[0]['text']:
            clip = dict(source=1, in_frame=0, out_frame=30)
            return json.dumps(dict(output=OUTPUT, clips=[clip],
                                   delivery=dict(keep_voice=[dict(clip, quote='测试音')])))
        if '自动剪辑恢复验收' in content[0]['text']:
            assert 'data:image/jpeg;base64,' in raw
            return json.dumps(dict(output=OUTPUT, clips=[dict(source=1,in_frame=0,out_frame=30)]))
        if DIALOGUE_BRIEF in content[0]['text']:
            dialogue = content[1]['text']
            assert '素材 1 第 ' in dialogue and 'diamond' in dialogue.lower(), dialogue
            assert all(part['type'] in ('text', 'image_url') for part in content)
            return '{"output":' + json.dumps(OUTPUT) + ',"clips":[{"source":1,"in_frame":0,"out_frame":30}]}'
        assert all('本机听写' not in part.get('text', '') for part in content)
        if INVALID_REVIEW_BRIEF in content[0]['text']:
            return 'LOOK 1:90'
        if 'LOOK' in instructions:
            assert not any(part.get('text', '').startswith('复看素材') for part in content)
            return 'LOOK 1:29 1:30'
        for frame, color in [(29, 'blue'), (30, 'red')]:
            index = next(i for i, part in enumerate(content) if part.get('text') == f'复看素材 1 的第 {frame} 帧')
            data_url = content[index + 1]['image_url']['url']
            assert jpeg_color(base64.b64decode(data_url.split(',', 1)[1])) == color
        return '{"output":' + json.dumps(OUTPUT) + ',"clips":[{"source":1,"in_frame":30,"out_frame":35}]}'

    def log_message(self, *_args):
        pass


def jpeg_color(jpeg):
    pixel = subprocess.check_output([
        os.environ.get('FFMPEG', 'ffmpeg'), '-nostdin', '-v', 'error', '-i', 'pipe:0',
        '-vf', 'scale=1:1', '-frames:v', '1', '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-',
    ], input=jpeg, timeout=15)
    assert len(pixel) == 3
    channel = pixel.index(max(pixel))
    assert pixel[channel] > max(pixel[:channel] + pixel[channel + 1:]) + 70
    return ['red', 'green', 'blue'][channel]


def verify_short_shot(origin, work):
    source = work / 'short-shot.mp4'
    subprocess.run([
        os.environ.get('FFMPEG', 'ffmpeg'), '-nostdin', '-loglevel', 'error',
        '-f', 'lavfi', '-i', 'color=blue:size=480x270:rate=30:duration=3',
        '-vf', "drawbox=x=0:y=0:w=iw:h=ih:c=red:t=fill:enable='between(n,30,34)'",
        '-c:v', 'libx264', '-pix_fmt', 'yuv420p', str(source),
    ], check=True, timeout=25)
    external = begin(origin, [source], '', SHORT_BRIEF)
    assert external['status'] == 'awaiting_proposal'
    item, = external['sources']
    assert item['shots'] == [{'in_frame': 0, 'out_frame': 30}, {'in_frame': 30, 'out_frame': 35},
                             {'in_frame': 35, 'out_frame': 90}]
    assert item['sample_frames'] == [15, 32, 45, 75]
    endpoint = f'/api/rough-cuts/{external["run_id"]}'
    assert jpeg_color(request(origin, endpoint + '/samples/1/32', decode=False)) == 'red'
    request(origin, endpoint + '/samples/1/34', status=404)
    assert jpeg_color(request(origin, endpoint + '/frames/1/34', decode=False)) == 'red'
    assert jpeg_color(request(origin, endpoint + '/frames/1/35', decode=False)) == 'blue'
    for invalid in ['/frames/0/34', '/frames/2/34', '/frames/1/-1', '/frames/1/90']:
        assert request(origin, endpoint + invalid, status=404)['code'] == 'rough_cut_missing'
    imported = work / 'data' / 'rough-cut-plans' / external['run_id'] / 'source-1.mp4'
    with imported.open('ab') as file:
        file.write(b'changed')
    assert request(origin, endpoint + '/frames/1/33', status=409)['code'] == 'rough_cut_source_changed'

    model_run = begin(origin, [source], 'opencode-go', SHORT_BRIEF)
    assert model_run['status'] == 'pending_confirmation'
    assert model_run['sources'][0]['sample_frames'] == item['sample_frames']
    return source


def verify_free_planner(origin, work, source):
    rejected = begin(origin, [source], 'fixture-planner', INVALID_REVIEW_BRIEF, status=422)
    assert rejected['code'] == 'rough_cut_invalid_review' and ModelFixture.planner_calls == 1
    run = begin(origin, [source], 'fixture-planner', SHORT_BRIEF)
    assert ModelFixture.planner_calls == 3
    assert run['planner']['reviewed_frames'] == [{'source': 1, 'frame': 29}, {'source': 1, 'frame': 30}]
    assert run['planner']['usage'] == {'input_tokens': 90, 'output_tokens': 16}
    assert run['sources'][0]['sample_frames'] == [15, 29, 30, 32, 45, 75]
    endpoint = f'/api/rough-cuts/{run["run_id"]}'
    assert jpeg_color(request(origin, endpoint + '/samples/1/30', decode=False)) == 'red'
    assert run['clips'] == [{'source': 1, 'in_frame': 30, 'out_frame': 35}]
    confirm(origin, run, work, expected_colors=['red'])


def verify_dialogue(origin, work):
    video = work / 'dialogue.mp4'
    subprocess.run([
        os.environ.get('FFMPEG', 'ffmpeg'), '-nostdin', '-loglevel', 'error',
        '-f', 'lavfi', '-i', 'color=blue:size=480x270:rate=30:duration=5',
        '-f', 'lavfi', '-i', "flite=text='Welcome to CutBot. Maya found twelve diamonds.':voice=slt",
        '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-shortest', str(video),
    ], check=True, timeout=25)
    run = begin(origin, [video], 'fixture-planner', DIALOGUE_BRIEF, dialogue=True)
    assert run['status'] == 'pending_confirmation'
    assert run['planner']['usage'] == {'input_tokens': 45, 'output_tokens': 8}
    assert ModelFixture.planner_calls == 4
    directory = work / 'data' / 'rough-cut-plans' / run['run_id']
    assert not list(directory.glob('.dialogue-*'))
    assert 'diamond' not in (directory / 'plan.json').read_text(encoding='utf-8').lower()
    p=request(origin, '/api/rough-cuts/'+run['run_id']+'/apply', dict(expected_revision=1,confirmed=True))
    audit=request(origin, '/api/projects/'+p['id']+'/cut-review',dict(expected_revision=p['revision'],transcribe=True))
    def indexes():
        return {p:p.stat().st_mtime_ns for p in (work/'data'/'media-index-v1').glob('*.index')
                if b'diamond' in p.read_bytes().lower() and b'"transcription"' in p.read_bytes()}
    assert not indexes()
    for i in range(2):
        shared = begin(origin,[video],'',dialogue=True,fields={'cache_dialogue':'yes'})
        assert 'diamond' in shared['dialogue'].lower() and indexes()
        if i == 0:
            saved = indexes()
        else:
            assert indexes()==saved
    assert 'diamond' in audit['review']['dialogue'].lower()
    assert any('断句' in f['problem'] for f in audit['review']['local']), audit['review']['local']

    # Check the protected line in the exported mix, separately from the source
    # transcript. A deliberate level adjustment must not count as a lost line.
    endpoint = '/api/rough-cuts/' + shared['run_id']
    clip = dict(source=1, in_frame=0, out_frame=shared['sources'][0]['frames'])
    plan = request(origin, endpoint + '/proposal', dict(
        expected_revision=shared['expected_revision'], output=OUTPUT, clips=[clip],
        voice=[dict(clip, start_frame=0, gain_db=-10)],
        delivery=dict(keep_voice=[dict(clip, quote='Maya found twelve diamonds.')])
    ))
    assert request(origin, endpoint + '/audition/0', decode=False).startswith(b'RIFF')
    project = request(origin, endpoint + '/apply', dict(
        expected_revision=plan['expected_revision'], confirmed=True,
        delivery_key=plan['delivery_check']['key'], auditioned=True
    ))
    review = request(origin, '/api/projects/' + project['id'] + '/cut-review', dict(
        expected_revision=project['revision'], transcribe=True, cache_dialogue=True
    ))['review']
    mix = ' '.join(l for l in review['dialogue'].splitlines() if l.startswith('素材 0 第'))
    assert 'diamond' in mix.lower(), mix
    assert review['delivery_check']['voice_starts'] == [0]


def confirm(base, run, work, *, live=False, expected_colors=None):
    endpoint = f'/api/rough-cuts/{run["run_id"]}'
    assert run['status'] == 'pending_confirmation' and run['actor'] == 'ai'
    assert request(base, endpoint) == run
    previous_project = request(base, '/api/bootstrap')['project']
    payload = {'expected_revision': run['expected_revision'], 'confirmed': True}
    assert request(base, endpoint + '/apply', {**payload, 'confirmed': False}, status=409)['code'] == 'rough_cut_confirmation_required'
    assert request(base, endpoint + '/apply', {**payload, 'expected_revision': 999}, status=409)['code'] == 'revision_conflict'
    assert request(base, '/api/bootstrap')['project'] == previous_project

    # Detect a post-approval source substitution without handing it to FilmCraft.
    source = work / 'data' / 'rough-cut-plans' / run['run_id'] / 'source-1.mp4'
    if not live:
        copy = source.read_bytes()
        source.write_bytes(copy + b'changed')
        assert request(base, endpoint + '/apply', payload, status=409)['code'] == 'rough_cut_source_changed'
        assert request(base, '/api/bootstrap')['project'] == previous_project
        source.write_bytes(copy)

    project = request(base, endpoint + '/apply', payload)
    assert project['revision'] == 2 and project['id'] == run['run_id']
    assert project['status'] == 'ready' and project['duration_ticks'] == run['duration_frames'] * TICKS_PER_FRAME
    assert request(base, endpoint + '/apply', payload) == project
    assert request(base, endpoint)['status'] == 'verified'
    bootstrap = request(base, '/api/bootstrap')
    operation, = bootstrap['operations']
    assert operation['actor'] == 'ai' and operation['kind'] == 'project.rough_cut'
    assert operation['payload']['planner'] == run['planner'] and operation['payload']['confirmed_by'] == 'human'
    assert operation['payload']['execution_mode'] == 'confirm'
    sequence = request(base, f'/api/projects/{project["id"]}/inspect/filmcraft')['sequence']
    native_clips = sequence['video'][0]['items']
    assert sequence['durationFrames'] == run['duration_frames'] and len(native_clips) == len(run['clips'])
    assert len(sequence['audio'][0]['items']) == sum(run['sources'][clip['source'] - 1]['has_audio'] for clip in run['clips'])
    for clip, planned in zip(native_clips, run['clips']):
        assert clip['name'] == f'source-{planned["source"]}.mp4'
        assert clip['sourceIn'] == planned['in_frame'] * TICKS_PER_FRAME
        assert clip['sourceOut'] == planned['out_frame'] * TICKS_PER_FRAME
    movie = next(Path(item['path']) for item in project['artifacts'] if item['role'] == 'preview_video')
    probe = json.loads(subprocess.check_output([
        os.environ.get('FFPROBE', 'ffprobe'), '-v', 'error', '-show_streams', '-of', 'json', str(movie),
    ], timeout=15))
    picture = next(stream for stream in probe['streams'] if stream['codec_type'] == 'video')
    assert picture['codec_name'] == 'h264' and picture['avg_frame_rate'] == '30/1'
    assert (picture['width'],picture['height'])==(run['output']['width'],run['output']['height'])
    assert int(picture['nb_frames']) == run['duration_frames']
    assert any(stream['codec_name'] == 'aac' for stream in probe['streams'])
    colors = []
    position = 0
    for clip in run['clips']:
        length = clip['out_frame'] - clip['in_frame']
        pixel = subprocess.check_output([
            os.environ.get('FFMPEG', 'ffmpeg'), '-nostdin', '-v', 'error',
            '-ss', f'{(position + length // 2) / 30:.6f}', '-i', str(movie),
            '-vf', 'scale=1:1', '-frames:v', '1', '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-',
        ], timeout=15)
        channel = clip['source'] - 1
        assert len(pixel) == 3 and pixel[channel] > max(pixel[:channel] + pixel[channel + 1:]) + 70
        colors.append(['red', 'green', 'blue'][channel])
        position += length
    assert colors == (expected_colors or ['blue', 'red'])
    return movie, project


def verify_unattended(origin, source, run):
    endpoint = '/api/rough-cuts/' + run['run_id']
    payload = dict(expected_revision=run['expected_revision'], execution_mode='unattended')
    current = request(origin, '/api/bootstrap')['project']
    assert request(origin, endpoint) == run and request(origin, '/api/bootstrap')['project'] == current
    request(origin, endpoint + '/apply', dict(payload, expected_revision=999), status=409)
    request(origin, endpoint + '/apply', dict(payload, confirmed=True), status=400)
    calls = ModelFixture.planner_calls
    project = request(origin, endpoint + '/apply', payload)
    assert request(origin, endpoint + '/apply', payload) == project
    assert ModelFixture.planner_calls == calls and request(origin, endpoint)['status'] == 'verified'
    workspace = request(origin, '/api/bootstrap')
    receipt = workspace['operations'][-1]['payload']
    assert workspace['project'] == project and len(workspace['operations']) == 1
    assert receipt['execution_mode'] == 'unattended' and receipt['authorized_by'] == 'human'
    assert 'confirmed_by' not in receipt and not receipt['auditioned']
    assert receipt['delivery_check'] == run['delivery_check'] and receipt['quality']['decoded_frames'] == 30

    protected = begin(origin, [source], 'fixture-planner', PROTECTED_BRIEF, fields={'required_quote': '测试音'})
    endpoint = '/api/rough-cuts/' + protected['run_id']
    assert protected['delivery_check']['voice_starts'] == [0]
    stopped = request(origin, endpoint + '/apply',
                      dict(expected_revision=protected['expected_revision'], execution_mode='unattended'), status=409)
    assert stopped['code'] == 'rough_cut_unattended_blocked'
    assert request(origin, endpoint) == protected and request(origin, '/api/bootstrap')['project'] == project
    print('Plan-only, unattended Build, idempotent receipt and protected-dialogue stop passed', flush=True)


def verify_cut_task(origin, work, source, env):
    cli = request(origin, '/api/health')['filmcraft']['path']
    marker = work / 'fail-export'
    wrapper = work / 'test-filmcraft'
    wrapper.write_text(f'''#!/usr/bin/env python3
import os, sys
if any(arg in sys.argv[1:] for arg in ["export", "file.exportMedia"]) and os.path.exists({str(marker)!r}):
    sys.exit(1)
os.execv({cli!r}, [{cli!r}, *sys.argv[1:]])
''', encoding='utf-8')
    wrapper.chmod(0o755)
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        port = listener.getsockname()[1]
    base = f'http://127.0.0.1:{port}'
    task_env = {**env, 'CUTBOT_DATA_DIR': str(work/'task-data'), 'FILMCRAFT_CLI': str(wrapper)}

    @contextmanager
    def serve():
        with subprocess.Popen([BINARY, 'serve', '--port', str(port)], cwd=ROOT, env=task_env, stdout=subprocess.DEVNULL) as service:
            try:
                for _ in range(100):
                    try:
                        if request(base, '/api/health')['filmcraft']['path'] == str(wrapper):
                            break
                    except URLError:
                        time.sleep(.1)
                else:
                    raise AssertionError('Cut task fixture did not start')
                yield
            finally:
                service.terminate()
                service.wait(timeout=10)

    def wait_for(endpoint, end):
        start = time.monotonic()
        while time.monotonic() - start < 90:
            task = request(base, endpoint)
            if task['phase'] in end:
                return task
            time.sleep(.1)
        raise AssertionError(task)

    before = ModelFixture.planner_calls
    with serve():
        project = request(base, '/api/projects', {'name':'自动剪辑恢复验收'}, status=201)
        project_api = f'/api/projects/{project["id"]}'
        uploaded = subprocess.check_output(['curl','-fsS','-F',f'file=@{source}',base+project_api+'/media'])
        selection = dict(project_id=project['id'], expected_revision=project['revision']+1,
                         roles=[json.loads(uploaded)['role']])
        endpoint = project_api+'/cut-task'
        args = dict(action='cut', expected_revision=selection['expected_revision'],
                    fields=dict(bin=json.dumps(selection),provider='fixture-planner',name='自动剪辑恢复验收',brief='自动剪辑恢复验收'))
        request(base, endpoint, dict(args, expected_revision=999), status=409)
        marker.touch()
        task = request(base, endpoint, args, status=202)
        assert task['phase'] == 'analyzing'
        failed = wait_for(endpoint, {'failed', 'verified'})
        assert failed['phase'] == 'failed' and failed['has_plan'] and failed['retryable'], failed
        assert failed['run_id'] == task['run_id'] and ModelFixture.planner_calls == before+1
        plan = request(base, '/api/rough-cuts/'+task['run_id'])
        assert plan['status'] == 'pending_confirmation'
    marker.unlink()
    with serve():
        assert request(base, endpoint) == failed
        retry = dict(action='retry',run_id=task['run_id'])
        assert request(base, endpoint, retry, status=202)['phase'] == 'building'
        result = wait_for(endpoint, {'verified', 'failed'})
        assert result['phase'] == 'verified' and result['result_project'] == project['id'], result
        assert request(base, endpoint, retry, status=202) == result
        state = request(base, f'/api/bootstrap?project_id={project["id"]}')
        cuts = [op for op in state['operations'] if op['kind'] == 'project.rough_cut']
        assert len(cuts) == 1 and cuts[0]['payload']['run_id'] == task['run_id']
        assert cuts[0]['payload']['quality']['decoded_frames'] == 30 and ModelFixture.planner_calls == before+1
    print('Detached Plan → Build, restart after export failure and Build-only retry passed', flush=True)


def verify(work, live, output, dialogue=False):
    sources = fixtures(work)
    env = {**os.environ, 'CUTBOT_ROOT': str(ROOT), 'CUTBOT_DATA_DIR': str(work / 'data'),
           'CUTBOT_PROVIDERS_CONFIG': str(work / 'providers.toml')}
    fixture = None
    if live:
        assert env.get('OPENCODE_GO_API_KEY'), 'configure the OpenCode Go SecretRef first'
    else:
        fixture = ThreadingHTTPServer(('127.0.0.1', 0), ModelFixture)
        threading.Thread(target=fixture.serve_forever, daemon=True).start()
        env['OPENCODE_GO_API_KEY'] = 'fixture-only'
        env_path = Path(env['CUTBOT_PROVIDERS_CONFIG'])
        env_path.write_text(f"""[[providers]]
id = "opencode-go"
protocol = "opencode-go-decision"
base_url = "http://127.0.0.1:{fixture.server_port}/systemone/v1"
default_model = "gemini-decision-1"
api_key = {{ env = "OPENCODE_GO_API_KEY" }}

[[providers]]
id = "fixture-planner"
protocol = "openai-compatible"
base_url = "http://127.0.0.1:{fixture.server_port}/planner/v1"
default_model = "fixture-vision"
capabilities = {{ vision = true, structured_output = false, tool_calling = false }}
""", encoding='utf-8')
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        port = listener.getsockname()[1]
    origin = f'http://127.0.0.1:{port}'
    try:
        with subprocess.Popen([BINARY, 'serve', '--port', str(port)], cwd=ROOT, env=env, stdout=subprocess.DEVNULL) as service:
            try:
                for _ in range(100):
                    try:
                        request(origin, '/api/health')
                        break
                    except URLError:
                        if service.poll() is not None:
                            raise RuntimeError('CutBot exited at startup')
                        time.sleep(.1)
                else:
                    raise RuntimeError('CutBot did not start')
                if not live:
                    truncated = begin(origin, sources, 'fixture-planner', '截断测试', status=422)
                    assert truncated['code'] == 'rough_cut_truncated' and ModelFixture.truncated_calls == 1
                    external = begin(origin, sources, '')
                    assert external['status'] == 'awaiting_proposal' and ModelFixture.calls == 0
                    endpoint = f'/api/rough-cuts/{external["run_id"]}'
                    frame = external['sources'][0]['sample_frames'][0]
                    assert request(origin, f'{endpoint}/samples/1/{frame}', decode=False).startswith(b'\xff\xd8')
                    request(origin, f'{endpoint}/samples/1/-1', status=404)
                    invalid = {'expected_revision': 1, 'output': OUTPUT, 'clips': [{'source': 4, 'in_frame': 0, 'out_frame': 1}]}
                    assert request(origin, endpoint + '/proposal', invalid, status=422)['code'] == 'rough_cut_invalid_plan'
                    proposal = {'expected_revision': 1, 'output': OUTPUT, 'clips': [{'source': 1, 'in_frame': 12, 'out_frame': 60}]}
                    calls = [('get_rough_cut', {}), ('rough_cut_frame', {'source': 1, 'frame': frame}),
                             ('propose_rough_cut', proposal)]
                    messages = [json.dumps({'jsonrpc': '2.0', 'method': 'tools/call', 'id': n,
                                            'params': {'name': name, 'arguments': {'run_id': external['run_id'], **args}}})
                                for n, (name, args) in enumerate(calls)]
                    process = subprocess.run([BINARY, 'mcp'], input='\n'.join(messages) + '\n',
                                             env=env, capture_output=True, text=True, timeout=35, check=True)
                    context, image, reply = [json.loads(line)['result'] for line in process.stdout.splitlines()]
                    assert context['structuredContent']['brief'] == external['brief']
                    assert context['structuredContent']['sources'][0]['sample_frames'] == external['sources'][0]['sample_frames']
                    assert 'sha256' not in context['structuredContent']['sources'][0]
                    assert jpeg_color(base64.b64decode(image['content'][0]['data'])) == 'red'
                    proposed = reply['structuredContent']
                    assert proposed['status'] == 'pending_confirmation' and 'sources' not in proposed
                    full = request(origin, endpoint + '/proposal', proposal)
                    assert full['planner']['kind']=='external_agent' and full['duration_frames']==proposed['duration_frames']
                    denied = request(origin, endpoint + '/apply',
                                     dict(expected_revision=1, execution_mode='unattended'), status=409)
                    assert denied['code'] == 'rough_cut_unattended_blocked'
                    assert request(origin, endpoint + '/proposal', {**proposal, 'clips': []}, status=409)['code'] == 'rough_cut_already_planned'
                run = begin(origin, sources, 'opencode-go')
                assert run['planner']['provider'] == 'opencode-go'
                if not live:
                    assert ModelFixture.calls == 1 and run['planner']['usage']['input_tokens'] == 37
                    assert [clip['source'] for clip in run['clips']] == [3, 1]
                movie, project = confirm(origin, run, work, live=live)
                if not live:
                    short_source = verify_short_shot(origin, work)
                    assert ModelFixture.calls == 2
                    verify_free_planner(origin, work, short_source)
                    verify_project_bin(origin, work, sources[0])
                    if dialogue:
                        verify_dialogue(origin, work)
                    before = ModelFixture.planner_calls
                    zoom = begin(origin, sources[:1], 'fixture-planner', '检查局部，准确 1 秒',
                                 fields={'required': '{"duration_ms":1000}'})
                    assert ModelFixture.planner_calls==before+2 and zoom['delivery']['duration_ms']==1000
                    assert len(zoom['planner']['reviewed_frames'])==2 and zoom['delivery_check']['key']
                    verify_unattended(origin, sources[0], zoom)
                    if os.name != 'nt':
                        verify_cut_task(origin, work, sources[0], env)
                if output:
                    output.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(movie, output)
                print(json.dumps({'pass': True, 'live': live, 'model': run['planner']['model'],
                                  'usage': run['planner']['usage'], 'sources': [clip['source'] for clip in run['clips']],
                                  'frames': run['duration_frames'], 'project_id': project['id'],
                                  'short_shot_and_frame_review': not live,
                                  'model_requested_review': not live, 'local_dialogue': dialogue,
                                  'export': str(output) if output else None}, indent=2))
            finally:
                service.terminate()
                service.wait(timeout=10)
    finally:
        if fixture:
            fixture.shutdown()
            fixture.server_close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--opencode-go', action='store_true', help='send one explicit live Go decision request')
    parser.add_argument('--output', type=Path, help='copy the verified MP4 to this path')
    parser.add_argument('--dialogue', action='store_true', help='also exercise configured local Whisper via the mock planner')
    options = parser.parse_args()
    if options.dialogue and options.opencode_go:
        parser.error('--dialogue uses the local mock planner')
    cache = ROOT / '.cache'
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='rough-cut-', dir=cache) as work:
        verify(Path(work), options.opencode_go, options.output, options.dialogue)


if __name__ == '__main__':
    main()
