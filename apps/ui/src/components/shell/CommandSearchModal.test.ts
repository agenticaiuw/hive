import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { searchWorkspace } from '../../lib/api/client.js';
import { createHiveStore } from '../../lib/stores/hive.svelte.js';
import { createRightPanelStore } from '../../lib/stores/rightPanel.svelte.js';

const TRIANGLE_RE = /[\u25B8\u25BE\u25B6\u25BC\u25BA\u25C4]/;

describe('CommandSearchModal + searchWorkspace', () => {
  beforeEach(() => { document.body.innerHTML = ''; localStorage.clear(); vi.restoreAllMocks(); });

  it('calls /api/search with query, project, and limit via searchWorkspace', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockResolvedValue(
      new Response(JSON.stringify({ query: 'timed encryption', results: [{ kind: 'outcome', id: 'task:901', task_id: 901, project: 'alpha-vault', title: 'Archive sealed notes', snippet: '...drand Quicknet timelock encryption...', matched_in: 'outcome', status: 'done', at: 1700000000000 }] }), { status: 200 }),
    );
    const res = await searchWorkspace('timed encryption', 'alpha-vault', 25);
    expect(fetchSpy).toHaveBeenCalledWith('/api/search?q=timed+encryption&limit=25&project=alpha-vault', expect.objectContaining({ credentials: 'same-origin' }));
    expect(res.results).toHaveLength(1);
    expect(res.results[0]?.id).toBe('task:901');
  });

  it('opens on Cmd+K, merges server prompts/outcomes/rules without duplicates, and opens historical done task', async () => {
    vi.useFakeTimers();
    try {
      const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
        const url = String(input);
        if (url.startsWith('/api/search?')) {
          return new Response(JSON.stringify({
            query: 'timed encryption',
            results: [
              { kind: 'prompt', id: 'req:12', task_id: 501, project: 'alpha-vault', title: 'Can we add timed encryption with drand?', snippet: 'Can we add timed encryption with drand?', matched_in: 'prompt', status: '', at: 1700000200000 },
              { kind: 'outcome', id: 'task:501', task_id: 501, project: 'alpha-vault', title: 'Historical sealed vault', snippet: '...drand Quicknet timelock encryption verified...', matched_in: 'outcome', status: 'done', at: 1700000100000 },
              { kind: 'rule', id: 'rule:7', task_id: null, project: 'alpha-vault', title: 'Always verify timelock encryption round numbers', snippet: 'project:alpha-vault', matched_in: 'rule', status: 'active', at: 1700000050000 },
            ],
          }), { status: 200 });
        }
        if (url === '/api/tasks/501/outcome') {
          return new Response(JSON.stringify({ id: 501, title: 'Historical sealed vault', project: 'alpha-vault', status: 'done', outcome: 'Drand Quicknet timelock encryption verified.' }), { status: 200 });
        }
        if (url.startsWith('/api/projects/alpha-vault/timeline')) {
          return new Response(JSON.stringify({ prompts: [] }), { status: 200 });
        }
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      });

      const store = createHiveStore(), rp = createRightPanelStore(localStorage);
      store.setStateForTest({
        projects: [{ slug: 'alpha-vault', name: 'Alpha Vault' }],
        tasks: [{ id: 10, title: 'Recent task', project: 'alpha-vault', status: 'done', updated: 1700000300000, reviewed_at: 1700000300000 }],
        subagents: [],
        approvals: [],
      });
      const host = document.createElement('div'); document.body.appendChild(host);
      const app = mount(App, { target: host, props: { store, rp, disablePolling: true } }); flushSync();

      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', metaKey: true, bubbles: true, cancelable: true }));
      flushSync();
      const dlg = host.querySelector('[data-command-search="1"]')!;
      expect(dlg).not.toBeNull();
      expect(TRIANGLE_RE.test(dlg.textContent ?? '')).toBe(false);

      const input = dlg.querySelector<HTMLInputElement>('input[type="search"]')!;
      input.value = 'timed encryption';
      input.dispatchEvent(new Event('input', { bubbles: true }));
      flushSync();

      await vi.advanceTimersByTimeAsync(180);
      flushSync();

      expect(fetchSpy).toHaveBeenCalledWith(expect.stringContaining('/api/search?q=timed+encryption'), expect.anything());
      const promptHit = dlg.querySelector<HTMLButtonElement>('[data-search-hit="req:12"]')!;
      const outcomeHit = dlg.querySelector<HTMLButtonElement>('[data-search-hit="task:501"]')!;
      const ruleHit = dlg.querySelector<HTMLButtonElement>('[data-search-hit="rule:7"]')!;
      expect(promptHit.textContent).toContain('Prompt');
      expect(promptHit.textContent).toContain('Alpha Vault');
      expect(outcomeHit.textContent).toContain('Outcome');
      expect(outcomeHit.textContent).toContain('timelock encryption verified');
      expect(ruleHit.textContent).toContain('Rule');

      // Clicking historical task #501 (not in state.tasks!) opens TaskDetailView cleanly.
      outcomeHit.click();
      flushSync();
      expect(host.querySelector('[data-command-search="1"]')).toBeNull();
      expect(store.selectedTask?.id).toBe(501);
      expect(store.projectSlug).toBe('alpha-vault');

      // Re-open via Sidebar search button and click Prompt hit -> navigates to project Prompts tab.
      host.querySelector<HTMLButtonElement>('[data-open-search="1"]')!.click();
      flushSync();
      const input2 = host.querySelector<HTMLInputElement>('[data-command-search="1"] input[type="search"]')!;
      input2.value = 'timed encryption';
      input2.dispatchEvent(new Event('input', { bubbles: true }));
      await vi.advanceTimersByTimeAsync(180);
      flushSync();
      host.querySelector<HTMLButtonElement>('[data-search-hit="req:12"]')!.click();
      flushSync();
      expect(store.route).toBe('project');
      expect(store.projectSlug).toBe('alpha-vault');
      expect(store.projectTab).toBe('prompts');
      expect(store.selectedTaskId).toBeNull();

      unmount(app);
    } finally {
      vi.useRealTimers();
    }
  });
});
