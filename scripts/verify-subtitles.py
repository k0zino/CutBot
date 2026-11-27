#!/usr/bin/env python3
"""Exercise local Whisper, real audio extraction/playback bytes and SRT export in isolated data."""
import hashlib
import io
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import wave
from contextlib import contextmanager

ROOT = Path(__file__).resolve().parents[1]
CORE = ROOT / 'target' / 'debug' / ('cutbot-harness.exe' if os.name == 'nt' else 'cutbot-harness')
TICKS = 254_016_000_000
MS = TICKS // 1000
SAMPLE_TEXT = 'Welcome to CutBot. At nine thirty, Maya found twelve diamonds. The gold ingot recipe needs three pieces.'


@contextmanager
def core(data, **config):
    env = {**os.environ, 'CUTBOT_ROOT': str(ROOT), 'CUTBOT_DATA_DIR': str(data), **config}
    key = secrets.token_hex(32)
    browser = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with subprocess.Popen([CORE, 'serve-desktop'], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, text=True) as child:
        try:
            child.stdin.write(key + '\n')
            child.stdin.flush()
            ready = child.stdout.readline().split()
            assert ready[:1] == ['CUTBOT_DESKTOP_READY'], 'Could not start isolated CutBot core'
            origin = f'http://127.0.0.1:{int(ready[1])}'

            def request(path, *, method='GET', body=None, status=200, binary=False, headers=None, auth=True):
                head = {'x-cutbot-desktop-session': key} if auth else {}
                head.update(headers or {})
                if isinstance(body, dict):
                    head['Content-Type'] = 'application/json'
                    body = json.dumps(body).encode()
                req = urllib.request.Request(origin + '/api/' + path, body, head, method=method)
                try:
                    reply = browser.open(req, timeout=235)
                except urllib.error.HTTPError as error:
                    reply = error
                with reply:
                    assert reply.status == status, (path, reply.status, status)
                    data = reply.read()
                    return (data, reply.headers) if binary else json.loads(data) if data else None

            yield request
        finally:
            child.stdin.close()
            try:
                child.wait(timeout=12)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=5)
                raise


def fixture(folder):
    ffmpeg = os.environ.get('FFMPEG', 'ffmpeg')
    wave_path = folder / 'Speech with numbers.wav'
    video = folder / '片段 01.mp4'
    subprocess.run([ffmpeg, '-nostdin', '-hide_banner', '-loglevel', 'error',
        '-f', 'lavfi', '-i', f"flite=text='{SAMPLE_TEXT}':voice=slt",
        '-f', 'lavfi', '-i', 'sine=frequency=230:sample_rate=16000', '-filter_complex',
        '[1:a]volume=0.11[m];[0:a][m]amix=inputs=2:duration=first:normalize=0,adelay=800,apad=pad_dur=0.8[out]',
        '-map', '[out]', '-ar', '16000', '-ac', '1', wave_path], check=True, timeout=20)
    subprocess.run([ffmpeg, '-nostdin', '-hide_banner', '-loglevel', 'error',
        '-f', 'lavfi', '-i', 'color=gray:s=320x180:r=24:d=20', '-itsoffset', '0.35', '-i', wave_path,
        '-map', '0:v:0', '-map', '1:a:0', '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-c:a', 'aac',
        '-shortest', video], check=True, timeout=20)
    return video


