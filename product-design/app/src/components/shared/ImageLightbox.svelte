<script lang="ts">
  let { image, onclose, onquote }: { image: { src: string; alt: string } | null; onclose: () => void; onquote?: (img: { src: string; alt: string }) => void } = $props();
</script>
<svelte:window onkeydown={(e) => { if (image && e.key === 'Escape') { e.preventDefault(); onclose(); } }} />
{#if image}
  <div class="lb-backdrop" role="dialog" aria-modal="true" aria-label={image.alt}>
    <button type="button" class="lb-scrim" aria-label="Close preview" onclick={onclose}></button>
    <div class="lb-stage">
      <img src={image.src} alt={image.alt} class="lb-img" />
      <div style="display:flex;align-items:center;justify-content:space-between;gap:12px">
        <span class="muted trunc">{image.alt}</span>
        <div style="display:flex;gap:8px">
          {#if onquote}<button type="button" class="btn" onclick={() => { onquote(image); onclose(); }}>Quote image</button>{/if}
          <button type="button" class="btn" onclick={onclose}>Close</button>
        </div>
      </div>
    </div>
  </div>
{/if}
