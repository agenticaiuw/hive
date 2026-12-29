<script lang="ts">
  import { FILE_ICON_PATHS, resolveFileIconKey } from '../../lib/utils/file-icons.js';
  let { path, size = 14 }: { path: string; size?: number } = $props();
  const key = $derived(resolveFileIconKey(path));
</script>
<svg class="file-type-icon" data-file-icon={key} width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">{@html FILE_ICON_PATHS[key] ?? FILE_ICON_PATHS.def}</svg>
