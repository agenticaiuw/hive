import type { ActiveRuleItem, HiveNode } from '../types/hive.js';
export type FullSettingsTab = 'general' | 'devices' | 'ai' | 'voice' | 'design' | 'rules' | 'knowledge' | 'advanced';
export interface CatalogSetting { key: string; title: string; summary?: string; section?: string; kind?: string; current?: unknown; }
export interface ApprovalPolicyItem { tool: string; action: string; label?: string; detail?: string; allow?: boolean; allowed?: boolean; configurable?: boolean; }
export interface AiQuotaBucket { label: string; remaining_pct?: number; used?: number; limit?: number; }
export interface AiAccountItem { id: string; label: string; detail?: string; installed?: boolean; signed_in?: boolean; default?: boolean; buckets?: AiQuotaBucket[]; }
export interface VoiceStatusData { vm_installed?: boolean; settings?: { run_on?: string; auto_paste?: boolean; wake_word?: boolean }; }
export interface TtsStatusData { vm_installed?: boolean; size_mb?: number; }
export interface VoiceTranscriptItem { id?: string | number; text: string; at?: number; engine?: string; }
export interface VaultEntry { id?: string | number; site: string; url?: string; username?: string; label?: string; last4?: string; kind?: string; brand?: string; }
export interface MemoryItem { id: string | number; tier: string; key?: string; title?: string; value?: string; category?: string; name?: string; relation?: string; email?: string; phone?: string; org?: string; notes?: string; host?: string; steps?: string; selectors?: string; updated?: number; }
export interface DataObjectItem { id: string | number; kind: string; scope?: string; status?: string; title?: string; summary?: string; data?: Record<string, unknown>; data_json?: string; updated?: number; has_view?: boolean; }
export interface KnowledgeHit { id?: string | number; kind?: string; tier?: string; key?: string; title?: string; value?: string; category?: string; scope?: string; status?: string; data?: Record<string, unknown>; }
export interface VitalsAlert { severity?: string; kind?: string; summary?: string; action?: string; node?: string; target?: string; }
export interface VitalsNodeEntry { id: string; kind?: string; name?: string; seen?: number; seen_age_s?: number; online?: boolean; power?: string | null; battery_pct?: number | null; power_source?: string | null; clamshell_closed?: boolean | null; disk?: { free_gb?: number | null; total_gb?: number | null; used_pct?: number | null }; ram?: { avail_gb?: number | null; total_gb?: number | null; avail_mb?: number | null; total_mb?: number | null; used_pct?: number | null }; cpu?: { cores?: number | null; load1?: number | null; load_per_cpu?: number | null }; heavy_jobs?: Array<{ pid?: number; cpu_pct?: number; mem_pct?: number; cmd?: string; name?: string }>; }
export interface VitalsSnapshot { collected_at?: number; pressure?: string; brief?: string; alerts?: VitalsAlert[]; vm?: Pick<VitalsNodeEntry, 'disk' | 'ram' | 'cpu' | 'heavy_jobs'> & { active_workers?: number; agy_home_count?: number }; nodes?: VitalsNodeEntry[]; }
export interface MdmStatusData { enabled?: boolean; rootd_installed?: boolean; devices?: unknown[]; crx?: { ext_id?: string }; config?: { santa_enabled?: boolean }; }
export interface AddonItem { slug: string; title: string; description?: string; kind?: string; installed?: boolean; }
export interface DesignProjectOverride { dark_mode_only?: boolean; adaptive_theme?: boolean; primary_font?: string; primary_accent?: string; preserve_original_logo?: boolean; [k: string]: unknown; }
export interface DesignPackData { schema_version?: string; name?: string; description?: string; palette?: Record<string, unknown> & { dark_mode_default?: boolean; enforce_dark_canvas?: boolean; primary_accent?: string | null; ban_yellow_accents?: boolean | { enabled?: boolean; [k: string]: unknown } }; typography?: Record<string, unknown> & { primary_font?: string; max_font_sizes?: number | null }; borders_and_layout?: Record<string, unknown> & { max_nested_border_depth?: number | null }; controls_and_interaction?: Record<string, unknown> & { max_primary_buttons_per_view?: number | null }; ornamentation_and_copy?: Record<string, unknown>; density?: Record<string, unknown>; project_overrides?: Record<string, DesignProjectOverride>; [k: string]: unknown; }
export interface DesignPackResponse { ok?: boolean; found?: boolean; path?: string; name?: string; description?: string; anti_slop_enabled?: boolean; pack?: DesignPackData; design_rules?: ActiveRuleItem[]; }
export const DEFAULT_DESIGN_PACK: DesignPackData = {
  schema_version: '1.0.0', name: 'default-design-style-pack', description: 'Neutral default style pack profile. Enable optional rules or load a custom style pack JSON.',
  palette: { dark_mode_default: false, enforce_dark_canvas: false, primary_accent: null, ban_yellow_accents: { enabled: false } },
  typography: { primary_font: 'system-ui', max_font_sizes: null, target_font_sizes: null, ban_uppercase_eyebrows: false, ban_mono_nav_controls: false, require_tabular_nums_on_numeric: false, text_wrap_balance_on_subtitles: false },
  borders_and_layout: { max_nested_border_depth: null, max_card_bordered_boxes: null, ban_left_accent_bars: false, concentric_corner_radii: false, ban_nested_modals: true },
  controls_and_interaction: { max_primary_buttons_per_view: null, ban_native_select: false, pointing_hand_cursor: false, ban_lightbox_chrome: false, ban_row_inline_delete_x: false },
  ornamentation_and_copy: { ban_middle_dot_separators: false, ban_pipe_separators: false, ban_sparkle_and_wand_icons: false, ban_emoji_ui_icons: false, ban_decorative_gradients: false, ban_grid_backgrounds: false, ban_pulsing_dots: false, ban_raw_json_or_epoch_dumps: false, ban_ai_buzzwords: false },
  density: {},
  project_overrides: {},
};
export function formatScopeLabel(scope?: string): { key: string; label: string } {
  const raw = String(scope || '').trim(), low = raw.toLowerCase();
  if (!raw || low === 'global') return { key: 'global', label: 'Global' };
  if (low.startsWith('project:')) { const n = raw.slice(8).trim(); return n ? { key: n.toLowerCase(), label: n } : { key: 'global', label: 'Global' }; }
  if (low.startsWith('folder:') || raw.startsWith('/') || /^[a-z]:[\\/]/i.test(raw)) { const seg = (low.startsWith('folder:') ? raw.slice(7) : raw).replace(/[\\/]+$/, '').split(/[\\/]/).filter(Boolean).pop() || raw; return { key: seg.toLowerCase(), label: seg }; }
  const m = raw.match(/^(?:site|app|node):(.+)$/i);
  return m?.[1]?.trim() ? { key: low, label: m[1].trim() } : { key: low, label: raw };
}
export const scrollSettingsFocus = (attr: string, val: string): void => { queueMicrotask(() => { const el = document.querySelector<HTMLElement>(`[${attr}="${val.replace(/["\\]/g, '\\$&')}"]`); if (el && typeof el.scrollIntoView === 'function') el.scrollIntoView({ block: 'center', behavior: 'smooth' }); }); };

