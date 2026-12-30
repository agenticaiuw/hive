import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { createHiveStore } from '../../lib/stores/hive.svelte.js';
import { createRightPanelStore } from '../../lib/stores/rightPanel.svelte.js';
import type { TimelinePrompt } from '../../lib/types/hive.js';

const mkPrompt = (id: string, at: number, text: string): TimelinePrompt => ({ id, at, text, tasks: [] });

function mockDynamicPromptHeight(el: HTMLElement, pxPerPrompt = 350, clientHeight = 400): void {
  Object.defineProperty(el, 'scrollHeight', {
    configurable: true,
    get: () => el.querySelectorAll('[data-prompt-id]').length * pxPerPrompt,
  });
  Object.defineProperty(el, 'clientHeight', { configurable: true, get: () => clientHeight });
  el.scrollTop = 0;
}

describe('PromptTimeline scroll anchoring & stability (Svelte 5)', () => {
  beforeEach(() => { document.body.innerHTML = ''; localStorage.clear(); vi.restoreAllMocks(); });

  it('snaps to bottom on project load/switch, stays pinned on new prompts only near bottom, preserves prepend offset, and restores scroll across task detail', async () => {
    const now = 1_777_000_000_000;
    let hiveTimeline: TimelinePrompt[] = [
      mkPrompt('req:2', now - 180_000, 'Second prompt'),
      mkPrompt('req:3', now - 120_000, 'Third prompt'),
      mkPrompt('req:4', now - 60_000, 'Fourth prompt'),
    ];
    const alphaTimeline: TimelinePrompt[] = [
      mkPrompt('req:10', now - 90_000, 'Alpha first'),
      mkPrompt('req:11', now - 30_000, 'Alpha latest'),
    ];

    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url.includes('/api/projects/hive/timeline')) {
        return new Response(JSON.stringify({ prompts: hiveTimeline }), { status: 200 });
      }
      if (url.includes('/api/projects/alpha/timeline')) {
        return new Response(JSON.stringify({ prompts: alphaTimeline }), { status: 200 });
      }
      if (url.includes('/api/tasks/1')) {
        return new Response(JSON.stringify({ id: 1, title: 'Fix scroll', status: 'working', outcome: 'Details' }), { status: 200 });
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    });

    const store = createHiveStore();
    const rp = createRightPanelStore(localStorage);
    rp.setOpen('hive', false);
    rp.setOpen('alpha', false);
    store.setStateForTest({
      projects: [{ slug: 'hive', name: 'Hive' }, { slug: 'alpha', name: 'Alpha' }],
      tasks: [{ id: 1, project: 'hive', title: 'Fix scroll', status: 'working', updated: now - 5000 }],
      subagents: [],
      approvals: [],
    });

    const host = document.createElement('div');
    document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    flushSync();

    const scrollEl = host.querySelector<HTMLElement>('.workspace-scroll')!;
    expect(scrollEl).not.toBeNull();
    mockDynamicPromptHeight(scrollEl, 350, 400);

    // 1. Open project Hive -> server prompts arrive (3 * 350 = 1050) -> snaps to bottom
    store.openProject('hive');
    await new Promise((r) => setTimeout(r, 10));
    flushSync();
    expect(scrollEl.scrollTop).toBe(1050);

    // 2. Append new prompt while pinned near bottom -> stays pinned at new bottom (4 * 350 = 1400)
    scrollEl.scrollTop = 1000;
    scrollEl.dispatchEvent(new Event('scroll'));
    hiveTimeline = [...hiveTimeline, mkPrompt('req:5', now - 10_000, 'Fifth prompt')];
    await store.loadTimeline('hive');
    flushSync();
    expect(scrollEl.scrollTop).toBe(1400);

    // 3. Scroll up intentionally -> new prompt arrives (5 * 350 = 1750) -> does NOT yank user back
    scrollEl.scrollTop = 260;
    scrollEl.dispatchEvent(new Event('scroll'));
    hiveTimeline = [...hiveTimeline, mkPrompt('req:6', now - 5_000, 'Sixth prompt')];
    await store.loadTimeline('hive');
    flushSync();
    expect(scrollEl.scrollTop).toBe(260);

    // 4. Open task detail and return -> restores exact scrolled-up scrollTop on the same host
    store.openTask(1);
    flushSync();
    scrollEl.scrollTop = 0;
    store.selectedTaskId = null;
    flushSync();
    expect(scrollEl.scrollTop).toBe(260);

    // 5. Prepend 2 older prompts (+700px before req:2) -> preserves reading offset by exact scrollHeight delta
    scrollEl.scrollTop = 50;
    scrollEl.dispatchEvent(new Event('scroll'));
    hiveTimeline = [
      mkPrompt('req:0', now - 360_000, 'Earliest prompt'),
      mkPrompt('req:1', now - 240_000, 'Earlier prompt'),
      ...hiveTimeline,
    ];
    await store.loadTimeline('hive');
    flushSync();
    expect(scrollEl.scrollTop).toBe(750);

    // 6. Switching to Done tab resets scroll to top (0)
    store.projectTab = 'done';
    flushSync();
    expect(scrollEl.scrollTop).toBe(0);

    // 7. Switching to another project snaps cleanly to bottom of that project's prompts (2 * 350 = 700)
    store.openProject('alpha');
    await new Promise((r) => setTimeout(r, 10));
    flushSync();
    expect(scrollEl.scrollTop).toBe(700);

    unmount(app);
  });
});
