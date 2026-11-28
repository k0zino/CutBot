const { app, BrowserWindow, dialog, Menu, nativeTheme, session, shell } = require('electron');
const { randomUUID } = require('node:crypto');
const { existsSync, mkdirSync } = require('node:fs');
const path = require('node:path');
const { SESSION_HEADER, startCore } = require('./core.cjs');
const { engineDownloadHandler } = require('./engine-downloads.cjs');

let window;
let core;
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
  // Keep in sync with --header-height and --chrome in web/styles.css.
  const headerOverlay = () => ({ height: 50, color: nativeTheme.shouldUseDarkColors ? '#303030' : '#ebebeb' });
  const contents = new BrowserWindow({
    title: 'CutBot',
    width: 1440,
    height: 960,
    minWidth: 780,
    minHeight: 610,
    show: false,
    backgroundColor: nativeTheme.shouldUseDarkColors ? '#242424' : '#fafafa',
    ...(useHeaderbar ? { titleBarStyle: 'hidden', titleBarOverlay: headerOverlay() } : {}),
    icon: path.join(__dirname, 'app-icon.png'),
    webPreferences: {
      session: renderer,
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
      webviewTag: false,
      devTools: !app.isPackaged,
    },
  });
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
  const syncHeader = () => contents.setTitleBarOverlay(headerOverlay());
  if (useHeaderbar) nativeTheme.on('updated', syncHeader);
  contents.once('closed', () => {
    if (useHeaderbar) nativeTheme.off('updated', syncHeader);
    window = undefined;
  });
  return contents;
}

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
    if (!core) return;
    event.preventDefault();
    if (stopping) return;
    stopping = true;
    // Drop renderer connections, then let any accepted native write finish.
    window?.destroy();
    core.stop().then(() => { core = undefined; app.quit(); });
  });
  app.whenReady().then(async () => {
    if (process.platform !== 'darwin') Menu.setApplicationMenu(null);
    try {
      core = await startCore(workspacePaths());
      core.exited.then(() => {
        if (stopping) return;
        core = undefined;
        dialog.showErrorBox('CutBot 核心已退出', '请重新打开 CutBot。若反复退出，请检查 FFmpeg 和引擎配置。');
        app.quit();
      });
      window = await createWindow(core);
      await window.loadURL(`${core.origin}/`);
    } catch (error) {
      dialog.showErrorBox('CutBot 无法启动', error.message);
      app.quit();
    }
  });
}
