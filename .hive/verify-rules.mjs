#!/usr/bin/env node
// Zero-dependency portable rules.json verifier for Hive and non-Hive contributors.
// Usage:
//   node .hive/verify-rules.mjs [--staged | --diff [base] | --ci [--base ref] | --ui | --check-subagent-parity | --install-hooks | --hook pre-tool | --hook stop]
import fs from 'node:fs';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { findChrome, runManagedCommand } from '../apps/ui/verify/headless-browser.mjs';
import { checkStructureAddedLines } from './check-structure.mjs';
import {
  checkCoreGates,
  checkCorePurity,
  checkEvalSuiteInvariants,
  checkNoHardcodedPersonalRuleIds,
  checkProductInvariants,
  checkSayItOnceInvariants,
  checkSubagentParityInvariants,
  checkTangibleOutcomeInvariants,
  checkUpgradePurity,
  checkVisualClutterInvariants,
  findRawPersonalIds,
  readRustModule,
} from './verify-invariants.mjs';
export {
  checkCoreGates,
  checkCorePurity,
  checkEvalSuiteInvariants,
  checkNoHardcodedPersonalRuleIds,
  checkProductInvariants,
  checkSayItOnceInvariants,
  checkSubagentParityInvariants,
  checkTangibleOutcomeInvariants,
  checkUpgradePurity,
  checkVisualClutterInvariants,
  findRawPersonalIds,
  readRustModule,
};

const ROOT = execGit('rev-parse --show-toplevel') || process.cwd();
const RULES_PATH = path.join(ROOT, 'rules.json');

