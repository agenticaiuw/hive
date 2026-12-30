import type { HiveNode } from '../types/hive.js';
export type FullSettingsTab = 'general' | 'devices' | 'ai' | 'voice' | 'rules' | 'knowledge' | 'advanced';
export interface CatalogSetting { key: string; title: string; summary?: string; section?: string; kind?: string; current?: unknown; }
export interface ApprovalPolicyItem { tool: string; action: string; label?: string; detail?: string; allow?: boolean; allowed?: boolean; configurable?: boolean; }
export interface AiQuotaBucket { label: string; remaining_pct?: number; used?: number; limit?: number; }
export interface AiAccountItem { id: string; label: string; detail?: string; installed?: boolean; signed_in?: boolean; default?: boolean; buckets?: AiQuotaBucket[]; }
export interface VoiceStatusData { vm_installed?: boolean; settings?: { run_on?: string; auto_paste?: boolean; wake_word?: boolean }; }
export interface TtsStatusData { vm_installed?: boolean; size_mb?: number; }
export interface VoiceTranscriptItem { id?: string | number; text: string; at?: number; engine?: string; }
export interface VaultEntry { id?: string | number; site: string; username?: string; label?: string; last4?: string; }
export interface KnowledgeHit { id?: string | number; kind?: string; tier?: string; key?: string; title?: string; value?: string; }
export interface MdmStatusData { enabled?: boolean; rootd_installed?: boolean; devices?: unknown[]; crx?: { ext_id?: string }; config?: { santa_enabled?: boolean }; }
export interface AddonItem { slug: string; title: string; description?: string; kind?: string; installed?: boolean; }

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

export const fetchSettingsCatalog = async (): Promise<CatalogSetting[]> => listOf(await req('/api/settings/catalog'), 'settings');
export const applyCatalogSetting = (key: string, value: unknown): Promise<{ ok?: boolean; value?: unknown }> => post('/api/settings/apply', { key, value });
export const fetchAutonomySettings = (): Promise<{ autonomy_mode?: string; approval_policies?: ApprovalPolicyItem[] }> => req('/api/autonomy');
export const saveAutonomyMode = (mode: string): Promise<{ autonomy_mode?: string; approval_policies?: ApprovalPolicyItem[] }> => post('/api/autonomy', { mode });
export const saveApprovalPolicy = (tool: string, action: string, allow: boolean): Promise<{ approval_policies?: ApprovalPolicyItem[] }> => post('/api/approvals/policy', { tool, action, allow });
export const fetchDeviceNodes = async (): Promise<HiveNode[]> => listOf(await req('/api/state?view=dashboard'), 'nodes');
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
export const searchKnowledgeItems = async (q = ''): Promise<KnowledgeHit[]> => {
  const qs = q.trim() ? `?q=${encodeURIComponent(q.trim())}` : '';
  const [m, o] = await Promise.all([reqFb(`/api/memory${qs}`, `/api/knowledge${qs}`).catch(() => []), req(`/api/objects${qs}`).catch(() => ({}))]);
  return [...listOf<KnowledgeHit>(m, 'items', 'memory', 'results'), ...listOf<KnowledgeHit>(o, 'objects')];
};
export const fetchMdmStatus = (): Promise<MdmStatusData> => reqFb('/api/mdm/status', '/api/autopilot/status', undefined, (d) => Boolean(d && ('config' in d || 'devices' in d || 'enabled' in d || 'rootd_installed' in d)));
export const fetchInstalledAddons = async (): Promise<AddonItem[]> => listOf(await req('/api/apps'), 'apps');
export const fetchMarketplaceAddons = async (q = ''): Promise<AddonItem[]> => { const qs = q.trim() ? `?q=${encodeURIComponent(q.trim())}` : ''; return listOf(await reqFb(`/api/apps/market${qs}`, `/api/addons/marketplace${qs}`, undefined, (d) => Array.isArray(d) || Array.isArray((d as Record<string, unknown>)?.addons) || Array.isArray((d as Record<string, unknown>)?.apps)), 'addons', 'apps'); };
export const installMarketplaceAddon = (slug: string): Promise<unknown> => reqFb('/api/apps/install', '/api/addons/install', { method: 'POST', body: JSON.stringify({ slug }) });
export const removeInstalledAddon = (slug: string): Promise<unknown> => req(`/api/apps/${encodeURIComponent(slug)}`, { method: 'DELETE' });
