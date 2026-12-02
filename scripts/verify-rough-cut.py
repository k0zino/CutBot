#!/usr/bin/env python3
"""Run the upload, visual decision, approval, native readback and export path."""

import argparse
import base64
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


def begin(base, sources, provider, brief=BRIEF):
    args = ['curl', '-sS', '-w', '\n%{http_code}', '--max-time', '300',
            '-F', 'name=CutBot 粗剪验收', '-F', f'brief={brief}']
    if provider:
        args += ['-F', f'provider={provider}']
    for source in sources:
        args += ['-F', f'clips=@{source};type=video/mp4']
    completed = subprocess.run([*args, base + '/api/rough-cuts'], check=True, capture_output=True, timeout=305)
    raw, status = completed.stdout.rsplit(b'\n', 1)
    assert status == b'200', (status, raw[:650])
    return json.loads(raw)


class DecisionFixture(BaseHTTPRequestHandler):
    calls = 0

    def do_POST(self):
        try:
            choice = self.check_request()
            body = json.dumps({
                'answers': {'edit': {'type': 'choice', 'choice': choice}},
                'usage': {'input_tokens': 37, 'output_tokens': 2},
            }).encode()
            self.send_response(200)
        except (AssertionError, KeyError, ValueError) as error:
            body = json.dumps({'error': str(error)}).encode()
            self.send_response(400)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def check_request(self):
        type(self).calls += 1
        assert self.path == '/systemone/v1/systemone'
        assert self.headers['Authorization'] == 'Bearer fixture-only'
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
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


def confirm(base, run, work, *, live=False):
    endpoint = f'/api/rough-cuts/{run["run_id"]}'
    assert run['status'] == 'pending_confirmation' and run['actor'] == 'ai'
    assert request(base, endpoint) == run
    assert request(base, '/api/bootstrap')['project'] is None
    payload = {'expected_revision': run['expected_revision'], 'confirmed': True}
    assert request(base, endpoint + '/apply', {**payload, 'confirmed': False}, status=409)['code'] == 'rough_cut_confirmation_required'
    assert request(base, endpoint + '/apply', {**payload, 'expected_revision': 999}, status=409)['code'] == 'revision_conflict'
    assert request(base, '/api/bootstrap')['project'] is None

    # Detect a post-approval source substitution without handing it to FilmCraft.
    source = work / 'data' / 'rough-cut-plans' / run['run_id'] / 'source-1.mp4'
    if not live:
        copy = source.read_bytes()
        source.write_bytes(copy + b'changed')
        assert request(base, endpoint + '/apply', payload, status=409)['code'] == 'rough_cut_source_changed'
        assert request(base, '/api/bootstrap')['project'] is None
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
    assert colors == ['blue', 'red']
    return movie, project


def verify(work, live, output):
    sources = fixtures(work)
    env = {**os.environ, 'CUTBOT_ROOT': str(ROOT), 'CUTBOT_DATA_DIR': str(work / 'data'),
           'CUTBOT_PROVIDERS_CONFIG': str(work / 'providers.toml')}
    fixture = None
    if live:
        assert env.get('OPENCODE_GO_API_KEY'), 'configure the OpenCode Go SecretRef first'
    else:
        fixture = ThreadingHTTPServer(('127.0.0.1', 0), DecisionFixture)
        threading.Thread(target=fixture.serve_forever, daemon=True).start()
        env['OPENCODE_GO_API_KEY'] = 'fixture-only'
        env_path = Path(env['CUTBOT_PROVIDERS_CONFIG'])
        env_path.write_text(f"""[[providers]]
id = "opencode-go"
protocol = "opencode-go-decision"
base_url = "http://127.0.0.1:{fixture.server_port}/systemone/v1"
default_model = "gemini-decision-1"
api_key = {{ env = "OPENCODE_GO_API_KEY" }}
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
                    external = begin(origin, sources, '')
                    assert external['status'] == 'awaiting_proposal' and DecisionFixture.calls == 0
                    endpoint = f'/api/rough-cuts/{external["run_id"]}'
                    frame = external['sources'][0]['sample_frames'][0]
                    assert request(origin, f'{endpoint}/samples/1/{frame}', decode=False).startswith(b'\xff\xd8')
                    request(origin, f'{endpoint}/samples/1/-1', status=404)
                    invalid = {'expected_revision': 1, 'clips': [{'source': 4, 'in_frame': 0, 'out_frame': 1}]}
                    assert request(origin, endpoint + '/proposal', invalid, status=422)['code'] == 'rough_cut_invalid_plan'
                    proposal = {'expected_revision': 1, 'clips': [{'source': 1, 'in_frame': 12, 'out_frame': 60}]}
                    proposed = request(origin, endpoint + '/proposal', proposal)
                    assert proposed['status'] == 'pending_confirmation' and proposed['planner']['kind'] == 'external_agent'
                    assert request(origin, endpoint + '/proposal', proposal) == proposed
                    assert request(origin, endpoint + '/proposal', {**proposal, 'clips': []}, status=409)['code'] == 'rough_cut_already_planned'
                run = begin(origin, sources, 'opencode-go')
                assert run['planner']['provider'] == 'opencode-go'
                if not live:
                    assert DecisionFixture.calls == 1 and run['planner']['usage']['input_tokens'] == 37
                    assert [clip['source'] for clip in run['clips']] == [3, 1]
                movie, project = confirm(origin, run, work, live=live)
                if not live:
                    verify_short_shot(origin, work)
                    assert DecisionFixture.calls == 2
                if output:
                    output.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(movie, output)
                print(json.dumps({'pass': True, 'live': live, 'model': run['planner']['model'],
                                  'usage': run['planner']['usage'], 'sources': [clip['source'] for clip in run['clips']],
                                  'frames': run['duration_frames'], 'project_id': project['id'],
                                  'short_shot_and_frame_review': not live,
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
    options = parser.parse_args()
    cache = ROOT / '.cache'
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='rough-cut-', dir=cache) as work:
        verify(Path(work), options.opencode_go, options.output)


if __name__ == '__main__':
    main()
