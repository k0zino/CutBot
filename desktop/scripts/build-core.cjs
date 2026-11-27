const { spawnSync } = require('node:child_process');
const path = require('node:path');

const repo = path.resolve(__dirname, '..', '..');

function buildCore({ release = false } = {}) {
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
module.exports = { buildCore, repo };
