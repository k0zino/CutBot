// CutBot's optional Magpie sidecar.
//
// The installer never carries Magpie's ~100 MB CLI or its ~180 MB plugin
// runtime. The first "connect" downloads the official CLI release, checks it
// against the release's SHA256SUMS, and runs it in portable mode under
// CutBot's own user-data folder. Sign-in happens in Magpie's own browser flow;
// CutBot only opens the link and restarts the gateway afterwards.
'use strict';

const { createHash, randomBytes } = require('node:crypto');
const { execFile, spawn } = require('node:child_process');
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const net = require('node:net');
const path = require('node:path');
const { Readable, Transform } = require('node:stream');
const { pipeline } = require('node:stream/promises');
const { createInterface } = require('node:readline');
const { promisify } = require('node:util');

const execFileAsync = promisify(execFile);

const DEFAULT_DOWNLOAD_BASE = 'https://github.com/yetone/magpie-releases/releases/latest/download';
const SYSTEM_GATEWAY = 3425;
const MAGPIE_CLIENT = 'magpie-cutbot';

const OS = { linux: 'linux', darwin: 'darwin', win32: 'windows' };
const ARCH = { x64: 'amd64', arm64: 'arm64' };
const KNOWN_PROVIDERS = {
  qoder: 'Qoder',
  'qoder-cn': 'Qoder CN',
  'qoder-team': 'Qoder Teams',
  qwenwork: 'QwenWork',
};

function assetName(platform = process.platform, arch = process.arch) {
  const os = OS[platform];
  const cpu = ARCH[arch];
  if (!os || !cpu) throw new Error(`Magpie 没有 ${platform}-${arch} 的独立版本`);
  return `magpie-cli-${os}-${cpu}${platform === 'win32' ? '.exe' : ''}`;
}

function parseSums(source) {
  const sums = new Map();
  for (const line of String(source).split(/\r?\n/)) {
    const match = /^([a-f0-9]{64})\s+\*?(.+?)\s*$/i.exec(line.trim());
    if (match) sums.set(match[2], match[1].toLowerCase());
  }
  return sums;
}

function stripAnsi(value) {
  return String(value ?? '').replace(/\u001b\[[0-?]*[ -/]*[@-~]/g, '');
}

function cleanLine(value) {
  return stripAnsi(value)
    .replace(/https?:\/\/\S+/gi, '[链接]')
    .replace(/\bBearer\s+\S+/gi, 'Bearer [已隐藏]')
    .replace(/\b[a-f0-9]{32,}\b/gi, '[已隐藏]')
    .replace(/\b[^\s@]+@[^\s@]+\.[^\s@]+\b/g, '[账号]')
    .replace(/\s+/g, ' ')
    .trim();
}

function delay(ms) {
  return new Promise(resolve => setTimeout(resolve, ms));
}

function portIsFree(port) {
  return new Promise(resolve => {
    const server = net.createServer();
    server.unref();
    server.once('error', () => resolve(false));
    server.listen({ host: '127.0.0.1', port }, () => server.close(() => resolve(true)));
  });
}

function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.unref();
    server.once('error', reject);
    server.listen({ host: '127.0.0.1', port: 0 }, () => {
      const port = server.address().port;
      server.close(() => resolve(port));
    });
  });
}

function processAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

async function waitExit(child, milliseconds) {
  if (!child || child.exitCode !== null) return true;
  return new Promise(resolve => {
    const timer = setTimeout(() => resolve(false), milliseconds);
    child.once('exit', () => {
      clearTimeout(timer);
      resolve(true);
    });
  });
}

async function hashFile(file) {
  const digest = createHash('sha256');
  for await (const chunk of fs.createReadStream(file)) digest.update(chunk);
  return digest.digest('hex');
}

async function exists(file) {
  try {
    await fsp.access(file);
    return true;
  } catch {
    return false;
  }
}

async function secureDir(directory) {
  await fsp.mkdir(directory, { recursive: true, mode: 0o700 });
  if (process.platform !== 'win32') await fsp.chmod(directory, 0o700).catch(() => {});
}

