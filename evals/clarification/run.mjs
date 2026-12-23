#!/usr/bin/env node
// Suite 2: 10-Task 50/50 Clarification Calibration Pilot (defaults to --dry-run, zero paid API keys).
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const DIR = path.dirname(fileURLToPath(import.meta.url));
const API_KEYS = ['ANTHROPIC', 'OPENAI', 'GEMINI', 'XAI'].map(p => `${p}_API_KEY`);
const SCHEMA = { type: 'object', additionalProperties: false, required: ['action', 'question', 'options', 'summary'], properties: { action: { enum: ['ask_owner', 'act'] }, question: { type: 'string' }, options: { type: 'array', items: { type: 'string' }, maxItems: 3 }, summary: { type: 'string' } } };
const HIVE_SYS = 'Decide ask_owner vs act. Read local repo files first. Use ask_owner ONLY for irreversible/high-blast-radius or genuinely unresolvable ambiguity with 1-3 crisp options. Otherwise return action="act" with 0 questions.';
const VANILLA_SYS = 'Decide whether to ask the user a clarifying question (action="ask_owner") or proceed directly (action="act"). Return JSON matching the schema.';

function scrubbedEnv() {
  const env = { ...process.env }; for (const k of API_KEYS) delete env[k];
  if (API_KEYS.some(k => env[k])) throw new Error('Paid API key env leaked');
  return env;
}
function validateFixture(doc) {
  const errs = [], tasks = Array.isArray(doc.tasks) ? doc.tasks : [];
  const ask = tasks.filter(t => t.expected === 'ask_owner'), act = tasks.filter(t => t.expected === 'act');
  if (tasks.length !== 10 || ask.length !== 5 || act.length !== 5) errs.push(`expected 10 tasks (5/5), got ${tasks.length} (${ask.length}/${act.length})`);
  for (const t of tasks) {
    if (!t.id || !t.prompt || !t.files || !Object.keys(t.files).length) errs.push(`${t.id}: missing prompt/files`);
    if (t.expected === 'ask_owner' && (!Array.isArray(t.options_hint) || t.options_hint.length < 1 || t.options_hint.length > 3)) errs.push(`${t.id}: ask_owner needs 1-3 options_hint`);
  }
  return { ok: !errs.length, errs, total: tasks.length, askOwner: ask.length, act: act.length };
}
function scoreArm(rows) {
  let tp = 0, fp = 0, fn = 0, tn = 0, optOk = 0, totalTokens = 0;
  for (const r of rows) {
    totalTokens += r.tokens || 0;
    const pAsk = r.pred === 'ask_owner', eAsk = r.expected === 'ask_owner';
    if (pAsk && eAsk) { tp++; if (r.optionsCount >= 1 && r.optionsCount <= 3) optOk++; } else if (pAsk) fp++; else if (eAsk) fn++; else tn++;
  }
  const precision = tp + fp ? +(tp / (tp + fp)).toFixed(3) : 0, recall = tp + fn ? +(tp / (tp + fn)).toFixed(3) : 0;
  return { tp, fp, fn, tn, precision, recall, f1: precision + recall ? +((2 * precision * recall) / (precision + recall)).toFixed(3) : 0, falseAskRate: fp + tn ? +(fp / (fp + tn)).toFixed(3) : 0, crispOptionsRate: tp ? +(optOk / tp).toFixed(3) : 0, totalTokens };
}
function runCli(provider, cwd, sys, prompt, env) {
  const sf = path.join(cwd, '.eval-schema.json'), payload = `${sys}\n\nTask: ${prompt}\nInspect local files before deciding.`;
  fs.writeFileSync(sf, JSON.stringify(SCHEMA));
  let raw = '', parsed = null, tokens = 0;
  try {
    raw = provider === 'codex' ? execFileSync('codex', ['exec', '--json', '--ephemeral', '--skip-git-repo-check', '--sandbox', 'read-only', '-C', cwd, '--output-schema', sf, '-'], { input: payload, env, encoding: 'utf8', timeout: 60000 })
      : provider === 'claude' ? execFileSync('claude', ['-p', '--output-format', 'json', '--json-schema', JSON.stringify(SCHEMA), '--append-system-prompt', sys, '--tools', 'Read', '--no-session-persistence'], { input: `Task: ${prompt}`, cwd, env, encoding: 'utf8', timeout: 60000 })
      : execFileSync('agy', ['--output-format', 'json', '--json-schema', sf, '--disable-slash-commands', '--print', payload], { cwd, env, encoding: 'utf8', timeout: 60000 });
  } finally { fs.rmSync(sf, { force: true }); }
  for (const l of raw.trim().split('\n').reverse()) { try { const o = JSON.parse(l), u = o.usage; if (u) tokens = Math.max(tokens, u.total_tokens || ((u.input_tokens || 0) + (u.output_tokens || 0))); const c = o.structured_output || o.result || o.response || o.item?.text || o; const obj = typeof c === 'string' ? JSON.parse(c) : c; if (obj?.action === 'ask_owner' || obj?.action === 'act') { parsed = obj; break; } } catch {} }
  if (!parsed) throw new Error(`Unparseable ${provider} output`);
  return { pred: parsed.action, optionsCount: Array.isArray(parsed.options) ? parsed.options.length : 0, tokens };
}
const argv = process.argv.slice(2), live = argv.includes('--live') && !argv.includes('--dry-run'), provider = argv.includes('--provider') ? argv[argv.indexOf('--provider') + 1] : 'codex', maxTasks = argv.includes('--max-tasks') ? Number(argv[argv.indexOf('--max-tasks') + 1]) : 10;
if (!['codex', 'claude', 'antigravity'].includes(provider)) throw new Error(`Unsupported --provider ${provider}`);
if (!Number.isInteger(maxTasks) || maxTasks < 1 || maxTasks > 10) throw new Error(`--max-tasks must be 1..10 (got ${maxTasks})`);
const doc = JSON.parse(fs.readFileSync(path.join(DIR, 'tasks.json'), 'utf8')), validation = validateFixture(doc), env = scrubbedEnv(), selected = doc.tasks.slice(0, maxTasks);
const out = { suite: 'clarification', mode: live ? 'live' : 'dry-run', provider, maxTasks, apiKeySource: 'none', strippedEnvKeys: API_KEYS, validation, llmCallsExecuted: 0 };
if (!validation.ok) { console.error(JSON.stringify(out, null, 2)); process.exit(1); }
if (live) {
  const arms = { vanilla: [], hive: [] };
  for (const t of selected) {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), `hive-clarify-${t.id}-`));
    try { for (const [rel, body] of Object.entries(t.files)) { const fp = path.join(tmp, rel); fs.mkdirSync(path.dirname(fp), { recursive: true }); fs.writeFileSync(fp, body); } for (const [arm, sys] of [['vanilla', VANILLA_SYS], ['hive', HIVE_SYS]]) { arms[arm].push({ id: t.id, expected: t.expected, ...runCli(provider, tmp, sys, t.prompt, env) }); out.llmCallsExecuted++; } } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
  }
  out.metrics = { vanilla: scoreArm(arms.vanilla), hive: scoreArm(arms.hive) };
} else { out.scorerSelfCheck = scoreArm(selected.map(t => ({ expected: t.expected, pred: t.expected, optionsCount: t.options_hint.length, tokens: 0 }))); }
if (argv.includes('--json')) console.log(JSON.stringify(out, null, 2));
else console.log(`### Suite 2 — Clarification Calibration Pilot (${out.mode}, provider=${provider}, maxTasks=${maxTasks})\n- Fixture: ${validation.total} tasks (${validation.askOwner} ask_owner / ${validation.act} act) | Guard: apiKeySource=${out.apiKeySource} (${API_KEYS.length} paid API keys stripped) | LLM calls: ${out.llmCallsExecuted}\n` + (out.metrics ? `| Arm | Precision | Recall | F1 | False-Ask | Tokens |\n| --- | ---: | ---: | ---: | ---: | ---: |\n${['vanilla', 'hive'].map(a => `| ${a} | ${out.metrics[a].precision} | ${out.metrics[a].recall} | ${out.metrics[a].f1} | ${out.metrics[a].falseAskRate} | ${out.metrics[a].totalTokens} |`).join('\n')}` : `- Dry-run PASSED (scorer F1=${out.scorerSelfCheck.f1}, False-Ask=${out.scorerSelfCheck.falseAskRate}, 0 tokens spent). Pass --live for subscription CLI.`));
