#!/usr/bin/env node
// Zero-dependency portable rules.json verifier for Hive and non-Hive contributors.
// Usage:
//   node scripts/verify-rules.mjs [--staged | --diff [base] | --ci [--base ref] | --ui | --install-hooks | --hook pre-tool | --hook stop]
import fs from 'node:fs';
import path from 'node:path';
import { execSync, spawnSync } from 'node:child_process';

const ROOT = execGit('rev-parse --show-toplevel') || process.cwd();
const RULES_PATH = path.join(ROOT, 'rules.json');

function execGit(args, opts = {}) {
  try {
    return execSync(`git ${args}`, { cwd: opts.cwd || process.cwd(), encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
  } catch {
    return '';
  }
}

function globAtom(glob, str) {
  const g = String(glob || '').trim().replace(/\\/g, '/');
  const s = String(str || '').trim().replace(/\\/g, '/');
  if (!g || g === '*') return true;
  if (!s) return false;
  let re = '^';
  for (let i = 0; i < g.length; i++) {
    const ch = g[i];
    if (ch === '*') {
      if (g[i + 1] === '*') { re += '.*'; i++; if (g[i + 1] === '/') i++; }
      else re += '[^/]*';
    } else if (ch === '?') re += '[^/]';
    else re += ch.replace(/[.+^${}()|[\]\\]/g, '\\$&');
  }
  return new RegExp(re + '$', 'i').test(s);
}

function expandBraces(pattern) {
  const m = pattern.match(/\{([^{}]+)\}/);
  if (!m) return [pattern];
  const out = [];
  for (const alt of m[1].split(',')) {
    out.push(...expandBraces(pattern.slice(0, m.index) + alt.trim() + pattern.slice(m.index + m[0].length)));
  }
  return out;
}

function globMatches(pattern, str) {
  if (!pattern || pattern === '*') return true;
  const parts = [];
  let depth = 0, start = 0;
  for (let i = 0; i < pattern.length; i++) {
    if (pattern[i] === '{') depth++;
    else if (pattern[i] === '}') depth = Math.max(0, depth - 1);
    else if (pattern[i] === '|' && depth === 0) { parts.push(pattern.slice(start, i)); start = i + 1; }
  }
  parts.push(pattern.slice(start));
  for (const p of parts) {
    for (const exp of expandBraces(p.trim())) {
      if (globAtom(exp, str)) return true;
      if (exp.startsWith('**/') && globAtom(exp.slice(3), str)) return true;
    }
  }
  return false;
}

function hexIsBannedYellow(hex) {
  const h = hex.replace(/^#/, '');
  if (!/^[0-9a-f]+$/i.test(h)) return false;
  let r, g, b;
  if (h.length === 3) { r = parseInt(h[0] + h[0], 16); g = parseInt(h[1] + h[1], 16); b = parseInt(h[2] + h[2], 16); }
  else if (h.length === 6 || h.length === 8) { r = parseInt(h.slice(0, 2), 16); g = parseInt(h.slice(2, 4), 16); b = parseInt(h.slice(4, 6), 16); }
  else return false;
  const rn = r / 255, gn = g / 255, bn = b / 255;
  const max = Math.max(rn, gn, bn), min = Math.min(rn, gn, bn), d = max - min, l = (max + min) / 2;
  if (d < 1e-6) return false;
  const s = d / (1 - Math.abs(2 * l - 1));
  let hue = max === rn ? ((gn - bn) / d) % 6 : max === gn ? (bn - rn) / d + 2 : (rn - gn) / d + 4;
  hue *= 60;
  if (hue < 0) hue += 360;
  return hue >= 36 && hue <= 68 && s >= 0.35 && l >= 0.25;
}

function loadRules() {
  if (!fs.existsSync(RULES_PATH)) throw new Error(`Missing ${RULES_PATH}`);
  const doc = JSON.parse(fs.readFileSync(RULES_PATH, 'utf8'));
  if (!Array.isArray(doc.rules)) throw new Error('rules.json must contain a "rules" array');
  return doc;
}

function parseGitDiff(diffText) {
  const files = new Set();
  const added = [];
  let curFile = '', lineNo = 0;
  for (const line of diffText.split('\n')) {
    if (line.startsWith('+++ b/')) { curFile = line.slice(6).trim(); files.add(curFile); }
    else if (line.startsWith('@@ ')) {
      const m = line.match(/\+(\d+)/);
      lineNo = m ? Number(m[1]) : 0;
    } else if (line.startsWith('+') && !line.startsWith('+++')) {
      if (curFile) added.push({ file: curFile, line: lineNo, text: line.slice(1) });
      lineNo++;
    }
  }
  return { files: [...files], added };
}

function collectDiff(mode, baseRef) {
  let diff = '';
  let nameList = '';
  if (mode === 'staged') {
    diff = execGit('diff --cached --unified=0 --', { cwd: ROOT });
    nameList = execGit('diff --cached --name-only --', { cwd: ROOT });
  } else {
    const ref = baseRef || 'HEAD';
    diff = execGit(`diff --unified=0 ${ref} --`, { cwd: ROOT });
    nameList = execGit(`diff --name-only ${ref} --`, { cwd: ROOT });
  }
  const parsed = parseGitDiff(diff);
  for (const f of nameList.split('\n').map(x => x.trim()).filter(Boolean)) {
    if (!parsed.files.includes(f)) parsed.files.push(f);
  }
  return parsed;
}

function findChrome() {
  const cands = [
    process.env.CHROME_PATH,
    '/opt/chromium/chrome',
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
  ].filter(Boolean);
  for (const p of cands) { if (fs.existsSync(p)) return p; }
  const pwRoot = path.join(process.env.HOME || '/root', '.cache', 'ms-playwright');
  if (fs.existsSync(pwRoot)) {
    for (const d of fs.readdirSync(pwRoot).filter(x => x.startsWith('chromium')).sort().reverse()) {
      for (const sub of ['chrome-linux/chrome', 'chrome-linux64/chrome', 'chrome-mac/Chromium.app/Contents/MacOS/Chromium']) {
        const p = path.join(pwRoot, d, sub);
        if (fs.existsSync(p)) return p;
      }
    }
  }
  return '';
}

function runDiffChecks(doc, eventName, diffData, opts = {}) {
  const failures = [];
  const warnings = [];
  const exemptions = [];
  const timeoutMs = (doc.defaults?.command_timeout_secs || 30) * 1000;
  const marker = doc.defaults?.exempt_marker || '@rule-exempt:';

  for (const rule of doc.rules) {
    if (rule.severity === 'guide') continue;
    const evs = rule.when?.events || [];
    if (evs.length && !evs.includes(eventName)) continue;
    const diffGlob = rule.when?.diff_glob || '*';
    const check = rule.check || {};
    const exemptTag = `${marker}${rule.id}`;
    const bucket = rule.severity === 'warn' ? warnings : failures;

    if (check.kind === 'path_guard') {
      for (const f of diffData.files) {
        if ((check.deny_write_globs || []).some(g => globMatches(g, f))) {
          bucket.push(`[${rule.id}] ${f} — ${rule.summary}`);
        }
      }
    } else if (check.kind === 'diff_ban') {
      const regexes = (check.added_regexes || []).map(r => new RegExp(r, 'i'));
      const lits = (check.added_literals || []).map(l => l.toLowerCase());
      for (const row of diffData.added) {
        if (!globMatches(diffGlob, row.file)) continue;
        if (rule.exempt_tag && row.text.includes(exemptTag)) {
          exemptions.push(`${rule.id} @ ${row.file}:${row.line}`);
          continue;
        }
        const low = row.text.toLowerCase();
        const litHit = lits.find(l => low.includes(l));
        const reHit = litHit ? null : regexes.find(re => re.test(row.text));
        let yellowHit = null;
        if (!litHit && !reHit && check.ban_yellow_hex) {
          const matches = row.text.match(/#[0-9a-fA-F]{3,8}\b/g) || [];
          yellowHit = matches.find(hexIsBannedYellow) || null;
        }
        if (litHit || reHit || yellowHit) {
          const why = litHit ? `matched "${litHit}"` : yellowHit ? `banned yellow ${yellowHit}` : `matched /${reHit.source}/`;
          bucket.push(`[${rule.id}] ${row.file}:${row.line} — ${rule.summary} (${why})`);
        }
      }
    } else if (check.kind === 'file_budget') {
      const maxLoc = check.max_file_loc || 2000;
      const warnLoc = check.warn_file_loc || 1000;
      const sups = check.ban_suppressions || [];
      for (const f of diffData.files) {
        if (!globMatches(diffGlob, f)) continue;
        const abs = path.join(ROOT, f);
        if (!fs.existsSync(abs) || !fs.statSync(abs).isFile()) continue;
        const raw = fs.readFileSync(abs, 'utf8');
        const loc = raw.split('\n').length;
        if (loc > maxLoc) {
          if (rule.exempt_tag && raw.includes(exemptTag)) exemptions.push(`${rule.id} @ ${f}`);
          else bucket.push(`[${rule.id}] ${f} (${loc} LOC > ${maxLoc}) — ${rule.summary}`);
        } else if (loc > warnLoc) {
          warnings.push(`[${rule.id}] ${f} is ${loc} LOC (soft warning > ${warnLoc})`);
        }
      }
      for (const row of diffData.added) {
        if (!globMatches(diffGlob, row.file)) continue;
        if (rule.exempt_tag && row.text.includes(exemptTag)) { exemptions.push(`${rule.id} @ ${row.file}:${row.line}`); continue; }
        const sup = sups.find(s => row.text.includes(s));
        if (sup) bucket.push(`[${rule.id}] ${row.file}:${row.line} — ${rule.summary} (suppression ${sup})`);
      }
    } else if (check.kind === 'command' && check.cmd) {
      if (diffGlob !== '*' && !diffData.files.some(f => globMatches(diffGlob, f))) continue;
      const res = spawnSync(check.cmd, { cwd: ROOT, shell: true, encoding: 'utf8', timeout: timeoutMs });
      if (res.status !== 0) {
        const tail = ((res.stderr || '') + (res.stdout || '')).trim().slice(-400);
        bucket.push(`[${rule.id}] command failed (${check.cmd}): ${tail}`);
      }
    } else if (check.kind === 'ui_dom' && check.script) {
      const uiChanged = opts.forceUi || diffData.files.some(f => globMatches(diffGlob, f));
      if (!uiChanged) continue;
      const chromePath = findChrome();
      if (!chromePath) {
        if (opts.forceUi) bucket.push(`[${rule.id}] Chrome/Chromium binary not found for --ui verification.`);
        else warnings.push(`[${rule.id}] skipped ui_dom (no headless Chrome/Chromium installed in this environment).`);
        continue;
      }
      const res = spawnSync(process.execPath, [path.join(ROOT, check.script)], { cwd: ROOT, env: { ...process.env, CHROME_PATH: chromePath }, encoding: 'utf8', timeout: 90_000 });
      if (res.status !== 0) {
        const tail = ((res.stderr || '') + (res.stdout || '')).trim().slice(-500);
        bucket.push(`[${rule.id}] UI verifier failed:\n${tail}`);
      }
    }
  }
  return { failures, warnings, exemptions };
}

function handlePreToolHook(doc) {
  if (process.env.HIVE_HOOK_ACTIVE === '1') process.exit(0);
  const raw = fs.readFileSync(0, 'utf8').trim();
  if (!raw) process.exit(0);
  let ev = {};
  try { ev = JSON.parse(raw); } catch { process.exit(0); }
  const toolName = String(ev.tool_name || ev.toolName || ev.toolCall?.name || '');
  const input = ev.tool_input || ev.toolInput || ev.toolCall?.arguments || {};
  const targetPath = String(input.file_path || input.path || input.Path || input.target_file || '');
  const cmd = String(input.command || input.CommandLine || input.cmd || '');
  const relPath = targetPath.startsWith(ROOT + path.sep) ? path.relative(ROOT, targetPath) : targetPath;

  for (const rule of doc.rules) {
    if (rule.severity !== 'block' || !(rule.when?.events || []).includes('pre_tool')) continue;
    const c = rule.check || {};
    if (c.kind === 'path_guard' && relPath) {
      if ((c.deny_write_globs || []).some(g => globMatches(g, relPath))) {
        console.log(JSON.stringify({ decision: 'block', reason: `[${rule.id}] ${rule.summary} (${relPath})` }));
        process.exit(2);
      }
    } else if (c.kind === 'cmd_guard' && cmd && c.deny_regex) {
      if (!rule.when?.tool_glob || globMatches(rule.when.tool_glob, toolName)) {
        if (new RegExp(c.deny_regex, 'i').test(cmd)) {
          console.log(JSON.stringify({ decision: 'block', reason: `[${rule.id}] ${rule.summary}` }));
          process.exit(2);
        }
      }
    }
  }
  process.exit(0);
}

function main() {
  const args = process.argv.slice(2);
  if (args.includes('--install-hooks')) {
    execSync('git config core.hooksPath .githooks', { cwd: ROOT, stdio: 'inherit' });
    console.log('Configured git core.hooksPath -> .githooks');
    return;
  }
  const doc = loadRules();
  const hookIdx = args.indexOf('--hook');
  if (hookIdx >= 0) {
    const kind = args[hookIdx + 1] || '';
    if (kind === 'pre-tool') return handlePreToolHook(doc);
    if (kind === 'stop') {
      if (process.env.HIVE_HOOK_ACTIVE === '1') process.exit(0);
      const res = runDiffChecks(doc, 'stop', collectDiff('diff', 'HEAD'));
      if (res.failures.length) {
        console.log(JSON.stringify({ decision: 'block', reason: `rules.json violations:\n- ${res.failures.join('\n- ')}` }));
        process.exit(2);
      }
      process.exit(0);
    }
  }
  const isStaged = args.includes('--staged');
  const isCi = args.includes('--ci');
  const forceUi = args.includes('--ui');
  const baseIdx = args.indexOf('--base');
  const diffIdx = args.indexOf('--diff');
  const baseRef = baseIdx >= 0 ? args[baseIdx + 1] : (diffIdx >= 0 && args[diffIdx + 1] && !args[diffIdx + 1].startsWith('-') ? args[diffIdx + 1] : 'HEAD');
  const mode = isStaged ? 'staged' : 'diff';
  const eventName = isStaged ? 'pre_commit' : isCi ? 'ci' : 'stop';
  const diffData = collectDiff(mode, baseRef);
  const { failures, warnings, exemptions } = runDiffChecks(doc, eventName, diffData, { forceUi });
  if (exemptions.length) console.log(`Exemptions (${exemptions.length}): ${exemptions.join(', ')}`);
  if (warnings.length) console.warn(`Warnings (${warnings.length}):\n  ${warnings.join('\n  ')}`);
  if (failures.length) {
    console.error(`FAIL (${failures.length} rule violation(s)):\n  - ${failures.join('\n  - ')}`);
    process.exit(1);
  }
  console.log(`PASS: rules.json verified (${eventName}, ${diffData.files.length} changed file(s), ${doc.rules.length} rules loaded).`);
}

main();
