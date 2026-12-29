#!/usr/bin/env node
// Deterministic zero-dep PNG pixel & layout verifier for UI mockups and diagrams.
// Usage: node product-design/verify/mockup-verify.mjs [--verify-changed] [--dark-only] <image.png ...>
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { execSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

function paeth(a, b, c) {
  const p = a + b - c;
  const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
  return (pa <= pb && pa <= pc) ? a : (pb <= pc ? b : c);
}

export function decodePng(buf) {
  const sig = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  if (!Buffer.isBuffer(buf) || buf.length < 33 || !buf.subarray(0, 8).equals(sig)) {
    throw new Error('Not a valid PNG buffer');
  }
  let off = 8, width = 0, height = 0, bitDepth = 0, colorType = 0;
  const idat = [];
  while (off + 8 <= buf.length) {
    const len = buf.readUInt32BE(off);
    const type = buf.subarray(off + 4, off + 8).toString('ascii');
    const data = buf.subarray(off + 8, off + 8 + len);
    off += 12 + len;
    if (type === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      bitDepth = data[8];
      colorType = data[9];
    } else if (type === 'IDAT') {
      idat.push(data);
    } else if (type === 'IEND') {
      break;
    }
  }
  if (!width || !height || bitDepth !== 8) {
    throw new Error(`Unsupported PNG geometry (${width}x${height} depth=${bitDepth})`);
  }
  const channels = colorType === 6 ? 4 : colorType === 2 ? 3 : colorType === 4 ? 2 : colorType === 0 ? 1 : 0;
  if (!channels) throw new Error(`Unsupported PNG colorType=${colorType}`);
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const stride = width * channels;
  const rgba = new Uint8Array(width * height * 4);
  const prev = new Uint8Array(stride);
  const cur = new Uint8Array(stride);
  let pos = 0;
  for (let y = 0; y < height; y++) {
    const filter = raw[pos++];
    for (let x = 0; x < stride; x++) {
      const v = raw[pos++];
      const a = x >= channels ? cur[x - channels] : 0;
      const b = prev[x];
      const c = x >= channels ? prev[x - channels] : 0;
      cur[x] = (filter === 0 ? v : filter === 1 ? v + a : filter === 2 ? v + b : filter === 3 ? v + ((a + b) >> 1) : v + paeth(a, b, c)) & 0xff;
    }
    prev.set(cur);
    for (let x = 0; x < width; x++) {
      const si = x * channels, di = (y * width + x) * 4;
      if (channels === 4) { rgba[di] = cur[si]; rgba[di + 1] = cur[si + 1]; rgba[di + 2] = cur[si + 2]; rgba[di + 3] = cur[si + 3]; }
      else if (channels === 3) { rgba[di] = cur[si]; rgba[di + 1] = cur[si + 1]; rgba[di + 2] = cur[si + 2]; rgba[di + 3] = 255; }
      else if (channels === 2) { rgba[di] = rgba[di + 1] = rgba[di + 2] = cur[si]; rgba[di + 3] = cur[si + 1]; }
      else { rgba[di] = rgba[di + 1] = rgba[di + 2] = cur[si]; rgba[di + 3] = 255; }
    }
  }
  return { width, height, rgba };
}

function relLum(r, g, b) {
  const lin = v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function rowUniformity(rgba, width, y, x0, x1) {
  const mid = (y * width + ((x0 + x1) >> 1)) * 4;
  const r0 = rgba[mid], g0 = rgba[mid + 1], b0 = rgba[mid + 2];
  let same = 0, total = 0;
  for (let x = x0; x < x1; x++) {
    const i = (y * width + x) * 4;
    if (Math.abs(rgba[i] - r0) + Math.abs(rgba[i + 1] - g0) + Math.abs(rgba[i + 2] - b0) <= 18) same++;
    total++;
  }
  return total ? same / total : 0;
}

function colUniformity(rgba, width, height, x, y0, y1) {
  const mid = (((y0 + y1) >> 1) * width + x) * 4;
  const r0 = rgba[mid], g0 = rgba[mid + 1], b0 = rgba[mid + 2];
  let same = 0, total = 0;
  for (let y = y0; y < y1; y++) {
    const i = (y * width + x) * 4;
    if (Math.abs(rgba[i] - r0) + Math.abs(rgba[i + 1] - g0) + Math.abs(rgba[i + 2] - b0) <= 18) same++;
    total++;
  }
  return total ? same / total : 0;
}

function longestContiguousRun(flags, minLen) {
  let run = 0, best = 0;
  for (const f of flags) { run = f ? run + 1 : 0; if (run > best) best = run; }
  return best >= minLen;
}

export function verifyMockupPngBuffer(buf, label = 'mockup.png', { darkOnly = false } = {}) {
  const { width, height, rgba } = decodePng(buf);
  const failures = [];
  let sumLum = 0, brightPx = 0, totalPx = 0;
  const stepX = Math.max(1, Math.floor(width / 160)), stepY = Math.max(1, Math.floor(height / 120));
  for (let y = 0; y < height; y += stepY) {
    for (let x = 0; x < width; x += stepX) {
      const i = (y * width + x) * 4;
      const lum = relLum(rgba[i], rgba[i + 1], rgba[i + 2]);
      sumLum += lum;
      if (lum > 0.45) brightPx++;
      totalPx++;
    }
  }
  const meanLum = sumLum / Math.max(1, totalPx);
  const brightRatio = brightPx / Math.max(1, totalPx);
  if (darkOnly && (meanLum > 0.25 || brightRatio > 0.40)) {
    failures.push(`${label}: light-mode or bright poster background (meanLum=${meanLum.toFixed(3)}, brightRatio=${(brightRatio * 100).toFixed(1)}%)`);
  }

  // Catch 4-in-1 / 2x2 comparison posters (simultaneous center horizontal + vertical gutter cross).
  const yLo = Math.floor(height * 0.42), yHi = Math.ceil(height * 0.58);
  const xLo = Math.floor(width * 0.42), xHi = Math.ceil(width * 0.58);
  const hUniform = [];
  for (let y = yLo; y < yHi; y++) hUniform.push(rowUniformity(rgba, width, y, Math.floor(width * 0.04), Math.ceil(width * 0.96)) >= 0.94);
  const vUniform = [];
  for (let x = xLo; x < xHi; x++) vUniform.push(colUniformity(rgba, width, height, x, Math.floor(height * 0.04), Math.ceil(height * 0.96)) >= 0.94);
  if (longestContiguousRun(hUniform, Math.max(4, Math.floor(height * 0.015))) && longestContiguousRun(vUniform, Math.max(4, Math.floor(width * 0.015)))) {
    failures.push(`${label}: multi-panel / 4-in-1 grid gutter detected across center horizontal & vertical bands`);
  }

  // Catch slide-title / poster banners above an inset framed card (centered header over symmetric 24%+ outer margins + blank divider band).
  const topEnd = Math.floor(height * 0.14);
  const marginX = Math.max(8, Math.floor(width * 0.24));
  let headerRows = 0, bandRows = 0;
  for (let y = Math.floor(height * 0.02); y < topEnd; y++) {
    const leftU = rowUniformity(rgba, width, y, 0, marginX);
    const rightU = rowUniformity(rgba, width, y, width - marginX, width);
    const midU = rowUniformity(rgba, width, y, marginX, width - marginX);
    if (leftU >= 0.97 && rightU >= 0.97 && midU < 0.90) headerRows++;
  }
  for (let y = Math.floor(height * 0.06); y < Math.floor(height * 0.22); y++) {
    if (rowUniformity(rgba, width, y, 0, width) >= 0.97) bandRows++;
  }
  const lx = Math.floor(width * 0.03), rx = Math.floor(width * 0.97), by = Math.floor(height * 0.50);
  const li = (by * width + lx) * 4, ri = (by * width + rx) * 4;
  const sameOuterEdges = Math.abs(rgba[li] - rgba[ri]) + Math.abs(rgba[li + 1] - rgba[ri + 1]) + Math.abs(rgba[li + 2] - rgba[ri + 2]) <= 12;
  const belowL = colUniformity(rgba, width, height, lx, Math.floor(height * 0.25), Math.floor(height * 0.90));
  const belowR = colUniformity(rgba, width, height, rx, Math.floor(height * 0.25), Math.floor(height * 0.90));
  if (headerRows >= 4 && bandRows >= Math.max(4, Math.floor(height * 0.015)) && sameOuterEdges && belowL >= 0.95 && belowR >= 0.95) {
    failures.push(`${label}: presentation slide-header banner detected above inset framed UI`);
  }

  return { ok: failures.length === 0, width, height, meanLum: +meanLum.toFixed(4), brightRatio: +brightRatio.toFixed(4), failures };
}

export function verifyMockupPng(filePath, opts = {}) {
  return verifyMockupPngBuffer(fs.readFileSync(filePath), path.basename(filePath), opts);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const darkOnly = args.includes('--dark-only');
  let files = args.filter(a => !a.startsWith('--'));
  if (args.includes('--verify-changed')) {
    try {
      const out = execSync('git diff --name-only --diff-filter=ACMR HEAD -- "*.png"', { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
      files.push(...out.split('\n').map(s => s.trim()).filter(f => f && fs.existsSync(f) && /mockup|poster|wireframe/i.test(f)));
    } catch {}
  }
  if (!files.length) {
    console.log('PASS: mockup-verify found no changed mockup PNGs to check.');
    process.exit(0);
  }
  const errs = [];
  for (const f of files) {
    const res = verifyMockupPng(f, { darkOnly });
    errs.push(...res.failures);
  }
  if (errs.length) {
    console.error(`FAIL (${errs.length} mockup violation(s)):\n- ${errs.join('\n- ')}`);
    process.exit(1);
  }
  console.log(`PASS: mockup-verify verified ${files.length} image(s).`);
}
