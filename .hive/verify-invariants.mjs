// Repository structural, parity, core-purity, and product invariant verifiers (split from verify-rules.mjs).
import fs from 'node:fs';
import path from 'node:path';
import { execSync } from 'node:child_process';

function execGit(args, opts = {}) {
  try {
    return execSync(`git ${args}`, { cwd: opts.cwd || process.cwd(), encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, stdio: ['ignore', 'pipe', 'ignore'] }).trim();
  } catch {
    return '';
  }
}

const ROOT = execGit('rev-parse --show-toplevel') || process.cwd();
const RULES_PATH = path.join(ROOT, 'rules.json');

function loadRules() {
  if (!fs.existsSync(RULES_PATH)) throw new Error(`Missing ${RULES_PATH}`);
  const doc = JSON.parse(fs.readFileSync(RULES_PATH, 'utf8'));
  if (!Array.isArray(doc.rules)) throw new Error('rules.json must contain a "rules" array');
  return doc;
}

const readRel = rel => { const p = path.join(ROOT, rel); return fs.existsSync(p) ? fs.readFileSync(p, 'utf8') : ''; };
const TEST_RS_RE = /(?:^|\/)(?:tests?(?:_[^/]*)?|[^/]+_tests?)\.rs$/;

function walkRsFiles(dir) {
  if (!fs.existsSync(dir) || !fs.statSync(dir).isDirectory()) return [];
  return fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name)).flatMap(d => {
    const p = path.join(dir, d.name);
    return d.isDirectory() ? walkRsFiles(p) : d.name.endsWith('.rs') ? [p] : [];
  });
}

// @synthesis: decouple single-file invariant reads to directory-glob readRustModule for monolith splits
export function readRustModule(root, modPath, { prodOnly = false } = {}) {
  const files = new Set();
  for (const raw of Array.isArray(modPath) ? modPath : [modPath]) {
    const norm = String(raw || '').replace(/\\/g, '/').replace(/\/+$/, '');
    if (!norm) continue;
    if (norm.endsWith('/mod.rs')) { walkRsFiles(path.join(root, norm.slice(0, -7))).forEach(f => files.add(f)); continue; }
    const base = norm.endsWith('.rs') ? norm.slice(0, -3) : norm;
    const single = path.join(root, `${base}.rs`);
    if (fs.existsSync(single) && fs.statSync(single).isFile()) files.add(single);
    walkRsFiles(path.join(root, base)).forEach(f => files.add(f));
  }
  return [...files].sort().filter(abs => !prodOnly || !TEST_RS_RE.test(path.relative(root, abs).replace(/\\/g, '/')))
    .map(abs => { const t = fs.readFileSync(abs, 'utf8'); return prodOnly ? t.split('#[cfg(test)]')[0] : t; }).join('\n');
}

const makeModuleReader = readOrRoot => typeof readOrRoot === 'function'
  ? (m, { prodOnly = false } = {}) => { const raw = String(readOrRoot(m.endsWith('.rs') ? m : `${m}.rs`) || ''); return prodOnly ? raw.split('#[cfg(test)]')[0] : raw; }
  : (m, opts = {}) => readRustModule(typeof readOrRoot === 'string' ? readOrRoot : ROOT, m, opts);

