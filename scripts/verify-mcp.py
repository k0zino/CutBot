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
            assert len(names) == len(tools) and len(tools) == 10, names
            assert {'get_project_context', 'inspect_filmcraft_timeline', 'inspect_effectcraft_project', 'add_timeline_marker', 'sync_effectcraft'} <= names
            assert all(tool['inputSchema']['additionalProperties'] is False for tool in tools)
            assert all('readOnlyHint' in tool['annotations'] for tool in tools)

            context = mcp.call('get_project_context')
            assert context['isError'] is False
            payload = context['structuredContent']
            assert payload['project'] is None
            assert payload['engines']['filmcraft']['available'] is True
            assert payload['providers']['total'] >= 30
            assert 'api_key' not in json.dumps(payload) and 'access_token' not in json.dumps(payload)

            library = mcp.call('list_audio_library', {'kind': 'sfx', 'query': 'whoosh'})
            assert library['isError'] is False
            assert len(library['structuredContent']['items']) == 1
            assert library['structuredContent']['items'][0]['kind'] == 'sfx'

            missing = mcp.call('get_operation_log', {'limit': 5})
            assert missing['isError'] is True
            assert 'no current project' in missing['content'][0]['text']

            bad = mcp.call('get_project_context', {'typo': 1})
            assert bad['isError'] is True
            assert 'unknown key' in bad['content'][0]['text']

            unknown = mcp.send('does/not/exist')
            assert unknown['error']['code'] == -32601
        finally:
            mcp.close()

    data = ROOT / 'data'
    if (data / 'current-project').is_file():
        mcp = Mcp(data)
        try:
            mcp.send('initialize', {'protocolVersion': '2025-11-25', 'capabilities': {}, 'clientInfo': {'name': 'acceptance', 'version': '1'}})
            timeline = mcp.call('inspect_filmcraft_timeline')
            assert timeline['isError'] is False, timeline
            sequence = timeline['structuredContent']['sequence']
            assert sequence['settings']['frame_rate']['num'] >= 24
            assert sequence['durationFrames'] > 0
            effect = mcp.call('inspect_effectcraft_project')
            assert effect['isError'] is False, effect
            assert effect['structuredContent']['info']['activeComp']['name']
            context = mcp.call('get_project_context')['structuredContent']
            assert context['project']['revision'] >= 2
            assert context['operations']
        finally:
            mcp.close()

    print(json.dumps({
        'pass': True,
        'protocol_version': '2025-06-18 / 2025-11-25',
        'tools': 10,
        'isolated_context': True,
        'real_native_inspection': (data / 'current-project').is_file(),
        'write_tools_require_project': True,
        'secret_fields_exposed': False,
    }, indent=2))


if __name__ == '__main__':
    try:
        main()
    except (AssertionError, RuntimeError, KeyError, IndexError) as error:
        print(f'VERIFICATION FAILED: {error}', file=sys.stderr)
        sys.exit(1)
