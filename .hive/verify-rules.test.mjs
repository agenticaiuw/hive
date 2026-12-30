import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { checkCoreGates, checkCorePurity, checkNoHardcodedPersonalRuleIds, checkProductInvariants, checkSayItOnceInvariants, checkSubagentParityInvariants, checkTangibleOutcomeInvariants, checkUpgradePurity, checkVisualClutterInvariants, readRustModule } from './verify-rules.mjs';
import { checkFrontendBoundary, checkServerLayerDag, checkWorkspaceCrates } from './check-boundaries.mjs';
import { checkStructureAddedLines } from './check-structure.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const VERIFY = path.join(ROOT, '.hive/verify-rules.mjs');
const BOUNDARIES = path.join(ROOT, '.hive/check-boundaries.mjs');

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
  assert.deepEqual(checkProductInvariants(), []);
  const secretRule = doc.rules.find(r => r.id === 'hive.no-secrets-or-ssn-in-diff');
  const fbRule = doc.rules.find(r => r.id === 'hive.no-hardcoded-feedback-repo');
  assert.ok(secretRule && fbRule, 'rules.json must include hive.no-secrets-or-ssn-in-diff and hive.no-hardcoded-feedback-repo');
  const budgetRule = doc.rules.find(r => r.id === 'hive.file-size-and-suppression-budget');
  assert.equal(budgetRule?.check?.max_file_loc, 500, 'production max_file_loc must stay ratcheted at 500');
  assert.equal(budgetRule?.check?.warn_file_loc, 400, 'production warn_file_loc must stay ratcheted at 400');
  assert.equal(budgetRule?.check?.max_test_file_loc, 1500, 'test max_test_file_loc must stay at 1500');
  assert.ok(doc.rules.some(r => r.id === 'hive.architecture-boundaries'), 'rules.json must include hive.architecture-boundaries');
  const secRes = secretRule.check.added_regexes.map(r => new RegExp(r, 'i'));
  for (const leak of ['sk-ant-' + 'api03-' + 'A1b2C3d4E5f6G7h8I9j0', 'sk-' + 'proj-' + 'A1b2C3d4E5f6G7h8I9j0', 'gh' + 'p_' + 'a1B2c3D4e5F6g7H8i9J0k1L2', 'AK' + 'IA' + '1234567890ABCDEF', '123-' + '45-' + '6789']) {
    assert.ok(secRes.some(re => re.test(leak)), `secret/SSN regex must match synthetic leak`);
  }
  for (const benign of ['000-45-6789', '666-45-6789', '901-45-6789', '123-00-6789', '123-45-0000', '55b30c09-6dcb-4235-a633-64e528e0c3f2', 'sk-ant-api03-short']) {
    assert.ok(!secRes.some(re => re.test(benign)), `secret/SSN regex must not match benign string ${benign}`);
  }
});

