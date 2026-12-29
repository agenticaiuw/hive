<script lang="ts">
  import type { HiveProject, HiveTask, MainRoute } from '../../lib/types/hive.js';
  import { isTaskDone, isTaskUnread, projectLabel } from '../../lib/utils/format.js';
  interface Props { route: MainRoute; projectSlug: string; projects: HiveProject[]; tasks: HiveTask[]; devMode: boolean; onhome: () => void; onproject: (slug: string) => void; onaddons: () => void; onsettings: () => void; onsearch?: () => void; }
  let { route, projectSlug, projects, tasks, devMode, onhome, onproject, onaddons, onsettings, onsearch }: Props = $props();
  const projectRows = $derived(projects.map((proj) => {
    let waiting = 0, working = 0, unread = 0; const low = proj.slug.toLowerCase();
    for (const t of tasks) {
      if (String(t.project ?? '').toLowerCase() !== low) continue;
      if (t.status === 'needs') waiting++; else if (t.status === 'working') working++; else if (isTaskDone(t) && isTaskUnread(t)) unread++;
    }
    return { proj, waiting, working, unread, active: route === 'project' && projectSlug.toLowerCase() === low };
  }));
</script>
<aside class="sidebar" aria-label="Workspace navigation">
  <div class="sb-brand"><span style="display:inline-flex;align-items:center;gap:6px">Hive{#if devMode}<span class="pill accent">Dev</span>{/if}</span>{#if onsearch}<button type="button" class="cmdk-trigger" aria-label="Search workspace" data-open-search="1" onclick={onsearch}>⌘K</button>{/if}</div>
  <nav style="display:flex;flex-direction:column;gap:2px">
    <button type="button" class={['nav-row', route === 'home' && 'active']} onclick={onhome}><span>Home</span></button>
    <button type="button" class={['nav-row', route === 'addons' && 'active']} onclick={onaddons}><span>Add-ons</span></button>
  </nav>
  <div class="sb-sec">Projects</div>
  <div class="sb-list">
    {#each projectRows as r (r.proj.slug)}
      <button type="button" class={['nav-row', r.active && 'active']} data-project-slug={r.proj.slug} onclick={() => onproject(r.proj.slug)}>
        <span class="trunc">{projectLabel(r.proj)}</span>
        <span class="row-end">
          {#if r.waiting > 0}<span class="diff-del tabular">{r.waiting}</span>
          {:else if r.working > 0}<span style="color:var(--accent)" class="tabular">{r.working}</span>
          {:else if r.unread > 0}<span class="dot" aria-label="Unread"></span>{/if}
        </span>
      </button>
    {:else}
      <div class="faint" style="padding:6px 9px">No projects yet</div>
    {/each}
  </div>
  <div class="sb-foot"><button type="button" class={['nav-row', route === 'settings' && 'active']} onclick={onsettings}><span>Settings</span></button></div>
</aside>
