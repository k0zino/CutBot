const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const test = require('node:test');
const { SESSION_HEADER, startCore } = require('../core.cjs');
const { engineDownloadHandler } = require('../engine-downloads.cjs');

const repo = path.resolve(__dirname, '..', '..');
const binary = path.join(repo, 'target', 'debug', process.platform === 'win32' ? 'cutbot-harness.exe' : 'cutbot-harness');
const enginePages = [
  ['Premiere Pro（PR）', 'https://www.getartcraft.com/apps/filmcraft'],
  ['After Effects（AE）', 'https://www.getartcraft.com/apps/effectcraft'],
];

test('desktop starts a private local core and shuts it down on pipe EOF', { timeout: 55000 }, async () => {
  const cache = path.join(repo, '.cache');
  await fs.mkdir(cache, { recursive: true });
  const workspace = await fs.mkdtemp(path.join(cache, 'desktop-test-'));
  let core;
  try {
    core = await startCore({ binary, workspace, dataDir: path.join(workspace, 'data') });
    assert.match(core.origin, /^http:\/\/127\.0\.0\.1:[0-9]+$/);
    for (const route of ['/', '/api/bootstrap', '/api/projects/00000000-0000-0000-0000-000000000001/covers']) {
      const denied = await fetch(core.origin + route);
      assert.equal(denied.status, 401);
      await denied.text();
    }
    const authorized = await fetch(core.origin + '/api/bootstrap', { headers: { [SESSION_HEADER]: core.key } });
    assert.equal(authorized.status, 200);
    const result = await authorized.json();
    assert.equal(result.project, null);
    assert.equal(result.presets.length, 3);
    assert.equal(result.library.length, 0, 'a fresh core does not generate demo media');
    assert.equal(JSON.stringify(result).includes(core.key), false);
    assert.deepEqual(await core.stop(), { code: 0, signal: null });
    await assert.rejects(fetch(core.origin + '/api/health', { signal: AbortSignal.timeout(1500) }));
  } finally {
    if (core) await core.stop();
    await fs.rm(workspace, { recursive: true, force: true });
  }
});

test('first start reaches settings with missing media tools and invalid manual CLI', { timeout: 55000 }, async () => {
  const cache = path.join(repo, '.cache');
  await fs.mkdir(cache, { recursive: true });
  const workspace = await fs.mkdtemp(path.join(cache, 'no-engine-test-'));
  const saved = { FFMPEG: process.env.FFMPEG, FILMCRAFT_CLI: process.env.FILMCRAFT_CLI };
  let core;
  try {
    process.env.FFMPEG = path.join(workspace, 'missing-ffmpeg');
    process.env.FILMCRAFT_CLI = path.join(workspace, 'missing-filmcraft-cli');
    core = await startCore({ binary, workspace, dataDir: path.join(workspace, 'data') });
    const response = await fetch(core.origin + '/api/health', { headers: { [SESSION_HEADER]: core.key } });
    assert.equal(response.status, 200);
    const health = await response.json();
    assert.equal(health.ffmpeg.available, false);
    assert.equal(health.filmcraft.available, false);
    assert.equal(health.filmcraft.status, 'not_runnable');
    assert.equal(health.filmcraft.source, 'override');
    const settings = await fetch(core.origin + '/', { headers: { [SESSION_HEADER]: core.key } });
    assert.equal(settings.status, 200);
    const page = await settings.text();
    for (const [adobeProduct, url] of enginePages) {
      assert.ok(page.includes(`${adobeProduct}的开源替代工具`));
      assert.ok(page.includes(`href="${url}" target="_blank" rel="noopener noreferrer"`));
    }
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    if (core) await core.stop();
    await fs.rm(workspace, { recursive: true, force: true });
  }
});

test('only the two official engine pages open externally, and all renderer popups are denied', () => {
  const allowed = enginePages.map(([, url]) => url);
  const opened = [];
  const handle = engineDownloadHandler(url => opened.push(url));
  for (const url of [...allowed,
    'https://www.getartcraft.com/',
    'https://www.getartcraft.com/apps/filmcraft?next=https://example.invalid',
    'http://www.getartcraft.com/apps/filmcraft',
    'https://www.getartcraft.com.example.invalid/apps/filmcraft',
    'file:///tmp/sample',
    'http://127.0.0.1:8787/',
  ]) {
    assert.deepEqual(handle({ url }), { action: 'deny' });
  }
  assert.deepEqual(opened, allowed);
});
