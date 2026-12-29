import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { checkCoreGates, checkCorePurity, checkNoHardcodedPersonalRuleIds, checkVisualClutterInvariants } from './verify-rules.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const VERIFY = path.join(ROOT, '.hive/verify-rules.mjs');

test('core rules.json passes schema and core-vs-personal tier purity checks', () => {
  const doc = JSON.parse(fs.readFileSync(path.join(ROOT, 'rules.json'), 'utf8'));
  const schema = JSON.parse(fs.readFileSync(path.join(ROOT, 'rules.schema.json'), 'utf8'));
  const allowedKinds = new Set(schema.properties.rules.items.properties.check.properties.kind.enum);
  for (const r of doc.rules) {
    assert.ok(allowedKinds.has(r.check.kind), `rule ${r.id} has unknown check.kind=${r.check.kind}`);
  }
  assert.deepEqual(checkCorePurity(doc), []);
  assert.deepEqual(checkCoreGates(), []);
  assert.deepEqual(checkVisualClutterInvariants(), []);
});

test('checkCorePurity rejects personal workflow/aesthetic leaks, raw personal rule IDs, and conflated disclosure bans', () => {
  const badDoc = {
    version: 1,
    rules: [
      { id: 'hive.no-git-worktrees', severity: 'block', summary: 'Ban git worktree', when: { events: ['pre_tool'] }, check: { kind: 'cmd_guard', deny_regex: 'git worktree' } },
      { id: 'hive.mockup-pixel-hygiene', severity: 'block', summary: 'Verify mockups (R599)', when: { events: ['ci'] }, check: { kind: 'command', cmd: 'node product-design/verify/mockup-verify.mjs' } },
      { id: 'hive.no-primitive-disclosure-triangles', severity: 'block', summary: 'No triangles', when: { events: ['ci'] }, check: { kind: 'diff_ban', added_literals: ['▸', 'Show details'] } },
      { id: 'hive.bad-kind', severity: 'block', summary: 'No raw R609 IDs', when: { events: ['ci'] }, check: { kind: 'unknown_kind' } },
    ],
  };
  const errs = checkCorePurity(badDoc);
  assert.ok(errs.some(e => e.includes('hive.no-git-worktrees')), `expected personal rule rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('hive.mockup-pixel-hygiene')), `expected mockup personal rule rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('Show/Technical details')), `expected conflated disclosure rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('raw personal rule ID')), `expected raw R### rejection: ${errs}`);
  assert.ok(errs.some(e => e.includes('invalid check.kind')), `expected schema kind rejection: ${errs}`);
});

test('checkNoHardcodedPersonalRuleIds blocks personal instance rule IDs in open-source diffs while allowing synthetic fixtures & decisions.jsonl', () => {
  const p730 = 'R' + '730', p1042 = 'R' + '1042', p357 = 'R' + '357';
  const bad = checkNoHardcodedPersonalRuleIds({
    added: [
      { file: 'cloud/server/api/tests_extra.rs', line: 952, text: `assert!(ok, "${p730}: omit lead replies");` },
      { file: 'automation/desktop/mac/TaskOutcomes.swift', line: 12, text: `// honor ${p1042}` },
      { file: 'product-design/web/chat.test.mjs', line: 44, text: `test('${p357} routing', () => {});` },
    ],
  });
  assert.equal(bad.length, 3, `expected all 3 personal IDs caught: ${bad}`);
  assert.ok(bad[0].includes(p730) && bad[1].includes(p1042) && bad[2].includes(p357));

  const ok = checkNoHardcodedPersonalRuleIds({
    added: [
      { file: 'cloud/rules/copy_verifiers.rs', line: 208, text: 'assert!(check("Enforced R123 and [R12] and R99 and DeepSeek R1 and Cloudflare R2").is_some());' },
      { file: '.hive/decisions.jsonl', line: 10, text: `{"note":"${p730} audit entry"}` },
      { file: 'cloud/server/api/tests_extra.rs', line: 952, text: 'assert!(ok, "Prompt Timeline must omit Lead prose replies");' },
    ],
  });
  assert.deepEqual(ok, [], `synthetic parser tokens and decisions.jsonl must pass: ${ok}`);
});

test('verify-rules CLI core invariant flags all exit 0 cleanly', () => {
  for (const flag of ['--check-core-purity', '--check-core-gates', '--check-subagent-parity', '--check-tangible-outcomes', '--check-say-it-once', '--check-visual-clutter', '--check-eval-suite']) {
    const out = execFileSync(process.execPath, [VERIFY, flag], { cwd: ROOT, encoding: 'utf8' });
    assert.match(out, /^PASS:/, `${flag} output: ${out}`);
  }
});
