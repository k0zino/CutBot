const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const fs = require('node:fs/promises');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const { MagpieSidecar, assetName, parseSums } = require('../magpie.cjs');

function digest(value) {
  return createHash('sha256').update(value).digest('hex');
}

async function releaseServer(asset, contents, reportedHash) {
  const requests = [];
  const server = http.createServer((request, response) => {
    requests.push(request.url);
    if (request.url === '/SHA256SUMS') {
      response.end(`${reportedHash ?? digest(contents)}  ${asset}\n`);
      return;
    }
    if (request.url === `/${asset}`) {
      response.setHeader('content-length', String(contents.length));
      response.end(contents);
      return;
    }
    response.statusCode = 404;
    response.end();
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return { url: `http://127.0.0.1:${server.address().port}`, requests, close: () => new Promise(resolve => server.close(resolve)) };
}

async function fakeCli(root) {
  const asset = assetName('linux', 'x64');
  const contents = Buffer.from(
    '#!/bin/sh\n'
    + 'if [ "$1" = "--version" ]; then echo "magpie 9.9.9"; exit 0; fi\n'
    + 'if [ "$1" = "plugin" ] && [ "$2" = "list" ]; then '
    + 'echo \'{"providers":[{"id":"qoder-cn","name":"Qoder CN","signedIn":true,"accountId":"user@example.test","models":[{"id":"fast"}],"methods":[{"type":"oauth","label":"Sign in"}]}]}\'; exit 0; fi\n'
    + 'exit 0\n',
  );
  const server = await releaseServer(asset, contents);
  const manager = new MagpieSidecar({
    root: path.join(root, 'magpie'),
    platform: 'linux',
    arch: 'x64',
    appVersion: 'test',
    downloadBase: server.url,
    openExternal: async () => {},
  });
  return { asset, contents, server, manager };
}

test('assets, checksums and roots are read from the official release shape', () => {
  assert.equal(assetName('linux', 'x64'), 'magpie-cli-linux-amd64');
  assert.equal(assetName('darwin', 'arm64'), 'magpie-cli-darwin-arm64');
  assert.equal(assetName('win32', 'x64'), 'magpie-cli-windows-amd64.exe');
  assert.throws(() => assetName('freebsd', 'x64'), /没有/);
  const sums = parseSums('abc  one\n' + 'a'.repeat(64) + '  *two\nnot a line\n');
  assert.equal(sums.get('two'), 'a'.repeat(64));
  assert.equal(sums.get('one'), undefined);
});

test('downloads, verifies and installs a sidecar without starting it', { skip: process.platform === 'win32' }, async () => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'cutbot-magpie-test-'));
  const { asset, contents, server, manager } = await fakeCli(root);
  try {
    await manager.prepare();
    const prepared = await manager.status();
    assert.ok(prepared.port > 0);
    assert.equal(prepared.installed, false);
    const installed = await manager.install();
    assert.equal(installed.installed, true);
    assert.equal(installed.version, '9.9.9');
    assert.equal(installed.enabled, true);
    const binary = path.join(root, 'magpie', 'bin', 'magpie');
    assert.deepEqual(await fs.readFile(binary), contents);
    assert.equal((await fs.stat(binary)).mode & 0o777, 0o755);
    assert.equal(server.requests.filter(url => url === `/${asset}`).length, 1);
    await manager.loadProviders();
    const withProviders = await manager.status();
    assert.equal(withProviders.providers.length, 1);
    assert.equal(withProviders.providers[0].id, 'qoder-cn');
    assert.equal(withProviders.providers[0].signedIn, true);
    assert.equal(withProviders.providers[0].accountId, 'user@example.test');

    const upgraded = await manager.upgrade();
    assert.equal(upgraded.message, '已是最新版本');
    assert.equal(server.requests.filter(url => url === `/${asset}`).length, 1);
  } finally {
    await manager.dispose();
    await server.close();
    await fs.rm(root, { recursive: true, force: true });
  }
});

test('a mismatched checksum leaves the old install untouched', { skip: process.platform === 'win32' }, async () => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'cutbot-magpie-mismatch-'));
  const asset = assetName('linux', 'x64');
  const contents = Buffer.from('#!/bin/sh\nexit 0\n');
  const server = await releaseServer(asset, contents, '0'.repeat(64));
  const manager = new MagpieSidecar({
    root: path.join(root, 'magpie'),
    platform: 'linux',
    arch: 'x64',
    appVersion: 'test',
    downloadBase: server.url,
    openExternal: async () => {},
  });
  try {
    await manager.prepare();
    await assert.rejects(() => manager.install(), /校验失败/);
    const status = await manager.status();
    assert.equal(status.installed, false);
    assert.equal(status.phase, 'error');
    await assert.rejects(fs.access(path.join(root, 'magpie', 'bin', 'magpie')));
  } finally {
    await manager.dispose();
    await server.close();
    await fs.rm(root, { recursive: true, force: true });
  }
});
