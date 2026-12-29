<script lang="ts">
  import type { MainRoute, ProjectTab } from '../../lib/types/hive.js';
  import { supportsRightSidebar } from '../../lib/stores/rightPanel.svelte.js';
  interface Props { route: MainRoute; projectSlug: string; projectTab: ProjectTab; rightOpen: boolean; onselecttab: (tab: ProjectTab) => void; ontoggleright: () => void; }
  let { route, projectSlug, projectTab, rightOpen, onselecttab, ontoggleright }: Props = $props();
  const TABS: ReadonlyArray<{ id: ProjectTab; label: string }> = [
    { id: 'prompts', label: 'Prompts' }, { id: 'not_started', label: 'Not started' }, { id: 'in_progress', label: 'In progress' }, { id: 'done', label: 'Done' },
  ];
  const showRightToggle = $derived(supportsRightSidebar(route, projectSlug));
  const title = $derived(route === 'home' ? 'Home' : route === 'addons' ? 'Add-ons' : route === 'settings' ? 'Settings' : '');
</script>
<header class="topbar">
  {#if route === 'project'}
    <div class="tab-strip" role="tablist" aria-label="Project sections">
      {#each TABS as t (t.id)}
        <button type="button" role="tab" aria-selected={projectTab === t.id} class={['tab-btn', projectTab === t.id && 'active']} data-project-tab={t.id} onclick={() => onselecttab(t.id)}>{t.label}</button>
      {/each}
    </div>
  {:else}
    <h1 class="sec-h">{title}</h1>
  {/if}
  {#if showRightToggle}
    <button type="button" class={['icon-btn', rightOpen && 'active']} aria-pressed={rightOpen} aria-label="Toggle right sidebar" data-toggle-right-panel="1" onclick={ontoggleright}>
      <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2" /><line x1="15" y1="3" x2="15" y2="21" /></svg>
    </button>
  {/if}
</header>
