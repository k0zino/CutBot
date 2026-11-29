#!/usr/bin/env python3
"""Real native-engine acceptance for the CutBot rule-compiler demo."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from fractions import Fraction
from urllib.request import urlopen
from urllib.error import URLError

ROOT = Path(__file__).resolve().parent.parent
EXPECTED = {
    'minecraft-fast': {'frames': 180, 'rate': {'num': 30, 'den': 1}},
    'clean-explainer': {'frames': 180, 'rate': {'num': 30, 'den': 1}},
    'cinematic': {'frames': 144, 'rate': {'num': 24, 'den': 1}},
}


def run(args, **kwargs):
    return subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def run_json(args, **kwargs):
    return json.loads(run(args, stdout=subprocess.PIPE, **kwargs).stdout)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def probe_streams(ffprobe, path):
    return run_json([
        ffprobe, '-v', 'error', '-show_entries',
        'stream=codec_type,codec_name,nb_frames,avg_frame_rate,width,height,pix_fmt',
        '-of', 'json', path,
    ])['streams']


def verify_final(ffprobe, path, expected):
    streams = probe_streams(ffprobe, path)
    video = next(stream for stream in streams if stream['codec_type'] == 'video')
    assert video['codec_name'] == 'h264'
    assert (video['width'], video['height']) == (960, 540)
    assert Fraction(video['avg_frame_rate']) == Fraction(expected['rate']['num'], expected['rate']['den'])
    assert int(video['nb_frames']) == expected['frames'], (path, video)
    assert any(stream['codec_type'] == 'audio' and stream['codec_name'] == 'aac' for stream in streams)


def verify_alpha(ffprobe, path):
    video = next(stream for stream in probe_streams(ffprobe, path) if stream['codec_type'] == 'video')
    assert video['codec_name'] == 'prores' and video['pix_fmt'].startswith('yuva'), (path, video)
    return int(video['nb_frames'])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--cutecube', action='store_true', help='also exercise CuteCube MCP on the Minecraft preset')
    args = parser.parse_args()
    cargo = ['cargo', 'run', '--locked', '--quiet', '--']
    health = run_json([*cargo, 'doctor'], cwd=ROOT)
    for name in ('filmcraft', 'effectcraft', 'ffmpeg', 'ffprobe'):
        if not health[name]['available']:
            raise RuntimeError(f'{name} is unavailable ({health[name]["detail"]}). See docs/ENGINES.md.')
    filmcraft = health['filmcraft']['path']
    effectcraft = health['effectcraft']['path']
    ffprobe = health['ffprobe']['path']
    if args.cutecube and not os.environ.get('CUTECUBE_MCP_URL'):
        try:
            urlopen('http://127.0.0.1:8791/api/instance', timeout=2).read()
        except URLError as error:
            raise RuntimeError(
                'CuteCube is not running on 127.0.0.1:8791. Start it first with '
                './scripts/dev-cutecube.sh, or set CUTECUBE_MCP_URL for another endpoint.'
            ) from error
    run(['cargo', 'test', '--locked', '--quiet'], cwd=ROOT, stdout=subprocess.DEVNULL)
    results = []

    for preset, expected in EXPECTED.items():
        data = ROOT / '.cache' / 'acceptance' / preset
        env = os.environ.copy()
        env['CUTBOT_DATA_DIR'] = str(data)
        command = [*cargo, 'demo', '--preset', preset, '--name', f'Acceptance {preset}', '--title', 'CUTBOT']
        use_cutecube = args.cutecube and preset == 'minecraft-fast'
        if use_cutecube:
            command.append('--cutecube')
        manifest = run_json(command, cwd=ROOT, env=env)
        assert manifest['status'] == 'ready', manifest
        project = Path(manifest['native']['filmcraft']['path']).parent
        sequence = run_json([filmcraft, '--project', project / 'timeline.fcproj', 'inspect', 'sequence'], cwd=ROOT)
        clips = [item for track in sequence['video'] + sequence['audio'] for item in track['items']]
        assert sequence['durationFrames'] == expected['frames'], (preset, sequence['durationFrames'])
        assert sequence['settings']['frame_rate'] == expected['rate'], (preset, sequence['settings']['frame_rate'])
        assert len(clips) == (6 if use_cutecube else 5), (preset, len(clips))
        assert manifest['revision'] == 2
        assert len((project / 'operations.jsonl').read_text(encoding='utf-8').splitlines()) == 1
        assert json.loads((project / 'timeline.fcproj').read_bytes())['format'] == 'filmcraft.project'
        assert json.loads((project / 'title.ecproj').read_bytes())['schema'] >= 1
        verify_final(ffprobe, project / 'final.mp4', expected)
        assert verify_alpha(ffprobe, project / 'title-alpha.mov') == 4 * expected['rate']['num']
        if use_cutecube:
            artifact = next(item for item in manifest['artifacts'] if item['role'] == 'cutecube_animation')
            cuteclip = next(item for item in clips if item['name'].startswith('CuteCube-'))
            assert cuteclip['durationFrames'] == int(artifact['metadata']['frames']) == verify_alpha(ffprobe, artifact['path'])
        results.append({'preset': preset, 'project': manifest['id'], 'frames': expected['frames'], 'clips': len(clips), 'cutecube': use_cutecube})

        if preset == 'cinematic':
            movie_hash = digest(project / 'title-alpha.mov')
            preview_hash = digest(project / 'preview.png')
            run([effectcraft, '--project', project / 'title.ecproj', '--save', 'exec', 'layer.setText', '--params', '{"layer":"Title","text":"ROUNDTRIP"}', '--json'], cwd=ROOT, stdout=subprocess.DEVNULL)
            synced = run_json([
                *cargo, 'sync', '--project-id', manifest['id'], '--expected-revision', str(manifest['revision']),
            ], cwd=ROOT, env=env)
            assert synced['id'] == manifest['id'] and synced['revision'] == 3
            assert digest(project / 'title-alpha.mov') != movie_hash
            assert digest(project / 'preview.png') != preview_hash
            assert digest(project / 'history/revision-3/title-alpha.mov') == movie_hash
            verify_final(ffprobe, project / 'final.mp4', expected)
            lines = (project / 'operations.jsonl').read_text(encoding='utf-8').splitlines()
            operations = [json.loads(line) for line in lines]
            assert operations[-1]['kind'] == 'effectcraft.sync'
            results[-1]['roundtrip'] = True

    print(json.dumps({'pass': True, 'results': results}, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    try:
        main()
    except (subprocess.CalledProcessError, AssertionError, OSError, RuntimeError, KeyError, ValueError) as error:
        print(f'VERIFICATION FAILED: {error}', file=sys.stderr)
        sys.exit(1)
