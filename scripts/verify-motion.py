#!/usr/bin/env python3
"""Verify an explicit motion choice in the actual native V3 slot, in disposable data."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parent.parent
TICKS = 254_016_000_000


def api(base, path, body=None, expect=200):
    options = {} if body is None else {'data': json.dumps(body).encode(), 'headers': {'Content-Type': 'application/json'}}
    try:
        response = urlopen(Request(base + path, **options), timeout=160)
    except HTTPError as error:
        response = error
    with response:
        result = json.load(response)
        assert response.status == expect, (path, response.status, result.get('error'))
        return result


def verify(base, want_cube):
    preset = 'minecraft-fast'
    defaults = {'preset_id': preset, 'title': 'CUTBOT', 'brief': 'Synthetic motion acceptance'}
    film = os.environ.get('FILMCRAFT_CLI') or ('filmcraft-cli' if shutil.which('filmcraft-cli') else 'filmcraft.cli')
    effect = os.environ.get('EFFECTCRAFT_CLI') or shutil.which('effectcraft-cli') or ROOT / '.runtime/effectcraft/bin/effectcraft-cli'

    def plan(scene):
        result = api(base, f'/api/motion/plan?preset_id={preset}&scene={scene}')
        assert (result['start_ticks'], result['end_ticks']) == (3 * TICKS, 6 * TICKS)
        return result

    def create(scene, choice, name, expect=200):
        return api(base, '/api/project/demo', {**defaults, 'name': name, 'motion': {'scene': scene, 'choice': choice}}, expect)

    def verify_highlight(project, provider, end):
        path = f'/api/projects/{project["id"]}'
        ops = api(base, f'/api/bootstrap?project_id={project["id"]}')['operations']
        receipt = ops[-1]['payload']['highlight']
        assert receipt['provider'] == provider and receipt['track'] == 'V3' and receipt['end_ticks'] == end
        view = api(base, path + '/inspect/filmcraft')['sequence']
        placed, = view['video'][2]['items']
        assert placed['clip'] == receipt['clip'] and placed['start'] == 3 * TICKS and placed['end'] == end
        assert view['durationFrames'] == 180
        assert json.loads(subprocess.check_output([film, '--project', project['native']['filmcraft']['path'], 'inspect', 'sequence'], timeout=15)) == view
        return path

    recipe = plan('recipe')
    assert recipe['candidate'] is None and recipe['reason']
    assert api(base, '/api/bootstrap')['project'] is None, 'Planning must not create a project'
    if want_cube:
        candidate = plan('resources')['candidate']
        assert candidate and candidate['id'] == 34 and candidate['default_assets'] == ['gold_ingot', 'diamond', 'iron_ingot']
        assert candidate['duration_ticks'] == 626_572_800_000
        stale = create('resources', {'engine': 'cute_cube', 'candidate': {**candidate, 'duration_ticks': 1}}, 'Stale choice', 409)
        assert stale['code'] == 'motion_plan_changed' and api(base, '/api/bootstrap')['project'] is None
        reused = create('resources', {'engine': 'cute_cube', 'candidate': candidate}, 'Confirmed free template')
        verify_highlight(reused, 'cutecube', 3 * TICKS + candidate['duration_ticks'])
        cube_movie, = [item for item in reused['artifacts'] if item['role'] == 'cutecube_animation']
        assert Path(cube_movie['path']).parent == Path(reused['native']['filmcraft']['path']).parent, 'Project must own its overlay'
        assert cube_movie['metadata']['frames'] == '74'
        assert not any(item['role'] == 'effectcraft_highlight' for item in reused['artifacts'])

    title = '合成前检查配方'
    edited = '先准备需要的材料'
    fallback = create('recipe', {'engine': 'effect_craft', 'text': title}, 'Editable highlight')
    path = verify_highlight(fallback, 'effectcraft', 6 * TICKS)
    native = fallback['native']['effectcraft']['path']
    highlight, = [item for item in fallback['artifacts'] if item['role'] == 'effectcraft_highlight']
    assert not any(item['role'] == 'cutecube_animation' for item in fallback['artifacts'])
    property_args = [effect, '--project', native, 'get', 'CutBot Highlight', 'Highlight', 'text/sourceText', '--json']
    assert json.loads(subprocess.check_output(property_args, timeout=15))['value'] == title
    original = hashlib.sha256(Path(highlight['path']).read_bytes()).digest()
    subprocess.run([effect, '--project', native, '--save', 'run', 'comp.open', '{"comp":"CutBot Highlight"}',
        'layer.setText', json.dumps({'layer': 'Highlight', 'text': edited}), '--json'], check=True, capture_output=True, timeout=30)
    assert json.loads(subprocess.check_output(property_args, timeout=15))['value'] == edited
    after = api(base, path + '/sync/effectcraft', {'expected_revision': fallback['revision']})
    assert after['revision'] == fallback['revision'] + 1
    movie = Path(highlight['path'])
    assert hashlib.sha256(movie.read_bytes()).digest() != original
    assert hashlib.sha256((movie.parent / 'history' / f'revision-{after["revision"]}' / movie.name).read_bytes()).digest() == original
    print('Motion strategy verified: explicit plan, native V3 placement, editable EffectCraft source and validated resync' + (', free CuteCube #34 with 74 frames.' if want_cube else '.'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cutecube', action='store_true', help='verify free template #34 against the isolated local CuteCube service')
    args = parser.parse_args()
    cache = ROOT / '.cache'
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='verify-motion-', dir=cache) as tmp, socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
        sock.close()
        base = f'http://127.0.0.1:{port}'
        env = {**os.environ, 'CUTBOT_ROOT': str(ROOT), 'CUTBOT_DATA_DIR': str(Path(tmp) / 'data')}
        if args.cutecube:
            env['CUTECUBE_MCP_URL'] = 'http://127.0.0.1:8791/mcp'
        else:
            env['CUTECUBE_MCP_URL'] = 'http://127.0.0.1:1/mcp'
        with subprocess.Popen([ROOT / 'target/debug/cutbot-harness', 'serve', '--port', str(port)], cwd=ROOT, env=env, stdout=subprocess.DEVNULL) as core:
            try:
                for _ in range(150):
                    try:
                        api(base, '/api/health')
                        break
                    except URLError:
                        assert core.poll() is None
                        time.sleep(0.1)
                else:
                    raise AssertionError('CutBot did not start')
                verify(base, args.cutecube)
            finally:
                core.terminate()
                core.wait(timeout=15)
