<script lang="ts">
  import { onMount } from 'svelte';
  import { fetchSubagentById } from './lib/api/client.js';
  import { hiveNative, type HiveNativeBridge, type NativeHostStatus } from './lib/bridge.js';
  import { canonicalProjectSlug, hiveStore, isRowCloud, type createHiveStore } from './lib/stores/hive.svelte.js';
  import { rightPanelStore, supportsRightSidebar, type createRightPanelStore } from './lib/stores/rightPanel.svelte.js';
  import type { InlineQuotePayload } from './lib/types/composer.js';
  import type { ProjectTab, SettingsTab } from './lib/types/hive.js';
  import { formatFolderDisplay } from './lib/utils/composer-runtime.js';
  import { bindDraftListeners } from './lib/utils/drafts.js';
  import { cleanLabel, isTaskDone, isTaskInProgress, isTaskUnread } from './lib/utils/format.js';
  import { parseHiveLink } from './lib/utils/hive-links.js';
  import BottomDockComposer from './components/composer/BottomDockComposer.svelte';
  import TaskDetailView from './components/inspector/TaskDetailView.svelte';
  import RightPanel from './components/right-panel/RightPanel.svelte';
  import SettingsView from './components/settings/SettingsView.svelte';
  import ImageLightbox from './components/shared/ImageLightbox.svelte';
  import TaskContextMenu from './components/shared/TaskContextMenu.svelte';
  import ApprovalsBanner from './components/shell/ApprovalsBanner.svelte';
  import AuthGate from './components/shell/AuthGate.svelte';
  import CommandSearchModal from './components/shell/CommandSearchModal.svelte';
  import Sidebar from './components/shell/Sidebar.svelte';
  import TopBar from './components/shell/TopBar.svelte';
  import AddonsView from './components/views/AddonsView.svelte';
  import HomeView from './components/views/HomeView.svelte';
  import ProjectView from './components/views/ProjectView.svelte';

  let { store = hiveStore, rp = rightPanelStore, nativeBridge = hiveNative, disablePolling = false }: { store?: ReturnType<typeof createHiveStore>; rp?: ReturnType<typeof createRightPanelStore>; nativeBridge?: HiveNativeBridge; disablePolling?: boolean } = $props();
  let composerRef = $state<{ insertInlineQuote: (q: InlineQuotePayload) => void; insertPlainText?: (t: string) => void } | null>(null);
  let dockInnerEl = $state<HTMLDivElement | null>(null), lastQSeq = 0, searchOpen = $state(false);
  let mobileDrawerOpen = $state(false), ttsSpeaking = $state(false), updateAvailable = $state(false), updateVersion = $state(''), updateDetail = $state(''), hostUpdateInstalling = $state(false), localUpdatePending = $state(false), hostStatus = $state<NativeHostStatus | null>(null), folderPrompt = $state<{ taskId: number; title: string; path: string } | null>(null);
  const updateInstalling = $derived(hostUpdateInstalling || localUpdatePending), applyHostStatus = (st: NativeHostStatus | null | undefined): void => { if (!st) return; hostStatus = st; updateAvailable = Boolean(st.updateAvailable); updateVersion = st.updateVersion ?? ''; updateDetail = st.updateDetail ?? ''; if (typeof st.updateInstalling === 'boolean') hostUpdateInstalling = st.updateInstalling; };
  const focusComposerEditor = (): void => { queueMicrotask(() => (dockInnerEl?.querySelector<HTMLElement>('.dock-editor') ?? document.querySelector<HTMLElement>('.dock-editor'))?.focus()); };
  const insertPlainTextIntoComposer = (raw: string): void => { const text = raw.trim(); if (!text) return; if (composerRef?.insertPlainText) { composerRef.insertPlainText(text); return; } const ed = dockInnerEl?.querySelector<HTMLElement>('.dock-editor') ?? document.querySelector<HTMLElement>('.dock-editor'); if (!ed) return; ed.appendChild(ed.ownerDocument.createTextNode(`${ed.textContent && !/\s$/.test(ed.textContent) ? ' ' : ''}${text}`)); ed.dispatchEvent(new Event('input', { bubbles: true })); };
  const flushLiveComposerDraft = (): void => { (dockInnerEl?.querySelector<HTMLElement>('.dock-editor') ?? document.querySelector<HTMLElement>('.dock-editor'))?.dispatchEvent(new Event('input', { bubbles: true })); };
  const syncViewportVars = (): void => { const vv = window.visualViewport, h = Math.round(vv?.height || window.innerHeight || 0), t = Math.max(0, Math.round(vv?.offsetTop || 0)); if (h > 0) document.documentElement.style.setProperty('--vv-h', `${h}px`); document.documentElement.style.setProperty('--vv-top', `${t}px`); };

  const SETTINGS_TABS = new Set<SettingsTab>(['general', 'devices', 'ai', 'voice', 'proposals', 'rules', 'knowledge', 'advanced']);
  const PROJECT_TABS = new Set<ProjectTab>(['prompts', 'not_started', 'in_progress', 'done']);
  function openSettingsByFocus(raw: string): void {
    const f = String(raw || '').trim();
    if (/^(?:memory|m):(\d+)$/i.test(f)) store.openSettings('knowledge', f.replace(/^memory:/i, 'm:'));
    else if (/^(?:object|bug[_-]?class|o):(\d+)$/i.test(f)) store.openSettings('knowledge', f.replace(/^(?:object|bug[_-]?class):/i, 'o:'));
    else if (/^(?:device|node):/i.test(f)) store.openSettings('devices', f.replace(/^node:/i, 'device:'));
    else if (/^(?:vault|credential):/i.test(f)) store.openSettings('rules', f.replace(/^credential:/i, 'vault:'));
    else store.openSettings('rules', f.replace(/^rule:/i, 'r:'));
  }
  function ensureProjectWorkspace(pref?: string): string {
    const canon = pref ? (canonicalProjectSlug(pref, store.state.projects) || pref) : '', slug = canon || store.projectSlug || store.projects[0]?.slug || '';
    if (slug && (store.route !== 'project' || !store.projectSlug || (canon && canon.toLowerCase() !== store.projectSlug.toLowerCase()))) store.openProject(slug);
    return slug;
  }
  function openHiveLink(raw: string): void {
    const p = parseHiveLink(raw); if (!p) { if (/^https?:\/\//i.test(raw.trim())) void nativeBridge.fs.openExternal(raw.trim()); return; }
    if (p.kind === 'memory') store.openSettings('knowledge', `m:${p.id}`);
    else if (p.kind === 'object') store.openSettings('knowledge', `o:${p.id}`);
    else if (p.kind === 'device') store.openSettings('devices', `device:${p.id}`);
    else if (p.kind === 'vault') store.openSettings('rules', `vault:${p.domain}`);
    else if (p.kind === 'rule') store.openSettings('rules', `r:${p.id}`);
    else if (p.kind === 'project') { const nt = (p.tab ?? '').trim().toLowerCase().replace(/-/g, '_') as ProjectTab; store.openProject(canonicalProjectSlug(p.slug, store.state.projects) || p.slug, PROJECT_TABS.has(nt) ? nt : 'prompts'); }
    else if (p.kind === 'task') store.openTask(p.id);
    else if (p.kind === 'commit') { const sl = ensureProjectWorkspace(p.project); if (sl) rp.openCommit(sl, p.sha); }
    else if (p.kind === 'subagent') {
      const local = store.findSubagentById(p.id);
      if (local) { const sl = ensureProjectWorkspace(p.project || local.project); if (sl) rp.openSubagentTab(sl, { id: local.id || p.id, name: local.name, task_id: p.taskId ?? local.task_id ?? 0 }); return; }
      void fetchSubagentById(p.id).catch(() => null).then((res) => {
        const subObj = res?.subagent as { name?: string; title?: string } | undefined;
        const sl = ensureProjectWorkspace(p.project || res?.project || ''), nm = cleanLabel(subObj?.name || subObj?.title || p.id) || 'Subagent';
        if (sl) rp.openSubagentTab(sl, { id: p.id, name: nm, task_id: p.taskId ?? (Number(res?.task_id) > 0 ? Number(res!.task_id) : 0) });
      });
    } else if (p.kind === 'file') { const sl = ensureProjectWorkspace(p.project); if (sl) rp.openFile(sl, { path: p.path, ...(p.line ? { line: p.line } : {}), ...(p.commit ? { commit: p.commit } : {}), ...(store.selectedTaskId ? { taskId: store.selectedTaskId } : {}) }); }
    else if (p.kind === 'app') { if (store.route === 'project' && store.projectSlug) rp.openBrowser(store.projectSlug, `/app/${encodeURIComponent(p.slug)}`); else store.route = 'addons'; }
    else if (p.kind === 'addons') store.route = 'addons';
    else if (p.kind === 'settings') { const nt = (p.tab ?? '').trim().toLowerCase(); store.openSettings(nt === 'design' ? 'design' : (SETTINGS_TABS.has(nt as SettingsTab) ? (nt as SettingsTab) : 'general'), p.focus ?? ''); }
    else if (p.kind === 'knowledge') store.openSettings('knowledge', p.focus ?? '');
    else if (p.kind === 'home') { store.route = 'home'; store.selectedTaskId = null; }
  }

  $effect(() => { const pq = store.pendingQuote; if (pq && pq.seq !== lastQSeq && composerRef) { lastQSeq = pq.seq; composerRef.insertInlineQuote(pq.quote); } });
  onMount(() => {
    document.documentElement.dataset.platform = nativeBridge.platform;
    syncViewportVars();
    if (nativeBridge.platform === 'mac') void nativeBridge.host.status().then(applyHostStatus).catch(() => {});
    const onResize = () => syncViewportVars(), onOnline = () => { void store.flushOutbox(); }, onHash = () => store.applyUrlDeepLink();
    window.addEventListener('resize', onResize, { passive: true }); window.visualViewport?.addEventListener('resize', onResize, { passive: true }); window.visualViewport?.addEventListener('scroll', onResize, { passive: true }); window.addEventListener('online', onOnline); window.addEventListener('hashchange', onHash); window.addEventListener('popstate', onHash);
    const offNav = nativeBridge.on('nav:open', (ev) => {
      if (ev.url && parseHiveLink(ev.url)) openHiveLink(ev.url);
      else if (ev.taskId) store.openTask(ev.taskId);
      else if (ev.project) store.openProject(ev.project);
      else if (ev.route === 'home') { store.route = 'home'; store.selectedTaskId = null; }
      else if (ev.route === 'settings') store.openSettings('general');
      else if (ev.route === 'addons') store.route = 'addons';
      else if (ev.route === 'knowledge') store.openSettings('knowledge');
      else if (ev.route === 'terminal') {
        const slug = store.projectSlug || store.projects[0]?.slug || '';
        if (slug) {
          if (store.route !== 'project' || store.projectSlug !== slug) store.openProject(slug);
          rp.openTerminal(slug);
        }
      } else if (ev.route === 'toggleRightPanel') {
        if (supportsRightSidebar(store.route, store.projectSlug)) rp.toggleOpen(panelScope);
      }
      if (ev.focusComposer) focusComposerEditor();
    });
    const offVoice = nativeBridge.on('voice:transcript', (ev) => { if (ev.text && (!ev.target || ev.target === 'composer')) insertPlainTextIntoComposer(ev.text); });
    const offFlush = nativeBridge.on('app:flushDrafts', () => flushLiveComposerDraft());
    const offTts = nativeBridge.on('tts:state', (ev) => { ttsSpeaking = Boolean(ev.speaking); });
    const offHost = nativeBridge.on('host:status', (ev) => applyHostStatus(ev));
    const offDrafts = bindDraftListeners(() => store.refreshDrafts());
    let poll: ReturnType<typeof setInterval> | null = null, tick: ReturnType<typeof setInterval> | null = null;
    if (!disablePolling) { void store.bootAuth(); poll = setInterval(() => { if (document.visibilityState === 'visible' && store.authStatus === 'authenticated') void store.refreshState(); }, 4000); tick = setInterval(() => store.tickNow(), 1000); }
    return () => { if (poll) clearInterval(poll); if (tick) clearInterval(tick); window.removeEventListener('resize', onResize); window.visualViewport?.removeEventListener('resize', onResize); window.visualViewport?.removeEventListener('scroll', onResize); window.removeEventListener('online', onOnline); window.removeEventListener('hashchange', onHash); window.removeEventListener('popstate', onHash); offNav(); offVoice(); offFlush(); offTts(); offHost(); offDrafts(); };
  });
  async function handleAssignFolder(taskId: number, title: string): Promise<void> { if (nativeBridge.capabilities.folderPicker) { const p = await nativeBridge.fs.pickFolder(`Assign folder for ${title}`); if (p) await store.assignFolderAction(taskId, p); return; } folderPrompt = { taskId, title, path: '' }; }
  async function handleInstallUpdate(): Promise<void> { if (updateInstalling) return; localUpdatePending = true; try { if (updateAvailable && !updateVersion) await nativeBridge.update.restartToApply(); else await nativeBridge.update.install(); } finally { localUpdatePending = false; } }
  const macTccMissing = $derived(hostStatus?.tccMissing ?? []);
  const showMacHostBanner = $derived(nativeBridge.platform === 'mac' && Boolean(hostStatus) && (!hostStatus!.connected || macTccMissing.length > 0 || hostStatus!.mode === 'local'));
  const waitingCount = $derived(store.projectSlug ? (store.projectWaitingBySlug[store.projectSlug.toLowerCase()] ?? 0) : (store.activeSession?.waiting ?? 0)), inProgressCount = $derived(store.projectTasks.filter(isTaskInProgress).length), unreadDoneCount = $derived(store.projectTasks.filter((t) => isTaskDone(t) && isTaskUnread(t)).length);
  const activeRepTask = $derived(store.selectedTask ?? store.projectTasks.find((t) => t.status === 'working' || t.status === 'needs') ?? store.projectTasks[0] ?? null), activeIsCloud = $derived(isRowCloud(store.activeProject, store.projectTasks, store.vmConnected));
  const inTaskDetail = $derived(store.route === 'project' && Boolean(store.selectedTask)), activeProjectLabel = $derived(store.projectSlug ? store.projectLabelFor(store.projectSlug) : (store.activeSession?.title ?? ''));
  const inStandaloneSession = $derived(store.route === 'project' && !store.projectSlug && Boolean(store.selectedSessionKey));
  const closeTaskDetail = (): void => { store.closeTaskDetail(); };
  const canClearComposerTarget = $derived(Boolean(store.focusedSubagent)), clearComposerTarget = (): void => { if (store.focusedSubagent) store.focusedSubagent = null; };
  const composerActiveTask = $derived(store.route === 'project' ? (store.selectedTask ?? (activeRepTask?.session_is_external ? null : activeRepTask)) : null), composerFolderLabel = $derived(store.route === 'project' ? formatFolderDisplay(store.activeProject?.path, store.projectSlug) : '');

  const panelScope = $derived(store.projectSlug || (store.selectedSessionKey ? `session:${store.selectedSessionKey}` : (store.selectedTaskId ? `task:${store.selectedTaskId}` : '')));
  const canShowRight = $derived(supportsRightSidebar(store.route, store.projectSlug));
  const rightOpen = $derived(canShowRight && rp.isOpen(store.route, panelScope));
  const currentPanel = $derived(canShowRight ? rp.getState(panelScope) : null);
  const isToggleRightPanelKey = (e: KeyboardEvent): boolean => {
    if (e.isComposing || e.shiftKey) return false;
    const k = e.key.toLowerCase();
    if ((e.metaKey || e.ctrlKey) && !e.altKey && (e.key === '\\' || e.code === 'Backslash')) return true;
    if ((e.metaKey || e.ctrlKey) && e.altKey && (e.code === 'KeyB' || k === 'b' || e.key === '∫' || e.code === 'KeyS' || k === 's' || e.key === 'ß')) return true;
    return false;
  };
  const formatBoundaryError = (err: unknown): string => (err instanceof Error ? err.message : String(err || 'Unexpected rendering error.')).slice(0, 260);
  function reportClientError(scope: string, err: unknown): void {
    const message = formatBoundaryError(err), stack = err instanceof Error ? String(err.stack ?? '').slice(0, 1200) : '';
    console.error(`[hive:${scope}]`, err);
    try { (window as unknown as { webkit?: { messageHandlers?: { hiveErrorLog?: { postMessage: (v: unknown) => void } } } }).webkit?.messageHandlers?.hiveErrorLog?.postMessage({ kind: `boundary:${scope}`, message, stack, source: window.location?.hash || '' }); } catch {}
  }
</script>
<svelte:window onkeydown={(e) => { if (e.key === 'Escape') { if (ttsSpeaking) { e.preventDefault(); void nativeBridge.tts.stop(); ttsSpeaking = false; return; } if (folderPrompt) { folderPrompt = null; return; } if (mobileDrawerOpen) { mobileDrawerOpen = false; return; } } if (store.authStatus !== 'authenticated' || e.isComposing) return; if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'k') { e.preventDefault(); searchOpen = !searchOpen; } else if (canShowRight && !searchOpen && !folderPrompt && !store.lightbox && isToggleRightPanelKey(e)) { e.preventDefault(); rp.toggleOpen(panelScope); } }} />
{#if store.authStatus !== 'authenticated'}
  <AuthGate checking={store.authStatus === 'checking'} error={store.authError} onlogin={(k) => store.login(k)} onretry={() => store.bootAuth()} />
{:else}
<div class={['app-shell', mobileDrawerOpen && 'drawer-open']}>
  {#if mobileDrawerOpen}<button type="button" class="mob-scrim" aria-label="Close navigation" onclick={() => { mobileDrawerOpen = false; }}></button>{/if}
  <Sidebar route={store.route} projectSlug={store.projectSlug} selectedTaskId={store.selectedTaskId} selectedSessionKey={store.selectedSessionKey} projects={store.projects} sessions={store.standaloneSessions} tasks={store.visibleTasks} projectWaitingBySlug={store.projectWaitingBySlug} projectDraftSlugs={store.projectDraftSlugs} draftTaskIds={store.draftTaskIds} homeWaitingCount={store.homeWaitingCount} vmConnected={store.vmConnected} devMode={store.devMode} {ttsSpeaking} {updateAvailable} {updateVersion} {updateInstalling} {updateDetail} onhome={() => { store.route = 'home'; }} onproject={(s) => store.openProject(s)} onsession={(tid) => store.openTask(tid)} onsessionselect={(k) => store.openSession(k)} onaddons={() => { store.route = 'addons'; }} onsettings={() => store.openSettings('general')} onsearch={() => { searchOpen = true; }} onstoptts={() => { void nativeBridge.tts.stop(); ttsSpeaking = false; }} oninstallupdate={() => void handleInstallUpdate()} onmarkallread={(sl) => void store.markAllReadAction(sl)} onpark={(tid) => void store.parkTaskAction(tid)} onresume={(tid) => void store.resumeTaskAction(tid)} onparkproject={(sl) => void store.parkProjectAction(sl)} onresumeproject={(sl) => void store.resumeProjectAction(sl)} onassignfolder={(tid, t) => void handleAssignFolder(tid, t)} ontransfer={(tid, tgt) => void store.transferSessionAction(tid, tgt)} oncopypath={(p) => void nativeBridge.clipboard.writeText(p)} onarchiveproject={(sl) => void store.archiveProjectAction(sl)} onretiresession={(tid) => void store.retireSessionAction(tid)} onclosemobile={() => { mobileDrawerOpen = false; }} />
  <div class="main-col">
    <TopBar route={store.route} projectSlug={store.projectSlug} projectLabel={activeProjectLabel} {inTaskDetail} hidePrompts={inStandaloneSession} projectTab={store.projectTab} {rightOpen} {waitingCount} {inProgressCount} {unreadDoneCount} tabDrafts={store.activeTabDrafts} activeTaskHasDraft={Boolean(store.selectedTask && store.draftTaskIds.has(store.selectedTask.id))} isCloud={activeIsCloud} canTransfer={Boolean(activeRepTask)} taskStepper={store.selectedTask ? store.taskStepper : null} onselecttab={(t) => { store.projectTab = t; }} onbacktask={closeTaskDetail} ontoggleright={() => { if (canShowRight) rp.toggleOpen(panelScope); }} onmarkallread={() => void store.markAllReadAction(store.projectSlug || undefined, inStandaloneSession ? store.selectedSessionKey : undefined)} ontransfer={(tgt) => { if (activeRepTask) void store.transferSessionAction(activeRepTask.id, tgt); }} onsteptask={(d) => { store.stepTask(d); }} onopenmobile={() => { mobileDrawerOpen = !mobileDrawerOpen; }} />
    {#if showMacHostBanner && hostStatus}
      <div class="host-banner" role="status" data-mac-host-banner="1">
        {#if !hostStatus.connected}
          <div class="host-banner-row" data-host-banner-kind="offline">
            <span class="host-banner-msg">{hostStatus.notice || 'Unable to reach Hive server'}</span>
            <div class="host-banner-acts">
              <button type="button" class="btn" data-host-action="retry" onclick={() => void nativeBridge.host.retryConnection()}>Retry connection</button>
              <button type="button" class="btn" data-host-action="run-local" onclick={() => void nativeBridge.host.runLocally()}>Run locally</button>
              <button type="button" class="btn ghost" data-host-action="restart" onclick={() => void nativeBridge.host.restartApp()}>Restart Hive</button>
            </div>
          </div>
        {:else if hostStatus.mode === 'local'}
          <div class="host-banner-row" data-host-banner-kind="local">
            <span class="host-banner-msg">{hostStatus.notice || 'Running locally on this Mac'}</span>
            <div class="host-banner-acts">
              <button type="button" class="btn" data-host-action="reconnect-vm" onclick={() => void nativeBridge.host.reconnectToCloudVm()}>Reconnect to Cloud VM</button>
            </div>
          </div>
        {/if}
        {#if macTccMissing.length > 0}
          <div class="host-banner-row" data-host-banner-kind="tcc">
            <span class="host-banner-msg">Permissions needed: {macTccMissing.join(', ')}</span>
            <div class="host-banner-acts">
              <button type="button" class="btn" data-host-action="open-privacy" onclick={() => void nativeBridge.host.openPrivacySettings()}>Open Privacy Settings</button>
              <button type="button" class="btn ghost" data-host-action="dismiss-tcc" onclick={() => void nativeBridge.host.dismissTcc()}>Dismiss</button>
            </div>
          </div>
        {/if}
      </div>
    {/if}
    <main class="workspace-scroll">
      {#if (store.route === 'home' || store.route === 'project') && store.approvals.length > 0}<div class="col-wrap"><ApprovalsBanner approvals={store.approvals} tasks={store.visibleTasks} projects={store.projects} onopentask={(id) => store.openTask(id)} onrespond={(id, dec, cmt) => store.respondApprovalAction(id, dec, cmt)} /></div>{/if}
      {#key `${store.route}:${store.projectSlug}:${store.projectTab}:${store.selectedTaskId ?? ''}:${store.selectedSessionKey}`}
        <svelte:boundary onerror={(e) => reportClientError('workspace', e)}>
          {#if store.route === 'home'}
            <HomeView projects={store.projects} tasks={store.visibleTasks} now={store.now} homeWaitingCount={store.homeWaitingCount} onopenproject={(s) => store.openProject(s)} onopentask={(id) => store.openTask(id)} onpark={(id) => void store.parkTaskAction(id)} onmarkallread={() => void store.markAllReadAction()} oncontextmenu={(m) => { store.contextMenu = m; }} />
          {:else if store.route === 'project' && store.selectedTask}
            <TaskDetailView task={store.selectedTask} outcome={store.getOutcome(store.selectedTask.id)} subagent={store.subagentsForProject(store.projectSlug).find((s) => s.task_id === store.selectedTask!.id) ?? null} loading={store.isOutcomeLoading(store.selectedTask.id)} devMode={store.devMode} now={store.now} showInlineNav={false} stepper={store.taskStepper ? { index: store.taskStepper.index, total: store.taskStepper.total, canPrev: store.taskStepper.hasPrev, canNext: store.taskStepper.hasNext } : null} onback={closeTaskDetail} onopentask={(id) => store.openTask(id)} onstep={(d) => store.stepTask(d)} onpark={() => void store.refreshState(true)} onresume={() => void store.refreshState(true)} onsubmitting={(tid) => store.clearTaskNeedsOptimistic(tid)} onrollback={(tid) => store.rollbackTaskNeedsOptimistic(tid)} onsubmitted={(tid) => { store.commitTaskNeedsOptimistic(tid); void store.refreshState(true); void store.loadOutcome(tid, true); }} ontoggleread={(tid, reviewed) => void store.toggleTaskRead(tid, reviewed)} onarchive={(tid) => void store.archiveTaskAction(tid)} onopenfile={(o) => { rp.openFile(panelScope, { path: o.path, taskId: o.taskId, commit: o.commit, inlineDiff: o.diff, line: o.line }); }} onopeninspector={(tid) => { if (store.devMode) rp.openInspector(panelScope, tid); }} oneditsettings={openSettingsByFocus} onopenhivelink={openHiveLink} onlightbox={(img) => { store.lightbox = img; }} onquote={(q) => store.queueQuote(q)} />
          {:else if store.route === 'project'}
            <ProjectView projectSlug={store.projectSlug || store.selectedSessionKey} tab={store.projectTab} tasks={store.projectTasks} prompts={store.projectSlug ? store.getTimeline(store.projectSlug) : []} now={store.now} {unreadDoneCount} draftTaskIds={store.draftTaskIds} canLoadOlder={Boolean(store.projectSlug)} onopentask={(id) => store.openTask(id)} onopenfile={(o) => { rp.openFile(panelScope, { path: o.path, commit: o.commit, inlineDiff: o.diff, line: o.line }); }} onopenhivelink={openHiveLink} oncontextmenu={(m) => { store.contextMenu = m; }} onmarkallread={() => void store.markAllReadAction(store.projectSlug || undefined, inStandaloneSession ? store.selectedSessionKey : undefined)} onresume={() => void store.refreshState(true)} onlightbox={(img) => { store.lightbox = img; }} onopensubagent={(sub) => { const tid = Number(sub.task_id) || Number(store.findSubagentById(sub.id)?.task_id) || 0; if (tid > 0) store.openTask(tid); else rp.openSubagentTab(panelScope, sub, false); }} onquote={(q) => store.queueQuote(q)} />
          {:else if store.route === 'addons'}
            <AddonsView />
          {:else if store.route === 'settings'}
            {#key store.settingsFocusSeq}<SettingsView tab={store.settingsTab} focus={store.settingsFocus} devMode={store.devMode} ontab={(t) => { store.settingsTab = t; }} ondevmode={(n) => void store.toggleDevMode(n)} />{/key}
          {/if}
          {#snippet failed(err, reset)}
            <div class="col-wrap" data-error-boundary="workspace" role="alert">
              <div class="outcome-card">
                <h2 class="sec-h">Couldn't load this view</h2>
                <p class="muted">{formatBoundaryError(err)}</p>
                <div style="display:flex;gap:8px;flex-wrap:wrap">
                  <button type="button" class="btn primary" data-boundary-retry="1" onclick={reset}>Retry</button>
                  <button type="button" class="btn" data-boundary-back="1" onclick={() => { if (store.selectedTaskId != null) closeTaskDetail(); else store.route = 'home'; }}>Back</button>
                </div>
              </div>
            </div>
          {/snippet}
        </svelte:boundary>
      {/key}
    </main>
    {#if store.route === 'home' || store.route === 'project'}
      <div class="dock-wrap"><div class="dock-inner" bind:this={dockInnerEl}>
        {#if store.outboxEntries.length > 0}<div class="outbox-bar" data-outbox-bar="1" role="status">{#each store.outboxEntries as e, ei (`${e.id}:${ei}`)}<div class="outbox-item" data-outbox-entry={e.id}><div class="outbox-info"><span class="outbox-status">Queued offline</span><span class="trunc">{e.text}</span></div><div class="outbox-acts"><button type="button" class="btn" data-outbox-retry={e.id} onclick={() => void store.flushOutbox()}>Retry</button><button type="button" class="btn ghost" data-outbox-discard={e.id} onclick={() => store.discardOutboxEntry(e.id)}>Discard</button></div></div>{/each}</div>{/if}
        <BottomDockComposer bind:this={composerRef} target={store.composerTarget} projectSlug={store.projectSlug} devMode={store.devMode} canQueue={store.canQueueComposer} activeTask={composerActiveTask} folderLabel={composerFolderLabel} runtimeCatalog={store.runtimeCatalog} runtimeSelection={store.runtimeSelection} oncleartarget={canClearComposerTarget ? clearComposerTarget : undefined} onpickfolder={composerActiveTask ? () => void handleAssignFolder(composerActiveTask.id, composerActiveTask.title) : undefined} onopenruntime={() => void store.refreshProviders(true)} onselectprovider={(id) => store.selectComposerProvider(id, composerActiveTask?.id)} onselectmodel={(m) => store.selectComposerModel(m, composerActiveTask?.id)} onselecteffort={(e) => store.selectComposerEffort(e, composerActiveTask?.id)} onpreviewimage={(img) => { store.lightbox = img; }} onsubmit={(p) => void store.handleComposerSubmit(p)} onqueue={(p) => void store.handleComposerSubmit(p, { queue: true })} ondictate={() => void nativeBridge.voice.toggle('composer')} />
      </div></div>
    {/if}
  </div>
  {#if rightOpen && currentPanel}
    {#key `${panelScope}:${currentPanel.activeTabId}`}
      <svelte:boundary onerror={(e) => reportClientError('right-panel', e)}>
        <RightPanel projectSlug={store.projectSlug} panel={currentPanel} subagents={store.subagentsForProject(store.projectSlug)} tasks={store.projectTasks} devMode={store.devMode} fullscreen={currentPanel.fullscreen} onnewtab={() => rp.openNewTab(panelScope)} onactivate={(id) => rp.activateTab(panelScope, id)} onclose={(id) => rp.closeTab(panelScope, id)} onresize={(w) => rp.setWidth(panelScope, w)} onlaunch={(k) => k === 'files' ? rp.openFiles(panelScope, true) : k === 'terminal' ? rp.openTerminal(panelScope, true) : rp.openBrowser(panelScope, '', true)} onback={(id) => rp.returnToNewTab(panelScope, id)} onopenfile={(o) => rp.openFile(panelScope, { path: o.path, commit: o.commit, inlineDiff: o.diff, line: o.line })} onopenhivelink={openHiveLink} onopensubagent={(sub, fromNewTab) => rp.openSubagentTab(panelScope, sub, Boolean(fromNewTab))} ontogglefullscreen={() => rp.toggleFullscreen(panelScope)} onopentask={(id) => store.openTask(id)} onupdatebrowser={(tabId, patch) => rp.updateBrowserTab(panelScope, tabId, patch)} onrefreshstate={() => void store.refreshState(true)} onfocussubagent={(sub) => { store.focusedSubagent = sub; }} onquote={(q) => store.queueQuote(q)} />
        {#snippet failed(err, reset)}
          <aside class="rp-aside" style={`width:${currentPanel.width}px`} data-error-boundary="right-panel" role="alert">
            <div class="rp-scroll" style="display:flex;flex-direction:column;gap:10px">
              <h2 class="sec-h">Panel couldn't load</h2>
              <p class="muted">{formatBoundaryError(err)}</p>
              <div style="display:flex;gap:8px;flex-wrap:wrap">
                <button type="button" class="btn primary" data-rp-boundary-retry="1" onclick={reset}>Retry</button>
                <button type="button" class="btn" data-rp-boundary-close="1" onclick={() => rp.setOpen(panelScope, false)}>Close panel</button>
              </div>
            </div>
          </aside>
        {/snippet}
      </svelte:boundary>
    {/key}
  {/if}
</div>
<TaskContextMenu menu={store.contextMenu} onopen={(id) => store.openTask(id)} ontoggleread={(id, markRead) => void store.toggleTaskRead(id, markRead)} onarchive={(id) => void store.archiveTaskAction(id)} onclose={() => { store.contextMenu = null; }} />
<ImageLightbox image={store.lightbox} onclose={() => { store.lightbox = null; }} onquote={(img) => store.queueQuote({ id: `img-${Date.now()}`, kind: 'image', label: img.alt, src: img.src })} />
{#if folderPrompt}<div class="folder-backdrop" role="presentation"><div class="folder-dialog" role="dialog" aria-modal="true" aria-label="Assign folder"><h2 class="sec-h">Assign folder to {folderPrompt.title}</h2><input type="text" class="in-field" placeholder="/path/to/project" aria-label="Folder path" bind:value={folderPrompt.path} /><div class="auth-acts"><button type="button" class="btn primary" disabled={!folderPrompt.path.trim()} onclick={() => { const fp = folderPrompt!; folderPrompt = null; void store.assignFolderAction(fp.taskId, fp.path.trim()); }}>Assign folder</button><button type="button" class="btn" onclick={() => { folderPrompt = null; }}>Cancel</button></div></div></div>{/if}
<CommandSearchModal open={searchOpen} projects={store.projects} tasks={store.visibleTasks} sessions={store.standaloneSessions} activeProject={store.projectSlug} devMode={store.devMode} onclose={() => { searchOpen = false; }} onopenhome={() => { store.route = 'home'; }} onopenaddons={() => { store.route = 'addons'; }} onopenproject={(s, tab) => store.openProject(s, tab)} onopentask={(id, hint) => store.openTask(id, hint)} onopensettings={(t, f) => store.openSettings((t ?? 'general') as SettingsTab, f)} />
{/if}