async function req<T>(url: string, init?: RequestInit): Promise<T> {
  const headers = new Headers(init?.headers);
  if (init?.body && !headers.has('Content-Type')) headers.set('Content-Type', 'application/json');
  const res = await fetch(url, { credentials: 'same-origin', ...init, headers });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.status === 204 ? (undefined as T) : ((await res.json()) as T);
}
async function reqFb<T>(a: string, b: string, init?: RequestInit, ok?: (d: T) => boolean): Promise<T> {
  try { const d = await req<T>(a, init); if (!ok || ok(d)) return d; } catch {}
  return req<T>(b, init);
}
const post = <T>(u: string, b: unknown = {}): Promise<T> => req<T>(u, { method: 'POST', body: JSON.stringify(b) });
const listOf = <T>(r: unknown, ...keys: string[]): T[] => { if (Array.isArray(r)) return r as T[]; const o = r as Record<string, unknown> | null; for (const k of keys) if (Array.isArray(o?.[k])) return o[k] as T[]; return []; };
const normMem = (raw: unknown, fb = ''): MemoryItem | null => {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>, tier = String(r.tier || fb || 'profile');
  const key = String(r.key || r.name || r.host || ''), title = String(r.title || r.relation || ''), value = String(r.value ?? r.notes ?? r.steps ?? '');
  return { ...(r as unknown as MemoryItem), id: (r.id as string | number) ?? `${tier}:${key || title}`, tier, key, title, value, category: typeof r.category === 'string' ? r.category : '' };
};
const flattenMem = (raw: unknown): MemoryItem[] => {
  if (!raw) return [];
  if (Array.isArray(raw)) return raw.map((x) => normMem(x)).filter((x): x is MemoryItem => x !== null);
  const o = raw as Record<string, unknown>, out: MemoryItem[] = [];
  let tiered = false;
  for (const [k, t] of [['profile', 'profile'], ['contacts', 'contact'], ['playbooks', 'playbook']] as const) {
    if (Array.isArray(o[k])) { tiered = true; for (const it of o[k] as unknown[]) { const n = normMem(it, t); if (n) out.push(n); } }
  }
  return tiered ? out : listOf<unknown>(o, 'items', 'memory', 'results').map((x) => normMem(x)).filter((x): x is MemoryItem => x !== null);
};
const normObj = (raw: unknown): DataObjectItem | null => {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>;
  let data: Record<string, unknown> = r.data && typeof r.data === 'object' && !Array.isArray(r.data) ? (r.data as Record<string, unknown>) : {};
  if (!Object.keys(data).length && typeof r.data_json === 'string' && r.data_json.trim()) { try { const p = JSON.parse(r.data_json); if (p && typeof p === 'object' && !Array.isArray(p)) data = p as Record<string, unknown>; } catch {} }
  return { ...(r as unknown as DataObjectItem), id: (r.id as string | number) ?? '', kind: String(r.kind || 'object'), scope: String(r.scope || ''), status: String(r.status || 'open'), title: String(r.title || ''), data };
};

