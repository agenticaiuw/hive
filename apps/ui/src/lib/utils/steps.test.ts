import { describe, expect, it } from 'vitest';
import { normalizeActivitySteps } from './steps.js';

describe('normalizeActivitySteps cold-start MCP reads and empty placeholders', () => {
  it('labels MCP schema and instruction reads cleanly without empty {} or raw .gemini paths', () => {
    const raw = [
      {
        id: 1,
        at: 1000,
        who: 'tool-item',
        text: JSON.stringify({
          id: 'r1',
          tool: 'read_file',
          status: 'completed',
          arguments: { path: '/Users/you/.gemini/antigravity-cli/mcp/hive_hive/get_rules.json' },
          output: '{"name":"get_rules"}',
        }),
      },
      {
        id: 2,
        at: 1100,
        who: 'tool-item',
        text: JSON.stringify({
          id: 'r2',
          tool: 'read_file',
          status: 'completed',
          path: 'C:\\Users\\you\\.gemini\\antigravity-cli\\mcp\\agenticaiuw-hub\\list_tasks.json',
        }),
      },
      {
        id: 3,
        at: 1200,
        who: 'tool-item',
        text: JSON.stringify({
          id: 'r3',
          tool: 'read_file',
          label: 'Read {} /Users/you/.gemini/antigravity-cli/mcp/hive_hive/end_tasks.json',
          status: 'completed',
        }),
      },
      {
        id: 4,
        at: 1300,
        who: 'tool-item',
        text: JSON.stringify({
          id: 'r4',
          tool: 'read_file',
          status: 'completed',
          arguments: { path: '/Users/you/.gemini/antigravity-cli/mcp/agenticaiuw-hub/instructions.md' },
          output: '# Instructions',
        }),
      },
      {
        id: 5,
        at: 1400,
        who: 'tool-item',
        text: JSON.stringify({
          id: 'r5',
          tool: 'read_file',
          status: 'completed',
          arguments: { path: '/Users/you/.gemini/antigravity-cli/skills/custom/instructions.md' },
        }),
      },
    ];

    const steps = normalizeActivitySteps(undefined, raw, { isWorking: false });
    expect(steps.map((s) => ({ verb: s.verb, label: s.label, target: s.target, path: s.path }))).toEqual([
      { verb: 'Read', label: 'MCP schema: hive_hive/get_rules', target: 'MCP schema: hive_hive/get_rules', path: '' },
      { verb: 'Read', label: 'MCP schema: agenticaiuw-hub/list_tasks', target: 'MCP schema: agenticaiuw-hub/list_tasks', path: '' },
      { verb: 'Read', label: 'MCP schema: hive_hive/end_tasks', target: 'MCP schema: hive_hive/end_tasks', path: '' },
      { verb: 'Read', label: 'MCP instructions: agenticaiuw-hub', target: 'MCP instructions: agenticaiuw-hub', path: '' },
      { verb: 'Read', label: 'instructions.md', target: 'instructions.md', path: '' },
    ]);
  });

  it('keeps regular read_file and repo instructions.md paths clickable', () => {
    const raw = [
      { id: 1, at: 1000, who: 'tool-item', text: JSON.stringify({ id: 'r1', tool: 'read_file', status: 'completed', arguments: { Path: 'apps/ui/src/App.svelte' } }) },
      { id: 2, at: 1100, who: 'tool-item', text: JSON.stringify({ id: 'r2', tool: 'read_file', status: 'completed', arguments: { path: 'docs/instructions.md' } }) },
    ];
    const steps = normalizeActivitySteps(undefined, raw, { isWorking: false });
    expect(steps[0]).toMatchObject({ verb: 'Read', path: 'apps/ui/src/App.svelte', target: 'apps/ui/src/App.svelte' });
    expect(steps[1]).toMatchObject({ verb: 'Read', path: 'docs/instructions.md', target: 'docs/instructions.md' });
  });

  it('never renders empty {} or raw JSON blobs across tool kinds when args are missing or truncated', () => {
    const raw = [
      { id: 1, at: 1000, who: 'tool-item', text: JSON.stringify({ id: 'e1', tool: 'read_file', label: 'Read {}', arguments: '{}', status: 'completed' }) },
      { id: 2, at: 1100, who: 'tool-item', text: JSON.stringify({ id: 'e2', tool: 'read_file', arguments: {}, status: 'completed', output: '{"name":"add_tasks","parameters":{"type":"object"}}' }) },
      { id: 3, at: 1200, who: 'tool-item', text: JSON.stringify({ id: 'e3', tool: 'edit_file', label: '{}', arguments: {}, status: 'completed' }) },
      { id: 4, at: 1300, who: 'tool-item', text: JSON.stringify({ id: 'e4', tool: 'run_command', label: 'Ran {}', arguments: {}, status: 'completed' }) },
      { id: 5, at: 1400, who: 'tool-item', text: JSON.stringify({ id: 'e5', tool: 'grep_search', label: '{ }', arguments: {}, status: 'completed' }) },
      { id: 6, at: 1500, who: 'tool-item', text: JSON.stringify({ id: 'e6', tool: 'spawn_subagent', label: '{}', arguments: {}, status: 'completed' }) },
      { id: 7, at: 1600, who: 'tool-item', text: '{}' },
      { id: 8, at: 1700, who: 'tool-item', text: JSON.stringify({ id: 'c1', tool: 'run_command', status: 'completed', arguments: { CommandLine: "jq '{}' package.json" } }) },
    ];
    const steps = normalizeActivitySteps(undefined, raw, { isWorking: false });
    expect(steps.map((s) => ({ verb: s.verb, target: s.target }))).toEqual([
      { verb: 'Read', target: 'file' },
      { verb: 'Read', target: 'MCP schema: add_tasks' },
      { verb: 'Edited', target: 'file' },
      { verb: 'Ran', target: 'command' },
      { verb: 'Searched', target: 'query' },
      { verb: 'Delegated', target: 'subagent' },
      { verb: 'Ran', target: 'step' },
      { verb: 'Ran', target: "jq '{}' package.json" },
    ]);
    for (const st of steps.slice(0, 7)) {
      expect(st.target).not.toMatch(/\{\s*\}/);
      expect(st.label).not.toMatch(/\{\s*\}/);
    }
  });

  it('does not coalesce unrelated running steps that share a generic fallback label', () => {
    const raw = [
      { id: 1, at: 1000, who: 'tool-item', text: JSON.stringify({ tool: 'read_file', arguments: {}, status: 'running' }) },
      { id: 2, at: 1100, who: 'tool-item', text: JSON.stringify({ tool: 'read_file', arguments: {}, status: 'completed' }) },
    ];
    const steps = normalizeActivitySteps(undefined, raw, { isWorking: true });
    expect(steps).toHaveLength(2);
  });
});
