#!/usr/bin/env node
// Deterministic zero-dependency Anti-AI-Slop UI verifier (DOM/CSS + static HTML/CSS/JS/Svelte/TSX/Vue/Swift).
// Built-In Universal Anti-AI-Slop Checks (ON BY DEFAULT; safe for both light & dark UIs):
//   nested-borders, density, layout-geometry, interaction
// Configurable Style Pack / Profile Knobs (OFF BY DEFAULT; via --profile <json>, --style-pack <name>, or flags):
//   style-pack (max_bg_luminance, banned_hue_bands, ban_middle_dot, ban_native_select, ban_uppercase_eyebrows, ban_gradients, ban_glows, ban_emoji_sparkles, ban_curved_charts)
// Opt-out: --disable-anti-slop or HIVE_ANTI_SLOP=0.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import {
  CHECK_GROUPS, DEFAULT_PROFILE, STYLE_PACKS, UI_EXT_RE, YELLOW_HUE_BAND,
  hasActiveStyleKnobs, isAntiSlopDisabled, normGrp, resolveProfile,
} from './deslop-profile.mjs';
import { auditDeslopUrl, buildDeslopDomExpression, collectDomViolations } from './deslop-dom.mjs';
import { auditStaticFiles, auditStaticSource } from './deslop-static.mjs';

export {
  CHECK_GROUPS, DEFAULT_PROFILE, STYLE_PACKS, YELLOW_HUE_BAND,
  hasActiveStyleKnobs, isAntiSlopDisabled, resolveProfile,
  auditDeslopUrl, buildDeslopDomExpression, collectDomViolations,
  auditStaticFiles, auditStaticSource,
};

export function parseGitDiffAddedLines(diffText) {
  const byFile = new Map();
  let curFile = null;
  let curLine = 0;
  for (const rawLine of String(diffText || '').split('\n')) {
    if (rawLine.startsWith('+++ ')) {
      const p = rawLine.slice(4).trim();
      if (p === '/dev/null') { curFile = null; continue; }
      curFile = p.startsWith('b/') ? p.slice(2) : p;
      if (curFile.startsWith('"') && curFile.endsWith('"')) curFile = curFile.slice(1, -1);
      if (!byFile.has(curFile)) byFile.set(curFile, new Set());
      continue;
    }
    if (rawLine.startsWith('--- ') || rawLine.startsWith('diff --git ')) continue;
    const hunk = rawLine.match(/^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@/);
    if (hunk) {
      curLine = Number(hunk[1]);
      continue;
    }
    if (!curFile || curLine <= 0) continue;
    if (rawLine.startsWith('+')) {
      byFile.get(curFile).add(curLine);
      curLine++;
    } else if (rawLine.startsWith(' ')) {
      curLine++;
    }
  }
  return byFile;
}

function getGitDiffTargets(baseRef, cwd = process.cwd()) {
  let repoRoot = '';
  try {
    repoRoot = execFileSync('git', ['rev-parse', '--show-toplevel'], { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
  } catch {
    return [];
  }
  if (!repoRoot) return [];

  const gitDiff = args => execFileSync('git', ['-c', 'diff.noprefix=false', '-c', 'core.quotepath=false', 'diff', '--unified=0', '--no-color', ...args], {
    cwd: repoRoot,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'ignore'],
    maxBuffer: 20 * 1024 * 1024,
  });

  const addedByRel = new Map();
  const mergeDiff = text => {
    for (const [rel, lines] of parseGitDiffAddedLines(text)) {
      if (!addedByRel.has(rel)) addedByRel.set(rel, new Set());
      const dst = addedByRel.get(rel);
      for (const ln of lines) dst.add(ln);
    }
  };

  if (baseRef) {
    try { mergeDiff(gitDiff([baseRef, '--'])); } catch { return []; }
  } else {
    let usedHead = false;
    try {
      mergeDiff(gitDiff(['HEAD', '--']));
      usedHead = true;
    } catch {}
    if (!usedHead) {
      try { mergeDiff(gitDiff(['--'])); } catch {}
      try { mergeDiff(gitDiff(['--cached', '--'])); } catch {}
    }
    try {
      const untracked = execFileSync('git', ['-c', 'core.quotepath=false', 'ls-files', '--others', '--exclude-standard'], {
        cwd: repoRoot,
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'ignore'],
      }).split('\n').map(s => s.trim()).filter(Boolean);
      for (const rel of untracked) {
        if (UI_EXT_RE.test(rel) && !addedByRel.has(rel)) addedByRel.set(rel, null);
      }
    } catch {}
  }

  const TEST_FILE_RE = /(?:^|[\\/])(?:__tests__[\\/]|[^\\/]+\.(?:test|spec)\.[a-z0-9]+$)/i;
  const targets = [];
  for (const [rel, addedLines] of addedByRel) {
    if (!UI_EXT_RE.test(rel) || TEST_FILE_RE.test(rel)) continue;
    if (addedLines !== null && addedLines.size === 0) continue;
    const abs = path.resolve(repoRoot, rel);
    if (!fs.existsSync(abs) || !fs.statSync(abs).isFile()) continue;
    targets.push({ file: abs, addedLines });
  }
  return targets;
}

