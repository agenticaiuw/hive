import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import {
  auditDeslopUrl,
  auditGitDiff,
  auditStaticSource,
  CHECK_GROUPS,
  parseGitDiffAddedLines,
  resolveProfile,
  STYLE_PACKS,
} from './deslop-verify.mjs';
import { findChrome } from './headless-browser.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CLI = path.join(HERE, 'deslop-verify.mjs');
const CUSTOM_PROFILE = Object.freeze({
  max_bg_luminance: 0.05,
  banned_hue_bands: [{ name: 'yellow', min_hue: 34, max_hue: 68, min_sat: 0.35, min_lum: 0.25, max_lum: 0.85 }],
  ban_middle_dot: true, ban_native_select: true, ban_uppercase_eyebrows: true, ban_gradients: true,
  ban_glows: true, ban_emoji_sparkles: true, ban_curved_charts: true, ban_button_arrows: true,
  ban_zero_padded_markers: true, max_primary_buttons: 1, max_font_sizes: 5, ban_mono_nav: true, ban_unstyled_scrollbars: true,
  ban_left_accent_bars: true, ban_bare_confirm_buttons: true, ban_row_inline_delete_x: true,
  ban_ai_buzzwords: true, ban_redundant_filler_subtitles: true, max_decision_option_words: 24,
  max_card_words: 90, max_static_card_words: 110, max_section_words: 140, max_card_elements: 18,
  max_card_pills: 4, max_viewport_controls: 45, max_card_bordered_boxes: 5, max_row_lines: 3,
  routine_badge_ratio_threshold: 0.5,
});
const TASTE_AND_BUDGET_CODES = [
  'colored-left-border', 'bare-confirm-label', 'repeated-row-delete', 'ai-buzzword-copy',
  'redundant-row-subtitle', 'sprawling-decision-options', 'card-word-bloat', 'card-element-bloat',
  'excessive-pills', 'viewport-control-bloat', 'border-clutter-density', 'row-line-clutter', 'routine-badge-ratio',
];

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
  .grad-box { background: linear-gradient(135deg, #6366f1, #ec4899); box-shadow: 0 8px 24px rgba(99,102,241,0.5), inset 0 1px 0 rgba(255,255,255,0.2); padding: 12px; border-radius: 10px; }
  .yellow-accent { color: #facc15; }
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
  .overlap-wrap { position: relative; height: 48px; }
  .overlap-a { position: absolute; left: 10px; top: 4px; width: 120px; height: 32px; }
  .overlap-b { position: absolute; left: 40px; top: 8px; width: 120px; height: 32px; }
  .clipped-box { width: 60px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .wide-overflow { width: 1800px; height: 4px; }
  .s1 { font-size: 10px; } .s2 { font-size: 13px; } .s3 { font-size: 16px; }
  .s4 { font-size: 19px; } .s5 { font-size: 23px; } .s6 { font-size: 29px; }
</style>
</head>
<body>
  <nav><a class="active" href="#a">Tab A</a><a href="#b">Tab B</a></nav>
  <div class="hero-grid">
    <div class="eyebrow yellow-accent">Feature Overview</div>
    <h2>Quarterly Summary</h2>
    <h2>Quarterly Summary</h2>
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
    <div class="pill-bar">
      <span class="pill">Alpha</span><span class="pill">Beta</span><span class="pill">Gamma</span><span class="pill">Delta</span><span class="pill">Epsilon</span>
    </div>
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
  <div class="overlap-wrap">
    <button class="overlap-a" type="button">Primary</button>
    <button class="overlap-b" type="button">Colliding</button>
  </div>
  <div class="clipped-box">This label is clipped horizontally without any affordance</div>
  <div class="wide-overflow"></div>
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

const CLEAN_DARK_HTML = `<!doctype html>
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

// Clean light-mode UI using personal-taste features (light bg, yellow brand accent, native <select>,
// gradient hero, uppercase eyebrow, middle dot, emoji, curved chart) — MUST PASS universal anti-slop defaults!
const CLEAN_LIGHT_BRANDED_HTML = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<style>
  * { box-sizing: border-box; }
  @media (prefers-color-scheme: light) { body { background: #f8fafc; color: #0f172a; } }
  body { margin: 0; font-family: system-ui, sans-serif; background: #ffffff; color: #0f172a; font-size: 14px; }
  main { max-width: 680px; margin: 24px auto; padding: 0 20px; }
  .hero { background: linear-gradient(135deg, #fef08a, #fde047); padding: 16px; border-radius: 12px; margin-bottom: 16px; }
  .eyebrow { text-transform: uppercase; font-size: 11px; letter-spacing: 0.08em; }
  .card { border: 1px solid #cbd5e1; border-radius: 12px; padding: 14px; background: #ffffff; }
  select { padding: 6px 10px; border: 1px solid #cbd5e1; border-radius: 6px; }
</style>
</head>
<body>
  <main>
    <section class="hero">
      <div class="eyebrow">☀️ Spring Release · v2.0</div>
      <h1>Sunlight Studio</h1>
    </section>
    <article class="card">
      <p>Choose your region:</p>
      <select><option>Pacific</option><option>Atlantic</option></select>
      <svg class="chart" width="120" height="40"><defs><linearGradient id="lg"></linearGradient></defs><path d="M0 30 C 40 5, 80 35, 120 10" stroke="#0f172a" fill="none"/></svg>
    </article>
  </main>
</body>
</html>`;

const SLOP_SWIFT = `import SwiftUI
struct SlopPanel: View {
    @State var open = false
    var body: some View {
        VStack {
            Text("Summary")
            Text("Summary")
            HStack {
                Text("Metric")
            }
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(Color.gray, lineWidth: 1))
            .overlay(alignment: .leading) { Rectangle().fill(Color.blue).frame(width: 3) }
            HStack {
                Text("A").clipShape(Capsule())
                Text("B").clipShape(Capsule())
                Text("C").clipShape(Capsule())
                Text("D").clipShape(Capsule())
                Text("E").clipShape(Capsule())
            }
            Text("Hidden").opacity(0).animation(.easeIn, value: open)
        }
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(Color.gray, lineWidth: 1))
        .sheet(isPresented: $open) {
            VStack { Text("Inner") }.sheet(isPresented: $open) { Text("Nested") }
        }
        .background(LinearGradient(colors: [.blue, .purple], startPoint: .top, endPoint: .bottom))
        .shadow(color: .blue, radius: 12)
        .preferredColorScheme(.light)
    }
    var badge: some View {
        HStack {
            Image(systemName: "sparkles")
            Text("🚀 Fast · Clean").foregroundColor(Color.yellow)
        }
    }
}`;

const CLEAN_LIGHT_SWIFT = `import SwiftUI
struct CleanLightCard: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Orders")
            Text("12 active")
            Image(systemName: "sparkles")
            Text("☀️ Ready · Today").foregroundColor(Color.yellow)
        }
        .padding(12)
        .background(LinearGradient(colors: [.white, .gray.opacity(0.1)], startPoint: .top, endPoint: .bottom))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.gray.opacity(0.2), lineWidth: 1))
        .preferredColorScheme(.light)
    }
}`;

test('universal anti-slop static audit runs ON BY DEFAULT on light & dark UIs without enforcing maintainer tastes', () => {
  // Clean light branded UI with gradients, yellow hex, <select>, middle dot, uppercase eyebrow, emoji, curved chart MUST pass by default!
  const lightDefault = auditStaticSource(CLEAN_LIGHT_BRANDED_HTML, 'light-app.html');
  assert.deepEqual(lightDefault.violations, [], `clean light branded app must pass universal defaults, got: ${JSON.stringify(lightDefault.violations)}`);

  const darkDefault = auditStaticSource(CLEAN_DARK_HTML, 'dark-app.html');
  assert.deepEqual(darkDefault.violations, []);

  // Real structural AI slop is caught ON BY DEFAULT
  const slopDefault = auditStaticSource(SLOP_HTML, 'slop.html');
  const defaultCodes = new Set(slopDefault.violations.map(v => v.code));
  for (const expected of ['nested-border-depth', 'duplicate-adjacent-content', 'nested-modals']) {
    assert.ok(defaultCodes.has(expected), `expected universal anti-slop violation "${expected}", got: ${[...defaultCodes].join(', ')}`);
  }
  // Style-pack taste & density-budget checks MUST stay OFF by default!
  for (const styleOnly of ['bg-luminance-cap', 'banned-color-hue', 'raw-select', 'middle-dot-separator', 'decorative-gradient', 'grid-background', 'sparkle-icon', 'emoji-icon', 'uppercase-eyebrow', 'curved-or-gradient-chart', ...TASTE_AND_BUDGET_CODES]) {
    assert.ok(!defaultCodes.has(styleOnly), `style-pack check "${styleOnly}" must be OFF by default`);
  }
  // Opt-in profile catches moved taste & density-budget checks in static HTML
  const slopStrict = auditStaticSource(SLOP_HTML, 'slop.html', { profile: CUSTOM_PROFILE });
  const strictCodes = new Set(slopStrict.violations.map(v => v.code));
  for (const expected of ['colored-left-border', 'card-word-bloat', 'card-element-bloat', 'excessive-pills']) {
    assert.ok(strictCodes.has(expected), `expected profile static violation "${expected}", got: ${[...strictCodes].join(', ')}`);
  }
});

test('user-supplied --profile JSON overrides cleanly activate optional style-pack knobs on light & slop UIs', () => {
  assert.equal(STYLE_PACKS['obsidian-minimal'], undefined, 'obsidian-minimal preset must not be hardcoded in core');
  assert.ok(STYLE_PACKS.none, 'neutral default pack must remain available');
  const lightStrict = auditStaticSource(CLEAN_LIGHT_BRANDED_HTML, 'light-app.html', { profile: CUSTOM_PROFILE });
  const lightCodes = new Set(lightStrict.violations.map(v => v.code));
  for (const expected of ['bg-luminance-cap', 'banned-color-hue', 'raw-select', 'uppercase-eyebrow', 'decorative-gradient', 'emoji-icon', 'middle-dot-separator', 'curved-or-gradient-chart']) {
    assert.ok(lightCodes.has(expected), `expected profile violation "${expected}" on light app, got: ${[...lightCodes].join(', ')}`);
  }
  // Custom partial JSON profile enables ONLY the requested knobs
  const partial = auditStaticSource(CLEAN_LIGHT_BRANDED_HTML, 'light-app.html', { profile: { ban_native_select: true } });
  assert.deepEqual(partial.violations.map(v => v.code), ['raw-select']);
});

test('Swift static checks catch universal SwiftUI slop by default and style-pack knobs only via profile', () => {
  const cleanSwift = auditStaticSource(CLEAN_LIGHT_SWIFT, 'CleanCard.swift');
  assert.deepEqual(cleanSwift.violations, [], `clean light SwiftUI view must pass default anti-slop, got: ${JSON.stringify(cleanSwift.violations)}`);

  const slopSwift = auditStaticSource(SLOP_SWIFT, 'SlopPanel.swift');
  const codes = new Set(slopSwift.violations.map(v => v.code));
  for (const expected of ['nested-border-depth', 'duplicate-adjacent-content', 'scroll-fade-trap', 'nested-modals']) {
    assert.ok(codes.has(expected), `expected universal Swift violation "${expected}", got: ${[...codes].join(', ')}`);
  }
  for (const styleOnly of ['bg-luminance-cap', 'banned-color-hue', 'middle-dot-separator', 'decorative-gradient', 'chromatic-glow', 'sparkle-icon', 'emoji-icon', 'colored-left-border', 'excessive-pills']) {
    assert.ok(!codes.has(styleOnly), `Swift style-pack check "${styleOnly}" must be OFF by default`);
  }

  const strictSwift = auditStaticSource(SLOP_SWIFT, 'SlopPanel.swift', { profile: CUSTOM_PROFILE });
  const strictCodes = new Set(strictSwift.violations.map(v => v.code));
  for (const expected of ['bg-luminance-cap', 'banned-color-hue', 'middle-dot-separator', 'decorative-gradient', 'chromatic-glow', 'sparkle-icon', 'emoji-icon', 'colored-left-border', 'excessive-pills']) {
    assert.ok(strictCodes.has(expected), `expected Swift style-pack violation "${expected}", got: ${[...strictCodes].join(', ')}`);
  }
});

test('opt-out via --disable-anti-slop and HIVE_ANTI_SLOP=0 skips universal checks cleanly', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-optout-'));
  try {
    const slopPath = path.join(tmp, 'slop.html');
    const profilePath = path.join(tmp, 'profile.json');
    fs.writeFileSync(slopPath, SLOP_HTML);
    fs.writeFileSync(profilePath, JSON.stringify({ ban_middle_dot: true, ban_native_select: true, max_bg_luminance: 0.05, banned_hue_bands: CUSTOM_PROFILE.banned_hue_bands }));

    const flagOut = execFileSync(process.execPath, [CLI, '--static', slopPath, '--disable-anti-slop'], { encoding: 'utf8' });
    assert.match(flagOut, /SKIPPED/);

    const envOut = execFileSync(process.execPath, [CLI, '--static', slopPath], { encoding: 'utf8', env: { ...process.env, HIVE_ANTI_SLOP: '0' } });
    assert.match(envOut, /SKIPPED/);

    // CLI --profile JSON file activates exact configured knobs
    let failed = false;
    try {
      execFileSync(process.execPath, [CLI, '--static', slopPath, '--profile', profilePath, '--check', 'style-pack'], { encoding: 'utf8', stdio: 'pipe' });
    } catch (err) {
      failed = err.status === 1 && String(err.stderr).includes('middle-dot-separator') && String(err.stderr).includes('raw-select') && String(err.stderr).includes('banned-color-hue');
    }
    assert.ok(failed, 'expected CLI --profile JSON to enforce configured style-pack checks');
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('DOM/CSS geometry audit verifies universal checks on light & dark UIs and opt-in style packs', async t => {
  const chrome = findChrome();
  if (!chrome) return t.skip('headless Chromium not installed');
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-dom-test-'));
  try {
    const slopPath = path.join(tmp, 'slop.html');
    const cleanDarkPath = path.join(tmp, 'clean-dark.html');
    const cleanLightPath = path.join(tmp, 'clean-light.html');
    fs.writeFileSync(slopPath, SLOP_HTML);
    fs.writeFileSync(cleanDarkPath, CLEAN_DARK_HTML);
    fs.writeFileSync(cleanLightPath, CLEAN_LIGHT_BRANDED_HTML);

    // 1. Default universal DOM checks: clean light & dark BOTH pass!
    assert.deepEqual((await auditDeslopUrl(cleanDarkPath, { chromePath: chrome })).violations, []);
    assert.deepEqual((await auditDeslopUrl(cleanLightPath, { chromePath: chrome })).violations, []);

    // 2. Default universal DOM checks catch structural slop (including overflow, overlap, clipped text, duplicates)
    const slopDefault = await auditDeslopUrl(slopPath, { chromePath: chrome });
    const defCodes = new Set(slopDefault.violations.map(v => v.code));
    for (const expected of [
      'nested-border-depth', 'concentric-corners', 'input-multi-label', 'duplicate-adjacent-content',
      'horizontal-overflow', 'severe-overlap', 'clipped-text', 'ragged-alignment', 'unaligned-numbers', 'weight-shift-selection', 'scroll-fade-trap',
      'nested-modals', 'stacked-toasts', 'non-clickable-row',
    ]) {
      assert.ok(defCodes.has(expected), `expected universal DOM violation "${expected}", got: ${[...defCodes].join(', ')}`);
    }
    for (const styleOnly of ['raw-select', 'decorative-gradient', 'banned-color-hue', ...TASTE_AND_BUDGET_CODES]) {
      assert.ok(!defCodes.has(styleOnly), `style-pack DOM check "${styleOnly}" must not fire by default`);
    }

    // 3. Opt-in JSON profile activates style-pack & moved taste/budget checks on both slop and light UIs
    const slopStrict = await auditDeslopUrl(slopPath, { chromePath: chrome, profile: CUSTOM_PROFILE });
    const strictCodes = new Set(slopStrict.violations.map(v => v.code));
    for (const expected of [
      'banned-color-hue', 'middle-dot-separator', 'raw-select', 'uppercase-eyebrow',
      'decorative-gradient', 'grid-background', 'chromatic-glow', 'bezel-chrome', 'pulsing-dot',
      'emoji-icon', 'sparkle-icon', 'curved-or-gradient-chart', 'button-arrow',
      'zero-padded-marker', 'multiple-primary-buttons', 'font-size-budget', 'mono-nav-control', 'unstyled-scrollbar',
      'colored-left-border', 'card-word-bloat', 'card-element-bloat', 'excessive-pills', 'routine-badge-ratio',
    ]) {
      assert.ok(strictCodes.has(expected), `expected style-pack DOM violation "${expected}", got: ${[...strictCodes].join(', ')}`);
    }
    const lightStrict = await auditDeslopUrl(cleanLightPath, { chromePath: chrome, profile: { max_bg_luminance: 0.05 } });
    assert.deepEqual(lightStrict.violations.map(v => v.code), ['bg-luminance-cap']);
    assert.equal(CHECK_GROUPS.length, 5);
    assert.equal(STYLE_PACKS['obsidian-minimal'], undefined);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('static audit excludes visually-hidden controls and reports accurate CSS line numbers', () => {
  const html = [
    '<!doctype html>',
    '<html><head><style>',
    '  .ok { color: #fff; }',
    '  .bad-stripe { border-left: 4px solid #3b82f6; }',
    '</style></head><body>',
    '  <input id="files" type="file" multiple style="position:fixed;left:-9999px;top:0;width:1px;height:1px;opacity:0;pointer-events:none">',
    '  <textarea class="sr-only" style="opacity:0"></textarea>',
    '  <div aria-hidden="true" style="opacity:0">Decorative spacer</div>',
    '  <select id="hidden-sel" hidden><option>a</option></select>',
    '  <div style="opacity:0;transition:opacity 0.3s">Real scroll fade trap</div>',
    '  <select id="visible-raw"><option>c</option></select>',
    '</body></html>',
  ].join('\n');
  const res = auditStaticSource(html, 'mixed.html', { profile: { ban_native_select: true, ban_left_accent_bars: true } });
  const stripe = res.violations.find(v => v.code === 'colored-left-border');
  const fade = res.violations.filter(v => v.code === 'scroll-fade-trap');
  const rawSel = res.violations.filter(v => v.code === 'raw-select');
  assert.equal(stripe?.line, 4);
  assert.equal(fade.length, 1);
  assert.equal(fade[0].line, 10);
  assert.equal(rawSel.length, 1);
  assert.equal(rawSel[0].line, 11);
});

test('diff mode flags only newly added (+) lines across HTML and Swift and exits 0 outside git or on non-UI edits', () => {
  const parsed = parseGitDiffAddedLines([
    'diff --git a/app.html b/app.html',
    '--- a/app.html',
    '+++ b/app.html',
    '@@ -10,0 +11,2 @@',
    '+<div style="opacity:0">New trap</div>',
    '+<p>ok</p>',
  ].join('\n'));
  assert.deepEqual([...parsed.get('app.html')], [11, 12]);

  const nonGitDir = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-nongit-'));
  try {
    const res = auditGitDiff('', { cwd: nonGitDir });
    assert.deepEqual(res.violations, []);
    assert.equal(res.filesChecked, 0);
  } finally {
    fs.rmSync(nonGitDir, { recursive: true, force: true });
  }

  const repoDir = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-gitdiff-'));
  try {
    const git = (...args) => execFileSync('git', args, { cwd: repoDir, encoding: 'utf8', stdio: 'pipe' });
    git('init', '-q');
    git('config', 'user.name', 'Test');
    git('config', 'user.email', 'test@example.com');
    const htmlPath = path.join(repoDir, 'page.html');
    const baseLines = ['<!doctype html>', '<html><body>', '<div style="opacity:0">Pre-existing line</div>', '<p>Clean content</p>', '</body></html>'];
    fs.writeFileSync(htmlPath, baseLines.join('\n') + '\n');
    git('add', 'page.html');
    git('commit', '-q', '-m', 'init');

    fs.writeFileSync(path.join(repoDir, 'server.rs'), 'fn main() {}\n');
    assert.equal(auditGitDiff('', { cwd: repoDir }).filesChecked, 0);

    const editedClean = [...baseLines];
    editedClean[3] = '<p>Updated clean content</p>';
    fs.writeFileSync(htmlPath, editedClean.join('\n') + '\n');
    assert.deepEqual(auditGitDiff('', { cwd: repoDir }).violations, []);
    assert.match(execFileSync(process.execPath, [CLI, '--diff'], { cwd: repoDir, encoding: 'utf8' }), /PASSED/);

    const editedBad = [...editedClean];
    editedBad.splice(4, 0, '<div style="opacity:0">Newly introduced fade trap</div>');
    fs.writeFileSync(htmlPath, editedBad.join('\n') + '\n');
    const badDiffRes = auditGitDiff('', { cwd: repoDir, check: 'layout-geometry' });
    assert.equal(badDiffRes.violations.length, 1);
    assert.equal(badDiffRes.violations[0].code, 'scroll-fade-trap');
    assert.equal(badDiffRes.violations[0].line, 5);
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
  }
});

test('nested modals stay universal; redundant row subtitles, sprawling decision options, and profile row_selectors are opt-in', async t => {
  const clutteredHtml = `<!doctype html><html lang="en"><head><meta charset="utf-8"><style>
    body { margin:0; background:#0e0f12; color:#f3f4f6; font:14px system-ui,sans-serif; }
    .row { display:flex; align-items:center; justify-content:space-between; padding:10px; }
    .pill { padding:2px 8px; border-radius:999px; background:#17251b; color:#8fc79a; }
    .modal { position:fixed; inset:20px; background:#15171c; }
    .decision-options button { display:block; width:260px; padding:12px; text-align:left; }
  </style></head><body>
    <div class="row"><span>iPhone App<small>v1.0 — Up to date</small></span><i class="pill">Up to date</i></div>
    <div class="row"><strong>Auto-verify rules</strong><small>Auto-verify rules</small></div>
    <div class="decision-options">
      <button type="button" data-option="0">
        <b>Use Strategy A</b>
        <p>This sprawling multi-line wall of text repeats every detail about strategy A across multiple paragraphs so the user has to read an essay inside a single option card.</p>
        <p>Second paragraph of unnecessary prose inside a button.</p>
        <small>Third line of redundant helper copy.</small>
      </button>
    </div>
    <div class="modal" role="dialog"><dialog open>Nested floating modal</dialog></div>
  </body></html>`;
  const customRowHtml = `<!doctype html><html><body><div class="v5-srow"><strong>Alpha title</strong><small>Alpha title</small></div></body></html>`;

  const defaultCodes = new Set(auditStaticSource(clutteredHtml, 'cluttered.html').violations.map(v => v.code));
  assert.ok(defaultCodes.has('nested-modals'), `expected nested-modals, got: ${[...defaultCodes].join(', ')}`);
  assert.ok(!defaultCodes.has('redundant-row-subtitle'), 'redundant-row-subtitle must be OFF by default');
  assert.ok(!defaultCodes.has('sprawling-decision-options'), 'sprawling-decision-options must be OFF by default');
  assert.deepEqual(auditStaticSource(customRowHtml, 'custom-row.html', { profile: { ban_redundant_filler_subtitles: true } }).violations, [], 'hardcoded .v5-srow must not match unless supplied via row_selectors');
  assert.deepEqual(auditStaticSource(customRowHtml, 'custom-row.html', { profile: { ban_redundant_filler_subtitles: true, row_selectors: ['.v5-srow'] } }).violations.map(v => v.code), ['redundant-row-subtitle']);

  const staticCodes = new Set(auditStaticSource(clutteredHtml, 'cluttered.html', { profile: CUSTOM_PROFILE }).violations.map(v => v.code));
  assert.ok(staticCodes.has('redundant-row-subtitle'), `expected redundant-row-subtitle, got: ${[...staticCodes].join(', ')}`);
  assert.ok(staticCodes.has('sprawling-decision-options'), `expected sprawling-decision-options, got: ${[...staticCodes].join(', ')}`);
  assert.ok(staticCodes.has('nested-modals'), `expected nested-modals, got: ${[...staticCodes].join(', ')}`);

  const cleanHtml = `<!doctype html><html lang="en"><head><meta charset="utf-8"><style>
    body { margin:0; background:#0e0f12; color:#f3f4f6; font:14px system-ui,sans-serif; }
    .row { display:flex; align-items:center; justify-content:space-between; padding:10px; }
    .pill { padding:2px 8px; border-radius:999px; background:#17251b; color:#8fc79a; }
    .decision-options button { display:flex; flex-direction:column; gap:2px; padding:9px 12px; text-align:left; }
  </style></head><body>
    <div class="row"><span>iPhone App<small>v1.0 (build 42)</small></span><i class="pill">Up to date</i></div>
    <div class="decision-options">
      <button type="button" data-option="0"><span class="dec-opt-head"><b>Canary 10%</b></span><small>Roll out to 10% first</small></button>
    </div>
  </body></html>`;
  assert.deepEqual(auditStaticSource(cleanHtml, 'clean.html', { profile: CUSTOM_PROFILE }).violations, []);

  const chrome = findChrome();
  if (!chrome) return;
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-clutter-dom-'));
  try {
    const badPath = path.join(tmp, 'bad.html'), okPath = path.join(tmp, 'ok.html'), rowPath = path.join(tmp, 'row.html');
    fs.writeFileSync(badPath, clutteredHtml);
    fs.writeFileSync(okPath, cleanHtml);
    fs.writeFileSync(rowPath, customRowHtml);
    const defDomCodes = new Set((await auditDeslopUrl(badPath, { chromePath: chrome })).violations.map(v => v.code));
    assert.ok(defDomCodes.has('nested-modals'));
    assert.ok(!defDomCodes.has('redundant-row-subtitle') && !defDomCodes.has('sprawling-decision-options'));
    const domCodes = new Set((await auditDeslopUrl(badPath, { chromePath: chrome, profile: CUSTOM_PROFILE })).violations.map(v => v.code));
    assert.ok(domCodes.has('redundant-row-subtitle'), `expected DOM redundant-row-subtitle, got: ${[...domCodes].join(', ')}`);
    assert.ok(domCodes.has('sprawling-decision-options'), `expected DOM sprawling-decision-options, got: ${[...domCodes].join(', ')}`);
    assert.ok(domCodes.has('nested-modals'), `expected DOM nested-modals, got: ${[...domCodes].join(', ')}`);
    assert.deepEqual((await auditDeslopUrl(rowPath, { chromePath: chrome, profile: { ban_redundant_filler_subtitles: true } })).violations, []);
    assert.deepEqual((await auditDeslopUrl(rowPath, { chromePath: chrome, profile: { ban_redundant_filler_subtitles: true, row_selectors: ['.v5-srow'] } })).violations.map(v => v.code), ['redundant-row-subtitle']);
    assert.deepEqual((await auditDeslopUrl(okPath, { chromePath: chrome, profile: CUSTOM_PROFILE })).violations, []);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('universal UX checks stay ON while bare-confirm, repeated-row-delete, and AI buzzwords are profile-gated', async t => {
  const badUxHtml = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><style>
    body { margin:0; background:#fff; color:#0f172a; font:14px system-ui,sans-serif; }
    .modal-backdrop { position:fixed; inset:0; background:transparent; }
    .modal { position:fixed; top:16px; left:16px; width:260px; padding:12px; background:rgba(255,255,255,0.45); }
    button:disabled, [aria-disabled="true"] { cursor:pointer; opacity:0.5; }
    .row { display:flex; justify-content:space-between; padding:6px 0; }
  </style></head><body><main>
    <p>Let us delve into this game-changing tapestry of seamless synergy and unlock the power of cutting-edge AI-powered tools to revolutionize your tasks and elevate your workflow.</p>
    <div class="raw-leak">{"status": "ready", "retries": 3}</div>
    <pre><code>{"safe_in_code": true, "ignored": 1}</code></pre>
    <ul class="list"><li class="row"><span>A</span><button type="button">×</button></li><li class="row"><span>B</span><button type="button">✕</button></li><li class="row"><span>C</span><button type="button">Delete</button></li></ul>
    <button type="button" disabled>Save draft</button><button type="button" aria-disabled="true">Publish</button>
    <span class="hint">Shift+Enter for new line, Cmd+Enter to send</span><input type="text" placeholder="Press Enter to submit">
    <div class="modal-backdrop"></div>
    <div class="modal" role="dialog" aria-modal="true"><p>Delete project?</p><button type="button">Cancel</button><button type="button">Confirm</button></div>
  </main></body></html>`;
  const cleanLightUxHtml = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><style>
    body { margin:0; background:#f8fafc; color:#0f172a; font:14px system-ui,sans-serif; }
    .modal-backdrop { position:fixed; inset:0; background:rgba(15,23,42,0.55); display:none; }
    .modal { position:fixed; top:16px; left:16px; width:280px; padding:14px; background:#fff; }
    button:not(:disabled) { cursor:pointer; } button:disabled, [aria-disabled="true"] { cursor:default; opacity:0.5; }
    @media (max-width:768px) { .kbd-hint { display:none; } }
    .row { display:flex; justify-content:space-between; padding:6px 0; cursor:pointer; }
  </style></head><body><main>
    <p>Manage workspace backups and review scheduled exports.</p><pre><code>{"status": "ready", "retries": 3}</code></pre>
    <ul class="list"><li class="row" onclick="void 0"><span>A</span><span>Dec 18</span></li><li class="row" onclick="void 0"><span>B</span><span>Dec 19</span></li><li class="row" onclick="void 0"><span>C</span><span>Dec 20</span></li></ul>
    <button type="button" disabled>Save draft</button><span class="kbd-hint">Shift+Enter for new line</span>
    <div class="modal" role="dialog" aria-modal="true"><p>Delete project?</p><button type="button">Cancel</button><button type="button">Delete project</button></div>
  </main></body></html>`;
  const exemptHtml = `<!doctype html><html><head><style>\n/* @rule-exempt */\nbutton:disabled { cursor:pointer; }\n</style></head><body>\n<!-- @rule-exempt -->\n<p>Let us delve into this game-changing fixture.</p>\n<!-- @rule-exempt -->\n<div>{"a": 1, "b": 2}</div>\n<dialog open style="background:#fff">\n<!-- @rule-exempt -->\n<button type="button">OK</button></dialog></body></html>`;

  const defStCodes = new Set(auditStaticSource(badUxHtml, 'bad-ux.html').violations.map(v => v.code));
  for (const code of ['transparent-modal-backdrop', 'disabled-pointer-cursor', 'raw-json-in-ui']) assert.ok(defStCodes.has(code), `missing default static ${code}: ${[...defStCodes]}`);
  for (const code of ['bare-confirm-label', 'repeated-row-delete', 'ai-buzzword-copy']) assert.ok(!defStCodes.has(code), `taste check ${code} must be OFF by default`);
  const stCodes = new Set(auditStaticSource(badUxHtml, 'bad-ux.html', { profile: CUSTOM_PROFILE }).violations.map(v => v.code));
  for (const code of ['bare-confirm-label', 'repeated-row-delete', 'transparent-modal-backdrop', 'disabled-pointer-cursor', 'raw-json-in-ui', 'ai-buzzword-copy']) assert.ok(stCodes.has(code), `missing profiled static ${code}: ${[...stCodes]}`);
  const uxTasteProfile = { ...CUSTOM_PROFILE, max_bg_luminance: null };
  assert.deepEqual(auditStaticSource(cleanLightUxHtml, 'clean-light-ux.html', { profile: uxTasteProfile }).violations, []);
  assert.deepEqual(auditStaticSource(exemptHtml, 'exempt-ux.html', { profile: uxTasteProfile }).violations, []);
  assert.equal(auditStaticSource(badUxHtml, 'bad-ux.html', { disableAntiSlop: true }).skipped, true);
  const prevEnv = process.env.HIVE_ANTI_SLOP;
  try { process.env.HIVE_ANTI_SLOP = '0'; assert.equal(auditStaticSource(badUxHtml, 'bad-ux.html').skipped, true); } finally { if (prevEnv === undefined) delete process.env.HIVE_ANTI_SLOP; else process.env.HIVE_ANTI_SLOP = prevEnv; }

  const badSwift = `import SwiftUI\nstruct ConfirmDialogView: View {\n@State var show = true\nvar body: some View {\nVStack { Text("Unlock the power of your workspace"); Text("{\\"status\\": \\"ok\\", \\"count\\": 2}") }\n.alert("Delete item?", isPresented: $show) { Button("OK") { } }\n}}`;
  const cleanSwift = `import SwiftUI\nstruct InlineAuthRow: View {\nvar body: some View {\nHStack { Text("Paste sign-in code"); Button("Submit") { } }\n.alert("Delete item?", isPresented: .constant(false)) { Button("Delete item") { } }\n}}`;
  const swDefCodes = new Set(auditStaticSource(badSwift, 'ConfirmDialogView.swift').violations.map(v => v.code));
  assert.ok(swDefCodes.has('raw-json-in-ui'));
  assert.ok(!swDefCodes.has('bare-confirm-label') && !swDefCodes.has('ai-buzzword-copy'));
  const swBadCodes = new Set(auditStaticSource(badSwift, 'ConfirmDialogView.swift', { profile: CUSTOM_PROFILE }).violations.map(v => v.code));
  for (const code of ['bare-confirm-label', 'raw-json-in-ui', 'ai-buzzword-copy']) assert.ok(swBadCodes.has(code), `missing profiled Swift ${code}: ${[...swBadCodes]}`);
  assert.deepEqual(auditStaticSource(cleanSwift, 'InlineAuthRow.swift', { profile: CUSTOM_PROFILE }).violations, []);

  // Nested DesignPackData schema (matching evan-style-pack.json) flattens into active verifier knobs
  const resolved = resolveProfile({ profile: { borders_and_layout: { ban_left_accent_bars: true, max_card_bordered_boxes: 5 }, controls_and_interaction: { ban_row_inline_delete_x: true }, ornamentation_and_copy: { ban_bare_confirm_buttons: true, ban_redundant_filler_subtitles: true, ban_ai_buzzwords: true }, density: { max_card_words: 90, max_section_words: 140, max_card_elements: 18, max_viewport_controls: 45, max_row_lines: 3 } } });
  assert.equal(resolved.ban_left_accent_bars, true);
  assert.equal(resolved.ban_bare_confirm_buttons, true);
  assert.equal(resolved.ban_row_inline_delete_x, true);
  assert.equal(resolved.ban_ai_buzzwords, true);
  assert.equal(resolved.ban_redundant_filler_subtitles, true);
  assert.equal(resolved.max_card_words, 90);
  assert.equal(resolved.max_card_bordered_boxes, 5);
  assert.equal(resolved.max_row_lines, 3);

  const chrome = findChrome();
  if (!chrome) return t.skip('headless Chromium not installed');
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'deslop-ux6-dom-'));
  try {
    const badPath = path.join(tmp, 'bad-ux.html'), cleanPath = path.join(tmp, 'clean-light-ux.html');
    fs.writeFileSync(badPath, badUxHtml); fs.writeFileSync(cleanPath, cleanLightUxHtml);
    const defDeskCodes = new Set((await auditDeslopUrl(badPath, { chromePath: chrome, width: 1280, height: 800 })).violations.map(v => v.code));
    for (const code of ['transparent-modal-backdrop', 'disabled-pointer-cursor', 'raw-json-in-ui']) assert.ok(defDeskCodes.has(code), `missing default desktop DOM ${code}: ${[...defDeskCodes]}`);
    for (const code of ['bare-confirm-label', 'repeated-row-delete', 'ai-buzzword-copy']) assert.ok(!defDeskCodes.has(code), `taste DOM check ${code} must be OFF by default`);
    const deskCodes = new Set((await auditDeslopUrl(badPath, { chromePath: chrome, width: 1280, height: 800, profile: CUSTOM_PROFILE })).violations.map(v => v.code));
    for (const code of ['bare-confirm-label', 'repeated-row-delete', 'transparent-modal-backdrop', 'disabled-pointer-cursor', 'raw-json-in-ui', 'ai-buzzword-copy']) assert.ok(deskCodes.has(code), `missing profiled desktop DOM ${code}: ${[...deskCodes]}`);
    assert.ok(!deskCodes.has('mobile-keyboard-hint'));
    const mobCodes = new Set((await auditDeslopUrl(badPath, { chromePath: chrome, width: 390, height: 844, mobile: true })).violations.map(v => v.code));
    assert.ok(mobCodes.has('mobile-keyboard-hint'), `missing mobile-keyboard-hint: ${[...mobCodes]}`);
    assert.deepEqual((await auditDeslopUrl(cleanPath, { chromePath: chrome, width: 1280, height: 800, profile: uxTasteProfile })).violations, []);
    assert.deepEqual((await auditDeslopUrl(cleanPath, { chromePath: chrome, width: 390, height: 844, mobile: true, profile: uxTasteProfile })).violations, []);
  } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
});
