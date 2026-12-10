import { access, cp, mkdir, mkdtemp, readFile, readdir, rm } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { packager } from '@electron/packager';
import { buildCore, repo } from './build-core.cjs';

const desktop = path.join(repo, 'desktop');
const manifest = JSON.parse(await readFile(path.join(desktop, 'package.json'), 'utf8'));
const binary = buildCore({ release: true });
const icon = { darwin: 'cutbot.icns', win32: 'cutbot.ico' }[process.platform];
const extraResource = [binary, path.join(repo, 'LICENSE')];
const runtime = process.env.CUTBOT_TTS_RUNTIME_DIR;
const staging = runtime ? await mkdtemp(path.join(repo, 'target', 'tts-package-')) : null;

try {
  if (staging) {
    const source = path.resolve(runtime);
    const name = `sherpa-onnx-offline-tts${process.platform === 'win32' ? '.exe' : ''}`;
    const bundled = path.join(staging, 'sherpa-onnx');
    const bin = path.join(source, 'bin');
    await access(path.join(bin, name));
    await mkdir(path.join(bundled, 'bin'), { recursive: true });
    await cp(path.join(source, 'LICENSE'), path.join(bundled, 'LICENSE'));
    const files = (await readdir(bin)).filter(file => file === name || file.toLowerCase().endsWith('.dll'));
    for (const file of files) await cp(path.join(bin, file), path.join(bundled, 'bin', file));
    for (const dir of ['lib', 'licenses']) {
      if (existsSync(path.join(source, dir))) {
        await cp(path.join(source, dir), path.join(bundled, dir), { recursive: true, verbatimSymlinks: true });
      }
    }
    extraResource.push(bundled);
  }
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
    ...(icon ? { icon: path.join(desktop, 'icons', icon) } : {}),
    extraResource,
    ignore: [/^\/(node_modules|scripts|test)(?:\/|$)/, /^\/icons\/cutbot\.(ico|icns|svg)$/],
    overwrite: true,
  });
  for (const bundle of bundles) console.log(`CutBot desktop: ${bundle}`);
} finally {
  if (staging) await rm(staging, { recursive: true, force: true });
}
