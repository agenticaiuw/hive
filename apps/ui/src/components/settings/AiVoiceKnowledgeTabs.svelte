<script lang="ts">
  import { fetchAiAccounts, fetchAiQuotas, fetchMdmStatus, fetchTtsStatus, fetchVoiceStatus, fetchVoiceTranscripts, installServerTts, runAccountAction, saveVoiceSettings, type AiAccountItem, type AiQuotaBucket, type MdmStatusData, type TtsStatusData, type VoiceStatusData, type VoiceTranscriptItem } from '../../lib/api/settings-api.js';
  import { hiveNative, type ExternalHarnessStatus } from '../../lib/bridge.js';
  import KnowledgeTab from './KnowledgeTab.svelte';
  const VMODES = [['local', 'Local'], ['vm', 'Server'], ['auto', 'Auto']] as const;
  let { tab, focus = '', devMode = false }: { tab: 'ai' | 'voice' | 'knowledge' | 'advanced'; focus?: string; devMode?: boolean } = $props();
  let accounts = $state<AiAccountItem[]>([]), quotas = $state<Record<string, { buckets?: AiQuotaBucket[] }>>({});
  let voice = $state<VoiceStatusData | null>(null), tts = $state<TtsStatusData | null>(null), wakeWord = $state(false), transcripts = $state<VoiceTranscriptItem[]>([]), ttsBusy = $state(false);
  let mdm = $state<MdmStatusData | null>(null), harnessStatus = $state<ExternalHarnessStatus>({ supported: false, autoConnect: true, harnesses: [] }), harnessBusy = $state(false);
  $effect(() => {
    if (tab === 'ai') { void fetchAiAccounts().then((a) => { accounts = a; }).catch(() => {}); void fetchAiQuotas(false).then((q) => { quotas = q; }).catch(() => {}); void hiveNative.harnesses.status().then((s) => { harnessStatus = s; }).catch(() => {}); }
    else if (tab === 'voice') { void fetchVoiceStatus().then((v) => { voice = v; wakeWord = Boolean(v?.settings?.wake_word); }).catch(() => {}); void fetchTtsStatus().then((t) => { tts = t; }).catch(() => {}); void fetchVoiceTranscripts().then((tr) => { transcripts = tr; }).catch(() => {}); }
    else if (tab === 'advanced') void fetchMdmStatus().then((m) => { mdm = m; }).catch(() => {});
  });
  const runOn = $derived(voice?.settings?.run_on || 'auto');
  const pctOf = (b: AiQuotaBucket): number => b.remaining_pct != null ? Math.max(0, Math.min(100, Math.round(b.remaining_pct))) : (b.limit ? Math.max(0, Math.min(100, Math.round(((b.limit - (b.used || 0)) / b.limit) * 100))) : 0);
  const bucketsFor = (a: AiAccountItem): AiQuotaBucket[] => a.buckets?.length ? a.buckets : (quotas[a.id]?.buckets ?? []);
  const actAcct = async (action: 'login' | 'default', id: string): Promise<void> => { try { const r = await runAccountAction(action, id); if (r?.accounts) accounts = r.accounts; } catch {} };
  const installTts = async (): Promise<void> => { ttsBusy = true; try { await installServerTts(); await hiveNative.tts.installLocal(); tts = await fetchTtsStatus(); } catch {} finally { ttsBusy = false; } };
  const anyHarnessConnected = $derived(harnessStatus.harnesses.some((h) => h.mcp || h.hooks));
  const actHarnesses = async (fn: () => Promise<ExternalHarnessStatus>): Promise<void> => { harnessBusy = true; try { harnessStatus = await fn(); } catch {} finally { harnessBusy = false; } };
