const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const test = require('node:test');
const { SESSION_HEADER, startCore } = require('../core.cjs');

const repo = path.resolve(__dirname, '..', '..');
const binary = path.join(repo, 'target', 'debug', process.platform === 'win32' ? 'cutbot-harness.exe' : 'cutbot-harness');

test('desktop starts a private local core and shuts it down on pipe EOF', { timeout: 55000 }, async () => {
  const cache = path.join(repo, '.cache');
  await fs.mkdir(cache, { recursive: true });
  const workspace = await fs.mkdtemp(path.join(cache, 'desktop-test-'));
  let core;
  try {
    core = await startCore({ binary, workspace, dataDir: path.join(workspace, 'data') });
    assert.match(core.origin, /^http:\/\/127\.0\.0\.1:[0-9]+$/);
    for (const route of ['/', '/api/bootstrap']) {
      const denied = await fetch(core.origin + route);
      assert.equal(denied.status, 401);
      await denied.text();
    }
    const authorized = await fetch(core.origin + '/api/bootstrap', { headers: { [SESSION_HEADER]: core.key } });
    assert.equal(authorized.status, 200);
    const result = await authorized.json();
    assert.equal(result.project, null);
    assert.equal(result.presets.length, 3);
    assert.equal(JSON.stringify(result).includes(core.key), false);
    assert.deepEqual(await core.stop(), { code: 0, signal: null });
    await assert.rejects(fetch(core.origin + '/api/health', { signal: AbortSignal.timeout(1500) }));
  } finally {
    if (core) await core.stop();
    await fs.rm(workspace, { recursive: true, force: true });
  }
});
