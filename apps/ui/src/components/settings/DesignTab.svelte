<script lang="ts">
  import { deleteRule, updateRule } from '../../lib/api/client.js';
  import { DEFAULT_DESIGN_PACK, fetchDesignPack, formatScopeLabel, saveDesignPack, type DesignPackData, type DesignProjectOverride } from '../../lib/api/settings-api.js';
  import type { ActiveRuleItem } from '../../lib/types/hive.js';
  type SecKey = 'palette' | 'typography' | 'borders_and_layout' | 'controls_and_interaction' | 'ornamentation_and_copy';
  type SwitchDef = { id: string; label: string; keys: readonly string[] };
  type StepperDef = { key: string; label: string; min: number; max: number; fallback: number };
  type SecSpec = { sec: SecKey; title: string; fontInput?: boolean; stepper?: StepperDef; switches: readonly SwitchDef[] };
  const SECTIONS: readonly SecSpec[] = [
    { sec: 'typography', title: 'Typography', fontInput: true, stepper: { key: 'max_font_sizes', label: 'Max font sizes', min: 2, max: 10, fallback: 5 }, switches: [
      { id: 'ban_uppercase_eyebrows', label: 'Avoid uppercase eyebrows', keys: ['ban_uppercase_eyebrows'] },
      { id: 'ban_mono_nav_controls', label: 'Avoid monospace nav controls', keys: ['ban_mono_nav_controls'] },
      { id: 'require_tabular_nums_on_numeric', label: 'Tabular numerals on numbers', keys: ['require_tabular_nums_on_numeric'] },
      { id: 'text_wrap_balance_on_subtitles', label: 'Balanced subtitle wrapping', keys: ['text_wrap_balance_on_subtitles'] },
    ] },
    { sec: 'borders_and_layout', title: 'Borders & Layout', stepper: { key: 'max_nested_border_depth', label: 'Max nested border depth', min: 0, max: 3, fallback: 1 }, switches: [
      { id: 'ban_left_accent_bars', label: 'No left accent bars', keys: ['ban_left_accent_bars'] },
      { id: 'concentric_corner_radii', label: 'Concentric corner radii', keys: ['concentric_corner_radii'] },
      { id: 'ban_nested_modals', label: 'No nested modals', keys: ['ban_nested_modals'] },
    ] },
    { sec: 'controls_and_interaction', title: 'Controls & Interaction', stepper: { key: 'max_primary_buttons_per_view', label: 'Max primary buttons per view', min: 1, max: 4, fallback: 1 }, switches: [
      { id: 'ban_native_select', label: 'Avoid native dropdowns', keys: ['ban_native_select'] },
      { id: 'pointing_hand_cursor', label: 'Pointer cursor on interactive controls', keys: ['pointing_hand_cursor'] },
      { id: 'ban_lightbox_chrome', label: 'Minimal lightbox chrome', keys: ['ban_lightbox_chrome'] },
      { id: 'ban_row_inline_delete_x', label: 'Avoid inline delete buttons', keys: ['ban_row_inline_delete_x'] },
    ] },
    { sec: 'ornamentation_and_copy', title: 'Copy & Ornamentation', switches: [
      { id: 'ban_middle_dot_separators', label: 'No middle dot separators', keys: ['ban_middle_dot_separators'] },
      { id: 'ban_pipe_separators', label: 'No pipe separators', keys: ['ban_pipe_separators'] },
      { id: 'ban_icons', label: 'No sparkle/wand or emoji UI icons', keys: ['ban_sparkle_and_wand_icons', 'ban_emoji_ui_icons'] },
      { id: 'ban_decor', label: 'No decorative gradients/grids/pulsing dots', keys: ['ban_decorative_gradients', 'ban_grid_backgrounds', 'ban_pulsing_dots'] },
      { id: 'ban_raw_json_or_epoch_dumps', label: 'No raw JSON or epoch dumps', keys: ['ban_raw_json_or_epoch_dumps'] },
      { id: 'ban_ai_buzzwords', label: 'No AI buzzwords', keys: ['ban_ai_buzzwords'] },
    ] },
  ];
  const mergePack = (raw?: DesignPackData): DesignPackData => ({
    ...DEFAULT_DESIGN_PACK, ...(raw && typeof raw === 'object' ? raw : {}),
    palette: { ...DEFAULT_DESIGN_PACK.palette, ...(raw?.palette ?? {}) },
    typography: { ...DEFAULT_DESIGN_PACK.typography, ...(raw?.typography ?? {}) },
    borders_and_layout: { ...DEFAULT_DESIGN_PACK.borders_and_layout, ...(raw?.borders_and_layout ?? {}) },
    controls_and_interaction: { ...DEFAULT_DESIGN_PACK.controls_and_interaction, ...(raw?.controls_and_interaction ?? {}) },
    ornamentation_and_copy: { ...DEFAULT_DESIGN_PACK.ornamentation_and_copy, ...(raw?.ornamentation_and_copy ?? {}) },
    project_overrides: raw?.project_overrides && typeof raw.project_overrides === 'object' ? { ...raw.project_overrides } : {},
  });
  let { devMode = false }: { devMode?: boolean } = $props();
  let pack = $state<DesignPackData>(mergePack()), antiSlop = $state(true), designRules = $state<ActiveRuleItem[]>([]), statusMsg = $state(''), statusErr = $state(false);
  let accentDraft = $state('#5B9BF8'), fontDraft = $state('Inter'), clearTimer = 0;
  let editRuleId = $state<number | null>(null), editText = $state(''), editScope = $state(''), ruleSaving = $state(false), ruleErr = $state('');
  const syncDrafts = (p: DesignPackData): void => { accentDraft = String(p.palette?.primary_accent || '#5B9BF8'); fontDraft = String(p.typography?.primary_font || 'Inter'); };
  $effect(() => { void fetchDesignPack().then((r) => { if (r?.pack) pack = mergePack(r.pack); if (typeof r?.anti_slop_enabled === 'boolean') antiSlop = r.anti_slop_enabled; if (Array.isArray(r?.design_rules)) designRules = r.design_rules; syncDrafts(pack); }).catch(() => {}); });
  const flash = (msg: string, isErr = false): void => { if (clearTimer) clearTimeout(clearTimer); statusMsg = msg; statusErr = isErr; if (!isErr && msg) clearTimer = window.setTimeout(() => { if (statusMsg === msg) statusMsg = ''; }, 1800); };
  const persist = async (patch: { anti_slop_enabled?: boolean; pack?: DesignPackData }): Promise<void> => {
    flash('Saving...');
    try { const res = await saveDesignPack(patch); if (res?.pack) { pack = mergePack(res.pack); syncDrafts(pack); } if (typeof res?.anti_slop_enabled === 'boolean') antiSlop = res.anti_slop_enabled; if (Array.isArray(res?.design_rules)) designRules = res.design_rules; flash('Saved'); }
    catch (e) { flash(e instanceof Error ? e.message : 'Could not save design preferences.', true); }
  };
  const secObj = (sec: SecKey): Record<string, unknown> => (pack[sec] as Record<string, unknown>) ?? {};
  const updateSec = (sec: SecKey, ch: Record<string, unknown>): void => { const next: DesignPackData = { ...pack, [sec]: { ...secObj(sec), ...ch } }; pack = next; void persist({ pack: next }); };
  const swOn = (sec: SecKey, keys: readonly string[]): boolean => keys.some((k) => Boolean(secObj(sec)[k]));
  const toggleSw = (sec: SecKey, keys: readonly string[]): void => { const n = !swOn(sec, keys), ch: Record<string, boolean> = {}; for (const k of keys) ch[k] = n; updateSec(sec, ch); };
  const numVal = (sec: SecKey, st: StepperDef): number => Number(secObj(sec)[st.key] ?? st.fallback);
  const stepNum = (sec: SecKey, st: StepperDef, d: number): void => { const cur = numVal(sec, st), n = Math.max(st.min, Math.min(st.max, cur + d)); if (n !== cur) updateSec(sec, { [st.key]: n }); };
  const yellowOn = $derived.by(() => { const y = pack.palette?.ban_yellow_accents; return typeof y === 'boolean' ? y : Boolean(y?.enabled); });
  const toggleYellow = (): void => { const cur = pack.palette?.ban_yellow_accents, n = !yellowOn; updateSec('palette', { ban_yellow_accents: cur && typeof cur === 'object' ? { ...cur, enabled: n } : { enabled: n, h_min: 36, h_max: 68, s_min: 0.35, l_min: 0.25, l_max: 0.82 } }); };
  const validHex = (s: string): boolean => /^#(?:[0-9a-f]{3}|[0-9a-f]{6})$/i.test(s.trim());
  const swatchHex = $derived(validHex(accentDraft) ? accentDraft.trim() : String(pack.palette?.primary_accent || '#5B9BF8'));
  const saveAccent = (): void => { const v = accentDraft.trim(); if (!validHex(v) || v === pack.palette?.primary_accent) { accentDraft = String(pack.palette?.primary_accent || '#5B9BF8'); return; } updateSec('palette', { primary_accent: v }); };
  const saveFont = (): void => { const v = fontDraft.trim(); if (!v || v === pack.typography?.primary_font) { fontDraft = String(pack.typography?.primary_font || 'Inter'); return; } updateSec('typography', { primary_font: v }); };
  const projectEntries = $derived(Object.entries(pack.project_overrides ?? {}).sort(([a], [b]) => a.localeCompare(b)));
  const toggleProjDark = (slug: string, cfg: DesignProjectOverride): void => { const d = !cfg.dark_mode_only, next: DesignPackData = { ...pack, project_overrides: { ...(pack.project_overrides ?? {}), [slug]: { ...cfg, dark_mode_only: d, ...(typeof cfg.adaptive_theme === 'boolean' ? { adaptive_theme: !d } : {}) } } }; pack = next; void persist({ pack: next }); };
  const startEditRule = (r: ActiveRuleItem): void => { editRuleId = r.id; editText = r.text; editScope = r.scope || ''; ruleErr = ''; };
  const saveRule = async (id: number): Promise<void> => { const text = editText.trim(), scope = editScope.trim(); if (!text || ruleSaving) return; ruleSaving = true; ruleErr = ''; try { await updateRule(id, { text, scope }); designRules = designRules.map((r) => (r.id === id ? { ...r, text, scope } : r)); editRuleId = null; } catch (e) { ruleErr = e instanceof Error ? e.message : 'Could not save rule.'; } finally { ruleSaving = false; } };
  const removeRule = async (id: number): Promise<void> => { await deleteRule(id); if (editRuleId === id) editRuleId = null; designRules = designRules.filter((r) => r.id !== id); };
