const { app, BrowserWindow, dialog, ipcMain, Menu, net, session, shell } = require('electron');
const { overlay, viewPreferences } = require('./ui-preferences.cjs');
const { randomUUID } = require('node:crypto');
const { existsSync, mkdirSync } = require('node:fs');
const path = require('node:path');
const { SESSION_HEADER, startCore } = require('./core.cjs');
const { engineDownloadHandler } = require('./engine-downloads.cjs');
const { MagpieSidecar } = require('./magpie.cjs');

let window;
let core;
let magpie;
let stopping = false;

app.setName('CutBot');
const repo = path.resolve(__dirname, '..');
const profile = process.env.CUTBOT_DESKTOP_PROFILE || (!app.isPackaged && path.join(repo, '.runtime', 'desktop-profile'));
if (profile) {
  mkdirSync(profile, { recursive: true });
  app.setPath('userData', path.resolve(profile));
}

function workspacePaths() {
  const previous = path.join(app.getPath('userData'), 'workspace');
  // Fresh Linux installs need a non-hidden home path that native Snap engines can see.
  // Never relocate an existing workspace: native documents may reference absolute paths.
  const packaged = process.platform === 'linux' && !profile && !existsSync(previous)
    ? path.join(app.getPath('home'), 'CutBot', 'workspace') : previous;
  const workspace = path.resolve(process.env.CUTBOT_ROOT || (app.isPackaged ? packaged : repo));
  const dataDir = path.resolve(process.env.CUTBOT_DATA_DIR || path.join(workspace, 'data'));
  const binaryName = process.platform === 'win32' ? 'cutbot-harness.exe' : 'cutbot-harness';
  const binary = app.isPackaged ? path.join(process.resourcesPath, binaryName) : path.join(repo, 'target', 'debug', binaryName);
  mkdirSync(workspace, { recursive: true });
  return { binary, workspace, dataDir };
}

async function createWindow({ origin, key }) {
  const allowed = url => {
    try {
      const parsed = new URL(url);
      return parsed.protocol === 'http:' && parsed.origin === origin;
    } catch { return false; }
  };
  const renderer = session.fromPartition(`cutbot-${randomUUID()}`, { cache: false });
  await renderer.setProxy({ mode: 'direct' });
  renderer.setPermissionCheckHandler((_, permission, requestingOrigin) => permission === 'fullscreen' && allowed(requestingOrigin));
  renderer.setPermissionRequestHandler((contents, permission, answer) => answer(permission === 'fullscreen' && allowed(contents?.getURL())));
  renderer.webRequest.onBeforeRequest((request, reply) => reply({ cancel: !allowed(request.url) }));
  renderer.webRequest.onBeforeSendHeaders((request, reply) => {
    const requestHeaders = { ...request.requestHeaders };
    if (allowed(request.url)) requestHeaders[SESSION_HEADER] = key;
    reply({ requestHeaders });
  });
  renderer.on('will-download', (event, item) => {
    if (!allowed(item.getURL())) { event.preventDefault(); return; }
    item.setSaveDialogOptions({ title: '保存 CutBot 文件' });
  });

  // On the tested Linux desktop, keep Electron's window buttons in the same row
  // as the view switcher. The renderer reserves their area via the overlay CSS env vars.
  const useHeaderbar = process.platform === 'linux';
  // Keep native window controls continuous with the renderer title bar.
  const preferences = viewPreferences(app.getPath('userData'));
  const theme = preferences.values['cutbot.theme'];
  const contents = new BrowserWindow({
    title: 'CutBot',
    width: 1440,
    height: 960,
    minWidth: 780,
    minHeight: 610,
    show: false,
    backgroundColor: theme === 'light' ? '#fcfbf8' : '#191a19',
    ...(useHeaderbar ? { titleBarStyle: 'hidden', titleBarOverlay: overlay(theme) } : {}),
    icon: path.join(__dirname, 'icons', 'cutbot.png'),
    webPreferences: {
      session: renderer,
      additionalArguments: [`--cutbot-appearance=${JSON.stringify(preferences.values)}`],
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
      webviewTag: false,
      preload: path.join(__dirname, 'preload.cjs'),
      devTools: !app.isPackaged,
    },
  });
  const saveAppearance = (event, name, value) => {
    if (event.sender !== contents.webContents || event.senderFrame !== contents.webContents.mainFrame ||
        !allowed(event.senderFrame.url) || !preferences.save(name, value)) return;
    if (useHeaderbar && name === 'cutbot.theme') contents.setTitleBarOverlay(overlay(value));
  };
  ipcMain.on('cutbot:appearance', saveAppearance);
  contents.once('closed', () => ipcMain.removeListener('cutbot:appearance', saveAppearance));
  contents.webContents.setWindowOpenHandler(engineDownloadHandler(url => {
    if (!allowed(contents.webContents.getURL())) return;
    void shell.openExternal(url).catch(() => {
      dialog.showErrorBox('无法打开官网', `请在系统浏览器访问 ${url}`);
    });
  }));
  const limitNavigation = event => { if (!allowed(event.url)) event.preventDefault(); };
  contents.webContents.on('will-frame-navigate', limitNavigation);
  contents.webContents.on('will-redirect', limitNavigation);
  contents.once('ready-to-show', () => contents.show());
  contents.once('closed', () => {
    window = undefined;
  });
  return contents;
}

