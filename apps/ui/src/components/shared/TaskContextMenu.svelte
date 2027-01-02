<script lang="ts">
  import type { TaskContextMenuState } from '../../lib/types/hive.js';
  import { hiveNative } from '../../lib/bridge.js';
  let { menu, onopen, ontoggleread, onarchive, onclose }: { menu: TaskContextMenuState | null; onopen: (id: number) => void; ontoggleread: (id: number, markRead: boolean) => void; onarchive?: (id: number) => void; onclose: () => void } = $props();
</script>
<svelte:window onkeydown={(e) => { if (menu && e.key === 'Escape') { e.preventDefault(); onclose(); } }} />
{#if menu}
  <button type="button" class="ctx-scrim" aria-label="Close menu" onclick={onclose}></button>
  <div class="ctx-menu" role="menu" aria-label="Task actions" style="left:{Math.max(8, Math.round(menu.x))}px;top:{Math.max(8, Math.round(menu.y))}px">
    <button type="button" class="ctx-item" role="menuitem" onclick={() => { onopen(menu.taskId); onclose(); }}>Open task</button>
    <button type="button" class="ctx-item" role="menuitem" data-action="toggle-read" onclick={() => { ontoggleread(menu.taskId, menu.isUnread); onclose(); }}>{menu.isUnread ? 'Mark as read' : 'Mark as unread'}</button>
    <button type="button" class="ctx-item" role="menuitem" onclick={() => { void hiveNative.clipboard.writeText(menu.title); onclose(); }}>Copy title</button>
    {#if onarchive}<div class="ctx-sep"></div><button type="button" class="ctx-item danger" role="menuitem" data-action="archive-task" onclick={() => { onarchive(menu.taskId); onclose(); }}>Archive task</button>{/if}
  </div>
{/if}
