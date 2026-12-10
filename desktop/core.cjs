const { spawn } = require('node:child_process');
const { randomBytes } = require('node:crypto');
const { createInterface } = require('node:readline');

const SESSION_HEADER = 'x-cutbot-desktop-session';

async function startCore({ binary, workspace, dataDir, extraEnv = {} }) {
  const key = randomBytes(32).toString('hex');
  const child = spawn(binary, ['serve-desktop'], {
    cwd: workspace,
    env: { ...process.env, CUTBOT_ROOT: workspace, CUTBOT_DATA_DIR: dataDir, ...extraEnv },
    windowsHide: true,
    // Don't relay raw configuration/engine diagnostics to the desktop session.
    stdio: ['pipe', 'pipe', 'ignore'],
  });
  const exited = new Promise(resolve => {
    child.once('exit', (code, signal) => resolve({ code, signal }));
    child.once('error', () => resolve({ code: null, signal: null }));
  });
  child.stdin.on('error', () => { /* A startup failure can close the pipe before the key is written. */ });
  const reader = createInterface({ input: child.stdout });
  const port = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      // No renderer is connected yet, so there is no project write to interrupt.
      child.kill();
      reject(new Error('Rust 核心启动超时。请检查本机引擎和配置。'));
    }, 45000);
    reader.on('line', line => {
      const port = Number(/^CUTBOT_DESKTOP_READY ([0-9]{1,5})$/.exec(line)?.[1]);
      if (port > 0 && port <= 65535) {
        clearTimeout(timer);
        resolve(port);
      }
    });
    exited.then(() => {
      clearTimeout(timer);
      reader.close();
      reject(new Error('Rust 核心未能启动。请检查 CutBot 配置和本机引擎。'));
    });
    child.stdin.write(`${key}\n`);
  });

  return {
    origin: `http://127.0.0.1:${port}`,
    key,
    exited,
    stop() {
      // EOF requests graceful shutdown. Accepted native writes are allowed to finish.
      child.stdin.end();
      return exited;
    },
  };
}

module.exports = { SESSION_HEADER, startCore };
