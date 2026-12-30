<script lang="ts">
  import { applyCatalogSetting, fetchAutonomySettings, fetchDeviceNodes, fetchPairingLink, fetchSettingsCatalog, saveApprovalPolicy, saveAutonomyMode, type ApprovalPolicyItem, type CatalogSetting } from '../../lib/api/settings-api.js';
  import { hiveNative, type NativeHostStatus } from '../../lib/bridge.js';
  import type { HiveNode } from '../../lib/types/hive.js';
  const MODES = [['standard', 'Standard'], ['high', 'High'], ['autopilot', 'Autopilot']] as const;
  const SKIP = new Set(['autonomy_mode', 'developer_mode', 'autopilot_enabled', 'autopilot_browser_forcelist', 'autopilot_santa_enabled', 'autopilot_ios_supervision']);
  const normMode = (v?: string): string => { const l = String(v || '').toLowerCase(); return l === 'high' ? 'high' : (l === 'autopilot' || l === 'full' || l === 'autonomous' ? 'autopilot' : 'standard'); };
  const qrCells = (txt: string): Array<[number, number]> => {
    const out: Array<[number, number]> = [], f = (ox: number, oy: number) => { for (let y = 0; y < 5; y++) for (let x = 0; x < 5; x++) if (!x || x === 4 || !y || y === 4 || (x === 2 && y === 2)) out.push([ox + x, oy + y]); };
    f(1, 1); f(15, 1); f(1, 15); let h = 2166136261; for (let i = 0; i < txt.length; i++) h = Math.imul(h ^ txt.charCodeAt(i), 16777619);
    for (let y = 1; y < 20; y++) for (let x = 1; x < 20; x++) if (!((x < 7 && y < 7) || (x > 13 && y < 7) || (x < 7 && y > 13))) { h = Math.imul(h ^ (x * 31 + y * 17), 16777619); if ((h >>> 28) & 1) out.push([x, y]); }
    return out;
  };
  let { tab, devMode, ondevmode }: { tab: 'general' | 'devices'; devMode: boolean; ondevmode: (n: boolean) => void } = $props();
  let autonomy = $state('standard'), policies = $state<ApprovalPolicyItem[]>([]), catalog = $state<CatalogSetting[]>([]), openPolicy = $state('');
  let nodes = $state<HiveNode[]>([]), pairLink = $state(''), revealPair = $state(false), showQr = $state(false), host = $state<NativeHostStatus | null>(null), note = $state('');
  $effect(() => {
    openPolicy = '';
    if (tab === 'general') {
      void fetchAutonomySettings().then((r) => { autonomy = normMode(r.autonomy_mode); policies = Array.isArray(r.approval_policies) ? r.approval_policies : []; }).catch(() => {});
      void fetchSettingsCatalog().then((c) => { catalog = c.filter((s) => s.kind === 'toggle' && s.key && !SKIP.has(s.key) && !s.key.startsWith('approval_policy:')); }).catch(() => {});
    } else {
      void fetchDeviceNodes().then((n) => { nodes = n; }).catch(() => {});
      void fetchPairingLink(false).then((l) => { pairLink = l; }).catch(() => {});
      void hiveNative.host.status().then((st) => { host = st; }).catch(() => {});
    }
  });
  const allowed = (p: ApprovalPolicyItem): boolean => Boolean(p.allowed ?? p.allow), polId = (p: ApprovalPolicyItem): string => `${p.tool}:${p.action}`, isOn = (s: CatalogSetting): boolean => s.current === true || s.current === 1 || String(s.current).toLowerCase() === 'true';
  const setMode = async (m: string): Promise<void> => { autonomy = m; try { const r = await saveAutonomyMode(m); if (r?.approval_policies) policies = r.approval_policies; } catch {} };
  const setPolicy = async (p: ApprovalPolicyItem, allow: boolean): Promise<void> => { openPolicy = ''; policies = policies.map((x) => (x.tool === p.tool && x.action === p.action ? { ...x, allow, allowed: allow } : x)); try { const r = await saveApprovalPolicy(p.tool, p.action, allow); if (r?.approval_policies) policies = r.approval_policies; } catch {} };
  const toggleCat = async (s: CatalogSetting): Promise<void> => { const n = !isOn(s); catalog = catalog.map((x) => (x.key === s.key ? { ...x, current: n } : x)); try { await applyCatalogSetting(s.key, n); } catch {} };
