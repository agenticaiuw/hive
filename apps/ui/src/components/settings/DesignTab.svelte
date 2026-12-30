<script lang="ts">
  import { deleteRule, updateRule } from '../../lib/api/client.js';
  import { DEFAULT_DESIGN_PACK, fetchDesignPack, formatScopeLabel, saveDesignPack, type DesignPackData, type DesignProjectOverride } from '../../lib/api/settings-api.js';
  import type { ActiveRuleItem } from '../../lib/types/hive.js';
  type SecKey = 'palette' | 'typography' | 'borders_and_layout' | 'controls_and_interaction' | 'ornamentation_and_copy' | 'density';
  const DENSITY_STEPS: readonly StepperDef[] = [
    { key: 'max_card_words', label: 'Max card words', min: 30, max: 200 },
    { key: 'max_section_words', label: 'Max section words', min: 50, max: 300 },
    { key: 'max_card_elements', label: 'Max elements per card', min: 6, max: 40 },
    { key: 'max_viewport_controls', label: 'Max viewport controls', min: 15, max: 80 },
    { key: 'max_row_lines', label: 'Max lines per row', min: 1, max: 6 },
  ];
  type SwitchDef = { id: string; label: string; keys: readonly string[] };
  type StepperDef = { key: string; label: string; min: number; max: number };
  type SecSpec = { sec: SecKey; title: string; fontInput?: boolean; stepper?: StepperDef; switches: readonly SwitchDef[] };
  const SECTIONS: readonly SecSpec[] = [
    { sec: 'typography', title: 'Optional Typography Rules', fontInput: true, stepper: { key: 'max_font_sizes', label: 'Max font sizes', min: 2, max: 10 }, switches: [
      { id: 'ban_uppercase_eyebrows', label: 'Avoid uppercase eyebrows', keys: ['ban_uppercase_eyebrows'] },
      { id: 'ban_mono_nav_controls', label: 'Avoid monospace nav controls', keys: ['ban_mono_nav_controls'] },
      { id: 'require_tabular_nums_on_numeric', label: 'Tabular numerals on numbers', keys: ['require_tabular_nums_on_numeric'] },
      { id: 'text_wrap_balance_on_subtitles', label: 'Balanced subtitle wrapping', keys: ['text_wrap_balance_on_subtitles'] },
    ] },
    { sec: 'borders_and_layout', title: 'Optional Border & Layout Rules', stepper: { key: 'max_nested_border_depth', label: 'Max nested border depth', min: 0, max: 3 }, switches: [
      { id: 'ban_left_accent_bars', label: 'No left accent bars', keys: ['ban_left_accent_bars'] },
      { id: 'concentric_corner_radii', label: 'Concentric corner radii', keys: ['concentric_corner_radii'] },
      { id: 'ban_nested_modals', label: 'No nested modals', keys: ['ban_nested_modals'] },
    ] },
    { sec: 'controls_and_interaction', title: 'Optional Interaction Rules', stepper: { key: 'max_primary_buttons_per_view', label: 'Max primary buttons per view', min: 1, max: 4 }, switches: [
      { id: 'ban_native_select', label: 'Avoid native dropdowns', keys: ['ban_native_select'] },
      { id: 'pointing_hand_cursor', label: 'Pointer cursor on interactive controls', keys: ['pointing_hand_cursor'] },
      { id: 'ban_lightbox_chrome', label: 'Minimal lightbox chrome', keys: ['ban_lightbox_chrome'] },
      { id: 'ban_row_inline_delete_x', label: 'Avoid inline delete buttons', keys: ['ban_row_inline_delete_x'] },
    ] },
    { sec: 'ornamentation_and_copy', title: 'Optional Copy & Ornamentation Rules', switches: [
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
    density: { ...(raw?.density ?? {}) },
    project_overrides: raw?.project_overrides && typeof raw.project_overrides === 'object' ? { ...raw.project_overrides } : {},
  });
  let { devMode = false }: { devMode?: boolean } = $props();
  let pack = $state<DesignPackData>(mergePack()), packFound = $state(false), packName = $state(''), antiSlop = $state(true), designRules = $state<ActiveRuleItem[]>([]), statusMsg = $state(''), statusErr = $state(false);
  let accentDraft = $state(''), fontDraft = $state(String(DEFAULT_DESIGN_PACK.typography?.primary_font || 'system-ui')), clearTimer = 0;
  let editRuleId = $state<number | null>(null), editText = $state(''), editScope = $state(''), ruleSaving = $state(false), ruleErr = $state('');
  const syncDrafts = (p: DesignPackData): void => { accentDraft = typeof p.palette?.primary_accent === 'string' ? p.palette.primary_accent : ''; fontDraft = String(p.typography?.primary_font || DEFAULT_DESIGN_PACK.typography?.primary_font || 'system-ui'); };
  $effect(() => { void fetchDesignPack().then((r) => { if (r?.pack) pack = mergePack(r.pack); packFound = Boolean(r?.found); packName = String(r?.name || r?.pack?.name || ''); if (typeof r?.anti_slop_enabled === 'boolean') antiSlop = r.anti_slop_enabled; if (Array.isArray(r?.design_rules)) designRules = r.design_rules; syncDrafts(pack); }).catch(() => {}); });
  const flash = (msg: string, isErr = false): void => { if (clearTimer) clearTimeout(clearTimer); statusMsg = msg; statusErr = isErr; if (!isErr && msg) clearTimer = window.setTimeout(() => { if (statusMsg === msg) statusMsg = ''; }, 1800); };
  const persist = async (patch: { anti_slop_enabled?: boolean; pack?: DesignPackData }): Promise<void> => {
    flash('Saving...');
    try { const res = await saveDesignPack(patch); if (res?.pack) { pack = mergePack(res.pack); syncDrafts(pack); } if (typeof res?.found === 'boolean') packFound = res.found; if (res?.name || res?.pack?.name) packName = String(res?.name || res?.pack?.name || ''); if (typeof res?.anti_slop_enabled === 'boolean') antiSlop = res.anti_slop_enabled; if (Array.isArray(res?.design_rules)) designRules = res.design_rules; flash('Saved'); }
    catch (e) { flash(e instanceof Error ? e.message : 'Could not save design preferences.', true); }
  };
  const secObj = (sec: SecKey): Record<string, unknown> => (pack[sec] as Record<string, unknown>) ?? {};
  const updateSec = (sec: SecKey, ch: Record<string, unknown>): void => { const next: DesignPackData = { ...pack, [sec]: { ...secObj(sec), ...ch } }; pack = next; void persist({ pack: next }); };
  const swOn = (sec: SecKey, keys: readonly string[]): boolean => keys.some((k) => Boolean(secObj(sec)[k]));
  const toggleSw = (sec: SecKey, keys: readonly string[]): void => { const n = !swOn(sec, keys), ch: Record<string, boolean> = {}; for (const k of keys) ch[k] = n; updateSec(sec, ch); };
  const numVal = (sec: SecKey, st: StepperDef): number | null => { const v = secObj(sec)[st.key]; return typeof v === 'number' && Number.isFinite(v) ? v : null; };
  const stepNum = (sec: SecKey, st: StepperDef, d: number): void => {
    const cur = numVal(sec, st);
    if (cur === null) { if (d > 0) updateSec(sec, { [st.key]: st.min }); return; }
    if (d < 0 && cur <= st.min) { updateSec(sec, { [st.key]: null }); return; }
    const n = Math.max(st.min, Math.min(st.max, cur + d));
    if (n !== cur) updateSec(sec, { [st.key]: n });
  };
  const validHex = (s: string): boolean => /^#(?:[0-9a-f]{3}|[0-9a-f]{6})$/i.test(s.trim());
  const swatchHex = $derived(validHex(accentDraft) ? accentDraft.trim() : (typeof pack.palette?.primary_accent === 'string' && validHex(pack.palette.primary_accent) ? pack.palette.primary_accent : 'transparent'));
  const saveAccent = (): void => {
    const v = accentDraft.trim(), cur = typeof pack.palette?.primary_accent === 'string' ? pack.palette.primary_accent : '';
    if (!v) { if (cur) updateSec('palette', { primary_accent: null }); return; }
    if (!validHex(v) || v === cur) { accentDraft = cur; return; }
    updateSec('palette', { primary_accent: v });
  };
  const saveFont = (): void => { const fb = String(DEFAULT_DESIGN_PACK.typography?.primary_font || 'system-ui'), v = fontDraft.trim(); if (!v || v === pack.typography?.primary_font) { fontDraft = String(pack.typography?.primary_font || fb); return; } updateSec('typography', { primary_font: v }); };
  const projectEntries = $derived(Object.entries(pack.project_overrides ?? {}).sort(([a], [b]) => a.localeCompare(b)));
  const toggleProjDark = (slug: string, cfg: DesignProjectOverride): void => { const d = !cfg.dark_mode_only, next: DesignPackData = { ...pack, project_overrides: { ...(pack.project_overrides ?? {}), [slug]: { ...cfg, dark_mode_only: d, ...(typeof cfg.adaptive_theme === 'boolean' ? { adaptive_theme: !d } : {}) } } }; pack = next; void persist({ pack: next }); };
  const startEditRule = (r: ActiveRuleItem): void => { editRuleId = r.id; editText = r.text; editScope = r.scope || ''; ruleErr = ''; };
  const saveRule = async (id: number): Promise<void> => { const text = editText.trim(), scope = editScope.trim(); if (!text || ruleSaving) return; ruleSaving = true; ruleErr = ''; try { await updateRule(id, { text, scope }); designRules = designRules.map((r) => (r.id === id ? { ...r, text, scope } : r)); editRuleId = null; } catch (e) { ruleErr = e instanceof Error ? e.message : 'Could not save rule.'; } finally { ruleSaving = false; } };
  const removeRule = async (id: number): Promise<void> => { await deleteRule(id); if (editRuleId === id) editRuleId = null; designRules = designRules.filter((r) => r.id !== id); };
</script>
<div class="dp-wrap" data-settings-section="design">
  <section class="dp-sec">
    <div class="bar-row"><h2 class="sec-h">Design Verification</h2>{#if statusMsg}<span class={statusErr ? 'err-msg' : 'muted'} data-design-status="1">{statusMsg}</span>{/if}</div>
    <div class="flat-list">
      <div class="flat-row"><span>Universal UI verification</span><button type="button" role="switch" aria-checked={antiSlop} aria-label="Anti-slop UI verification" class={['dp-sw', antiSlop && 'on']} data-design-toggle="anti_slop_enabled" onclick={() => { antiSlop = !antiSlop; void persist({ anti_slop_enabled: antiSlop }); }}><span class="dp-knob"></span></button></div>
      <div class="flat-row"><span>Optional style pack</span><span class="muted" data-design-pack-name="1">{packFound && packName ? packName : 'None'}</span></div>
    </div>
  </section>
  <section class="dp-sec">
    <h2 class="sec-h">Optional Theme Preferences</h2>
    <div class="flat-list">
      <div class="flat-row"><span>Dark mode default</span><button type="button" role="switch" aria-checked={Boolean(pack.palette?.dark_mode_default)} aria-label="Dark mode default" class={['dp-sw', pack.palette?.dark_mode_default && 'on']} data-design-toggle="dark_mode_default" onclick={() => updateSec('palette', { dark_mode_default: !pack.palette?.dark_mode_default })}><span class="dp-knob"></span></button></div>
      <div class="flat-row"><span>Enforce dark canvas</span><button type="button" role="switch" aria-checked={Boolean(pack.palette?.enforce_dark_canvas)} aria-label="Enforce dark canvas" class={['dp-sw', pack.palette?.enforce_dark_canvas && 'on']} data-design-toggle="enforce_dark_canvas" onclick={() => updateSec('palette', { enforce_dark_canvas: !pack.palette?.enforce_dark_canvas })}><span class="dp-knob"></span></button></div>
      <div class="flat-row"><label class="row-lbl" for="design-primary-accent">Primary accent color</label><div class="seg"><span class={['swatch', swatchHex === 'transparent' && 'empty']} style={swatchHex === 'transparent' ? '' : `background:${swatchHex}`} aria-hidden="true"></span><input id="design-primary-accent" type="text" class="in-field hex-in tabular" data-design-accent="1" bind:value={accentDraft} onchange={saveAccent} onblur={saveAccent} placeholder="Theme default" /></div></div>
    </div>
  </section>
  {#each SECTIONS as s (s.sec)}
    <section class="dp-sec">
      <h2 class="sec-h">{s.title}</h2>
      <div class="flat-list">
        {#if s.fontInput}<div class="flat-row"><label class="row-lbl" for="design-primary-font">Primary font</label><input id="design-primary-font" type="text" class="in-field font-in" data-design-font="1" bind:value={fontDraft} onchange={saveFont} onblur={saveFont} placeholder="system-ui" /></div>{/if}
        {#if s.stepper}<div class="flat-row"><span>{s.stepper.label}</span><div class="seg" data-design-stepper={s.stepper.key}><button type="button" class="btn ghost step-btn" aria-label={`Decrease ${s.stepper.label.toLowerCase()}`} disabled={numVal(s.sec, s.stepper) === null} onclick={() => stepNum(s.sec, s.stepper!, -1)}>-</button><span class="step-val tabular">{numVal(s.sec, s.stepper) ?? 'Off'}</span><button type="button" class="btn ghost step-btn" aria-label={`Increase ${s.stepper.label.toLowerCase()}`} disabled={numVal(s.sec, s.stepper) !== null && numVal(s.sec, s.stepper)! >= s.stepper.max} onclick={() => stepNum(s.sec, s.stepper!, 1)}>+</button></div></div>{/if}
        {#each s.switches as sw (sw.id)}<div class="flat-row"><span>{sw.label}</span><button type="button" role="switch" aria-checked={swOn(s.sec, sw.keys)} aria-label={sw.label} class={['dp-sw', swOn(s.sec, sw.keys) && 'on']} data-design-toggle={sw.id} onclick={() => toggleSw(s.sec, sw.keys)}><span class="dp-knob"></span></button></div>{/each}
      </div>
    </section>
  {/each}
  <section class="dp-sec" data-design-density="1"><h2 class="sec-h">Optional Density Budgets</h2><div class="flat-list">
    {#each DENSITY_STEPS as st (st.key)}<div class="flat-row"><span>{st.label}</span><div class="seg" data-design-stepper={st.key}><button type="button" class="btn ghost step-btn" aria-label={`Decrease ${st.label.toLowerCase()}`} disabled={numVal('density', st) === null} onclick={() => stepNum('density', st, -1)}>-</button><span class="step-val tabular">{numVal('density', st) ?? 'Off'}</span><button type="button" class="btn ghost step-btn" aria-label={`Increase ${st.label.toLowerCase()}`} disabled={numVal('density', st) !== null && numVal('density', st)! >= st.max} onclick={() => stepNum('density', st, 1)}>+</button></div></div>{/each}
  </div></section>
  {#if projectEntries.length > 0}
    <section class="dp-sec" data-design-overrides="1"><h2 class="sec-h">Project Overrides</h2><div class="flat-list">
      {#each projectEntries as [slug, cfg] (slug)}<div class="flat-row" data-design-override={slug}><span class="row-title trunc">{slug}</span><span class="row-end">{#if cfg.primary_font}<span class="muted">{cfg.primary_font}</span>{/if}{#if cfg.primary_accent}<span class="muted tabular">{cfg.primary_accent}</span>{/if}{#if cfg.adaptive_theme && !cfg.dark_mode_only}<span class="muted">Adaptive</span>{/if}<button type="button" role="switch" aria-checked={Boolean(cfg.dark_mode_only)} aria-label={`${slug} dark mode only`} class={['dp-sw', cfg.dark_mode_only && 'on']} data-design-override-dark={slug} onclick={() => toggleProjDark(slug, cfg)}><span class="dp-knob"></span></button></span></div>{/each}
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
          <div class="bar-row"><div class="seg"><button type="button" class="btn primary" disabled={ruleSaving || !editText.trim()} onclick={() => void saveRule(r.id)}>{ruleSaving ? 'Saving...' : 'Save'}</button><button type="button" class="btn ghost" disabled={ruleSaving} onclick={() => { editRuleId = null; ruleErr = ''; }}>Cancel</button></div><button type="button" class="btn ghost del-btn" data-design-rule-remove={r.id} disabled={ruleSaving} onclick={() => void removeRule(r.id)}>Remove rule</button></div>
        </div>
      {:else}<div class="flat-row rv-click" data-design-rule={r.id}><button type="button" class="rv-hit" data-design-rule-edit={r.id} onclick={() => startEditRule(r)}><span class="dp-txt">{r.text}</span>{#if devMode || formatScopeLabel(r.scope).key !== 'global'}<span class="row-end">{#if devMode}<span class="faint tabular">R{r.id}</span>{/if}{#if formatScopeLabel(r.scope).key !== 'global'}<span class="muted">{formatScopeLabel(r.scope).label}</span>{/if}</span>{/if}</button></div>{/if}
    {:else}<div class="muted pad">No saved UI design rules yet.</div>{/each}
  </div></section>
</div>
<style>
  .dp-wrap{display:flex;flex-direction:column;gap:22px} .dp-sec{display:flex;flex-direction:column;gap:8px} .dp-sec .sec-h{font-size:var(--t-meta);font-weight:600;color:var(--muted)} .bar-row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .stack{flex-direction:column;align-items:stretch;gap:8px} .field-col{display:flex;flex-direction:column;gap:4px} .rv-click{padding:0} .rv-hit{width:100%;display:flex;align-items:flex-start;justify-content:space-between;gap:12px;padding:10px 4px;text-align:left} .dp-txt{flex:1;min-width:0;line-height:1.45;overflow-wrap:break-word}
  .field-lbl{font-size:var(--t-meta);color:var(--muted)} .row-lbl{font-size:var(--t-body);color:var(--text)} .hex-in{width:112px} .font-in{width:180px}
  .swatch{width:20px;height:20px;border-radius:6px;flex:none} .swatch.empty{background:var(--surface-2)} .step-btn{width:26px;justify-content:center;padding:2px 0} .step-val{min-width:26px;text-align:center;font-size:var(--t-meta);color:var(--text)}
  .dp-sw{position:relative;width:32px;height:18px;border-radius:999px;background:var(--surface-2);padding:2px;flex:none;cursor:pointer;transition:background .12s ease} .dp-sw.on{background:var(--accent)} .dp-knob{display:block;width:14px;height:14px;border-radius:50%;background:var(--text);transition:transform .12s ease} .dp-sw.on .dp-knob{transform:translateX(14px)}
  .err-msg,.del-btn:hover{color:var(--alert)} .err-msg{font-size:var(--t-meta)} .pad{padding:8px 4px}
</style>
