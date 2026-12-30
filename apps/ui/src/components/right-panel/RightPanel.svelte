<script lang="ts">
  import { fetchProjectFiles, fetchSubagentById, fetchSubagentHistory, retireSession, runProjectTerminal } from '../../lib/api/client.js';
  import { resumeTask } from '../../lib/api/task-api.js';
  import { hiveNative } from '../../lib/bridge.js';
  import { LAUNCHER_ITEMS, type ProjectRightPanelState } from '../../lib/stores/rightPanel.svelte.js';
  import type { InlineQuotePayload } from '../../lib/types/composer.js';
  import type { HiveSubagent, HiveTask, ProjectFileEntry } from '../../lib/types/hive.js';
  import { gitBadgeForStatus, sortProjectFilesGitFirst } from '../../lib/utils/diff.js';
  import { cleanLabel } from '../../lib/utils/format.js';
  import { normalizeActivitySteps } from '../../lib/utils/steps.js';
  import ActivityTimeline from '../inspector/ActivityTimeline.svelte';
  import DevInspectorPane from '../inspector/DevInspectorPane.svelte';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';
  import CommitDiffViewer from './CommitDiffViewer.svelte';
  import FullFileDiffViewer from './FullFileDiffViewer.svelte';

  type TreeNode = { id: string; name: string; folderPath: string; isFolder: boolean; file?: ProjectFileEntry; fileCount: number; changedCount: number; children: TreeNode[] };
  type TreeRow = { id: string; node: TreeNode; depth: number; expanded: boolean; gb: string };
  type LinkChip = { url: string; label: string };

  let { projectSlug, panel, subagents, tasks = [], devMode, initialFiles, fullscreen, onnewtab, onactivate, onclose, onresize, onlaunch, onopenfile, onopenhivelink, onfocussubagent, onquote, onback, onopensubagent, ontogglefullscreen, onopentask, onupdatebrowser, onrefreshstate }: {
    projectSlug: string; panel: ProjectRightPanelState; subagents: HiveSubagent[]; tasks?: HiveTask[]; devMode: boolean; initialFiles?: ProjectFileEntry[]; fullscreen?: boolean;
    onnewtab: () => void; onactivate: (id: string) => void; onclose: (id: string) => void; onresize: (w: number) => void;
    onlaunch: (kind: 'files' | 'terminal' | 'browser' | 'subagents') => void; onopenfile: (opts: { path: string; commit?: string; diff?: string; line?: number }) => void; onopenhivelink?: (href: string) => void;
    onfocussubagent: (sub: { id: string; name: string } | null) => void; onquote: (q: InlineQuotePayload) => void; onback?: (tabId: string) => void;
    onopensubagent?: (sub: { id: string; name: string; task_id?: number }, fromNewTab?: boolean) => void;
    ontogglefullscreen?: () => void; onopentask?: (taskId: number) => void; onupdatebrowser?: (tabId: string, patch: { url?: string; title?: string }) => void; onrefreshstate?: () => void;
  } = $props();

  const activeTab = $derived(panel.tabs.find((t) => t.id === panel.activeTabId) ?? panel.tabs[0] ?? null);
  const isFullscreen = $derived(Boolean(fullscreen ?? panel.fullscreen));
  let files = $state<ProjectFileEntry[]>([]), fileFilter = $state(''), fileFilterEl = $state<HTMLInputElement | null>(null), wantFileFocus = $state(false);
  let expandedFolders = $state<string[]>([]), treeSlugInit = $state(''), termCmd = $state(''), termOut = $state('');
  let browserDraft = $state(''), browserCur = $state(''), navHist = $state<string[]>([]), navIdx = $state(-1), reloadSeq = $state(0), consoleErrors = $state<string[]>([]), serverLinks = $state<LinkChip[]>([]);
  let openSubId = $state(''), subLog = $state<Array<Record<string, unknown>>>([]), subCursor = $state(0), subBusy = $state(false), fetchedSub = $state<{ id: string; sub: Partial<HiveSubagent> } | null>(null);
  let lastBrowserTabId = '', lastLinksSlug = '', lastAutoSubKey = '', focusedKey = '';

  const hasGitChange = (f: ProjectFileEntry): boolean => Boolean(f.git_status || (f.added ?? 0) > 0 || (f.removed ?? 0) > 0);
  const isSubWorking = (s: Pick<HiveSubagent, 'status'>): boolean => /^(working|running|active|in_?progress)$/i.test(String(s.status || '').trim());
  const isSubError = (s: Pick<HiveSubagent, 'status' | 'needs_is_error'>): boolean => /^(error|failed)$/i.test(String(s.status || '').trim()) || Boolean(s.needs_is_error);
  const isSubOwnerWaiting = (s: HiveSubagent): boolean => Boolean((s.status === 'needs' && s.needs_kind !== 'parent' && s.needs_kind !== 'harness' && !s.needs_is_error) || s.human_required || s.has_pending_approval);
  const subTaskId = (s: Partial<HiveSubagent> | null | undefined, fb = 0): number => { if (s?.task_id && s.task_id > 0) return s.task_id; const r = String(s?.id ?? '').trim().replace(/^task[:-]/i, ''); return /^\d+$/.test(r) && +r > 0 ? +r : (fb > 0 ? fb : 0); };
  const isSubPaused = (s: HiveSubagent): boolean => subTaskId(s) > 0 && (isSubError(s) || /^(needs|idle|paused)$/i.test(String(s.status || '').trim()));
  const normUrl = (raw: string): string => { const t = raw.trim(); return !t ? '' : /^(?:https?:\/\/|\/app\/|\/api\/)/i.test(t) ? t : /^(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\])/i.test(t) ? `http://${t}` : `https://${t}`; };
  const chipLabel = (url: string, title = ''): string => { if (title.trim()) return title.trim(); try { const u = new URL(url), p = u.pathname.replace(/^\/+|\/+$/g, ''); return p ? `${u.host}/${p.slice(0, 20)}` : u.host; } catch { return url; } };

  const liveSubs = $derived([...subagents.filter(isSubOwnerWaiting), ...subagents.filter((s) => isSubWorking(s) && !isSubOwnerWaiting(s))]);
  const pastSubs = $derived(subagents.filter((s) => !isSubOwnerWaiting(s) && !isSubWorking(s)));
  const orderedSubs = $derived([...liveSubs, ...pastSubs]);
  const pausedSubs = $derived(subagents.filter(isSubPaused));
  const activeSub = $derived.by<HiveSubagent | null>(() => {
    const id = activeTab?.kind === 'subagent' ? (activeTab.subagentId || '') : (activeTab?.kind === 'subagents' ? openSubId : '');
    if (!id) return null;
    const hit = subagents.find((s) => s.id === id || (activeTab?.taskId && s.task_id === activeTab.taskId));
    if (hit || activeTab?.kind !== 'subagent') return hit ?? null;
    const extra = fetchedSub?.id === id ? fetchedSub.sub : null;
    return { id, task_id: extra?.task_id ?? activeTab.taskId, name: extra?.name || activeTab.subagentName || activeTab.title, status: extra?.status || 'done', ...(extra ?? {}) };
  });
  const activeSubTid = $derived(subTaskId(activeSub, activeTab?.taskId));

  function buildTree(list: ProjectFileEntry[]): TreeNode[] {
    type Mut = { name: string; path: string; dirs: Map<string, Mut>; files: ProjectFileEntry[] };
    const root: Mut = { name: '', path: '', dirs: new Map(), files: [] };
    for (const f of list) {
      const parts = f.path.replace(/\\/g, '/').replace(/^(?:\.\/|\/)+/, '').split('/').filter((p) => p && p !== '.'); if (!parts.length) continue;
      let cur = root;
      for (const d of parts.slice(0, -1)) { const k = d.toLowerCase(), np = cur.path ? `${cur.path}/${d}` : d; let nx = cur.dirs.get(k); if (!nx) { nx = { name: d, path: np, dirs: new Map(), files: [] }; cur.dirs.set(k, nx); } cur = nx; }
      cur.files.push(f);
    }
    const walk = (m: Mut): { nodes: TreeNode[]; cnt: number; chg: number } => {
      const nodes: TreeNode[] = []; let cnt = 0, chg = 0;
      for (const d of [...m.dirs.values()].sort((a, b) => a.name.localeCompare(b.name))) {
        let c = d, nm = d.name; while (!c.files.length && c.dirs.size === 1) { const only = [...c.dirs.values()][0]!; nm += `/${only.name}`; c = only; }
        const sub = walk(c); if (!sub.cnt) continue; cnt += sub.cnt; chg += sub.chg;
        nodes.push({ id: `dir:${c.path.toLowerCase()}`, name: nm, folderPath: c.path, isFolder: true, fileCount: sub.cnt, changedCount: sub.chg, children: sub.nodes });
      }
      for (const f of [...m.files].sort((a, b) => (a.name || a.path).localeCompare(b.name || b.path))) {
        const c = hasGitChange(f) ? 1 : 0; cnt += 1; chg += c;
        nodes.push({ id: `file:${f.path.toLowerCase()}`, name: f.name || f.path.split('/').pop() || f.path, folderPath: '', isFolder: false, file: f, fileCount: 1, changedCount: c, children: [] });
      }
      return { nodes, cnt, chg };
    };
    return walk(root).nodes;
  }
  const filteredFiles = $derived.by(() => { const q = fileFilter.trim().toLowerCase(); return q ? files.filter((f) => f.path.toLowerCase().includes(q) || (f.name || '').toLowerCase().includes(q)) : files; });
  const changedFileRows = $derived(filteredFiles.filter(hasGitChange).map((f) => ({ f, gb: gitBadgeForStatus(f.git_status) })));
  const treeNodes = $derived(buildTree(filteredFiles));
  const effExpanded = $derived(treeSlugInit === projectSlug ? expandedFolders : (treeNodes.length === 1 && treeNodes[0]?.isFolder ? [treeNodes[0].folderPath] : []));
  const treeRows = $derived.by<TreeRow[]>(() => {
    const out: TreeRow[] = [], exp = new Set(effExpanded), forceAll = Boolean(fileFilter.trim());
    const walk = (nodes: TreeNode[], depth: number): void => { for (const node of nodes) { const expanded = node.isFolder && (forceAll || exp.has(node.folderPath)); out.push({ id: node.id, node, depth, expanded, gb: node.file ? gitBadgeForStatus(node.file.git_status) : '' }); if (expanded) walk(node.children, depth + 1); } };
    walk(treeNodes, 0); return out;
  });
  const browserChips = $derived.by<LinkChip[]>(() => {
    const seen = new Set<string>(), out: LinkChip[] = [];
    const add = (url: string, title = ''): void => { const k = url.toLowerCase(); if (!url || seen.has(k) || k.includes('/api/')) return; seen.add(k); out.push({ url, label: chipLabel(url, title) }); };
    for (const l of serverLinks) add(l.url, l.label);
    for (const t of tasks.slice(0, 20)) for (const m of [t.outcome, t.progress, t.need, t.quote].filter(Boolean).join('\n').matchAll(/https?:\/\/[^\s<>"')\]]+/gi)) add(m[0].replace(/[.,;:!?]+$/, ''));
    return out.slice(0, 8);
  });

  async function loadFiles(): Promise<void> { if (!projectSlug) return; try { files = sortProjectFilesGitFirst((await fetchProjectFiles(projectSlug)).files ?? []); } catch {} }
  async function loadSubLog(tid: number, subId: string, reset: boolean): Promise<void> {
    if (!tid && !subId) return;
    try {
      let r: { log?: HiveLogItem[]; cursor?: number; subagent?: Partial<HiveSubagent> | null; task_id?: number } | null = null;
      if (tid > 0) {
        try { r = await fetchSubagentHistory(tid, subId, reset ? 0 : subCursor); } catch {}
        if (reset && (!r || !Array.isArray(r.log) || r.log.length === 0) && subId) {
          try { const fb = await fetchSubagentById(subId, 0); if (Array.isArray(fb.log) && fb.log.length > 0) r = fb; else if (!r) r = fb; } catch {}
        }
      } else {
        r = await fetchSubagentById(subId, reset ? 0 : subCursor);
      }
      if (!r) return;
      const inc = Array.isArray(r.log) ? r.log : [];
      if (tid <= 0 && (r.subagent || ('task_id' in r && Number(r.task_id) > 0))) { const m = (r.subagent && typeof r.subagent === 'object' ? (r.subagent as Partial<HiveSubagent>) : {}) as Partial<HiveSubagent>, rt = 'task_id' in r && Number(r.task_id) > 0 ? Number(r.task_id) : m.task_id; fetchedSub = { id: subId, sub: { ...m, ...(rt ? { task_id: rt } : {}) } }; }
      if (reset) { subLog = inc; subCursor = r.cursor ?? inc.length; }
      else if (inc.length) { const seen = new Set(subLog.map((x) => String(x.id ?? ''))); subLog = [...subLog, ...inc.filter((x) => !x.id || !seen.has(String(x.id)))]; subCursor = r.cursor ?? subCursor; }
    } catch {}
  }
  async function openSub(sub: HiveSubagent): Promise<void> { openSubId = sub.id; subLog = []; subCursor = 0; onfocussubagent({ id: sub.id, name: cleanLabel(sub.name) || 'Subagent' }); await loadSubLog(subTaskId(sub), sub.id, true); }
  function selectSub(sub: HiveSubagent, fromNewTab: boolean): void { if (onopensubagent) { onopensubagent({ id: sub.id, name: cleanLabel(sub.name) || 'Subagent', task_id: sub.task_id }, fromNewTab); return; } void openSub(sub); }
  async function retrySub(tid: number): Promise<void> { if (!tid || subBusy) return; subBusy = true; try { await resumeTask(tid, true); onrefreshstate?.(); } finally { subBusy = false; } }
  async function dismissSub(tid: number, tabId?: string): Promise<void> { if (!tid || subBusy) return; subBusy = true; try { await retireSession(tid); openSubId = ''; onfocussubagent(null); onrefreshstate?.(); if (tabId && activeTab?.kind === 'subagent') onclose(tabId); } finally { subBusy = false; } }
  async function resumeAllPaused(): Promise<void> { if (!pausedSubs.length || subBusy) return; subBusy = true; try { await Promise.allSettled(pausedSubs.map((s) => resumeTask(subTaskId(s), true))); onrefreshstate?.(); } finally { subBusy = false; } }
  function toggleFolder(fp: string): void { const base = treeSlugInit === projectSlug ? expandedFolders : effExpanded; treeSlugInit = projectSlug; expandedFolders = base.includes(fp) ? base.filter((x) => x !== fp) : [...base, fp]; }
  function navigateBrowser(raw: string): void { const u = normUrl(raw); if (!u || !activeTab) return; browserDraft = u; browserCur = u; consoleErrors = []; navHist = [...navHist.slice(0, navIdx + 1), u]; navIdx = navHist.length - 1; onupdatebrowser?.(activeTab.id, { url: u, title: chipLabel(u) }); }
  function stepBrowser(delta: -1 | 1): void { const next = navIdx + delta; if (next < 0 || next >= navHist.length || !activeTab) return; navIdx = next; browserCur = navHist[next]!; browserDraft = browserCur; consoleErrors = []; onupdatebrowser?.(activeTab.id, { url: browserCur, title: chipLabel(browserCur) }); }
  async function runCmd(): Promise<void> { const cmd = termCmd.trim(); if (!cmd) return; try { const r = await runProjectTerminal(projectSlug, cmd); termOut = `${termOut ? `${termOut}\n` : ''}$ ${cmd}\n${r.output ?? r.stdout ?? ''}${r.stderr ? `\n${r.stderr}` : ''}`; termCmd = ''; } catch (e) { termOut = `${termOut ? `${termOut}\n` : ''}${e instanceof Error ? e.message : 'Command failed.'}`; } }
  function startResize(e: PointerEvent): void { const sx = e.clientX, sw = panel.width, mv = (ev: PointerEvent): void => onresize(sw + (sx - ev.clientX)), up = (): void => { window.removeEventListener('pointermove', mv); window.removeEventListener('pointerup', up); }; window.addEventListener('pointermove', mv); window.addEventListener('pointerup', up); }
  function handleWindowKey(e: KeyboardEvent): void {
    if (e.key === 'Escape' && isFullscreen) { e.preventDefault(); ontogglefullscreen?.(); return; }
    if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'p') { e.preventDefault(); if (activeTab?.kind === 'files' && fileFilterEl) { fileFilterEl.focus(); fileFilterEl.select(); } else { wantFileFocus = true; onlaunch('files'); } }
  }
  function handleWindowMsg(e: MessageEvent): void { const d = e.data as { type?: string; message?: string } | null; if (activeTab?.kind === 'browser' && d?.type === 'hive:consoleError' && d.message) consoleErrors = [...consoleErrors.slice(-29), String(d.message).slice(0, 220)]; }

  $effect(() => { if (activeTab?.kind === 'files' && wantFileFocus && fileFilterEl) { wantFileFocus = false; fileFilterEl.focus(); fileFilterEl.select(); } });
  $effect(() => { if (initialFiles) { files = sortProjectFilesGitFirst(initialFiles); return; } if (activeTab?.kind !== 'files' || !projectSlug) return; let alive = true; fetchProjectFiles(projectSlug).then((r) => { if (alive) files = sortProjectFilesGitFirst(r.files ?? []); }).catch(() => {}); return () => { alive = false; }; });
  $effect(() => {
    if (activeTab?.kind !== 'browser') return;
    if (lastBrowserTabId !== activeTab.id) { lastBrowserTabId = activeTab.id; const u = (activeTab.url ?? '').trim(); browserDraft = u; browserCur = u; navHist = u ? [u] : []; navIdx = u ? 0 : -1; consoleErrors = []; }
    if (projectSlug && lastLinksSlug !== projectSlug) { lastLinksSlug = projectSlug; fetch(`/api/projects/${encodeURIComponent(projectSlug)}/links`, { credentials: 'same-origin' }).then((r) => (r.ok ? r.json() : null)).then((d: { links?: Array<{ url?: string; title?: string }>; discovered?: Array<{ url?: string; title?: string }> } | null) => { serverLinks = [...(d?.links ?? []), ...(d?.discovered ?? [])].filter((x) => x?.url).map((x) => ({ url: String(x.url), label: chipLabel(String(x.url), x.title) })); }).catch(() => {}); }
  });
  $effect(() => {
    if (activeTab?.kind === 'subagents' && activeTab.subagentId) { const key = `${activeTab.id}:${activeTab.subagentId}`; if (lastAutoSubKey !== key) { const hit = subagents.find((s) => s.id === activeTab.subagentId); if (hit) { lastAutoSubKey = key; void openSub(hit); } } }
    else if (activeTab?.kind !== 'subagents') { if (openSubId) openSubId = ''; lastAutoSubKey = ''; }
  });
  $effect(() => {
    const sub = activeSub, tid = activeSubTid;
    if (!sub || (activeTab?.kind !== 'subagent' && activeTab?.kind !== 'subagents')) { if (focusedKey) { focusedKey = ''; onfocussubagent(null); } return; }
    const key = `${activeTab.id}:${sub.id}`;
    if (focusedKey !== key) { focusedKey = key; subLog = []; subCursor = 0; fetchedSub = null; onfocussubagent({ id: sub.id, name: cleanLabel(sub.name) || 'Subagent' }); void loadSubLog(tid, sub.id, true); }
    if (!isSubWorking(sub)) return;
    const timer = setInterval(() => { void loadSubLog(tid, sub.id, false); }, 3000);
    return () => { clearInterval(timer); };
  });
</script>
<svelte:window onkeydown={handleWindowKey} onmessage={handleWindowMsg} />
{#snippet backNewTabBtn(tabId: string, onClick?: () => void)}
  <button type="button" class="icon-btn" data-rp-back-new-tab="1" aria-label="Back to New Tab" title="Back to New Tab" onclick={() => { if (onClick) onClick(); else onback?.(tabId); }}><svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="15 18 9 12 15 6"/></svg></button>
{/snippet}
{#snippet subDetail(sub: HiveSubagent, tid: number, tabId: string, fromNewTab: boolean)}
  <div class="rp-bar" data-subagent-header={sub.id}>
    <div class="rp-row-l">
      {#if fromNewTab}{@render backNewTabBtn(tabId, () => { openSubId = ''; focusedKey = ''; onfocussubagent(null); onback?.(tabId); })}{:else if activeTab?.kind === 'subagents'}<button type="button" class="btn ghost" onclick={() => { openSubId = ''; focusedKey = ''; onfocussubagent(null); }}>Back</button>{/if}
      <span class="row-title">{cleanLabel(sub.name) || 'Subagent'}</span>
    </div>
    <div class="rp-acts">
      {#if isSubOwnerWaiting(sub) && tid > 0}<button type="button" class="btn" data-sub-open-task={tid} onclick={() => onopentask?.(tid)}>Open task</button>{/if}
      {#if tid > 0 && isSubPaused(sub)}<button type="button" class="btn" data-sub-retry={tid} disabled={subBusy} onclick={() => void retrySub(tid)}>Retry</button>{/if}
      {#if tid > 0}<button type="button" class="btn ghost" data-sub-dismiss={tid} disabled={subBusy} onclick={() => void dismissSub(tid, tabId)}>Dismiss</button>{/if}
      <button type="button" class="btn ghost" data-sub-refresh="1" onclick={() => void loadSubLog(tid, sub.id, false)}>Refresh</button>
    </div>
  </div>
  <div class="rp-scroll"><ActivityTimeline steps={normalizeActivitySteps(undefined, subLog, { isWorking: isSubWorking(sub) })} defaultOpen={true} {onopenfile} {onopenhivelink} /></div>
{/snippet}
<aside class={['rp-aside', isFullscreen && 'fullscreen']} style={`width:${panel.width}px`} data-right-panel={projectSlug} aria-label="Project sidebar">
  <div class="rp-resize" onpointerdown={startResize} role="presentation"></div>
  <div class="rp-tabs">
    {#each panel.tabs as t (t.id)}<div class={['rp-tab', t.id === activeTab?.id && 'active']}><button type="button" class="trunc" onclick={() => onactivate(t.id)}>{t.title}</button><button type="button" class="faint" aria-label={`Close ${t.title}`} onclick={() => onclose(t.id)}>×</button></div>{/each}
    <button type="button" class="icon-btn" aria-label="New tab" data-rp-new-tab="1" onclick={onnewtab}>+</button>
    <button type="button" class={['icon-btn', 'rp-fs-btn', isFullscreen && 'active']} data-rp-fullscreen-toggle="1" aria-pressed={isFullscreen} aria-label={isFullscreen ? 'Exit full screen' : 'Expand panel to full screen'} title={isFullscreen ? 'Exit full screen (Esc)' : 'Expand panel to full screen'} onclick={() => ontogglefullscreen?.()}>{#if isFullscreen}<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="4 14 10 14 10 20"/><polyline points="20 10 14 10 14 4"/><line x1="14" y1="10" x2="21" y2="3"/><line x1="3" y1="21" x2="10" y2="14"/></svg>{:else}<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" y1="3" x2="14" y2="10"/><line x1="3" y1="21" x2="10" y2="14"/></svg>{/if}</button>
  </div>
  <div class="rp-body">
    {#if !activeTab || activeTab.kind === 'empty'}
      <div class="rp-scroll rp-stack" data-rp-launcher="1">
        <div class="flat-list">{#each LAUNCHER_ITEMS.filter((i) => i.kind !== 'subagents') as it (it.kind)}<button type="button" class="flat-row" data-launcher-item={it.kind} onclick={() => onlaunch(it.kind)}><span class="row-title">{it.label}</span></button>{/each}</div>
        <div class="rp-sec" data-rp-newtab-subagents="1">
          <div class="rp-sec-hd"><button type="button" class="rp-sec-btn" data-launcher-item="subagents" onclick={() => onlaunch('subagents')}>Subagents</button>{#if liveSubs.length > 0}<span class="faint tabular">{liveSubs.length}</span>{/if}</div>
          <div class="flat-list">
            {#each liveSubs as s (s.id)}<button type="button" class="flat-row" data-newtab-subagent={s.id} onclick={() => selectSub(s, true)}><span class="row-title">{cleanLabel(s.name) || 'Subagent'}</span><span class={['pill', isSubOwnerWaiting(s) ? 'alert' : 'accent']}>{isSubOwnerWaiting(s) ? 'Waiting' : 'Running'}</span></button>{:else}<div class="muted rp-pad">No active subagents.</div>{/each}
            {#if pastSubs.length > 0}<button type="button" class="flat-row rp-more" data-rp-subagents-more="1" onclick={() => onlaunch('subagents')}><span>View more ({pastSubs.length})</span><ChevronIcon size={12} /></button>{/if}
          </div>
        </div>
      </div>
    {:else if activeTab.kind === 'files'}
      <div class="rp-body" data-rp-files="1">
        <div class="rp-bar">{#if activeTab.fromNewTab}{@render backNewTabBtn(activeTab.id)}{/if}<input bind:this={fileFilterEl} class="in-field" type="search" placeholder="Filter files…" bind:value={fileFilter} aria-label="Filter project files" data-rp-file-filter="1" /><button type="button" class="icon-btn" data-rp-files-refresh="1" aria-label="Refresh files" title="Refresh files" onclick={() => void loadFiles()}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="23 4 23 10 17 10"/><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"/></svg></button></div>
        <div class="rp-scroll rp-stack">
          {#if changedFileRows.length > 0}
            <div class="rp-sec" data-rp-changed-files="1">
              <div class="rp-sec-hd"><span class="muted">Changed since last commit</span><span class="faint tabular">{changedFileRows.length}</span></div>
              <div class="flat-list">{#each changedFileRows as c (c.f.path)}<button type="button" class="flat-row" data-file-entry={c.f.path} onclick={() => onopenfile({ path: c.f.path })}><span class="step-main"><FileTypeIcon path={c.f.path} /><code class="step-path">{c.f.path}</code></span><span class="row-end tabular">{#if c.f.added}<span class="diff-add">+{c.f.added}</span>{/if}{#if c.f.removed}<span class="diff-del">-{c.f.removed}</span>{/if}{#if c.gb}<span class="pill accent" data-git-badge={c.gb}>{c.gb}</span>{/if}</span></button>{/each}</div>
            </div>
          {/if}
          <div class="rp-sec" data-rp-file-tree="1">
            {#if changedFileRows.length > 0}<div class="rp-sec-hd"><span class="muted">All files</span><span class="faint tabular">{filteredFiles.length}</span></div>{/if}
            <div class="flat-list">
              {#each treeRows as r (r.id)}
                {#if r.node.isFolder}<button type="button" class="flat-row rp-tree-row" style={`padding-left:${4 + r.depth * 14}px`} data-tree-folder={r.node.folderPath} aria-expanded={r.expanded} onclick={() => toggleFolder(r.node.folderPath)}><span class="step-main"><ChevronIcon rotated={r.expanded} size={11} /><span class="row-title">{r.node.name}</span></span><span class="faint tabular">{r.node.changedCount > 0 ? `${r.node.changedCount} changed` : r.node.fileCount}</span></button>
                {:else if r.node.file}<button type="button" class="flat-row rp-tree-row" style={`padding-left:${16 + r.depth * 14}px`} data-tree-file={r.node.file.path} data-file-entry={r.node.file.path} onclick={() => onopenfile({ path: r.node.file!.path })}><span class="step-main"><FileTypeIcon path={r.node.file.path} /><code class="step-path">{r.node.name}</code></span><span class="row-end tabular">{#if r.node.file.added}<span class="diff-add">+{r.node.file.added}</span>{/if}{#if r.node.file.removed}<span class="diff-del">-{r.node.file.removed}</span>{/if}{#if r.gb}<span class="pill accent" data-git-badge={r.gb}>{r.gb}</span>{/if}</span></button>{/if}
              {:else}<div class="muted rp-pad">No project files found.</div>{/each}
            </div>
          </div>
        </div>
      </div>
    {:else if activeTab.kind === 'file' && activeTab.path}
      <FullFileDiffViewer path={activeTab.path} {projectSlug} taskId={activeTab.taskId} commit={activeTab.commit} inlineDiff={activeTab.inlineDiff} initialLine={activeTab.line} {onquote} />
    {:else if activeTab.kind === 'commit' && activeTab.commit}
      <CommitDiffViewer {projectSlug} sha={activeTab.commit} {onopenfile} {onopenhivelink} />
    {:else if activeTab.kind === 'terminal'}
      <div class="rp-body" data-rp-terminal="1">
        {#if activeTab.fromNewTab}<div class="rp-bar">{@render backNewTabBtn(activeTab.id)}<span class="muted">Terminal</span></div>{/if}
        <div class="rp-scroll rp-stack"><form class="rp-acts" onsubmit={(e) => { e.preventDefault(); void runCmd(); }}><input class="in-field" bind:value={termCmd} placeholder="Run command in project…" /><button type="submit" class="btn primary">Run</button></form>{#if termOut}<pre class="step-out" style="flex:1">{termOut}</pre>{/if}</div>
      </div>
    {:else if activeTab.kind === 'browser'}
      <div class="rp-body" data-rp-browser="1">
        <form class="rp-bar" data-rp-browser-bar="1" onsubmit={(e) => { e.preventDefault(); navigateBrowser(browserDraft); }}>
          {#if navIdx > 0}<button type="button" class="icon-btn" data-browser-back="1" aria-label="Back" onclick={() => stepBrowser(-1)}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="15 18 9 12 15 6"/></svg></button>{:else if activeTab.fromNewTab}{@render backNewTabBtn(activeTab.id)}{:else}<button type="button" class="icon-btn" data-browser-back="1" aria-label="Back" disabled><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="15 18 9 12 15 6"/></svg></button>{/if}
          <button type="button" class="icon-btn" data-browser-forward="1" aria-label="Forward" disabled={navIdx < 0 || navIdx >= navHist.length - 1} onclick={() => stepBrowser(1)}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 18 15 12 9 6"/></svg></button>
          <button type="button" class="icon-btn" data-browser-reload="1" aria-label="Reload" disabled={!browserCur} onclick={() => { consoleErrors = []; reloadSeq += 1; }}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="23 4 23 10 17 10"/><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"/></svg></button>
          <input class="in-field" data-browser-url="1" bind:value={browserDraft} placeholder="Enter URL…" aria-label="Browser URL" />
          {#if consoleErrors.length > 0}<button type="button" class="pill alert" data-browser-errors="1" onclick={() => { onquote({ id: `err-${Date.now()}`, kind: 'text', label: `${consoleErrors.length} console errors`, text: consoleErrors.map((x) => `- ${x}`).join('\n') }); consoleErrors = []; }}>{consoleErrors.length} {consoleErrors.length === 1 ? 'error' : 'errors'}</button>{/if}
          <button type="button" class="icon-btn" data-browser-external="1" aria-label="Open external" title="Open external" disabled={!browserCur} onclick={() => { if (browserCur) void hiveNative.fs.openExternal(browserCur); }}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/></svg></button>
        </form>
        {#if browserChips.length > 0}<div class="rp-chips" data-browser-chips="1">{#each browserChips as c (c.url)}<button type="button" class="pill rp-chip" data-browser-chip={c.url} onclick={() => navigateBrowser(c.url)}>{c.label}</button>{/each}</div>{/if}
        {#if browserCur}{#key `${browserCur}:${reloadSeq}`}<iframe title="Browser preview" src={browserCur.startsWith('/') ? browserCur : `/api/browser/proxy?url=${encodeURIComponent(browserCur)}`} class="rp-frame"></iframe>{/key}{:else}<div class="rp-scroll muted">Enter a URL or pick a project link.</div>{/if}
      </div>
    {:else if activeTab.kind === 'subagent' && activeSub}
      <div class="rp-body" data-rp-subagent={activeSub.id}>{@render subDetail(activeSub, activeSubTid, activeTab.id, Boolean(activeTab.fromNewTab))}</div>
    {:else if activeTab.kind === 'subagents'}
      <div class="rp-body" data-rp-subagents="1">
        {#if openSubId && activeSub}{@render subDetail(activeSub, activeSubTid, activeTab.id, Boolean(activeTab.fromNewTab && activeTab.subagentId === openSubId))}
        {:else}
          <div class="rp-bar"><div class="rp-row-l">{#if activeTab.fromNewTab}{@render backNewTabBtn(activeTab.id)}{/if}<span class="row-title">Subagents</span></div>{#if pausedSubs.length > 0}<button type="button" class="btn" data-sub-resume-paused="1" disabled={subBusy} onclick={() => void resumeAllPaused()}>Resume paused ({pausedSubs.length})</button>{/if}</div>
          <div class="rp-scroll"><div class="flat-list">{#each orderedSubs as s (s.id)}<button type="button" class={['flat-row', !isSubWorking(s) && !isSubOwnerWaiting(s) && 'is-read']} data-subagent-row={s.id} onclick={() => selectSub(s, false)}><span class="row-title">{cleanLabel(s.name) || 'Subagent'}</span><span class={['pill', isSubError(s) || isSubOwnerWaiting(s) ? 'alert' : isSubWorking(s) ? 'accent' : '']}>{isSubError(s) ? 'Error' : isSubOwnerWaiting(s) ? 'Waiting' : isSubWorking(s) ? 'Working' : s.status === 'needs' || s.status === 'idle' ? 'Paused' : 'Done'}</span></button>{:else}<div class="muted rp-pad">No subagents yet.</div>{/each}</div></div>
        {/if}
      </div>
    {:else if activeTab.kind === 'inspector' && activeTab.taskId && devMode}<DevInspectorPane taskId={activeTab.taskId} />{/if}
  </div>
</aside>
<style>
  .rp-fs-btn { margin-left: auto; flex: none; } .rp-stack { display: flex; flex-direction: column; gap: 12px; } .rp-sec { display: flex; flex-direction: column; gap: 6px; }
  .rp-sec-hd { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 0 2px; }
  .rp-sec-btn { font-size: var(--t-meta); font-weight: 500; color: var(--muted); padding: 0; } .rp-sec-btn:hover { color: var(--text); }
  .rp-bar { display: flex; align-items: center; justify-content: space-between; gap: 6px; padding: 8px 10px; border-bottom: 1px solid var(--line); }
  .rp-row-l, .rp-acts { display: flex; align-items: center; gap: 6px; min-width: 0; } .rp-row-l { flex: 1; } .rp-acts { flex: none; }
  .rp-pad { padding: 8px 4px; } .rp-more { color: var(--muted); font-size: var(--t-meta); } .rp-tree-row { padding-top: 7px; padding-bottom: 7px; }
  .rp-chips { display: flex; align-items: center; gap: 6px; padding: 6px 10px; border-bottom: 1px solid var(--line); overflow-x: auto; flex: none; }
  .rp-chip { flex: none; border: 1px solid var(--line); background: var(--bg); color: var(--muted); } .rp-chip:hover { color: var(--text); border-color: var(--strong); }
  .rp-frame { flex: 1; border: 0; background: var(--bg); }
</style>
