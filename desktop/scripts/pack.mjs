import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { packager } from '@electron/packager';
import { buildCore, repo } from './build-core.cjs';

const desktop = path.join(repo, 'desktop');
const manifest = JSON.parse(await readFile(path.join(desktop, 'package.json'), 'utf8'));
const binary = buildCore({ release: true });
const bundles = await packager({
  dir: desktop,
  out: path.join(repo, 'target', 'desktop'),
  tmpdir: path.join(repo, 'target'),
  name: manifest.productName,
  executableName: 'CutBot',
  electronVersion: manifest.devDependencies.electron,
  download: { cacheRoot: path.join(repo, 'target', 'electron-cache') },
  ...(process.env.ELECTRON_ZIP_DIR ? { electronZipDir: path.resolve(process.env.ELECTRON_ZIP_DIR) } : {}),
  platform: process.platform,
  arch: process.arch,
  asar: true,
  extraResource: [binary, path.join(repo, 'LICENSE')],
  ignore: [/^\/(node_modules|scripts|test)(?:\/|$)/],
  overwrite: true,
});
for (const bundle of bundles) console.log(`CutBot desktop: ${bundle}`);
