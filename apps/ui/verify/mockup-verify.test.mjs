import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { verifyMockupPngBuffer } from './mockup-verify.mjs';

const CLI = path.join(path.dirname(fileURLToPath(import.meta.url)), 'mockup-verify.mjs');

function crc32(buf) {
  let c = 0xffffffff;
  for (const b of buf) {
    c ^= b;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function makeChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const t = Buffer.from(type, 'ascii');
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([t, data])), 0);
  return Buffer.concat([len, t, data, crc]);
}

function encodePng(w, h, paint) {
  const raw = Buffer.alloc(h * (1 + w * 4));
  for (let y = 0; y < h; y++) {
    raw[y * (1 + w * 4)] = 0;
    for (let x = 0; x < w; x++) {
      const [r, g, b, a = 255] = paint(x, y, w, h);
      const off = y * (1 + w * 4) + 1 + x * 4;
      raw[off] = r; raw[off + 1] = g; raw[off + 2] = b; raw[off + 3] = a;
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8; ihdr[9] = 6;
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    makeChunk('IHDR', ihdr),
    makeChunk('IDAT', zlib.deflateSync(raw)),
    makeChunk('IEND', Buffer.alloc(0)),
  ]);
}

test('mockup-verify allows clean light & dark UIs by default, gates dark-only via opt-in, and always rejects 4-in-1/slide-header posters', () => {
  // 1. Clean full-screen obsidian dark app UI (left sidebar + top tabs + content rows across full width)
  const clean = encodePng(200, 140, (x, y) => {
    if (x < 45) return (y % 18 === 6 && x > 8 && x < 38) ? [220, 224, 232] : [18, 19, 24];
    if (x === 45) return [40, 42, 50];
    if (y < 24) return (x > 60 && x < 110 && y > 8 && y < 16) ? [91, 155, 248] : [14, 15, 18];
    if (y >= 40 && y <= 125 && x >= 60 && x <= 185 && y % 22 < 10) return [30, 32, 38];
    return [14, 15, 18];
  });
  const okRes = verifyMockupPngBuffer(clean, 'clean.png');
  assert.equal(okRes.ok, true, `expected clean dark UI to pass by default: ${JSON.stringify(okRes)}`);
  assert.equal(verifyMockupPngBuffer(clean, 'clean.png', { darkOnly: true }).ok, true);

  // 2. Clean light-mode UI passes by default and fails ONLY when { darkOnly: true } / --dark-only is opted in
  const bright = encodePng(200, 140, (x, y) => (x > 20 && x < 180 && y > 20 && y < 120) ? [245, 247, 250] : [255, 255, 255]);
  const lightDefault = verifyMockupPngBuffer(bright, 'bright.png');
  assert.equal(lightDefault.ok, true, `expected light-mode mockup to pass by default: ${JSON.stringify(lightDefault)}`);
  const lightStrict = verifyMockupPngBuffer(bright, 'bright.png', { darkOnly: true });
  assert.equal(lightStrict.ok, false, 'expected light-mode mockup to fail with { darkOnly: true }');
  assert.ok(lightStrict.failures.some(f => f.includes('light-mode or bright poster background')));

  // CLI --dark-only gate check
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'mockup-verify-'));
  try {
    const lightPath = path.join(tmp, 'light-mockup.png');
    fs.writeFileSync(lightPath, bright);
    const passOut = execFileSync(process.execPath, [CLI, lightPath], { encoding: 'utf8' });
    assert.match(passOut, /^PASS:/);
    let failedDarkOnly = false;
    try {
      execFileSync(process.execPath, [CLI, '--dark-only', lightPath], { encoding: 'utf8', stdio: 'pipe' });
    } catch (err) {
      failedDarkOnly = err.status === 1 && String(err.stderr).includes('light-mode or bright poster background');
    }
    assert.ok(failedDarkOnly, 'expected CLI --dark-only to reject light-mode mockup');
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }

  // 3. 4-in-1 2x2 comparison grid poster still fails by default (both dark and light)
  const grid = encodePng(200, 140, (x, y) => {
    if (Math.abs(x - 100) <= 4 || Math.abs(y - 70) <= 4) return [12, 13, 16];
    return ((x + y) % 13 === 0) ? [91, 155, 248] : [26, 28, 34];
  });
  const gridRes = verifyMockupPngBuffer(grid, 'grid.png');
  assert.equal(gridRes.ok, false);
  assert.ok(gridRes.failures.some(f => f.includes('multi-panel / 4-in-1 grid gutter')));

  // 4. Slide-header poster above inset framed card still fails by default
  const slide = encodePng(200, 140, (x, y) => {
    if (y >= 5 && y <= 14 && x >= 65 && x <= 135 && x % 3 !== 0) return [230, 232, 236];
    if (y >= 32 && y <= 130 && x >= 22 && x <= 178) return ((x + y) % 11 === 0) ? [91, 155, 248] : [24, 26, 32];
    return [10, 11, 14];
  });
  const slideRes = verifyMockupPngBuffer(slide, 'slide.png');
  assert.equal(slideRes.ok, false);
  assert.ok(slideRes.failures.some(f => f.includes('slide-header banner')));
});