test('checkCorePurity allows universal deslop-verify checks and rejects maintainer taste defaults & raw personal IDs', () => {
  const rawRuleA = 'R' + '512';
  const rawRuleB = 'R' + '640';
  const rawTask = '#' + '4821';
  const goodDoc = {
    version: 1,
    rules: [
      { id: 'hive.anti-slop-ui', severity: 'block', summary: 'Run universal anti-slop structural UI checks (light & dark safe)', when: { events: ['ci'] }, check: { kind: 'command', cmd: 'node apps/ui/verify/deslop-verify.mjs --diff' } },
    ],
  };
  assert.deepEqual(checkCorePurity(goodDoc), [], 'universal deslop-verify structural check must be allowed in core rules.json');

  const badDoc = {
    version: 1,
    rules: [
      { id: 'hive.no-git-worktrees', severity: 'block', summary: 'Ban git worktree', when: { events: ['pre_tool'] }, check: { kind: 'cmd_guard', deny_regex: 'git worktree' } },
      { id: 'hive.mockup-pixel-hygiene', severity: 'block', summary: `Verify mockups (${rawRuleA})`, when: { events: ['ci'] }, check: { kind: 'command', cmd: 'node apps/ui/verify/mockup-verify.mjs' } },
      { id: 'hive.taste-deslop', severity: 'block', summary: 'Force personal style pack in core', when: { events: ['ci'] }, check: { kind: 'command', cmd: 'node apps/ui/verify/deslop-verify.mjs --diff --style-pack obsidian-minimal' } },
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
      { file: 'system/server/api/tests_extra.rs', line: 952, text: `assert!(ok, "${p730}: omit lead replies");` },
      { file: 'apps/mac/TaskOutcomes.swift', line: 12, text: `// honor ${p1042}` },
      { file: 'scripts/harness-evals.py', line: 44, text: `# ${p113} scope filter` },
      { file: 'contracts/rules/guards.rs', line: 623, text: `// ${hiveTag}` },
      { file: 'system/server/hive/scheduler_dispatch.rs', line: 1067, text: `// ${immTag}` },
      { file: 'apps/windows/HiveIDE.cs', line: 14, text: `// fix ${rawTask}` },
    ],
  });
  assert.equal(bad.length, 6, `expected all 6 personal ID forms caught: ${bad}`);

  const ok = checkNoHardcodedPersonalRuleIds({
    added: [
      { file: 'contracts/rules/copy_verifiers.rs', line: 208, text: 'assert!(check("Enforced R123 and [R12] and R99 and #1234 and DeepSeek R1 and Cloudflare R2").is_some());' },
      { file: 'apps/ui/web/app.css', line: 20, text: 'color: #2020;' },
      { file: '.hive/decisions.jsonl', line: 10, text: `{"note":"${p730} audit entry"}` },
      { file: 'system/server/api/tests_extra.rs', line: 952, text: 'assert!(ok, "Prompt Timeline must omit Lead prose replies");' },
    ],
  });
  assert.deepEqual(ok, [], `synthetic parser tokens, CSS colors, and decisions.jsonl must pass: ${ok}`);
});

test('checkCoreGates catches personal taste/workflow leaks in view_guard, post_edit, guards, and vitals while passing clean core', () => {
  const cleanFiles = {
    'system/server/hive/tool_helpers.rs': 'check_buried_decision_prose(); check_unexplained_internal_ids(); check_task_outcome_alignment();',
    'system/server/hive/tools.rs': 'fn run_shell() {}',
    'harness/cli/harness/mod.rs': 'fn hook() {}',
    'system/server/db/view_guard.rs': 'pub fn validate_outcome_html(html: &str, rules: &[Rule]) { check_html_surface(html, rules); }',
    'contracts/rules/verifiers.rs': 'pub fn check_html_surface(html: &str) -> Vec<String> { vec![] }',
    'harness/cli/harness/post_edit.rs': 'fn check_edited_files() { raw_users_leak(line); }',
    'contracts/rules/guards.rs': 'pub fn is_one_way_shell(cmd: &str) -> Option<&str> { None }',
    'system/server/vitals.rs': 'let tz = v["tz_offset_mins"].as_i64().unwrap_or(0);',
  };
  assert.deepEqual(checkCoreGates(rel => cleanFiles[rel] || ''), []);

  const dirtyFiles = {
    ...cleanFiles,
    'system/server/db/view_guard.rs': 'pub fn validate_outcome_html(html: &str) { check_html_surface(html); }',
    'contracts/rules/verifiers.rs': 'pub fn check_html_surface(html: &str) -> Vec<String> { /* Hive is obsidian dark-mode only */ hex_is_banned_yellow("#facc15"); vec![] }',
    'harness/cli/harness/post_edit.rs': 'fn check_edited_files() { if low.contains("#eab354") {} middle_dot_in_literal(line); }',
    'contracts/rules/guards.rs': 'pub fn is_one_way_shell(cmd: &str) -> Option<&str> { if cmd.contains("anthropic_api_key=") { return Some("paid LLM API key"); } None }',
    'system/server/vitals.rs': 'let tz = v["tz_offset_mins"].as_i64().unwrap_or(-360);',
  };
  const errs = checkCoreGates(rel => dirtyFiles[rel] || '');
  assert.ok(errs.some(e => e.includes('view_guard.rs')), `expected view_guard violation: ${errs}`);
  assert.ok(errs.some(e => e.includes('post_edit.rs')), `expected post_edit violation: ${errs}`);
  assert.ok(errs.some(e => e.includes('guards.rs')), `expected guards violation: ${errs}`);
  assert.ok(errs.some(e => e.includes('vitals.rs')), `expected vitals violation: ${errs}`);
});

