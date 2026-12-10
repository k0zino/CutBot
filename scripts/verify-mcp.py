#!/usr/bin/env python3
"""Stdio MCP acceptance for the external-agent (Codex) mode."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / 'target/debug/cutbot-harness'


class Mcp:
    def __init__(self, data: Path):
        env = os.environ.copy()
        env['CUTBOT_DATA_DIR'] = str(data)
        self.process = subprocess.Popen(
            [str(BINARY), 'mcp'], cwd=ROOT, env=env,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1,
        )
        self.next_id = 1

    def send(self, method, params=None, notify=False):
        message = {'jsonrpc': '2.0', 'method': method}
        if not notify:
            message['id'] = self.next_id
            self.next_id += 1
        if params is not None:
            message['params'] = params
        self.process.stdin.write(json.dumps(message) + '\n')
        self.process.stdin.flush()
        if notify:
            return None
        line = self.process.stdout.readline()
        if not line:
            raise RuntimeError(f'MCP closed stdout; stderr={self.process.stderr.read()}')
        return json.loads(line)

    def call(self, name, arguments=None):
        response = self.send('tools/call', {'name': name, 'arguments': arguments or {}})
        assert 'error' not in response, response
        return response['result']

    def close(self):
        self.process.stdin.close()
        try:
            code = self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.kill()
            code = self.process.wait()
        assert code == 0, f'MCP exited {code}: {self.process.stderr.read()}'
        assert self.process.stderr.read() == ''


def main():
    if not BINARY.is_file():
        raise RuntimeError('build first: cargo build')
    with tempfile.TemporaryDirectory(prefix='cutbot-mcp-') as directory:
        mcp = Mcp(Path(directory))
        try:
            init = mcp.send('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'acceptance', 'version': '1'}})
            assert init['result']['protocolVersion'] == '2025-06-18'
            assert init['result']['serverInfo']['name'] == 'cutbot'
            mcp.send('notifications/initialized', notify=True)
            listing = mcp.send('tools/list')
            tools = listing['result']['tools']
            names = {tool['name'] for tool in tools}
            assert len(names) == len(tools) and len(tools) == 17, names
            assert {'get_rough_cut', 'rough_cut_frame', 'propose_rough_cut', 'submit_cut_review'} <= names
            assert {"get_dialogue_task", "propose_dialogue_cut"} <= names
            assert {'get_project_context', 'inspect_filmcraft_timeline', 'inspect_effectcraft_project', 'add_timeline_marker', 'sync_effectcraft', 'set_effectcraft_title'} <= names
            assert all(tool['inputSchema']['additionalProperties'] is False for tool in tools)
            assert all('readOnlyHint' in tool['annotations'] for tool in tools)
            for tool in tools:
                if not tool['annotations']['readOnlyHint']:
                    target = 'run_id' if tool['name'] in ('propose_rough_cut','submit_cut_review') else 'project_id'
                    assert {target, 'expected_revision'} <= set(tool['inputSchema']['required'])

            context = mcp.call('get_project_context')
            assert context['isError'] is False
            payload = context['structuredContent']
            assert payload['project'] is None
            assert payload['engines']['filmcraft']['available'] is True
            assert payload['providers']['total'] >= 30
            assert 'api_key' not in json.dumps(payload) and 'access_token' not in json.dumps(payload)

            library = mcp.call('list_audio_library', {'kind': 'sfx', 'query': 'whoosh'})
            assert library['isError'] is False and library['structuredContent']['items'] == []
            assert not (Path(directory) / 'media' / 'source.mp4').exists(), 'core startup must not need FFmpeg'
            # Index fixtures here so the read-only MCP query doesn't depend on demo rendering.
            fixtures = [{
                'id': f'00000000-0000-0000-0000-00000000000{i}', 'kind': kind,
                'name': 'test audio', 'path': str(Path(directory) / f'{i}.wav'),
                'tags': tags, 'built_in': False, 'created_at': '2026-01-01T00:00:00Z',
            } for i, kind, tags in [(1, 'sfx', ['whoosh']), (2, 'music', ['whoosh']), (3, 'sfx', ['click'])]]
            (Path(directory) / 'library.json').write_text(json.dumps(fixtures), encoding='utf-8')
            library = mcp.call('list_audio_library', {'kind': 'sfx', 'query': 'WHOOSH'})
            assert library['isError'] is False
            assert [item['id'] for item in library['structuredContent']['items']] == [fixtures[0]['id']]

            missing = mcp.call('get_operation_log', {'limit': 5})
            assert missing['isError'] is True
            assert 'no current project' in missing['content'][0]['text']
            no_target = mcp.call('sync_effectcraft')
            assert no_target['isError'] and 'project_id' in no_target['content'][0]['text']
            no_revision = mcp.call('refresh_timeline_outputs', {'project_id': '00000000-0000-0000-0000-000000000000'})
            assert no_revision['isError'] and 'expected_revision' in no_revision['content'][0]['text']
            not_found = mcp.call('sync_effectcraft', {'project_id': '00000000-0000-0000-0000-000000000000', 'expected_revision': 2})
            assert not_found['isError'] and not_found['structuredContent']['code'] == 'project_not_found'

            bad = mcp.call('get_project_context', {'typo': 1})
            assert bad['isError'] is True
            assert 'unknown key' in bad['content'][0]['text']

            unknown = mcp.send('does/not/exist')
            assert unknown['error']['code'] == -32601
        finally:
            mcp.close()

    # The user's current project may be a blank draft or have no EffectCraft comp.
    # verify-demo.py creates this isolated project with both native engines.
    data = ROOT / '.cache' / 'acceptance' / 'cinematic'
    if (data / 'current-project').is_file():
        mcp = Mcp(data)
        try:
            mcp.send('initialize', {'protocolVersion': '2025-11-25', 'capabilities': {}, 'clientInfo': {'name': 'acceptance', 'version': '1'}})
            context = mcp.call('get_project_context')['structuredContent']
            target = {'project_id': context['project']['id']}
            timeline = mcp.call('inspect_filmcraft_timeline', target)
            assert timeline['isError'] is False, timeline
            sequence = timeline['structuredContent']['sequence']
            assert sequence['settings']['frame_rate']['num'] >= 24
            assert sequence['durationFrames'] > 0
            assert timeline['structuredContent']['project_id'] == target['project_id']
            effect = mcp.call('inspect_effectcraft_project', target)
            assert effect['isError'] is False, effect
            assert effect['structuredContent']['info']['activeComp']['name']
            assert context['project']['revision'] >= 2
            assert context['operations']
        finally:
            mcp.close()

    print(json.dumps({
        'pass': True,
        'protocol_version': '2025-06-18 / 2025-11-25',
        'tools': len(names),
        'isolated_context': True,
        'real_native_inspection': (data / 'current-project').is_file(),
        'write_tools_require_target_and_revision': True,
        'secret_fields_exposed': False,
    }, indent=2))


if __name__ == '__main__':
    try:
        main()
    except (AssertionError, RuntimeError, KeyError, IndexError) as error:
        print(f'VERIFICATION FAILED: {error}', file=sys.stderr)
        sys.exit(1)
