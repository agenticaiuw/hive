import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { auditDeslopUrl, auditGitDiff, auditStaticSource, CHECK_GROUPS, parseGitDiffAddedLines } from './deslop-verify.mjs';
import { findChrome } from './headless-browser.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CLI = path.join(HERE, 'deslop-verify.mjs');

const SLOP_HTML = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<style>
  body { margin: 0; font-family: system-ui, sans-serif; background: #0d1016; color: #e8edf5; }
  .hero-grid { background-image: repeating-linear-gradient(90deg, rgba(255,255,255,0.06) 0 1px, transparent 1px 24px), repeating-linear-gradient(0deg, rgba(255,255,255,0.06) 0 1px, transparent 1px 24px); background-size: 24px 24px; padding: 16px; }
  .outer-card { border: 1px solid #445066; border-radius: 18px; padding: 12px; margin: 12px; background: #141923; }
  .section-box { border: 1px solid #445066; border-radius: 18px; padding: 10px; margin-bottom: 10px; }
  .row-box { border: 1px solid #445066; padding: 8px; margin: 6px 0; display: flex; justify-content: space-between; }
  .value-box { border: 1px solid #445066; padding: 2px 8px; border-radius: 6px; }
  .accent-stripe { border-left: 4px solid #3b82f6; padding: 8px; margin: 8px 0; }
  .grad-box { background: linear-gradient(135deg, #6366f1, #ec4899); box-shadow: 0 8px 24px rgba(99,102,241,0.5); padding: 12px; border-radius: 10px; }
  @keyframes pulseRing { 0% { opacity: 1; } 50% { opacity: 0.3; } 100% { opacity: 1; } }
  .status-dot { width: 8px; height: 8px; border-radius: 50%; background: #22c55e; display: inline-block; animation: pulseRing 1.5s infinite; }
  .eyebrow { text-transform: uppercase; font-size: 11px; letter-spacing: 0.08em; }
  .badge { background: rgba(59,130,246,0.2); border-radius: 999px; padding: 2px 8px; font-size: 12px; }
  .btn-primary { background: #2563eb; color: #ffffff; border: 0; padding: 8px 14px; border-radius: 8px; }
  nav a { font-family: ui-monospace, Menlo, monospace; font-weight: 400; padding: 6px 10px; display: inline-block; }
  nav a.active { font-weight: 700; }
  .fade-hidden { opacity: 0; transition: opacity 0.4s ease; }
  .scroll-pane { height: 60px; overflow-y: scroll; }
  .form-stack { display: flex; flex-direction: column; gap: 6px; width: 320px; }
  .form-stack .offset-field { margin-left: 6px; }
  .modal { position: fixed; top: 10px; right: 10px; width: 160px; background: #1e2430; padding: 8px; }
  .toast { padding: 6px 10px; background: #163020; margin: 4px; }
  .list-row { display: flex; justify-content: space-between; width: 420px; padding: 6px 0; }
  .s1 { font-size: 10px; } .s2 { font-size: 13px; } .s3 { font-size: 16px; }
  .s4 { font-size: 19px; } .s5 { font-size: 23px; } .s6 { font-size: 29px; }
</style>
</head>
<body>
  <nav><a class="active" href="#a">Tab A</a><a href="#b">Tab B</a></nav>
  <div class="hero-grid">
    <div class="eyebrow">Feature Overview</div>
    <span class="s1">01</span>
    <p class="s2">¶ Section · Item</p>
    <p class="s3">🚀 Launch metric</p>
    <span class="s4 IconSparkles" data-icon="sparkles">✨</span>
    <span class="s5">Heading</span>
    <span class="s6">Hero</span>
    <span class="status-dot"></span>
  </div>
  <div class="outer-card card">
    <div class="section-box">
      <div class="row-box">
        <span>Metric A</span>
        <span class="value-box">$120</span>
      </div>
    </div>
    <div class="accent-stripe">Accent row</div>
    <div class="grad-box">Gradient card</div>
    <p>
      This card intentionally contains far too many explanatory words repeating obvious information over and over
      so the deterministic text density check reliably catches prose bloat inside a compact interface container.
      Adding extra paragraphs, verbose helper notes, redundant status sentences, repeated descriptions, and unnecessary
      narrative filler makes every screen harder to scan and violates minimal copy discipline across cards and panels.
      Users should never have to wade through a hundred words of boilerplate just to perform a simple single action
      inside a dashboard card or settings panel when concise literal labels already convey the complete state.
    </p>
    <div>
      <span>a</span><span>b</span><span>c</span><span>d</span><span>e</span><span>f</span>
      <span>g</span><span>h</span><span>i</span><span>j</span><span>k</span><span>l</span>
      <span>m</span><span>n</span><span>o</span><span>p</span><span>q</span><span>r</span><span>s</span>
    </div>
    <button class="btn-primary">Create item →</button>
    <button class="btn-primary">Export data</button>
  </div>
  <ul class="list">
    <li class="list-row"><span>Alpha</span><span class="badge">Active</span><a href="#1">View</a></li>
    <li class="list-row"><span>Beta</span><span class="badge">Active</span><a href="#2">View</a></li>
    <li class="list-row"><span>Gamma</span><span class="badge">Active</span><a href="#3">View</a></li>
  </ul>
  <form class="form-stack">
    <div class="field">
      <label for="f1">Account</label>
      <small>Choose the account you would like to use.</small>
      <input id="f1" value="Checking">
    </div>
    <div class="offset-field"><input value="Offset"></div>
    <div><select><option>CSV</option></select></div>
    <div><button type="button">Save</button></div>
  </form>
  <table>
    <tr><td>North</td><td>$1,118.10</td></tr>
    <tr><td>South</td><td>$96.50</td></tr>
  </table>
  <svg class="chart" width="120" height="40"><defs><linearGradient id="g"></linearGradient></defs><path d="M0 30 C 40 0, 80 40, 120 10" stroke="#fff" fill="none"/></svg>
  <div class="fade-hidden">Hidden until scroll</div>
  <div class="scroll-pane"><div style="height:240px">Long scrollable inner content</div></div>
  <dialog open class="modal">Modal 1<dialog open class="modal">Modal 2</dialog></dialog>
  <div class="toast" role="status">Saved 1</div>
  <div class="toast" role="status">Saved 2</div>
</body>
</html>`;

const CLEAN_HTML = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<style>
  * { box-sizing: border-box; }
  body { margin: 0; font-family: Inter, system-ui, sans-serif; background: #0c0f14; color: #e6ebf2; font-size: 14px; line-height: 1.45; }
  main { max-width: 680px; margin: 24px auto; padding: 0 20px; }
  h1 { font-size: 20px; font-weight: 600; margin: 0 0 12px; }
  nav { display: flex; gap: 16px; border-bottom: 1px solid rgba(255,255,255,0.08); margin-bottom: 16px; }
  nav a { color: #9aa4b2; text-decoration: none; padding: 8px 0; font-size: 14px; font-weight: 500; }
  nav a.active { color: #e6ebf2; border-bottom: 2px solid #5b9bf8; font-weight: 500; }
  .card { border: 1px solid rgba(255,255,255,0.1); border-radius: 16px; padding: 12px; background: #12161e; margin-bottom: 16px; }
  .media { border-radius: 4px; height: 80px; background: #1a2130; margin-bottom: 10px; }
  .list { list-style: none; padding: 0; margin: 0; }
  .list-row { display: flex; justify-content: space-between; align-items: center; padding: 10px 0; border-bottom: 1px solid rgba(255,255,255,0.08); cursor: pointer; }
  .list-row:last-child { border-bottom: 0; }
  .badge-alert { background: rgba(239,68,68,0.18); color: #fca5a5; border-radius: 999px; padding: 2px 8px; font-size: 12px; }
  .form-stack { display: flex; flex-direction: column; gap: 10px; width: 320px; margin-bottom: 16px; }
  .field { display: flex; flex-direction: column; gap: 4px; }
  input { background: #161b24; border: 1px solid rgba(255,255,255,0.12); color: #e6ebf2; border-radius: 6px; padding: 8px 10px; font-size: 14px; }
  .btn-primary { background: #5b9bf8; color: #09101c; border: 0; border-radius: 6px; padding: 8px 14px; font-size: 14px; font-weight: 500; width: fit-content; }
  table { width: 100%; border-collapse: collapse; margin-bottom: 16px; }
  td { padding: 8px 0; border-bottom: 1px solid rgba(255,255,255,0.08); font-size: 14px; }
  td.num { text-align: right; font-variant-numeric: tabular-nums; }
  .scroll-pane { height: 80px; overflow-y: auto; scrollbar-width: thin; }
</style>
</head>
<body>
  <main>
    <nav><a class="active" href="#overview">Overview</a><a href="#billing">Billing</a></nav>
    <h1>Account summary</h1>
    <article class="card">
      <div class="media"></div>
      <ul class="list">
        <li class="list-row" onclick="void 0"><span>Rotterdam to Oslo</span><span>Dec 18</span></li>
        <li class="list-row" onclick="void 0"><span>Porto to Dublin</span><span>Dec 23</span></li>
        <li class="list-row" onclick="void 0"><span>Antwerp to Bergen</span><span class="badge-alert">Delayed</span></li>
        <li class="list-row" onclick="void 0"><span>Lisbon to Cork</span><span>Dec 17</span></li>
      </ul>
    </article>
    <form class="form-stack">
      <div class="field"><label for="c1">Company</label><input id="c1" value="Northwind"></div>
      <div class="field"><label for="c2">Contact</label><input id="c2" value="Ada"></div>
      <button class="btn-primary" type="submit">Add client</button>
    </form>
    <table>
      <tr><td>Northwind</td><td class="num">$1,118.10</td></tr>
      <tr><td>Alder Studio</td><td class="num">$96.50</td></tr>
    </table>
    <svg class="chart" width="120" height="40"><path d="M0 30 L 60 15 L 120 10" stroke="#5b9bf8" fill="none"/><rect x="58" y="13" width="4" height="4" fill="#5b9bf8"/></svg>
    <div class="scroll-pane"><div style="height:200px">Clean scrollable area</div></div>
  </main>
</body>
</html>`;

test('static audit catches nested borders, card bloat, and ornamentation slop', () => {
  const res = auditStaticSource(SLOP_HTML, 'slop.html');
  const codes = new Set(res.violations.map(v => v.code));
  for (const expected of [
    'nested-border-depth',
    'colored-left-border',
    'card-word-bloat',
    'card-element-bloat',
    'grid-background',
    'decorative-gradient',
    'button-arrow',
    'sparkle-icon',
    'unusual-glyph-or-separator',
    'raw-select',
    'nested-modals',
  ]) {
    assert.ok(codes.has(expected), `expected static violation "${expected}", got: ${[...codes].join(', ')}`);
  }
  const nested = res.violations.filter(v => v.code === 'nested-border-depth');
  assert.ok(nested.some(v => v.message.includes('depth=4')), `expected depth=4 nested border chain, got: ${nested.map(x => x.message).join(' | ')}`);
});

test('static audit passes clean flat hairline fixture with zero violations', () => {
  const res = auditStaticSource(CLEAN_HTML, 'clean.html');
  assert.deepEqual(res.violations, []);
});

test('CLI static mode exits 1 on slop fixture and 0 on clean fixture across check groups', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-test-'));
  try {
    const slopPath = path.join(tmp, 'slop.html');
    const cleanPath = path.join(tmp, 'clean.html');
    fs.writeFileSync(slopPath, SLOP_HTML);
    fs.writeFileSync(cleanPath, CLEAN_HTML);

    const okOut = execFileSync(process.execPath, [CLI, '--static', cleanPath], { encoding: 'utf8' });
    assert.match(okOut, /PASSED/);

    for (const grp of ['nested-borders', 'density', 'ornamentation', 'interaction']) {
      let failed = false;
      try {
        execFileSync(process.execPath, [CLI, '--static', slopPath, '--check', grp], { encoding: 'utf8', stdio: 'pipe' });
      } catch (err) {
        failed = err.status === 1 && String(err.stderr || '').includes(`[${grp}/`);
      }
      assert.ok(failed, `expected CLI --check ${grp} to fail on slop.html`);
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('DOM/CSS geometry audit catches full deslop-ui catalog on slop fixture and passes clean fixture', async t => {
  const chrome = findChrome();
  if (!chrome) return t.skip('headless Chromium not installed');
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-dom-test-'));
  try {
    const slopPath = path.join(tmp, 'slop.html');
    const cleanPath = path.join(tmp, 'clean.html');
    fs.writeFileSync(slopPath, SLOP_HTML);
    fs.writeFileSync(cleanPath, CLEAN_HTML);

    const slopRes = await auditDeslopUrl(slopPath, { chromePath: chrome });
    const codes = new Set(slopRes.violations.map(v => v.code));
    for (const expected of [
      'nested-border-depth',
      'colored-left-border',
      'concentric-corners',
      'card-word-bloat',
      'card-element-bloat',
      'input-multi-label',
      'routine-badge-ratio',
      'decorative-gradient',
      'chromatic-glow',
      'grid-background',
      'pulsing-dot',
      'emoji-icon',
      'sparkle-icon',
      'uppercase-eyebrow',
      'unusual-glyph-or-separator',
      'zero-padded-marker',
      'button-arrow',
      'multiple-primary-buttons',
      'font-size-budget',
      'mono-nav-control',
      'curved-or-gradient-chart',
      'ragged-alignment',
      'unaligned-numbers',
      'weight-shift-selection',
      'scroll-fade-trap',
      'unstyled-scrollbar',
      'nested-modals',
      'raw-select',
      'stacked-toasts',
      'non-clickable-row',
    ]) {
      assert.ok(codes.has(expected), `expected DOM violation "${expected}", got: ${[...codes].join(', ')}`);
    }
    assert.ok(slopRes.metrics.nestedBorders.some(x => x.depth >= 4), `expected depth>=4 nested border, got ${JSON.stringify(slopRes.metrics.nestedBorders)}`);

    const cleanRes = await auditDeslopUrl(cleanPath, { chromePath: chrome });
    assert.deepEqual(cleanRes.violations, [], `expected 0 violations on clean fixture, got: ${JSON.stringify(cleanRes.violations)}`);
    assert.equal(CHECK_GROUPS.length, 5);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('static audit excludes visually-hidden file inputs, sr-only/aria-hidden controls, and hidden backing selects while catching real traps', () => {
  const html = `<!doctype html>
<html><body>
  <input id="files" type="file" multiple style="position:fixed;left:-9999px;top:0;width:1px;height:1px;opacity:0;pointer-events:none">
  <textarea class="sr-only" style="opacity:0"></textarea>
  <div aria-hidden="true" style="opacity:0">Decorative spacer</div>
  <div class="tooltip" role="tooltip" style="opacity:0">Hint</div>
  <!-- @rule-exempt:hive.no-native-dropdowns-or-sheets reason="hidden backing controls" --><select id="provider" hidden><option>a</option></select>
  <select id="effort" style="display:none"><option>b</option></select>
  <div style="opacity:0;transition:opacity 0.3s">Real scroll fade trap</div>
  <select id="visible-raw"><option>c</option></select>
</body></html>`;
  const res = auditStaticSource(html, 'mixed.html');
  const fade = res.violations.filter(v => v.code === 'scroll-fade-trap');
  const rawSel = res.violations.filter(v => v.code === 'raw-select');
  assert.equal(fade.length, 1, `expected exactly 1 real scroll-fade-trap, got: ${JSON.stringify(fade)}`);
  assert.equal(fade[0].line, 9);
  assert.equal(rawSel.length, 1, `expected exactly 1 visible raw-select, got: ${JSON.stringify(rawSel)}`);
  assert.equal(rawSel[0].line, 10);
});

test('static audit reports accurate line numbers for CSS violations inside HTML <style> blocks', () => {
  const html = [
    '<!doctype html>',
    '<html>',
    '<head>',
    '<style>',
    '  .ok { color: #fff; }',
    '  .bad-stripe { border-left: 4px solid #3b82f6; }',
    '</style>',
    '</head>',
    '<body><div class="bad-stripe">Hi</div></body>',
    '</html>',
  ].join('\n');
  const res = auditStaticSource(html, 'style-lines.html');
  const stripe = res.violations.find(v => v.code === 'colored-left-border');
  assert.ok(stripe, 'expected colored-left-border violation');
  assert.equal(stripe.line, 6);
});

test('diff mode flags only newly added (+) lines, ignores pre-existing lines, and exits 0 outside git or with non-UI changes', () => {
  const parsed = parseGitDiffAddedLines([
    'diff --git a/app.html b/app.html',
    '--- a/app.html',
    '+++ b/app.html',
    '@@ -10,0 +11,2 @@',
    '+<div style="opacity:0">New trap</div>',
    '+<p>ok</p>',
    '@@ -20,2 +22,0 @@',
    '-<p>deleted</p>',
    '-<p>deleted 2</p>',
  ].join('\n'));
  assert.deepEqual([...parsed.get('app.html')], [11, 12]);

  // Outside a git repo: exits 0 gracefully with 0 violations
  const nonGitDir = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-nongit-'));
  try {
    const res = auditGitDiff('', { cwd: nonGitDir });
    assert.deepEqual(res.violations, []);
    assert.equal(res.filesChecked, 0);
  } finally {
    fs.rmSync(nonGitDir, { recursive: true, force: true });
  }

  // Inside a real git repo with pre-existing violation on line 3, editing unrelated line 5 must pass
  const repoDir = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-gitdiff-'));
  try {
    const git = (...args) => execFileSync('git', args, { cwd: repoDir, encoding: 'utf8', stdio: 'pipe' });
    git('init', '-q');
    git('config', 'user.name', 'Test');
    git('config', 'user.email', 'test@example.com');
    const htmlPath = path.join(repoDir, 'page.html');
    const baseLines = [
      '<!doctype html>',
      '<html><body>',
      '<div style="opacity:0">Pre-existing line</div>',
      '<select><option>Pre-existing select</option></select>',
      '<p>Clean content</p>',
      '</body></html>',
    ];
    fs.writeFileSync(htmlPath, baseLines.join('\n') + '\n');
    git('add', 'page.html');
    git('commit', '-q', '-m', 'init');

    // Edit only unrelated non-UI file -> exits 0
    fs.writeFileSync(path.join(repoDir, 'server.rs'), 'fn main() {}\n');
    const nonUiRes = auditGitDiff('', { cwd: repoDir });
    assert.deepEqual(nonUiRes.violations, []);
    assert.equal(nonUiRes.filesChecked, 0);

    // Edit unrelated clean line 5 in page.html -> pre-existing lines 3 & 4 must NOT be flagged
    const editedClean = [...baseLines];
    editedClean[4] = '<p>Updated clean content</p>';
    fs.writeFileSync(htmlPath, editedClean.join('\n') + '\n');
    const cleanDiffRes = auditGitDiff('', { cwd: repoDir });
    assert.deepEqual(cleanDiffRes.violations, []);

    // CLI --diff must exit 0 here too
    const cliOk = execFileSync(process.execPath, [CLI, '--diff'], { cwd: repoDir, encoding: 'utf8' });
    assert.match(cliOk, /PASSED/);

    // Now add a NEW violation on line 6 -> MUST be flagged on line 6 only (not lines 3 or 4)
    const editedBad = [...editedClean];
    editedBad.splice(5, 0, '<div style="opacity:0">Newly introduced fade trap</div>');
    fs.writeFileSync(htmlPath, editedBad.join('\n') + '\n');
    const badDiffRes = auditGitDiff('', { cwd: repoDir, check: 'layout-geometry' });
    assert.equal(badDiffRes.violations.length, 1, `expected only newly added violation, got: ${JSON.stringify(badDiffRes.violations)}`);
    assert.equal(badDiffRes.violations[0].code, 'scroll-fade-trap');
    assert.equal(badDiffRes.violations[0].line, 6);
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
  }
});