test('checkUpgradePurity and checkProductInvariants catch regressions on mock fixtures while passing clean fixtures', () => {
  const cleanUpgrade = {
    'system/server/db/ops.rs': 'pub fn report_feedback() { let repo = std::env::var("HIVE_UPSTREAM_FEEDBACK_REPO"); }',
    'system/server/hive/tool_helpers.rs': 'check_buried_decision_prose(); check_unexplained_internal_ids(); check_task_outcome_alignment();',
    'system/server/hive/gates.rs': 'pub fn check_completion_gates() {}',
    'contracts/rules/copy_verifiers.rs': 'pub fn check_raw_utc_timestamps() {}',
    'contracts/rules/compiler.rs': 'pub const KINDS: &[&str] = &["cmd_guard", "diff_ban", "schema_eval"];',
    'contracts/rules/verifiers.rs': 'pub fn check_html_surface() {}',
  };
  assert.deepEqual(checkUpgradePurity(rel => cleanUpgrade[rel] || ''), []);
  const dirtyUpgrade = {
    'system/server/db/ops.rs': 'args(["issue", "create", "--repo", "agenticaiuw/hive"])',
    'system/server/hive/tool_helpers.rs': 'if self.has_active_verifier_kind("no_n_layer_prose") { check_n_layer_framing(&out); }',
    'system/server/hive/gates.rs': 'check_no_n_layer_prose(text)',
    'contracts/rules/copy_verifiers.rs': 'pub fn check_no_n_layer_prose(text: &str) -> Option<String> { None }',
    'contracts/rules/compiler.rs': 'const KINDS: &[&str] = &["no_n_layer_prose", "no_yellow_accent", "no_middle_dot"];',
    'contracts/rules/verifiers.rs': 'pub fn is_worktree_cmd() {} pub fn hex_is_banned_yellow() {} pub fn check_n_layer_framing() {}',
  };
  const upErrs = checkUpgradePurity(rel => dirtyUpgrade[rel] || '');
  for (const needle of ['ops.rs', 'tool_helpers.rs', 'gates.rs', 'copy_verifiers.rs', 'compiler.rs', 'verifiers.rs']) {
    assert.ok(upErrs.some(e => e.includes(needle)), `expected checkUpgradePurity hit for ${needle}: ${upErrs}`);
  }
  const brokenProd = checkProductInvariants(rel => ({
    'apps/ui/src/components/views/PromptTimeline.svelte': '<span>You</span>',
    'apps/mac/HiveIDE.swift': 'struct ContentView: View { var body: some View { EmptyView() } }',
    'apps/mac/RuntimeSync.swift': 'func installMacApp() { NSApp.terminate(nil) } func restartToApplyMacUpdate() {}',
    'harness/browser/worker.js': 'chrome.windows.update(1, { focused: true })',
  }[rel] || ''));
  assert.ok(brokenProd.some(e => e.includes('DurableOutbox.swift')) && brokenProd.some(e => e.includes('PromptTimeline.svelte')) && brokenProd.some(e => e.includes('HiveIDE.swift')) && brokenProd.some(e => e.includes('RuntimeSync.swift')) && brokenProd.some(e => e.includes('worker.js')));
});

test('verify-rules CLI core invariant flags all exit 0 cleanly', () => {
  for (const flag of ['--check-core-purity', '--check-core-gates', '--check-product-invariants', '--check-subagent-parity', '--check-tangible-outcomes', '--check-say-it-once', '--check-visual-clutter', '--check-eval-suite']) {
    const out = execFileSync(process.execPath, [VERIFY, flag], { cwd: ROOT, encoding: 'utf8' });
    assert.match(out, /^PASS:/, `${flag} output: ${out}`);
  }
});

function writeFixtures(tmp, files) {
  for (const [rel, content] of Object.entries(files)) {
    const abs = path.join(tmp, rel);
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, content, 'utf8');
  }
}

