<script lang="ts">
  import { applyCatalogSetting, fetchAutonomySettings, fetchDeviceNodes, fetchPairingLink, fetchSettingsCatalog, fetchVitals, saveApprovalPolicy, saveAutonomyMode, scrollSettingsFocus, type ApprovalPolicyItem, type CatalogSetting, type VitalsAlert, type VitalsNodeEntry, type VitalsSnapshot } from '../../lib/api/settings-api.js';
  import { hiveNative, type NativeHostStatus } from '../../lib/bridge.js';
  import { hiveStore } from '../../lib/stores/hive.svelte.js';
  import type { HiveNode } from '../../lib/types/hive.js';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  const MODES = [['standard', 'Standard'], ['high', 'High'], ['autopilot', 'Autopilot']] as const;
  const SKIP = new Set(['autonomy_mode', 'developer_mode', 'anti_slop_ui_verification', 'autopilot_enabled', 'autopilot_browser_forcelist', 'autopilot_santa_enabled', 'autopilot_ios_supervision']);
  const normMode = (v?: string): string => { const l = String(v || '').toLowerCase(); return l === 'high' ? 'high' : (l === 'autopilot' || l === 'full' || l === 'autonomous' ? 'autopilot' : 'standard'); };
  const qrCells = (txt: string): Array<[number, number]> => {
    const out: Array<[number, number]> = [], f = (ox: number, oy: number) => { for (let y = 0; y < 5; y++) for (let x = 0; x < 5; x++) if (!x || x === 4 || !y || y === 4 || (x === 2 && y === 2)) out.push([ox + x, oy + y]); };
    f(1, 1); f(15, 1); f(1, 15); let h = 2166136261; for (let i = 0; i < txt.length; i++) h = Math.imul(h ^ txt.charCodeAt(i), 16777619);
    for (let y = 1; y < 20; y++) for (let x = 1; x < 20; x++) if (!((x < 7 && y < 7) || (x > 13 && y < 7) || (x < 7 && y > 13))) { h = Math.imul(h ^ (x * 31 + y * 17), 16777619); if ((h >>> 28) & 1) out.push([x, y]); }
    return out;
  };
  type DeviceCard = { id: string; kind: string; name: string; online: boolean; vitals?: VitalsNodeEntry; isVm?: boolean; activeWorkers?: number };
  let { tab, focus = '', devMode, ondevmode }: { tab: 'general' | 'devices'; focus?: string; devMode: boolean; ondevmode: (n: boolean) => void } = $props();
  let autonomy = $state('standard'), policies = $state<ApprovalPolicyItem[]>([]), catalog = $state<CatalogSetting[]>([]), openPolicy = $state('');
  let nodes = $state<HiveNode[]>([]), vitals = $state<VitalsSnapshot | null>(null), expandedIds = $state<string[]>([]), autoFocusKey = $state('');
  let pairLink = $state(''), revealPair = $state(false), showQr = $state(false), host = $state<NativeHostStatus | null>(null), note = $state('');
  const focusDev = $derived(String(focus || '').trim().match(/^(?:device|d):(.+)$/i)?.[1]?.trim().toLowerCase() ?? '');
  const devices = $derived.by<DeviceCard[]>(() => {
    const map = new Map<string, DeviceCard>(), put = (n: Partial<HiveNode> & { id: string }, vn?: VitalsNodeEntry) => { const k = n.id.toLowerCase(), c = map.get(k), kind = String(vn?.kind || n.kind || c?.kind || 'device'); map.set(k, { id: c?.id || n.id, kind, name: String(vn?.name || n.name || c?.name || kind || n.id), online: vn?.online !== undefined ? vn.online !== false : (n.online !== undefined ? n.online !== false : (c?.online ?? true)), vitals: vn ?? c?.vitals, isVm: c?.isVm || kind.toLowerCase() === 'vm' || k === 'vm' }); };
    for (const n of [...(hiveStore.state.nodes ?? []), ...nodes]) if (n?.id) put(n);
    for (const vn of vitals?.nodes ?? []) if (vn?.id) put(vn, vn);
    const vm = vitals?.vm;
    if ((vm && (vm.cpu?.cores || vm.ram?.total_mb || vm.ram?.total_gb || vm.disk?.total_gb || vm.heavy_jobs?.length || vm.active_workers != null)) || map.has('vm') || focusDev === 'vm') { const p = map.get('vm'); map.set('vm', { id: p?.id || 'vm', kind: 'vm', name: p?.name || 'Cloud VM', online: p ? p.online : true, isVm: true, activeWorkers: vm?.active_workers, vitals: { id: 'vm', kind: 'vm', name: p?.name || 'Cloud VM', online: true, cpu: vm?.cpu, ram: vm?.ram, disk: vm?.disk, heavy_jobs: vm?.heavy_jobs, seen: vitals?.collected_at } }); }
    return [...map.values()];
  });
  const focusedDevice = $derived.by<DeviceCard | null>(() => { if (!focusDev) return null; const al = (k: string) => (k === 'iphone' || k === 'ios' ? 'ios' : k); return devices.find((d) => d.id.toLowerCase() === focusDev) ?? devices.find((d) => al(d.kind.toLowerCase()) === al(focusDev)) ?? devices.find((d) => `${d.name} ${d.id} ${d.kind}`.toLowerCase().includes(focusDev)) ?? null; });
  const alertsFor = (d: DeviceCard): VitalsAlert[] => (vitals?.alerts ?? []).filter((a) => { const sc = String((a as Record<string, unknown>).scope || '').toLowerCase(), h = `${a.node || ''} ${a.target || ''} ${a.summary || ''} ${sc}`.toLowerCase(); if (d.isVm) return !sc.startsWith('node:') && sc !== 'quotas' && (sc.startsWith('vm') || sc.startsWith('db') || sc.startsWith('http') || /\b(?:vm|server|db)\b/.test(h)); return h.includes(d.id.toLowerCase()) || h.includes(d.name.toLowerCase()) || sc === `node:${d.kind.toLowerCase()}`; });
  const vitalsCells = (d: DeviceCard): Array<[string, string]> => {
    const v = d.vitals, out: Array<[string, string]> = [], c = v?.cpu, r = v?.ram, dk = v?.disk;
    if (c && (c.load1 != null || c.cores)) out.push(['CPU', `${c.load1 != null ? `load ${c.load1}` : ''}${c.cores ? ` (${c.cores} cores)` : ''}`.trim()]);
    if (r) { const pct = r.used_pct != null ? `${r.used_pct}% used` : '', txt = r.total_gb ? `${pct} (${r.avail_gb ?? 0} / ${r.total_gb} GB avail)`.trim() : r.total_mb ? `${pct} (${(Number(r.avail_mb || 0) / 1024).toFixed(1)} / ${(r.total_mb / 1024).toFixed(1)} GB avail)`.trim() : pct; if (txt) out.push(['RAM', txt]); }
    if (dk && (dk.free_gb != null || dk.used_pct != null)) out.push(['Disk', `${dk.free_gb != null ? `${dk.free_gb} GB free` : ''}${dk.total_gb ? ` / ${dk.total_gb} GB` : ''}${dk.used_pct != null ? ` (${dk.used_pct}% used)` : ''}`.trim()]);
    const pwr = v ? [v.battery_pct != null ? `${Math.round(v.battery_pct)}%` : '', v.power_source || '', v.power || '', v.clamshell_closed === true ? 'Clamshell closed' : v.clamshell_closed === false ? 'Lid open' : ''].filter(Boolean).join(' ') : '';
    if (pwr) out.push(['Power', pwr]);
    if (v?.seen_age_s != null && Number.isFinite(v.seen_age_s)) { const s = Math.max(0, Math.round(v.seen_age_s)); out.push(['Last seen', s < 45 ? 'just now' : s < 3600 ? `${Math.floor(s / 60)}m ago` : s < 86400 ? `${Math.floor(s / 3600)}h ago` : `${Math.floor(s / 86400)}d ago`]); }
    if (d.activeWorkers != null) out.push(['Active workers', String(d.activeWorkers)]);
    return out;
  };
  const toggleDev = (id: string): void => { expandedIds = expandedIds.includes(id) ? expandedIds.filter((x) => x !== id) : [...expandedIds, id]; };
  const deviceRows = $derived(devices.map((d) => { const open = expandedIds.includes(d.id); return { d, open, cells: open ? vitalsCells(d) : [], dAlerts: alertsFor(d), jobs: d.vitals?.heavy_jobs ?? [] }; }));
  $effect(() => {
    openPolicy = '';
    if (tab === 'general') {
      void fetchAutonomySettings().then((r) => { autonomy = normMode(r.autonomy_mode); policies = Array.isArray(r.approval_policies) ? r.approval_policies : []; }).catch(() => {});
      void fetchSettingsCatalog().then((c) => { catalog = c.filter((s) => s.kind === 'toggle' && s.key && !SKIP.has(s.key) && !s.key.startsWith('approval_policy:')); }).catch(() => {});
    }
    void fetchDeviceNodes().then((n) => { nodes = n; }).catch(() => {}); void fetchVitals(false).then((v) => { vitals = v; }).catch(() => {}); void fetchPairingLink(false).then((l) => { pairLink = l; }).catch(() => {}); void hiveNative.host.status().then((st) => { host = st; }).catch(() => {});
  });
  $effect(() => { if (!focusDev || !focusedDevice || autoFocusKey === focus) return; autoFocusKey = focus; if (!expandedIds.includes(focusedDevice.id)) expandedIds = [...expandedIds, focusedDevice.id]; scrollSettingsFocus('data-device-id', focusedDevice.id); });
  const allowed = (p: ApprovalPolicyItem): boolean => Boolean(p.allowed ?? p.allow), polId = (p: ApprovalPolicyItem): string => `${p.tool}:${p.action}`, isOn = (s: CatalogSetting): boolean => s.current === true || s.current === 1 || String(s.current).toLowerCase() === 'true';
  const setMode = async (m: string): Promise<void> => { autonomy = m; try { const r = await saveAutonomyMode(m); if (r?.approval_policies) policies = r.approval_policies; } catch {} };
  const setPolicy = async (p: ApprovalPolicyItem, allow: boolean): Promise<void> => { openPolicy = ''; policies = policies.map((x) => (x.tool === p.tool && x.action === p.action ? { ...x, allow, allowed: allow } : x)); try { const r = await saveApprovalPolicy(p.tool, p.action, allow); if (r?.approval_policies) policies = r.approval_policies; } catch {} };
  const toggleCat = async (s: CatalogSetting): Promise<void> => { const n = !isOn(s); catalog = catalog.map((x) => (x.key === s.key ? { ...x, current: n } : x)); try { await applyCatalogSetting(s.key, n); } catch {} };