</script>
{#if tab === 'ai'}
  <section class="flat-list" data-settings-section="ai">
    <div class="flat-row"><span class="sec-h">AI Subscriptions &amp; Quota</span><button type="button" class="btn" data-refresh-quota="1" onclick={() => void fetchAiQuotas(true).then((q) => { quotas = q; }).catch(() => {})}>Refresh quota</button></div>
    {#each accounts as a, ai (`${a.id}:${ai}`)}
      <div class="flat-row stack" data-ai-account={a.id}>
        <div class="bar-row"><span class="row-title">{a.label}</span><div class="seg">{#if a.default}<span class="pill accent">Default</span>{:else if a.signed_in}<button type="button" class="btn" onclick={() => void actAcct('default', a.id)}>Set default</button>{:else if a.installed !== false}<button type="button" class="btn" onclick={() => void actAcct('login', a.id)}>Sign in</button>{:else}<span class="muted">Not installed</span>{/if}</div></div>
        {#each bucketsFor(a) as b, bi (`${b.label}:${bi}`)}<div class="q-item"><div class="bar-row muted"><span>{b.label}</span><span class="tabular">{pctOf(b)}% left</span></div><div class="q-track"><div class="q-fill" style={`width:${Math.max(2, pctOf(b))}%;background:${pctOf(b) <= 15 ? 'var(--alert)' : 'var(--good)'}`}></div></div></div>{/each}
      </div>
    {:else}<div class="muted pad">No AI subscriptions connected yet.</div>{/each}
    <div class="flat-row">
      <span>External Harnesses</span>
      <div class="seg">
        {#if harnessStatus.supported}
          <span class={['pill', anyHarnessConnected && 'good']}>{anyHarnessConnected ? 'Connected' : 'Disconnected'}</span>
          <button type="button" role="switch" aria-checked={anyHarnessConnected} class={['btn', anyHarnessConnected && 'active-ctl']} disabled={harnessBusy} data-harnesses-toggle="1" onclick={() => void actHarnesses(() => anyHarnessConnected ? hiveNative.harnesses.disconnect('all') : hiveNative.harnesses.connect('all'))}>{anyHarnessConnected ? 'Disconnect all' : 'Connect all'}</button>
          <button type="button" role="switch" aria-checked={harnessStatus.autoConnect} class={['btn', harnessStatus.autoConnect && 'active-ctl']} disabled={harnessBusy} data-harnesses-autoconnect="1" onclick={() => void actHarnesses(() => hiveNative.harnesses.setAutoConnect(!harnessStatus.autoConnect))}>Auto-connect</button>
        {:else}
          <span class="muted">Claude, Codex, Gemini, Antigravity</span>
          <button type="button" class="btn" onclick={() => void hiveNative.clipboard.writeText('/Applications/Hive.app/Contents/MacOS/hive connect')}>Copy connect</button>
          <button type="button" class="btn" onclick={() => void hiveNative.clipboard.writeText('/Applications/Hive.app/Contents/MacOS/hive disconnect')}>Copy disconnect</button>
        {/if}
      </div>
    </div>
    {#each harnessStatus.harnesses as h, hi (`${h.id}:${hi}`)}
      <div class="flat-row" data-harness-row={h.id}>
        <span>{h.name}</span>
        <div class="seg">
          <span class="muted">{!h.installed ? 'Not installed' : h.mcp && h.hooks ? 'MCP + Hooks' : (h.mcp || h.hooks) ? 'Partial' : 'Disconnected'}</span>
          {#if h.installed || h.mcp || h.hooks}
            <button type="button" role="switch" aria-checked={h.mcp || h.hooks} class={['btn', (h.mcp || h.hooks) && 'active-ctl']} disabled={harnessBusy} data-harness-toggle={h.id} onclick={() => void actHarnesses(() => (h.mcp || h.hooks) ? hiveNative.harnesses.disconnect(h.id) : hiveNative.harnesses.connect(h.id))}>{(h.mcp || h.hooks) ? 'On' : 'Off'}</button>
          {/if}
        </div>
      </div>
    {/each}
  </section>
{:else if tab === 'voice'}
  <section class="flat-list" data-settings-section="voice">
    <div class="flat-row"><span>Parakeet STT</span><div class="seg"><span class={['pill', voice?.vm_installed && 'good']}>{voice?.vm_installed ? 'Ready' : 'Not installed'}</span>{#each VMODES as [v, l] (v)}<button type="button" class={['btn', runOn === v && 'active-ctl']} data-voice-mode={v} onclick={() => void saveVoiceSettings({ run_on: v }).then((r) => { voice = r; }).catch(() => {})}>{l}</button>{/each}<button type="button" role="switch" aria-checked={voice?.settings?.auto_paste !== false} class={['btn', voice?.settings?.auto_paste !== false && 'active-ctl']} data-voice-autopaste="1" onclick={() => void saveVoiceSettings({ auto_paste: voice?.settings?.auto_paste === false }).then((r) => { voice = r; }).catch(() => {})}>Auto-paste</button></div></div>
    <div class="flat-row"><span>Wake Word</span><button type="button" role="switch" aria-checked={wakeWord} class={['btn', wakeWord && 'active-ctl']} data-wake-word="1" onclick={() => { wakeWord = !wakeWord; void hiveNative.voice.setWakeWord(wakeWord); }}>{wakeWord ? 'On' : 'Off'}</button></div>
    <div class="flat-row"><span>Kokoro TTS</span><div class="seg"><span class={['pill', tts?.vm_installed && 'good']}>{tts?.vm_installed ? 'Ready' : 'Not installed'}</span>{#if tts?.vm_installed}<button type="button" class="btn" data-tts-test="1" onclick={() => void hiveNative.tts.speak('Hive voice is ready.', 'Test')}>Test voice</button><button type="button" class="btn ghost" onclick={() => void hiveNative.tts.stop()}>Stop</button>{:else}<button type="button" class="btn primary" disabled={ttsBusy} onclick={() => void installTts()}>{ttsBusy ? 'Installing...' : `Download (~${tts?.size_mb || 310} MB)`}</button>{/if}</div></div>
    <div class="flat-row"><span>Privacy &amp; Permissions</span><div class="seg"><button type="button" class="btn" data-mic-settings="1" onclick={() => void hiveNative.voice.openMicSettings()}>Mic Settings</button><button type="button" class="btn" data-input-settings="1" onclick={() => void hiveNative.voice.openInputSettings()}>Input Monitoring</button></div></div>
  </section>
  <section class="av-sec"><h2 class="sec-h">Recent Transcripts</h2><div class="flat-list">
    {#each transcripts.slice(0, 12) as tr, i (tr.id ?? i)}<div class="flat-row" data-voice-transcript={i}><span class="trunc">{tr.text}</span><span class="muted">{tr.engine || 'parakeet'}</span></div>{:else}<div class="muted pad">No recent voice transcripts.</div>{/each}
  </div></section>
{:else if tab === 'knowledge'}
  <KnowledgeTab {focus} {devMode} />
{:else}
  <section class="flat-list" data-settings-section="advanced">
    <div class="flat-row"><span>Autopilot &amp; MDM Profiles</span><div class="seg"><button type="button" class="btn primary" data-dl-macos="1" onclick={() => void hiveNative.fs.downloadAutopilotProfile('macos', 'Hive-Autopilot-macOS.mobileconfig', true)}>Mac Profile</button><button type="button" class="btn" data-dl-ios="1" onclick={() => void hiveNative.fs.downloadAutopilotProfile('ios', 'Hive-Autopilot-iOS.mobileconfig', true)}>iOS Profile</button><button type="button" class="btn" data-dl-win="1" onclick={() => void hiveNative.fs.downloadAutopilotProfile('windows', 'Hive-Browser-Extension-Policy.ps1', false)}>Windows Policy</button></div></div>
    <div class="flat-row"><span>Enrolled Devices</span><span class="tabular muted">{mdm?.devices?.length ?? 0}</span></div>
    <div class="flat-row"><span>Root Helper</span><span class={['pill', mdm?.rootd_installed && 'good']}>{mdm?.rootd_installed ? 'Active' : 'Optional'}</span></div>
    {#if devMode}<div class="flat-row" data-crx-ext-id="1"><span>CRX3 Extension ID</span><span class="muted">{mdm?.crx?.ext_id || 'ready'}</span></div>{/if}
    <div class="flat-row"><span>Platform</span><span class="muted">{hiveNative.platform}</span></div>
  </section>
{/if}
<style>
  .av-sec{display:flex;flex-direction:column;gap:8px}
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .stack{flex-direction:column;align-items:stretch;gap:8px} .bar-row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  .q-item{display:flex;flex-direction:column;gap:3px} .q-track{height:5px;border-radius:var(--r-pill);background:var(--surface-2);overflow:hidden} .q-fill{height:100%;border-radius:var(--r-pill)}
  .active-ctl{background:var(--accent-bg);border-color:var(--accent);color:var(--link)} .pad{padding:8px 4px}
</style>