export function checkSubagentParityInvariants(root = ROOT) {
  const errs = [];
  const serverDir = fs.existsSync(path.join(root, 'system', 'server'))
    ? path.join(root, 'system', 'server')
    : path.join(root, 'cloud', 'server');
  for (const abs of walkRsFiles(serverDir)) {
    const rel = path.relative(root, abs);
    const src = fs.readFileSync(abs, 'utf8');
    if (/\blead_agent_is_live\b/.test(src)) {
      errs.push(`[hive.subagent-parity] ${rel}: forbidden \`lead_agent_is_live\` checklist slot inflation`);
    }
    if (/\b1\s*\+\s*(?:hive\.|self\.)?active_subagents|\b(?:hive\.|self\.)?active_subagents\w*\([^)]*\)\s*\+\s*1\b/.test(src)) {
      errs.push(`[hive.subagent-parity] ${rel}: forbidden \`1 + active_subagents\` capacity inflation`);
    }
  }
  const schedSrc = readRustModule(root, 'system/server/hive/scheduler');
  const stateSrc = readRustModule(root, 'system/server/api/state');
  for (const [rel, src] of [['system/server/hive/scheduler', schedSrc], ['system/server/api/state', stateSrc]]) {
    const staleRe = /(?:has_active_task_subagent|STALE_MS|task_subagents|codex_subagents_in)[\s\S]{0,420}?\b(1_800_000|1800000|180_000|180000)\b/g;
    for (const m of src.matchAll(staleRe)) {
      errs.push(`[hive.subagent-parity] ${rel}: subagent staleness window ${m[1]}ms exceeds 120_000ms`);
    }
  }
  const toolsSrc = readRustModule(root, 'system/server/hive/tools');
  if (!/target_tasks\.len\(\)\s*>\s*1/.test(toolsSrc) || !/live_subagent_for_target_task/.test(toolsSrc)) {
    errs.push('[hive.subagent-parity] system/server/hive/tools: missing 1:1 spawn_subagent target_tasks/duplicate guard');
  }
  const lifeSrc = readRustModule(root, 'system/server/hive/scheduler_lifecycle');
  if (!/demote_assigned_target_tasks/.test(lifeSrc) || !/reconcile_subagent_task_parity/.test(lifeSrc)) {
    errs.push('[hive.subagent-parity] system/server/hive/scheduler_lifecycle: missing demote_assigned_target_tasks/reconcile_subagent_task_parity enforcement');
  }
  if (!/reconcile_subagent_task_parity/.test(schedSrc)) {
    errs.push('[hive.subagent-parity] system/server/hive/scheduler: missing reconcile_subagent_task_parity call');
  }
  if (/if\s+!hive\.has_active_task_subagent/.test(stateSrc)) {
    errs.push('[hive.subagent-parity] system/server/api/state: forbidden has_active_task_subagent parity bypass');
  }
  const timelineSrc = readRustModule(root, 'system/server/api/timeline');
  if (/sub_by_target\.insert/.test(timelineSrc) && /for\s+tid\s+in\s+arr/.test(timelineSrc)) {
    errs.push('[hive.subagent-parity] system/server/api/timeline: subagent must bind to at most 1 primary target task');
  }
  const vitalsSrc = readRustModule(root, 'system/server/vitals');
  if (!/subagent_parity_drift/.test(vitalsSrc) || !/reconcile_statuses/.test(vitalsSrc)) {
    errs.push('[hive.subagent-parity] system/server/vitals: missing live subagent_parity_drift probe/auto-repair');
  }
  const invSrc = readRustModule(root, 'system/server/tests/invariants');
  const parityTestSrc = readRustModule(root, 'system/server/tests/subagent_parity');
  if (!/fn\s+\w*subagent_parity/.test(invSrc) || !parityTestSrc) {
    errs.push('[hive.subagent-parity] missing subagent_parity invariant/regression tests');
  }
  return errs;
}