function execGit(args, opts = {}) {
  try {
    return execSync(`git ${args}`, { cwd: opts.cwd || process.cwd(), encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, stdio: ['ignore', 'pipe', 'ignore'] }).trim();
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
      if (g[i + 1] === '*') {
        if (g[i + 2] === '/') { re += '(?:.*/)?'; i += 2; }
        else { re += '.*'; i++; }
      } else re += '[^/]*';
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

function loadRules() {
  if (!fs.existsSync(RULES_PATH)) throw new Error(`Missing ${RULES_PATH}`);
  const doc = JSON.parse(fs.readFileSync(RULES_PATH, 'utf8'));
  if (!Array.isArray(doc.rules)) throw new Error('rules.json must contain a "rules" array');
  return doc;
}

function parseGitDiff(diffText) {
  const files = new Set();
  const added = [];
  const removed = [];
  let curFile = '', lineNo = 0;
  for (const line of diffText.split('\n')) {
    if (line.startsWith('+++ b/')) { curFile = line.slice(6).trim(); files.add(curFile); }
    else if (line.startsWith('@@ ')) {
      const m = line.match(/\+(\d+)/);
      lineNo = m ? Number(m[1]) : 0;
    } else if (line.startsWith('+') && !line.startsWith('+++')) {
      if (curFile) added.push({ file: curFile, line: lineNo, text: line.slice(1) });
      lineNo++;
    } else if (line.startsWith('-') && !line.startsWith('---')) {
      if (curFile) removed.push({ file: curFile, text: line.slice(1) });
    }
  }
  return { files: [...files], added, removed };
}

const STRICT_POLICY_GLOBS = ['**/prompts/**', 'rules.json', '.hive/**'];
const CODE_POLICY_GLOBS = ['**/scheduler*.rs', '**/gates.rs', '**/tool_schema.rs', '**/rules_ops.rs', '**/compiler.rs', 'apps/ui/web/**', 'apps/ui/src/**', 'apps/mac/**'];

function isSubstantivePolicyLine(line) {
  const t = String(line || '').trim();
  if (t.length < 12) return false;
  if (t.startsWith('//') || t.startsWith('#') || t.startsWith('/*') || t.startsWith('*') || t.startsWith('<!--')) return false;
  return (t.match(/[a-zA-Z0-9]/g) || []).length >= 6;
}

function checkDiffReversalOscillation(diffData) {
  const decisionsPath = path.join(ROOT, '.hive', 'decisions.jsonl');
  const existingDecisions = fs.existsSync(decisionsPath)
    ? fs.readFileSync(decisionsPath, 'utf8').split('\n').map(l => { try { return JSON.parse(l); } catch { return null; } }).filter(Boolean)
    : [];
  const decisionsDirty = Boolean(execGit('status --porcelain -- .hive/decisions.jsonl', { cwd: ROOT }));
  const addedDecisionEntries = diffData.added
    .filter(r => r.file === '.hive/decisions.jsonl')
    .map(r => { try { return JSON.parse(r.text); } catch { return null; } })
    .filter(Boolean);
  const byFile = new Map();
  for (const row of diffData.removed || []) {
    const isStrict = STRICT_POLICY_GLOBS.some(g => globMatches(g, row.file)) || existingDecisions.some(d => (d.files || []).some(g => globMatches(g, row.file)));
    const isCodePol = CODE_POLICY_GLOBS.some(g => globMatches(g, row.file));
    if (!isStrict && !isCodePol) continue;
    const t = row.text.trim();
    if (!isSubstantivePolicyLine(t)) continue;
    if (!byFile.has(row.file)) byFile.set(row.file, { isStrict, lines: [] });
    byFile.get(row.file).lines.push(t);
  }
  const failures = [], warnings = [];
  for (const [file, info] of byFile.entries()) {
    if (info.lines.length < 2) continue;
    const logTxt = execGit(`log -n 10 -p -U0 --format=HIVE_COMMIT:%h%x09%ad%x09%s --date=short -- "${file}"`, { cwd: ROOT });
    if (!logTxt) continue;
    const commits = [];
    for (const ln of logTxt.split('\n')) {
      if (ln.startsWith('HIVE_COMMIT:')) {
        const [sha = '', dt = '', ...sub] = ln.slice('HIVE_COMMIT:'.length).split('\t');
        commits.push({ sha, dt, sub: sub.join('\t'), added: new Set() });
      } else if (ln.startsWith('+') && !ln.startsWith('+++') && commits.length) {
        const t = ln.slice(1).trim();
        if (isSubstantivePolicyLine(t)) commits[commits.length - 1].added.add(t);
      }
    }
    const matched = [];
    let culprit = null;
    for (const rem of info.lines) {
      const c = commits.find(cm => cm.added.has(rem));
      if (c) { matched.push(rem); if (!culprit) culprit = c; }
    }
    if (matched.length >= 2 && culprit) {
      const hasSynth = addedDecisionEntries.some(d => (d.files || []).some(g => globMatches(g, file)))
        || existingDecisions.some(d => (d.files || []).some(g => globMatches(g, file)) && (String(d.date || '') > culprit.dt || (decisionsDirty && String(d.date || '') >= culprit.dt)))
        || diffData.added.some(r => r.file === file && r.text.toLowerCase().includes('@synthesis:'));
      if (hasSynth) continue;
      const msg = `[hive.diff-reversal-oscillation-guard] ${file}: deleting ${matched.length} substantive policy line(s) added in ${culprit.sha} (${culprit.dt} "${culprit.sub}"). Add a synthesis entry to .hive/decisions.jsonl (or @synthesis: note).`;
      if (info.isStrict) failures.push(msg); else warnings.push(msg);
    }
  }
  return { failures, warnings };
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
  parsed.removedLinesSet = new Set(parsed.removed.map(r => String(r.text || '').trim()).filter(Boolean));
  for (const f of nameList.split('\n').map(x => x.trim()).filter(Boolean)) {
    if (!parsed.files.includes(f)) parsed.files.push(f);
  }
  return parsed;
}

async function runDiffChecks(doc, eventName, diffData, opts = {}) {
  const failures = [];
  const warnings = [];
  const exemptions = [];
  if (['stop', 'pre_commit', 'pre_push', 'ci'].includes(eventName)) {
    const rev = checkDiffReversalOscillation(diffData);
    failures.push(...rev.failures);
    warnings.push(...rev.warnings);
    failures.push(...checkNoHardcodedPersonalRuleIds(diffData));
    if (diffData.files.some(f => /^(?:product-design\/web\/|automation\/desktop\/mac\/)/.test(f))) failures.push(...checkVisualClutterInvariants());
    if (diffData.files.some(f => f === '.hive/evals/harness_eval_suite.json')) failures.push(...checkEvalSuiteInvariants());
  }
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
        if (litHit || reHit) {
          const why = litHit ? `matched "${litHit}"` : `matched /${reHit.source}/`;
          bucket.push(`[${rule.id}] ${row.file}:${row.line} — ${rule.summary} (${why})`);
        }
      }
    } else if (check.kind === 'file_budget') {
      const baseMaxLoc = check.max_file_loc || 2000;
      const testMaxLoc = check.max_test_file_loc || baseMaxLoc;
      const warnLoc = check.warn_file_loc || 1000;
      const TEST_FILE_RE = /(?:^|\/)(?:tests\/|__tests__\/|tests?(?:_[^/]*)?\.[^/]+$|[^/]+[._](?:test|tests|spec)\.[^/]+$)/i;
      const sups = check.ban_suppressions || [];
      for (const f of diffData.files) {
        if (!globMatches(diffGlob, f)) continue;
        const abs = path.join(ROOT, f);
        if (!fs.existsSync(abs) || !fs.statSync(abs).isFile()) continue;
        const raw = fs.readFileSync(abs, 'utf8');
        const loc = raw.split('\n').length;
        const isTestFile = TEST_FILE_RE.test(f);
        const maxLoc = isTestFile ? testMaxLoc : baseMaxLoc;
        if (loc > maxLoc) {
          if (rule.exempt_tag && raw.includes(exemptTag)) exemptions.push(`${rule.id} @ ${f}`);
          else bucket.push(`[${rule.id}] ${f} (${loc} LOC > ${maxLoc}) — ${rule.summary}`);
        } else if (!isTestFile && loc > warnLoc) {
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
      const res = await runManagedCommand(check.cmd, [], { cwd: ROOT, shell: true, timeoutMs });
      if (res.status !== 0) {
        const tail = ((res.stderr || '') + (res.stdout || '')).trim().slice(-400);
        bucket.push(`[${rule.id}] command failed (${check.cmd}): ${tail}`);
      }
    } else if (check.kind === 'ast_structure') {
      const byFile = new Map();
      for (const row of diffData.added) {
        if (!globMatches(diffGlob, row.file)) continue;
        if (!byFile.has(row.file)) byFile.set(row.file, []);
        byFile.get(row.file).push(row);
      }
      const removedLinesSet = diffData.removedLinesSet
        || new Set((diffData.removed || []).map(r => String(r.text || '').trim()).filter(Boolean));
      for (const [f, lines] of byFile.entries()) {
        for (const msg of checkStructureAddedLines(f, lines, removedLinesSet)) bucket.push(msg);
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
      const res = await runManagedCommand(process.execPath, [path.join(ROOT, check.script)], { cwd: ROOT, env: { ...process.env, CHROME_PATH: chromePath }, timeoutMs: 90_000 });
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

async function main() {
  const args = process.argv.slice(2);
  const checkFlags = [
    ['--check-eval-suite', checkEvalSuiteInvariants, 'Harness eval suite'],
    ['--check-visual-clutter', checkVisualClutterInvariants, 'Visual clutter static'],
    ['--check-tangible-outcomes', checkTangibleOutcomeInvariants, 'Tangible task outcomes'],
    ['--check-core-purity', () => checkCorePurity(), 'Core rule-tier purity'],
    ['--check-core-gates', checkCoreGates, 'Core vs personal server gates'],
    ['--check-product-invariants', () => checkProductInvariants(), 'Hive product'],
    ['--check-say-it-once', checkSayItOnceInvariants, 'Say-It-Once'],
    ['--check-subagent-parity', checkSubagentParityInvariants, '1:1 subagent parity'],
  ].filter(([flag]) => args.includes(flag));
  if (checkFlags.length) {
    for (const [, fn, lbl] of checkFlags) {
      const errs = fn();
      if (errs.length) { console.error(`FAIL (${errs.length}):\n  - ${errs.join('\n  - ')}`); process.exit(1); }
      console.log(`PASS: ${lbl} invariants verified.`);
    }
    return;
  }
  if (args.includes('--install-hooks')) {
    execSync('git config core.hooksPath .githooks', { cwd: ROOT, stdio: 'inherit' });
    for (const h of ['.githooks/pre-commit', '.githooks/pre-push', 'scripts/verify-ci.sh']) {
      const p = path.join(ROOT, h);
      if (fs.existsSync(p)) fs.chmodSync(p, 0o755);
    }
    console.log('Configured git core.hooksPath -> .githooks (pre-commit + pre-push active)');
    return;
  }
  const doc = loadRules();
  const hookIdx = args.indexOf('--hook');
  if (hookIdx >= 0) {
    const kind = args[hookIdx + 1] || '';
    if (kind === 'pre-tool') return handlePreToolHook(doc);
    if (kind === 'stop') {
      if (process.env.HIVE_HOOK_ACTIVE === '1') process.exit(0);
      const res = await runDiffChecks(doc, 'stop', collectDiff('diff', 'HEAD'));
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
  const { failures, warnings, exemptions } = await runDiffChecks(doc, eventName, diffData, { forceUi });
  if (exemptions.length) console.log(`Exemptions (${exemptions.length}): ${exemptions.join(', ')}`);
  if (warnings.length) console.warn(`Warnings (${warnings.length}):\n  ${warnings.join('\n  ')}`);
  if (failures.length) {
    console.error(`FAIL (${failures.length} rule violation(s)):\n  - ${failures.join('\n  - ')}`);
    process.exit(1);
  }
  console.log(`PASS: rules.json verified (${eventName}, ${diffData.files.length} changed file(s), ${doc.rules.length} rules loaded).`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
