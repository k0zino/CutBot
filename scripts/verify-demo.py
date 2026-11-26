#!/usr/bin/env python3
"""Real native-engine acceptance for the CutBot rule-compiler demo."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from urllib.request import urlopen
from urllib.error import URLError

ROOT = Path(__file__).resolve().parent.parent
EXPECTED = {
    'minecraft-fast': {'frames': 180, 'rate': {'num': 30, 'den': 1}},
    'clean-explainer': {'frames': 180, 'rate': {'num': 30, 'den': 1}},
    'cinematic': {'frames': 144, 'rate': {'num': 24, 'den': 1}},
}


def run(args, **kwargs):
    return subprocess.run([str(arg) for arg in args], check=True, text=True, **kwargs)


def executable(env_name, candidates, fallback=None):
    if os.environ.get(env_name):
        return os.environ[env_name]
    for candidate in candidates:
        if found := shutil.which(candidate):
            return found
    if fallback and fallback.is_file():
        return str(fallback)
    raise RuntimeError(f'{env_name} is not configured; tried {candidates}')


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--cutecube', action='store_true', help='also exercise CuteCube MCP on the Minecraft preset')
    args = parser.parse_args()
    filmcraft = executable('FILMCRAFT_CLI', ['filmcraft-cli', 'filmcraft.cli'])
    effectcraft = executable('EFFECTCRAFT_CLI', ['effectcraft-cli'], ROOT / '.runtime/effectcraft/bin/effectcraft-cli')
    ffprobe = executable('FFPROBE', ['ffprobe'])
    if args.cutecube and not os.environ.get('CUTECUBE_MCP_URL'):
        try:
            urlopen('http://127.0.0.1:8791/api/instance', timeout=2).read()
        except URLError as error:
            raise RuntimeError(
                'CuteCube is not running on 127.0.0.1:8791. Start it first with '
                './scripts/dev-cutecube.sh, or set CUTECUBE_MCP_URL for another endpoint.'
            ) from error
    run(['cargo', 'test', '--quiet'], cwd=ROOT, stdout=subprocess.DEVNULL)
    results = []

    for preset, expected in EXPECTED.items():
        data = ROOT / '.cache' / 'acceptance' / preset
        env = os.environ.copy()
        env['CUTBOT_DATA_DIR'] = str(data)
        command = ['cargo', 'run', '--quiet', '--', 'demo', '--preset', preset, '--name', f'Acceptance {preset}', '--title', 'CUTBOT']
        use_cutecube = args.cutecube and preset == 'minecraft-fast'
        if use_cutecube:
            command.append('--cutecube')
        completed = run(command, cwd=ROOT, env=env, capture_output=True)
        manifest = json.loads(completed.stdout)
        assert manifest['status'] == 'ready', manifest
        project = Path(manifest['native']['filmcraft']['path']).parent
        sequence = json.loads(run([filmcraft, '--project', project / 'timeline.fcproj', 'inspect', 'sequence'], capture_output=True).stdout)
        clips = [item for track in sequence['video'] + sequence['audio'] for item in track['items']]
        assert sequence['durationFrames'] == expected['frames'], (preset, sequence['durationFrames'])
        assert sequence['settings']['frame_rate'] == expected['rate'], (preset, sequence['settings']['frame_rate'])
        assert len(clips) == (6 if use_cutecube else 5), (preset, len(clips))
        assert manifest['revision'] == 2
        assert len((project / 'operations.jsonl').read_text().splitlines()) == 1
        assert json.loads((project / 'timeline.fcproj').read_text())['format'] == 'filmcraft.project'
        assert json.loads((project / 'title.ecproj').read_text())['schema'] >= 1
        media = json.loads(run([ffprobe, '-v', 'error', '-show_entries', 'stream=codec_type,nb_frames,r_frame_rate', '-of', 'json', project / 'final.mp4'], capture_output=True).stdout)
        video = next(stream for stream in media['streams'] if stream['codec_type'] == 'video')
        assert int(video['nb_frames']) == expected['frames'], (preset, video)
        if use_cutecube:
            artifact = next(item for item in manifest['artifacts'] if item['role'] == 'cutecube_animation')
            cuteclip = next(item for item in clips if item['name'].startswith('CuteCube-'))
            assert cuteclip['durationFrames'] == int(artifact['metadata']['frames'])
        results.append({'preset': preset, 'project': manifest['id'], 'frames': expected['frames'], 'clips': len(clips), 'cutecube': use_cutecube})

        if preset == 'cinematic':
            movie_hash = digest(project / 'title-alpha.mov')
            run([effectcraft, '--project', project / 'title.ecproj', '--save', 'exec', 'layer.setText', '--params', '{"layer":"Title","text":"ROUNDTRIP"}', '--json'], capture_output=True)
            synced = json.loads(run(['cargo', 'run', '--quiet', '--', 'sync'], cwd=ROOT, env=env, capture_output=True).stdout)
            assert synced['revision'] == 3
            assert digest(project / 'title-alpha.mov') != movie_hash
            assert (project / 'history/revision-3/title-alpha.mov').is_file()
            operations = [json.loads(line) for line in (project / 'operations.jsonl').read_text().splitlines()]
            assert operations[-1]['kind'] == 'effectcraft.sync'
            results[-1]['roundtrip'] = True

    print(json.dumps({'pass': True, 'results': results}, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    try:
        main()
    except (subprocess.CalledProcessError, AssertionError, RuntimeError, KeyError, ValueError) as error:
        print(f'VERIFICATION FAILED: {error}', file=sys.stderr)
        sys.exit(1)