def run(folder):
    data = folder / 'data'
    video = fixture(folder)
    media_bytes = video.read_bytes()
    media_digest = hashlib.sha256(media_bytes).digest()
    name = urllib.parse.urlencode({'name': video.name, 'language': 'en'})
    upload = f'subtitles?{name}'
    binary_header = {'Content-Type': 'application/octet-stream'}
    disabled = {'CUTBOT_WHISPER_MODEL': str(folder / 'model-not-installed.bin')}

    with core(data) as api:
        assert api('subtitles', status=401, auth=False) is None
        catalog = api('subtitles')
        assert catalog['engine']['state'] == 'configured' and catalog['reviews'] == []
        before = api('bootstrap')['projects']
        api(upload, method='POST', body=media_bytes, status=415)
        assert api(upload, method='POST', body=b'not an audio or video', headers=binary_header, status=422)['code'] == 'subtitle_media'
        with io.BytesIO() as too_long:
            with wave.open(too_long, 'wb') as wav:
                wav.setparams((1, 2, 16_000, 0, 'NONE', 'not compressed'))
                wav.writeframes(b'\0' * (301 * 16_000 * 2))
            error = api(upload, method='POST', body=too_long.getvalue(), headers=binary_header, status=422)
            assert '5 分钟' in error['error']
        assert api('subtitles')['reviews'] == []

        review = api(upload, method='POST', body=media_bytes, headers=binary_header, status=201)
        url = 'subtitles/' + review['id']
        assert review['name'] == video.name and review['language'] == 'en'
        assert review['raw'] and review['cues'] and review['revision'] == 1 and review['actor'] == 'system'
        assert any('diamond' in word['text'].lower() for word in review['raw'])
        assert all(0 <= c['start_ticks'] < c['end_ticks'] <= review['duration_ticks'] for c in review['cues'])
        assert all(a['end_ticks'] <= b['start_ticks'] for a, b in zip(review['cues'], review['cues'][1:]))
        audio, meta = api(url + '/audio', binary=True)
        start, ranged = api(url + '/audio', binary=True, status=206, headers={'Range': 'bytes=0-127'})
        assert meta['content-type'].startswith('audio/') and start == audio[:128]
        assert ranged['content-range'].startswith('bytes 0-127/')
        with wave.open(str(folder / 'Speech with numbers.wav')) as original_wav, wave.open(io.BytesIO(audio)) as decoded:
            assert decoded.getframerate() == 16000 and decoded.getnchannels() == 1
            assert decoded.getnframes() * (TICKS // 16000) == review['duration_ticks']
            added = (decoded.getnframes() - original_wav.getnframes()) / 16000
            assert .25 <= added <= .48, ('lost the MP4 audio delay', added)
            assert decoded.readframes(4000) == bytes(8000), 'MP4 audio offset should be padded, not lost'
        assert {p.name for p in (data / 'subtitles' / review['id']).iterdir()} == {'review.json', 'review.wav'}
        assert not list((data / 'subtitles').glob('.transcribe-*'))
        assert api('bootstrap')['projects'] == before

        original = review['raw']
        first = review['cues'][0]
        malformed = {**first, 'end_ticks': review['duration_ticks'] + MS}
        assert api(url, method='PUT', body={'cues': [malformed], 'expected_revision': 1}, status=400)['code'] == 'subtitle_invalid'
        assert api(url)['revision'] == 1
        first.update(text='玛雅找到了十二颗钻石。\nMaya found twelve diamonds.', reviewed=True)
        change = {'expected_revision': 1, 'cues': review['cues']}
        updated = api(url, method='PUT', body=change)
        assert updated['revision'] == 2 and updated['actor'] == 'human'
        assert updated['raw'] == original and updated['cues'][0] == first
        assert api(url, method='PUT', body=change, status=409)['current_revision'] == 2
        assert api(url + '/srt?expected_revision=1', status=409)['code'] == 'subtitle_conflict'
        srt, meta = api(url + '/srt?expected_revision=2', binary=True)
        assert meta['content-disposition'].startswith('attachment;')
        assert b' --> ' in srt and first['text'].replace('\n', '\r\n').encode() in srt
        export = folder / 'checked.srt'
        export.write_bytes(srt)
        rendered = subprocess.check_output([os.environ.get('FFPROBE', 'ffprobe'), '-v', 'error', '-show_packets',
            '-show_entries', 'packet=pts,duration', '-of', 'json', export], timeout=12)
        packets = json.loads(rendered)['packets']  # SubRip demuxer uses milliseconds.
        assert [(int(p['pts']), int(p['duration'])) for p in packets] == [
            (c['start_ticks'] // MS, (c['end_ticks'] - c['start_ticks']) // MS) for c in updated['cues']]
        assert hashlib.sha256(video.read_bytes()).digest() == media_digest

    # Existing edits remain usable without the optional engine or weights.
    with core(data, **disabled) as api:
        assert api('subtitles')['engine']['state'] != 'configured'
        assert api(upload, method='POST', headers=binary_header, body=media_bytes, status=503)['code'] == 'asr_unconfigured'
        reopened = api(url)
        assert reopened == updated and reopened['raw'] == original
        assert api(url, method='DELETE', body={'expected_revision': 1}, status=409)['current_revision'] == 2
        api(url, method='DELETE', body={'expected_revision': 2}, status=204)
        assert api(url, status=404)['code'] == 'subtitle_missing'
        assert api('subtitles')['reviews'] == [] and not (data / 'subtitles' / review['id']).exists()
    print(json.dumps({'pass': True, 'model': review['model'], 'raw': [row['text'].strip() for row in original],
        'cues': len(updated['cues']), 'checked': ['real local inference', 'delayed MP4 track', 'SRT times',
            'revision conflict', 'reopen without engine', 'source not modified']}, ensure_ascii=False))


if __name__ == '__main__':
    assert CORE.is_file(), 'Run cargo build --locked first.'
    assert Path(os.environ.get('CUTBOT_WHISPER_MODEL', '')).is_file(), 'Configure a local whisper.cpp model.'
    cache = ROOT / '.cache'
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='verify-subtitles-', dir=cache) as tmp:
        run(Path(tmp))
