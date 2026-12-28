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
