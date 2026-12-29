import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { checkCoreGates, checkCorePurity, checkNoHardcodedPersonalRuleIds, checkVisualClutterInvariants } from './verify-rules.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const VERIFY = path.join(ROOT, '.hive/verify-rules.mjs');

test('core rules.json passes schema and core-vs-personal purity checks', () => {
  const doc = JSON.parse(fs.readFileSync(path.join(ROOT, 'rules.json'), 'utf8'));
  const schema = JSON.parse(fs.readFileSync(path.join(ROOT, 'rules.schema.json'), 'utf8'));
  const allowedKinds = new Set(schema.properties.rules.items.properties.check.properties.kind.enum);
  for (const r of doc.rules) {
    assert.ok(allowedKinds.has(r.check.kind), `rule ${r.id} has unknown check.kind=${r.check.kind}`);
    assert.equal(r.check.ban_yellow_hex, undefined, `rule ${r.id} must not use deprecated ban_yellow_hex`);
  }
  assert.deepEqual(checkCorePurity(doc), []);
  assert.deepEqual(checkCoreGates(), []);
  assert.deepEqual(checkVisualClutterInvariants(), []);
});

test('checkCorePurity allows universal deslop-verify checks and rejects maintainer taste defaults & raw personal IDs', () => {
  const rawRuleA = 'R' + '512';
  const rawRuleB = 'R' + '640';
  const rawTask = '#' + '4821';
  const goodDoc = {
    version: 1,
    rules: [
      { id: 'hive.anti-slop-ui', severity: 'block', summary: 'Run universal anti-slop structural UI checks (light & dark safe)', when: { events: ['ci'] }, check: { kind: 'command', cmd: 'node product-design/verify/deslop-verify.mjs --diff' } },
    ],
  };
  assert.deepEqual(checkCorePurity(goodDoc), [], 'universal deslop-verify structural check must be allowed in core rules.json');

  const badDoc = {
    version: 1,
    rules: [
      { id: 'hive.no-git-worktrees', severity: 'block', summary: 'Ban git worktree', when: { events: ['pre_tool'] }, check: { kind: 'cmd_guard', deny_regex: 'git worktree' } },
      { id: 'hive.mockup-pixel-hygiene', severity: 'block', summary: `Verify mockups (${rawRuleA})`, when: { events: ['ci'] }, check: { kind: 'command', cmd: 'node product-design/verify/mockup-verify.mjs' } },
      { id: 'hive.taste-deslop', severity: 'block', summary: 'Force personal style pack in core', when: { events: ['ci'] }, check: { kind: 'command', cmd: 'node product-design/verify/deslop-verify.mjs --diff --style-pack obsidian-minimal' } },
      { id: 'hive.no-primitive-disclosure-triangles', severity: 'block', summary: 'No triangles', when: { events: ['ci'] }, check: { kind: 'diff_ban', added_literals: ['▸', 'Show details'] } },
      { id: 'hive.bad-kind', severity: 'block', summary: `No raw ${rawRuleB} or ${rawTask} IDs`, when: { events: ['ci'] }, check: { kind: 'unknown_kind' } },
      { id: 'hive.deprecated-yellow', severity: 'block', summary: 'Old yellow primitive', when: { events: ['ci'] }, check: { kind: 'diff_ban', ban_yellow_hex: true } },
    ],
  };
  const errs = checkCorePurity(badDoc);
  assert.ok(errs.some(e => e.includes('hive.no-git-worktrees')), `expected personal rule rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('hive.mockup-pixel-hygiene')), `expected mockup personal rule rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('hive.taste-deslop')), `expected style-pack taste rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('Show/Technical details')), `expected conflated disclosure rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('leaks raw personal ID')), `expected raw ID rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('invalid check.kind')), `expected schema kind rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('ban_yellow_hex')), `expected deprecated ban_yellow_hex rejection: ${errs}`);
});

