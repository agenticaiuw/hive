<script lang="ts">
  import { fetchProjectFiles, fetchSubagentHistory, runProjectTerminal } from '../../lib/api/client.js';
  import { LAUNCHER_ITEMS, type ProjectRightPanelState } from '../../lib/stores/rightPanel.svelte.js';
  import type { InlineQuotePayload } from '../../lib/types/composer.js';
  import type { HiveSubagent, ProjectFileEntry } from '../../lib/types/hive.js';
  import { gitBadgeForStatus, sortProjectFilesGitFirst } from '../../lib/utils/diff.js';
  import { cleanLabel } from '../../lib/utils/format.js';
  import { normalizeActivitySteps } from '../../lib/utils/steps.js';
  import ActivityTimeline from '../inspector/ActivityTimeline.svelte';
  import DevInspectorPane from '../inspector/DevInspectorPane.svelte';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';
  import FullFileDiffViewer from './FullFileDiffViewer.svelte';

  let { projectSlug, panel, subagents, devMode, initialFiles, onnewtab, onactivate, onclose, onresize, onlaunch, onopenfile, onfocussubagent, onquote, onback }: {
    projectSlug: string; panel: ProjectRightPanelState; subagents: HiveSubagent[]; devMode: boolean; initialFiles?: ProjectFileEntry[];
    onnewtab: () => void; onactivate: (id: string) => void; onclose: (id: string) => void; onresize: (w: number) => void;
    onlaunch: (kind: 'files' | 'terminal' | 'browser' | 'subagents') => void; onopenfile: (opts: { path: string; diff?: string }) => void;
    onfocussubagent: (sub: { id: string; name: string } | null) => void; onquote: (q: InlineQuotePayload) => void; onback?: (tabId: string) => void;
  } = $props();
  const activeTab = $derived(panel.tabs.find((t) => t.id === panel.activeTabId) ?? panel.tabs[0] ?? null);
  let files = $state<ProjectFileEntry[]>([]), fileFilter = $state(''), termCmd = $state(''), termOut = $state(''), browserUrl = $state('');
  let openSubId = $state(''), subLog = $state<Array<Record<string, unknown>>>([]), subCursor = $state(0), showPast = $state(false);
  let lastAutoSubKey = '';
  $effect(() => {
    if (activeTab?.kind !== 'subagents') { if (openSubId) openSubId = ''; lastAutoSubKey = ''; return; }
    if (activeTab.subagentId) {
      const key = `${activeTab.id}:${activeTab.subagentId}`;
      if (lastAutoSubKey !== key) {
        const hit = subagents.find((s) => s.id === activeTab.subagentId);
        if (hit) { lastAutoSubKey = key; void openSub(hit); }
      }
    }
  });
  $effect(() => {
    if (initialFiles) { files = sortProjectFilesGitFirst(initialFiles); return; }
    if (activeTab?.kind !== 'files' || !projectSlug) return;
    let alive = true; fetchProjectFiles(projectSlug).then((r) => { if (alive) files = sortProjectFilesGitFirst(r.files ?? []); }).catch(() => {});
    return () => { alive = false; };
  });
  const fileRows = $derived((fileFilter.trim() ? files.filter((f) => f.path.toLowerCase().includes(fileFilter.trim().toLowerCase())) : files).map((f) => ({ f, gb: gitBadgeForStatus(f.git_status) })));
  const activeSubs = $derived(subagents.filter((s) => /^(working|running|active|needs)$/i.test(s.status)));
  const pastSubs = $derived(subagents.filter((s) => !/^(working|running|active|needs)$/i.test(s.status)));
  async function openSub(sub: HiveSubagent): Promise<void> {
    openSubId = sub.id; subLog = []; subCursor = 0; onfocussubagent({ id: sub.id, name: cleanLabel(sub.name) });
    if (sub.task_id) try { const r = await fetchSubagentHistory(sub.task_id, sub.id, 0); subLog = r.log ?? []; subCursor = r.cursor ?? 0; } catch {}
  }
  async function runCmd(): Promise<void> {
    const cmd = termCmd.trim(); if (!cmd) return;
    try { const r = await runProjectTerminal(projectSlug, cmd); termOut = `${termOut ? `${termOut}\n` : ''}$ ${cmd}\n${r.output ?? r.stdout ?? ''}${r.stderr ? `\n${r.stderr}` : ''}`; termCmd = ''; }
    catch (e) { termOut = `${termOut ? `${termOut}\n` : ''}${e instanceof Error ? e.message : 'Command failed.'}`; }
  }
  function startResize(e: PointerEvent): void {
    const sx = e.clientX, sw = panel.width, mv = (ev: PointerEvent): void => onresize(sw + (sx - ev.clientX));
    const up = (): void => { window.removeEventListener('pointermove', mv); window.removeEventListener('pointerup', up); };
    window.addEventListener('pointermove', mv); window.addEventListener('pointerup', up);
  }