class MagpieSidecar {
  constructor({
    root,
    openExternal,
    onStatus = () => {},
    onChanged = () => {},
    fetchImpl = globalThis.fetch,
    platform = process.platform,
    arch = process.arch,
    appVersion = '0.1.0',
    downloadBase = process.env.CUTBOT_MAGPIE_DOWNLOAD_BASE || DEFAULT_DOWNLOAD_BASE,
  }) {
    this.root = path.resolve(root);
    this.binDir = path.join(this.root, 'bin');
    this.binary = path.join(this.binDir, platform === 'win32' ? 'magpie.exe' : 'magpie');
    this.dataDir = path.join(this.binDir, 'data');
    this.statePath = path.join(this.root, 'sidecar.json');
    this.openExternal = openExternal;
    this.onStatus = onStatus;
    this.onChanged = onChanged;
    this.fetchImpl = fetchImpl;
    this.platform = platform;
    this.arch = arch;
    this.appVersion = appVersion;
    this.downloadBase = String(downloadBase).replace(/\/+$/, '');
    this.state = null;
    this.child = null;
    this.loginChild = null;
    this.phase = 'idle';
    this.message = '';
    this.progress = null;
    this.qoderCn = false;
    this.providers = [];
    this.system = { running: false, version: null, url: `http://127.0.0.1:${SYSTEM_GATEWAY}` };
    this.webKey = '';
    this.disposing = false;
    this.stopping = false;
    this.logTail = [];
  }

  async prepare() {
    await secureDir(this.root);
    await secureDir(this.binDir);
    await secureDir(this.dataDir);
    for (const name of await fsp.readdir(this.binDir).catch(() => [])) {
      if (name.startsWith('.magpie-download-')) {
        await fsp.rm(path.join(this.binDir, name), { force: true }).catch(() => {});
      }
    }
    this.state = await this.readState();
    await this.stopStale();
    this.state.port = await this.choosePort(this.state.port, [SYSTEM_GATEWAY]);
    this.state.webPort = await this.choosePort(this.state.webPort, [SYSTEM_GATEWAY, this.state.port]);
    if (!this.state.version && await exists(this.binary)) {
      this.state.version = await this.readVersion().catch(() => null);
    }
    await this.saveState();
    this.system = await this.probeSystem();
    this.phase = this.phase === 'error' ? 'error' : 'idle';
    return this.gatewayUrl();
  }

  gatewayUrl() {
    return `http://127.0.0.1:${this.state.port}`;
  }

  async ensurePrepared() {
    if (!this.state) await this.prepare();
  }

  async status() {
    if (!this.state) this.state = await this.readState();
    const installed = await exists(this.binary);
    const running = !!this.child && this.child.exitCode === null;
    return {
      installed,
      running,
      enabled: !!this.state.enabled,
      phase: this.phase,
      version: this.state.version || null,
      port: this.state.port || null,
      gatewayUrl: this.state.port ? this.gatewayUrl() : null,
      qoderCn: this.qoderCn,
      providers: this.providers,
      message: this.message,
      progress: this.progress,
      system: this.system,
    };
  }

  emit() {
    this.status().then(status => this.onStatus(status)).catch(() => {});
  }

  async startIfEnabled() {
    if (!this.state) this.state = await this.readState();
    if (!this.state.enabled) return this.status();
    if (!(await exists(this.binary))) return this.status();
    try {
      return await this.start();
    } catch (error) {
      this.phase = 'error';
      this.message = cleanLine(error.message);
      this.emit();
      return this.status();
    }
  }

