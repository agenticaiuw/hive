import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { resetStateEtag } from '../../lib/api/client.js';
import { createHiveStore } from '../../lib/stores/hive.svelte.js';
import { createRightPanelStore } from '../../lib/stores/rightPanel.svelte.js';
import type { TimelinePrompt } from '../../lib/types/hive.js';
import PromptTimeline from './PromptTimeline.svelte';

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
  beforeEach(() => { document.body.innerHTML = ''; localStorage.clear(); resetStateEtag(); vi.restoreAllMocks(); });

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

  it('refreshes live timeline on refreshState (with ETag 304 caching & pending optimistic prompts), tab/detail return, and task/decision/subagent submits', async () => {
    const now = Date.now();
    let stateEtag = '"st-1"', tlEtag = '"tl-1"', tlCalls = 0, tlInFlightCount = 0, maxConcurrentTl = 0;
    let prompts: TimelinePrompt[] = [{ id: 'req:1', at: now - 60_000, text: 'Initial prompt', tasks: [] }];
    const tasks = [{ id: 10, project: 'hive', title: 'Parent task', status: 'working', updated: now - 5_000 }];

    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input), headers = new Headers(init?.headers);
      if (url.startsWith('/api/state')) {
        if (headers.get('If-None-Match') === stateEtag) return new Response(null, { status: 304 });
        return new Response(JSON.stringify({ projects: [{ slug: 'hive', name: 'Hive' }], tasks, subagents: [], approvals: [] }), { status: 200, headers: { ETag: stateEtag, 'Content-Type': 'application/json' } });
      }
      if (url.includes('/api/projects/hive/timeline')) {
        tlCalls += 1; tlInFlightCount += 1; maxConcurrentTl = Math.max(maxConcurrentTl, tlInFlightCount);
        await new Promise((r) => setTimeout(r, 5));
        tlInFlightCount -= 1;
        if (headers.get('If-None-Match') === tlEtag) return new Response(null, { status: 304 });
        return new Response(JSON.stringify({ prompts }), { status: 200, headers: { ETag: tlEtag, 'Content-Type': 'application/json' } });
      }
      if (url.includes('/api/tasks/10/outcome')) return new Response(JSON.stringify({ id: 10, project: 'hive', title: 'Parent task', status: 'working', outcome: 'Working' }), { status: 200 });
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    });

    const store = createHiveStore();
    await store.refreshState(true);
    store.openProject('hive');
    await vi.waitFor(() => { expect(store.getTimeline('hive')).toHaveLength(1); });

    // 1. State changes (new task derived from prompt) -> refreshState triggers timeline fetch -> new task appears live!
    stateEtag = '"st-2"'; tlEtag = '"tl-2"';
    prompts = [{ id: 'req:1', at: now - 60_000, text: 'Initial prompt', tasks: [{ id: 11, title: 'Live derived task', status: 'working', updated: now }] }];
    await store.refreshState();
    await vi.waitFor(() => { expect(store.getTimeline('hive')[0]?.tasks?.[0]?.id).toBe(11); });

    // 2. Unchanged ETag returns 304 Not Modified -> cached prompts remain intact with zero wipe
    const before304 = store.getTimeline('hive');
    await store.loadTimeline('hive');
    expect(store.getTimeline('hive')).toEqual(before304);

    // 3. Overlapping refreshState calls while timeline fetch is in-flight never pile up concurrent requests
    stateEtag = '"st-3"';
    await Promise.all([store.refreshState(), store.refreshState()]);
    await new Promise((r) => setTimeout(r, 20));
    expect(maxConcurrentTl).toBe(1);

    // 4. Switching away to Done tab and back to Prompts triggers fresh timeline load
    const callsBeforeTab = tlCalls;
    store.projectTab = 'done';
    store.projectTab = 'prompts';
    await vi.waitFor(() => { expect(tlCalls).toBeGreaterThan(callsBeforeTab); expect(tlInFlightCount).toBe(0); });

    // 5. Opening Task Detail and closing back to Prompts triggers fresh timeline load
    const callsBeforeDetail = tlCalls;
    store.openTask(10);
    store.selectedTaskId = null;
    await vi.waitFor(() => { expect(tlCalls).toBeGreaterThan(callsBeforeDetail); expect(tlInFlightCount).toBe(0); });

    // 6. Task follow-up submit refreshes timeline (even from Task Detail), resets ETag, and keeps unconfirmed optimistic prompt intact on 304 state until confirmed
    store.openTask(10);
    const callsBeforeSubmit = tlCalls;
    await store.handleComposerSubmit({ target: { kind: 'task', taskId: 10, title: 'Parent task' }, text: 'Follow-up prompt', inlineQuotes: [], attachments: [] });
    await vi.waitFor(() => { expect(tlCalls).toBeGreaterThan(callsBeforeSubmit); expect(tlInFlightCount).toBe(0); });
    expect(store.getTimeline('hive').some((p) => p._optimistic && p.text === 'Follow-up prompt')).toBe(true);

    // Even when /api/state returns 304 (unchanged), pending optimistic prompt triggers timeline poll in refreshState and reconciles once server returns it
    store.selectedTaskId = null;
    tlEtag = '"tl-3"';
    prompts = [...prompts, { id: 'req:2', at: Date.now(), text: 'Follow-up prompt', tasks: [{ id: 12, title: 'Created from follow-up', status: 'working' }] }];
    await store.refreshState();
    await vi.waitFor(() => {
      const list = store.getTimeline('hive');
      expect(list.some((p) => p.id === 'req:2' && p.tasks?.[0]?.id === 12)).toBe(true);
      expect(list.some((p) => p._optimistic)).toBe(false);
    });
  });

  it('switches cleanly from Home and Settings to a project whose timeline contains duplicate prompt IDs (never throws each_key_duplicate)', async () => {
    const now = 1_777_000_000_000;
    const dupPrompts: TimelinePrompt[] = [
      mkPrompt('req:5311', now - 20_000, 'First distinct ask'),
      mkPrompt('req:5311', now - 10_000, 'Second distinct ask'),
    ];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url.includes('/api/projects/hive/timeline')) return new Response(JSON.stringify({ prompts: dupPrompts }), { status: 200 });
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    });
    const store = createHiveStore(), rp = createRightPanelStore(localStorage);
    rp.setOpen('hive', false);
    store.setStateForTest({ projects: [{ slug: 'hive', name: 'Hive' }], tasks: [{ id: 1, project: 'hive', title: 'Alpha task', status: 'open', updated: now - 5000 }], subagents: [], approvals: [] });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    flushSync();

    store.openProject('hive');
    await vi.waitFor(() => { flushSync(); expect(host.querySelectorAll('[data-prompt-id="req:5311"]').length).toBe(2); });
    expect(host.querySelector('[data-view="project"]')).not.toBeNull();

    store.openSettings('general'); flushSync();
    expect(host.querySelector('[data-view="settings"]')).not.toBeNull();
    store.openProject('hive'); flushSync();
    expect(host.querySelector('[data-view="project"]')).not.toBeNull();
    expect(host.querySelector('[data-view="settings"]')).toBeNull();
    unmount(app);
  });

  it('preserves exact interspersed inline order of quotes, text, and images (even when duplicated in attachments[]) and copies structured Hive chips', () => {
    const now = 1_777_000_000_000;
    const host = document.createElement('div'); document.body.appendChild(host);
    const prompts = [{
      id: 'req:order',
      at: now,
      text: '> Quote A\nreply A\n> Quote B\nreply B\nAttachment: /api/files/1-shot.png\ncaption',
      attachments: ['/api/files/1-shot.png'],
      tasks: [],
    }] as unknown as TimelinePrompt[];
    const comp = mount(PromptTimeline, {
      target: host,
      props: { projectSlug: 'hive', prompts, tasks: [], now, onopentask: vi.fn(), onopenfile: vi.fn(), oncontextmenu: vi.fn() },
    });
    flushSync();

    const bubble = host.querySelector<HTMLElement>('[data-prompt-id="req:order"] [data-prompt-body="1"]')!;
    const tokens = [...bubble.children].map((el) => el.getAttribute('data-quote-kind') || (el.classList.contains('tl-text') ? 'tl-text' : el.className));
    expect(tokens).toEqual(['text', 'tl-text', 'text', 'tl-text', 'image', 'tl-text']);
    expect([...bubble.children].map((el) => el.textContent?.trim())).toEqual(['Quote A', 'reply A', 'Quote B', 'reply B', 'Image 1', 'caption']);

    const r = document.createRange(); r.selectNodeContents(bubble);
    const sel = window.getSelection()!; sel.removeAllRanges(); sel.addRange(r);
    const data = new Map<string, string>();
    const copyEv = Object.assign(new Event('copy', { bubbles: true, cancelable: true }), { clipboardData: { setData: (t: string, v: string) => data.set(t, v) } });
    bubble.dispatchEvent(copyEv);
    expect(copyEv.defaultPrevented).toBe(true);
    expect(data.get('application/x-hive-chips')).toContain('Quote B');
    expect(data.get('text/plain')).toContain('Image 1 (/api/files/1-shot.png)');
    unmount(comp);
  });

  it('reconciles optimistic prompts with Attachment lines against server prompts without duplicating bubbles', async () => {
    const { promptMatchesOptimistic } = await import('../../lib/stores/hive-helpers.js');
    const op = { id: 'opt:1', at: 2000, text: 'Attachment: /api/files/1-a.png\nAttachment: /api/files/2-b.png\n\ncheck why duplicate', who: 'owner', tasks: [], _optimistic: true };
    const sp = { id: 'req:10', at: 2050, text: 'check why duplicate', who: 'owner', attachments: [{ url: '/api/files/1-a.png' }, { url: '/api/files/2-b.png' }], tasks: [] };
    expect(promptMatchesOptimistic(sp, op)).toBe(true);
    const spImgOnly = { id: 'req:11', at: 2100, text: '', who: 'owner', attachments: [{ url: '/api/files/1-a.png' }], tasks: [] };
    const opImgOnly = { id: 'opt:2', at: 2090, text: 'Attachment: /api/files/1-a.png', who: 'owner', tasks: [], _optimistic: true };
    expect(promptMatchesOptimistic(spImgOnly, opImgOnly)).toBe(true);
  });

  it('shows session badges and filters prompts by session when multiple sessions exist', async () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const comp = mount(PromptTimeline, {
      target: host,
      props: {
        projectSlug: 'demo-app',
        now: 10_000,
        prompts: [
          { id: 'req:1', at: 5000, text: 'Session A prompt', who: 'owner', session_key: 'antigravity:aaaa1111', session_label: 'Antigravity · aaaa1111', tasks: [] },
          { id: 'req:2', at: 6000, text: 'Session B prompt', who: 'owner', session_key: 'antigravity:bbbb2222', session_label: 'Antigravity · bbbb2222', tasks: [] },
        ],
        tasks: [],
        onopentask: vi.fn(),
        onopenfile: vi.fn(),
        onopenhivelink: vi.fn(),
        oncontextmenu: vi.fn(),
        onlightbox: vi.fn(),
        onopensubagent: vi.fn(),
        onquote: vi.fn(),
      },
    });
    flushSync();
    expect(host.querySelectorAll('[data-prompt-session-badge]').length).toBe(2);
    expect(host.querySelectorAll('[data-prompt-id]').length).toBe(2);
    host.querySelector<HTMLButtonElement>('[data-prompt-session-filter="antigravity:aaaa1111"]')!.click();
    flushSync();
    expect(host.querySelectorAll('[data-prompt-id]').length).toBe(1);
    expect(host.textContent).toContain('Session A prompt');
    expect(host.textContent).not.toContain('Session B prompt');
    unmount(comp);
  });
});
