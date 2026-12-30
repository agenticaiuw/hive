import type { ComposerRuntimeAccount, ComposerRuntimeCatalog, ComposerRuntimeSelection } from '../types/composer.js';
import type { HiveTask } from '../types/hive.js';

const STORAGE_KEY = 'hive.composer.runtime.v1', EFFORT_SUF_RE = /-(?:minimal|low|medium|high|xhigh|max|ultra)$/i;
export const EMPTY_RUNTIME_CATALOG: ComposerRuntimeCatalog = { accounts: [], models: {}, efforts: {} };
export const EMPTY_RUNTIME_SELECTION: ComposerRuntimeSelection = { provider: '', model: '', effort: 'default' };
export const normalizeProviderId = (raw?: string): string => { const p = String(raw ?? '').trim().toLowerCase(); return p === 'agy' ? 'antigravity' : p === 'claude-agent' ? 'claude' : p; };
export function inferredTaskProvider(t?: Pick<HiveTask, 'provider' | 'agent_name' | 'agent_kind'> | null): string {
  if (!t) return '';
  const exp = normalizeProviderId(t.provider); if (exp) return exp;
  const nm = String(t.agent_name ?? '').trim().toLowerCase();
  for (const [p, id] of [['antigravity:', 'antigravity'], ['agy:', 'antigravity'], ['codex:', 'codex'], ['claude:', 'claude'], ['cursor:', 'cursor'], ['gemini:', 'gemini']] as const) if (nm.startsWith(p)) return id;
  return normalizeProviderId(t.agent_kind);
}
export const effortLabel = (id?: string): string => { const l = String(id ?? '').trim().toLowerCase(); return !l || l === 'default' ? 'Effort' : l === 'xhigh' ? 'Extra high' : l === 'med' ? 'Medium' : l[0]!.toUpperCase() + l.slice(1); };
export const modelOptionLabel = (m: string, defM: string): string => (m && defM && m === defM ? `${m} (default)` : m);
export const effortOptionLabel = (id: string, defE: string): string => { const l = effortLabel(id); return id && defE && id === defE ? `${l} (default)` : l; };
export function resolveEfforts(map: Record<string, Record<string, string[]>>, prov: string, model = ''): string[] {
  const pm = map[prov], base = prov === 'antigravity' ? model.trim().replace(EFFORT_SUF_RE, '') : model.trim();
  const hit = (base && pm?.[base]?.length ? pm[base] : null) ?? (model && pm?.[model]?.length ? pm[model] : null) ?? (pm?.['*']?.length ? pm['*'] : null);
  return hit ? [...hit] : ['low', 'medium', 'high'];
}
export function formatFolderDisplay(folder?: string, slug?: string): string {
  const raw = String(folder ?? '').trim();
  if (!raw) return String(slug ?? '').trim();
  const norm = raw.replace(/^\/(?:Users|home)\/[^/]+/, '~');
  if (norm.length <= 28) return norm;
  const parts = norm.split('/').filter(Boolean);
  return parts.length >= 2 ? `…/${parts.slice(-2).join('/')}` : norm;
}
export interface ResolvedComposerRuntime {
  providerChoices: ComposerRuntimeAccount[]; shownProviderId: string; shownProviderInfo: ComposerRuntimeAccount | null;
  shownDefaultModel: string; shownDefaultEffort: string; shownModel: string; shownEffort: string;
  shownModelChoices: string[]; shownEffortChoices: string[]; modelSummary: string; effortSummary: string; editingTask: boolean;
}
export function resolveComposerRuntime(cat: ComposerRuntimeCatalog, sel: ComposerRuntimeSelection, task?: HiveTask | null, inFolder = false): ResolvedComposerRuntime {
  const accounts = Array.isArray(cat?.accounts) ? cat.accounts : [], ready = accounts.filter((a) => a.signed_in !== false);
  const providerChoices = inFolder ? accounts : (ready.length ? ready : accounts);
  const defAcc = accounts.find((a) => a.default && a.signed_in !== false) ?? accounts.find((a) => a.default) ?? ready[0] ?? accounts[0] ?? null;
  const editingTask = Boolean(task && task.id > 0), taskProv = editingTask ? inferredTaskProvider(task) : '', selProv = normalizeProviderId(sel.provider);
  const shownProviderId = taskProv || (selProv && (!accounts.length || accounts.some((a) => a.id === selProv)) ? selProv : '') || defAcc?.id || '';
  const shownProviderInfo = accounts.find((a) => a.id === shownProviderId) ?? null;
  const shownDefaultModel = String(shownProviderInfo?.default_model ?? '').trim(), shownDefaultEffort = String(shownProviderInfo?.default_effort ?? '').trim();
  const shownModel = editingTask && task ? (String(task.agent_model ?? '').trim() || (task.session_is_external ? '' : shownDefaultModel)) : (String(sel.model ?? '').trim() || shownDefaultModel);
  const te = String(task?.agent_effort ?? '').trim(), se = String(sel.effort ?? '').trim();
  const shownEffort = editingTask && task ? (te && te !== 'default' ? te : (task.session_is_external ? '' : shownDefaultEffort)) : ((se && se !== 'default' ? se : '') || shownDefaultEffort);
  const shownModelChoices: string[] = [];
  const addUniq = (arr: string[], v: string) => { if (v && !arr.includes(v)) arr.push(v); };
  const rawModels = cat?.models?.[shownProviderId] ?? [];
  if (shownDefaultModel && !rawModels.includes(shownDefaultModel)) addUniq(shownModelChoices, shownDefaultModel);
  for (const m of rawModels) addUniq(shownModelChoices, String(m ?? '').trim());
  addUniq(shownModelChoices, shownModel);
  const shownEffortChoices = resolveEfforts(cat?.efforts ?? {}, shownProviderId, shownModel);
  if (shownDefaultEffort && shownDefaultEffort !== 'default') addUniq(shownEffortChoices, shownDefaultEffort);
  if (shownEffort && shownEffort !== 'default') addUniq(shownEffortChoices, shownEffort);
  const provLbl = shownProviderInfo?.label || (shownProviderId ? shownProviderId[0]!.toUpperCase() + shownProviderId.slice(1) : '');
  return { providerChoices, shownProviderId, shownProviderInfo, shownDefaultModel, shownDefaultEffort, shownModel, shownEffort, shownModelChoices, shownEffortChoices, modelSummary: [provLbl, shownModel].filter(Boolean).join(' ') || 'AI & Model', effortSummary: effortLabel(shownEffort), editingTask };
}
export function loadSavedRuntimeSelection(storage: Storage | null = typeof localStorage !== 'undefined' ? localStorage : null): ComposerRuntimeSelection {
  try {
    const p = JSON.parse(storage?.getItem(STORAGE_KEY) ?? 'null') as Partial<ComposerRuntimeSelection> | null;
    if (p && typeof p === 'object') return { provider: normalizeProviderId(p.provider), model: String(p.model ?? '').trim(), effort: String(p.effort ?? 'default').trim() || 'default' };
  } catch {}
  return { ...EMPTY_RUNTIME_SELECTION };
}
export const saveRuntimeSelection = (sel: ComposerRuntimeSelection, storage: Storage | null = typeof localStorage !== 'undefined' ? localStorage : null): void => { try { storage?.setItem(STORAGE_KEY, JSON.stringify(sel)); } catch {} };