</script>
{#snippet backNewTabBtn(tabId: string, onClick?: () => void)}
  <button type="button" class="icon-btn" data-rp-back-new-tab="1" aria-label="Back to New Tab" title="Back to New Tab" onclick={() => { if (onClick) onClick(); else onback?.(tabId); }}>
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="15 18 9 12 15 6"/></svg>
  </button>
{/snippet}
<aside class={['rp-aside', panel.fullscreen && 'fullscreen']} style={`width:${panel.width}px`} data-right-panel={projectSlug} aria-label="Project sidebar">
  <div class="rp-resize" onpointerdown={startResize} role="presentation"></div>
  <div class="rp-tabs">
    {#each panel.tabs as t (t.id)}<div class={['rp-tab', t.id === activeTab?.id && 'active']}><button type="button" class="trunc" onclick={() => onactivate(t.id)}>{t.title}</button><button type="button" class="faint" aria-label={`Close ${t.title}`} onclick={() => onclose(t.id)}>×</button></div>{/each}
    <button type="button" class="icon-btn" aria-label="New tab" data-rp-new-tab="1" onclick={onnewtab}>+</button>
  </div>
  <div class="rp-body">
    {#if !activeTab || activeTab.kind === 'empty'}
      <div class="rp-scroll" data-rp-launcher="1"><div class="flat-list">{#each LAUNCHER_ITEMS as it (it.kind)}<button type="button" class="flat-row" data-launcher-item={it.kind} onclick={() => onlaunch(it.kind)}><span class="row-title">{it.label}</span></button>{/each}</div></div>
    {:else if activeTab.kind === 'files'}
      <div class="rp-body" data-rp-files="1">
        <div style="display:flex;align-items:center;gap:6px;padding:8px 12px;border-bottom:1px solid var(--line)">{#if activeTab.fromNewTab}{@render backNewTabBtn(activeTab.id)}{/if}<input class="in-field" type="search" placeholder="Filter files…" bind:value={fileFilter} aria-label="Filter project files" /></div>
        <div class="rp-scroll"><div class="flat-list">
          {#each fileRows as r (r.f.path)}
            <button type="button" class="flat-row" data-file-entry={r.f.path} onclick={() => onopenfile({ path: r.f.path })}><span class="step-main"><FileTypeIcon path={r.f.path} /><code class="step-path">{r.f.path}</code></span><span class="row-end tabular">{#if r.f.added}<span class="diff-add">+{r.f.added}</span>{/if}{#if r.f.removed}<span class="diff-del">-{r.f.removed}</span>{/if}{#if r.gb}<span class="pill accent" data-git-badge={r.gb}>{r.gb}</span>{/if}</span></button>
          {:else}<div class="muted" style="padding:10px 0">No project files found.</div>{/each}
        </div></div>
      </div>
    {:else if activeTab.kind === 'file' && activeTab.path}
      <FullFileDiffViewer path={activeTab.path} {projectSlug} taskId={activeTab.taskId} commit={activeTab.commit} inlineDiff={activeTab.inlineDiff} initialLine={activeTab.line} {onquote} />
    {:else if activeTab.kind === 'terminal'}
      <div class="rp-body" data-rp-terminal="1">
        {#if activeTab.fromNewTab}<div style="display:flex;align-items:center;gap:6px;padding:8px 12px;border-bottom:1px solid var(--line)">{@render backNewTabBtn(activeTab.id)}<span class="muted">Terminal</span></div>{/if}
        <div class="rp-scroll" style="display:flex;flex-direction:column;gap:8px"><form style="display:flex;gap:6px" onsubmit={(e) => { e.preventDefault(); void runCmd(); }}><input class="in-field" bind:value={termCmd} placeholder="Run command in project…" /><button type="submit" class="btn primary">Run</button></form>{#if termOut}<pre class="step-out" style="flex:1">{termOut}</pre>{/if}</div>
      </div>
    {:else if activeTab.kind === 'browser'}
      <div class="rp-body" data-rp-browser="1"><form style="display:flex;align-items:center;gap:6px;padding:8px 12px;border-bottom:1px solid var(--line)" onsubmit={(e) => { e.preventDefault(); browserUrl = browserUrl.trim(); }}>{#if activeTab.fromNewTab}{@render backNewTabBtn(activeTab.id)}{/if}<input class="in-field" bind:value={browserUrl} placeholder="https://localhost:3000" /><button type="submit" class="btn">Go</button></form>{#if browserUrl}<iframe title="Browser preview" src={browserUrl.startsWith('/') ? browserUrl : `/api/browser/proxy?url=${encodeURIComponent(browserUrl)}`} style="flex:1;border:0;background:var(--bg)"></iframe>{:else}<div class="rp-scroll muted">Enter a URL or local server address.</div>{/if}</div>
    {:else if activeTab.kind === 'subagents'}
      <div class="rp-scroll" data-rp-subagents="1">
        {#if openSubId}
          <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px">
            {#if activeTab.fromNewTab && activeTab.subagentId === openSubId}{@render backNewTabBtn(activeTab.id, () => { openSubId = ''; onfocussubagent(null); onback?.(activeTab.id); })}{:else}<button type="button" class="btn ghost" onclick={() => { openSubId = ''; onfocussubagent(null); }}>Back</button>{/if}
            <button type="button" class="btn ghost" onclick={async () => { const s = subagents.find((x) => x.id === openSubId); if (s?.task_id) try { const r = await fetchSubagentHistory(s.task_id, s.id, subCursor); subLog = [...subLog, ...(r.log ?? [])]; subCursor = r.cursor ?? subCursor; } catch {} }}>Refresh</button>
          </div>
          <ActivityTimeline steps={normalizeActivitySteps(undefined, subLog)} defaultOpen={true} {onopenfile} />
        {:else}
          {#if activeTab.fromNewTab}<div style="display:flex;align-items:center;gap:6px;margin-bottom:8px">{@render backNewTabBtn(activeTab.id)}<span class="muted">Subagents</span></div>{/if}
          <div class="flat-list">{#each activeSubs as s (s.id)}<button type="button" class="flat-row" onclick={() => openSub(s)}><span class="row-title">{cleanLabel(s.name)}</span><span class="pill accent">{s.status === 'needs' ? 'Needs input' : 'Working'}</span></button>{:else}<div class="muted" style="padding:8px 0">No active subagents.</div>{/each}</div>
          {#if pastSubs.length > 0}<button type="button" class="drawer-toggle" style="margin-top:10px" aria-expanded={showPast} onclick={() => { showPast = !showPast; }}><span>View past subagents</span><ChevronIcon rotated={showPast} /></button>{#if showPast}<div class="flat-list">{#each pastSubs as s (s.id)}<button type="button" class="flat-row is-read" onclick={() => openSub(s)}><span class="row-title">{cleanLabel(s.name)}</span><span class="muted">Done</span></button>{/each}</div>{/if}{/if}
        {/if}
      </div>
    {:else if activeTab.kind === 'inspector' && activeTab.taskId && devMode}<DevInspectorPane taskId={activeTab.taskId} />{/if}
  </div>
</aside>
