import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { fetchTaskOutcome, resetStateEtag } from '../../lib/api/client.js';
import { createHiveNativeBridge, type BridgeHostWindow } from '../../lib/bridge.js';
import { createHiveStore } from '../../lib/stores/hive.svelte.js';
import { createRightPanelStore, supportsRightSidebar } from '../../lib/stores/rightPanel.svelte.js';
import TaskDetailView from '../inspector/TaskDetailView.svelte';
import RightPanel from '../right-panel/RightPanel.svelte';
import Sidebar from './Sidebar.svelte';
import PromptTimeline from '../views/PromptTimeline.svelte';

const okJson = (data: unknown, status = 200) => new Response(JSON.stringify(data), { status, headers: { 'Content-Type': 'application/json' } });

describe('Shell Navigation, Mac WKWebView Bridge, and URL Hash Isolation Parity', () => {
  beforeEach(() => { document.body.innerHTML = ''; localStorage.clear(); resetStateEtag(); vi.restoreAllMocks(); window.history.replaceState(null, '', '/'); });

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

      // Render App while viewing #task=5385: ZERO stacked top bar or pre-selected chip above editor; footer shows project folder & TopBar back exits cleanly
      const rp = createRightPanelStore(localStorage);
      const host = document.createElement('div');
      document.body.appendChild(host);
      const app = mount(App, { target: host, props: { store: s1, rp, disablePolling: true } });
      flushSync();
      expect(host.querySelector('.dock-meta-row')).toBeNull();
      expect(host.querySelector('[data-composer-target-chip]')).toBeNull();
      expect(host.querySelector('[data-composer-folder="1"]')?.textContent?.trim()).toBe('alpha');

      // Clicking TopBar Back exits task detail to project list and updates URL hash to #project=alpha
      host.querySelector<HTMLButtonElement>('[data-topbar-back="1"]')!.click();
      flushSync();
      expect(s1.selectedTaskId).toBeNull();
      expect(s1.projectSlug).toBe('alpha');
      expect(window.location.hash).toBe('#project=alpha');

      // Decision task scopes composer target without auto-preselecting or stacking a top bar above the text box
      s1.openTask(5386);
      flushSync();
      expect(window.location.hash).toBe('#task=5386');
      expect(s1.composerTarget).toMatchObject({ kind: 'decision', taskId: 5386, project: 'Alpha' });
      expect(host.querySelector('.dock-meta-row')).toBeNull();
      expect(host.querySelector('[data-composer-target-chip]')).toBeNull();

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

  it('preserves last active tab and selected task per project across Settings round-trips and returns Back to owning project (never Home)', async () => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const m = String(input).match(/\/api\/tasks\/(\d+)\/outcome$/);
      if (m) return okJson({ id: Number(m[1]), title: `Task ${m[1]}`, project: 'alpha', status: 'done', outcome: 'Done' });
      return okJson({ ok: true, prompts: [] });
    });
    const store = createHiveStore(), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }, { slug: 'beta', name: 'Beta', path: '/tmp/beta' }],
      tasks: [
        { id: 1, title: 'Alpha done task', project: 'alpha', status: 'done', updated: 3000 },
        { id: 2, title: 'Alpha running task', project: 'alpha', status: 'working', updated: 2000 },
        { id: 3, title: 'Beta task', project: 'beta', status: 'open', updated: 4000 },
      ],
      subagents: [], approvals: [],
    });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    flushSync();

    // 1. Project Alpha -> Done tab -> Task #1 -> Settings -> click Alpha in Sidebar -> restores Done + Task #1
    host.querySelector<HTMLButtonElement>('[data-project-slug="alpha"]')!.click(); flushSync();
    expect(window.location.hash).toBe('#project=alpha');
    host.querySelector<HTMLButtonElement>('[data-project-tab="done"]')!.click(); flushSync();
    host.querySelector<HTMLButtonElement>('[data-task-row="1"]')!.click(); flushSync();
    expect(store.selectedTaskId).toBe(1);
    expect(store.projectTab).toBe('done');
    expect(window.location.hash).toBe('#task=1');

    store.openSettings('general'); flushSync();
    expect(store.route).toBe('settings');
    host.querySelector<HTMLButtonElement>('[data-project-slug="alpha"]')!.click(); flushSync();
    expect(store.route).toBe('project');
    expect(store.projectSlug).toBe('alpha');
    expect(store.projectTab).toBe('done');
    expect(store.selectedTaskId).toBe(1);

    // 2. Clicking already-active Alpha in Sidebar while inside Task #1 returns to Done list tab (NOT Prompts, NOT Home)
    host.querySelector<HTMLButtonElement>('[data-project-slug="alpha"]')!.click(); flushSync();
    expect(store.route).toBe('project');
    expect(store.projectTab).toBe('done');
    expect(store.selectedTaskId).toBeNull();

    // 3. In progress tab survives Settings round-trip with no task selected
    host.querySelector<HTMLButtonElement>('[data-project-tab="in_progress"]')!.click(); flushSync();
    store.openSettings('general'); flushSync();
    host.querySelector<HTMLButtonElement>('[data-project-slug="alpha"]')!.click(); flushSync();
    expect(store.projectTab).toBe('in_progress');
    expect(store.selectedTaskId).toBeNull();

    // 4. In-app TopBar Back button returns from Task #1 directly to Alpha Done tab (never Home)
    host.querySelector<HTMLButtonElement>('[data-project-tab="done"]')!.click(); flushSync();
    host.querySelector<HTMLButtonElement>('[data-task-row="1"]')!.click(); flushSync();
    expect(window.location.hash).toBe('#task=1');
    host.querySelector<HTMLButtonElement>('[data-topbar-back="1"]')!.click(); flushSync();
    expect(store.route).toBe('project');
    expect(store.projectSlug).toBe('alpha');
    expect(store.projectTab).toBe('done');
    expect(store.selectedTaskId).toBeNull();
    expect(window.location.hash).toBe('#project=alpha');

    // 5. Browser Back (popstate to #project=alpha) returns from Task #1 directly to Alpha Done tab (never Home)
    host.querySelector<HTMLButtonElement>('[data-task-row="1"]')!.click(); flushSync();
    expect(window.location.hash).toBe('#task=1');
    window.history.replaceState(null, '', '/#project=alpha');
    window.dispatchEvent(new PopStateEvent('popstate'));
    flushSync();
    expect(store.route).toBe('project');
    expect(store.projectSlug).toBe('alpha');
    expect(store.projectTab).toBe('done');
    expect(store.selectedTaskId).toBeNull();

    // 6. Opening Task #1 directly from Home and clicking TopBar Back returns to Alpha (never Home)
    store.route = 'home'; flushSync();
    store.openTask(1); flushSync();
    expect(store.projectSlug).toBe('alpha');
    host.querySelector<HTMLButtonElement>('[data-topbar-back="1"]')!.click(); flushSync();
    expect(store.route).toBe('project');
    expect(store.projectSlug).toBe('alpha');
    expect(store.projectTab).toBe('done');

    // 7. Dropping the remembered task cleanly falls back to Alpha's remembered tab without reopening the dropped task
    store.openTask(1); flushSync();
    store.openSettings('general'); flushSync();
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }, { slug: 'beta', name: 'Beta', path: '/tmp/beta' }],
      tasks: [
        { id: 1, title: 'Alpha done task', project: 'alpha', status: 'dropped', updated: 3000 },
        { id: 2, title: 'Alpha running task', project: 'alpha', status: 'working', updated: 2000 },
      ],
      subagents: [], approvals: [],
    });
    host.querySelector<HTMLButtonElement>('[data-project-slug="alpha"]')!.click(); flushSync();
    expect(store.projectTab).toBe('done');
    expect(store.selectedTaskId).toBeNull();

    unmount(app);
  });

  it('surfaces unfinished draft indicators across Sidebar project row, Tasks list row, and TopBar tabs/header and clears them immediately', async () => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async () => okJson({ ok: true, id: 10, title: 'Done draft task', project: 'alpha', status: 'done', outcome: 'Done', prompts: [] }));
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }, { slug: 'beta', name: 'Beta', path: '/tmp/beta' }],
      tasks: [
        { id: 10, title: 'Done draft task', project: 'alpha', status: 'done', updated: 3000 },
        { id: 11, title: 'Working clean task', project: 'alpha', status: 'working', updated: 2000 },
      ],
      subagents: [], approvals: [],
    });
    store.openProject('alpha', 'done');
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    flushSync();

    // Initially no draft indicators anywhere
    expect(host.querySelector('[data-row-draft="1"]')).toBeNull();
    expect(host.querySelector('[data-task-draft="10"]')).toBeNull();
    expect(host.querySelector('[data-tab-draft]')).toBeNull();

    // Whitespace/empty HTML draft does NOT trigger indicators
    localStorage.setItem('hive:composer:draft:task:10', JSON.stringify({ html: '<div><br></div>', quotes: [] }));
    window.dispatchEvent(new CustomEvent('hive:draft-change'));
    flushSync();
    expect(host.querySelector('[data-row-draft="1"]')).toBeNull();
    expect(host.querySelector('[data-task-draft="10"]')).toBeNull();
    expect(host.querySelector('[data-tab-draft]')).toBeNull();

    // Real task-reply draft triggers Sidebar alpha row, Done tab, and Task #10 row (not beta, not other tabs, not Task #11)
    localStorage.setItem('hive:composer:draft:task:10', JSON.stringify({ html: 'Half written reply', quotes: [] }));
    window.dispatchEvent(new CustomEvent('hive:draft-change'));
    flushSync();
    expect(host.querySelector('[data-project-slug="alpha"] [data-row-draft="1"]')).not.toBeNull();
    expect(host.querySelector('[data-project-slug="beta"] [data-row-draft="1"]')).toBeNull();
    expect(host.querySelector('[data-task-draft="10"]')).not.toBeNull();
    expect(host.querySelector('[data-tab-draft="done"]')).not.toBeNull();
    expect(host.querySelector('[data-tab-draft="prompts"]')).toBeNull();
    expect(host.querySelector('[data-tab-draft="in_progress"]')).toBeNull();
    expect(host.querySelector('[data-tab-draft="not_started"]')).toBeNull();

    // Opening Task #10 also shows quiet Draft indicator beside TopBar Back button without mutating Back button text
    host.querySelector<HTMLButtonElement>('[data-task-row="10"]')!.click(); flushSync();
    expect(host.querySelector('[data-topbar-back="1"]')?.textContent?.trim()).toBe('alpha');
    expect(host.querySelector('[data-topbar-draft="1"]')).not.toBeNull();

    // Clearing the composer draft removes all indicators immediately (both in Task Detail and after returning to Done list)
    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    ed.innerHTML = '';
    ed.dispatchEvent(new Event('input', { bubbles: true }));
    await Promise.resolve();
    flushSync();
    expect(host.querySelector('[data-topbar-draft="1"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-topbar-back="1"]')!.click(); flushSync();
    expect(host.querySelector('[data-project-slug="alpha"] [data-row-draft="1"]')).toBeNull();
    expect(host.querySelector('[data-task-draft="10"]')).toBeNull();
    expect(host.querySelector('[data-tab-draft]')).toBeNull();

    // Storage event updates task draft indicator on project list view and clears cleanly
    localStorage.setItem('hive:composer:draft:task:10', JSON.stringify({ html: 'Cross-tab reply', quotes: [] }));
    window.dispatchEvent(new StorageEvent('storage', { key: 'hive:composer:draft:task:10' }));
    flushSync();
    expect(host.querySelector('[data-task-draft="10"]')).not.toBeNull();
    expect(host.querySelector('[data-tab-draft="done"]')).not.toBeNull();
    localStorage.removeItem('hive:composer:draft:task:10');
    window.dispatchEvent(new StorageEvent('storage', { key: 'hive:composer:draft:task:10' }));
    flushSync();
    expect(host.querySelector('[data-task-draft="10"]')).toBeNull();
    expect(host.querySelector('[data-tab-draft="done"]')).toBeNull();

    // Project composer draft lights up Prompts tab and Sidebar row only
    localStorage.setItem('hive:composer:draft:project:alpha', JSON.stringify({ html: 'Project draft', quotes: [] }));
    window.dispatchEvent(new CustomEvent('hive:draft-change'));
    flushSync();
    expect(host.querySelector('[data-project-slug="alpha"] [data-row-draft="1"]')).not.toBeNull();
    expect(host.querySelector('[data-tab-draft="prompts"]')).not.toBeNull();
    expect(host.querySelector('[data-tab-draft="done"]')).toBeNull();

    unmount(app);
  });

  it('wires 1-click Bring back to Hive and Hand off to External actions to POST /api/sessions/:id/transfer', async () => {
    const calls: Array<{ url: string; body: string }> = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      calls.push({ url: String(input), body: String(init?.body ?? '') });
      return okJson({ ok: true, cli_command: 'hive wait-inbox demo', prompts: [] });
    });
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [{ id: 10, title: 'External task', project: 'alpha', status: 'working', updated: 3000 }],
      subagents: [], approvals: [],
    });
    store.openProject('alpha', 'prompts');
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    flushSync();

    // TopBar runtime popover
    host.querySelector<HTMLButtonElement>('[data-runtime-indicator]')!.click(); flushSync();
    host.querySelector<HTMLButtonElement>('[data-transfer-target="hive"]')!.click();
    await vi.waitFor(() => {
      expect(calls.some((c) => c.url === '/api/sessions/10/transfer' && c.body === JSON.stringify({ target: 'hive', resume: true }))).toBe(true);
    });
    host.querySelector<HTMLButtonElement>('[data-runtime-indicator]')!.click(); flushSync();
    host.querySelector<HTMLButtonElement>('[data-transfer-target="external"]')!.click();
    await vi.waitFor(() => {
      expect(calls.some((c) => c.url === '/api/sessions/10/transfer' && c.body === JSON.stringify({ target: 'external', harness: 'antigravity' }))).toBe(true);
    });

    // Sidebar context menu (running on Mac: shows status header, hides redundant Run Local on Mac, keeps Cloud VM / Hive / External)
    host.querySelector<HTMLElement>('[data-project-slug="alpha"]')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
    flushSync();
    expect(host.querySelector('[data-sb-ctx-status="1"]')?.textContent).toContain('Running on Mac');
    expect(host.querySelector('[data-sb-ctx="handoff-mac"]')).toBeNull();
    expect(host.querySelector('[data-sb-ctx="handoff-vm"]')).not.toBeNull();
    expect(host.querySelector('[data-sb-ctx="transfer-hive"]')).not.toBeNull();
    expect(host.querySelector('[data-sb-ctx="transfer-external"]')).not.toBeNull();
    expect(host.querySelector('[data-sb-ctx="park"]')?.textContent).toContain('Pause project');
    // Pause project immediately updates Sidebar row to show Paused and swaps menu button to Resume project
    host.querySelector<HTMLButtonElement>('[data-sb-ctx="park"]')!.click();
    flushSync();
    expect(host.querySelector('[data-project-slug="alpha"] [data-row-paused-lbl="1"]')?.textContent).toBe('Paused');
    unmount(app);
  });

  it('Pause project parks all open tasks in the project and Resume project restores them', async () => {
    const calls: string[] = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      calls.push(url);
      return okJson({ ok: true, prompts: [] });
    });
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [
        { id: 101, title: 'Working task', project: 'alpha', status: 'working', updated: 3000 },
        { id: 102, title: 'Needs task', project: 'alpha', status: 'needs', need: 'Approve?', updated: 2900 },
        { id: 103, title: 'Done task', project: 'alpha', status: 'done', updated: 2800 },
      ],
      subagents: [], approvals: [],
    });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    flushSync();

    host.querySelector<HTMLElement>('[data-project-slug="alpha"]')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
    flushSync();
    expect(host.querySelector('[data-sb-ctx="park"]')?.textContent).toContain('Pause project');
    host.querySelector<HTMLButtonElement>('[data-sb-ctx="park"]')!.click();
    flushSync();
    expect(host.querySelector('[data-project-slug="alpha"] [data-row-paused-lbl="1"]')?.textContent).toBe('Paused');
    expect(store.state.tasks.find((t) => t.id === 101)?.status).toBe('idle');
    expect(store.state.tasks.find((t) => t.id === 102)?.status).toBe('idle');
    expect(store.state.tasks.find((t) => t.id === 103)?.status).toBe('done');
    await vi.waitFor(() => {
      expect(calls).toContain('/api/tasks/101/park');
      expect(calls).toContain('/api/tasks/102/park');
    });
    expect(calls).not.toContain('/api/tasks/103/park');

    host.querySelector<HTMLElement>('[data-project-slug="alpha"]')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
    flushSync();
    expect(host.querySelector('[data-sb-ctx-status="1"]')?.textContent).toContain('(Paused)');
    expect(host.querySelector('[data-sb-ctx="resume"]')?.textContent).toContain('Resume project');
    host.querySelector<HTMLButtonElement>('[data-sb-ctx="resume"]')!.click();
    flushSync();
    expect(host.querySelector('[data-project-slug="alpha"] [data-row-paused-lbl="1"]')).toBeNull();
    await vi.waitFor(() => {
      expect(calls).toContain('/api/tasks/101/resume');
      expect(calls).toContain('/api/tasks/102/resume');
    });
    unmount(app);
  });

  it('scopes Resume project to tasks paused by Pause project and leaves older historical idle tasks untouched', async () => {
    const calls: string[] = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      calls.push(String(input));
      return okJson({ ok: true, prompts: [] });
    });
    localStorage.setItem('hive.paused_by_project.v1', JSON.stringify({ alpha: [103, 999] }));
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [
        { id: 100, title: 'Historical idle task', project: 'alpha', status: 'idle', progress: 'Parked for later.', updated: 1000 },
        { id: 101, title: 'Working task', project: 'alpha', status: 'working', updated: 3000 },
        { id: 102, title: 'Needs task', project: 'alpha', status: 'needs', need: 'Approve?', updated: 2900 },
        { id: 103, title: 'Done task', project: 'alpha', status: 'done', updated: 2800 },
      ],
      subagents: [], approvals: [],
    });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    flushSync();

    // Pause project pauses only the 2 active tasks and prunes stale/done IDs (103, 999) without recording historical idle #100
    host.querySelector<HTMLElement>('[data-project-slug="alpha"]')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-sb-ctx="park"]')!.click();
    flushSync();
    expect(JSON.parse(localStorage.getItem('hive.paused_by_project.v1') ?? '{}')).toEqual({ alpha: [101, 102] });
    await vi.waitFor(() => {
      expect(calls).toContain('/api/tasks/101/park');
      expect(calls).toContain('/api/tasks/102/park');
    });
    expect(calls).not.toContain('/api/tasks/100/park');

    // Resume project restores ONLY #101 and #102, leaves historical idle #100 untouched, and clears the stored record
    host.querySelector<HTMLElement>('[data-project-slug="alpha"]')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-sb-ctx="resume"]')!.click();
    flushSync();
    expect(store.state.tasks.find((t) => t.id === 100)?.status).toBe('idle');
    expect(store.state.tasks.find((t) => t.id === 101)?.status).toBe('open');
    expect(store.state.tasks.find((t) => t.id === 102)?.status).toBe('open');
    expect(store.state.tasks.find((t) => t.id === 103)?.status).toBe('done');
    expect(localStorage.getItem('hive.paused_by_project.v1')).toBeNull();
    await vi.waitFor(() => {
      expect(calls).toContain('/api/tasks/101/resume');
      expect(calls).toContain('/api/tasks/102/resume');
    });
    expect(calls).not.toContain('/api/tasks/100/resume');

    // With no recorded Pause project IDs, Resume project never resurrects historical idle tasks; only status === 'paused' falls back
    calls.length = 0;
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [
        { id: 100, title: 'Historical idle task', project: 'alpha', status: 'idle', progress: 'Parked for later.', updated: 1000 },
        { id: 104, title: 'Explicitly paused task', project: 'alpha', status: 'paused', updated: 3500 },
      ],
      subagents: [], approvals: [],
    });
    await store.resumeProjectAction('alpha');
    expect(store.state.tasks.find((t) => t.id === 100)?.status).toBe('idle');
    expect(store.state.tasks.find((t) => t.id === 104)?.status).toBe('open');
    expect(calls).toContain('/api/tasks/104/resume');
    expect(calls).not.toContain('/api/tasks/100/resume');

    unmount(app);
  });

  it('clears Needs input badges immediately on clarification submit before refresh completes', async () => {
    let resolveClarify!: (res: Response) => void;
    vi.spyOn(globalThis, 'fetch').mockImplementation((input) => {
      const url = String(input);
      if (url === '/api/tasks/201/clarify') {
        return new Promise<Response>((res) => { resolveClarify = res; });
      }
      if (url === '/api/tasks/201/outcome') return Promise.resolve(okJson({ id: 201, title: 'Clarify task', project: 'alpha', status: 'needs', outcome: '', need: 'What next?' }));
      return Promise.resolve(okJson({ ok: true, prompts: [] }));
    });
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [{ id: 201, title: 'Clarify task', project: 'alpha', status: 'needs', need: 'What next?', updated: 3000 }],
      subagents: [], approvals: [],
    });
    store.openTask(201);
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    flushSync();
    expect(store.projectWaitingBySlug.alpha).toBe(1);
    expect(host.querySelector('[data-project-slug="alpha"] [data-row-wait]')?.textContent).toBe('1');
    const inp = host.querySelector<HTMLInputElement>('[data-clarify-custom-input="1"]')!;
    inp.value = 'Proceed carefully'; inp.dispatchEvent(new Event('input', { bubbles: true }));
    host.querySelector<HTMLButtonElement>('[data-clarify-custom-submit="1"]')!.click();
    flushSync();
    expect(store.projectWaitingBySlug.alpha).toBe(0);
    expect(store.homeWaitingCount).toBe(0);
    expect(host.querySelector('[data-project-slug="alpha"] [data-row-wait]')).toBeNull();
    resolveClarify(okJson({ ok: true }));
    await Promise.resolve();
    unmount(app);
  });

  it('opens full task list for standalone session with unread done items and returns Back to session instead of Home', async () => {
    const calls: Array<{ url: string; body: string }> = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      calls.push({ url: String(input), body: String(init?.body ?? '') });
      return okJson({ ok: true, id: 5818, title: 'Point user to billing UI', status: 'done', outcome: 'Found it.', prompts: [] });
    });
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [
        { id: 5818, agent_id: 77, session_title: 'How to find', title: 'Point user to billing UI', status: 'done', completed_at: 5000, updated: 5000, reviewed_at: 0 },
        { id: 5817, agent_id: 77, session_title: 'How to find', title: 'Check GCP credits', status: 'done', completed_at: 4000, updated: 4000, reviewed_at: 0 },
        { id: 5816, agent_id: 77, session_title: 'How to find', title: 'Locate AI Studio dashboard', status: 'done', completed_at: 3000, updated: 3000, reviewed_at: 0 },
        { id: 5815, agent_id: 77, session_title: 'How to find', title: 'Verify tier limits', status: 'done', completed_at: 2000, updated: 2000, reviewed_at: 0 },
        { id: 5814, agent_id: 77, session_title: 'How to find', title: 'Initial question', status: 'done', completed_at: 1000, updated: 1000, reviewed_at: 1500 },
        { id: 9001, project: 'alpha', title: 'Project done unread', status: 'done', completed_at: 6000, updated: 6000, reviewed_at: 0 },
      ],
      subagents: [], approvals: [],
    });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } });
    flushSync();

    host.querySelector<HTMLButtonElement>('[data-sidebar-seg="sessions"]')!.click(); flushSync();
    expect(host.querySelector('[data-session-key="a:77"] [data-row-unread]')?.textContent).toBe('4');
    host.querySelector<HTMLButtonElement>('[data-session-key="a:77"]')!.click(); flushSync();

    expect(store.route).toBe('project');
    expect(store.selectedTaskId).toBeNull();
    expect(store.projectTab).toBe('done');
    expect(host.querySelector('[data-project-tab="prompts"]')).toBeNull();
    expect(host.querySelectorAll('[data-task-row]').length).toBe(5);
    expect(host.querySelectorAll('[data-task-unread="1"]').length).toBe(4);

    // Clicking into one task shows "< How to find" and returns back to the session list (NOT Home)
    host.querySelector<HTMLButtonElement>('[data-task-row="5818"]')!.click(); flushSync();
    expect(store.selectedTaskId).toBe(5818);
    const backBtn = host.querySelector<HTMLButtonElement>('[data-topbar-back="1"]')!;
    expect(backBtn.textContent?.trim()).toBe('How to find');
    backBtn.click(); flushSync();
    expect(store.route).toBe('project');
    expect(store.selectedTaskId).toBeNull();
    expect(store.selectedSessionKey).toBe('a:77');
    expect(host.querySelectorAll('[data-task-row]').length).toBe(5);

    // Mark all read scopes strictly to this standalone session (agent_id=77), leaving project alpha unread intact
    host.querySelector<HTMLButtonElement>('[data-topbar-mark-all-read="1"]')!.click(); flushSync();
    expect(store.state.tasks.find((t) => t.id === 9001)?.reviewed_at).toBe(0);
    await vi.waitFor(() => {
      expect(calls.some((c) => c.url === '/api/tasks/mark-all-read' && c.body === JSON.stringify({ agent_id: 77 }))).toBe(true);
    });
    unmount(app);
  });

  it('supports instant cached task open with ETag 304 revalidation and aborts superseded outcome fetches', async () => {
    const reqs: Array<{ url: string; inm: string | null; signal?: AbortSignal | null }> = [];
    let abortCount = 0;
    let resolveSlow!: (r: Response) => void;
    vi.spyOn(globalThis, 'fetch').mockImplementation((input, init) => {
      const url = String(input);
      const headers = new Headers(init?.headers);
      const signal = init?.signal ?? null;
      reqs.push({ url, inm: headers.get('If-None-Match'), signal });
      if (url === '/api/tasks/10/outcome') {
        if (headers.get('If-None-Match') === '"etag-10"') return Promise.resolve(new Response(null, { status: 304 }));
        return Promise.resolve(new Response(JSON.stringify({ id: 10, title: 'Cached task', project: 'alpha', status: 'done', outcome: 'Instant cached body' }), { status: 200, headers: { 'Content-Type': 'application/json', ETag: '"etag-10"' } }));
      }
      if (url === '/api/tasks/11/outcome') {
        return new Promise<Response>((resolve, reject) => {
          resolveSlow = resolve;
          signal?.addEventListener('abort', () => { abortCount += 1; reject(new DOMException('Aborted', 'AbortError')); });
        });
      }
      if (url === '/api/tasks/12/outcome') return Promise.resolve(okJson({ id: 12, title: 'Next task', project: 'alpha', status: 'done', outcome: 'Fresh 12' }));
      return Promise.resolve(okJson({ ok: true, prompts: [] }));
    });

    const direct1 = await fetchTaskOutcome(10);
    expect('notModified' in direct1 && direct1.notModified).toBe(false);
    const direct304 = await fetchTaskOutcome(10);
    expect(direct304).toEqual({ notModified: true });
    expect(reqs[1]?.inm).toBe('"etag-10"');

    resetStateEtag();
    reqs.length = 0;
    const store = createHiveStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha' }, { slug: 'beta', name: 'Beta' }],
      tasks: [
        { id: 10, title: 'Cached task', project: 'alpha', status: 'done', updated: 3000 },
        { id: 11, title: 'Slow task', project: 'alpha', status: 'done', updated: 2900 },
        { id: 12, title: 'Next task', project: 'alpha', status: 'done', updated: 2800 },
      ],
      subagents: [], approvals: [],
    });

    store.openTask(10);
    await vi.waitFor(() => { expect(store.getOutcome(10)?.outcome).toBe('Instant cached body'); });
    expect(reqs.find((r) => r.url === '/api/tasks/10/outcome')?.inm).toBeNull();

    // Re-opening task 10 renders cached outcome immediately (loading=false) and revalidates via If-None-Match -> 304
    store.closeTaskDetail();
    store.openTask(10);
    expect(store.getOutcome(10)?.outcome).toBe('Instant cached body');
    expect(store.isOutcomeLoading(10)).toBe(false);
    await vi.waitFor(() => { expect(reqs.filter((r) => r.url === '/api/tasks/10/outcome')).toHaveLength(2); });
    expect(reqs.filter((r) => r.url === '/api/tasks/10/outcome')[1]?.inm).toBe('"etag-10"');
    expect(store.getOutcome(10)?.outcome).toBe('Instant cached body');

    // Switching from slow task 11 to task 12 aborts task 11 immediately and clears loading[11]
    store.openTask(11);
    expect(store.isOutcomeLoading(11)).toBe(true);
    store.openTask(12);
    expect(abortCount).toBe(1);
    expect(store.isOutcomeLoading(11)).toBe(false);
    await vi.waitFor(() => { expect(store.getOutcome(12)?.outcome).toBe('Fresh 12'); });
    resolveSlow(okJson({ id: 11, title: 'Late', outcome: 'Should be ignored' }));
    await Promise.resolve();
    expect(store.getOutcome(11)).toBeNull();
  });

  it('backs off timeline retries on failure for 12s during polling while allowing explicit navigation immediately', async () => {
    vi.useFakeTimers();
    try {
      let tlCalls = 0, shouldFail = true;
      vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
        const url = String(input);
        if (url.startsWith('/api/state')) return new Response(null, { status: 304 });
        if (url.includes('/api/projects/alpha/timeline')) {
          tlCalls += 1;
          if (shouldFail) return okJson({ error: 'boom' }, 500);
          return okJson({ prompts: [{ id: 'p1', at: 1000, text: 'Recovered', tasks: [] }] });
        }
        return okJson({ ok: true });
      });
      const store = createHiveStore(localStorage);
      store.setStateForTest({ projects: [{ slug: 'alpha', name: 'Alpha' }], tasks: [], subagents: [], approvals: [] });
      store.openProject('alpha', 'prompts');
      await vi.advanceTimersByTimeAsync(10);
      expect(tlCalls).toBe(1);

      // 4s and 8s poll ticks do NOT hammer failing timeline
      await vi.advanceTimersByTimeAsync(4000);
      await store.refreshState(false);
      await vi.advanceTimersByTimeAsync(4000);
      await store.refreshState(false);
      expect(tlCalls).toBe(1);

      // After 12s backoff window passes, poll retries automatically and clears backoff on success
      shouldFail = false;
      await vi.advanceTimersByTimeAsync(4500);
      await store.refreshState(false);
      await vi.advanceTimersByTimeAsync(10);
      expect(tlCalls).toBe(2);
      expect(store.getTimeline('alpha')[0]?.text).toBe('Recovered');

      // Explicit navigation still loads immediately even right after failure
      shouldFail = true;
      store.openProject('alpha', 'prompts');
      await vi.advanceTimersByTimeAsync(10);
      expect(tlCalls).toBe(3);
      await vi.advanceTimersByTimeAsync(1000);
      store.openProject('alpha', 'prompts');
      await vi.advanceTimersByTimeAsync(10);
      expect(tlCalls).toBe(4);
    } finally { vi.useRealTimers(); }
  });

  it('lands on project view when switching projects or from Home (preserving tab) and pushes history on openSettings/route changes', () => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async () => okJson({ ok: true, id: 1, title: 'Alpha Task', project: 'alpha', status: 'done', outcome: 'Done', prompts: [] }));
    const pushSpy = vi.spyOn(window.history, 'pushState');
    const store = createHiveStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha' }, { slug: 'beta', name: 'Beta' }],
      tasks: [
        { id: 1, title: 'Alpha Task', project: 'alpha', status: 'done', updated: 3000 },
        { id: 2, title: 'Beta Task', project: 'beta', status: 'open', updated: 2000 },
      ],
      subagents: [], approvals: [],
    });

    store.openProject('alpha', 'done');
    store.openTask(1);
    expect(window.location.hash).toBe('#task=1');

    // Switching to beta then clicking alpha again lands on alpha's Done tab (NOT trapped on old Task #1)
    store.openProject('beta');
    expect(store.projectSlug).toBe('beta');
    expect(store.selectedTaskId).toBeNull();
    store.openProject('alpha');
    expect(store.projectSlug).toBe('alpha');
    expect(store.projectTab).toBe('done');
    expect(store.selectedTaskId).toBeNull();
    expect(window.location.hash).toBe('#project=alpha');

    // Going to Home then clicking alpha lands on alpha's Done tab (not trapped on Task #1)
    store.openTask(1);
    pushSpy.mockClear();
    store.route = 'home';
    expect(pushSpy).toHaveBeenCalledTimes(1);
    expect(window.location.hash).toBe('');
    store.openProject('alpha');
    expect(store.projectTab).toBe('done');
    expect(store.selectedTaskId).toBeNull();

    // openSettings pushes history entry so Back returns to #task=1, and clicking alpha from Settings still restores Task #1
    store.openTask(1);
    pushSpy.mockClear();
    store.openSettings('general');
    expect(pushSpy).toHaveBeenCalledTimes(1);
    expect(window.location.hash).toBe('');
    store.openProject('alpha');
    expect(store.projectTab).toBe('done');
    expect(store.selectedTaskId).toBe(1);
  });

  it('allows opening Right Panel on standalone sessions and loading tasks without firing bogus /api/projects// requests', async () => {
    const calls: string[] = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input); calls.push(url);
      return okJson({ ok: true, id: 700, title: 'Loading task', status: 'done', outcome: 'Done', prompts: [] });
    });
    expect(supportsRightSidebar('project', '')).toBe(true);
    expect(supportsRightSidebar('home', '')).toBe(false);

    const mockWin: BridgeHostWindow = { __hiveNativePlatform: 'web' };
    const bridge = createHiveNativeBridge(mockWin);
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [{ slug: 'alpha', name: 'Alpha', path: '/tmp/alpha' }],
      tasks: [{ id: 5818, agent_id: 77, session_title: 'Standalone chat', title: 'Chat item', status: 'done', updated: 5000 }],
      subagents: [], approvals: [],
    });
    store.openSession('a:77');
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, nativeBridge: bridge, disablePolling: true } });
    flushSync();

    const toggle = host.querySelector<HTMLButtonElement>('[data-toggle-right-panel="1"]');
    expect(toggle).not.toBeNull();
    toggle!.click(); flushSync();
    expect(host.querySelector('[data-right-panel]')).not.toBeNull();

    // Launch Files & Terminal in standalone session -> zero bogus /api/projects// requests
    host.querySelector<HTMLButtonElement>('[data-launcher-item="files"]')!.click(); flushSync();
    expect(host.textContent).toContain('Assign a project folder to browse files.');
    host.querySelector<HTMLButtonElement>('[data-rp-new-tab="1"]')!.click(); flushSync();
    host.querySelector<HTMLButtonElement>('[data-launcher-item="terminal"]')!.click(); flushSync();
    const form = host.querySelector<HTMLFormElement>('[data-rp-terminal="1"] form')!;
    const inp = form.querySelector<HTMLInputElement>('input')!;
    inp.value = 'ls'; inp.dispatchEvent(new Event('input', { bubbles: true }));
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    flushSync();
    expect(host.textContent).toContain('Assign a project folder to run terminal commands.');
    expect(calls.some((u) => u.includes('/api/projects//'))).toBe(false);

    // Keyboard shortcut and nav:open toggleRightPanel both work on a loading task with empty projectSlug
    mockWin.__hiveNativeEvent?.('nav:open', { route: 'toggleRightPanel' }); flushSync();
    expect(host.querySelector('[data-right-panel]')).toBeNull();
    store.openTask(700, { title: 'Loading task' }); flushSync();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: '\\', code: 'Backslash', metaKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(host.querySelector('[data-right-panel]')).not.toBeNull();
    unmount(app);
  });

  it('guards all 4 {#each} lists against duplicate server keys without throwing each_key_duplicate', () => {
    const h1 = document.createElement('div'); document.body.appendChild(h1);
    const c1 = mount(Sidebar, {
      target: h1,
      props: {
        route: 'home', projectSlug: '', projects: [{ slug: 'Alpha', name: 'Alpha 1' }, { slug: 'alpha', name: 'Alpha dup' }],
        tasks: [], devMode: false, onhome: vi.fn(), onproject: vi.fn(), onaddons: vi.fn(), onsettings: vi.fn(),
      },
    });
    flushSync();
    expect(h1.querySelectorAll('[data-project-slug]')).toHaveLength(1);
    unmount(c1);

    const h2 = document.createElement('div'); document.body.appendChild(h2);
    const c2 = mount(PromptTimeline, {
      target: h2,
      props: {
        projectSlug: 'alpha', prompts: [{ id: 'p1', at: 1000, text: 'Hello', tasks: [{ id: 5, title: 'Dup A', status: 'done' }, { id: 5, title: 'Dup B', status: 'done' }] }],
        tasks: [{ id: 5, title: 'Dup A', status: 'done' }], now: 2000, onopentask: vi.fn(), onopenfile: vi.fn(), oncontextmenu: vi.fn(),
      },
    });
    flushSync();
    expect(h2.querySelectorAll('[data-task-row="5"]')).toHaveLength(1);
    unmount(c2);

    const h3 = document.createElement('div'); document.body.appendChild(h3);
    const c3 = mount(TaskDetailView, {
      target: h3,
      props: {
        task: { id: 9, title: 'Controls test', status: 'done' },
        outcome: { id: 9, title: 'Controls test', status: 'done', outcome: 'Ok', setting_controls: [{ key: 'theme', title: 'One', target_value: 'dark' }, { key: 'theme', title: 'Two', target_value: 'dark' }] },
        devMode: false, now: 2000, onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn(),
      },
    });
    flushSync();
    h3.querySelector<HTMLButtonElement>('[data-setting-controls-toggle="1"]')!.click(); flushSync();
    expect(h3.querySelectorAll('[data-setting-control="theme"]')).toHaveLength(2);
    unmount(c3);

    const h4 = document.createElement('div'); document.body.appendChild(h4);
    const c4 = mount(RightPanel, {
      target: h4,
      props: {
        projectSlug: 'alpha',
        panel: { open: true, tabs: [{ id: 'files-1', kind: 'files', title: 'Files' }], activeTabId: 'files-1', width: 420, fullscreen: false },
        subagents: [], devMode: false,
        initialFiles: [
          { path: 'src/dup.ts', name: 'dup.ts', git_status: 'M', added: 1, removed: 0 },
          { path: 'src/dup.ts', name: 'dup.ts', git_status: 'M', added: 2, removed: 0 },
        ],
        onnewtab: vi.fn(), onactivate: vi.fn(), onclose: vi.fn(), onresize: vi.fn(), onlaunch: vi.fn(), onopenfile: vi.fn(), onfocussubagent: vi.fn(), onquote: vi.fn(),
      },
    });
    flushSync();
    expect(h4.querySelectorAll('[data-rp-changed-files="1"] [data-file-entry="src/dup.ts"]')).toHaveLength(1);
    unmount(c4);
  });

  it('deduplicates duplicate InfluenceDrawer rows, TaskDetail visuals/revs, ActivityTimeline steps, and ProjectView tasks', () => {
    const h1 = document.createElement('div'); document.body.appendChild(h1);
    const c1 = mount(TaskDetailView, {
      target: h1,
      props: {
        task: { id: 5760, title: 'Influence dup test', status: 'done' },
        outcome: {
          id: 5760, title: 'Influence dup test', status: 'done',
          outcome: '![a](/api/files/1.png)\n![b](/api/files/1.png)',
          influences: [
            { kind: 'rule', id: 554, title: 'Rule 554', scope: 'Global', default_action: 'skip', changed_to: 'apply' },
            { kind: 'rule', id: 554, title: 'Rule 554 dup', scope: 'Global', default_action: 'skip', changed_to: 'apply' },
          ],
          steps: [
            { id: 'dup-step', who: 'command', text: 'echo 1' },
            { id: 'dup-step', who: 'command', text: 'echo 2' },
          ],
          outcome_history: [
            { id: 10, rev: 1, at: 1000, status: 'done', outcome: 'Rev A' },
            { id: 10, rev: 2, at: 1500, status: 'done', outcome: 'Rev B' },
          ],
        },
        devMode: false, now: 2000, onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn(),
      },
    });
    flushSync();
    h1.querySelector<HTMLButtonElement>('[data-influence-chip="1"]')!.click(); flushSync();
    expect(h1.querySelectorAll('[data-influence-item="rule:554"]')).toHaveLength(1);
    h1.querySelector<HTMLButtonElement>('[data-earlier-updates-toggle="1"]')!.click(); flushSync();
    expect(h1.querySelectorAll('[data-earlier-rev]')).toHaveLength(2);
    h1.querySelector<HTMLButtonElement>('[data-activity-toggle="1"]')!.click(); flushSync();
    expect(h1.querySelectorAll('[data-step-id="dup-step"]')).toHaveLength(1);
    unmount(c1);
  });

  it('isolates render errors inside App svelte:boundary and recovers cleanly on Back and next Done task', async () => {
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    const bridge = createHiveNativeBridge({ __hiveNativePlatform: 'mac' });
    const errorLogs: unknown[] = [];
    const w = window as unknown as { webkit?: { messageHandlers?: { hiveErrorLog?: { postMessage: (v: unknown) => void } } } };
    const prevWebkit = w.webkit;
    w.webkit = { messageHandlers: { hiveErrorLog: { postMessage: (v) => errorLogs.push(v) } } };
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const badTask = { id: 9001, project: 'hive', title: 'Corrupt outcome task', status: 'done' as const, updated: 3000, completed_at: 3000, reviewed_at: 3000 };
    const goodTask = { id: 9002, project: 'hive', title: 'Healthy Done task', status: 'done' as const, updated: 2000, completed_at: 2000, reviewed_at: 2000 };
    const safePrompts = Array.from({ length: 40 }, (_, i) => ({ id: `p-${i}`, at: 1000 + i, text: `Prompt ${i}`, tasks: [] }));
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const u = String(input);
      if (u.includes('/timeline')) return new Response(JSON.stringify({ project: 'hive', prompts: safePrompts, has_more: true }), { status: 200, headers: { 'Content-Type': 'application/json' } });
      if (u.includes('/9001/outcome')) return new Response(JSON.stringify({ id: 9001, title: 'Corrupt outcome task', status: 'done', outcome: 'ok', steps: [{ id: 's1', get who() { return 'command'; } }] }), { status: 200, headers: { 'Content-Type': 'application/json' } });
      if (u.includes('/9002/outcome')) return new Response(JSON.stringify({ id: 9002, title: 'Healthy Done task', status: 'done', outcome: 'All good.' }), { status: 200, headers: { 'Content-Type': 'application/json' } });
      if (u.includes('/review')) return new Response(JSON.stringify({ ok: true, reviewed_at: 9999 }), { status: 200, headers: { 'Content-Type': 'application/json' } });
      return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { 'Content-Type': 'application/json' } });
    }));
    store.setStateForTest({ projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive' }], tasks: [goodTask, badTask], subagents: [], approvals: [] });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, nativeBridge: bridge, disablePolling: true } });
    try {
      flushSync();
      store.openProject('hive', 'prompts'); flushSync();
      await Promise.resolve(); await Promise.resolve(); flushSync();
      store.projectTab = 'done'; flushSync();
      vi.spyOn(store, 'getOutcome').mockImplementation((tid) => { if (tid === 9001) throw new Error('Simulated render boom'); return null; });
      store.openTask(9001); flushSync();
      expect(host.querySelector('[data-error-boundary="workspace"]')).not.toBeNull();
      expect(host.textContent).toContain('Simulated render boom');
      expect(errorLogs.length).toBeGreaterThan(0);
      host.querySelector<HTMLButtonElement>('[data-boundary-back="1"]')!.click(); flushSync();
      expect(host.querySelector('[data-error-boundary="workspace"]')).toBeNull();
      store.openTask(9002); flushSync();
      expect(host.querySelector('[data-task-detail="9002"]')).not.toBeNull();
    } finally {
      w.webkit = prevWebkit;
      unmount(app);
    }
  });

  it('archives a single task from TaskContextMenu and TaskDetailView back to the project tab without dropping siblings', async () => {
    const calls: Array<{ url: string; method: string }> = [];
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ url: String(input), method: init?.method || 'GET' });
      return okJson({ ok: true, archived: true, projects: [], tasks: [], subagents: [], approvals: [], nodes: [] });
    }));
    const store = createHiveStore(localStorage), rp = createRightPanelStore(localStorage);
    const bridge = createHiveNativeBridge({ __hiveNativePlatform: 'mac' });
    store.setStateForTest({
      projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive' }],
      tasks: [
        { id: 101, agent_id: 5, project: 'hive', title: 'Keep sibling', status: 'done', updated: 2000, completed_at: 2000, reviewed_at: 2000 },
        { id: 102, agent_id: 5, project: 'hive', title: 'Archive me', status: 'done', updated: 3000, completed_at: 3000, reviewed_at: 3000 },
      ],
      subagents: [], approvals: [],
    });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, nativeBridge: bridge, disablePolling: true } });
    try {
      store.openProject('hive', 'done'); flushSync();
      // Open context menu on #102 and click Archive task
      host.querySelector<HTMLElement>('[data-task-row="102"]')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
      flushSync();
      host.querySelector<HTMLButtonElement>('[data-action="archive-task"]')!.click();
      await Promise.resolve(); flushSync();
      expect(calls.some((c) => c.url === '/api/tasks/102/archive' && c.method === 'POST')).toBe(true);
      expect(store.projectTasks.map((t) => t.id)).toEqual([101]);

      // Open #101 detail and click Archive -> returns to hive Done tab (not Home)
      store.openTask(101); flushSync();
      host.querySelector<HTMLButtonElement>('[data-archive-task="1"]')!.click();
      await Promise.resolve(); flushSync();
      expect(calls.some((c) => c.url === '/api/tasks/101/archive' && c.method === 'POST')).toBe(true);
      expect(store.route).toBe('project');
      expect(store.projectSlug).toBe('hive');
      expect(store.projectTab).toBe('done');
      expect(store.selectedTaskId).toBeNull();
      expect(store.projectTasks).toHaveLength(0);
    } finally {
      unmount(app);
    }
  });
});