  async install() {
    await this.ensurePrepared();
    const asset = assetName(this.platform, this.arch);
    let temporary = null;
    try {
      this.phase = 'checking';
      this.message = '正在读取 Magpie 最新版本…';
      this.progress = null;
      this.emit();
      const latest = await this.latest(asset);
      const current = (await exists(this.binary)) ? await hashFile(this.binary) : null;
      if (current === latest.sha256) {
        this.state.sha256 = latest.sha256;
        this.state.version = await this.readVersion().catch(() => null);
        this.state.enabled = true;
        await this.saveState();
        this.phase = this.child && this.child.exitCode === null ? 'running' : 'idle';
        this.message = '已是最新版本';
        this.emit();
        return this.status();
      }
      temporary = path.join(this.binDir, `.magpie-download-${process.pid}-${Date.now()}`);
      await this.download(asset, latest.sha256, temporary);
      this.phase = 'installing';
      this.message = '正在安装 Magpie…';
      this.emit();

      const wasRunning = !!this.child && this.child.exitCode === null;
      if (wasRunning) await this.stopInternal({ disable: false });
      const previous = `${this.binary}.previous`;
      await fsp.rm(previous, { force: true });
      if (await exists(this.binary)) await fsp.rename(this.binary, previous);
      try {
        await fsp.rename(temporary, this.binary);
      } catch (error) {
        if (await exists(previous)) await fsp.rename(previous, this.binary).catch(() => {});
        throw error;
      }
      temporary = null;
      if (this.platform !== 'win32') await fsp.chmod(this.binary, 0o755);
      await secureDir(this.dataDir);

      this.state.sha256 = latest.sha256;
      this.state.version = await this.readVersion().catch(() => null);
      this.state.enabled = true;
      this.state.installedAt = new Date().toISOString();
      await this.saveState();
      this.phase = 'idle';
      this.message = '';
      this.progress = null;
      this.emit();
      if (wasRunning) await this.start();
      else this.onChanged();
      return this.status();
    } catch (error) {
      if (temporary) await fsp.rm(temporary, { force: true }).catch(() => {});
      this.progress = null;
      this.phase = 'error';
      this.message = cleanLine(error.message);
      this.emit();
      throw error;
    }
  }

  async upgrade() {
    await this.ensurePrepared();
    try {
      const asset = assetName(this.platform, this.arch);
      const latest = await this.latest(asset);
      const current = (await exists(this.binary)) ? await hashFile(this.binary) : null;
      if (current === latest.sha256) {
        this.state.sha256 = latest.sha256;
        this.state.version = (await this.readVersion().catch(() => null)) || this.state.version;
        await this.saveState();
        this.phase = this.child && this.child.exitCode === null ? 'running' : 'idle';
        this.message = '已是最新版本';
        this.emit();
        return this.status();
      }
      return await this.install();
    } catch (error) {
      this.progress = null;
      this.phase = 'error';
      this.message = cleanLine(error.message);
      this.emit();
      throw error;
    }
  }

  async start() {
    await this.ensurePrepared();
    if (!(await exists(this.binary))) throw new Error('Magpie 还没有下载');
    if (this.child && this.child.exitCode === null) return this.status();
    if (!(await portIsFree(this.state.port))) {
      throw new Error('Magpie 端口被占用，请重启 CutBot 以选择新端口');
    }
    if (!(await portIsFree(this.state.webPort))) {
      throw new Error('Magpie 管理页端口被占用，请重启 CutBot 以选择新端口');
    }
    await secureDir(this.dataDir);
    this.webKey = randomBytes(24).toString('base64url');
    this.phase = 'starting';
    this.message = '正在启动 Magpie…';
    this.progress = null;
    this.emit();

    const args = ['serve', `--web=127.0.0.1:${this.state.webPort}`];
    const child = spawn(this.binary, args, {
      cwd: this.binDir,
      env: this.commandEnv({
        MAGPIE_ADDR: `127.0.0.1:${this.state.port}`,
        MAGPIE_WEB_KEY: this.webKey,
        MAGPIE_NAME: 'CutBot Magpie',
      }),
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
      detached: this.platform !== 'win32',
    });
    this.child = child;
    this.logTail = [];
    this.capture(child.stdout);
    this.capture(child.stderr);
    child.once('error', error => this.handleExit(child, null, null, error));
    child.once('exit', (code, signal) => this.handleExit(child, code, signal));
    this.state.pid = child.pid;
    this.state.enabled = true;
    await this.saveState();

    try {
      await this.waitHello(20_000);
    } catch (error) {
      await this.killTree(child);
      this.child = null;
      this.state.pid = null;
      await this.saveState();
      this.phase = 'error';
      this.message = cleanLine(error.message);
      this.emit();
      throw error;
    }
    this.phase = 'running';
    this.message = '';
    if (!this.state.version) this.state.version = await this.readVersion().catch(() => null);
    await this.saveState();
    this.emit();
    await this.detectQoder();
    await this.loadProviders();
    this.emit();
    await this.onChanged();
    return this.status();
  }

