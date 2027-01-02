<script lang="ts">
  import type { NormalizedStep } from '../../lib/types/hive.js';
  import { linkifyPlainText } from '../../lib/utils/format.js';
  import { handleHiveLinkClick } from '../../lib/utils/hive-links.js';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';
  let { steps, defaultOpen = false, now = Date.now(), onopenfile, oneditsettings, onopenhivelink }: { steps: NormalizedStep[]; defaultOpen?: boolean; now?: number; onopenfile: (opts: { path: string; diff?: string; line?: number }) => void; oneditsettings?: (focus: string) => void; onopenhivelink?: (href: string) => void } = $props();
  let open = $state(false), synced = false, expanded = $state<Record<string, boolean>>({});
  $effect(() => { if (!synced) { open = defaultOpen; synced = true; } });
  const fmtMs = (ms?: number): string => (!ms || ms <= 0 ? '' : ms < 1000 ? `${Math.round(ms)}ms` : `${(ms / 1000).toFixed(1).replace(/\.0$/, '')}s`);
  const fmtAge = (at?: number): string => { const n = Number(at || 0); if (n <= 0) return ''; const s = Math.max(0, Math.floor((now - n) / 1000)); return s < 60 ? (s < 1 ? 'now' : `${s}s`) : s < 3600 ? `${Math.floor(s / 60)}m` : s < 86400 ? `${Math.floor(s / 3600)}h` : `${Math.floor(s / 86400)}d`; };
  const subLabel = (i: number): string => { const nm = (steps[i]?.subagent_name ?? '').trim(); if (!nm) return ''; const prev = (steps[i - 1]?.subagent_name ?? '').trim(); return prev && prev.toLowerCase() === nm.toLowerCase() ? '' : nm; };
  const onLinkClick = (e: MouseEvent): boolean => handleHiveLinkClick(e, { onopenhivelink, onopenfile, oneditsettings, stop: true });
</script>
{#if steps.length > 0}
  <section class="drawer" data-activity-drawer="1">
    <button type="button" class="drawer-toggle" aria-expanded={open} data-activity-toggle="1" onclick={() => { open = !open; }}><span>Activity</span><ChevronIcon rotated={open} /></button>
    {#if open}
      <div class="flat-list" data-activity-list="1">
        {#each steps as st, i (`${st.id}:${i}`)}
          <button type="button" class="step-row" data-step-id={st.id} data-step-status={st.status} aria-expanded={st.output ? Boolean(expanded[st.id]) : undefined} onclick={(e) => { if (onLinkClick(e)) return; if (st.path) onopenfile({ path: st.path, diff: st.diff }); else if (st.output) expanded = { ...expanded, [st.id]: !expanded[st.id] }; }}>
            <span class="step-main"><span class="step-verb">{st.verb}</span>{#if st.path}<FileTypeIcon path={st.path} /><code class="step-path">{st.path}</code>{:else}<code class="step-path">{@html linkifyPlainText(st.target)}</code>{/if}</span>
            <span class="row-end tabular">{#if subLabel(i)}<span class="faint" data-step-subagent={subLabel(i)}>{subLabel(i)}</span>{/if}{#if st.added > 0}<span class="diff-add">+{st.added}</span>{/if}{#if st.removed > 0}<span class="diff-del">-{st.removed}</span>{/if}{#if st.status === 'running'}<span style="color:var(--accent)">Running</span>{:else if st.status === 'error'}<span class="diff-del">Failed</span>{:else if st.duration_ms}<span>{fmtMs(st.duration_ms)}</span>{/if}{#if fmtAge(st.at)}<span class="faint" data-step-time="1">{fmtAge(st.at)}</span>{/if}</span>
          </button>
          {#if st.output && expanded[st.id]}
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
            <pre class="step-out" data-step-output={st.id} onclick={onLinkClick}>{@html linkifyPlainText(st.output)}</pre>
          {/if}
        {/each}
      </div>
    {/if}
  </section>
{/if}
<style>.step-path :global(.hive-link), .step-out :global(.hive-link) { color: var(--link); text-decoration: none; } .step-path :global(.hive-link:hover), .step-out :global(.hive-link:hover) { text-decoration: underline; }</style>