test('checkNoHardcodedPersonalRuleIds catches personal 3/4-digit rule/task IDs and tags (excl. synthetic R123/#1234)', () => {
  const p730 = 'R' + '730', p1042 = 'R' + '1042', p113 = 'R' + '113';
  const hiveTag = '@' + 'hive-rule:R4';
  const immTag = '@' + 'rule-exempt:immune-67';
  const rawTask = '#' + '4821';
  const bad = checkNoHardcodedPersonalRuleIds({
    added: [
      { file: 'cloud/server/api/tests_extra.rs', line: 952, text: `assert!(ok, "${p730}: omit lead replies");` },
      { file: 'automation/desktop/mac/TaskOutcomes.swift', line: 12, text: `// honor ${p1042}` },
      { file: 'scripts/harness-evals.py', line: 44, text: `# ${p113} scope filter` },
      { file: 'cloud/rules/guards.rs', line: 623, text: `// ${hiveTag}` },
      { file: 'cloud/server/hive/scheduler_dispatch.rs', line: 1067, text: `// ${immTag}` },
      { file: 'automation/desktop/windows/HiveIDE.cs', line: 14, text: `// fix ${rawTask}` },
    ],
  });
  assert.equal(bad.length, 6, `expected all 6 personal ID forms caught: ${bad}`);

  const ok = checkNoHardcodedPersonalRuleIds({
    added: [
      { file: 'cloud/rules/copy_verifiers.rs', line: 208, text: 'assert!(check("Enforced R123 and [R12] and R99 and #1234 and DeepSeek R1 and Cloudflare R2").is_some());' },
      { file: 'product-design/web/app.css', line: 20, text: 'color: #2020;' },
      { file: '.hive/decisions.jsonl', line: 10, text: `{"note":"${p730} audit entry"}` },
      { file: 'cloud/server/api/tests_extra.rs', line: 952, text: 'assert!(ok, "Prompt Timeline must omit Lead prose replies");' },
    ],
  });
  assert.deepEqual(ok, [], `synthetic parser tokens, CSS colors, and decisions.jsonl must pass: ${ok}`);
});

test('checkCoreGates catches personal taste/workflow leaks in view_guard, post_edit, guards, and vitals while passing clean core', () => {
  const cleanFiles = {
    'cloud/server/hive/tool_helpers.rs': 'check_buried_decision_prose(); check_unexplained_internal_ids(); check_task_outcome_alignment(); has_active_verifier_kind("no_n_layer_prose");',
    'cloud/server/hive/tools.rs': 'fn run_shell() {}',
    'automation/desktop/harness/mod.rs': 'fn hook() {}',
    'cloud/server/db/view_guard.rs': 'pub fn validate_outcome_html(html: &str, rules: &[Rule]) { check_html_surface(html, rules); }',
    'cloud/rules/verifiers.rs': 'pub fn check_html_surface(html: &str) -> Vec<String> { vec![] }',
    'automation/desktop/harness/post_edit.rs': 'fn check_edited_files() { raw_users_leak(line); }',
    'cloud/rules/guards.rs': 'pub fn is_one_way_shell(cmd: &str) -> Option<&str> { None }',
    'cloud/server/vitals.rs': 'let tz = v["tz_offset_mins"].as_i64().unwrap_or(0);',
  };
  assert.deepEqual(checkCoreGates(rel => cleanFiles[rel] || ''), []);

  const dirtyFiles = {
    ...cleanFiles,
    'cloud/server/db/view_guard.rs': 'pub fn validate_outcome_html(html: &str) { check_html_surface(html); }',
    'cloud/rules/verifiers.rs': 'pub fn check_html_surface(html: &str) -> Vec<String> { /* Hive is obsidian dark-mode only */ hex_is_banned_yellow("#facc15"); vec![] }',
    'automation/desktop/harness/post_edit.rs': 'fn check_edited_files() { if low.contains("#eab354") {} middle_dot_in_literal(line); }',
    'cloud/rules/guards.rs': 'pub fn is_one_way_shell(cmd: &str) -> Option<&str> { if cmd.contains("anthropic_api_key=") { return Some("paid LLM API key"); } None }',
    'cloud/server/vitals.rs': 'let tz = v["tz_offset_mins"].as_i64().unwrap_or(-360);',
  };
  const errs = checkCoreGates(rel => dirtyFiles[rel] || '');
  assert.ok(errs.some(e => e.includes('view_guard.rs')), `expected view_guard violation: ${errs}`);
  assert.ok(errs.some(e => e.includes('post_edit.rs')), `expected post_edit violation: ${errs}`);
  assert.ok(errs.some(e => e.includes('guards.rs')), `expected guards violation: ${errs}`);
  assert.ok(errs.some(e => e.includes('vitals.rs')), `expected vitals violation: ${errs}`);
});

test('verify-rules CLI core invariant flags all exit 0 cleanly', () => {
  for (const flag of ['--check-core-purity', '--check-core-gates', '--check-subagent-parity', '--check-tangible-outcomes', '--check-say-it-once', '--check-visual-clutter', '--check-eval-suite']) {
    const out = execFileSync(process.execPath, [VERIFY, flag], { cwd: ROOT, encoding: 'utf8' });
    assert.match(out, /^PASS:/, `${flag} output: ${out}`);
  }
});
