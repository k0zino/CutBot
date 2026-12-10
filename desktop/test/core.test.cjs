const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const test = require('node:test');
const { SESSION_HEADER, startCore } = require('../core.cjs');
const { engineDownloadHandler } = require('../engine-downloads.cjs');

const repo = path.resolve(__dirname, '..', '..');
const binary = path.join(repo, 'target', 'debug', process.platform === 'win32' ? 'cutbot-harness.exe' : 'cutbot-harness');
const enginePages = [
  ['filmcraft', 'https://www.getartcraft.com/apps/filmcraft'],
  ['effectcraft', 'https://www.getartcraft.com/apps/effectcraft'],
  ['gimp', 'https://www.gimp.org/downloads/'],
];

test('desktop model settings survive restart without storing keys in the workspace', async () => {
  const os = require('node:os');
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'cutbot-test-'));
  const dataDir = path.join(dir, 'data');
  const homeKey = process.platform === 'win32' ? 'LOCALAPPDATA' : 'XDG_CONFIG_HOME';
  const original = process.env[homeKey];
  let core;
  try {
    process.env[homeKey] = path.join(dir, 'home');
    const creds = path.join(process.env[homeKey], 'CutBot', 'credentials');
    core = await startCore({ binary, workspace: dir, dataDir });
    const headers = () => ({ [SESSION_HEADER]: core.key, 'Content-Type': 'application/json' });
    const get = async () => (await fetch(core.origin + '/api/services', { headers: headers() })).json();
    const change = async (revision, change) => fetch(core.origin + '/api/services', {
      method: 'POST', body: JSON.stringify({ revision, change }), headers: headers(),
    });
    const key = 'fixture-only-service-credential';
    const models = [{ name: 'text', vision: false }, { name: 'images', vision: true }];
    const config = { name: 'Test', protocol: 'openai-compatible', url: 'https://example.invalid/v1', models };
    assert.equal((await change(0, {action:'add',config:{...config,url:'http://example.invalid'},key})).status, 400);
    assert.equal((await change(0, {action:'add',config,key})).status, 204);
    assert.equal((await fs.readFile(path.join(dataDir, 'model-services.json'), 'utf8')).includes(key), false);
    const files = await fs.readdir(creds);
    assert.equal(files.length, 1);
    if (process.platform !== 'win32') assert.equal((await fs.stat(path.join(creds, files[0]))).mode & 0o077, 0);
    await core.stop();
    core = await startCore({ binary, workspace: dir, dataDir });
    const data = await get();
    assert.equal(JSON.stringify(data).includes(key), false);
    const { id, providers } = data.services[0];
    assert.deepEqual(providers.map(id => data.providers.find(p => p.id === id).capabilities.vision), [false, true]);
    assert.equal((await change(0, {action:'remove',id})).status, 400);
    assert.equal((await change(1, {action:'models',id,models:models.slice(1)})).status, 204);
    assert.deepEqual((await get()).services[0].providers, providers.slice(1));
    assert.equal((await change(2, {action:'remove',id})).status, 204);
    assert.deepEqual((await get()).services, []);
    assert.deepEqual(await fs.readdir(creds), []);
  } finally {
    if (original === undefined) delete process.env[homeKey];
    else process.env[homeKey] = original;
    if (core) await core.stop();
    await fs.rm(dir, { recursive: true, force: true });
  }
});

test('desktop starts a private local core and shuts it down on pipe EOF', { timeout: 55000 }, async () => {
  const cache = path.join(repo, '.cache');
  await fs.mkdir(cache, { recursive: true });
  const workspace = await fs.mkdtemp(path.join(cache, 'desktop-test-'));
  let core;
  try {
    core = await startCore({ binary, workspace, dataDir: path.join(workspace, 'data') });
    assert.match(core.origin, /^http:\/\/127\.0\.0\.1:[0-9]+$/);
    for (const route of ['/', '/cutbot.png', '/cutbot.svg', '/api/bootstrap', '/api/projects/00000000-0000-0000-0000-000000000001/covers']) {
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
    for (const [name, mime] of [['cutbot.png', 'image/png'], ['cutbot.svg', 'image/svg+xml']]) {
      const icon = await fetch(core.origin + '/' + name, { headers: { [SESSION_HEADER]: core.key } });
      assert.equal(icon.status, 200);
      assert.equal(icon.headers.get('content-type'), mime);
      assert.deepEqual(Buffer.from(await icon.arrayBuffer()), await fs.readFile(path.join(repo, 'desktop', 'icons', name)));
    }
    assert.deepEqual(await core.stop(), { code: 0, signal: null });
    await assert.rejects(fetch(core.origin + '/api/health', { signal: AbortSignal.timeout(1500) }));
  } finally {
    if (core) await core.stop();
    await fs.rm(workspace, { recursive: true, force: true });
  }
});

test('first start gives official downloads for unavailable CLIs', { timeout: 55000 }, async () => {
  const cache = path.join(repo, '.cache');
  await fs.mkdir(cache, { recursive: true });
  const workspace = await fs.mkdtemp(path.join(cache, 'no-engine-test-'));
  const saved = { FFMPEG: process.env.FFMPEG, FILMCRAFT_CLI: process.env.FILMCRAFT_CLI, EFFECTCRAFT_CLI: process.env.EFFECTCRAFT_CLI, GIMP_CLI: process.env.GIMP_CLI };
  let core;
  try {
    process.env.FFMPEG = path.join(workspace, 'missing-ffmpeg');
    process.env.FILMCRAFT_CLI = path.join(workspace, 'missing-filmcraft-cli');
    process.env.EFFECTCRAFT_CLI = path.join(workspace, 'missing-effectcraft-cli');
    process.env.GIMP_CLI = path.join(workspace, 'missing-gimp-cli');
    core = await startCore({ binary, workspace, dataDir: path.join(workspace, 'data') });
    const response = await fetch(core.origin + '/api/health', { headers: { [SESSION_HEADER]: core.key } });
    assert.equal(response.status, 200);
    const health = await response.json();
    assert.equal(health.ffmpeg.available, false);
    for (const [engine, url] of enginePages) {
      assert.equal(health[engine].available, false);
      assert.equal(health[engine].status, 'not_runnable');
      assert.equal(health[engine].source, 'override');
      assert.equal(health[engine].cli_download_url, url);
      assert.ok(health[engine].detail.includes(url));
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

test('only the official engine pages open externally, and all renderer popups are denied', () => {
  const allowed = [
    ...enginePages.map(([, url]) => url),
    'https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.12.39',
    'https://huggingface.co/csukuangfj/vits-melo-tts-zh_en/tree/a0d5c6a264c0ef92d70d8661d8cc502d79627cd6',
    'https://k2-fsa.github.io/sherpa/onnx/tts/all/Chinese-English/kokoro-multi-lang-v1_1.html',
    'https://k2-fsa.github.io/sherpa/onnx/tts/all/English/kitten-nano-en-v0_2.html',
  ];
  const opened = [];
  const handle = engineDownloadHandler(url => opened.push(url));
  for (const url of [...allowed,
    'https://www.getartcraft.com/',
    'https://www.getartcraft.com/apps/filmcraft?next=https://example.invalid',
    'http://www.getartcraft.com/apps/filmcraft',
    'https://www.getartcraft.com.example.invalid/apps/filmcraft',
    'https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.12.39?next=https://example.invalid',
    'file:///tmp/sample',
    'http://127.0.0.1:8787/',
  ]) {
    assert.deepEqual(handle({ url }), { action: 'deny' });
  }
  assert.deepEqual(opened, allowed);
});