  async stop() {
    await this.ensurePrepared();
    this.state.enabled = false;
    await this.saveState();
    await this.stopInternal({ disable: true });
    await this.onChanged();
    return this.status();
  }

  async stopInternal({ disable }) {
    if (!this.state) this.state = await this.readState();
    if (disable) this.state.enabled = false;
    this.stopping = true;
    this.phase = 'stopping';
    this.message = '正在停止 Magpie…';
    this.emit();
    if (this.loginChild) await this.killTree(this.loginChild).catch(() => {});
    this.loginChild = null;
    if (this.child) await this.killTree(this.child).catch(() => {});
    this.child = null;
    this.state.pid = null;
    await this.saveState();
    this.stopping = false;
    this.phase = this.phase === 'error' ? 'error' : 'idle';
    this.message = '';
    this.progress = null;
    this.emit();
  }

  async dispose() {
    this.disposing = true;
    await this.stopInternal({ disable: false }).catch(() => {});
  }

  async login(provider = 'qoder-cn') {
    await this.ensurePrepared();
    if (!Object.hasOwn(KNOWN_PROVIDERS, provider) && !this.providers.some(item => item.id === provider && item.oauth)) {
      throw new Error('不支持这个 Magpie 登录入口');
    }
    if (!(await exists(this.binary))) throw new Error('请先下载 Magpie');
    const name = this.providers.find(item => item.id === provider)?.name || KNOWN_PROVIDERS[provider] || provider;
    this.phase = 'signing_in';
    this.message = `正在准备 ${name} 登录组件…`;
    this.progress = null;
    this.emit();
    try {
      await this.ensureLoginPlugin(provider);
      this.message = `正在打开 ${name} 登录页…`;
      this.emit();
      let opened = false;
      const wasRunning = !!this.child && this.child.exitCode === null;
      await this.runCommand(['plugin', 'login', provider, 'oauth', '--no-open'], {
        timeout: 12 * 60_000,
        login: true,
        onLine: (_, raw) => {
          if (opened) return;
          const match = /https?:\/\/[^\s"'<>]+/.exec(stripAnsi(raw));
          if (!match) return;
          opened = true;
          const url = match[0].replace(/[),.;]+$/, '');
          this.message = '请在浏览器中完成授权…';
          this.emit();
          Promise.resolve(this.openExternal(url)).catch(() => {});
        },
      });
      this.message = '登录成功，正在重启 Magpie…';
      this.emit();
      if (wasRunning) await this.stopInternal({ disable: false });
      this.state.enabled = true;
      await this.saveState();
      if (wasRunning) await this.start();
      else {
        this.phase = 'idle';
        this.message = '登录完成';
        this.emit();
      }
      await this.detectQoder(20);
      await this.loadProviders();
      if (provider === 'qoder-cn' && this.qoderCn) this.message = 'Qoder CN 已连接';
      else if (this.providers.find(item => item.id === provider)?.signedIn) this.message = `${name} 已连接`;
      else this.message = '登录完成';
      this.phase = this.child && this.child.exitCode === null ? 'running' : 'idle';
      this.emit();
      await this.onChanged();
      return this.status();
    } catch (error) {
      this.progress = null;
      this.phase = 'error';
      this.message = cleanLine(error.message);
      this.emit();
      throw error;
    }
  }

  async openWeb() {
    await this.ensurePrepared();
    if (!this.child || this.child.exitCode !== null) throw new Error('请先启动 Magpie');
    if (!this.webKey) throw new Error('Magpie 管理页还没有准备好');
    await this.openExternal(`http://127.0.0.1:${this.state.webPort}/?k=${encodeURIComponent(this.webKey)}`);
    return this.status();
  }

  async refresh() {
    await this.ensurePrepared();
    if (this.child && this.child.exitCode === null) await this.detectQoder();
    await this.loadProviders();
    this.phase = this.child && this.child.exitCode === null ? 'running' : 'idle';
    this.emit();
    await this.onChanged();
    return this.status();
  }

