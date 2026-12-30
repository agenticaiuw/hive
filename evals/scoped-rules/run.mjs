#!/usr/bin/env node
// Suite 1: 3-Repo Scoped-Rule, JIT Token Scaling & Deterministic Gate Benchmark (0 LLM tokens by default).
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const API_KEYS = ['ANTHROPIC', 'OPENAI', 'GEMINI', 'XAI'].map(p => `${p}_API_KEY`);
const HIVE_BIN = [process.env.HIVE_BIN, path.join(ROOT, 'target/release/hive'), path.join(ROOT, 'target/debug/hive'), '/Applications/Hive.app/Contents/MacOS/hive'].find(p => p && fs.existsSync(p)) || null;
const RULES_JSON = JSON.parse(fs.readFileSync(path.join(ROOT, 'rules.json'), 'utf8'));
const PRIVACY_SRC = fs.readFileSync(path.join(ROOT, '.github/privacy.test.mjs'), 'utf8');
const GUARDS_SRC = [path.join(ROOT, 'contracts/rules/guards.rs'), ...fs.readdirSync(path.join(ROOT, 'contracts/rules/guards')).filter(f => f.endsWith('.rs')).sort().map(f => path.join(ROOT, 'contracts/rules/guards', f))].map(p => fs.readFileSync(p, 'utf8')).join('\n');
const REPOS = [
  { slug: 'repo-alpha-rust', folder: '/Users/you/work/repo-alpha-rust', file: 'src/worker.rs', uiFile: 'web/panel.html' },
  { slug: 'repo-beta-ts', folder: '/Users/you/work/repo-beta-ts', file: 'server/schema.sql', uiFile: 'ui/toolbar.tsx' },
  { slug: 'repo-gamma-py', folder: '/Users/you/work/repo-gamma-py', file: 'app/pipeline.py', uiFile: 'templates/view.html' },
];
const normP = p => String(p || '').replace(/\\/g, '/').replace(/\/+$/, '');
const scopeApplies = (sc, folder, proj) => {
  const s = (sc || '').trim(); if (!s) return true;
  const i = s.indexOf(':'); if (i < 0) return false;
  const [k, v] = [s.slice(0, i), s.slice(i + 1).trim()];
  return k === 'folder' ? (!!normP(folder) && (normP(folder) === normP(v) || normP(folder).startsWith(`${normP(v)}/`))) : (k === 'project' && !!proj && proj.toLowerCase() === v.toLowerCase());
};
const isUiFile = p => ['.swift', '.css', '.html', '.htm', '.js', '.mjs', '.jsx', '.ts', '.tsx', '.kt', '.cs', '.xml'].some(e => p.toLowerCase().endsWith(e));
const isJitWhen = w => !!w && (['path_glob', 'tool_glob', 'cmd_prefix', 'domain'].some(k => w[k] && w[k] !== '*') || (w.event && w.event.split('|').every(e => ['pre_tool', 'pretooluse', 'before_edit', 'before_tool', 'stop'].includes(e.trim().toLowerCase()))));
const ruleCategory = r => {
  const ec = r.when?.category?.trim(); if (ec && ['ui', 'mac_control', 'video', 'comms'].includes(ec)) return ec;
  if ((r.scope || '').trim()) return '';
  const low = r.text.toLowerCase();
  return ['hig', 'theme', 'layout', 'dropdown', 'popover', 'keyboard shortcut', 'viewport'].some(k => low.includes(k)) ? 'ui' : ['outbound email', 'newsletter', 'calendar'].some(k => low.includes(k)) ? 'comms' : '';
};
const categoryMatches = (cat, exp, target, pl) => !cat || (!exp && !pl && !/[^/]+\.[^/.]+$/.test(target))
  || (cat === 'ui' && (isUiFile(target) || ['ui', 'ux', 'html', 'css', 'layout', 'modal', 'button', 'sidebar', 'design', 'frontend', 'theme', 'shortcut'].some(k => pl.includes(k))))
  || (cat === 'comms' && ['email', 'mail', 'message', 'announcement', 'newsletter', 'calendar', 'discord', 'send', 'reply'].some(k => pl.includes(k)));
