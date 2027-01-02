import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { archiveProject, assignFolder, checkAuthMe, endTask, fetchDashboardState, fetchOlderDone, fetchTimeline, loginWithKey, markAllDoneRead, parkTask, resetStateEtag, respondApproval, resumeTask, retireSession, sendTaskMessage, setDevMode, transferSession, uploadAttachment } from '../../lib/api/client.js';
import { hiveNative } from '../../lib/bridge.js';
import { createHiveStore } from '../../lib/stores/hive.svelte.js';
import { createRightPanelStore } from '../../lib/stores/rightPanel.svelte.js';
import ApprovalsBanner from './ApprovalsBanner.svelte';

const okJson = (data: unknown, status = 200) => new Response(JSON.stringify(data), { status, headers: { 'Content-Type': 'application/json' } });

describe('Wave 1 Shell, API Contracts, Outbox, Auth, Approvals, and Same-Project Stepper Parity', () => {
  beforeEach(() => { document.body.innerHTML = ''; localStorage.clear(); resetStateEtag(); vi.restoreAllMocks(); window.history.replaceState(null, '', '/'); });

  it('fixes all 4 P0 API contracts (raw file upload, developer_mode, queue+client_msg_id, park/resume fallbacks & helpers)', async () => {
    const calls: Array<{ url: string; init?: RequestInit }> = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input); calls.push({ url, init });
      if (url === '/api/tasks/7/park' || url === '/api/tasks/7/resume') return okJson({ error: 'Not found' }, 404);
      if (url === '/api/state?view=dashboard') return okJson({ projects: [], tasks: [], subagents: [], approvals: [], developer_mode: true });
      if (url === '/api/dev-mode') return okJson({ enabled: true, developer_mode: true });
      if (url.startsWith('/api/files?')) return okJson({ path: '/tmp/notes.txt' });
      return okJson({ ok: true, prompts: [], tasks: [] });
    });

    const file = new File(['hello raw bytes'], 'notes file.txt', { type: 'text/plain' });
    const uploaded = await uploadAttachment(file);
    expect(uploaded.path).toBe('/tmp/notes.txt');
    const upCall = calls.find((c) => c.url.startsWith('/api/files?'))!;
    expect(upCall.url).toBe('/api/files?name=notes%20file.txt&node=dashboard');
    expect(upCall.init?.body instanceof FormData).toBe(false);
    expect(upCall.init?.body).toBe(file);
    expect(new Headers(upCall.init?.headers).get('Content-Type')).toBe('text/plain');

    const st = await fetchDashboardState(true);
    expect(st.state?.developer_mode).toBe(true);
    expect(st.state?.dev_mode).toBe(true);
    await setDevMode(true);
    expect(JSON.parse(String(calls.find((c) => c.url === '/api/dev-mode')?.init?.body))).toEqual({ enabled: true, developer_mode: true });

    await sendTaskMessage(9, { text: 'Queue me', queue: true, client_msg_id: 'cid-1', attachment_ids: ['a1'], target_task_id: 9 });
    expect(JSON.parse(String(calls.find((c) => c.url === '/api/tasks/9/message')?.init?.body))).toMatchObject({ text: 'Queue me', queue: true, client_msg_id: 'cid-1', attachment_ids: ['a1'], target_task_id: 9 });

    await parkTask(7);
    await resumeTask(7);
    expect(calls.map((c) => c.url)).toContain('/api/tasks/7/park');
    expect(calls.map((c) => c.url)).toContain('/api/tasks/7/pause');
    expect(calls.map((c) => c.url)).toContain('/api/tasks/7/resume');
    expect(calls.map((c) => c.url)).toContain('/api/tasks/7/start');

    await Promise.all([checkAuthMe(), loginWithKey('k1'), endTask(7), markAllDoneRead('alpha'), transferSession(7, 'vm'), assignFolder(7, '/tmp/alpha'), archiveProject('alpha'), retireSession(7), respondApproval('ap1', 'approve'), fetchTimeline('alpha', 1234), fetchOlderDone('alpha', 55)]);
    const urls = calls.map((c) => c.url);
    expect(urls).toEqual(expect.arrayContaining(['/api/me', '/api/login', '/api/tasks/7/end', '/api/tasks/mark-all-read', '/api/tasks/7/handoff-node', '/api/tasks/7/assign-folder', '/api/projects/alpha/archive', '/api/tasks/7/drop', '/api/approvals/ap1/decide', '/api/projects/alpha/timeline?limit=40&before_at=1234', '/api/projects/alpha/done?limit=30&before_id=55']));
  });

  it('gates web boot on /api/me, exchanges ?key= via /api/login + strips URL, deep-links #task/#project, and shows AuthGate on 401/403', async () => {
    const replaceSpy = vi.spyOn(window.history, 'replaceState').mockImplementation(() => {});
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url === '/api/login') return okJson({ ok: true });
      if (url === '/api/state?view=dashboard') return okJson({ projects: [{ slug: 'alpha', name: 'Alpha' }], tasks: [{ id: 42, title: 'Deep link task', project: 'alpha', status: 'done' }], subagents: [], approvals: [] });
      if (url === '/api/tasks/42/outcome') return okJson({ id: 42, title: 'Deep link task', project: 'alpha', status: 'done', outcome: 'Done' });
      return okJson({ ok: true, enabled: false });
    });
    const store = createHiveStore();
    const ok = await store.bootAuth({ pathname: '/', search: '?key=pair-xyz', hash: '#task=42' });
    expect(ok).toBe(true);
    expect(store.authStatus).toBe('authenticated');
    expect(replaceSpy).toHaveBeenCalledWith(null, '', '/#task=42');
    expect(store.selectedTaskId).toBe(42);
    expect(fetchSpy).toHaveBeenCalledWith('/api/login', expect.objectContaining({ method: 'POST' }));

    // 401/403 renders AuthGate and allows login without 401 loop
    let authed = false;
    fetchSpy.mockImplementation(async (input, init) => {
      const url = String(input);
      if (url === '/api/me') return authed ? okJson({ ok: true }) : okJson({ error: 'Unauthorized' }, 401);
      if (url === '/api/login') { const body = JSON.parse(String(init?.body ?? '{}')) as { key?: string }; if (body.key === 'good-key') { authed = true; return okJson({ ok: true }); } return okJson({ error: 'Forbidden' }, 403); }
      return okJson({ projects: [], tasks: [], subagents: [], approvals: [], enabled: false });
    });
    const s2 = createHiveStore(), rp = createRightPanelStore(localStorage);
    const failed = await s2.bootAuth({ pathname: '/', search: '', hash: '#project=beta' });
    expect(failed).toBe(false);
    expect(s2.authStatus).toBe('unauthenticated');
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store: s2, rp, disablePolling: true } }); flushSync();
    expect(host.querySelector('[data-auth-gate="1"]')).not.toBeNull();
    const keyInput = host.querySelector<HTMLInputElement>('[data-auth-key-input="1"]')!;
    keyInput.value = 'good-key'; keyInput.dispatchEvent(new Event('input', { bubbles: true })); flushSync();
    host.querySelector<HTMLButtonElement>('[data-auth-submit="1"]')!.click();
    await vi.waitFor(() => { flushSync(); expect(s2.authStatus).toBe('authenticated'); });
    expect(host.querySelector('[data-auth-gate="1"]')).toBeNull();
    unmount(app);
  });

  it('persists offline durable outbox, appends optimistic prompt at 0ms, preserves open clarify card on free-text, wires Queue, and inserts plain-text voice', async () => {
    let offline = true;
    const calls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input), body = init?.body && typeof init.body === 'string' ? JSON.parse(init.body) as Record<string, unknown> : undefined;
      calls.push({ url, body });
      if (url === '/api/tasks/10/message' && offline) throw new TypeError('Failed to fetch');
      if (url === '/api/tasks/11/outcome') return okJson({ id: 11, title: 'Needs decision', project: 'alpha', status: 'needs', outcome: '', clarify: { question: 'Ship now?', options: [{ label: 'Yes' }, { label: 'Later' }] } });
      if (url.startsWith('/api/projects/alpha/timeline')) return okJson({ prompts: [] });
      return okJson({ ok: true, projects: [], tasks: [], subagents: [], approvals: [] });
    });
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [
        { id: 10, title: 'Active task', project: 'alpha', status: 'working', updated: 2000 },
        { id: 11, title: 'Needs decision', project: 'alpha', status: 'needs', need: 'Ship now?', clarify: { question: 'Ship now?', options: [{ label: 'Yes' }] }, updated: 1900 },
      ],
      subagents: [], approvals: [],
    });
    store.openProject('alpha');
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } }); flushSync();

    // canQueue is true because task 10 is working; Queue sends queue: true & offline outbox persists
    expect(store.canQueueComposer).toBe(true);
    expect(host.querySelector('[data-send-mode="queue"]')).not.toBeNull();
    const p = store.handleComposerSubmit({ target: { kind: 'project', slug: 'alpha' }, text: 'Queued offline prompt', inlineQuotes: [], attachments: [] }, { queue: true });
    expect(store.getTimeline('alpha').some((pr) => pr._optimistic && pr.text === 'Queued offline prompt')).toBe(true);
    await p; flushSync();
    expect(store.outboxEntries).toHaveLength(1);
    expect(JSON.parse(localStorage.getItem('hive.outbox.v1') ?? '[]')).toHaveLength(1);
    expect(host.querySelector('[data-outbox-bar="1"]')).not.toBeNull();

    // Reconnect flushes FIFO outbox with client_msg_id & queue: true
    offline = false;
    window.dispatchEvent(new Event('online'));
    await vi.waitFor(() => { expect(store.outboxEntries).toHaveLength(0); });
    const msgCall = calls.filter((c) => c.url === '/api/tasks/10/message').at(-1)!;
    expect(msgCall.body?.queue).toBe(true);
    expect(typeof msgCall.body?.client_msg_id).toBe('string');

    // Open clarify card: plain free-text sends /message (NOT /clarify!), option chip sends /clarify
    store.openTask(11);
    await store.loadOutcome(11, true);
    await store.handleComposerSubmit({ target: { kind: 'decision', taskId: 11, question: 'Ship now?' }, text: 'Just checking logs first', inlineQuotes: [], attachments: [] });
    expect(calls.some((c) => c.url === '/api/tasks/11/message')).toBe(true);
    expect(calls.some((c) => c.url === '/api/tasks/11/clarify')).toBe(false);
    await store.handleComposerSubmit({ target: { kind: 'decision', taskId: 11, question: 'Ship now?' }, text: '', inlineQuotes: [{ id: 'dec-1', kind: 'decision', label: 'Yes', text: 'Yes', taskId: 11 }], attachments: [] });
    expect(calls.some((c) => c.url === '/api/tasks/11/clarify')).toBe(true);

    // voice:transcript inserts plain text (ZERO .iq-chip) and app:flushDrafts persists draft
    window.__hiveNativeEvent?.('voice:transcript', { target: 'composer', text: 'Dictated plain text' });
    flushSync();
    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    expect(ed.textContent).toContain('Dictated plain text');
    expect(ed.querySelector('.iq-chip')).toBeNull();
    window.__hiveNativeEvent?.('app:flushDrafts', { reason: 'hide' });
    expect(localStorage.getItem('hive:composer:draft:task:11')).toContain('Dictated plain text');
    unmount(app);
  });

  it('enforces Sidebar parity (Projects|Sessions, Mac/Cloud SVG, waiting/unread badges, >10 collapse, context menu, TTS/update footer) and canonical HomeView with 1-click Park', async () => {
    const projs = Array.from({ length: 12 }, (_, i) => ({ slug: `p${i + 1}`, name: `Project ${i + 1}`, path: i === 0 ? '/Users/you/p1' : undefined, vm_path: i === 1 ? '/srv/p2' : undefined }));
    const now = Date.UTC(2026, 11, 30, 12, 0, 0);
    const doneTasks = Array.from({ length: 8 }, (_, i) => ({ id: 200 + i, title: `Finished ${i + 1}`, project: 'p2', status: 'done', updated: now - (i + 1) * 60_000, reviewed_at: 0 }));
    const initialTasks = [
      { id: 101, title: 'Need input on p1', project: 'p1', status: 'needs', updated: now - 10_000 },
      { id: 102, title: 'Working silently on p3', project: 'p3', status: 'working', updated: now - 20_000 },
      { id: 103, title: 'Standalone waiting', project: '', status: 'needs', updated: now - 5_000 },
      ...doneTasks,
    ];
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url.endsWith('/park')) return okJson({ error: 'Not found' }, 404);
      if (url.startsWith('/api/state')) return okJson({ projects: projs, nodes: [{ id: 'vm-1', kind: 'vm', online: true }], tasks: initialTasks.map((t) => (t.id === 101 ? { ...t, status: 'idle' } : t)), subagents: [], approvals: [] });
      return okJson({ ok: true });
    });
    const store = createHiveStore(), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: projs,
      nodes: [{ id: 'vm-1', kind: 'vm', online: true }],
      tasks: initialTasks,
      subagents: [], approvals: [],
    });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } }); flushSync();

    // HomeView: date + "2 waiting on you, 1 running", ZERO middle dots, ZERO duplicated In progress/Projects sections
    expect(host.querySelector('[data-home-summary="1"]')?.textContent).toBe('2 waiting on you, 1 running');
    expect(host.textContent).not.toContain('·');
    expect(host.querySelector('[data-view="home"]')?.textContent).not.toContain('In progress');
    expect(host.querySelector('[data-view="home"]')?.textContent).not.toContain('Projects');
    // Ready to review capped at 6 with Show all 8 + Mark all read
    expect(host.querySelectorAll('[data-home-section="ready-to-review"] [data-task-row]').length).toBe(6);
    expect(host.querySelector('[data-home-mark-all-read="1"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-home-show-all-review="1"]')!.click(); flushSync();
    expect(host.querySelectorAll('[data-home-section="ready-to-review"] [data-task-row]').length).toBe(8);

    // Sidebar badges: Home waiting badge === p1(1) + standalone(1) = 2; p2 shows green unread 8 (NO blue dot); p3 working shows NO badge!
    expect(host.querySelector('[data-home-wait-badge="1"]')?.textContent).toBe('2');
    expect(host.querySelector('[data-project-slug="p1"] [data-row-wait]')?.textContent).toBe('1');
    expect(host.querySelector('[data-project-slug="p2"] [data-row-unread]')?.textContent).toBe('8');
    expect(host.querySelector('[data-project-slug="p2"] .dot')).toBeNull();
    expect(host.querySelector('[data-project-slug="p3"] [data-row-wait]')).toBeNull();
    expect(host.querySelector('[data-project-slug="p3"] [data-row-unread]')).toBeNull();
    expect(host.querySelector('[data-project-slug="p1"]')?.getAttribute('data-row-device')).toBe('mac');
    expect(host.querySelector('[data-project-slug="p2"]')?.getAttribute('data-row-device')).toBe('cloud');

    // >10 projects collapsed with Show 2 more
    expect(host.querySelectorAll('[data-project-slug]').length).toBe(10);
    host.querySelector<HTMLButtonElement>('[data-sidebar-show-more="1"]')!.click(); flushSync();
    expect(host.querySelectorAll('[data-project-slug]').length).toBe(12);

    // 1-click Park clears waiting badge immediately!
    host.querySelector<HTMLButtonElement>('[data-home-park="101"]')!.click(); flushSync();
    expect(host.querySelector('[data-home-wait-badge="1"]')?.textContent).toBe('1');
    await vi.waitFor(() => { expect(fetchSpy).toHaveBeenCalledWith('/api/tasks/101/pause', expect.anything()); });

    // Sessions switcher + right-click custom context menu + TTS/Update footer rows
    host.querySelector<HTMLButtonElement>('[data-sidebar-seg="sessions"]')!.click(); flushSync();
    const sessRow = host.querySelector<HTMLButtonElement>('[data-session-key]')!;
    sessRow.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 80 })); flushSync();
    expect(host.querySelector('[data-sidebar-ctx-menu="1"] [data-sb-ctx="assign-folder"]')).not.toBeNull();
    expect(host.querySelector('[data-sidebar-ctx-menu="1"] [data-sb-ctx="handoff-vm"]')).not.toBeNull();
    expect(host.querySelector('[data-sidebar-ctx-menu="1"] [data-sb-ctx="retire"]')).not.toBeNull();

    window.__hiveNativeEvent?.('tts:state', { speaking: true, label: 'Reading', localInstalled: true, installing: false });
    window.__hiveNativeEvent?.('host:status', { connected: true, updateAvailable: true, updateVersion: 'v2.4' });
    flushSync();
    expect(host.querySelector('[data-stop-tts="1"]')).not.toBeNull();
    expect(host.querySelector('[data-install-update="1"]')?.textContent).toContain('Install v2.4');
    unmount(app);
  });

  it('renders ApprovalsBanner with sandboxed HTML preview, Expand, Open task, Approve/Comment/Ignore and ZERO Always allow or <details>', async () => {
    const opened: number[] = [], responded: Array<[string, string, string?]> = [];
    const host = document.createElement('div'); document.body.appendChild(host);
    const comp = mount(ApprovalsBanner, {
      target: host,
      props: {
        approvals: [{ id: 'ap-9', task_id: 77, project: 'Alpha', task_title: 'Send launch note', summary: 'Run on Mac: Send launch email', purpose: 'Notify subscribers of release', action: 'outbound_message', detail: JSON.stringify({ format: 'outbound_preview', to: 'team@example.com', subject: 'Launch Day', html: '<p>Hello <b>world</b></p>' }) }],
        onopentask: (id: number) => opened.push(id),
        onrespond: (id: string, d: 'approve' | 'comment' | 'ignore', c?: string) => { responded.push([id, d, c]); },
      },
    });
    flushSync();
    expect(host.querySelector('details')).toBeNull();
    expect(host.textContent).not.toMatch(/always allow/i);
    expect(host.textContent).toContain('Alpha / Send launch note');
    expect(host.textContent).toContain('Notify subscribers of release');
    expect(host.querySelector('iframe.ap-preview-frame')?.getAttribute('sandbox')).toContain('allow-popups');
    host.querySelector<HTMLButtonElement>('[data-approval-expand="ap-9"]')!.click(); flushSync();
    expect(host.querySelector('[data-approval-id="ap-9"]')?.classList.contains('is-expanded')).toBe(true);
    host.querySelector<HTMLButtonElement>('[data-approval-open-task="77"]')!.click();
    expect(opened).toEqual([77]);
    host.querySelector<HTMLButtonElement>('[data-approval-action="comment"]')!.click(); flushSync();
    const inp = host.querySelector<HTMLInputElement>('[data-approval-comment-input="ap-9"]')!;
    inp.value = 'Fix subject'; inp.dispatchEvent(new Event('input', { bubbles: true })); flushSync();
    host.querySelector<HTMLButtonElement>('[data-approval-send-comment="ap-9"]')!.click();
    await vi.waitFor(() => { expect(responded).toEqual([['ap-9', 'comment', 'Fix subject']]); });
    unmount(comp);
  });

  it('enforces TopBar counts/runtime transfer, clean Task Detail topbar, AND strictly same-project tab-aligned < > stepper', async () => {
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(okJson({ ok: true, id: 1, title: 'Task', status: 'done', outcome: 'Done', prompts: [] }));
    const store = createHiveStore(), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }, { slug: 'beta', name: 'Beta', path: '/tmp/beta' }],
      tasks: [
        { id: 1, title: 'Alpha A', project: 'alpha', status: 'done', updated: 3000, reviewed_at: 0 },
        { id: 5, title: 'Alpha C', project: 'alpha', status: 'done', updated: 2500, reviewed_at: 2500 },
        { id: 2, title: 'Alpha B', project: 'alpha', status: 'working', updated: 2000 },
        { id: 3, title: 'Beta X', project: 'beta', status: 'done', updated: 9000, reviewed_at: 0 },
        { id: 4, title: 'Beta Y', project: 'beta', status: 'done', updated: 8000, reviewed_at: 0 },
      ],
      subagents: [], approvals: [],
    });
    store.openProject('alpha', 'done');
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } }); flushSync();

    // TopBar hides raw Not started count, shows In progress count when > 0, unread Done count, and alert waiting count on Not started when > 0
    expect(host.querySelector('[data-tab-count="not_started"]')).toBeNull();
    expect(host.querySelector('[data-tab-count="in_progress"]')?.textContent).toBe('1');
    expect(host.querySelector('[data-tab-count="done"]')?.textContent).toBe('1');
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }, { slug: 'beta', name: 'Beta', path: '/tmp/beta' }],
      tasks: [
        { id: 1, title: 'Alpha A', project: 'alpha', status: 'done', updated: 3000, reviewed_at: 0 },
        { id: 5, title: 'Alpha C', project: 'alpha', status: 'done', updated: 2500, reviewed_at: 2500 },
        { id: 2, title: 'Alpha B', project: 'alpha', status: 'working', updated: 2000 },
        { id: 6, title: 'Alpha Needs', project: 'alpha', status: 'needs', need: 'Pick option', updated: 2200 },
        { id: 3, title: 'Beta X', project: 'beta', status: 'done', updated: 9000, reviewed_at: 0 },
        { id: 4, title: 'Beta Y', project: 'beta', status: 'done', updated: 8000, reviewed_at: 0 },
      ],
      subagents: [], approvals: [],
    });
    flushSync();
    expect(host.querySelector('[data-tab-count="not_started"]')?.textContent).toBe('1');
    expect(host.querySelector('[data-tab-count="in_progress"]')?.textContent).toBe('1');
    // Restore original alpha tasks so stepper checks below stay exact
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }, { slug: 'beta', name: 'Beta', path: '/tmp/beta' }],
      tasks: [
        { id: 1, title: 'Alpha A', project: 'alpha', status: 'done', updated: 3000, reviewed_at: 0 },
        { id: 5, title: 'Alpha C', project: 'alpha', status: 'done', updated: 2500, reviewed_at: 2500 },
        { id: 2, title: 'Alpha B', project: 'alpha', status: 'working', updated: 2000 },
        { id: 3, title: 'Beta X', project: 'beta', status: 'done', updated: 9000, reviewed_at: 0 },
        { id: 4, title: 'Beta Y', project: 'beta', status: 'done', updated: 8000, reviewed_at: 0 },
      ],
      subagents: [], approvals: [],
    });
    flushSync();
    expect(host.querySelector('[data-topbar-mark-all-read="1"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-runtime-indicator]')!.click(); flushSync();
    expect(host.querySelector('[data-runtime-popover="1"] [data-transfer-target="vm"]')).not.toBeNull();

    // Inside Task Detail: TopBar hides project tabs, Mark all read, and runtime pill; shows clean Back button; zero duplicate inline stepper!
    store.openTask(1); flushSync();
    expect(host.querySelector('.topbar [role="tablist"]')).toBeNull();
    expect(host.querySelector('[data-topbar-mark-all-read="1"]')).toBeNull();
    expect(host.querySelector('[data-runtime-indicator]')).toBeNull();
    expect(host.querySelector('[data-detail-stepper="1"]')).toBeNull();
    expect(host.querySelector('[data-topbar-back="1"]')?.textContent?.trim()).toBe('alpha');

    // Strictly same-project + tab-aligned < > stepper on Done tab: only [1, 5] (never working #2 or Beta #3/#4)!
    expect(store.taskStepper?.ids).toEqual([1, 5]);
    const prevBtn = host.querySelector<HTMLButtonElement>('[data-stepper-prev="1"]')!;
    const nextBtn = host.querySelector<HTMLButtonElement>('[data-stepper-next="1"]')!;
    expect(prevBtn.disabled).toBe(true);
    expect(nextBtn.disabled).toBe(false);
    expect(store.stepTask(-1)).toBeNull();
    nextBtn.click(); flushSync();
    expect(store.selectedTaskId).toBe(5);
    expect(store.projectSlug).toBe('alpha');
    expect(host.querySelector<HTMLButtonElement>('[data-stepper-next="1"]')!.disabled).toBe(true);
    expect(store.stepTask(1)).toBeNull();

    // TopBar Back button returns cleanly to project list and restores project tabs
    host.querySelector<HTMLButtonElement>('[data-topbar-back="1"]')!.click(); flushSync();
    expect(store.selectedTaskId).toBeNull();
    expect(host.querySelector('.topbar [role="tablist"]')).not.toBeNull();

    // On Prompts tab, stepper covers all same-project tasks [1, 5, 2], still NEVER Beta (#3, #4)!
    store.openProject('alpha', 'prompts');
    store.openTask(1); flushSync();
    expect(store.taskStepper?.ids).toEqual([1, 5, 2]);

    // Done tab stepper matches Done list order strictly (completion time, ignoring read/unread status)
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [
        { id: 10, title: 'Newer read', project: 'alpha', status: 'done', completed_at: 4000, updated: 4000, reviewed_at: 4000 },
        { id: 11, title: 'Older unread', project: 'alpha', status: 'done', completed_at: 3000, updated: 9000, reviewed_at: 0 },
      ],
      subagents: [], approvals: [],
    });
    store.openProject('alpha', 'done');
    store.openTask(11); flushSync();
    expect(store.taskStepper?.ids).toEqual([10, 11]);
    expect(store.taskStepper?.index).toBe(1);
    unmount(app);

    // Verify mobile.css + index.html responsive/PWA requirements
    const css = readFileSync(resolve(process.cwd(), 'src/styles/mobile.css'), 'utf8');
    const html = readFileSync(resolve(process.cwd(), 'index.html'), 'utf8');
    expect(css).toContain('@media (max-width: 900px)');
    expect(css).toContain('@media (max-width: 640px)');
    expect(css).toContain('font-size: 16px');
    expect(css).toContain('--vv-h');
    expect(css).toContain('--vv-top');
    expect(html).toContain('manifest.json');
    expect(html).toContain('theme-color');
    expect(html).toContain('apple-touch-icon');
  });

  it('toggles Right Side Panel via ⌘⌥B, ⌘\\, and ⌘⌥S across project & task detail views (including composer focus), shows desktop tooltip only, and ignores Home/Settings/Add-ons/Search', () => {
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(okJson({ ok: true, id: 1, title: 'Task', status: 'done', outcome: 'Done', prompts: [], addons: [] }));
    const store = createHiveStore(), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [{ id: 1, title: 'Alpha A', project: 'alpha', status: 'done', updated: 3000 }],
      subagents: [], approvals: [],
    });
    store.openProject('alpha');
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } }); flushSync();

    const toggleBtn = () => host.querySelector<HTMLButtonElement>('[data-toggle-right-panel="1"]');
    expect(toggleBtn()?.getAttribute('title')).toBe('Toggle right panel (⌘⌥B / ⌘\\)');
    expect(toggleBtn()?.querySelector('kbd')).toBeNull();
    expect(toggleBtn()?.textContent?.trim()).toBe('');
    expect(host.querySelector('[data-right-panel="alpha"]')).toBeNull();

    // Clicking TopBar toggle button opens and closes right panel
    toggleBtn()!.click(); flushSync();
    expect(host.querySelector('[data-right-panel="alpha"]')).not.toBeNull();
    toggleBtn()!.click(); flushSync();
    expect(host.querySelector('[data-right-panel="alpha"]')).toBeNull();

    // ⌘⌥B (including macOS Option-B glyph '∫') opens right panel even when dispatched from composer editor
    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: '∫', code: 'KeyB', metaKey: true, altKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(host.querySelector('[data-right-panel="alpha"]')).not.toBeNull();
    expect(toggleBtn()?.getAttribute('title')).toBe('Hide right panel (⌘⌥B / ⌘\\)');

    // ⌘\ collapses right panel
    window.dispatchEvent(new KeyboardEvent('keydown', { key: '\\', code: 'Backslash', metaKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(host.querySelector('[data-right-panel="alpha"]')).toBeNull();

    // Ctrl+Alt+S and macOS ⌘⌥S ('ß') toggle cleanly inside Task Detail view too
    store.openTask(1); flushSync();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ß', code: 'KeyS', metaKey: true, altKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(host.querySelector('[data-right-panel="alpha"]')).not.toBeNull();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', code: 'KeyB', ctrlKey: true, altKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(host.querySelector('[data-right-panel="alpha"]')).toBeNull();

    // Non-matching shortcuts (⌘J, ⌘⇧\, ⌘B, ⌘S) never toggle right panel
    for (const init of [
      { key: 'j', metaKey: true },
      { key: '\\', code: 'Backslash', metaKey: true, shiftKey: true },
      { key: 'b', code: 'KeyB', metaKey: true },
      { key: 's', code: 'KeyS', metaKey: true },
    ]) {
      window.dispatchEvent(new KeyboardEvent('keydown', { ...init, bubbles: true, cancelable: true }));
      flushSync();
      expect(host.querySelector('[data-right-panel="alpha"]')).toBeNull();
    }

    // Ignored when Command Search (⌘K) is open
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', metaKey: true, bubbles: true, cancelable: true }));
    flushSync();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', code: 'KeyB', metaKey: true, altKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(host.querySelector('[data-right-panel="alpha"]')).toBeNull();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', metaKey: true, bubbles: true, cancelable: true }));
    flushSync();

    // Ignored on Home, Settings, and Add-ons routes
    for (const openRoute of [() => { store.route = 'home'; }, () => { store.openSettings('general'); }, () => { store.route = 'addons'; }]) {
      openRoute(); flushSync();
      expect(toggleBtn()).toBeNull();
      const ev1 = new KeyboardEvent('keydown', { key: 'b', code: 'KeyB', metaKey: true, altKey: true, bubbles: true, cancelable: true });
      const ev2 = new KeyboardEvent('keydown', { key: '\\', code: 'Backslash', metaKey: true, bubbles: true, cancelable: true });
      const ev3 = new KeyboardEvent('keydown', { key: 's', code: 'KeyS', metaKey: true, altKey: true, bubbles: true, cancelable: true });
      window.dispatchEvent(ev1); window.dispatchEvent(ev2); window.dispatchEvent(ev3); flushSync();
      expect(ev1.defaultPrevented || ev2.defaultPrevented || ev3.defaultPrevented).toBe(false);
      expect(host.querySelector('[data-right-panel]')).toBeNull();
      expect(rp.getState('alpha').open).toBe(false);
    }

    unmount(app);
  });
});
