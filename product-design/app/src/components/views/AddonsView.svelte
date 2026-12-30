<script lang="ts">
  import { fetchInstalledAddons, fetchMarketplaceAddons, installMarketplaceAddon, removeInstalledAddon, type AddonItem } from '../../lib/api/settings-api.js';
  import { hiveNative } from '../../lib/bridge.js';
  let tab = $state<'installed' | 'marketplace'>('installed'), query = $state(''), installed = $state<AddonItem[]>([]), market = $state<AddonItem[]>([]), activeSlug = $state(''), busySlug = $state('');
  const loadAll = async (q = ''): Promise<void> => { const [i, m] = await Promise.all([fetchInstalledAddons().catch(() => []), fetchMarketplaceAddons(q).catch(() => [])]); installed = i; market = m; };
  $effect(() => { void loadAll(query); });
  const installedSlugs = $derived(new Set(installed.map((a) => a.slug)));
  const extensions = $derived(installed.filter((a) => a.kind === 'extension' || a.kind === 'site'));
  const shown = $derived.by(() => { const src = tab === 'installed' ? installed.filter((a) => a.kind !== 'extension' && a.kind !== 'site') : market, q = query.trim().toLowerCase(); return q ? src.filter((a) => `${a.title} ${a.slug} ${a.description || ''}`.toLowerCase().includes(q)) : src; });
  const activeAddon = $derived(installed.find((a) => a.slug === activeSlug) ?? market.find((a) => a.slug === activeSlug) ?? null);
  const isInstalled = (a: AddonItem): boolean => installedSlugs.has(a.slug) || Boolean(a.installed);
  const install = async (slug: string): Promise<void> => { busySlug = slug; try { await installMarketplaceAddon(slug); await loadAll(query); } finally { busySlug = ''; } };
  const remove = async (slug: string): Promise<void> => { busySlug = slug; try { await removeInstalledAddon(slug); if (activeSlug === slug) activeSlug = ''; installed = installed.filter((a) => a.slug !== slug); } finally { busySlug = ''; } };
  const openExt = (slug: string): void => { void hiveNative.fs.openExternal(`/app/${encodeURIComponent(slug)}`); };
</script>
<div class="col-wrap" data-view="addons">
  {#if activeSlug}
    <div class="bar-row" data-addon-embed-bar="1"><button type="button" class="btn" data-addon-back="1" onclick={() => { activeSlug = ''; }}>Back to Add-ons</button><span class="sec-h trunc">{activeAddon?.title || activeSlug}</span><button type="button" class="btn" onclick={() => openExt(activeSlug)}>Open in Browser</button></div>
    <iframe class="addon-frame" src={`/app/${encodeURIComponent(activeSlug)}`} title={activeAddon?.title || activeSlug} data-addon-iframe={activeSlug}></iframe>
  {:else}
    <div class="bar-row">
      <div class="tab-strip" role="tablist" aria-label="Add-ons sections">
        <button type="button" role="tab" class={['tab-btn', tab === 'installed' && 'active']} data-addons-tab="installed" aria-selected={tab === 'installed'} onclick={() => { tab = 'installed'; }}>Installed</button>
        <button type="button" role="tab" class={['tab-btn', tab === 'marketplace' && 'active']} data-addons-tab="marketplace" aria-selected={tab === 'marketplace'} onclick={() => { tab = 'marketplace'; }}>Marketplace</button>
      </div>
      <input type="search" class="in-field search-in" placeholder="Search add-ons..." aria-label="Search add-ons" data-addons-search="1" bind:value={query} />
    </div>
    <section class="flat-list" data-addons-list={tab}>
      {#each shown as a (a.slug)}
        <div class="flat-row" data-addon-row={a.slug}><span class="row-title">{a.title || a.slug}</span><div class="seg">{#if tab === 'marketplace' && !isInstalled(a)}<button type="button" class="btn primary" data-addon-install={a.slug} disabled={busySlug === a.slug} onclick={() => void install(a.slug)}>{busySlug === a.slug ? 'Installing...' : 'Install'}</button>{:else}<button type="button" class="btn" data-addon-open={a.slug} onclick={() => { activeSlug = a.slug; }}>Open</button><button type="button" class="btn" data-addon-browser={a.slug} onclick={() => openExt(a.slug)}>Open in Browser</button><button type="button" class="btn ghost" data-addon-remove={a.slug} disabled={busySlug === a.slug} onclick={() => void remove(a.slug)}>Remove</button>{/if}</div></div>
      {:else}<div class="muted pad">No add-ons found.</div>{/each}
    </section>
    <section data-site-extensions="1"><h2 class="sec-h gap-h">Site Extensions</h2><div class="flat-list">
      {#each extensions as ex (ex.slug)}<div class="flat-row" data-site-ext-row={ex.slug}><span class="row-title">{ex.title || ex.slug}</span><div class="seg"><button type="button" class="btn" onclick={() => { activeSlug = ex.slug; }}>Open</button><button type="button" class="btn ghost" onclick={() => void remove(ex.slug)}>Remove</button></div></div>{/each}
      <div class="flat-row"><span>Chrome, Edge &amp; Brave Extension</span><button type="button" class="btn" onclick={() => void hiveNative.fs.openExternal('https://hive-releases.pages.dev/latest/Hive-Browser.zip')}>Download ZIP</button></div>
    </div></section>
  {/if}
</div>
<style>
  .bar-row{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap} .seg{display:flex;align-items:center;gap:6px;flex:none}
  .search-in{max-width:240px} .gap-h{margin-bottom:8px} .pad{padding:8px 4px} .addon-frame{width:100%;height:72vh;border:0;border-radius:var(--r-control);background:var(--surface)}
</style>
