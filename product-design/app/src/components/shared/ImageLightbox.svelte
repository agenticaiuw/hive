<script lang="ts">
  interface LightboxImg { src: string; alt: string; items?: Array<{ src: string; alt: string }>; }
  let { image, images, startIndex = -1, onclose, onquote }: { image: LightboxImg | null; images?: Array<{ src: string; alt: string }>; startIndex?: number; onclose: () => void; onquote?: (img: { src: string; alt: string }) => void } = $props();
  const gallery = $derived<Array<{ src: string; alt: string }>>(images?.length ? images : image?.items?.length ? image.items : image ? [{ src: image.src, alt: image.alt }] : []);
  let idx = $state(0), zoom = $state(1), panX = $state(0), panY = $state(0), dragging = $state(false);
  let startX = 0, startY = 0, baseX = 0, baseY = 0, lastSrc = '';
  const resetView = (): void => { zoom = 1; panX = 0; panY = 0; dragging = false; };
  $effect(() => {
    const src = image?.src ?? ''; if (!src) { lastSrc = ''; resetView(); return; }
    if (src !== lastSrc) { lastSrc = src; const hit = startIndex >= 0 && startIndex < gallery.length ? startIndex : Math.max(0, gallery.findIndex((g) => g.src === src)); idx = hit; resetView(); }
  });
  const current = $derived(gallery[idx] ?? (image ? { src: image.src, alt: image.alt } : null));
  const setZoom = (next: number): void => { zoom = Math.max(1, Math.min(6, Number(next.toFixed(3)))); if (zoom <= 1.01) { zoom = 1; panX = 0; panY = 0; } };
  const step = (d: -1 | 1): void => { if (gallery.length < 2) return; idx = (idx + d + gallery.length) % gallery.length; resetView(); };
  function onKey(e: KeyboardEvent): void {
    if (!current) return;
    if (e.key === 'Escape') { e.preventDefault(); onclose(); }
    else if (e.key === '+' || e.key === '=') { e.preventDefault(); setZoom(zoom * 1.35); }
    else if (e.key === '-' || e.key === '_') { e.preventDefault(); setZoom(zoom / 1.35); }
    else if (e.key === '0') { e.preventDefault(); resetView(); }
    else if (e.key === '1') { e.preventDefault(); setZoom(zoom > 1.01 ? 1 : 2); }
    else if (zoom <= 1.01 && gallery.length > 1 && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) { e.preventDefault(); step(e.key === 'ArrowLeft' ? -1 : 1); }
    else if (zoom > 1.01 && ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) { e.preventDefault(); panX += e.key === 'ArrowLeft' ? 60 : e.key === 'ArrowRight' ? -60 : 0; panY += e.key === 'ArrowUp' ? 60 : e.key === 'ArrowDown' ? -60 : 0; }
  }
</script>
<svelte:window onkeydown={onKey} />
{#if current}
  <div class="lb-backdrop" role="dialog" aria-modal="true" aria-label={current.alt} onwheel={(e) => { e.preventDefault(); setZoom(zoom * Math.exp(-e.deltaY * 0.0028)); }}>
    <button type="button" class="lb-scrim" aria-label="Close preview" onclick={onclose}></button>
    <div class="lb-stage">
      <div class="lb-frame" role="presentation" onpointerdown={(e) => { if (zoom <= 1.01) return; dragging = true; startX = e.clientX; startY = e.clientY; baseX = panX; baseY = panY; }} onpointermove={(e) => { if (!dragging) return; panX = baseX + (e.clientX - startX); panY = baseY + (e.clientY - startY); }} onpointerup={() => { dragging = false; }} onpointercancel={() => { dragging = false; }}>
        {#if gallery.length > 1}<button type="button" class="lb-nav prev" data-lb-prev="1" aria-label="Previous image" onclick={() => step(-1)}><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><polyline points="15 18 9 12 15 6"/></svg></button>{/if}
        <img src={current.src} alt={current.alt} class="lb-img" data-lb-zoom={zoom.toFixed(2)} style={`transform:translate3d(${panX}px,${panY}px,0) scale(${zoom});cursor:${zoom > 1.01 ? (dragging ? 'grabbing' : 'grab') : 'zoom-in'}`} />
        {#if gallery.length > 1}<button type="button" class="lb-nav next" data-lb-next="1" aria-label="Next image" onclick={() => step(1)}><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><polyline points="9 18 15 12 9 6"/></svg></button>{/if}
      </div>
      <div class="lb-bar">
        <span class="muted trunc">{current.alt}</span>
        <div class="lb-controls">
          {#if gallery.length > 1}<span class="pill tabular" data-lb-count="1">{idx + 1} / {gallery.length}</span>{/if}
          <button type="button" class="btn" data-lb-out="1" aria-label="Zoom out" onclick={() => setZoom(zoom / 1.35)}>-</button>
          <button type="button" class="btn tabular" data-lb-fit="1" onclick={resetView}>{zoom <= 1.01 ? 'Fit' : `${Math.round(zoom * 100)}%`}</button>
          <button type="button" class="btn" data-lb-native="1" onclick={() => setZoom(zoom > 1.01 ? 1 : 2)}>1:1</button>
          <button type="button" class="btn" data-lb-in="1" aria-label="Zoom in" onclick={() => setZoom(zoom * 1.35)}>+</button>
          {#if onquote}<button type="button" class="btn" data-lb-quote="1" onclick={() => { onquote(current); onclose(); }}>Quote image</button>{/if}
          <button type="button" class="btn" onclick={onclose}>Close</button>
        </div>
      </div>
    </div>
  </div>
{/if}
<style>
  .lb-frame { position: relative; display: flex; align-items: center; justify-content: center; overflow: hidden; border-radius: var(--r-control); }
  .lb-nav { position: absolute; top: 50%; transform: translateY(-50%); z-index: 2; width: 34px; height: 34px; border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; background: rgb(14 15 18 / 0.8); color: var(--text); }
  .lb-nav.prev { left: 10px; } .lb-nav.next { right: 10px; }
  .lb-bar, .lb-controls { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; } .lb-bar { justify-content: space-between; }
</style>
