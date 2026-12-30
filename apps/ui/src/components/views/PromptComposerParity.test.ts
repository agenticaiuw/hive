import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { resetStateEtag } from '../../lib/api/client.js';
import { hiveNative } from '../../lib/bridge.js';
import { createHiveStore } from '../../lib/stores/hive.svelte.js';
import { createRightPanelStore } from '../../lib/stores/rightPanel.svelte.js';
import type { ComposerSubmitPayload, InlineQuotePayload } from '../../lib/types/composer.js';
import type { HiveTask, TimelinePrompt } from '../../lib/types/hive.js';
import { MAX_UPLOAD_BYTES } from '../../lib/utils/inline-quotes.js';
import BottomDockComposer from '../composer/BottomDockComposer.svelte';
import ProjectView from './ProjectView.svelte';
import PromptTimeline from './PromptTimeline.svelte';

const okJson = (data: unknown) => new Response(JSON.stringify(data), { status: 200, headers: { 'Content-Type': 'application/json' } });
const setCaret = (n: Node, off: number): void => { const r = document.createRange(); r.setStart(n, off); r.collapse(true); const s = window.getSelection()!; s.removeAllRanges(); s.addRange(r); };

describe('Wave 2 Part B: PromptTimeline, ProjectView, and BottomDockComposer Mac Desktop Parity', () => {
  beforeEach(() => { document.body.innerHTML = ''; localStorage.clear(); resetStateEtag(); vi.restoreAllMocks(); });

  it('PromptTimeline renders image/file chips, Follow-up chip, quotes, handoffs, Thinking + Subagents in trace, and Load earlier prompts preserving scroll', async () => {
    const now = 1_777_000_000_000;
    const openedTasks: number[] = [], openedFiles: string[] = [], openedImgs: Array<{ src: string; alt: string }> = [], openedSubs: string[] = [];
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url.includes('/api/prompts/req%3A20/trace') || url.includes('/api/prompts/req:20/trace')) {
        return okJson({
          thinking: [{ id: 'th-1', text: 'Checking layout alignment first', duration_ms: 4200 }],
          steps: [{ id: 's-1', kind: 'read', verb: 'Read', path: 'src/App.svelte', target: 'src/App.svelte', status: 'ok' }],
          subagents: [{ id: 'sub-9', task_id: 90, name: 'Visual Auditor', status: 'working' }],
        });
      }
      if (url.includes('/api/projects/hive/timeline')) {
        return okJson({ prompts: [{ id: 'req:10', at: now - 300_000, text: 'Older prompt A', tasks: [] }, { id: 'req:11', at: now - 240_000, text: 'Older prompt B', tasks: [] }], has_more: false });
      }
      return okJson({ ok: true });
    });

    const scrollHost = document.createElement('div');
    scrollHost.className = 'workspace-scroll';
    Object.defineProperty(scrollHost, 'scrollHeight', { configurable: true, get: () => scrollHost.querySelectorAll('[data-prompt-id]').length * 300 });
    Object.defineProperty(scrollHost, 'clientHeight', { configurable: true, get: () => 400 });
    document.body.appendChild(scrollHost);

    const tasks: HiveTask[] = [
      { id: 55, title: 'Ship navbar polish', status: 'done', updated: now - 120_000 },
      { id: 78, title: 'Run visual check', status: 'working', updated: now - 20_000 },
    ];
    const prompts: TimelinePrompt[] = [
      { id: 'req:20', at: now - 90_000, text: '> Follow up on “Ship navbar polish”\n\n> Keep header minimal\n\nAttachment: /api/files/12-shot.png\n[Image 2: /var/lib/hive/files/99-mock.webp]\nAttachment: /api/files/42-spec.pdf\nCheck spacing please', tasks: [], trace_summary: { steps: 1, subagents: 1, thinking: 1, has_trace: true } },
      { id: 'req:21', at: now - 30_000, text: 'Message from Design Lead: Ready for visual check\nDetailed multi-line handoff checklist', who: 'agent', sender_name: 'Design Lead', sender_task_id: 77, tasks: [{ id: 78, title: 'Run visual check', status: 'working', updated: now - 20_000 }] },
    ];
    const comp = mount(PromptTimeline, {
      target: scrollHost,
      props: { projectSlug: 'hive', prompts, tasks, now, hasMore: true, onopentask: (id: number) => openedTasks.push(id), onopenfile: (o: { path: string }) => openedFiles.push(o.path), oncontextmenu: vi.fn(), onlightbox: (img: { src: string; alt: string }) => openedImgs.push(img), onopensubagent: (s: { id: string }) => openedSubs.push(s.id) },
    });
    flushSync();

    // Rich prompt parsing: zero raw Attachment/Image lines, zero "You", zero <details>, zero middle dots, and strictly inline .iq-chip parity with composer!
    expect(scrollHost.textContent).not.toContain('Attachment:');
    expect(scrollHost.textContent).not.toContain('[Image 2:');
    expect(scrollHost.textContent).not.toMatch(/\bYou\b/);
    expect(scrollHost.textContent).not.toContain('·');
    expect(scrollHost.querySelector('details')).toBeNull();
    expect(scrollHost.querySelector('.tl-chips')).toBeNull();
    expect(scrollHost.querySelector('.tl-thumb')).toBeNull();
    expect(scrollHost.querySelector('[data-prompt-quote="1"]')?.classList.contains('iq-chip')).toBe(true);
    expect(scrollHost.querySelector('[data-prompt-quote="1"]')?.textContent).toBe('Keep header minimal');
    expect(scrollHost.querySelector('[data-followup-chip="55"]')?.classList.contains('iq-chip')).toBe(true);
    expect(scrollHost.querySelector('[data-prompt-image="/api/files/12-shot.png"]')?.classList.contains('iq-chip')).toBe(true);
    expect(scrollHost.querySelector('[data-prompt-image="/api/files/12-shot.png"]')?.textContent?.trim()).toBe('Image 1');
    expect(scrollHost.querySelector('[data-prompt-file="/api/files/42-spec.pdf"]')?.classList.contains('iq-chip')).toBe(true);

    // Inter-agent handoff starts COLLAPSED to 1 line, keeps derived task visible, sender click doesn't toggle, and clicking row expands full body!
    const handoffToggle = scrollHost.querySelector<HTMLElement>('[data-handoff-toggle="req:21"]')!;
    expect(handoffToggle).not.toBeNull();
    expect(handoffToggle.getAttribute('aria-expanded')).toBe('false');
    expect(handoffToggle.textContent).toContain('Message from');
    expect(scrollHost.querySelector('[data-handoff-preview="req:21"]')?.textContent).toContain('Ready for visual check');
    expect(scrollHost.querySelector('[data-prompt-id="req:21"] [data-prompt-body="1"]')).toBeNull();
    expect(scrollHost.querySelector('[data-prompt-id="req:21"] [data-task-row="78"]')).not.toBeNull();

    // Follow-up chip, Image chips -> lightbox, File chip -> onopenfile, Handoff sender -> onopentask (without expanding!)
    scrollHost.querySelector<HTMLButtonElement>('[data-followup-chip="55"]')!.click();
    scrollHost.querySelector<HTMLButtonElement>('[data-prompt-image="/api/files/12-shot.png"]')!.click();
    scrollHost.querySelector<HTMLButtonElement>('[data-prompt-image="/api/files/99-mock.webp"]')!.click();
    scrollHost.querySelector<HTMLButtonElement>('[data-prompt-file="/api/files/42-spec.pdf"]')!.click();
    scrollHost.querySelector<HTMLButtonElement>('[data-handoff-sender="77"]')!.click();
    flushSync();
    expect(openedTasks).toEqual([55, 77]);
    expect(handoffToggle.getAttribute('aria-expanded')).toBe('false');
    expect(scrollHost.querySelector('[data-prompt-id="req:21"] [data-prompt-body="1"]')).toBeNull();
    expect(openedImgs.map((x) => x.src)).toEqual(['/api/files/12-shot.png', '/api/files/99-mock.webp']);
    expect(openedFiles).toEqual(['/api/files/42-spec.pdf']);

    // Expanding collapsed handoff reveals full .owner-bubble.is-handoff body; clicking again collapses it
    handoffToggle.click(); flushSync();
    expect(handoffToggle.getAttribute('aria-expanded')).toBe('true');
    const handoffBody = scrollHost.querySelector('[data-prompt-id="req:21"] [data-prompt-body="1"]')!;
    expect(handoffBody.classList.contains('is-handoff')).toBe(true);
    expect(handoffBody.textContent).toContain('Detailed multi-line handoff checklist');
    handoffToggle.click(); flushSync();
    expect(handoffToggle.getAttribute('aria-expanded')).toBe('false');
    expect(scrollHost.querySelector('[data-prompt-id="req:21"] [data-prompt-body="1"]')).toBeNull();

    // Trace Thinking ("Thought for 4s") + Steps + Trace Subagents
    scrollHost.querySelector<HTMLButtonElement>('[data-trace-toggle="req:20"]')!.click();
    await vi.waitFor(() => { flushSync(); expect(scrollHost.querySelector('[data-trace-thinking="th-1"]')).not.toBeNull(); });
    const thinkBtn = scrollHost.querySelector<HTMLButtonElement>('[data-trace-thinking="th-1"]')!;
    expect(thinkBtn.textContent).toContain('Thought for 4s');
    expect(scrollHost.querySelector('[data-trace-thinking-body="th-1"]')).toBeNull();
    thinkBtn.click(); flushSync();
    expect(scrollHost.querySelector('[data-trace-thinking-body="th-1"]')?.textContent).toContain('Checking layout alignment');
    scrollHost.querySelector<HTMLButtonElement>('[data-trace-subagent="sub-9"]')!.click();
    expect(openedSubs).toEqual(['sub-9']);

    // Load earlier prompts preserves exact scroll offset (+600px for 2 prepended prompts)
    scrollHost.scrollTop = 45;
    scrollHost.dispatchEvent(new Event('scroll'));
    scrollHost.querySelector<HTMLButtonElement>('[data-load-earlier-prompts="1"]')!.click();
    await vi.waitFor(() => { flushSync(); expect(scrollHost.querySelectorAll('[data-prompt-id]').length).toBe(4); });
    expect(scrollHost.scrollTop).toBe(645);
    expect(scrollHost.querySelector('[data-load-earlier-prompts="1"]')).toBeNull();
    expect(fetchSpy).toHaveBeenCalledWith(expect.stringContaining('/api/projects/hive/timeline'), expect.anything());
    unmount(comp);
  });

  it('ProjectView groups follow-up threads (auto-expanding active ones), loads older done tasks, and provides 1-click Resume on idle tasks', async () => {
    const now = 1_777_000_000_000;
    const resumedIds: number[] = [];
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url.includes('/api/projects/hive/done')) {
        return okJson({ project: 'hive', tasks: [{ id: 901, title: 'Archived older task', status: 'done', updated: now - 900_000 }], has_more: false });
      }
      return okJson({ ok: true });
    });

    type ThreadTask = HiveTask & { thread_root_id?: number; follows_up_id?: number };
    const doneBatch: ThreadTask[] = Array.from({ length: 15 }, (_, i) => ({ id: 300 + i, title: `Done task ${i + 1}`, status: 'done', updated: now - (i + 1) * 10_000, reviewed_at: now }));
    const tasks: ThreadTask[] = [
      { id: 100, title: 'Paused root', status: 'idle', thread_root_id: 100, updated: now - 5000 },
      { id: 101, title: 'Queued follow-up', status: 'open', thread_root_id: 100, follows_up_id: 100, updated: now - 4000 },
      { id: 200, title: 'Completed thread root', status: 'done', thread_root_id: 200, updated: now - 3000, reviewed_at: now },
      { id: 201, title: 'Completed thread child', status: 'done', thread_root_id: 200, follows_up_id: 200, updated: now - 2000, reviewed_at: now },
      { id: 210, title: 'Read parent with unread sibling', status: 'done', thread_root_id: 210, updated: now - 2500, reviewed_at: now },
      { id: 211, title: 'Unread completed sibling', status: 'done', thread_root_id: 210, follows_up_id: 210, updated: now - 1500, reviewed_at: 0 },
      ...doneBatch,
    ];

    // 1. Not started tab: active thread auto-expanded + 1-click Resume on parked idle task
    const host = document.createElement('div'); document.body.appendChild(host);
    const ns = mount(ProjectView, { target: host, props: { projectSlug: 'hive', tab: 'not_started', tasks, prompts: [], now, onopentask: vi.fn(), onopenfile: vi.fn(), oncontextmenu: vi.fn(), onresume: (id: number) => { resumedIds.push(id); } } });
    flushSync();
    expect(host.querySelector('[data-thread-children="100"] [data-task-row="101"]')).not.toBeNull();
    expect(host.querySelector('[data-parked-label="100"]')?.textContent).toBe('Parked');
    host.querySelector<HTMLButtonElement>('[data-resume-task="100"]')!.click();
    await vi.waitFor(() => { flushSync(); expect(resumedIds).toEqual([100]); });
    expect(fetchSpy).toHaveBeenCalledWith('/api/tasks/100/resume', expect.objectContaining({ method: 'POST' }));
    unmount(ns);

    // 2. Done tab: all-read thread starts collapsed, unread child thread auto-expands, and Load older completed tasks fetches page
    const dn = mount(ProjectView, { target: host, props: { projectSlug: 'hive', tab: 'done', tasks, prompts: [], now, onopentask: vi.fn(), onopenfile: vi.fn(), oncontextmenu: vi.fn() } });
    flushSync();
    expect(host.querySelector('[data-thread-children="200"]')).toBeNull();
    expect(host.querySelector('[data-thread-children="210"] [data-task-row="211"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-thread-toggle="200"]')!.click(); flushSync();
    expect(host.querySelector('[data-thread-children="200"] [data-task-row="201"]')).not.toBeNull();
    const olderBtn = host.querySelector<HTMLButtonElement>('[data-load-older-done="1"]')!;
    expect(olderBtn.textContent).toContain('Load older completed tasks');
    olderBtn.click();
    await vi.waitFor(() => { flushSync(); expect(host.querySelector('[data-task-row="901"]')).not.toBeNull(); });
    expect(host.querySelector('[data-load-older-done="1"]')).toBeNull();
    unmount(dn);
  });

  it('BottomDockComposer renders target chip, @ file mentions, >25MB drop fallback vs raw upload, undo/redo, voice:state + insertPlainText, and Queue', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url.includes('/api/projects/hive/files')) return okJson({ slug: 'hive', files: [{ path: 'src/App.svelte', name: 'App.svelte' }, { path: 'src/main.ts', name: 'main.ts' }] });
      if (url.startsWith('/api/files?')) return okJson({ path: '/var/lib/hive/files/1-small.txt', url: '/api/files/1-small.txt' });
      return okJson({ ok: true });
    });
    const host = document.createElement('div'); document.body.appendChild(host);
    const sent: ComposerSubmitPayload[] = [], queued: ComposerSubmitPayload[] = [], cleared = vi.fn();

    // Zero stacked .dock-meta-row; home/project/task/decision omit auto target pills, while subagent target renders strictly inline inside input-wrap
    for (const plainTarget of [{ kind: 'home' } as const, { kind: 'project', slug: 'hive' } as const, { kind: 'task', taskId: 42, title: 'Fix sidebar' } as const, { kind: 'decision', taskId: 42, question: 'Ship?' } as const]) {
      const c = mount(BottomDockComposer, { target: host, props: { target: plainTarget } }); flushSync();
      expect(host.querySelector('.dock-meta-row')).toBeNull();
      expect(host.querySelector('[data-composer-target-chip]')).toBeNull();
      unmount(c);
    }
    const subComp = mount(BottomDockComposer, { target: host, props: { target: { kind: 'subagent', subagentId: 'sub-1', name: 'UI Reviewer' }, oncleartarget: cleared } }); flushSync();
    const subChip = host.querySelector('[data-composer-target-chip="subagent"]')!;
    expect(subChip.textContent).toContain('UI Reviewer');
    expect(subChip.classList.contains('iq-chip')).toBe(true);
    expect(host.querySelector('[data-composer-input-wrap="1"]')?.contains(subChip)).toBe(true);
    expect(host.querySelector('.dock-meta-row')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-clear-target="1"]')!.click();
    expect(cleared).toHaveBeenCalledTimes(1);
    unmount(subComp);

    // Task target: @ mentions, drop, undo/redo, voice:state (inline in footer, zero top bar), insertPlainText, canQueue
    const comp = mount(BottomDockComposer, {
      target: host,
      props: { target: { kind: 'task', taskId: 42, title: 'Fix sidebar' }, projectSlug: 'hive', canQueue: true, onsubmit: (p: ComposerSubmitPayload) => sent.push(p), onqueue: (p: ComposerSubmitPayload) => queued.push(p) },
    }) as { insertInlineQuote: (q: InlineQuotePayload) => void; insertPlainText: (t: string) => void };
    flushSync();

    expect(host.querySelector('[data-composer-target-chip]')).toBeNull();

    // @ file mention autocomplete: ArrowDown + Tab selection, and Escape dismissal
    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    ed.textContent = 'Inspect @';
    setCaret(ed.firstChild!, ed.textContent.length);
    ed.dispatchEvent(new Event('input', { bubbles: true }));
    await vi.waitFor(() => { flushSync(); expect(host.querySelector('[data-mention-popover="1"]')).not.toBeNull(); });
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); flushSync();
    expect(host.querySelector('[data-mention-popover="1"]')).toBeNull();
    ed.textContent = 'Inspect @src';
    setCaret(ed.firstChild!, ed.textContent.length);
    ed.dispatchEvent(new Event('input', { bubbles: true })); flushSync();
    expect([...host.querySelectorAll('[data-mention-path]')].map((el) => el.getAttribute('data-mention-path'))).toEqual(['src/main.ts', 'src/App.svelte']);
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', bubbles: true })); flushSync();
    expect(ed.textContent).toContain('@src/App.svelte ');
    expect(host.querySelector('[data-mention-popover="1"]')).toBeNull();

    // Drag-and-drop: >25MB local-path chip (ZERO upload!) vs <=25MB raw upload
    const bigFile = new File(['x'], 'demo.mov', { type: 'video/quicktime' });
    Object.defineProperty(bigFile, 'size', { value: MAX_UPLOAD_BYTES + 1024 });
    Object.defineProperty(bigFile, 'path', { value: '/Users/you/Desktop/demo.mov' });
    const smallFile = new File(['hello'], 'small.txt', { type: 'text/plain' });
    const uploadCallsBefore = fetchSpy.mock.calls.filter(([u]) => String(u).startsWith('/api/files?')).length;
    ed.closest('form')!.dispatchEvent(Object.assign(new Event('drop', { bubbles: true, cancelable: true }), { dataTransfer: { files: [bigFile, smallFile] } }));
    flushSync();
    expect(host.querySelector('.iq-chip[data-local-path-ref="1"]')?.textContent).toContain('demo.mov');
    await vi.waitFor(() => { expect(fetchSpy.mock.calls.filter(([u]) => String(u).startsWith('/api/files?')).length).toBe(uploadCallsBefore + 1); });

    // Undo (Cmd+Z) & Redo (Shift+Cmd+Z) across inline chip + typing
    const beforeUndoChips = host.querySelectorAll('.iq-chip').length;
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', metaKey: true, bubbles: true })); flushSync();
    expect(host.querySelectorAll('.iq-chip').length).toBeLessThan(beforeUndoChips);
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', metaKey: true, shiftKey: true, bubbles: true })); flushSync();
    expect(host.querySelectorAll('.iq-chip').length).toBe(beforeUndoChips);

    // Live voice:state indicator + desktop Esc cancel hint + insertPlainText export
    const cancelSpy = vi.spyOn(hiveNative.voice, 'cancel').mockResolvedValue();
    window.__hiveNativeEvent?.('voice:state', { target: 'composer', phase: 'listening', micLevel: 0.4, escArmed: true, localReady: true });
    flushSync();
    expect(host.querySelector('[data-voice-state="listening"]')?.textContent).toContain('Listening');
    expect(host.querySelector('[data-voice-esc-hint="1"]')).not.toBeNull();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    expect(cancelSpy).toHaveBeenCalledTimes(1);
    comp.insertPlainText('spoken words'); flushSync();
    expect(ed.textContent).toContain('spoken words');

    // Queue vs Send now, plus Ctrl+Z undo after submit/clear and Ctrl+Y redo
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', altKey: true, bubbles: true })); flushSync();
    expect(queued).toHaveLength(1);
    expect(sent).toHaveLength(0);
    expect(ed.textContent).toBe('');
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', ctrlKey: true, bubbles: true })); flushSync();
    expect(ed.textContent).toContain('spoken words');
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'y', ctrlKey: true, bubbles: true })); flushSync();
    expect(ed.textContent).toBe('');
    unmount(comp);
  });

  it('supports selectable/quotable previous prompts (floating Quote pill, Cmd+E, right-click Quote) and composer-to-sent parity without Replying in mismatch', async () => {
    const now = 1_777_000_000_000;
    const prompts: TimelinePrompt[] = [
      { id: 'req:30', at: now - 60_000, text: '> Existing quote\n\nShip the dark sidebar alignment fix', tasks: [] },
      { id: 'req:31', at: now - 30_000, text: 'Message from QA Bot: Confirmed zero regressions', who: 'agent', sender_name: 'QA Bot', tasks: [] },
    ];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      if (String(input).includes('/api/projects/hive/timeline')) return okJson({ prompts });
      return okJson({ ok: true });
    });

    const store = createHiveStore(), rp = createRightPanelStore(localStorage);
    rp.setOpen('hive', false);
    store.setStateForTest({ projects: [{ slug: 'hive', name: 'Hive' }], tasks: [{ id: 1, project: 'hive', title: 'Sidebar alignment', status: 'done', updated: now }], subagents: [], approvals: [] });
    store.openProject('hive');
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    await vi.waitFor(() => { flushSync(); expect(host.querySelector('[data-prompt-id="req:30"]')).not.toBeNull(); });

    // Zero "Replying in" mismatch; CSS explicitly enables user-select: text on bubbles & prompt quotes
    expect(host.textContent).not.toMatch(/Replying in/i);
    const appCss = readFileSync(resolve(process.cwd(), 'src/styles/app.css'), 'utf8');
    expect(appCss).toMatch(/\.owner-bubble\{[^}]*user-select:text/);
    expect(appCss).toMatch(/\.owner-bubble \.iq-chip\[data-prompt-quote='1'\]\{[^}]*user-select:text/);

    // 1. Selecting text inside previous owner prompt shows floating Quote pill -> inserts inline quote into composer
    const bubble = host.querySelector<HTMLElement>('[data-prompt-id="req:30"] [data-prompt-body="1"]')!;
    const txtSpan = bubble.querySelector<HTMLElement>('.tl-text')!;
    const selRange = document.createRange(); selRange.selectNodeContents(txtSpan);
    const removeAllRanges = vi.fn(), addRange = vi.fn();
    const selSpy = vi.spyOn(window, 'getSelection').mockReturnValue({ isCollapsed: false, rangeCount: 1, getRangeAt: () => selRange, toString: () => 'dark sidebar alignment', removeAllRanges, addRange } as unknown as Selection);
    document.dispatchEvent(new Event('selectionchange')); flushSync();
    const pill = host.querySelector<HTMLButtonElement>('[data-selection-quote-pill="1"]')!;
    expect(pill).not.toBeNull();
    expect(pill.textContent).toContain('Quote');
    pill.click(); flushSync();
    expect(host.querySelectorAll('.dock-editor .iq-chip[data-quote-kind="text"]')).toHaveLength(1);
    expect(host.querySelector('.dock-editor .iq-chip')?.textContent).toContain('dark sidebar alignment');
    expect(host.querySelector('[data-selection-quote-pill="1"]')).toBeNull();

    // 2. Cmd+E quotes active selection inside expanded handoff bubble ONCE (no duplicate from BottomDockComposer)
    host.querySelector<HTMLElement>('[data-handoff-toggle="req:31"]')!.click(); flushSync();
    const handoffBubble = host.querySelector<HTMLElement>('[data-prompt-id="req:31"] [data-prompt-body="1"]')!;
    const hRange = document.createRange(); hRange.selectNodeContents(handoffBubble);
    selSpy.mockReturnValue({ isCollapsed: false, rangeCount: 1, getRangeAt: () => hRange, toString: () => 'zero regressions', removeAllRanges, addRange } as unknown as Selection);
    document.dispatchEvent(new Event('selectionchange')); flushSync();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'e', metaKey: true, bubbles: true, cancelable: true })); flushSync();
    expect(host.querySelectorAll('.dock-editor .iq-chip[data-quote-kind="text"]')).toHaveLength(2);

    // 3. Right-click Quote on owner prompt: quotes selected text if inside that prompt, or full prompt text when nothing selected
    bubble.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 50, clientY: 60 })); flushSync();
    host.querySelector<HTMLButtonElement>('[data-ctx-action="quote-prompt"]')!.click(); flushSync();
    const chipsAfterFull = [...host.querySelectorAll('.dock-editor .iq-chip[data-quote-kind="text"]')];
    expect(chipsAfterFull).toHaveLength(3);
    expect(chipsAfterFull.at(-1)?.getAttribute('title')).toContain('Ship the dark sidebar alignment fix');

    selSpy.mockReturnValue({ isCollapsed: false, rangeCount: 1, getRangeAt: () => selRange, toString: () => 'alignment fix', removeAllRanges, addRange } as unknown as Selection);
    bubble.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 50, clientY: 60 })); flushSync();
    host.querySelector<HTMLButtonElement>('[data-ctx-action="quote-prompt"]')!.click(); flushSync();
    const chipsAfterSel = [...host.querySelectorAll('.dock-editor .iq-chip[data-quote-kind="text"]')];
    expect(chipsAfterSel).toHaveLength(4);
    expect(chipsAfterSel.at(-1)?.getAttribute('title')).toBe('alignment fix');
    unmount(app);
  });
});
