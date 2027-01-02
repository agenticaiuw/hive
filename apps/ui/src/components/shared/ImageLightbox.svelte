<script lang="ts">
  interface LightboxImg { src: string; alt: string; items?: Array<{ src: string; alt: string }>; }
  let { image, images, startIndex = -1, onclose, onquote }: { image: LightboxImg | null; images?: Array<{ src: string; alt: string }>; startIndex?: number; onclose: () => void; onquote?: (img: { src: string; alt: string }) => void } = $props();
  const gallery = $derived<Array<{ src: string; alt: string }>>(images?.length ? images : image?.items?.length ? image.items : image ? [{ src: image.src, alt: image.alt }] : []);
  let idx = $state(0), zoom = $state(1), panX = $state(0), panY = $state(0), dragging = $state(false);
  let imgEl = $state<HTMLImageElement | null>(null);
  let startX = 0, startY = 0, baseX = 0, baseY = 0, lastSrc = '';
  const resetView = (): void => { zoom = 1; panX = 0; panY = 0; dragging = false; };
  $effect(() => {
    const src = image?.src ?? ''; if (!src) { lastSrc = ''; resetView(); return; }
    if (src !== lastSrc) { lastSrc = src; const hit = startIndex >= 0 && startIndex < gallery.length ? startIndex : Math.max(0, gallery.findIndex((g) => g.src === src)); idx = hit; resetView(); }
  });
  const current = $derived(gallery[idx] ?? (image ? { src: image.src, alt: image.alt } : null));
  const setZoom = (next: number, anchor?: { clientX: number; clientY: number }): void => {
    const prevZoom = zoom, clamped = Math.max(1, Math.min(6, Number(next.toFixed(3))));
    if (clamped <= 1.01) { resetView(); return; }
    if (anchor && imgEl) {
      const rect = imgEl.getBoundingClientRect();
      const cx = rect.left + rect.width / 2 - panX, cy = rect.top + rect.height / 2 - panY;
      const dx = anchor.clientX - cx, dy = anchor.clientY - cy, ratio = clamped / prevZoom;
      panX = Number((dx - ratio * (dx - panX)).toFixed(2));
      panY = Number((dy - ratio * (dy - panY)).toFixed(2));
    }
    zoom = clamped;
  };
  const step = (d: -1 | 1): void => { if (gallery.length < 2) return; idx = (idx + d + gallery.length) % gallery.length; resetView(); };
  const stopDrag = (): void => { dragging = false; };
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
<svelte:window onkeydown={onKey} onpointermove={(e) => { if (!dragging) return; panX = baseX + (e.clientX - startX); panY = baseY + (e.clientY - startY); }} onpointerup={stopDrag} onpointercancel={stopDrag} onblur={stopDrag} />
{#if current}
  <div class="lb-backdrop" role="dialog" aria-modal="true" aria-label={current.alt} onwheel={(e) => { e.preventDefault(); setZoom(zoom * Math.exp(-e.deltaY * 0.0028), { clientX: e.clientX, clientY: e.clientY }); }}>
    <button type="button" class="lb-scrim" aria-label="Close preview" onclick={onclose}></button>
    {#if gallery.length > 1}<button type="button" class="lb-nav prev" data-lb-prev="1" aria-label="Previous image" onclick={(e) => { e.stopPropagation(); step(-1); }}><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="15 18 9 12 15 6"/></svg></button>{/if}
    {#if gallery.length > 1}<button type="button" class="lb-nav next" data-lb-next="1" aria-label="Next image" onclick={(e) => { e.stopPropagation(); step(1); }}><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 18 15 12 9 6"/></svg></button>{/if}
    <div class="lb-stage">
      <div class="lb-frame" role="presentation" ondblclick={(e) => { e.preventDefault(); setZoom(zoom > 1.01 ? 1 : 2, { clientX: e.clientX, clientY: e.clientY }); }} onpointerdown={(e) => { if (zoom <= 1.01 || e.button !== 0) return; e.preventDefault(); dragging = true; startX = e.clientX; startY = e.clientY; baseX = panX; baseY = panY; }}>
        <img bind:this={imgEl} src={current.src} alt={current.alt} class="lb-img" draggable="false" data-lb-zoom={zoom.toFixed(2)} data-lb-dragging={dragging ? '1' : '0'} style={`transform:translate3d(${panX}px,${panY}px,0) scale(${zoom});cursor:${dragging ? 'grabbing' : 'default'};user-select:none`} />
      </div>
      {#if gallery.length > 1 || onquote}
        <div class="lb-bar lb-foot" data-lb-foot="1">
          <span class="muted trunc">{current.alt}</span>
          <div class="lb-controls">
            {#if gallery.length > 1}<span class="pill tabular" data-lb-count="1">{idx + 1} / {gallery.length}</span>{/if}
            {#if onquote}<button type="button" class="btn" data-lb-quote="1" onclick={() => { onquote(current); onclose(); }}>Quote image</button>{/if}
          </div>
        </div>
      {/if}
    </div>
  </div>
{/if}
<style>
  .lb-frame { position: relative; flex: 1; min-width: 0; min-height: 0; display: flex; align-items: center; justify-content: center; overflow: hidden; border-radius: var(--r-control); touch-action: none; }
  .lb-foot { flex: none; position: relative; z-index: 3; }
  .lb-nav { position: fixed; top: 50%; transform: translateY(-50%); z-index: 4; width: 42px; height: 42px; border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; background: rgb(14 15 18 / 0.88); border: 1px solid var(--line); color: var(--text); cursor: pointer; }
  .lb-nav:hover { background: var(--surface-2); border-color: var(--line-strong); }
  .lb-nav.prev { left: 18px; } .lb-nav.next { right: 18px; }
  .lb-bar, .lb-controls { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; } .lb-bar { justify-content: space-between; }
</style>