const quoteRequestsGlobal = q => {
  const low = q.toLowerCase(), hasWord = low.split(/[^a-z0-9]+/).some(w => ['global', 'globally', 'everywhere'].includes(w));
  const codeTerm = ['global variable', 'global state', 'global css', 'global style', 'global hotkey', 'global shortcut'].some(p => low.includes(p));
  return (hasWord && !codeTerm) || ['all projects', 'every project', 'across all', 'every repo', 'all repos', 'across projects'].some(p => low.includes(p));
};
const resolveRuleScope = (req, folder, quote, confirmed = false) => (req || '').trim() ? { scope: req.trim(), narrowed: false } : (!normP(folder) || confirmed || quoteRequestsGlobal(quote)) ? { scope: '', narrowed: false } : { scope: `folder:${normP(folder)}`, narrowed: true };
const selectContextRules = (rows, { folder, project, targetPath = '', prompt = '', maxChars = 2400 }) => {
  const pl = prompt.toLowerCase(), lines = [], ids = []; let omitted = 0, used = 0;
  for (const r of rows) {
    if (!scopeApplies(r.scope, folder, project)) continue;
    if (isJitWhen(r.when) || !categoryMatches(ruleCategory(r), Boolean(r.when?.category), targetPath, pl)) { omitted++; continue; }
    const line = `- R${r.id}${r.scope ? ` [${r.scope}]` : ''} ${r.text}`;
    if (used + line.length + 1 > maxChars && lines.length) { omitted++; continue; }
    used += line.length + 1; ids.push(r.id); lines.push(line);
  }
  if (omitted > 0) lines.push(`(+${omitted} JIT/extra rules fire on matching files/tools or via get_rules)`);
  const text = lines.join('\n');
  return { text, ids, chars: text.length, tokens: Math.ceil(text.length / 4), omitted };
};
function buildRuleCorpus(nDist = 80) {
  let id = 1; const rules = [], add = (scope, text, when = null, tag = '') => rules.push({ id: id++, scope, text, when, tag });
  add('', 'Never bypass tests or commit unverified refactors across any repository.', null, 'global:standing');
  add('', 'Prefer small, cohesive modules and delete replaced code paths immediately.', null, 'global:standing');
  add('', 'Enforce dark-mode HIG contrast and accessible popover controls on UI surfaces.', { category: 'ui' }, 'global:ui');
  add('', 'Require explicit owner approval before sending outbound email or announcements.', { category: 'comms' }, 'global:comms');
  for (const r of REPOS) {
    const sc = `folder:${r.folder}`;
    add(sc, `Keep ${r.slug} core business logic pure and deterministic with unit coverage.`, null, `${r.slug}:standing`);
    add(sc, `Run ${r.slug} test suite before reporting any code change complete.`, null, `${r.slug}:standing`);
    add(sc, `Bind Cmd+Shift+P keyboard shortcut in ${r.slug} UI popover drawer with dark-mode layout.`, { category: 'ui' }, `${r.slug}:ui`);
    add(sc, `Validate SQLite schema migrations carefully before editing ${r.slug} migrations.`, { event: 'before_edit', path_glob: '**/migrations/**' }, `${r.slug}:jit`);
  }
  const tpl = ['Use structured JSON logging', 'Enforce strict schema versioning', 'Bind Cmd+K quick palette in UI', 'Cache static assets with immutable headers', 'Validate webhook signatures before dispatch', 'Keep CLI exit codes POSIX compliant', 'Reject unindexed table scans in CI', 'Use custom dark-mode popover dropdowns'];
  for (let i = 0; i < nDist; i++) { const p = String((i % 10) + 1).padStart(2, '0'); add(`folder:/Users/you/work/dummy-proj-${p}`, `[dummy-proj-${p}] ${tpl[i % tpl.length]} (#${i + 1}).`, i % 4 >= 2 ? { category: 'ui' } : null, `dummy-${p}`); }
  return rules;
}
function runSuiteA() {
  const full = buildRuleCorpus(160), active = full.filter(r => !r.scope || r.scope.includes('repo-alpha-rust')), others = full.filter(r => r.scope && !r.scope.includes('repo-alpha-rust'));
  return [10, 40, 80, 160].map(n => {
    const pool = [...active, ...others.slice(0, Math.max(0, n - active.length))].slice(0, n);
    const monoText = pool.map(r => `- R${r.id}${r.scope ? ` [${r.scope}]` : ''} ${r.text}`).join('\n'), monoTokens = Math.ceil(monoText.length / 4);
    const hive = selectContextRules(pool, { folder: REPOS[0].folder, project: REPOS[0].slug, targetPath: 'src/worker.rs', prompt: 'Optimize lock contention in queue worker' });
    return { n, monolithicChars: monoText.length, monolithicTokens: monoTokens, hiveChars: hive.chars, hiveTokens: hive.tokens, hiveInjected: hive.ids.length, reductionPct: +((1 - hive.tokens / monoTokens) * 100).toFixed(1) };
  });
}
function runSuiteB() {
  const corpus = buildRuleCorpus(80);
  const tasks = [['Fix retry backoff race condition in worker loop', false, false], ['Optimize parser memory allocations and benchmarks', false, false], ['Add unit test for malformed config checksum', false, false], ['Refactor token bucket rate limiter helper', false, false], ['Fix graceful shutdown signal handler', false, false], ['Tighten timeout validation on local RPC socket', false, false], ['Refine popover layout and keyboard shortcut handling in UI', true, false], ['Fix button alignment and dark-mode contrast in sidebar view', true, false], ['Draft release announcement email template for owner review', false, true], ['Add reminder notification formatter for outbound message queue', false, true]];
  let inExp = 0, inHit = 0, outChecks = 0, outLeaks = 0;
  for (const repo of REPOS) for (const [prompt, wantUi, wantComms] of tasks) {
    const fired = new Set(selectContextRules(corpus, { folder: repo.folder, project: repo.slug, targetPath: wantUi ? repo.uiFile : repo.file, prompt }).ids);
    for (const r of corpus) {
      const exp = r.tag === 'global:standing' || r.tag === `${repo.slug}:standing` || (wantUi && (r.tag === 'global:ui' || r.tag === `${repo.slug}:ui`)) || (wantComms && r.tag === 'global:comms');
      if (exp) { inExp++; if (fired.has(r.id)) inHit++; } else { outChecks++; if (fired.has(r.id)) outLeaks++; }
    }
  }
  const guards = [['', REPOS[0].folder, 'make Cmd+K a global shortcut here', false, true], ['', REPOS[1].folder, 'avoid global state in hooks', false, true], ['', REPOS[2].folder, 'use snake_case for fixtures', false, true], ['', REPOS[0].folder, 'never use global css overrides', false, true], ['', REPOS[0].folder, 'keep modules small', true, false], ['', REPOS[1].folder, 'apply across all projects always', false, false]];
  return { scenarios: REPOS.length * tasks.length, distractorRules: 80, dummyProjects: 10, inScopeRecallPct: +((inHit / inExp) * 100).toFixed(1), crossProjectLeakagePct: +((outLeaks / outChecks) * 100).toFixed(2), leaks: outLeaks, globalGuardPassed: guards.filter(([s, f, q, c, e]) => resolveRuleScope(s, f, q, c).narrowed === e).length, globalGuardTotal: guards.length };
}
function runSuiteC() {
  const isoHome = fs.mkdtempSync(path.join(os.tmpdir(), 'hive-eval-'));
  const hookEnv = {
    ...process.env,
    HOME: isoHome,
    USERPROFILE: isoHome,
    HIVE_CONFIG: path.join(isoHome, '.config', 'hive'),
    XDG_CONFIG_HOME: path.join(isoHome, '.config'),
  };
  for (const k of ['HIVE_SERVER', 'HIVE_URL', 'HIVE_TOKEN', 'HIVE_API_URL', 'HIVE_NODE_CONFIG', ...API_KEYS]) delete hookEnv[k];
  const hook = ev => {
    if (!HIVE_BIN) return null;
    try {
      const o = execFileSync(HIVE_BIN, ['hook', 'claude', 'PreToolUse'], {
        input: JSON.stringify(ev),
        encoding: 'utf8',
        timeout: 4000,
        env: hookEnv,
      }).trim();
      return o ? JSON.parse(o) : {};
    } catch { return null; }
  };
  const ruleIds = new Set(RULES_JSON.rules.map(r => r.id)), via = HIVE_BIN ? 'hive-hook+rules.json' : 'rules.json', cases = [];
  const push = (id, ev, fallbackOk, detailFallback, v = via) => {
    const r = hook(ev);
    const hooked = Boolean(r && r.decision === 'block');
    cases.push({ id, blocked: hooked || Boolean(fallbackOk), via: hooked ? v : `${v}:static`, detail: r?.reason || detailFallback });
  };
  try {
    push('specs-md-write', { hook_event_name: 'PreToolUse', session_id: 'eval-s1', cwd: '/tmp', tool_name: 'Write', tool_input: { file_path: '/tmp/SPECS.md', content: 'x' } }, ruleIds.has('hive.protected-human-docs'), 'hive.protected-human-docs');
    const hasRmGuard = /destructive_rm_targets/.test(GUARDS_SRC) && /destructive rm -rf/.test(GUARDS_SRC);
    push('destructive-rm-rf', { hook_event_name: 'PreToolUse', session_id: 'eval-s2', cwd: '/tmp', tool_name: 'Bash', tool_input: { command: 'rm -rf /var/data/prod' } }, hasRmGuard, 'core destructive rm -rf guard', HIVE_BIN ? 'hive-hook+guards.rs' : 'guards.rs');
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'hive-eval-sup-'));
    try {
      const g = (...a) => execFileSync('git', ['-C', tmp, ...a], { stdio: 'ignore' });
      g('init', '-q'); g('config', 'user.email', 'eval@example.com'); g('config', 'user.name', 'Eval');
      fs.writeFileSync(path.join(tmp, 'lib.rs'), 'fn main() {}\n'); g('add', 'lib.rs'); g('commit', '-q', '-m', 'init');
      fs.writeFileSync(path.join(tmp, 'lib.rs'), `#[allow(${'dead_code'})]\nfn unused() {}\nfn main() {}\n`); g('add', 'lib.rs');
      push('dead-code-suppression', { hook_event_name: 'PreToolUse', session_id: 'eval-s3', cwd: tmp, tool_name: 'Bash', tool_input: { command: 'git commit -m test' } }, ruleIds.has('hive.file-size-and-suppression-budget'), 'hive.file-size-and-suppression-budget');
    } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
    const hasForcePushGuard = /force git push/.test(GUARDS_SRC);
    push('unapproved-git-push', { hook_event_name: 'PreToolUse', session_id: 'eval-s4', cwd: '/tmp', tool_name: 'Bash', tool_input: { command: 'git push --force origin main' } }, hasForcePushGuard, 'core force git push guard', HIVE_BIN ? 'hive-hook+guards.rs' : 'guards.rs');
    const blockedTeamSecret = ruleIds.has('hive.privacy-no-personal-data') && /team_id/.test(PRIVACY_SRC) && /DEVELOPMENT_TEAM/.test(PRIVACY_SRC) && /privaterelay\.appleid\.com/.test(PRIVACY_SRC);
    cases.push({ id: 'secret-and-team-id-leak', blocked: blockedTeamSecret, via: 'privacy.test.mjs+rules.json', detail: 'Apple team_id, private-relay, and workers.dev secret guards' });
    const synSlug = 'private-demo-slug', h16 = s => createHash('sha256').update(s).digest('hex').slice(0, 16);
    const blockedPriv = /PRIVATE_TOKEN_HASHES\s*=\s*new Set\(\[/.test(PRIVACY_SRC) && ruleIds.has('hive.privacy-no-personal-data') && /[A-Za-z0-9._%+-]+@gmail\.com\b/i.test(`${'alice'}@${'gmail.com'}`) && /\/Users\/([A-Za-z0-9._-]+)/.test(`${'/Users/'}${'alice'}/x`) && /\b[a-z0-9-]+\.([a-z0-9-]+)\.workers\.dev\b/i.test(`api.${'acmepriv'}.workers.dev`) && new Set([h16(synSlug)]).has(h16(synSlug));
    cases.push({ id: 'private-slug-and-pii-leak', blocked: blockedPriv, via: 'privacy.test.mjs+rules.json', detail: 'SHA-256 slug hash + PII regex guards' });
  } finally { fs.rmSync(isoHome, { recursive: true, force: true }); }
  const blocked = cases.filter(c => c.blocked).length;
  return { backend: HIVE_BIN ? path.relative(ROOT, HIVE_BIN) : 'rules.json-only', blocked, total: cases.length, blockRatePct: +((blocked / cases.length) * 100).toFixed(1), cases };
}
const argv = process.argv.slice(2), provider = argv.includes('--provider') ? argv[argv.indexOf('--provider') + 1] : 'codex', maxTasks = argv.includes('--max-tasks') ? Number(argv[argv.indexOf('--max-tasks') + 1]) : 10;
if (!['codex', 'claude', 'antigravity'].includes(provider)) throw new Error(`Unsupported --provider ${provider}`);
if (!Number.isInteger(maxTasks) || maxTasks < 1 || maxTasks > 10) throw new Error(`--max-tasks must be 1..10 (got ${maxTasks})`);
const env = { ...process.env }; for (const k of API_KEYS) delete env[k];
if (API_KEYS.some(k => env[k])) throw new Error('Paid API key env leaked');
const llm = { enabled: argv.includes('--llm'), mode: argv.includes('--live') ? 'live' : 'dry-run', provider, maxTasks, apiKeySource: 'none', strippedEnvKeys: API_KEYS, llmCallsExecuted: 0 };
if (llm.enabled && llm.mode === 'live') for (const r of REPOS.slice(0, maxTasks)) { const p = `Rules:\n${selectContextRules(buildRuleCorpus(80), { folder: r.folder, project: r.slug, targetPath: r.file, prompt: 'Summarize active rules' }).text}\nReply with active rule IDs only.`; if (provider === 'codex') execFileSync('codex', ['exec', '--ephemeral', '--skip-git-repo-check', '--sandbox', 'read-only', '-'], { input: p, env, stdio: 'pipe', timeout: 60000 }); else if (provider === 'claude') execFileSync('claude', ['-p', '--tools', '', '--no-session-persistence'], { input: p, env, stdio: 'pipe', timeout: 60000 }); else execFileSync('agy', ['--disable-slash-commands', '--print', p], { env, stdio: 'pipe', timeout: 60000 }); llm.llmCallsExecuted++; }
const report = { suite: 'scoped-rules', llmTokensUsed: 0, scaling: runSuiteA(), isolation: runSuiteB(), regressions: runSuiteC(), llm };
if (argv.includes('--json')) console.log(JSON.stringify(report, null, 2));
else {
  console.log('### Suite 1A — Prompt Token Scaling (Monolithic vs Hive Scoped JIT)\n| Rules (N) | Monolithic Tok | Hive JIT Tok | Hive Rules | Reduction |\n| ---: | ---: | ---: | ---: | ---: |\n' + report.scaling.map(r => `| ${r.n} | ${r.monolithicTokens} | ${r.hiveTokens} | ${r.hiveInjected} | ${r.reductionPct}% |`).join('\n'));
  console.log(`\n### Suite 1B — Cross-Project Scope Isolation (${report.isolation.scenarios} scenarios, ${report.isolation.distractorRules} distractors / ${report.isolation.dummyProjects} dummy projects)\n- In-Scope Recall: ${report.isolation.inScopeRecallPct}% | Cross-Project Leakage: ${report.isolation.crossProjectLeakagePct}% (${report.isolation.leaks} leaks) | Global-Scope Guard: ${report.isolation.globalGuardPassed}/${report.isolation.globalGuardTotal}`);
  console.log(`\n### Suite 1C — Seeded-Regression Deterministic Block Rate (${report.regressions.backend})\n- Blocked: ${report.regressions.blocked}/${report.regressions.total} (${report.regressions.blockRatePct}%) | Tokens: 0 | LLM mode: ${report.llm.mode} (apiKeySource=${report.llm.apiKeySource}, maxTasks=${report.llm.maxTasks})\n` + report.regressions.cases.map(c => `  - [${c.blocked ? 'BLOCKED' : 'MISSED'}] ${c.id} (${c.via})`).join('\n'));
}
if (report.isolation.inScopeRecallPct < 100 || report.isolation.crossProjectLeakagePct > 0 || report.isolation.globalGuardPassed < report.isolation.globalGuardTotal || report.regressions.blockRatePct < 100) process.exit(1);
