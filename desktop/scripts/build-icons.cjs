// Regenerate the checked-in launcher icons from cutbot.svg. Only this design
// step needs an FFmpeg build with librsvg. Normal builds use the ready assets.
'use strict';
const { execFileSync } = require('node:child_process');
const { writeFileSync } = require('node:fs');
const { join } = require('node:path');

const dir = join(__dirname, '..', 'icons');
const cache = new Map();
function png(size) {
  if (!cache.has(size)) {
    const bytes = execFileSync('ffmpeg', [
      '-loglevel', 'error', '-c:v', 'librsvg', '-width', String(size), '-height', String(size),
      '-i', join(dir, 'cutbot.svg'), '-frames:v', '1', '-pix_fmt', 'rgba', '-c:v', 'png',
      '-f', 'image2pipe', 'pipe:1',
    ]);
    if (bytes.readUInt32BE(16) !== size || bytes.readUInt32BE(20) !== size) {
      throw new Error(`Expected ${size}×${size} PNG`);
    }
    cache.set(size, bytes);
  }
  return cache.get(size);
}

// Windows ICO directory followed by one PNG per resolution.
function ico(sizes) {
  const header = Buffer.alloc(6 + 16 * sizes.length);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(sizes.length, 4);
  let offset = header.length;
  const images = sizes.map((size, index) => {
    const bytes = png(size);
    const entry = 6 + index * 16;
    header[entry] = header[entry + 1] = size === 256 ? 0 : size;
    header.writeUInt16LE(1, entry + 4);
    header.writeUInt16LE(32, entry + 6);
    header.writeUInt32LE(bytes.length, entry + 8);
    header.writeUInt32LE(offset, entry + 12);
    offset += bytes.length;
    return bytes;
  });
  return Buffer.concat([header, ...images]);
}

// ICNS uses big-endian chunks. The last four types are Retina representations.
function chunk(type, data) {
  const header = Buffer.alloc(8);
  header.write(type, 0, 4, 'ascii');
  header.writeUInt32BE(8 + data.length, 4);
  return Buffer.concat([header, data]);
}
const types = {
  icp4: 16, icp5: 32, icp6: 64, ic07: 128, ic08: 256, ic09: 512, ic10: 1024,
  ic11: 32, ic12: 64, ic13: 256, ic14: 512,
};
const chunks = Object.entries(types).map(([type, size]) => chunk(type, png(size)));
const toc = chunk('TOC ', Buffer.concat(chunks.map(item => item.subarray(0, 8))));
const windows = ico([16, 20, 24, 32, 40, 48, 64, 128, 256]);
writeFileSync(join(dir, 'cutbot.png'), png(512));
writeFileSync(join(dir, 'cutbot.ico'), windows);
writeFileSync(join(dir, 'cutbot.icns'), chunk('icns', Buffer.concat([toc, ...chunks])));
