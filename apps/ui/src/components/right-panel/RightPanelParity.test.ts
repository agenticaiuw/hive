import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { hiveNative } from '../../lib/bridge.js';
import { createHiveStore } from '../../lib/stores/hive.svelte.js';
import { createRightPanelStore } from '../../lib/stores/rightPanel.svelte.js';
import TaskDetailView from '../inspector/TaskDetailView.svelte';
import RightPanel from './RightPanel.svelte';

const okJson = (data: unknown = { ok: true }) => new Response(JSON.stringify(data), { status: 200, headers: { 'Content-Type': 'application/json' } });

describe('Wave 3 Part B: RightPanel, CommandSearch, App AddonsView & TTS parity', () => {
  beforeEach(() => { document.body.innerHTML = ''; localStorage.clear(); vi.restoreAllMocks(); });

  it('combines live Subagents + View more in New Tab, opens individual subagent tab with Back/actions/3s auto-poll and zero SubagentWaitingReplyBar', async () => {
    vi.useFakeTimers();
    try {
      const calls: string[] = [];
      let pollN = 0;
      const mockState = {
        projects: [{ slug: 'alpha', name: 'Alpha' }],
        tasks: [{ id: 77, title: 'Live task', project: 'alpha', status: 'working', updated: 2000 }, { id: 88, title: 'Waiting task', project: 'alpha', status: 'needs', updated: 1900 }],
        subagents: [
          { id: 'sub-live', task_id: 77, name: 'Build Runner', status: 'working' },
          { id: 'sub-wait', task_id: 88, name: 'Approval Bot', status: 'needs', human_required: true },
          { id: 'sub-done', task_id: 99, name: 'Past Worker', status: 'done' },
        ],
        approvals: [],
      };
      vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
        const url = String(input); calls.push(url);
        if (url.startsWith('/api/state')) return okJson(mockState);
        if (url.includes('/api/tasks/77/subagent/sub-live')) {
          pollN++;
          return okJson({ log: [{ id: pollN, at: 1000 + pollN, who: 'command', text: `$ step-${pollN}\nok` }], cursor: pollN });
        }
        return okJson({ ok: true, prompts: [] });
      });

      const store = createHiveStore(), rp = createRightPanelStore(localStorage);
      store.setStateForTest(mockState);
      store.openProject('alpha'); rp.setOpen('alpha', true);
      const host = document.createElement('div'); document.body.appendChild(host);
      const app = mount(App, { target: host, props: { store, rp, disablePolling: true } }); flushSync();

      const launcher = host.querySelector('[data-rp-launcher="1"]')!;
      expect(launcher.textContent).not.toContain('New Tab');
      expect(launcher.querySelector('[data-newtab-subagent="sub-live"]')?.textContent).toContain('Build Runner');
      expect(launcher.querySelector('[data-newtab-subagent="sub-wait"]')?.textContent).toContain('Approval Bot');
      expect(launcher.querySelector('[data-newtab-subagent="sub-done"]')).toBeNull();
      expect(launcher.querySelector('[data-rp-subagents-more="1"]')?.textContent).toContain('View more (1)');

      // Launch live subagent from New Tab -> individual subagent tab + Back button + 3s auto-poll + composer focus
      launcher.querySelector<HTMLButtonElement>('[data-newtab-subagent="sub-live"]')!.click(); flushSync();
      await vi.advanceTimersByTimeAsync(10); flushSync();
      expect(rp.getState('alpha').tabs[0]?.kind).toBe('subagent');
      expect(host.querySelector('[data-rp-subagent="sub-live"]')).not.toBeNull();
      expect(host.querySelector('[data-rp-back-new-tab="1"]')).not.toBeNull();
      expect(store.focusedSubagent?.id).toBe('sub-live');
      expect(host.querySelector('[data-subagent-waiting-reply-bar]')).toBeNull();
      expect(pollN).toBe(1);
      await vi.advanceTimersByTimeAsync(3100); flushSync();
      expect(pollN).toBeGreaterThanOrEqual(2);

      // Back returns to New Tab; click waiting subagent -> Open task, Retry, Dismiss
      host.querySelector<HTMLButtonElement>('[data-rp-back-new-tab="1"]')!.click(); flushSync();
      expect(host.querySelector('[data-rp-launcher="1"]')).not.toBeNull();
      host.querySelector<HTMLButtonElement>('[data-newtab-subagent="sub-wait"]')!.click(); flushSync();
      expect(host.querySelector('[data-sub-open-task="88"]')).not.toBeNull();
      expect(host.querySelector('[data-sub-retry="88"]')).not.toBeNull();
      expect(host.querySelector('[data-sub-dismiss="88"]')).not.toBeNull();
      host.querySelector<HTMLButtonElement>('[data-sub-retry="88"]')!.click();
      await vi.advanceTimersByTimeAsync(10);
      expect(calls).toContain('/api/tasks/88/resume');
      host.querySelector<HTMLButtonElement>('[data-sub-open-task="88"]')!.click(); flushSync();
      expect(store.selectedTaskId).toBe(88);
      host.querySelector<HTMLButtonElement>('[data-sub-dismiss="88"]')!.click();
      await vi.advanceTimersByTimeAsync(10);
      expect(calls).toContain('/api/tasks/88/drop');
      unmount(app);
    } finally { vi.useRealTimers(); }
  });

  it('renders Files collapsible compacted folder tree, Changed since last commit, single search input + Cmd+P, Browser empty default/chips/errors, and Fullscreen + Esc', async () => {
    const extSpy = vi.spyOn(hiveNative.fs, 'openExternal').mockResolvedValue();
    const openedFiles: Array<{ path: string; diff?: string }> = [];
    const quotes: unknown[] = [];
    const rp = createRightPanelStore(localStorage);
    rp.openFiles('alpha');

    const files = [
      { path: 'a/b/c/deep.ts', name: 'deep.ts', git_status: 'modified', added: 5, removed: 2 },
      { path: 'a/b/c/other.ts', name: 'other.ts' },
      { path: 'docs/readme.md', name: 'readme.md' },
    ];
    const host = document.createElement('div'); document.body.appendChild(host);
    let state = rp.getState('alpha');
    const mountPanel = () => mount(RightPanel, {
      target: host,
      props: {
        projectSlug: 'alpha', panel: state, subagents: [], devMode: false, initialFiles: files,
        tasks: [{ id: 1, title: 'Preview', status: 'done', outcome: 'Preview at https://demo.example.com/app' }],
        fullscreen: state.fullscreen,
        onnewtab: () => { rp.openNewTab('alpha'); }, onactivate: (id: string) => { rp.activateTab('alpha', id); }, onclose: (id: string) => { rp.closeTab('alpha', id); },
        onresize: vi.fn(), onlaunch: (k: 'files' | 'terminal' | 'browser' | 'subagents') => { if (k === 'files') rp.openFiles('alpha', true); },
        onopenfile: (o: { path: string; diff?: string }) => openedFiles.push(o), onfocussubagent: vi.fn(), onquote: (q: unknown) => quotes.push(q),
        ontogglefullscreen: () => { rp.toggleFullscreen('alpha'); state = rp.getState('alpha'); },
        onupdatebrowser: (tid: string, patch: { url?: string; title?: string }) => { rp.updateBrowserTab('alpha', tid, patch); state = rp.getState('alpha'); },
      },
    });
    const p1 = mountPanel(); flushSync();

    // Changed since last commit + compacted folder tree a/b/c + single search input + Cmd+P focus
    expect(host.querySelector('[data-rp-changed-files="1"]')?.textContent).toContain('Changed since last commit');
    expect(host.querySelector('[data-rp-changed-files="1"]')?.textContent).toContain('+5');
    expect(host.querySelector('[data-rp-changed-files="1"]')?.textContent).toContain('-2');
    expect(host.querySelectorAll('[data-rp-files="1"] input[type="search"]').length).toBe(1);
    const compactedFolder = host.querySelector<HTMLButtonElement>('[data-tree-folder="a/b/c"]')!;
    expect(compactedFolder.textContent).toContain('a/b/c');
    expect(compactedFolder.getAttribute('aria-expanded')).toBe('false');
    compactedFolder.click(); flushSync();
    expect(compactedFolder.getAttribute('aria-expanded')).toBe('true');
    expect(host.querySelector('[data-tree-file="a/b/c/deep.ts"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-rp-changed-files="1"] [data-file-entry="a/b/c/deep.ts"]')!.click();
    expect(openedFiles[0]?.path).toBe('a/b/c/deep.ts');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'p', metaKey: true, bubbles: true, cancelable: true })); flushSync();
    expect(document.activeElement).toBe(host.querySelector('[data-rp-file-filter="1"]'));
    unmount(p1);

    // Browser clean empty default + discovered chip + console errors pill + external open + Fullscreen toggle/Esc
    rp.openBrowser('alpha', '', true); state = rp.getState('alpha');
    const p2 = mountPanel(); flushSync();
    expect(host.querySelector('iframe')).toBeNull();
    expect(host.querySelector('[data-browser-errors="1"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-browser-chip="https://demo.example.com/app"]')!.click(); flushSync();
    expect(host.querySelector<HTMLIFrameElement>('iframe')?.src).toContain(encodeURIComponent('https://demo.example.com/app'));
    host.querySelector<HTMLButtonElement>('[data-browser-external="1"]')!.click();
    expect(extSpy).toHaveBeenCalledWith('https://demo.example.com/app');
    window.dispatchEvent(new MessageEvent('message', { data: { type: 'hive:consoleError', message: 'TypeError: boom' } })); flushSync();
    expect(host.querySelector('[data-browser-errors="1"]')?.textContent).toContain('1 error');
    host.querySelector<HTMLButtonElement>('[data-browser-errors="1"]')!.click(); flushSync();
    expect(quotes.length).toBe(1);
    expect(host.querySelector('[data-browser-errors="1"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-rp-fullscreen-toggle="1"]')!.click();
    expect(rp.getState('alpha').fullscreen).toBe(true);
    unmount(p2);

    const p3 = mountPanel(); flushSync();
    expect(host.querySelector('[data-right-panel="alpha"]')?.classList.contains('fullscreen')).toBe(true);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    expect(rp.getState('alpha').fullscreen).toBe(false);
    unmount(p3);
  });

  it('deep-links CommandSearchModal rules to Settings Rules (r:<id>), renders AddonsView on route=addons, and hardens TaskDetailView TTS', async () => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = String(input);
      if (url === '/api/rules') return okJson([{ id: 42, text: 'Keep flat obsidian canvas', scope: 'project:alpha' }]);
      if (url === '/api/apps') return okJson({ apps: [{ slug: 'clip-kit', title: 'Clip Kit', kind: 'interface' }] });
      if (url.startsWith('/api/apps/market')) return okJson({ addons: [] });
      if (url.startsWith('/api/search?')) return okJson({ query: 'obsidian', results: [] });
      return okJson({ ok: true, prompts: [] });
    });
    const store = createHiveStore(), rp = createRightPanelStore(localStorage);
    store.setStateForTest({ projects: [{ slug: 'alpha', name: 'Alpha' }], tasks: [{ id: 1, title: 'Standalone chat', project: '', status: 'done', updated: 1000 }], subagents: [], approvals: [] });
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } }); flushSync();

    // AddonsView mounted cleanly on route='addons'
    store.route = 'addons'; flushSync();
    await vi.waitFor(() => { expect(host.querySelector('[data-addons-tab="installed"]')).not.toBeNull(); expect(host.querySelector('[data-addon-row="clip-kit"]')).not.toBeNull(); });

    // CommandSearchModal surfaces /api/rules + Settings sections + standalone sessions and deep-links rule -> r:42
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', metaKey: true, bubbles: true, cancelable: true })); flushSync();
    expect(host.querySelector('[data-search-hit="session:1"]')).not.toBeNull();
    const inp = host.querySelector<HTMLInputElement>('[data-command-search="1"] input[type="search"]')!;
    inp.value = 'voice'; inp.dispatchEvent(new Event('input', { bubbles: true })); flushSync();
    expect(host.querySelector('[data-search-hit="settings:voice"]')).not.toBeNull();
    inp.value = 'obsidian'; inp.dispatchEvent(new Event('input', { bubbles: true })); flushSync();
    await vi.waitFor(() => { expect(host.querySelector('[data-search-hit="rule:42"]')).not.toBeNull(); });
    host.querySelector<HTMLButtonElement>('[data-search-hit="rule:42"]')!.click(); flushSync();
    expect(store.route).toBe('settings');
    expect(store.settingsTab).toBe('rules');
    expect(store.settingsFocus).toBe('r:42');
    unmount(app);

    // TaskDetailView TTS: rejects cleanly (no wedged speaking), strips <details> & URLs, syncs tts:state on speechSynthesis fallback
    const host2 = document.createElement('div'); document.body.appendChild(host2);
    const speakSpy = vi.spyOn(hiveNative.tts, 'speak').mockRejectedValueOnce(new Error('bridge err'));
    const td = mount(TaskDetailView, {
      target: host2,
      props: {
        task: { id: 5, title: 'TTS test', status: 'done' },
        outcome: { id: 5, title: 'TTS test', status: 'done', outcome: 'Summary <details><summary>Log</summary>hidden noise</details> check https://example.com and hive://task/9 and file:///Users/you/a.ts' },
        devMode: false, now: Date.now(), onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn(),
      },
    }); flushSync();
    const listenBtn = host2.querySelector<HTMLButtonElement>('[data-listen-toggle="1"]')!;
    listenBtn.click(); flushSync();
    await vi.waitFor(() => { flushSync(); expect(listenBtn.getAttribute('aria-pressed')).toBe('false'); });
    const spoken = speakSpy.mock.calls[0]?.[0] ?? '';
    expect(spoken).not.toContain('hidden noise');
    expect(spoken).not.toContain('https://example.com');
    expect(spoken).not.toContain('hive://task/9');
    expect(spoken).not.toContain('file:///Users/you/a.ts');

    const ttsEvents: boolean[] = [];
    const off = hiveNative.on('tts:state', (ev) => ttsEvents.push(ev.speaking));
    const utts: Array<{ onend?: () => void }> = [];
    class FakeUtt { onend?: () => void; onerror?: () => void; constructor(public text: string) {} }
    Object.defineProperty(window, 'SpeechSynthesisUtterance', { configurable: true, value: FakeUtt });
    Object.defineProperty(window, 'speechSynthesis', { configurable: true, value: { cancel: vi.fn(), speak: (u: { onend?: () => void }) => { utts.push(u); } } });
    try {
      listenBtn.click(); flushSync();
      expect(ttsEvents).toContain(true);
      utts[0]?.onend?.(); flushSync();
      expect(ttsEvents.at(-1)).toBe(false);
    } finally {
      Reflect.deleteProperty(window, 'SpeechSynthesisUtterance');
      Reflect.deleteProperty(window, 'speechSynthesis');
      off(); unmount(td);
    }
  });
});
