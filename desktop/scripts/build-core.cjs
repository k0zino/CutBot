const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const repo = path.resolve(__dirname, '..', '..');

// Always rebuild the embedded console. A previous checkout may have left a
// perfectly valid dist/index.html pointing at an obsolete editor bundle.
function buildWeb() {
  const web = path.join(repo, 'web');
  const cli = process.env.npm_execpath;
  function npm(...args) {
    const result = spawnSync(cli ? process.execPath : 'npm', cli ? [cli, ...args] : args, {
      cwd: web, stdio: 'inherit', windowsHide: true,
    });
    if (result.error) throw result.error;
    if (result.status !== 0) throw new Error(`CutBot console npm ${args.join(' ')} failed`);
  }
  if (!fs.existsSync(path.join(web, 'node_modules'))) npm('ci');
  npm('run', 'build');
}

function buildCore({ release = false } = {}) {
  buildWeb();
  const target = path.join(repo, 'target');
  const args = ['build', '--locked', '--target-dir', target];
  if (release) args.push('--release');
  const result = spawnSync('cargo', args, { cwd: repo, stdio: 'inherit', windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error('CutBot Rust build failed');
  const binary = process.platform === 'win32' ? 'cutbot-harness.exe' : 'cutbot-harness';
  return path.join(target, release ? 'release' : 'debug', binary);
}

if (require.main === module) buildCore();
module.exports = { buildCore, buildWeb, repo };
