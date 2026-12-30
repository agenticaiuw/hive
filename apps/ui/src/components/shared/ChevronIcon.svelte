<script lang="ts">
  let { rotated = false, size = 14 }: { rotated?: boolean; size?: number } = $props();
</script>
<svg class={['chevron-ico', rotated && 'rotated']} width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="6 9 12 15 18 9" /></svg>
