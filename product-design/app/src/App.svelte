<script lang="ts">
  import { onMount } from 'svelte';
  import { fetchAddonsMarketplace } from './lib/api/client.js';
  import { hiveNative } from './lib/bridge.js';
  import { hiveStore, type createHiveStore } from './lib/stores/hive.svelte.js';
  import { rightPanelStore, supportsRightSidebar, type createRightPanelStore } from './lib/stores/rightPanel.svelte.js';
  import type { InlineQuotePayload } from './lib/types/composer.js';
  import BottomDockComposer from './components/composer/BottomDockComposer.svelte';
  import TaskDetailView from './components/inspector/TaskDetailView.svelte';
  import RightPanel from './components/right-panel/RightPanel.svelte';
  import SettingsView from './components/settings/SettingsView.svelte';
  import ImageLightbox from './components/shared/ImageLightbox.svelte';
  import TaskContextMenu from './components/shared/TaskContextMenu.svelte';
  import CommandSearchModal from './components/shell/CommandSearchModal.svelte';
  import Sidebar from './components/shell/Sidebar.svelte';
  import TopBar from './components/shell/TopBar.svelte';
  import HomeView from './components/views/HomeView.svelte';
  import ProjectView from './components/views/ProjectView.svelte';

  let { store = hiveStore, rp = rightPanelStore, disablePolling = false }: { store?: ReturnType<typeof createHiveStore>; rp?: ReturnType<typeof createRightPanelStore>; disablePolling?: boolean } = $props();
  let composerRef = $state<{ insertInlineQuote: (q: InlineQuotePayload) => void } | null>(null);
  let lastQSeq = 0, addons = $state<Array<{ slug: string; title: string; installed?: boolean }>>([]), searchOpen = $state(false);

  $effect(() => { const pq = store.pendingQuote; if (pq && pq.seq !== lastQSeq && composerRef) { lastQSeq = pq.seq; composerRef.insertInlineQuote(pq.quote); } });
  $effect(() => { if (store.route === 'addons') fetchAddonsMarketplace().then((r) => { addons = r.addons ?? []; }).catch(() => {}); });
  onMount(() => {
    if (disablePolling) return;
    void store.refreshState(true); void store.syncDevMode();
    const poll = setInterval(() => { if (document.visibilityState === 'visible') void store.refreshState(); }, 4000);
    const tick = setInterval(() => store.tickNow(), 1000);
    const offNav = hiveNative.on('nav:open', (ev) => { if (ev.taskId) store.openTask(ev.taskId); else if (ev.project) store.openProject(ev.project); });
    const offVoice = hiveNative.on('voice:transcript', (ev) => { if (ev.text) store.queueQuote({ id: `v-${Date.now()}`, kind: 'text', label: ev.text.slice(0, 28), text: ev.text }); });
    return () => { clearInterval(poll); clearInterval(tick); offNav(); offVoice(); };
  });

  const canShowRight = $derived(supportsRightSidebar(store.route, store.projectSlug));
  const rightOpen = $derived(canShowRight && rp.isOpen(store.route, store.projectSlug));
  const currentPanel = $derived(canShowRight ? rp.getState(store.projectSlug) : null);