export function checkTangibleOutcomeInvariants(root = ROOT) {
  const errs = [];
  const ov = readRustModule(root, 'contracts/rules/outcome_verifiers');
  if (!/pub fn check_visible_outcome_surface/.test(ov) || !/pub fn check_tangible_outcome_structure/.test(ov)) {
    errs.push('[hive.tangible-outcomes] contracts/rules/outcome_verifiers: missing check_visible_outcome_surface or check_tangible_outcome_structure');
  }
  const og = readRustModule(root, 'system/server/hive/outcome_gate');
  if (!/fn check_tangible_deliverable_gate/.test(og) || !/verify_outcome_deliverable_semantically/.test(og)) {
    errs.push('[hive.tangible-outcomes] system/server/hive/outcome_gate: missing check_tangible_deliverable_gate or semantic verifier');
  }
  const th = readRustModule(root, 'system/server/hive/tool_helpers');
  if (!/check_visible_outcome_surface/.test(th) || !/check_tangible_deliverable_gate/.test(th)) {
    errs.push('[hive.tangible-outcomes] system/server/hive/tool_helpers: close_checklist_task_done must enforce visible surface and tangible deliverable gates');
  }
  const gates = readRustModule(root, 'system/server/hive/gates');
  if (!/check_visible_outcome_surface/.test(gates) || !/check_tangible_deliverable_gate/.test(gates)) {
    errs.push('[hive.tangible-outcomes] system/server/hive/gates: check_completion_gates must enforce visible surface and tangible deliverable gates');
  }
  const rtests = readRustModule(root, 'contracts/rules/tests');
  const gtests = readRustModule(root, ['system/server/hive/tests_gates', 'system/server/hive/gates']);
  if (!/tangible_viewable_outcomes/.test(rtests) || !/tangible_deliverable_gate/.test(gtests)) {
    errs.push('[hive.tangible-outcomes] missing regression tests in contracts/rules/tests or system/server/hive/tests_gates');
  }
  return errs;
}

export function checkSayItOnceInvariants(root = ROOT) {
  const errs = [];
  const sched = readRustModule(root, 'system/server/hive/scheduler');
  if (!/fn pause_orphaned_worker[\s\S]{0,2000}notify_parent_subagent_paused/.test(sched)) errs.push('[hive.say-it-once] scheduler: pause_orphaned_worker must notify_parent_subagent_paused');
  if (!/escalate_stranded_idle_subagent/.test(sched)) errs.push('[hive.say-it-once] scheduler: stranded idle subagent nudge cap must call escalate_stranded_idle_subagent');
  const life = readRustModule(root, 'system/server/hive/scheduler_lifecycle');
  if (!/fn halt_task_locked[\s\S]{0,2000}preserve_subagent_outcome_before_drop/.test(life)) errs.push('[hive.say-it-once] scheduler_lifecycle: halt_task_locked must preserve finished/substantive subagent outcomes before dropping');
  const ver = readRustModule(root, 'contracts/rules/verifiers');
  if (!/pub fn is_hollow_meta_stub/.test(ver) || !/pub fn check_research_outcome_actionability/.test(ver)) errs.push('[hive.say-it-once] verifiers: missing meta-stub or research dead-end verifier');
  const gates = readRustModule(root, 'system/server/hive/gates');
  if (!/check_outcome_hygiene_for_task_db[\s\S]{0,160}has_registered_followup/.test(gates)) errs.push('[hive.say-it-once] gates: completion gate missing DB-aware research follow-up check');
  const compProd = readRustModule(root, 'contracts/rules/compiler', { prodOnly: true });
  if (/exps\s*>=\s*15\.0\s*&&\s*acks\s*<=\s*0\.0/.test(compProd)) errs.push('[hive.say-it-once] compiler: exposure-starvation pruning of standing rules must be removed');
  const rOps = readRustModule(root, 'system/server/db/rules_ops');
  if (!/canonicalize_scratch_folder/.test(rOps)) errs.push('[hive.say-it-once] rules_ops: missing ephemeral scratch scope canonicalization/rejection');
  return errs;
}

export function checkEvalSuiteInvariants() {
  const raw = readRel('.hive/evals/harness_eval_suite.json');
  if (!raw) return ['[hive.eval-suite] missing .hive/evals/harness_eval_suite.json'];
  const errs = /[A-Za-z0-9._%+-]+@(?:gmail|icloud|me|outlook|hotmail)\.(?:com|me)\b|\/Users\/(?!you\b|me\b|example\b|owner\b)[A-Za-z0-9._-]+/i.test(raw) ? ['[hive.eval-suite] personal detail detected'] : [];
  let cases; try { cases = JSON.parse(raw).cases; } catch (e) { return [`[hive.eval-suite] invalid JSON: ${e.message}`]; }
  if (!Array.isArray(cases) || cases.length < 15) errs.push(`[hive.eval-suite] expected >= 15 cases`);
  for (const [i, c] of (cases || []).entries()) if (!c?.case_id || !['hive', 'demo-app'].includes(c.project) || !c.expected_harness_behavior || !c.deterministic_check || !(Number(c.token_budget_ceiling) > 0)) errs.push(`[hive.eval-suite] invalid case at ${i}`);
  return errs;
}