export const fetchSettingsCatalog = async (): Promise<CatalogSetting[]> => listOf(await req('/api/settings/catalog'), 'settings');
export const applyCatalogSetting = (key: string, value: unknown): Promise<{ ok?: boolean; value?: unknown }> => post('/api/settings/apply', { key, value });
export const fetchDesignPack = (): Promise<DesignPackResponse> => req('/api/settings/design-pack');
export const saveDesignPack = (patch: { anti_slop_enabled?: boolean; pack?: DesignPackData }): Promise<DesignPackResponse> => req('/api/settings/design-pack', { method: 'PUT', body: JSON.stringify(patch) });
export const fetchAutonomySettings = (): Promise<{ autonomy_mode?: string; approval_policies?: ApprovalPolicyItem[] }> => req('/api/autonomy');
export const saveAutonomyMode = (mode: string): Promise<{ autonomy_mode?: string; approval_policies?: ApprovalPolicyItem[] }> => post('/api/autonomy', { mode });
export const saveApprovalPolicy = (tool: string, action: string, allow: boolean): Promise<{ approval_policies?: ApprovalPolicyItem[] }> => post('/api/approvals/policy', { tool, action, allow });
export const fetchDeviceNodes = async (): Promise<HiveNode[]> => listOf(await req('/api/state?view=dashboard'), 'nodes');
export const fetchVitals = (refresh = false): Promise<VitalsSnapshot> => req(`/api/vitals${refresh ? '?refresh=1' : ''}`);
export const fetchPairingLink = async (rotate = false): Promise<string> => { const r = await reqFb<{ ticket?: string; url?: string; link?: string }>('/api/pairing', '/api/pair/ticket', rotate ? { method: 'POST', body: '{}' } : undefined, (d) => Boolean(d?.ticket || d?.url || d?.link)); return String(r?.ticket || r?.url || r?.link || ''); };
export const fetchAiAccounts = async (): Promise<AiAccountItem[]> => listOf(await req('/api/accounts'), 'accounts');
export const runAccountAction = (action: 'login' | 'default' | 'code', provider: string, code?: string): Promise<{ accounts?: AiAccountItem[] }> => post(`/api/accounts/${action}`, code ? { provider, code } : { provider });
export const fetchAiQuotas = async (refresh = false): Promise<Record<string, { buckets?: AiQuotaBucket[] }>> => (await req<{ providers?: Record<string, { buckets?: AiQuotaBucket[] }> }>(`/api/quota${refresh ? '?refresh=1' : ''}`))?.providers ?? {};
export const fetchVoiceStatus = (): Promise<VoiceStatusData> => req('/api/voice/status');
export const saveVoiceSettings = (patch: Record<string, unknown>): Promise<VoiceStatusData> => post('/api/voice/settings', patch);
export const fetchTtsStatus = (): Promise<TtsStatusData> => req('/api/tts/status');
export const installServerTts = (): Promise<unknown> => post('/api/tts/install', {});
export const fetchVoiceTranscripts = async (): Promise<VoiceTranscriptItem[]> => listOf(await reqFb('/api/voice/transcripts', '/api/knowledge/slice?tab=transcripts', undefined, (d) => listOf(d, 'transcripts', 'items').length > 0), 'transcripts', 'items');
export const fetchVaultEntries = async (): Promise<VaultEntry[]> => listOf(await reqFb('/api/vault', '/api/credentials', undefined, (d) => Array.isArray(d) || Array.isArray((d as Record<string, unknown>)?.credentials) || Array.isArray((d as Record<string, unknown>)?.items)), 'credentials', 'items');
export const addVaultEntry = (entry: { site: string; username: string; password: string }): Promise<unknown> => reqFb('/api/vault', '/api/credentials', { method: 'POST', body: JSON.stringify(entry) });
export const deleteVaultEntry = (entry: Pick<VaultEntry, 'id' | 'site' | 'username'>): Promise<unknown> => reqFb(entry.id ? `/api/vault/${encodeURIComponent(String(entry.id))}` : '/api/vault', '/api/credentials', { method: 'DELETE', body: JSON.stringify({ site: entry.site, username: entry.username || '' }) });
export const loadAllMemories = async (q = ''): Promise<MemoryItem[]> => { const qs = q.trim() ? `?q=${encodeURIComponent(q.trim())}` : ''; return flattenMem(await reqFb(`/api/memory${qs}`, `/api/knowledge${qs}`).catch(() => [])); };
export const loadAllObjects = async (q = ''): Promise<DataObjectItem[]> => { const qs = q.trim() ? `?q=${encodeURIComponent(q.trim())}` : ''; return listOf<unknown>(await req(`/api/objects${qs}`).catch(() => ({})), 'objects', 'items').map(normObj).filter((x): x is DataObjectItem => x !== null); };
export const searchKnowledgeItems = async (q = ''): Promise<KnowledgeHit[]> => { const [m, o] = await Promise.all([loadAllMemories(q), loadAllObjects(q)]); return [...m, ...o]; };
export const fetchMemoryById = async (id: number): Promise<MemoryItem | null> => { try { const r = await req<Record<string, unknown>>(`/api/memory/${encodeURIComponent(String(id))}`); const n = normMem(r?.item ?? r?.memory ?? r); return n && String(n.id) !== '' ? n : null; } catch { return null; } };
export const updateMemory = (id: number, patch: Record<string, unknown>): Promise<unknown> => req(`/api/memory/${encodeURIComponent(String(id))}`, { method: 'PUT', body: JSON.stringify(patch) }).catch(() => post('/api/knowledge/action', { kind: 'edit_memory', id, ...patch }));
export const deleteMemory = (id: number): Promise<unknown> => req(`/api/memory/${encodeURIComponent(String(id))}`, { method: 'DELETE' }).catch(() => post('/api/memory', { action: 'archive', id }));
export const fetchObjectById = async (id: number): Promise<DataObjectItem | null> => { try { const r = await req<Record<string, unknown>>(`/api/objects/${encodeURIComponent(String(id))}`); return normObj(r?.object ?? r?.item ?? r); } catch { return null; } };
export const updateObject = async (id: number, patch: Record<string, unknown>): Promise<DataObjectItem | null> => normObj(await req(`/api/objects/${encodeURIComponent(String(id))}`, { method: 'PUT', body: JSON.stringify(patch) }));
export const deleteObject = (id: number): Promise<unknown> => req(`/api/objects/${encodeURIComponent(String(id))}`, { method: 'DELETE' });
export const fetchMdmStatus = (): Promise<MdmStatusData> => reqFb('/api/mdm/status', '/api/autopilot/status', undefined, (d) => Boolean(d && ('config' in d || 'devices' in d || 'enabled' in d || 'rootd_installed' in d)));
export const fetchInstalledAddons = async (): Promise<AddonItem[]> => listOf(await req('/api/apps'), 'apps');
export const fetchMarketplaceAddons = async (q = ''): Promise<AddonItem[]> => { const qs = q.trim() ? `?q=${encodeURIComponent(q.trim())}` : ''; return listOf(await reqFb(`/api/apps/market${qs}`, `/api/addons/marketplace${qs}`, undefined, (d) => Array.isArray(d) || Array.isArray((d as Record<string, unknown>)?.addons) || Array.isArray((d as Record<string, unknown>)?.apps)), 'addons', 'apps'); };
export const installMarketplaceAddon = (slug: string): Promise<unknown> => reqFb('/api/apps/install', '/api/addons/install', { method: 'POST', body: JSON.stringify({ slug }) });
export const removeInstalledAddon = (slug: string): Promise<unknown> => req(`/api/apps/${encodeURIComponent(slug)}`, { method: 'DELETE' });