test('readRustModule and directory-glob invariants pass when Rust modules are split into mod.rs + submodules', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'hive-split-invariants-'));
  try {
    writeFixtures(tmp, {
      'system/server/hive/scheduler/mod.rs': 'mod reconcile; mod escalation;',
      'system/server/hive/scheduler/reconcile.rs': 'fn tick() { reconcile_subagent_task_parity(); } fn pause_orphaned_worker() { notify_parent_subagent_paused(); }',
      'system/server/hive/scheduler/escalation.rs': 'fn nudge() { escalate_stranded_idle_subagent(); }',
      'system/server/hive/scheduler_lifecycle/mod.rs': 'mod parity; mod transitions;',
      'system/server/hive/scheduler_lifecycle/parity.rs': 'fn p() { demote_assigned_target_tasks(); reconcile_subagent_task_parity(); }',
      'system/server/hive/scheduler_lifecycle/transitions.rs': 'fn halt_task_locked() { preserve_subagent_outcome_before_drop(); }',
      'system/server/hive/tools/mod.rs': 'mod spawn;',
      'system/server/hive/tools/spawn.rs': 'fn spawn() { if target_tasks.len() > 1 || live_subagent_for_target_task() {} }',
      'system/server/hive/tool_helpers/mod.rs': 'mod close;',
      'system/server/hive/tool_helpers/close.rs': 'fn close() { check_visible_outcome_surface(); check_tangible_deliverable_gate(); check_buried_decision_prose(); check_unexplained_internal_ids(); check_task_outcome_alignment(); }',
      'system/server/hive/gates/mod.rs': 'mod completion; #[cfg(test)] mod tests_gates;',
      'system/server/hive/gates/completion.rs': 'fn done() { check_visible_outcome_surface(); check_tangible_deliverable_gate(); check_outcome_hygiene_for_task_db(has_registered_followup); }',
      'system/server/hive/gates/tests_gates.rs': '#[test] fn tangible_deliverable_gate_works() {}',
      'system/server/hive/outcome_gate/mod.rs': 'fn check_tangible_deliverable_gate() { verify_outcome_deliverable_semantically(); }',
      'system/server/api/state/mod.rs': 'const STALE_MS: i64 = 120_000;',
      'system/server/api/timeline/mod.rs': 'fn build() {}',
      'system/server/vitals/mod.rs': 'fn probe() { let _ = subagent_parity_drift(); reconcile_statuses(); let tz = v["tz_offset_mins"].as_i64().unwrap_or(0); }',
      'system/server/db/rules_ops/mod.rs': 'fn norm() { canonicalize_scratch_folder(); }',
      'system/server/db/ops/mod.rs': 'pub fn report_feedback() {}',
      'system/server/db/view_guard/mod.rs': 'pub fn validate(html: &str, rules: &[Rule]) { check_html_surface(html, rules); }',
      'system/server/tests/invariants/mod.rs': '#[test] fn subagent_parity_holds() {}',
      'system/server/tests/subagent_parity/mod.rs': '#[test] fn parity_regression() {}',
      'contracts/rules/outcome_verifiers/mod.rs': 'pub fn check_visible_outcome_surface() {} pub fn check_tangible_outcome_structure() {}',
      'contracts/rules/verifiers/mod.rs': 'mod hygiene; #[cfg(test)] mod t { fn check_html_surface() {} }',
      'contracts/rules/verifiers/hygiene.rs': 'pub fn is_hollow_meta_stub() {} pub fn check_research_outcome_actionability() {} pub fn check_html_surface() {}',
      'contracts/rules/compiler/mod.rs': 'mod prune; #[cfg(test)] mod t { fn f() { let _ = exps >= 15.0 && acks <= 0.0; } }',
      'contracts/rules/compiler/prune.rs': 'pub fn compile() {}',
      'contracts/rules/guards/mod.rs': 'pub fn is_one_way_shell() {}',
      'contracts/rules/copy_verifiers/mod.rs': 'pub fn check_raw_utc_timestamps() {}',
      'contracts/rules/tests/mod.rs': '#[test] fn tangible_viewable_outcomes_pass() {}',
      'harness/cli/harness/mod.rs': 'mod post_edit;',
      'harness/cli/harness/post_edit.rs': 'pub fn check_edited_files() {}',
    });
    assert.match(readRustModule(tmp, 'contracts/rules/verifiers', { prodOnly: true }), /check_research_outcome_actionability/);
    assert.deepEqual(checkSubagentParityInvariants(tmp), []);
    assert.deepEqual(checkTangibleOutcomeInvariants(tmp), []);
    assert.deepEqual(checkSayItOnceInvariants(tmp), []);
    assert.deepEqual(checkCoreGates(tmp), []);

    writeFixtures(tmp, {
      'system/server/hive/tools/spawn.rs': 'fn spawn() { is_worktree_cmd("git worktree add"); }',
      'contracts/rules/compiler/prune.rs': 'pub fn prune(exps: f64, acks: f64) -> bool { exps >= 15.0 && acks <= 0.0 }',
    });
    assert.ok(checkCoreGates(tmp).some(e => e.includes('is_worktree_cmd')));
    assert.ok(checkSayItOnceInvariants(tmp).some(e => e.includes('exposure-starvation')));
  } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
});

