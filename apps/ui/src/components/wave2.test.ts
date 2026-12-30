import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../App.svelte';
import DevInspectorPane from './inspector/DevInspectorPane.svelte';
import TaskDetailView from './inspector/TaskDetailView.svelte';
import FullFileDiffViewer from './right-panel/FullFileDiffViewer.svelte';
import RightPanel from './right-panel/RightPanel.svelte';
import PromptTimeline from './views/PromptTimeline.svelte';
import { createHiveStore } from '../lib/stores/hive.svelte.js';
import { createRightPanelStore, LAUNCHER_ITEMS, supportsRightSidebar } from '../lib/stores/rightPanel.svelte.js';
import type { DevInspectorData, TaskOutcome } from '../lib/types/hive.js';
import { mergeFileWithInlineDiff, sortProjectFilesGitFirst } from '../lib/utils/diff.js';
import { computeWallClockMs, formatWallClockElapsed } from '../lib/utils/format.js';

const TRIANGLE_RE = /[\u25B8\u25BE\u25B6\u25BC\u25BA\u25C4]/;

describe('Wave 2 shared Svelte 5 app + Two-Depth Glass-Box Inspector', () => {
  beforeEach(() => { document.body.innerHTML = ''; localStorage.clear(); vi.restoreAllMocks(); });

  it('isolates right sidebar state per project and renders zero right sidebar on Home/Add-ons/Settings', () => {
    const rp = createRightPanelStore(localStorage), store = createHiveStore();
    store.setStateForTest({ projects: [{ slug: 'alpha', name: 'Alpha' }, { slug: 'beta', name: 'Beta' }], tasks: [{ id: 1, title: 'Build alpha', project: 'alpha', status: 'done', updated: 1000, reviewed_at: 0 }], subagents: [], approvals: [] });
    expect([supportsRightSidebar('home', ''), supportsRightSidebar('addons', 'alpha'), supportsRightSidebar('settings', 'alpha'), supportsRightSidebar('project', 'alpha')]).toEqual([false, false, false, true]);
    rp.openFile('alpha', { path: 'src/a.ts' }); rp.openTerminal('alpha'); rp.openBrowser('beta', 'http://localhost:3000'); rp.setOpen('beta', false);
    expect(rp.getState('alpha').tabs.map((t) => t.kind)).toEqual(['file', 'terminal']);
    expect(rp.getState('beta').tabs.map((t) => t.kind)).toEqual(['browser']);
    expect([rp.isOpen('project', 'alpha'), rp.isOpen('project', 'beta'), rp.isOpen('home', 'alpha')]).toEqual([true, false, false]);
    expect(LAUNCHER_ITEMS.map((i) => i.label)).toEqual(['Open File', 'Terminal', 'Browser', 'Subagents']);
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } }); flushSync();
    expect(host.querySelector('[data-right-panel]')).toBeNull();
    expect(host.querySelector('[data-toggle-right-panel]')).toBeNull();
    store.openProject('alpha'); flushSync();
    expect(host.querySelector('[data-right-panel="alpha"]')).not.toBeNull();
    rp.openNewTab('alpha'); flushSync();
    const launcherLabels = [...host.querySelectorAll('[data-launcher-item]')].map((el) => el.textContent?.trim());
    expect(launcherLabels).toEqual(['Open File', 'Terminal', 'Browser', 'Subagents']);
    store.openProject('beta'); flushSync();
    expect(host.querySelector('[data-right-panel]')).toBeNull();
    store.route = 'settings'; flushSync();
    expect(host.querySelector('[data-right-panel]')).toBeNull();
    unmount(app);
  });

  it('enforces Depth 0 consumer calm vs Depth 1 DevInspector, InfluenceDrawer actions, and decluttered ActivityTimeline', () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response(JSON.stringify({ ok: true }), { status: 200 }));
    const now = 1_700_000_600_000;
    const outcome: TaskOutcome = {
      id: 42, title: 'Ship inspector', status: 'done', outcome: 'Updated layout cleanly.\n\n![Preview](/api/files/preview.png)\n\n```diff\n-old\n+new\n```',
      outcome_diff: '--- a/src/ui.svelte\n+++ b/src/ui.svelte\n@@ -1 +1 @@\n-old\n+new\n', started_at: now - 180_000, completed_at: now, updated: now,
      influences: [{ kind: 'rule', id: 7, title: 'Dark canvas only', scope: 'project:demo', default_action: 'Used light card', changed_to: 'Kept flat obsidian #0e0f12' }],
      normalized_steps: [
        { id: 'b1', who: 'tool-item', tool: 'add_tasks', label: 'add_tasks', status: 'ok', at: now - 120_000 },
        { id: 's1', kind: 'edit', verb: 'Edited', path: 'src/ui.svelte', target: 'src/ui.svelte', status: 'ok', added: 1, removed: 1, diff: '@@ -1 +1 @@\n-old\n+new', at: now - 90_000 },
        { id: 's2', kind: 'command', verb: 'Ran', target: 'npm test', status: 'ok', output: 'All 12 tests passed', at: now - 60_000 },
      ],
    };
    const openedFiles: string[] = [], host = document.createElement('div'); document.body.appendChild(host);
    const c0 = mount(TaskDetailView, { target: host, props: { task: { id: 42, title: 'Ship inspector', status: 'done' }, outcome, devMode: false, now, onback: vi.fn(), onopenfile: (o: { path: string }) => openedFiles.push(o.path), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn() } });
    flushSync();
    expect(host.querySelector('[data-open-dev-inspector]')).toBeNull();
    expect(host.querySelector('[data-outcome-card]')?.textContent).not.toContain('-old');
    expect(host.querySelector('[data-outcome-card] img')?.getAttribute('src')).toBe('/api/files/preview.png');
    expect(host.querySelector('[data-activity-list]')).toBeNull();
    const chip = host.querySelector<HTMLButtonElement>('[data-influence-chip]')!;
    expect(chip.textContent).toContain('Adjusted by 1 rule & memory'); chip.click(); flushSync();
    expect(host.querySelector('[data-influence-drawer]')?.textContent).toContain('Would have: Used light card');
    expect(host.querySelector('[data-influence-drawer]')?.textContent).toContain('Changed to: Kept flat obsidian #0e0f12');
    host.querySelector<HTMLButtonElement>('[data-influence-override="rule:7"]')!.click(); flushSync();
    expect(fetchSpy).toHaveBeenCalledWith('/api/rules/7/override', expect.objectContaining({ method: 'POST' }));
    host.querySelector<HTMLButtonElement>('[data-open-edited-file="src/ui.svelte"]')!.click();
    expect(openedFiles).toEqual(['src/ui.svelte']);
    host.querySelector<HTMLButtonElement>('[data-activity-toggle]')!.click(); flushSync();
    const listText = host.querySelector('[data-activity-list]')?.textContent ?? '';
    expect(listText).not.toContain('add_tasks'); expect(listText).not.toContain('✓'); expect(listText).not.toContain('Output');
    expect(host.querySelector('[data-step-output="s2"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-step-id="s2"]')!.click(); flushSync();
    expect(host.querySelector('[data-step-output="s2"]')?.textContent).toContain('All 12 tests passed');
    expect(TRIANGLE_RE.test(host.textContent ?? '')).toBe(false); unmount(c0);

    const c1 = mount(TaskDetailView, { target: host, props: { task: { id: 42, title: 'Ship inspector', status: 'done' }, outcome, devMode: true, now, onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn() } });
    flushSync(); expect(host.querySelector('[data-open-dev-inspector]')).not.toBeNull(); unmount(c1);
    const devData: DevInspectorData = { task_id: 42, token_usage: { total: 1200, input: 900, output: 300, cached: 400 }, guards: [{ id: 1, kind: 'gate', status: 'passed', label: 'diff-check' }], routing: { provider: 'codex', model: 'gpt-5', reason: 'full rigor' }, autonomy: { autonomy_mode: 'balanced', approval_policies: [{ tool: 'git', action: 'push', allow: false }] } };
    const insp = mount(DevInspectorPane, { target: host, props: { taskId: 42, initialData: devData } }); flushSync();
    expect(host.textContent).toContain('Context Window'); expect(host.textContent).toContain('Hooks & Guards'); expect(host.textContent).toContain('Routing & Failover'); expect(host.textContent).toContain('Autonomy Policy'); unmount(insp);
  });

  it('renders full scrollable file with always-on Cursor-style inline diff highlights, git-first sorting, and zero diff-only toggle', () => {
    const merged = mergeFileWithInlineDiff('const a = 1;\nconst b = 20;\nconst c = 3;\n', '@@ -1,3 +1,3 @@\n const a = 1;\n-const b = 2;\n+const b = 20;\n const c = 3;\n');
    expect([merged.hasDiff, merged.added, merged.removed, merged.hunkRowIndices]).toEqual([true, 1, 1, [1]]);
    expect(merged.lines.map((l) => [l.kind, l.oldLn, l.newLn])).toEqual([['ctx', 1, 1], ['del', 2, null], ['add', null, 2], ['ctx', 3, 3]]);
    const sorted = sortProjectFilesGitFirst([{ path: 'src/clean.ts', name: 'clean.ts' }, { path: 'src/z-mod.ts', name: 'z-mod.ts', git_status: 'modified', added: 4, removed: 1 }]);
    expect(sorted.map((f) => f.path)).toEqual(['src/z-mod.ts', 'src/clean.ts']);
    const host = document.createElement('div'); document.body.appendChild(host); const quotes: unknown[] = [];
    const fv = mount(FullFileDiffViewer, { target: host, props: { path: 'src/app.ts', initialData: { path: 'src/app.ts', name: 'app.ts', kind: 'code', content: 'const a = 1;\nconst b = 20;\nconst c = 3;\n', diff: '@@ -1,3 +1,3 @@\n const a = 1;\n-const b = 2;\n+const b = 20;\n const c = 3;\n' }, onquote: (q: unknown) => quotes.push(q) } });
    flushSync();
    expect(host.querySelectorAll('.code-line.is-add').length).toBe(1); expect(host.querySelectorAll('.code-line.is-del').length).toBe(1);
    expect(host.querySelectorAll('.code-line').length).toBe(4); expect(host.textContent).not.toContain('Diffs only');
    expect(host.querySelector('.line-quote')).toBeNull();
    host.querySelector<HTMLElement>('.code-line.is-add')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 60, clientY: 60 })); flushSync();
    host.querySelector<HTMLButtonElement>('[data-ctx-action="quote-line"]')!.click();
    expect(quotes[0]).toMatchObject({ kind: 'file-line', path: 'src/app.ts', line: 2 }); unmount(fv);
    const vfv = mount(FullFileDiffViewer, { target: host, props: { path: '/api/files/demo.mp4', initialData: { path: '/api/files/demo.mp4', name: 'demo.mp4', kind: 'video', content: null, raw_url: '/api/files/demo.mp4' } } });
    flushSync();
    const vid = host.querySelector<HTMLVideoElement>('video');
    expect(vid?.getAttribute('src')).toBe('/api/files/demo.mp4'); expect(vid?.getAttribute('preload')).toBe('metadata'); expect(vid?.hasAttribute('playsinline')).toBe(true); unmount(vfv);
    const afv = mount(FullFileDiffViewer, { target: host, props: { path: '/api/files/clip.mp3', initialData: { path: '/api/files/clip.mp3', name: 'clip.mp3', kind: 'audio', content: null, raw_url: '/api/files/clip.mp3' } } });
    flushSync();
    const aud = host.querySelector<HTMLAudioElement>('audio');
    expect(aud?.getAttribute('src')).toBe('/api/files/clip.mp3'); expect(aud?.getAttribute('preload')).toBe('metadata'); unmount(afv);
    const rp = createRightPanelStore(localStorage); rp.openFiles('alpha');
    const panel = mount(RightPanel, { target: host, props: { projectSlug: 'alpha', panel: rp.getState('alpha'), subagents: [], devMode: false, initialFiles: sorted, onnewtab: vi.fn(), onactivate: vi.fn(), onclose: vi.fn(), onresize: vi.fn(), onlaunch: vi.fn(), onopenfile: vi.fn(), onfocussubagent: vi.fn(), onquote: vi.fn() } });
    flushSync(); expect(host.querySelector('[data-file-entry]')?.getAttribute('data-file-entry')).toBe('src/z-mod.ts');
    expect(host.querySelector('[data-git-badge="M"]')).not.toBeNull(); unmount(panel);
  });

  it('computes wall-clock elapsed from started_at -> now, omits You labels & triangles, and uses right-click only for read/unread', () => {
    const now = 1_700_000_600_000;
    const activeTask = { id: 9, title: 'Sync workspace', status: 'working', started_at: now - 305_000, active_ms: 12_000 };
    expect(computeWallClockMs(activeTask, now)).toBe(305_000);
    expect(formatWallClockElapsed(activeTask, now)).toBe('5m 5s');
    const host = document.createElement('div'); document.body.appendChild(host); const menus: unknown[] = [];
    const tl = mount(PromptTimeline, { target: host, props: { prompts: [{ id: 'p1', at: now - 60_000, text: 'Ship calmer dashboard', tasks: [{ id: 10, title: 'Update header', status: 'done', updated: now - 30_000, reviewed_at: 0 }] }], tasks: [{ id: 10, title: 'Update header', status: 'done', updated: now - 30_000, reviewed_at: 0 }], now, onopentask: vi.fn(), onopenfile: vi.fn(), oncontextmenu: (m: unknown) => menus.push(m) } });
    flushSync();
    expect(host.textContent).not.toMatch(/\bYou\b/); expect(host.textContent).not.toContain('Mark unread'); expect(host.textContent).not.toContain('•••');
    expect(TRIANGLE_RE.test(host.textContent ?? '')).toBe(false);
    host.querySelector<HTMLButtonElement>('[data-task-row="10"]')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 50 }));
    expect(menus[0]).toMatchObject({ taskId: 10, isUnread: true }); unmount(tl);
  });

  it('extracts and renders +added/-removed line counts on Subagent edited file rows and opens inline diff on click', async () => {
    const subRows = [
      { id: 1, at: 1000, who: 'tool-item', text: JSON.stringify({ id: 'e1', tool: 'edit_file', status: 'completed', arguments: { Path: 'output/build_demo.py', Target: 'old1\nold2', Replacement: 'new1\nnew2\nnew3' } }) },
      { id: 2, at: 1010, who: 'tool', text: JSON.stringify({ tool: 'edit_file', arguments: { Path: 'output/edits.py', Edits: [{ Target: 'a', Replacement: 'b\nc' }] } }) },
      { id: 3, at: 1020, who: 'tool-item', text: JSON.stringify({ tool: 'write_file', arguments: { Path: 'output/created.py', Content: 'x\ny\nz\n' } }) },
      { id: 4, at: 1030, who: 'files', text: JSON.stringify({ path: 'output/patched.py', diff: '@@ -1,2 +1 @@\n-d1\n-d2\n+a1\n' }) },
    ];
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response(JSON.stringify({ log: subRows, cursor: 4 }), { status: 200 }));
    const rp = createRightPanelStore(localStorage); rp.openSubagents('alpha');
    const opened: Array<{ path: string; diff?: string }> = [], host = document.createElement('div'); document.body.appendChild(host);
    const panel = mount(RightPanel, { target: host, props: { projectSlug: 'alpha', panel: rp.getState('alpha'), subagents: [{ id: 'sub-1', task_id: 77, name: 'Build Demo', status: 'working' }], devMode: false, onnewtab: vi.fn(), onactivate: vi.fn(), onclose: vi.fn(), onresize: vi.fn(), onlaunch: vi.fn(), onopenfile: (o: { path: string; diff?: string }) => opened.push(o), onfocussubagent: vi.fn(), onquote: vi.fn() } });
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-rp-subagents] .flat-row')!.click();
    await new Promise((r) => setTimeout(r, 0)); flushSync();
    const row1 = host.querySelector<HTMLButtonElement>('[data-step-id="1"]')!;
    expect(row1.textContent).toContain('output/build_demo.py');
    expect(row1.querySelector('.diff-add')?.textContent).toBe('+3');
    expect(row1.querySelector('.diff-del')?.textContent).toBe('-2');
    expect(host.querySelector('[data-step-id="2"] .diff-add')?.textContent).toBe('+2');
    expect(host.querySelector('[data-step-id="2"] .diff-del')?.textContent).toBe('-1');
    expect(host.querySelector('[data-step-id="3"] .diff-add')?.textContent).toBe('+3');
    expect(host.querySelector('[data-step-id="4"] .diff-add')?.textContent).toBe('+1');
    expect(host.querySelector('[data-step-id="4"] .diff-del')?.textContent).toBe('-2');
    row1.click();
    expect(opened[0]?.path).toBe('output/build_demo.py');
    expect(opened[0]?.diff).toContain('+new3');
    unmount(panel);
  });

  it('shows Back to New Tab only for tabs launched from New Tab and returns in-place via returnToNewTab', () => {
    const rp = createRightPanelStore(localStorage), store = createHiveStore();
    store.setStateForTest({ projects: [{ slug: 'alpha', name: 'Alpha' }], tasks: [{ id: 1, title: 'Work', project: 'alpha', status: 'working', updated: 1000 }], subagents: [{ id: 'sub-1', task_id: 77, name: 'Helper', status: 'working' }], approvals: [] });
    store.openProject('alpha');
    rp.setOpen('alpha', true);
    const host = document.createElement('div'); document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, disablePolling: true } }); flushSync();

    for (const kind of ['files', 'terminal', 'browser', 'subagents'] as const) {
      host.querySelector<HTMLButtonElement>(`[data-launcher-item="${kind}"]`)!.click(); flushSync();
      expect(rp.getState('alpha').tabs[0]?.fromNewTab).toBe(true);
      const backBtn = host.querySelector<HTMLButtonElement>('[data-rp-back-new-tab="1"]');
      expect(backBtn).not.toBeNull();
      backBtn!.click(); flushSync();
      expect(host.querySelector('[data-rp-launcher="1"]')).not.toBeNull();
      expect(rp.getState('alpha').tabs[0]?.kind).toBe('empty');
    }

    // Direct opens (not from New Tab) must NOT show Back to New Tab
    rp.openFiles('alpha'); flushSync();
    expect(host.querySelector('[data-rp-back-new-tab="1"]')).toBeNull();
    rp.openTerminal('alpha'); flushSync();
    expect(host.querySelector('[data-rp-back-new-tab="1"]')).toBeNull();
    rp.openBrowser('alpha', 'http://localhost:3000'); flushSync();
    expect(host.querySelector('[data-rp-back-new-tab="1"]')).toBeNull();
    rp.openSubagents('alpha'); flushSync();
    expect(host.querySelector('[data-rp-back-new-tab="1"]')).toBeNull();
    unmount(app);
  });

  it('coalesces truncated running+completed command twins into one completed step and clears stale running badges', async () => {
    const { normalizeActivitySteps } = await import('../lib/utils/steps.js');
    const raw = [
      { id: 1, at: 1000, who: 'tool-item', text: JSON.stringify({ id: 'r1', tool: 'run_command', status: 'inProgress', arguments: { command: 'ffprobe -v error -show_entries format=duration,size,bit_rat...' } }) },
      { id: 2, at: 45000, who: 'command', text: '$ ffprobe -v error -show_entries format=duration,size,bit_rate -show_entries stream=codec\ncodec=h264' },
      { id: 3, at: 46000, who: 'tool-item', text: JSON.stringify({ id: 'r2', tool: 'run_command', status: 'running', arguments: { command: 'ffprobe -v error -select_streams v:0 -read_intervals 38.6%3...' } }) },
      { id: 4, at: 47000, who: 'tool-item', text: JSON.stringify({ id: 'r3', tool: 'read_file', status: 'completed', arguments: { path: 'output/report.json' } }) },
      { id: 5, at: 48000, who: 'tool-item', text: JSON.stringify({ id: 'r4', tool: 'read_file', status: 'inProgress', arguments: { path: 'output/a.json' } }) },
      { id: 6, at: 48100, who: 'tool-item', text: JSON.stringify({ id: 'r5', tool: 'read_file', status: 'inProgress', arguments: { path: 'output/b.json' } }) },
    ];
    const live = normalizeActivitySteps(undefined, raw, { isWorking: true });
    expect(live.length).toBe(5);
    expect(live[0]).toMatchObject({ status: 'ok', output: 'codec=h264' });
    expect(live[0]?.label).toContain('stream=codec');
    expect(live[1]?.status).toBe('ok');
    expect([live[3]?.status, live[4]?.status]).toEqual(['running', 'running']);
    const done = normalizeActivitySteps(undefined, raw, { isWorking: false });
    expect(done.filter((s) => s.status === 'running').length).toBe(0);
  });
});