</script>
<svelte:window onkeydown={(e) => { if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'k') { e.preventDefault(); searchOpen = !searchOpen; } else if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key === '\\' && canShowRight) { e.preventDefault(); rp.toggleOpen(store.projectSlug); } }} />
<div class="app-shell">
  <Sidebar route={store.route} projectSlug={store.projectSlug} projects={store.projects} tasks={store.visibleTasks} devMode={store.devMode} onhome={() => { store.route = 'home'; }} onproject={(s) => store.openProject(s)} onaddons={() => { store.route = 'addons'; }} onsettings={() => store.openSettings('general')} onsearch={() => { searchOpen = true; }} />
  <div class="main-col">
    <TopBar route={store.route} projectSlug={store.projectSlug} projectTab={store.projectTab} {rightOpen} onselecttab={(t) => { store.projectTab = t; }} ontoggleright={() => { if (canShowRight) rp.toggleOpen(store.projectSlug); }} />
    <main class="workspace-scroll">
      {#if store.route === 'home'}
        <HomeView projects={store.projects} tasks={store.visibleTasks} now={store.now} onopenproject={(s) => store.openProject(s)} onopentask={(id) => store.openTask(id)} oncontextmenu={(m) => { store.contextMenu = m; }} />
      {:else if store.route === 'project' && store.selectedTask}
        <TaskDetailView task={store.selectedTask} outcome={store.getOutcome(store.selectedTask.id)} loading={store.isOutcomeLoading(store.selectedTask.id)} devMode={store.devMode} now={store.now} onback={() => { store.selectedTaskId = null; }} onopenfile={(o) => { if (store.projectSlug) rp.openFile(store.projectSlug, { path: o.path, taskId: o.taskId, inlineDiff: o.diff }); }} onopeninspector={(tid) => { if (store.projectSlug && store.devMode) rp.openInspector(store.projectSlug, tid); }} oneditsettings={(f) => store.openSettings('rules', f)} onlightbox={(img) => { store.lightbox = img; }} onquote={(q) => store.queueQuote(q)} />
      {:else if store.route === 'project'}
        <ProjectView projectSlug={store.projectSlug} tab={store.projectTab} tasks={store.projectTasks} prompts={store.getTimeline(store.projectSlug)} now={store.now} onopentask={(id) => store.openTask(id)} onopenfile={(o) => { if (store.projectSlug) rp.openFile(store.projectSlug, { path: o.path, inlineDiff: o.diff }); }} oncontextmenu={(m) => { store.contextMenu = m; }} />
      {:else if store.route === 'addons'}
        <div class="col-wrap" data-view="addons"><div class="flat-list">{#each addons as a (a.slug)}<div class="flat-row"><span class="row-title">{a.title}</span><span class="pill">{a.installed ? 'Installed' : 'Available'}</span></div>{:else}<div class="muted" style="padding:12px 0">No add-ons available yet.</div>{/each}</div></div>
      {:else if store.route === 'settings'}
        <SettingsView tab={store.settingsTab} focus={store.settingsFocus} devMode={store.devMode} ontab={(t) => { store.settingsTab = t; }} ondevmode={(n) => void store.toggleDevMode(n)} />
      {/if}
    </main>
    {#if store.route === 'home' || store.route === 'project'}
      <div class="dock-wrap"><div class="dock-inner"><BottomDockComposer bind:this={composerRef} target={store.composerTarget} devMode={store.devMode} onsubmit={(p) => void store.handleComposerSubmit(p)} ondictate={() => void hiveNative.voice.toggle('composer')} /></div></div>
    {/if}
  </div>
  {#if rightOpen && currentPanel}
    <RightPanel projectSlug={store.projectSlug} panel={currentPanel} subagents={store.subagentsForProject(store.projectSlug)} devMode={store.devMode} onnewtab={() => rp.openNewTab(store.projectSlug)} onactivate={(id) => rp.activateTab(store.projectSlug, id)} onclose={(id) => rp.closeTab(store.projectSlug, id)} onresize={(w) => rp.setWidth(store.projectSlug, w)} onlaunch={(k) => k === 'files' ? rp.openFiles(store.projectSlug, true) : k === 'terminal' ? rp.openTerminal(store.projectSlug, true) : k === 'browser' ? rp.openBrowser(store.projectSlug, '', true) : rp.openSubagents(store.projectSlug, undefined, true)} onback={(id) => rp.returnToNewTab(store.projectSlug, id)} onopenfile={(o) => rp.openFile(store.projectSlug, { path: o.path, inlineDiff: o.diff })} onfocussubagent={(sub) => { store.focusedSubagent = sub; }} onquote={(q) => store.queueQuote(q)} />
  {/if}
</div>
<TaskContextMenu menu={store.contextMenu} onopen={(id) => store.openTask(id)} ontoggleread={(id, markRead) => void store.toggleTaskRead(id, markRead)} onclose={() => { store.contextMenu = null; }} />
<ImageLightbox image={store.lightbox} onclose={() => { store.lightbox = null; }} onquote={(img) => store.queueQuote({ id: `img-${Date.now()}`, kind: 'image', label: img.alt, src: img.src })} />
<CommandSearchModal open={searchOpen} projects={store.projects} tasks={store.visibleTasks} activeProject={store.projectSlug} devMode={store.devMode} onclose={() => { searchOpen = false; }} onopenhome={() => { store.route = 'home'; }} onopenaddons={() => { store.route = 'addons'; }} onopenproject={(s, tab) => store.openProject(s, tab)} onopentask={(id, hint) => store.openTask(id, hint)} onopensettings={(t, f) => store.openSettings(t, f)} />