test('check-boundaries passes on current repo and catches synthetic crate, server-layer, and frontend violations', () => {
  const report = JSON.parse(execFileSync(process.execPath, [BOUNDARIES, '--strict', '--json'], { cwd: ROOT, encoding: 'utf8' }));
  assert.equal(report.ok, true, `expected 0 new boundary violations: ${JSON.stringify(report.violations)}`);
  assert.equal(report.summary.trackedCrates, 0);
  assert.equal(report.summary.trackedServerEdges, 0);
  assert.equal(report.summary.removableAllowlist, 0);

  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'hive-boundaries-test-'));
  try {
    writeFixtures(tmp, {
      'system/server/db/new_repo.rs': 'use crate::api::hash;\npub fn k() { let _ = hash("x"); }',
      'system/server/db/clean_repo.rs': 'pub fn ok() {}\n#[cfg(test)]\nmod tests { use crate::api::hash; }',
      'apps/ui/src/bad.ts': "import legacy from '../web/setup.html';\nexport { legacy };",
      'apps/ui/src/escape.ts': "import serverCode from '../../../system/server/foo.ts';\nexport { serverCode };",
      'apps/ui/src/ok.ts': "import tokens from '../tokens.json';\nimport type { TaskDto } from '../../../contracts/ts/generated/index.ts';\nexport { tokens };",
    });
    const serverRes = checkServerLayerDag(tmp);
    assert.ok(serverRes.violations.some(v => v.includes('db/new_repo.rs -> api')));
    assert.ok(!serverRes.violations.some(v => v.includes('clean_repo.rs')));
    const uiRes = checkFrontendBoundary(tmp);
    assert.ok(uiRes.violations.some(v => v.includes('bad.ts') && v.includes('apps/ui/web')));
    assert.ok(uiRes.violations.some(v => v.includes('escape.ts')));
    assert.ok(!uiRes.violations.some(v => v.includes('ok.ts')));
    const crateRes = checkWorkspaceCrates(tmp, {
      metadata: {
        workspace_members: ['p1', 'p2', 'p3'],
        packages: [
          { id: 'p1', name: 'hive-protocol', manifest_path: path.join(tmp, 'contracts/protocol/Cargo.toml'), dependencies: [{ name: 'hive', kind: null }] },
          { id: 'p2', name: 'hive', manifest_path: path.join(tmp, 'harness/cli/Cargo.toml'), dependencies: [{ name: 'hive-server', kind: null }] },
          { id: 'p3', name: 'hive-server', manifest_path: path.join(tmp, 'system/server/Cargo.toml'), dependencies: [{ name: 'hive-protocol', kind: null }] },
        ],
      },
    });
    assert.ok(crateRes.violations.some(v => v.includes('hive-protocol -> hive')));
    assert.ok(crateRes.violations.some(v => v.includes('hive -> hive-server')));
  } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
});