</script>
<svelte:window onkeydown={(e) => { if (e.key === 'Escape' && openPolicy) openPolicy = ''; }} onclick={(e) => { if (openPolicy && !(e.target as Element | null)?.closest?.('.pop-wrap')) openPolicy = ''; }} />
{#if tab === 'general'}
  <section class="flat-list" data-settings-section="general">
    <div class="flat-row"><span>Developer Mode</span><button type="button" class={['btn', devMode && 'primary']} data-dev-mode-toggle="1" aria-pressed={devMode} onclick={() => ondevmode(!devMode)}>{devMode ? 'Enabled' : 'Disabled'}</button></div>
    <div class="flat-row"><span>Autonomy Mode</span><div class="seg">{#each MODES as [v, l] (v)}<button type="button" class={['btn', autonomy === v && 'primary']} data-autonomy-mode={v} onclick={() => void setMode(v)}>{l}</button>{/each}</div></div>
    {#each policies as p (polId(p))}
      <div class="flat-row" data-policy-row={polId(p)}><span class="trunc">{p.label || `${p.tool} ${p.action}`}</span>{#if p.configurable === false}<span class="pill">Always asks</span>{:else}<div class="pop-wrap"><button type="button" class={['btn', allowed(p) && 'active-ctl']} data-policy-trigger={polId(p)} aria-expanded={openPolicy === polId(p)} onclick={() => { openPolicy = openPolicy === polId(p) ? '' : polId(p); }}>{allowed(p) ? 'Auto-allow' : 'Ask first'}</button>{#if openPolicy === polId(p)}<div class="pop-menu" role="menu" data-policy-menu={polId(p)}><button type="button" role="menuitem" class="ctx-item" data-policy-opt="allow" onclick={() => void setPolicy(p, true)}>Auto-allow</button><button type="button" role="menuitem" class="ctx-item" data-policy-opt="ask" onclick={() => void setPolicy(p, false)}>Ask first</button></div>{/if}</div>{/if}</div>
    {/each}
    {#each catalog as s (s.key)}<div class="flat-row" data-setting-key={s.key}><span class="trunc">{s.title || s.key}</span><button type="button" role="switch" aria-checked={isOn(s)} class={['btn', isOn(s) && 'active-ctl']} onclick={() => void toggleCat(s)}>{isOn(s) ? 'On' : 'Off'}</button></div>{/each}
    <div class="flat-row"><span>Updates</span><div class="seg"><button type="button" class="btn" data-update-check="1" onclick={() => void hiveNative.update.check()}>Check</button><button type="button" class="btn" data-update-install="1" onclick={() => void hiveNative.update.install()}>Install</button><button type="button" class="btn" data-update-restart="1" onclick={() => void hiveNative.update.restartToApply()}>Restart</button></div></div>
    <div class="flat-row"><span>Share &amp; Migrate Setup</span><div class="seg"><button type="button" class="btn" data-setup-export="1" onclick={() => void hiveNative.fs.exportSetup()}>Export Setup</button><button type="button" class="btn" data-setup-import="1" onclick={() => void hiveNative.fs.importSetup()}>Import Setup</button></div></div>
  </section>
{:else}
  {#if host?.tccMissing?.length}<section class="flat-list" data-tcc-banner="1"><div class="flat-row"><span>Permissions needed: {host.tccMissing.join(', ')}</span><div class="seg"><button type="button" class="btn primary" onclick={() => void hiveNative.host.openPrivacySettings()}>Open Privacy</button><button type="button" class="btn ghost" onclick={() => { host = host ? { ...host, tccMissing: [] } : null; void hiveNative.host.dismissTcc(); }}>Dismiss</button></div></div></section>{/if}
  <section class="flat-list" data-settings-section="devices">
    {#each nodes as n (n.id)}<div class="flat-row" data-device-node={n.id}><span class="trunc">{n.name || n.kind || n.id}</span><span class="row-end"><span class="muted">{n.kind || 'device'}</span><span class={['pill', n.online !== false && 'good']}>{n.online !== false ? 'Connected' : 'Offline'}</span></span></div>{:else}<div class="muted pad">No connected devices yet.</div>{/each}
    <div class="flat-row"><span>Connection</span><div class="seg"><button type="button" class="btn" data-run-locally="1" onclick={() => void hiveNative.host.runLocally()}>Run locally</button><button type="button" class="btn" data-reconnect-vm="1" onclick={() => void hiveNative.host.reconnectToCloudVm()}>Reconnect Cloud VM</button></div></div>
    <div class="flat-row"><span class="trunc">{pairLink ? (revealPair ? pairLink : 'Pairing link ready') : 'Generating pairing link...'}</span><div class="seg"><button type="button" class="btn" data-pair-qr-btn="1" disabled={!pairLink} onclick={() => { showQr = !showQr; }}>{showQr ? 'Hide QR' : 'QR Code'}</button><button type="button" class="btn" data-pair-copy="1" disabled={!pairLink} onclick={() => { void hiveNative.clipboard.writeText(pairLink); note = 'Pairing link copied.'; }}>Copy link</button><button type="button" class="btn" data-pair-reveal="1" disabled={!pairLink} onclick={() => { revealPair = !revealPair; }}>{revealPair ? 'Hide' : 'Reveal'}</button><button type="button" class="btn ghost" data-pair-rotate="1" onclick={() => void fetchPairingLink(true).then((l) => { pairLink = l; note = 'New pairing code ready.'; }).catch(() => {})}>New code</button></div></div>
    {#if showQr && pairLink}<div class="flat-row qr-row" data-pairing-qr="1"><svg class="qr-svg" width="132" height="132" viewBox="0 0 21 21" shape-rendering="crispEdges" role="img" aria-label="Pairing QR code"><rect width="21" height="21" fill="#ffffff" />{#each qrCells(pairLink) as [x, y], i (i)}<rect {x} {y} width="1" height="1" fill="#0e0f12" />{/each}</svg><span class="muted">Scan with Hive on iPhone</span></div>{/if}
    <div class="flat-row"><span>Browser Extensions</span><button type="button" class="btn" onclick={() => void hiveNative.fs.openExternal('https://hive-releases.pages.dev/latest/Hive-Browser.zip')}>Hive-Browser.zip</button></div>
    {#if note}<div class="muted pad">{note}</div>{/if}
  </section>
{/if}
<style>
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .pop-wrap{position:relative}
  .pop-menu{position:absolute;right:0;top:calc(100% + 4px);z-index:30;min-width:136px;padding:4px;border-radius:var(--r-control);background:var(--surface);border:1px solid var(--strong);display:flex;flex-direction:column;gap:2px}
  .active-ctl{background:var(--accent-bg);border-color:var(--accent);color:var(--link)} .qr-row{justify-content:flex-start;gap:14px} .qr-svg{border-radius:8px;flex:none} .pad{padding:8px 4px}
</style>