export function checkVisualClutterInvariants() {
  return [
    [['apps/ui/src/components/shell/Sidebar.svelte', 'apps/ui/src/styles/app.css'], /\.v5-proj-dot\b/, 'forbidden .v5-proj-dot sidebar dot'],
    [['apps/ui/src/components/right-panel/RightPanel.svelte'], /Reply to subagent|v5-sub-actions/, 'forbidden legacy Reply to subagent composer'],
    [['apps/ui/src/components/views/PromptTimeline.svelte'], />Open agent\b|Button\("Open agent/, 'forbidden Open agent button'],
    [['apps/ui/src/styles/app.css', 'apps/ui/src/components/views/PromptTimeline.svelte'], /\.(?:step-box|step-detail|step-out|tl-think-body|v5-tl-step(?:-out)?|v5-tl-think-body|v5-thought-body)\b[^{]*\{[^}]*border(?:-left)?\s*:\s*(?!0(?:\b|;|px\b)|none\b)/i, 'forbidden border-left/border on expanded step or thought output CSS rule'],
    [['apps/ui/src/components/views/PromptTimeline.svelte'], /v5-tl-replies|v5-tl-reply\b/, 'forbidden Lead prose reply rendering in Prompt Timeline'],
  ].flatMap(([rels, rx, msg]) => rels.filter(r => rx.test(readRel(r))).map(r => `[hive.visual-clutter] ${r}: ${msg}`));
}

const CORE_RULE_ALLOWED_KINDS = new Set(['path_guard', 'cmd_guard', 'tool_guard', 'diff_ban', 'file_budget', 'command', 'ui_dom', 'ast_structure', 'rubric']);
const PERSONAL_RULE_IDS = new Set([
  'hive.no-git-worktrees',
  'hive.no-paid-api-keys',
  'hive.no-middle-dot-ui',
  'hive.no-yellow-accents',
  'hive.no-sparkle-slop-icons',
  'hive.mockup-pixel-hygiene',
  'hive.no-native-dropdowns-or-sheets',
  'hive.no-agenticaiuw-web-domain',
]);

const PERSONAL_RULE_ID_EXT_RE = /\.(?:rs|swift|js|mjs|cjs|ts|css|html|sh|py|cs|md)$/i;
const SYNTHETIC_RULE_IDS = new Set(['R123', 'R999']);
const PERSONAL_RULE_ID_RE = /\bR[1-9]\d{2,3}\b/g;
const HIVE_RULE_TAG_RE = /@hive-rule:R\d+\b/gi;
const IMMUNE_EXEMPT_TAG_RE = /@rule-exempt:immune-\d+\b/gi;
const PERSONAL_TASK_ID_RE = /(?<![A-Za-z0-9_])#[1-9]\d{3}\b/g;
const CSS_COLOR_PROP_RE = /(?:color|background(?:-color)?|fill|stroke|border(?:-[a-z]+)?-color|border(?:-[a-z]+)?)\s*:\s*#[0-9a-f]{4}\b/i;

export function findRawPersonalIds(text) {
  const s = String(text || '');
  const hits = new Set();
  for (const m of s.matchAll(PERSONAL_RULE_ID_RE)) {
    if (!SYNTHETIC_RULE_IDS.has(m[0])) hits.add(m[0]);
  }
  for (const m of s.matchAll(HIVE_RULE_TAG_RE)) hits.add(m[0]);
  for (const m of s.matchAll(IMMUNE_EXEMPT_TAG_RE)) hits.add(m[0]);
  for (const m of s.matchAll(PERSONAL_TASK_ID_RE)) {
    if (m[0] === '#1234') continue;
    const ctx = s.slice(Math.max(0, m.index - 24), m.index + m[0].length);
    if (CSS_COLOR_PROP_RE.test(ctx)) continue;
    hits.add(m[0]);
  }
  return [...hits];
}

export function checkNoHardcodedPersonalRuleIds(diffData) {
  const errs = [];
  for (const row of diffData?.added || []) {
    const file = String(row?.file || '').replace(/\\/g, '/');
    if (!file || file === '.hive/decisions.jsonl' || !PERSONAL_RULE_ID_EXT_RE.test(file)) continue;
    const text = String(row?.text || '');
    if (text.includes('@rule-exempt:hive.no-personal-rule-ids')) continue;
    const hits = findRawPersonalIds(text);
    if (hits.length) {
      errs.push(`[hive.no-personal-rule-ids] ${file}:${row.line || 0} — hardcoded personal ID (${hits.join(', ')}) must not appear in open-source code/tests; describe the invariant generically or use synthetic tokens (R1..R99, R123, #1234) in parser fixtures.`);
    }
  }
  return errs;
}

const DESLOP_TASTE_FLAGS_RE = /\bdeslop-verify\.mjs\b[\s\S]*?(?:--style-pack|--profile|--max-bg-luminance|--ban-yellow|--ban-middle-dot|--ban-native-select|--ban-uppercase-eyebrows|--ban-gradients|--ban-glows|--ban-emoji-sparkles|--ban-curved-charts)\b/i;

export function checkCorePurity(doc = loadRules()) {
  const errs = [];
  if (!doc || !Array.isArray(doc.rules) || !doc.rules.length) return ['[hive.core-tier-purity] rules.json must contain a non-empty rules array'];
  const seen = new Set();
  for (const r of doc.rules) {
    const id = String(r?.id || '').trim();
    if (!id) { errs.push('[hive.core-tier-purity] rule missing id'); continue; }
    if (seen.has(id)) errs.push(`[hive.core-tier-purity] duplicate rule id: ${id}`);
    seen.add(id);
    if (PERSONAL_RULE_IDS.has(id)) errs.push(`[hive.core-tier-purity] personal owner rule "${id}" must live in personal scripts/rules, not core rules.json`);
    const kind = String(r?.check?.kind || '').trim();
    if (!CORE_RULE_ALLOWED_KINDS.has(kind)) errs.push(`[hive.core-tier-purity] ${id}: invalid check.kind "${kind}"`);
    if (r?.check?.ban_yellow_hex) errs.push(`[hive.core-tier-purity] ${id}: deprecated personal ban_yellow_hex primitive does not belong in core rules.json; use standard added_regexes if scoped to Hive UI`);
    const summary = String(r?.summary || '');
    const combined = `${id} ${summary} ${r?.check?.cmd || ''} ${r?.check?.script || ''}`;
    const rawIds = findRawPersonalIds(combined);
    if (rawIds.length) errs.push(`[hive.core-tier-purity] ${id}: leaks raw personal ID (${rawIds.join(', ')})`);
    if (/\b(?:worktree|paid\s+anthropic|paid\s+openai|mockup-verify)\b|\bagenticaiuw\.(?:org|com|edu|io)\b/i.test(combined) || DESLOP_TASTE_FLAGS_RE.test(combined)) {
      errs.push(`[hive.core-tier-purity] ${id}: personal workflow/taste verifier reference does not belong in core rules.json`);
    }
    if (id === 'hive.no-primitive-disclosure-triangles') {
      const lits = (r?.check?.added_literals || []).map(x => String(x).toLowerCase());
      if (lits.includes('show details') || lits.includes('technical details')) {
        errs.push(`[hive.core-tier-purity] ${id}: must cover primitive triangle markers only (not conflated Show/Technical details strings)`);
      }
    }
  }
  return errs;
}

export function checkCoreGates(readOrRoot = ROOT) {
  const errs = [];
  const readMod = makeModuleReader(readOrRoot);
  const prodOnly = rel => readMod(rel, { prodOnly: true });
  const helpers = readMod('system/server/hive/tool_helpers.rs');
  const tools = readMod('system/server/hive/tools.rs');
  const harness = readMod('harness/cli/harness/mod.rs');
  for (const fn of ['check_buried_decision_prose', 'check_unexplained_internal_ids', 'check_task_outcome_alignment']) {
    if (!helpers.includes(fn)) errs.push(`[hive.core-gates] system/server/hive/tool_helpers.rs: missing universal core gate ${fn}`);
  }
  errs.push(...checkUpgradePurity(readOrRoot));
  if (/\bis_worktree_cmd\s*\(/.test(tools)) {
    errs.push('[hive.core-gates] system/server/hive/tools.rs: personal is_worktree_cmd must not be hardcoded unconditionally; evaluate compiled user rules instead');
  }
  if (/\bis_worktree_cmd\s*\(/.test(harness)) {
    errs.push('[hive.core-gates] harness/cli/harness/mod.rs: personal is_worktree_cmd must not be hardcoded unconditionally; rely on compiled user cmd_guard rules');
  }
  const viewGuardProd = prodOnly('system/server/db/view_guard.rs');
  const verifiersProd = prodOnly('contracts/rules/verifiers.rs');
  const htmlSurfaceBody = verifiersProd.match(/pub fn check_html_surface\b[\s\S]{0,4500}/)?.[0] || '';
  const unconditionalHtmlTaste = /\bcheck_html_surface\s*\(\s*[^,)]+\s*\)/.test(viewGuardProd)
    && /obsidian dark-mode only|prefers-color-scheme:\s*light|ban_yellow|hex_is_banned_yellow|hive\.no-native-dropdowns|hive\.no-middle-dot-ui/i.test(htmlSurfaceBody);
  if (unconditionalHtmlTaste || /obsidian dark-mode only|prefers-color-scheme:\s*light|#5B9BF8/i.test(viewGuardProd)) {
    errs.push('[hive.core-gates] system/server/db/view_guard.rs: must not unconditionally enforce personal dark-mode/yellow/select/middle-dot taste on all users');
  }
  const postEditProd = prodOnly('harness/cli/harness/post_edit.rs');
  if (/#eab354|#facc15|middle_dot_in_literal|avoid middle-dot|safeJSONData|JSONSerialization\.data\(withJSONObject:/i.test(postEditProd)) {
    errs.push('[hive.core-gates] harness/cli/harness/post_edit.rs: personal taste or repo-specific checks (yellow hex, middle-dot, safeJSONData) must not be hardcoded in universal post-edit hooks');
  }
  const guardsProd = prodOnly('contracts/rules/guards.rs');
  if (/anthropic_api_key=|openai_api_key=|paid LLM API key|direct paid LLM HTTP API call/i.test(guardsProd)) {
    errs.push('[hive.core-gates] contracts/rules/guards.rs: paid LLM API key ban must not be hardcoded in core guards; enforce via user cmd_guard rules instead');
  }
  const vitalsProd = prodOnly('system/server/vitals.rs');
  if (/tz_offset_mins[\s\S]{0,80}-360\b|unwrap_or\(\s*-360\s*\)/.test(vitalsProd)) {
    errs.push('[hive.core-gates] system/server/vitals.rs: hardcoded UTC-6 (-360) timezone default must be replaced with dynamic owner timezone or UTC (0)');
  }
  return errs;
}

// @synthesis: support flat-prefix Swift and split browser/server module groups in product and upgrade invariants
export function checkProductInvariants(readFn = readRel) {
  const isRootMode = readFn === readRel || typeof readFn === 'string';
  const rootDir = typeof readFn === 'string' ? readFn : ROOT;
  const readOne = typeof readFn === 'function'
    ? rel => String(readFn(rel) || '')
    : rel => { const p = path.join(rootDir, rel); return fs.existsSync(p) ? fs.readFileSync(p, 'utf8') : ''; };
  const readGroup = (rel, dir, matchRe) => {
    if (!isRootMode) return readOne(rel);
    const absDir = path.join(rootDir, dir);
    if (!fs.existsSync(absDir) || !fs.statSync(absDir).isDirectory()) return readOne(rel);
    return fs.readdirSync(absDir)
      .filter(f => matchRe.test(f))
      .sort()
      .map(f => fs.readFileSync(path.join(absDir, f), 'utf8'))
      .join('\n');
  };
  const macPrefix = stem => readGroup(
    `apps/mac/${stem}.swift`,
    'apps/mac',
    new RegExp(`^${stem}.*\\.swift$`)
  );
  const browserWorker = readGroup(
    'harness/browser/worker.js',
    'harness/browser',
    /^(?:worker|upload_guard|agent_tabs|safari_isolation|agent_reaper|dom_actions|clipper)\.js$/
  );

  const errs = [];
  const must = (rel, re, msg, src = readOne(rel)) => {
    const ok = Array.isArray(re) ? re.every(r => r.test(src)) : re.test(src);
    if (!ok) errs.push(`[hive.product-invariants] ${rel}: ${msg}`);
  };
  const mustNot = (rel, re, msg, src = readOne(rel)) => {
    if (re.test(src)) errs.push(`[hive.product-invariants] ${rel}: ${msg}`);
  };
  // 1. Offline durable outbox (Mac + Web)
  must('apps/mac/DurableOutbox.swift', /class DurableOutboxStore[\s\S]*mac-outbox\.json[\s\S]*options:\s*\.atomic/, 'missing atomic DurableOutboxStore persistence');
  const hiveStoreSrc = `${readOne('apps/ui/src/lib/stores/hive-helpers.ts')}\n${readOne('apps/ui/src/lib/stores/hive.svelte.ts')}`;
  must('apps/ui/src/lib/stores/hive.svelte.ts', /OUTBOX_KEY\s*=\s*'hive\.outbox\.v1'[\s\S]*async function flushOutbox\b/, 'missing Web durable outbox in hive.svelte.ts', hiveStoreSrc);
  must('apps/ui/src/App.svelte', /flushOutbox\(\)/, 'missing reconnect outbox flush in App.svelte');
  // 2. Voice WAV preservation across crash/shutdown/chunking
  must('apps/mac/VoiceEngine.swift', [/recoverPendingRecordingIfAny/, /recoveryMarkerURL/, /activeMarkerURL/], 'missing VoiceEngine WAV recovery/preservation markers', macPrefix('VoiceEngine'));
  must('apps/mac/VoiceChunker.swift', [/func planWavChunks\b/, /func extractSingleChunk\b/], 'missing VoiceChunker lossless WAV chunking', macPrefix('VoiceChunker'));
  // 3. No "You" sender bubble labels in chat bubbles & no fabricated owner-prompt subject headers
  mustNot('apps/ui/src/components/views/PromptTimeline.svelte', />You</, 'forbidden "You" sender label in PromptTimeline');
  mustNot('apps/ui/src/components/views/PromptTimeline.svelte', /\b(?:v5-tl-subject|OwnerSubjectHeader|promptSubjectHeader|fabricatedSubject)\b/, 'forbidden fabricated subject header above owner prompt');
  // 4. Single sticky project nav tabs (shared Svelte 5 UI) + Mac thin-WKWebView cutover
  must('apps/ui/src/styles/app.css', /\.topbar\s*\{[^}]*position\s*:\s*sticky[^}]*top\s*:\s*0/, 'missing sticky .topbar project header');
  must('apps/ui/src/components/shell/TopBar.svelte', /role="tablist"[\s\S]*?\{#each (?:TABS|visibleTabs) as t/, 'project view must pin filter tabs directly in sticky header');
  const hiveIde = macPrefix('HiveIDE');
  must('apps/mac/HiveIDE.swift', /HiveWebShellView\s*\(/, 'Mac main window must host shared Svelte 5 UI via HiveWebShellView()', hiveIde);
  must('apps/mac/package.sh', /Contents\/Resources\/web/, 'package.sh must bundle shared Svelte 5 web assets into Contents/Resources/web');
  // 5. Dedicated Safari isolation + localhost/file-picker upload guard
  must('harness/browser/worker.js', [/shouldUseDedicatedAgentWindow/, /createDedicatedSafariTab/, /hiveAgentWindowId/], 'missing dedicated Safari isolation', browserWorker);
  must('harness/browser/worker.js', [/isLocalhostUrl/, /showOpenFilePicker/, /Refused to click a file input/], 'missing browser_js/browser_click upload guard', browserWorker);
  mustNot('harness/browser/worker.js', /chrome\.windows\??\.update\b|tabs\.update\([^)]*active:\s*true/, 'forbidden focus/tab activation in browser worker', browserWorker);
  // 6. Safe atomic updater (Mac app + package.sh + RuntimeSync)
  must('apps/mac/HiveIDE.swift', /replaceItemAt\([\s\S]*\.usingNewMetadataOnly/, 'missing atomic replaceItemAt self-installer', hiveIde);
  must('apps/mac/package.sh', /replaceItemAt[\s\S]*usingNewMetadataOnly/, 'missing atomic replaceItemAt in package.sh');
  mustNot('apps/mac/package.sh', /open -g -n /, 'forbidden duplicate-instance launch (open -g -n) in package.sh');
  const rsInstall = (macPrefix('RuntimeSync').match(/func installMacApp\([\s\S]*?(?=\n    (?:func |private func |static func |@MainActor)|func restartToApplyMacUpdate\(\)|$)/)?.[0]) || '';
  if (/\b(?:quitCompletely|NSApp\.terminate)\b/.test(rsInstall)) errs.push('[hive.product-invariants] apps/mac/RuntimeSync.swift: installMacApp() must stage safely without terminating the active app');
  return errs;
}

export function checkUpgradePurity(readOrRoot = ROOT) {
  const errs = [];
  const readMod = makeModuleReader(readOrRoot);
  const prod = rel => readMod(rel, { prodOnly: true });
  for (const rel of ['system/server/db/ops.rs', 'system/server/hive/ops.rs']) {
    if (/"agenticaiuw\/hive"|\"--repo\"\s*,\s*\"[a-z0-9_.-]+\/[a-z0-9_.-]+\"/i.test(prod(rel))) {
      errs.push(`[hive.upgrade-purity] ${rel}: hardcoded upstream feedback repository slug must be removed`);
    }
  }
  for (const rel of ['system/server/hive/tool_helpers.rs', 'system/server/hive/gates.rs']) {
    if (/\b(?:no_n_layer_prose|check_n_layer_framing|check_no_n_layer_prose)\b/.test(prod(rel))) {
      errs.push(`[hive.upgrade-purity] ${rel}: personal no_n_layer_prose/check_n_layer_framing gate must be removed from core server`);
    }
  }
  if (/pub fn check_no_n_layer_prose\b/.test(prod('contracts/rules/copy_verifiers.rs'))) {
    errs.push('[hive.upgrade-purity] contracts/rules/copy_verifiers.rs: personal check_no_n_layer_prose must be removed from core rules');
  }
  if (/\b(?:no_n_layer_prose|no_yellow_accent|no_middle_dot|ban_yellow_hex|is_worktree_cmd)\b/.test(prod('contracts/rules/compiler.rs'))) {
    errs.push('[hive.upgrade-purity] contracts/rules/compiler.rs: bespoke personal verifier kinds must be removed from core rule compiler');
  }
  if (/pub fn (?:is_worktree_cmd|hex_is_banned_yellow|check_n_layer_framing)\b/.test(prod('contracts/rules/verifiers.rs'))) {
    errs.push('[hive.upgrade-purity] contracts/rules/verifiers.rs: personal worktree/yellow/n-layer primitives must be removed from core verifiers');
  }
  return errs;
}