test('checkProductInvariants, checkUpgradePurity, and checkStructureAddedLines work cleanly on split modules', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'hive-split-product-'));
  try {
    writeFixtures(tmp, {
      'apps/mac/DurableOutbox.swift': 'final class DurableOutboxStore { let p = "mac-outbox.json"; func save() { try? Data().write(to: url, options: .atomic) } }',
      'apps/ui/src/lib/stores/hive.svelte.ts': "const OUTBOX_KEY = 'hive.outbox.v1'; export async function flushOutbox() {}",
      'apps/ui/src/App.svelte': '<script>flushOutbox();</script>',
      'apps/ui/src/components/views/PromptTimeline.svelte': '<div class="tl">ok</div>',
      'apps/ui/src/styles/app.css': '.topbar { position: sticky; top: 0; }',
      'apps/ui/src/components/shell/TopBar.svelte': '<div role="tablist">{#each TABS as t}{t}{/each}</div>',
      'apps/mac/package.sh': 'cp -R dist Contents/Resources/web\nreplaceItemAt(dest, withItemAt: src, options: [.usingNewMetadataOnly])',
      'apps/mac/VoiceEngine.swift': 'let recoveryMarkerURL = u1\nlet activeMarkerURL = u2',
      'apps/mac/VoiceEngineRecovery.swift': 'extension VoiceEngine { func recoverPendingRecordingIfAny() {} }',
      'apps/mac/VoiceChunker.swift': 'struct VoiceChunker { static func extractSingleChunk() {} }',
      'apps/mac/VoiceChunkerWorker.swift': 'extension VoiceChunker { static func planWavChunks() {} }',
      'apps/mac/HiveIDE.swift': 'struct MainView { var body: some View { HiveWebShellView() } }',
      'apps/mac/HiveIDEShell.swift': 'func swap() { _ = try fm.replaceItemAt(dest, withItemAt: staged, options: [.usingNewMetadataOnly]) }',
      'apps/mac/RuntimeSync.swift': 'final class RuntimeSync {}',
      'apps/mac/RuntimeSyncUpdater.swift': 'extension RuntimeSync {\n    func installMacApp() { stageUpdate() }\n    private func runMacInstall() {}\n    func restartToApplyMacUpdate() { AppDelegate.quitCompletely() }\n}',
      'harness/browser/worker.js': '// service worker coordinator',
      'harness/browser/agent_tabs.js': 'export let hiveAgentWindowId = null; export const shouldUseDedicatedAgentWindow = () => true;',
      'harness/browser/safari_isolation.js': 'export async function createDedicatedSafariTab(url) { return url; }',
      'harness/browser/upload_guard.js': 'export const isLocalhostUrl = () => false; const re = /showOpenFilePicker/; const err = "Refused to click a file input";',
      'system/server/hive/ops/mod.rs': 'pub fn report_feedback() { let _ = std::env::var("HIVE_UPSTREAM_FEEDBACK_REPO"); }',
    });
    assert.deepEqual(checkProductInvariants(tmp), []);
    assert.deepEqual(checkUpgradePurity(tmp), []);

    // Catch regressions inside split sibling files
    writeFixtures(tmp, {
      'apps/mac/VoiceEngineRecovery.swift': 'extension VoiceEngine {}',
      'apps/mac/RuntimeSyncUpdater.swift': 'extension RuntimeSync {\n    func installMacApp() { NSApp.terminate(nil) }\n    func restartToApplyMacUpdate() {}\n}',
      'harness/browser/safari_isolation.js': 'export async function createDedicatedSafariTab() { chrome.windows.update(1, { focused: true }); }',
      'system/server/hive/ops/feedback.rs': 'pub fn send() { let _ = ["--repo", "agenticaiuw/hive"]; }',
    });
    const prodErrs = checkProductInvariants(tmp);
    assert.ok(prodErrs.some(e => e.includes('VoiceEngine.swift')), `expected VoiceEngine regression: ${prodErrs}`);
    assert.ok(prodErrs.some(e => e.includes('RuntimeSync.swift')), `expected RuntimeSync regression: ${prodErrs}`);
    assert.ok(prodErrs.some(e => e.includes('worker.js')), `expected browser worker regression: ${prodErrs}`);
    assert.ok(checkUpgradePurity(tmp).some(e => e.includes('system/server/hive/ops.rs')), 'expected checkUpgradePurity to inspect system/server/hive/ops');
  } finally { fs.rmSync(tmp, { recursive: true, force: true }); }

  const badLines = [
    { line: 10, text: 'let layer_1 = true;' },
    { line: 11, text: 'const WORDS: &[&str] = &["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta"];' },
  ];
  for (const scopedFile of [
    'contracts/rules/guards/shell.rs',
    'contracts/rules/verifiers/hygiene.rs',
    'system/server/hive/gates/completion.rs',
    'system/server/hive/gates/completion.rs',
    'harness/cli/harness/pretool.rs',
    'harness/cli/harness/stop.rs',
  ]) {
    const errs = checkStructureAddedLines(scopedFile, badLines);
    assert.ok(errs.some(e => e.includes('hive.no-numbered-taxonomies')), `expected taxonomy hit in ${scopedFile}: ${errs}`);
    assert.ok(errs.some(e => e.includes('hive.no-hardcoded-phrase-lists')), `expected phrase-list hit in ${scopedFile}: ${errs}`);
  }
  assert.deepEqual(checkStructureAddedLines('system/server/api/mod.rs', badLines), []);
});