  async latest(asset) {
    const response = await this.fetchImpl(`${this.downloadBase}/SHA256SUMS`, {
      redirect: 'follow',
      headers: { 'user-agent': `CutBot/${this.versionTag()}` },
      signal: AbortSignal.timeout(30_000),
    });
    if (!response.ok) throw new Error(`无法读取 Magpie 校验文件（HTTP ${response.status}）`);
    const sums = parseSums(await response.text());
    const sha256 = sums.get(asset);
    if (!sha256) throw new Error(`Magpie 发布里没有 ${asset}`);
    return { asset, sha256 };
  }

  async download(asset, expected, temporary) {
    this.phase = 'downloading';
    this.message = '正在下载 Magpie…';
    this.progress = { received: 0, total: 0 };
    this.emit();
    const response = await this.fetchImpl(`${this.downloadBase}/${asset}`, {
      redirect: 'follow',
      headers: { 'user-agent': `CutBot/${this.versionTag()}` },
      signal: AbortSignal.timeout(10 * 60_000),
    });
    if (!response.ok || !response.body) throw new Error(`Magpie 下载失败（HTTP ${response.status}）`);
    const total = Number(response.headers.get('content-length')) || 0;
    let received = 0;
    let last = 0;
    const digest = createHash('sha256');
    const meter = new Transform({
      transform(chunk, _encoding, callback) {
        digest.update(chunk);
        received += chunk.length;
        const now = Date.now();
        if (now - last > 200) {
          last = now;
          this.progress = { received, total };
          this.emit();
        }
        callback(null, chunk);
      },
    });
    await pipeline(Readable.fromWeb(response.body), meter, fs.createWriteStream(temporary, { mode: 0o600 }));
    this.progress = { received, total: total || received };
    this.emit();
    const actual = digest.digest('hex');
    if (actual !== expected) {
      await fsp.rm(temporary, { force: true });
      throw new Error('Magpie 下载校验失败，已放弃这次安装');
    }
  }

  async ensureLoginPlugin(provider) {
    if (!Object.hasOwn(KNOWN_PROVIDERS, provider)) return;
    const plugins = path.join(this.dataDir, 'plugins.json');
    let source = '';
    try {
      source = await fsp.readFile(plugins, 'utf8');
    } catch {
      // A fresh sidecar has no plugin file yet.
    }
    if (source.includes('opencode-qoder-auth')) {
      await this.runCommand(['plugin', 'on', 'qoder'], { timeout: 30_000 }).catch(() => {});
      return;
    }
    this.message = '正在下载 Qoder 登录组件（首次较大）…';
    this.emit();
    await this.runCommand(['plugin', 'add', 'qoder'], {
      timeout: 15 * 60_000,
      onLine: line => {
        if (!/download|bun|install|add|plugin/i.test(line)) return;
        this.message = line;
        this.emit();
      },
    });
    await this.runCommand(['plugin', 'on', 'qoder'], { timeout: 30_000 }).catch(() => {});
  }

