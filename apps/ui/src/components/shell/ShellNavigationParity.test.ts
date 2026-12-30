import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { resetStateEtag } from '../../lib/api/client.js';
import { createHiveNativeBridge, type BridgeHostWindow } from '../../lib/bridge.js';
import { createHiveStore } from '../../lib/stores/hive.svelte.js';
import { createRightPanelStore } from '../../lib/stores/rightPanel.svelte.js';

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
});
