import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { archiveProject, assignFolder, checkAuthMe, endTask, fetchDashboardState, fetchOlderDone, fetchTimeline, loginWithKey, markAllDoneRead, parkTask, resetStateEtag, respondApproval, resumeTask, retireSession, sendTaskMessage, setDevMode, transferSession, uploadAttachment } from '../../lib/api/client.js';
import { createHiveNativeBridge, hiveNative, type BridgeHostWindow } from '../../lib/bridge.js';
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
    expect(localStorage.getItem('hive:composer:draft:decision:11')).toContain('Dictated plain text');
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

    // TopBar counts + Done Mark all read + Runtime transfer popover on project list
    expect(host.querySelector('[data-tab-count="not_started"]')?.textContent).toBe('0');
    expect(host.querySelector('[data-tab-count="in_progress"]')?.textContent).toBe('1');
    expect(host.querySelector('[data-tab-count="done"]')?.textContent).toBe('1');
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

  it('opens linked hive://task/<id> and hive://tasks/<id> links directly inside TaskDetailView across same & different projects without hash fallback', async () => {
    const outcomes: Record<number, Record<string, unknown>> = {
      1: { id: 1, title: 'Alpha One', project: 'alpha', status: 'done', outcome: 'See [Alpha Two](hive://task/2) and [Beta One](hive://tasks/3).', depends_on_ids: [2], depends_on_titles: ['Alpha Two'] },
      2: { id: 2, title: 'Alpha Two', project: 'alpha', status: 'done', outcome: 'Back to [Beta One](hive://tasks/3).', steps: [{ id: 10, who: 'agent', text: 'Next: [Beta One](hive://task/3)' }] },
      3: { id: 3, title: 'Beta One', project: 'beta', status: 'done', outcome: 'Arrived in Beta.' },
    };
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const m = String(input).match(/\/api\/tasks\/(\d+)\/outcome$/);
      if (m && outcomes[Number(m[1])]) return okJson(outcomes[Number(m[1])]);
      return okJson({ ok: true, prompts: [] });
    });
    const store = createHiveStore(), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }, { slug: 'beta', name: 'Beta', path: '/tmp/beta' }],
      tasks: [
        { id: 1, title: 'Alpha One', project: 'alpha', status: 'done', updated: 3000 },
        { id: 2, title: 'Alpha Two', project: 'alpha', status: 'done', updated: 2000 },
        { id: 3, title: 'Beta One', project: 'beta', status: 'done', updated: 4000 },
      ],
      subagents: [], approvals: [],
    });
    store.openTask(1);
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    await vi.waitFor(() => { flushSync(); expect(host.querySelector('a[data-hive-href="hive://task/2"]')).not.toBeNull(); });

    const onHashChange = vi.fn();
    window.addEventListener('hashchange', onHashChange);
    try {
      expect(window.location.hash).toBe('#task=1');
      // 1. Click same-project hive://task/2 link -> directly calls store.openTask(2) and syncs URL via replaceState (zero hashchange fallback)
      host.querySelector<HTMLAnchorElement>('a[data-hive-href="hive://task/2"]')!.click();
      await vi.waitFor(() => { flushSync(); expect(store.selectedTaskId).toBe(2); expect(host.querySelector('[data-task-detail="2"]')).not.toBeNull(); });
      expect(store.projectSlug).toBe('alpha');
      expect(window.location.hash).toBe('#task=2');
      expect(onHashChange).not.toHaveBeenCalled();

      // 2. Click cross-project plural hive://tasks/3 link -> switches project context, updates URL via replaceState, zero hashchange fallback
      await vi.waitFor(() => { flushSync(); expect(host.querySelector('a[data-hive-href="hive://tasks/3"]')).not.toBeNull(); });
      host.querySelector<HTMLAnchorElement>('a[data-hive-href="hive://tasks/3"]')!.click();
      await vi.waitFor(() => { flushSync(); expect(store.selectedTaskId).toBe(3); expect(host.querySelector('[data-task-detail="3"]')).not.toBeNull(); });
      expect(store.projectSlug).toBe('beta');
      expect(store.taskStepper?.ids).toEqual([3]);
      expect(window.location.hash).toBe('#task=3');
      expect(onHashChange).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener('hashchange', onHashChange);
      unmount(app);
    }
  });

  it('wires Mac WKWebView shell: sets data-platform, handles extended nav:open menu routes, filters dictate voice target, and renders hairline Mac host banner', async () => {
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(okJson({ ok: true, prompts: [], addons: [], rules: [], facts: [], devices: [] }));
    const rpcCalls: Array<{ method: string; params?: unknown }> = [];
    const mockWin: BridgeHostWindow = {
      __hiveNativePlatform: 'mac',
      webkit: {
        messageHandlers: {
          hiveBridge: {
            postMessage(raw) {
              const msg = raw as { id: number; method: string; params?: unknown };
              rpcCalls.push({ method: msg.method, params: msg.params });
              if (msg.method === 'host.status') {
                mockWin.__hiveNativeResolve?.(msg.id, true, { connected: false, mode: 'offline', notice: 'Server unreachable', tccMissing: ['Microphone', 'Accessibility'] });
              } else {
                mockWin.__hiveNativeResolve?.(msg.id, true, { ok: true });
              }
            },
          },
        },
      },
    };
    const macBridge = createHiveNativeBridge(mockWin);
    const store = createHiveStore(), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [{ id: 1, title: 'Alpha task', project: 'alpha', status: 'working', updated: 3000 }],
      subagents: [], approvals: [],
    });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, nativeBridge: macBridge, disablePolling: true } });
    await vi.waitFor(() => { flushSync(); expect(host.querySelector('[data-mac-host-banner="1"]')).not.toBeNull(); });

    // Mac platform attribute set cleanly without affecting Web
    expect(document.documentElement.dataset.platform).toBe('mac');
    const banner = host.querySelector('[data-mac-host-banner="1"]')!;
    expect(banner.textContent).toContain('Server unreachable');
    expect(banner.textContent).toContain('Permissions needed: Microphone, Accessibility');
    expect(banner.textContent).not.toContain('·');

    // Banner actions invoke host.* RPCs directly
    host.querySelector<HTMLButtonElement>('[data-host-action="retry"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-host-action="run-local"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-host-action="restart"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-host-action="open-privacy"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-host-action="dismiss-tcc"]')!.click();

    // Switching to local mode displays Reconnect to Cloud VM action
    mockWin.__hiveNativeEvent?.('host:status', { connected: true, mode: 'local', tccMissing: [] });
    flushSync();
    expect(host.querySelector('[data-host-banner-kind="local"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-host-action="reconnect-vm"]')!.click();

    // Connected cloud mode with empty TCC hides banner completely; live updateInstalling/updateDetail state reflected on sidebar button
    mockWin.__hiveNativeEvent?.('host:status', { connected: true, mode: 'cloud', tccMissing: [], updateAvailable: true, updateVersion: 'Update', updateInstalling: true, updateDetail: '[phase 2/4] Building Swift UI…' });
    flushSync();
    const updBtn = host.querySelector<HTMLButtonElement>('[data-install-update="1"]')!;
    expect(updBtn.disabled).toBe(true);
    expect(updBtn.textContent).toContain('Building update…');
    mockWin.__hiveNativeEvent?.('host:status', { connected: true, mode: 'cloud', tccMissing: [], updateAvailable: true, updateVersion: 'Update', updateInstalling: false, updateDetail: 'Install failed: remote release archive is stale' });
    flushSync();
    expect(updBtn.disabled).toBe(false);
    expect(updBtn.textContent).toContain('Install to Update');
    expect(updBtn.classList.contains('is-error')).toBe(true);
    mockWin.__hiveNativeEvent?.('host:status', { connected: true, mode: 'cloud', tccMissing: [], updateAvailable: true, updateVersion: '', updateInstalling: false, updateDetail: '' });
    flushSync();
    expect(host.querySelector('[data-mac-host-banner="1"]')).toBeNull();
    expect(host.querySelector('[data-install-update="1"]')?.textContent).toContain('Restart to Update');
    host.querySelector<HTMLButtonElement>('[data-install-update="1"]')!.click();

    expect(rpcCalls.map((c) => c.method)).toEqual(expect.arrayContaining([
      'host.status', 'host.retryConnection', 'host.runLocally', 'host.restartApp',
      'host.openPrivacySettings', 'host.dismissTcc', 'host.reconnectToCloudVm', 'update.restartToApply',
    ]));

    // Extended nav:open routes: settings, knowledge, addons, terminal, toggleRightPanel, home + focusComposer
    mockWin.__hiveNativeEvent?.('nav:open', { route: 'settings' }); flushSync();
    expect(store.route).toBe('settings'); expect(store.settingsTab).toBe('general');
    mockWin.__hiveNativeEvent?.('nav:open', { route: 'knowledge' }); flushSync();
    expect(store.route).toBe('settings'); expect(store.settingsTab).toBe('knowledge');
    mockWin.__hiveNativeEvent?.('nav:open', { route: 'addons' }); flushSync();
    expect(store.route).toBe('addons');
    mockWin.__hiveNativeEvent?.('nav:open', { route: 'terminal' }); flushSync();
    expect(store.route).toBe('project'); expect(store.projectSlug).toBe('alpha');
    expect(rp.getState('alpha').open).toBe(true);
    expect(rp.getState('alpha').tabs.some((t) => t.kind === 'terminal')).toBe(true);
    mockWin.__hiveNativeEvent?.('nav:open', { route: 'toggleRightPanel' }); flushSync();
    expect(rp.getState('alpha').open).toBe(false);
    mockWin.__hiveNativeEvent?.('nav:open', { route: 'home', focusComposer: true }); flushSync();
    expect(store.route).toBe('home');
    await Promise.resolve();
    const editor = host.querySelector<HTMLElement>('.dock-editor')!;
    expect(document.activeElement).toBe(editor);

    // voice:transcript target='dictate' must NOT inject into composer, whereas target='composer' does
    mockWin.__hiveNativeEvent?.('voice:transcript', { target: 'dictate', text: 'External app dictation' }); flushSync();
    expect(editor.textContent).not.toContain('External app dictation');
    mockWin.__hiveNativeEvent?.('voice:transcript', { target: 'composer', text: 'Composer dictation' }); flushSync();
    expect(editor.textContent).toContain('Composer dictation');

    unmount(app);
    delete document.documentElement.dataset.platform;
  });

  it('syncs URL hash across project/task/home navigation, prevents stale #task reload snap-back, enforces cross-project isolation, and shows project name in composer target chip', async () => {
    const dashboardPayload = {
      projects: [{ slug: 'alpha', name: 'Alpha' }, { slug: 'beta', name: 'Beta' }],
      tasks: [
        { id: 5385, title: 'Closed alpha task', project: 'alpha', status: 'done', updated: 3000 },
        { id: 5386, title: 'Alpha decision task', project: 'alpha', status: 'needs', need: 'Confirm rollout?', updated: 3500 },
        { id: 5401, title: 'Beta audio check', project: 'beta', status: 'working', updated: 4000 },
      ],
      subagents: [],
      approvals: [],
    };
    const calls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input);
      const body = init?.body && typeof init.body === 'string' ? JSON.parse(init.body) as Record<string, unknown> : undefined;
      calls.push({ url, body });
      if (url === '/api/me') return okJson({ ok: true });
      if (url === '/api/state?view=dashboard') return okJson(dashboardPayload);
      if (url === '/api/tasks/5385/outcome') return okJson({ id: 5385, title: 'Closed alpha task', project: 'alpha', status: 'done', outcome: 'Done' });
      if (url === '/api/tasks/5386/outcome') return okJson({ id: 5386, title: 'Alpha decision task', project: 'alpha', status: 'needs', need: 'Confirm rollout?' });
      if (url.includes('/api/projects/beta/timeline') || url.includes('/api/projects/alpha/timeline')) return okJson({ prompts: [] });
      if (url.includes('/api/projects/beta/files')) return okJson({ slug: 'beta', files: [{ path: 'src/audio.ts', name: 'audio.ts' }] });
      return okJson({ ok: true, enabled: false });
    });

    const onHashChange = vi.fn();
    window.addEventListener('hashchange', onHashChange);
    try {
      // 1. Deep link opens #task=5385 (alpha), then user navigates to beta -> URL updates to #project=beta without hashchange loop
      window.history.replaceState(null, '', '/#task=5385');
      const s1 = createHiveStore();
      await s1.bootAuth();
      expect(s1.route).toBe('project');
      expect(s1.projectSlug).toBe('alpha');
      expect(s1.selectedTaskId).toBe(5385);
      expect(s1.composerTarget).toMatchObject({ kind: 'task', taskId: 5385, project: 'Alpha' });

      // Render App while viewing #task=5385 to verify project-qualified targetChip + clear target button
      const rp = createRightPanelStore(localStorage);
      const host = document.createElement('div');
      document.body.appendChild(host);
      const app = mount(App, { target: host, props: { store: s1, rp, disablePolling: true } });
      flushSync();
      const chip = host.querySelector('[data-composer-target-chip="task"]');
      expect(chip?.textContent).toContain('Replying in Alpha: Closed alpha task');
      expect(chip?.textContent).not.toContain('·');
      expect(chip?.getAttribute('title')).toBe('Replying in Alpha: Closed alpha task');

      // Clicking clear target (x) backs out of task detail to project list and updates URL hash to #project=alpha
      host.querySelector<HTMLButtonElement>('[data-clear-target="1"]')!.click();
      flushSync();
      expect(s1.selectedTaskId).toBeNull();
      expect(s1.projectSlug).toBe('alpha');
      expect(window.location.hash).toBe('#project=alpha');

      // Decision task also includes project name in targetChip
      s1.openTask(5386);
      flushSync();
      expect(window.location.hash).toBe('#task=5386');
      expect(host.querySelector('[data-composer-target-chip="decision"]')?.textContent).toContain('Decision in Alpha: Confirm rollout?');

      // Navigate to project beta -> URL updates to #project=beta and clears selectedTask
      s1.openProject('beta');
      flushSync();
      expect(window.location.hash).toBe('#project=beta');
      expect(s1.selectedTaskId).toBeNull();
      expect(s1.composerTarget).toMatchObject({ kind: 'project', slug: 'beta' });
      expect(onHashChange).not.toHaveBeenCalled();

      // Cross-project isolation guard: even if selectedTaskId points to an alpha task while viewing beta, selectedTask stays null and composer targets beta
      s1.selectedTaskId = 5385;
      flushSync();
      expect(s1.selectedTask).toBeNull();
      expect(s1.composerTarget).toMatchObject({ kind: 'project', slug: 'beta' });
      expect(window.location.hash).toBe('#project=beta');

      // 2. Simulate iOS/Web reload after switching to beta -> bootAuth stays on beta instead of snapping back to #task=5385!
      const sReloadBeta = createHiveStore();
      await sReloadBeta.bootAuth();
      expect(sReloadBeta.route).toBe('project');
      expect(sReloadBeta.projectSlug).toBe('beta');
      expect(sReloadBeta.selectedTaskId).toBeNull();
      expect(sReloadBeta.composerTarget).toMatchObject({ kind: 'project', slug: 'beta' });
      await sReloadBeta.handleComposerSubmit({ target: sReloadBeta.composerTarget, text: 'No sound on reload check', inlineQuotes: [], attachments: [] });
      expect(calls.some((c) => c.url === '/api/tasks/5401/message')).toBe(true);
      expect(calls.some((c) => c.url === '/api/tasks/5385/message')).toBe(false);

      // 3. Navigating from #task=5385 to Home clears URL hash, and reload stays on Home!
      s1.openTask(5385);
      expect(window.location.hash).toBe('#task=5385');
      s1.route = 'home';
      flushSync();
      expect(window.location.hash).toBe('');
      expect(s1.selectedTaskId).toBeNull();

      const sReloadHome = createHiveStore();
      await sReloadHome.bootAuth();
      expect(sReloadHome.route).toBe('home');
      expect(sReloadHome.selectedTaskId).toBeNull();
      expect(sReloadHome.composerTarget).toEqual({ kind: 'home' });

      // 4. Settings & Add-ons also clear stale #task= hash
      s1.openTask(5385);
      expect(window.location.hash).toBe('#task=5385');
      s1.openSettings('general');
      expect(window.location.hash).toBe('');

      s1.openTask(5385);
      expect(window.location.hash).toBe('#task=5385');
      s1.route = 'addons';
      expect(window.location.hash).toBe('');

      unmount(app);
    } finally {
      window.removeEventListener('hashchange', onHashChange);
    }
  });
});
