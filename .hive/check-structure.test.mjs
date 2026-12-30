import test from 'node:test';
import assert from 'node:assert/strict';
import { checkStructureAddedLines } from './check-structure.mjs';

test('check-structure catches newly added hardcoded English phrase lists and numbered taxonomies', () => {
  const bad = [
    { line: 10, text: 'const BAD_PHRASES: &[&str] = &[' },
    { line: 11, text: '  "please help", "what is", "why does", "how can", "tell me", "explain this", "status of", "check on"' },
    { line: 12, text: '];' },
    { line: 14, text: 'enum Arch { layer_1, layer_2 }' },
  ];
  const errs = checkStructureAddedLines('cloud/rules/mod.rs', bad);
  assert.equal(errs.length, 2, `got ${JSON.stringify(errs)}`);

  const ok = [
    { line: 20, text: 'pub const DEFAULT_POLICY_GLOBS: &[&str] = &["**/prompts/**", "rules.json", ".hive/**", "**/gates.rs", "**/tools.rs", "**/rules_ops.rs", "**/tool_schema.rs", "**/scheduler*.rs"];' },
  ];
  assert.deepEqual(checkStructureAddedLines('cloud/rules/rationale.rs', ok), []);
});

test('check-structure allows verbatim moved const tables while still rejecting new or modified ones', () => {
  const movedBlock = [
    { line: 10, text: '    const MOVED_WORDS: &[&str] = &[' },
    { line: 11, text: '        "please help", "what is", "why does", "how can",' },
    { line: 12, text: '        "tell me", "explain this", "status of", "check on",' },
    { line: 13, text: '    ];' },
  ];
  const movedSingle = [
    { line: 20, text: '    const MOVED_INLINE: &[&str] = &["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta"];' },
  ];
  const removedLinesSet = new Set([
    ...movedBlock.map(r => r.text.trim()),
    ...movedSingle.map(r => r.text.trim()),
  ]);

  assert.deepEqual(checkStructureAddedLines('cloud/rules/verifiers/hygiene.rs', [...movedBlock, ...movedSingle], removedLinesSet), []);

  const modifiedBlock = [
    ...movedBlock.slice(0, 2),
    { line: 12, text: '        "tell me", "explain this", "status of", "check on", "brand new",' },
    movedBlock[3],
  ];
  const modErrs = checkStructureAddedLines('cloud/rules/verifiers/hygiene.rs', modifiedBlock, removedLinesSet);
  assert.equal(modErrs.length, 1, `expected modified const table to fail: ${JSON.stringify(modErrs)}`);
  assert.match(modErrs[0], /MOVED_WORDS/);

  const brandNew = [
    { line: 30, text: 'const NEW_LIST: &[&str] = &["one", "two", "three", "four", "five", "six", "seven", "eight"];' },
  ];
  const newErrs = checkStructureAddedLines('cloud/rules/guards/shell.rs', brandNew, removedLinesSet);
  assert.equal(newErrs.length, 1, `expected new const table to fail: ${JSON.stringify(newErrs)}`);
  assert.match(newErrs[0], /NEW_LIST/);
});