export function auditGitDiff(baseRef = '', opts = {}) {
  const profile = resolveProfile(opts);
  if (!profile.anti_slop && !hasActiveStyleKnobs(profile)) return { mode: 'diff', skipped: true, reason: 'anti-slop disabled', filesChecked: 0, violations: [] };
  const targets = getGitDiffTargets(baseRef, opts.cwd || process.cwd());
  if (!targets.length) return { mode: 'diff', filesChecked: 0, violations: [] };
  const violations = [];
  for (const { file, addedLines } of targets) {
    const res = auditStaticSource(fs.readFileSync(file, 'utf8'), file, { ...opts, profile });
    for (const v of res.violations) if (addedLines === null || addedLines.has(v.line)) violations.push(v);
  }
  return { mode: 'diff', filesChecked: targets.length, violations };
}

function parseCliOpts(argv) {
  const argVal = f => { const i = argv.indexOf(f); return i >= 0 ? argv[i + 1] : undefined; }, overrides = {};
  if (argVal('--max-bg-luminance') !== undefined) overrides.max_bg_luminance = Number(argVal('--max-bg-luminance'));
  for (const [f, k] of [['--ban-yellow', 'ban_yellow'], ['--ban-middle-dot', 'ban_middle_dot'], ['--ban-native-select', 'ban_native_select'], ['--ban-uppercase-eyebrows', 'ban_uppercase_eyebrows'], ['--ban-gradients', 'ban_gradients'], ['--ban-glows', 'ban_glows'], ['--ban-emoji-sparkles', 'ban_emoji_sparkles'], ['--ban-curved-charts', 'ban_curved_charts']]) if (argv.includes(f)) overrides[k] = true;
  return { jsonOut: argv.includes('--json'), check: normGrp(argVal('--check') || 'all'), profile: argVal('--profile'), stylePack: argVal('--style-pack'), disableAntiSlop: argv.includes('--disable-anti-slop'), profileOverrides: overrides };
}

async function main() {
  const argv = process.argv.slice(2), cli = parseCliOpts(argv);
  if (cli.check !== 'all' && !CHECK_GROUPS.includes(cli.check)) { console.error(`Unknown --check group "${cli.check}". Expected one of: all, ${CHECK_GROUPS.join(', ')}`); process.exit(2); }
  const domIdx = argv.indexOf('--dom'), staticIdx = argv.indexOf('--static'), diffIdx = argv.indexOf('--diff');
  let result;
  if (domIdx >= 0) { if (!argv[domIdx + 1]) { console.error('--dom requires a file path or URL'); process.exit(2); } result = await auditDeslopUrl(argv[domIdx + 1], cli); }
  else if (staticIdx >= 0) { const targets = []; for (let i = staticIdx + 1; i < argv.length && !argv[i].startsWith('--'); i++) targets.push(argv[i]); if (!targets.length) { console.error('--static requires at least one file or directory'); process.exit(2); } result = auditStaticFiles(targets, cli); }
  else if (diffIdx >= 0) { const next = argv[diffIdx + 1]; result = auditGitDiff(next && !next.startsWith('--') ? next : '', cli); }
  else { console.error('Usage: deslop-verify.mjs [--dom <file|url> | --static <paths...> | --diff [baseRef]] [--check all|nested-borders|density|layout-geometry|interaction|style-pack] [--profile <json>] [--style-pack <name>] [--disable-anti-slop] [--json]'); process.exit(2); }
  if (cli.jsonOut) console.log(JSON.stringify(result, null, 2));
  else if (result.skipped) console.log(`deslop-verify SKIPPED (${result.reason})`);
  else if (result.violations.length) {
    console.error(`deslop-verify FAILED (${result.violations.length} violation(s), check=${cli.check}):`);
    for (const v of result.violations) console.error(`  - [${v.group}/${v.code}] ${v.file ? `${v.file}:${v.line} ` : ''}${v.message}`);
  } else console.log(`deslop-verify PASSED (mode=${result.mode}, check=${cli.check}, files=${result.filesChecked ?? 1}, 0 violations)`);
  process.exit(result.violations.length ? 1 : 0);
}

if (process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url))) {
  await main();
}