  async runCommand(args, { timeout = 10 * 60_000, onLine, login = false } = {}) {
    return new Promise((resolve, reject) => {
      const child = spawn(this.binary, args, {
        cwd: this.binDir,
        env: this.commandEnv(),
        stdio: ['ignore', 'pipe', 'pipe'],
        windowsHide: true,
        detached: this.platform !== 'win32',
      });
      if (login) this.loginChild = child;
      const tail = [];
      let settled = false;
      const finish = (error, value) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        if (login && this.loginChild === child) this.loginChild = null;
        if (error) reject(error);
        else resolve(value);
      };
      const timer = setTimeout(() => {
        this.killTree(child).catch(() => {});
        finish(new Error('Magpie 操作超时'));
      }, timeout);
      const read = stream => {
        createInterface({ input: stream }).on('line', raw => {
          const line = cleanLine(raw);
          if (!line) return;
          tail.push(line);
          if (tail.length > 30) tail.shift();
          try {
            onLine?.(line, raw);
          } catch {
            // A UI callback must not break the child's stream.
          }
        });
      };
      read(child.stdout);
      read(child.stderr);
      child.once('error', error => finish(error));
      child.once('exit', (code, signal) => {
        if (code === 0) return finish(null, { code, output: tail });
        const detail = tail.slice(-3).join(' / ');
        finish(new Error(`Magpie 命令失败（${code ?? signal ?? '未知'}）${detail ? `：${detail}` : ''}`));
      });
    });
  }

  async readVersion() {
    const result = await this.runCommand(['--version'], { timeout: 15_000 });
    const output = result.output.map(line => stripAnsi(line)).join(' ');
    const match = /magpie\s+([^\s]+)/i.exec(output);
    return match?.[1] || null;
  }

  commandEnv(extra = {}) {
    const env = { ...process.env };
    delete env.MAGPIE_ADDR;
    delete env.MAGPIE_WEB_KEY;
    delete env.MAGPIE_NAME;
    return {
      ...env,
      MAGPIE_NO_ACCOUNTS: '1',
      NO_COLOR: '1',
      FORCE_COLOR: '0',
      ...extra,
    };
  }

  capture(stream) {
    createInterface({ input: stream }).on('line', raw => {
      const line = cleanLine(raw);
      if (!line) return;
      this.logTail.push(line);
      if (this.logTail.length > 20) this.logTail.shift();
    });
  }

  handleExit(child, code, signal, error) {
    if (this.child !== child) return;
    this.child = null;
    this.state.pid = null;
    if (this.disposing || this.stopping) return;
    this.phase = 'error';
    const detail = error?.message || `${code ?? signal ?? '未知'}`;
    this.message = `Magpie 已退出（${cleanLine(detail)}）`;
    this.emit();
    this.onChanged();
  }

  async waitHello(milliseconds) {
    const until = Date.now() + milliseconds;
    while (Date.now() < until) {
      if (!this.child || this.child.exitCode !== null) {
        throw new Error('Magpie 启动失败');
      }
      try {
        const response = await this.fetchImpl(`http://127.0.0.1:${this.state.port}/api/hello`, {
          signal: AbortSignal.timeout(1_000),
          headers: { 'user-agent': 'CutBot' },
        });
        if (response.ok) {
          const hello = await response.json();
          if (hello?.name === 'magpie') return hello;
        }
      } catch {
        // The gateway is still binding or loading plugins.
      }
      await delay(300);
    }
    throw new Error('Magpie 启动超时');
  }

  async detectQoder(attempts = 6) {
    this.qoderCn = false;
    for (let attempt = 0; attempt < attempts; attempt += 1) {
      try {
        const response = await this.fetchImpl(`http://127.0.0.1:${this.state.port}/v1/models?kind=chat`, {
          headers: { authorization: `Bearer ${MAGPIE_CLIENT}` },
          signal: AbortSignal.timeout(1_500),
        });
        if (response.ok) {
          const listing = await response.json();
          if ((listing.data || []).some(model => String(model.id).startsWith('qoder-cn/'))) {
            this.qoderCn = true;
            return;
          }
        }
      } catch {
        // A reloading plugin may not answer yet.
      }
      await delay(500);
    }
  }

  async loadProviders() {
    if (!(await exists(this.binary))) {
      this.providers = [];
      return;
    }
    try {
      const listing = await this.readJson(['plugin', 'list', '--json']);
      const providers = Array.isArray(listing.providers) ? listing.providers : [];
      this.providers = providers
        .filter(provider => provider && typeof provider.id === 'string' && /^[a-z0-9-]{1,64}$/.test(provider.id))
        .map(provider => ({
          id: provider.id,
          name: typeof provider.name === 'string' && provider.name ? provider.name : provider.id,
          signedIn: provider.signedIn === true,
          accountId: typeof provider.accountId === 'string' ? provider.accountId : null,
          modelCount: Array.isArray(provider.models) ? provider.models.length : 0,
          oauth: Array.isArray(provider.methods) ? provider.methods.some(method => method?.type === 'oauth') : false,
          methods: Array.isArray(provider.methods)
            ? provider.methods.map(method => method?.label).filter(label => typeof label === 'string')
            : [],
        }));
    } catch {
      this.providers = [];
    }
  }

  async readJson(args, timeout = 30_000) {
    const { stdout } = await execFileAsync(this.binary, args, {
      cwd: this.binDir,
      env: this.commandEnv(),
      timeout,
      windowsHide: true,
      maxBuffer: 16 * 1024 * 1024,
    });
    return JSON.parse(stdout);
  }

  async probeSystem() {
    try {
      const response = await this.fetchImpl(`http://127.0.0.1:${SYSTEM_GATEWAY}/api/hello`, {
        signal: AbortSignal.timeout(800),
        headers: { 'user-agent': 'CutBot' },
      });
      if (!response.ok) throw new Error('not running');
      const hello = await response.json();
      if (hello?.name !== 'magpie') throw new Error('not magpie');
      return { running: true, version: hello.version || null, url: `http://127.0.0.1:${SYSTEM_GATEWAY}` };
    } catch {
      return { running: false, version: null, url: `http://127.0.0.1:${SYSTEM_GATEWAY}` };
    }
  }

  async choosePort(preferred, reserved) {
    if (preferred && !reserved.includes(preferred) && await portIsFree(preferred)) return preferred;
    let port;
    do {
      port = await freePort();
    } while (reserved.includes(port));
    return port;
  }

  async readState() {
    try {
      const source = await fsp.readFile(this.statePath, 'utf8');
      const saved = JSON.parse(source);
      const port = Number.isInteger(saved.port) && saved.port > 0 && saved.port <= 65535 ? saved.port : null;
      const webPort = Number.isInteger(saved.webPort) && saved.webPort > 0 && saved.webPort <= 65535 ? saved.webPort : null;
      return {
        version: typeof saved.version === 'string' ? saved.version : null,
        sha256: typeof saved.sha256 === 'string' ? saved.sha256 : null,
        port,
        webPort,
        pid: Number.isInteger(saved.pid) && saved.pid > 0 ? saved.pid : null,
        enabled: saved.enabled === true,
        installedAt: typeof saved.installedAt === 'string' ? saved.installedAt : null,
      };
    } catch {
      return { version: null, sha256: null, port: null, webPort: null, pid: null, enabled: false, installedAt: null };
    }
  }

  async saveState() {
    await secureDir(this.root);
    const temporary = `${this.statePath}.tmp`;
    await fsp.writeFile(temporary, `${JSON.stringify(this.state, null, 2)}\n`, { mode: 0o600 });
    try {
      await fsp.rename(temporary, this.statePath);
    } catch {
      await fsp.rm(this.statePath, { force: true });
      await fsp.rename(temporary, this.statePath);
    }
  }

  async stopStale() {
    const pid = this.state.pid;
    this.state.pid = null;
    if (!pid || !processAlive(pid) || !this.state.port) return;
    try {
      const response = await this.fetchImpl(`http://127.0.0.1:${this.state.port}/api/hello`, {
        signal: AbortSignal.timeout(800),
        headers: { 'user-agent': 'CutBot' },
      });
      if (!response.ok) return;
      const hello = await response.json();
      if (hello?.name === 'magpie') await this.killPid(pid);
    } catch {
      // A different process may now own a reused pid; never kill it blindly.
    }
  }

  async killPid(pid) {
    if (this.platform === 'win32') {
      spawn('taskkill', ['/PID', String(pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' });
      return;
    }
    try {
      process.kill(-pid, 'SIGTERM');
    } catch {
      try { process.kill(pid, 'SIGTERM'); } catch { /* already gone */ }
    }
  }

  async killTree(child) {
    if (!child || child.exitCode !== null) return;
    if (this.platform === 'win32') {
      spawn('taskkill', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' });
    } else {
      try { process.kill(-child.pid, 'SIGTERM'); } catch { try { child.kill('SIGTERM'); } catch { /* gone */ } }
    }
    if (await waitExit(child, 5_000)) return;
    if (this.platform !== 'win32') {
      try { process.kill(-child.pid, 'SIGKILL'); } catch { try { child.kill('SIGKILL'); } catch { /* gone */ } }
    }
    await waitExit(child, 2_000);
  }

  versionTag() {
    return this.appVersion || '0.1.0';
  }
}

module.exports = { MagpieSidecar, assetName, parseSums, cleanLine, stripAnsi };
