const { spawn } = require('node:child_process');
const path = require('node:path');
const { buildCore, repo } = require('./build-core.cjs');

buildCore();
const child = spawn(require('electron'), [...process.argv.slice(2), path.join(repo, 'desktop')], { cwd: repo, stdio: 'inherit' });
child.on('exit', code => { process.exitCode = code ?? 1; });
child.on('error', error => { console.error(error.message); process.exitCode = 1; });