async function refreshCoreProviders() {
  if (!core) return;
  try {
    await fetch(`${core.origin}/api/services/refresh`, {
      method: 'POST',
      headers: { [SESSION_HEADER]: core.key },
    });
  } catch {
    // The core may be shutting down; the next start discovers Magpie again.
  }
}

function sendMagpie(channel, payload) {
  if (window && !window.isDestroyed()) window.webContents.send(channel, payload);
}

function registerMagpieIpc() {
  const guard = event => {
    if (!core || !event.senderFrame?.url?.startsWith(`${core.origin}/`)) {
      throw new Error('unauthorized');
    }
    if (!magpie) throw new Error('Magpie sidecar is not ready');
  };
  const handle = (channel, action) => ipcMain.handle(channel, async event => {
    guard(event);
    return action();
  });
  handle('cutbot:magpie:status', () => magpie.status());
  handle('cutbot:magpie:install', () => magpie.install());
  handle('cutbot:magpie:start', () => magpie.start());
  handle('cutbot:magpie:stop', () => magpie.stop());
  handle('cutbot:magpie:upgrade', () => magpie.upgrade());
  handle('cutbot:magpie:login', provider => magpie.login(provider));
  handle('cutbot:magpie:open', () => magpie.openWeb());
  handle('cutbot:magpie:refresh', () => magpie.refresh());
}

registerMagpieIpc();

if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  app.on('second-instance', () => {
    if (!window) return;
    if (window.isMinimized()) window.restore();
    window.show();
    window.focus();
  });
  app.on('window-all-closed', () => app.quit());
  app.on('before-quit', event => {
    if (!core && !magpie) return;
    event.preventDefault();
    if (stopping) return;
    stopping = true;
    // Drop renderer connections, then let any accepted native write finish.
    window?.destroy();
    Promise.resolve(magpie?.dispose())
      .catch(() => {})
      .then(() => core?.stop())
      .catch(() => {})
      .then(() => {
        core = undefined;
        magpie = undefined;
        app.quit();
      });
  });
  app.whenReady().then(async () => {
    if (process.platform !== 'darwin') Menu.setApplicationMenu(null);
    try {
      magpie = new MagpieSidecar({
        root: path.join(app.getPath('userData'), 'magpie'),
        appVersion: app.getVersion(),
        fetchImpl: (url, options) => net.fetch(url, options),
        openExternal: url => shell.openExternal(url),
        onStatus: status => sendMagpie('cutbot:magpie:status', status),
        onChanged: async () => {
          await refreshCoreProviders();
          sendMagpie('cutbot:magpie:changed', true);
        },
      });
      let magpieUrl = null;
      try {
        magpieUrl = await magpie.prepare();
      } catch {
        // A corrupt sidecar state must not keep CutBot from starting.
      }
      core = await startCore({
        ...workspacePaths(),
        ...(magpieUrl ? { extraEnv: { CUTBOT_MAGPIE_URL: magpieUrl } } : {}),
      });
      core.exited.then(({ code, signal }) => {
        if (stopping) return;
        core = undefined;
        const reason = signal ? `信号 ${signal}` : `退出码 ${code ?? '未知'}`;
        dialog.showErrorBox('CutBot 核心已退出', `核心异常退出（${reason}）。请重新打开 CutBot；已保存的工程不会受影响。`);
        app.quit();
      });
      window = await createWindow(core);
      await window.loadURL(`${core.origin}/`);
      magpie.emit();
      void magpie.startIfEnabled();
    } catch (error) {
      dialog.showErrorBox('CutBot 无法启动', error.message);
      app.quit();
    }
  });
}