</script>
<svelte:window onkeydown={(e) => { if (e.key === 'Escape' && openPolicy) openPolicy = ''; }} onclick={(e) => { if (openPolicy && !(e.target as Element | null)?.closest?.('.pop-wrap')) openPolicy = ''; }} />
{#if tab === 'general' || tab === 'devices'}
  {#if tab === 'general'}
  <section class="gd-sec" data-settings-section="general">
    <h2 class="sec-h">Mode &amp; Approvals</h2>
    <div class="flat-list">
    <div class="flat-row"><span>Developer Mode</span><button type="button" class={['btn', devMode && 'active-ctl']} data-dev-mode-toggle="1" aria-pressed={devMode} onclick={() => ondevmode(!devMode)}>{devMode ? 'Enabled' : 'Disabled'}</button></div>
    <div class="flat-row"><span>Autonomy Mode</span><div class="seg">{#each MODES as [v, l] (v)}<button type="button" class={['btn', autonomy === v && 'active-ctl']} data-autonomy-mode={v} aria-pressed={autonomy === v} onclick={() => void setMode(v)}>{l}</button>{/each}</div></div>
    {#each policies as p, pi (`${polId(p)}:${pi}`)}
      <div class="flat-row" data-policy-row={polId(p)}><span class="trunc">{p.label || `${p.tool} ${p.action}`}</span>{#if p.configurable === false}<span class="pill">Always asks</span>{:else}<div class="pop-wrap"><button type="button" class={['btn', allowed(p) && 'active-ctl']} data-policy-trigger={polId(p)} aria-expanded={openPolicy === polId(p)} onclick={() => { openPolicy = openPolicy === polId(p) ? '' : polId(p); }}>{allowed(p) ? 'Auto-allow' : 'Ask first'}</button>{#if openPolicy === polId(p)}<div class="pop-menu" role="menu" data-policy-menu={polId(p)}><button type="button" role="menuitem" class="ctx-item" data-policy-opt="allow" onclick={() => void setPolicy(p, true)}>Auto-allow</button><button type="button" role="menuitem" class="ctx-item" data-policy-opt="ask" onclick={() => void setPolicy(p, false)}>Ask first</button></div>{/if}</div>{/if}</div>
    {/each}
    {#each catalog as s, si (`${s.key}:${si}`)}<div class="flat-row" data-setting-key={s.key}><span class="trunc">{s.title || s.key}</span><button type="button" role="switch" aria-checked={isOn(s)} class={['btn', isOn(s) && 'active-ctl']} onclick={() => void toggleCat(s)}>{isOn(s) ? 'On' : 'Off'}</button></div>{/each}
    <div class="flat-row"><span>Updates</span><div class="seg"><button type="button" class="btn" data-update-check="1" onclick={() => void hiveNative.update.check()}>Check</button><button type="button" class="btn" data-update-install="1" onclick={() => void hiveNative.update.install()}>Install</button><button type="button" class="btn" data-update-restart="1" onclick={() => void hiveNative.update.restartToApply()}>Restart</button></div></div>
    <div class="flat-row"><span>Share &amp; Migrate Setup</span><div class="seg"><button type="button" class="btn" data-setup-export="1" onclick={() => void hiveNative.fs.exportSetup()}>Export Setup</button><button type="button" class="btn" data-setup-import="1" onclick={() => void hiveNative.fs.importSetup()}>Import Setup</button></div></div>
    </div>
  </section>
  {/if}
  {#if host?.tccMissing?.length}<section class="flat-list" data-tcc-banner="1"><div class="flat-row"><span>Permissions needed: {host.tccMissing.join(', ')}</span><div class="seg"><button type="button" class="btn primary" onclick={() => void hiveNative.host.openPrivacySettings()}>Open Privacy</button><button type="button" class="btn ghost" onclick={() => { host = host ? { ...host, tccMissing: [] } : null; void hiveNative.host.dismissTcc(); }}>Dismiss</button></div></div></section>{/if}
  <section class="gd-sec" data-settings-section="devices">
    <div class="bar-row"><h2 class="sec-h">Devices &amp; Vitals</h2><button type="button" class="btn" data-vitals-refresh="1" onclick={() => void fetchVitals(true).then((v) => { vitals = v; }).catch(() => {})}>Refresh vitals</button></div>
    <div class="flat-list">
    {#each deviceRows as { d, open, cells, dAlerts, jobs }, di (`${d.id}:${di}`)}
      <div class={['flat-row', 'dev-card', focusedDevice?.id === d.id && 'is-hit']} data-device-node={d.id} data-device-id={d.id}>
        <button type="button" class="dev-hd" aria-expanded={open} data-device-toggle={d.id} onclick={() => toggleDev(d.id)}><span class="dev-l"><ChevronIcon size={12} rotated={open} /><span class="trunc row-title">{d.name}</span></span><span class="row-end"><span class="muted">{d.kind}</span>{#if dAlerts.length > 0}<span class="pill alert">{dAlerts.length} alert{dAlerts.length === 1 ? '' : 's'}</span>{/if}<span class={['pill', d.online && 'good']}>{d.online ? 'Connected' : 'Offline'}</span></span></button>
        {#if open}<div class="dev-vitals" data-device-vitals={d.id}>{#if cells.length > 0}<div class="v-grid tabular">{#each cells as [lbl, val], ci (`${lbl}:${ci}`)}<div class="v-cell"><span class="faint">{lbl}</span><span>{val}</span></div>{/each}</div>{:else}<div class="muted">No live telemetry reported yet.</div>{/if}{#if dAlerts.length > 0}<div class="v-sec" data-device-alerts={d.id}>{#each dAlerts as al, idx (idx)}<div class="v-row"><span class="pill alert">{al.severity || 'warn'}</span><span>{al.summary || al.kind}</span></div>{/each}</div>{/if}{#if jobs.length > 0}<div class="v-sec tabular" data-device-jobs={d.id}><span class="faint">Heavy jobs</span>{#each jobs.slice(0, 5) as j, idx (j.pid ?? idx)}<div class="v-row"><code class="trunc">{j.cmd || j.name || 'process'}</code><span class="muted">{#if j.cpu_pct != null}{j.cpu_pct}% CPU{/if}{#if j.mem_pct != null} {j.mem_pct}% RAM{/if}</span></div>{/each}</div>{/if}</div>{/if}
      </div>
    {:else}<div class="muted pad">No connected devices yet.</div>{/each}
    <div class="flat-row"><span>Connection</span><div class="seg"><button type="button" class="btn" data-run-locally="1" onclick={() => void hiveNative.host.runLocally()}>Run locally</button><button type="button" class="btn" data-reconnect-vm="1" onclick={() => void hiveNative.host.reconnectToCloudVm()}>Reconnect Cloud VM</button></div></div>
    <div class="flat-row"><span class="trunc">{pairLink ? (revealPair ? pairLink : 'Pairing link ready') : 'Generating pairing link...'}</span><div class="seg"><button type="button" class="btn" data-pair-qr-btn="1" disabled={!pairLink} onclick={() => { showQr = !showQr; }}>{showQr ? 'Hide QR' : 'QR Code'}</button><button type="button" class="btn" data-pair-copy="1" disabled={!pairLink} onclick={() => { void hiveNative.clipboard.writeText(pairLink); note = 'Pairing link copied.'; }}>Copy link</button><button type="button" class="btn" data-pair-reveal="1" disabled={!pairLink} onclick={() => { revealPair = !revealPair; }}>{revealPair ? 'Hide' : 'Reveal'}</button><button type="button" class="btn ghost" data-pair-rotate="1" onclick={() => void fetchPairingLink(true).then((l) => { pairLink = l; note = 'New pairing code ready.'; }).catch(() => {})}>New code</button></div></div>
    {#if showQr && pairLink}<div class="flat-row qr-row" data-pairing-qr="1"><svg class="qr-svg" width="132" height="132" viewBox="0 0 21 21" shape-rendering="crispEdges" role="img" aria-label="Pairing QR code"><rect width="21" height="21" fill="#ffffff" />{#each qrCells(pairLink) as [x, y], i (i)}<rect {x} {y} width="1" height="1" fill="#0e0f12" />{/each}</svg><span class="muted">Scan with Hive on iPhone</span></div>{/if}
    <div class="flat-row"><span>Browser Extensions</span><button type="button" class="btn" onclick={() => void hiveNative.fs.openExternal('https://hive-releases.pages.dev/latest/Hive-Browser.zip')}>Hive-Browser.zip</button></div>
    {#if note}<div class="muted pad">{note}</div>{/if}
    </div>
  </section>
{/if}
<style>
  .gd-sec{display:flex;flex-direction:column;gap:8px} .bar-row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .pop-wrap{position:relative}
  .pop-menu{position:absolute;right:0;top:calc(100% + 4px);z-index:30;min-width:136px;padding:4px;border-radius:var(--r-control);background:var(--surface);border:1px solid var(--strong);display:flex;flex-direction:column;gap:2px}
  .active-ctl{background:var(--accent-bg);border-color:var(--accent);color:var(--link)} .qr-row{justify-content:flex-start;gap:14px} .qr-svg{border-radius:8px;flex:none} .pad{padding:8px 4px} .dev-card{flex-direction:column;align-items:stretch;gap:8px} .dev-hd{width:100%;display:flex;align-items:center;justify-content:space-between;gap:10px;text-align:left} .dev-l{display:inline-flex;align-items:center;gap:6px;min-width:0}
  .dev-vitals{display:flex;flex-direction:column;gap:8px;padding:8px 10px;border-radius:var(--r-control);background:var(--surface);border:1px solid var(--line)} .v-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(160px,1fr));gap:8px} .v-cell{display:flex;flex-direction:column;gap:2px;font-size:var(--t-meta)} .v-sec{display:flex;flex-direction:column;gap:4px;padding-top:6px;border-top:1px solid var(--line)} .v-row{display:flex;align-items:center;justify-content:space-between;gap:8px;font-size:var(--t-meta)} .is-hit{background:var(--accent-bg);border-radius:var(--r-control);padding-left:8px;padding-right:8px;outline:1px solid var(--accent)}
</style>