</script>
<div class="dp-wrap" data-settings-section="design">
  <section class="dp-sec">
    <div class="bar-row"><h2 class="sec-h">Design Verification</h2>{#if statusMsg}<span class={statusErr ? 'err-msg' : 'muted'} data-design-status="1">{statusMsg}</span>{/if}</div>
    <div class="flat-list"><div class="flat-row"><span>Anti-slop UI verification</span><button type="button" role="switch" aria-checked={antiSlop} class={['btn', antiSlop && 'active-ctl']} data-design-toggle="anti_slop_enabled" onclick={() => { antiSlop = !antiSlop; void persist({ anti_slop_enabled: antiSlop }); }}>{antiSlop ? 'On' : 'Off'}</button></div></div>
  </section>
  <section class="dp-sec">
    <h2 class="sec-h">Palette</h2>
    <div class="flat-list">
      <div class="flat-row"><span>Dark mode default</span><button type="button" role="switch" aria-checked={Boolean(pack.palette?.dark_mode_default)} class={['btn', pack.palette?.dark_mode_default && 'active-ctl']} data-design-toggle="dark_mode_default" onclick={() => updateSec('palette', { dark_mode_default: !pack.palette?.dark_mode_default })}>{pack.palette?.dark_mode_default ? 'On' : 'Off'}</button></div>
      <div class="flat-row"><span>Enforce dark canvas</span><button type="button" role="switch" aria-checked={Boolean(pack.palette?.enforce_dark_canvas)} class={['btn', pack.palette?.enforce_dark_canvas && 'active-ctl']} data-design-toggle="enforce_dark_canvas" onclick={() => updateSec('palette', { enforce_dark_canvas: !pack.palette?.enforce_dark_canvas })}>{pack.palette?.enforce_dark_canvas ? 'On' : 'Off'}</button></div>
      <div class="flat-row"><label class="row-lbl" for="design-primary-accent">Primary accent color</label><div class="seg"><span class="swatch" style={`background:${swatchHex}`} aria-hidden="true"></span><input id="design-primary-accent" type="text" class="in-field hex-in tabular" data-design-accent="1" bind:value={accentDraft} onchange={saveAccent} onblur={saveAccent} placeholder="#5B9BF8" /></div></div>
      <div class="flat-row"><span>Avoid yellow accents</span><button type="button" role="switch" aria-checked={yellowOn} class={['btn', yellowOn && 'active-ctl']} data-design-toggle="ban_yellow_accents" onclick={toggleYellow}>{yellowOn ? 'On' : 'Off'}</button></div>
    </div>
  </section>
  {#each SECTIONS as s (s.sec)}
    <section class="dp-sec">
      <h2 class="sec-h">{s.title}</h2>
      <div class="flat-list">
        {#if s.fontInput}<div class="flat-row"><label class="row-lbl" for="design-primary-font">Primary font</label><input id="design-primary-font" type="text" class="in-field font-in" data-design-font="1" bind:value={fontDraft} onchange={saveFont} onblur={saveFont} placeholder="Inter" /></div>{/if}
        {#if s.stepper}<div class="flat-row"><span>{s.stepper.label}</span><div class="seg" data-design-stepper={s.stepper.key}><button type="button" class="btn step-btn" aria-label={`Decrease ${s.stepper.label.toLowerCase()}`} disabled={numVal(s.sec, s.stepper) <= s.stepper.min} onclick={() => stepNum(s.sec, s.stepper!, -1)}>-</button><span class="step-val tabular">{numVal(s.sec, s.stepper)}</span><button type="button" class="btn step-btn" aria-label={`Increase ${s.stepper.label.toLowerCase()}`} disabled={numVal(s.sec, s.stepper) >= s.stepper.max} onclick={() => stepNum(s.sec, s.stepper!, 1)}>+</button></div></div>{/if}
        {#each s.switches as sw (sw.id)}<div class="flat-row"><span>{sw.label}</span><button type="button" role="switch" aria-checked={swOn(s.sec, sw.keys)} class={['btn', swOn(s.sec, sw.keys) && 'active-ctl']} data-design-toggle={sw.id} onclick={() => toggleSw(s.sec, sw.keys)}>{swOn(s.sec, sw.keys) ? 'On' : 'Off'}</button></div>{/each}
      </div>
    </section>
  {/each}
  {#if projectEntries.length > 0}
    <section class="dp-sec" data-design-overrides="1"><h2 class="sec-h">Project Overrides</h2><div class="flat-list">
      {#each projectEntries as [slug, cfg] (slug)}<div class="flat-row" data-design-override={slug}><span class="row-title trunc">{slug}</span><span class="row-end">{#if cfg.primary_font}<span class="pill">{cfg.primary_font}</span>{/if}{#if cfg.primary_accent}<span class="pill tabular">{cfg.primary_accent}</span>{/if}{#if cfg.adaptive_theme && !cfg.dark_mode_only}<span class="pill">Adaptive theme</span>{/if}<button type="button" role="switch" aria-checked={Boolean(cfg.dark_mode_only)} class={['btn', cfg.dark_mode_only && 'active-ctl']} data-design-override-dark={slug} onclick={() => toggleProjDark(slug, cfg)}>{cfg.dark_mode_only ? 'Dark only' : 'Theme flexible'}</button></span></div>{/each}
    </div></section>
  {/if}
  <section class="dp-sec" data-design-rules="1"><h2 class="sec-h">Saved UI Design Rules</h2><div class="flat-list">
    {#each designRules as r (r.id)}
      {#if editRuleId === r.id}
        <div class="flat-row stack" data-design-rule={r.id}>
          <div class="bar-row"><span class="muted">Edit rule</span>{#if devMode}<span class="faint tabular">R{r.id}</span>{/if}</div>
          <div class="field-col"><label class="field-lbl" for={`dr-text-${r.id}`}>Rule</label><textarea id={`dr-text-${r.id}`} rows={3} class="in-field" bind:value={editText} placeholder="Design rule wording"></textarea></div>
          <div class="field-col"><label class="field-lbl" for={`dr-scope-${r.id}`}>Applies to</label><input id={`dr-scope-${r.id}`} type="text" class="in-field" bind:value={editScope} placeholder="Blank for Global" /></div>
          {#if ruleErr}<div class="err-msg">{ruleErr}</div>{/if}
          <div class="seg"><button type="button" class="btn primary" disabled={ruleSaving || !editText.trim()} onclick={() => void saveRule(r.id)}>{ruleSaving ? 'Saving...' : 'Save'}</button><button type="button" class="btn" disabled={ruleSaving} onclick={() => { editRuleId = null; ruleErr = ''; }}>Cancel</button></div>
        </div>
      {:else}<div class="flat-row" data-design-rule={r.id}><span class="trunc">{r.text}</span><span class="row-end">{#if devMode}<span class="faint tabular">R{r.id}</span>{/if}<span class="pill">{formatScopeLabel(r.scope).label}</span><button type="button" class="btn" onclick={() => startEditRule(r)}>Edit</button><button type="button" class="btn ghost" onclick={() => void removeRule(r.id)}>Remove</button></span></div>{/if}
    {:else}<div class="muted pad">No saved UI design rules yet.</div>{/each}
  </div></section>
</div>
<style>
  .dp-wrap{display:flex;flex-direction:column;gap:22px} .dp-sec{display:flex;flex-direction:column;gap:8px} .dp-sec .sec-h{font-size:var(--t-meta);font-weight:600;color:var(--muted)} .bar-row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .stack{flex-direction:column;align-items:stretch;gap:8px} .field-col{display:flex;flex-direction:column;gap:4px}
  .field-lbl{font-size:var(--t-meta);color:var(--muted)} .row-lbl{font-size:var(--t-body);color:var(--text)} .hex-in{width:112px} .font-in{width:180px}
  .swatch{width:22px;height:22px;border-radius:6px;border:1px solid var(--strong);flex:none} .step-btn{width:28px;justify-content:center;padding:4px 0} .step-val{min-width:24px;text-align:center;font-size:var(--t-meta);color:var(--text)}
  .active-ctl{background:var(--accent-bg);border-color:var(--accent);color:var(--link)} .err-msg{font-size:var(--t-meta);color:var(--alert)} .pad{padding:8px 4px}
</style>
