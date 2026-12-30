<script lang="ts">
  import { fetchAiAccounts, fetchAiQuotas, fetchMdmStatus, fetchTtsStatus, fetchVoiceStatus, fetchVoiceTranscripts, installServerTts, runAccountAction, saveVoiceSettings, searchKnowledgeItems, type AiAccountItem, type AiQuotaBucket, type KnowledgeHit, type MdmStatusData, type TtsStatusData, type VoiceStatusData, type VoiceTranscriptItem } from '../../lib/api/settings-api.js';
  import { hiveNative } from '../../lib/bridge.js';
  const VMODES = [['local', 'Local'], ['vm', 'Server'], ['auto', 'Auto']] as const;
  let { tab }: { tab: 'ai' | 'voice' | 'knowledge' | 'advanced' } = $props();
  let accounts = $state<AiAccountItem[]>([]), quotas = $state<Record<string, { buckets?: AiQuotaBucket[] }>>({});
  let voice = $state<VoiceStatusData | null>(null), tts = $state<TtsStatusData | null>(null), wakeWord = $state(false), transcripts = $state<VoiceTranscriptItem[]>([]), ttsBusy = $state(false);
  let kbQuery = $state(''), kbItems = $state<KnowledgeHit[]>([]), kbFrame = $state(false), mdm = $state<MdmStatusData | null>(null);
  const loadKb = (q: string): void => { void searchKnowledgeItems(q).then((r) => { kbItems = r; }).catch(() => { kbItems = []; }); };
  $effect(() => {
    if (tab === 'ai') { void fetchAiAccounts().then((a) => { accounts = a; }).catch(() => {}); void fetchAiQuotas(false).then((q) => { quotas = q; }).catch(() => {}); }
    else if (tab === 'voice') { void fetchVoiceStatus().then((v) => { voice = v; wakeWord = Boolean(v?.settings?.wake_word); }).catch(() => {}); void fetchTtsStatus().then((t) => { tts = t; }).catch(() => {}); void fetchVoiceTranscripts().then((tr) => { transcripts = tr; }).catch(() => {}); }
    else if (tab === 'knowledge') loadKb(kbQuery);
    else void fetchMdmStatus().then((m) => { mdm = m; }).catch(() => {});
  });
  const runOn = $derived(voice?.settings?.run_on || 'auto');
  const pctOf = (b: AiQuotaBucket): number => b.remaining_pct != null ? Math.max(0, Math.min(100, Math.round(b.remaining_pct))) : (b.limit ? Math.max(0, Math.min(100, Math.round(((b.limit - (b.used || 0)) / b.limit) * 100))) : 0);
  const bucketsFor = (a: AiAccountItem): AiQuotaBucket[] => a.buckets?.length ? a.buckets : (quotas[a.id]?.buckets ?? []);
  const actAcct = async (action: 'login' | 'default', id: string): Promise<void> => { try { const r = await runAccountAction(action, id); if (r?.accounts) accounts = r.accounts; } catch {} };
  const installTts = async (): Promise<void> => { ttsBusy = true; try { await installServerTts(); await hiveNative.tts.installLocal(); tts = await fetchTtsStatus(); } catch {} finally { ttsBusy = false; } };
</script>
{#if tab === 'ai'}
  <section class="flat-list" data-settings-section="ai">
    <div class="flat-row"><span class="sec-h">AI Accounts &amp; Quota</span><button type="button" class="btn" data-refresh-quota="1" onclick={() => void fetchAiQuotas(true).then((q) => { quotas = q; }).catch(() => {})}>Refresh quota</button></div>
    {#each accounts as a (a.id)}
      <div class="flat-row stack" data-ai-account={a.id}>
        <div class="bar-row"><span class="row-title">{a.label}</span><div class="seg">{#if a.default}<span class="pill accent">Default</span>{:else if a.signed_in}<button type="button" class="btn" onclick={() => void actAcct('default', a.id)}>Set default</button>{:else if a.installed !== false}<button type="button" class="btn" onclick={() => void actAcct('login', a.id)}>Sign in</button>{:else}<span class="muted">Not installed</span>{/if}</div></div>
        {#each bucketsFor(a) as b (b.label)}<div class="q-item"><div class="bar-row muted"><span>{b.label}</span><span class="tabular">{pctOf(b)}% left</span></div><div class="q-track"><div class="q-fill" style={`width:${Math.max(2, pctOf(b))}%;background:${pctOf(b) <= 15 ? 'var(--alert)' : 'var(--good)'}`}></div></div></div>{/each}
      </div>
    {:else}<div class="muted pad">No AI accounts configured yet.</div>{/each}
    <div class="flat-row"><span>MCP &amp; CLI Harnesses</span><span class="row-end"><span class="muted">Claude Code, Codex, Gemini CLI, Antigravity</span><button type="button" class="btn" onclick={() => void hiveNative.clipboard.writeText('/Applications/Hive.app/Contents/MacOS/hive connect')}>Copy connect</button></span></div>
  </section>
{:else if tab === 'voice'}
  <section class="flat-list" data-settings-section="voice">
    <div class="flat-row"><span>Parakeet STT</span><div class="seg"><span class={['pill', voice?.vm_installed && 'good']}>{voice?.vm_installed ? 'Ready' : 'Not installed'}</span>{#each VMODES as [v, l] (v)}<button type="button" class={['btn', runOn === v && 'active-ctl']} data-voice-mode={v} onclick={() => void saveVoiceSettings({ run_on: v }).then((r) => { voice = r; }).catch(() => {})}>{l}</button>{/each}<button type="button" role="switch" aria-checked={voice?.settings?.auto_paste !== false} class={['btn', voice?.settings?.auto_paste !== false && 'active-ctl']} data-voice-autopaste="1" onclick={() => void saveVoiceSettings({ auto_paste: voice?.settings?.auto_paste === false }).then((r) => { voice = r; }).catch(() => {})}>Auto-paste</button></div></div>
    <div class="flat-row"><span>Wake Word</span><button type="button" role="switch" aria-checked={wakeWord} class={['btn', wakeWord && 'active-ctl']} data-wake-word="1" onclick={() => { wakeWord = !wakeWord; void hiveNative.voice.setWakeWord(wakeWord); }}>{wakeWord ? 'On' : 'Off'}</button></div>
    <div class="flat-row"><span>Kokoro TTS</span><div class="seg"><span class={['pill', tts?.vm_installed && 'good']}>{tts?.vm_installed ? 'Ready' : 'Not installed'}</span>{#if tts?.vm_installed}<button type="button" class="btn" data-tts-test="1" onclick={() => void hiveNative.tts.speak('Hive voice is ready.', 'Test')}>Test voice</button><button type="button" class="btn ghost" onclick={() => void hiveNative.tts.stop()}>Stop</button>{:else}<button type="button" class="btn primary" disabled={ttsBusy} onclick={() => void installTts()}>{ttsBusy ? 'Installing...' : `Download (~${tts?.size_mb || 310} MB)`}</button>{/if}</div></div>
    <div class="flat-row"><span>Privacy &amp; Permissions</span><div class="seg"><button type="button" class="btn" data-mic-settings="1" onclick={() => void hiveNative.voice.openMicSettings()}>Mic Settings</button><button type="button" class="btn" data-input-settings="1" onclick={() => void hiveNative.voice.openInputSettings()}>Input Monitoring</button></div></div>
    {#each transcripts.slice(0, 12) as tr, i (tr.id ?? i)}<div class="flat-row" data-voice-transcript={i}><span class="trunc">{tr.text}</span><span class="muted">{tr.engine || 'parakeet'}</span></div>{:else}<div class="muted pad">No recent voice transcripts.</div>{/each}
  </section>
{:else if tab === 'knowledge'}
  <section class="flat-list" data-settings-section="knowledge">
    <div class="flat-row"><input type="search" class="in-field" placeholder="Search facts and objects..." aria-label="Search knowledge" data-knowledge-search="1" bind:value={kbQuery} oninput={() => loadKb(kbQuery)} /><button type="button" class={['btn', kbFrame && 'active-ctl']} data-knowledge-iframe-toggle="1" onclick={() => { kbFrame = !kbFrame; }}>{kbFrame ? 'Inline list' : 'Full view'}</button></div>
    {#if kbFrame}<iframe class="kb-frame" src="/api/knowledge/view?tab=facts&chrome=single" title="Knowledge explorer" data-knowledge-iframe="1"></iframe>
    {:else}{#each kbItems.slice(0, 30) as it, i (it.id ?? i)}<div class="flat-row" data-knowledge-item={i}><span class="trunc">{it.title || it.key || it.value || 'Item'}</span><span class="row-end">{#if it.value && (it.title || it.key)}<span class="muted trunc val">{it.value}</span>{/if}<span class="pill">{it.kind || it.tier || 'fact'}</span></span></div>{:else}<div class="muted pad">No matching knowledge items.</div>{/each}{/if}
  </section>
{:else}
  <section class="flat-list" data-settings-section="advanced">
    <div class="flat-row"><span>Autopilot &amp; MDM Profiles</span><div class="seg"><button type="button" class="btn primary" data-dl-macos="1" onclick={() => void hiveNative.fs.downloadAutopilotProfile('macos', 'Hive-Autopilot-macOS.mobileconfig', true)}>Mac Profile</button><button type="button" class="btn" data-dl-ios="1" onclick={() => void hiveNative.fs.downloadAutopilotProfile('ios', 'Hive-Autopilot-iOS.mobileconfig', true)}>iOS Profile</button><button type="button" class="btn" data-dl-win="1" onclick={() => void hiveNative.fs.downloadAutopilotProfile('windows', 'Hive-Browser-Extension-Policy.ps1', false)}>Windows Policy</button></div></div>
    <div class="flat-row"><span>Enrolled Devices</span><span class="tabular muted">{mdm?.devices?.length ?? 0}</span></div>
    <div class="flat-row"><span>Root Helper</span><span class={['pill', mdm?.rootd_installed && 'good']}>{mdm?.rootd_installed ? 'Active' : 'Optional'}</span></div>
    <div class="flat-row"><span>CRX3 Extension ID</span><span class="muted">{mdm?.crx?.ext_id || 'ready'}</span></div>
    <div class="flat-row"><span>Platform</span><span class="muted">{hiveNative.platform}</span></div>
  </section>
{/if}
<style>
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .stack{flex-direction:column;align-items:stretch;gap:8px} .bar-row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  .q-item{display:flex;flex-direction:column;gap:3px} .q-track{height:5px;border-radius:var(--r-pill);background:var(--surface-2);overflow:hidden} .q-fill{height:100%;border-radius:var(--r-pill)}
  .active-ctl{background:var(--accent-bg);border-color:var(--accent);color:var(--link)} .kb-frame{width:100%;height:500px;border:0;display:block;background:var(--bg)} .val{max-width:260px} .pad{padding:8px 4px}
</style>
