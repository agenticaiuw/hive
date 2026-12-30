// Shared agent-tab registry, storage persistence, browser capability checks, and tab-group helpers.
import { HIVE_FAVICON_HREF } from './hive.js';

export const agentTabs = new Map();
export const hiveGroupIds = new Map();
export const groupLocks = new Map();
export const takenOverTabs = new Set();
export const lastMarkMeta = new Map();
export const markLocks = new Map();
export const markPending = new Map();
export const markRetryTimers = new Map();
export const IDLE_TAB_TTL_MS = 90_000, REAP_INTERVAL_MS = 10_000, REAP_GRACE_MS = 5_000, MAX_TABS_PER_TASK = 4, MARK_TIMEOUT_MS = 4_000;
export const AGENT_TAB_STORE_TTL_MS = 24 * 60 * 60 * 1000, MAX_STORED_AGENT_TABS = 24, MAX_STORED_URL_LEN = 256;
let agentTabsLoaded = false;
export let hiveAgentWindowId = null;

export const setHiveAgentWindowId = (wid) => { hiveAgentWindowId = wid; };
export const hasNativeTabGroups = () => typeof chrome.tabs?.group === 'function' && typeof chrome.tabGroups?.update === 'function';
export const agentIconUrl = () => chrome.runtime?.getURL?.('agent-icon.png') || '';
export const isSafariBrowser = () => /^safari-web-extension:/i.test(agentIconUrl())
  || (typeof navigator === 'object' && /Safari/i.test(navigator?.userAgent || '') && !/Chrome|Chromium|Edg|Firefox|OPR/i.test(navigator?.userAgent || ''));
export const isIosBrowser = () => typeof navigator === 'object' && /iPhone|iPad|iPod/i.test(navigator?.userAgent || '');
export const shouldUseDedicatedAgentWindow = () => isSafariBrowser() && !isIosBrowser() && !hasNativeTabGroups() && typeof chrome.windows?.create === 'function';

export const raceTimeout = (p, ms) => {
  const prom = Promise.resolve(p);
  if (typeof setTimeout !== 'function' || !(ms > 0)) return prom;
  let t;
  return Promise.race([prom, new Promise((_, rej) => { t = setTimeout(() => rej(new Error('timeout')), ms); })])
    .finally(() => { if (t !== undefined && typeof clearTimeout === 'function') clearTimeout(t); });
};
export const clearMarkRetry = (id) => {
  const t = markRetryTimers.get(id);
  if (t !== undefined) { markRetryTimers.delete(id); if (typeof clearTimeout === 'function') clearTimeout(t); }
};
export const isHiveFaviconUrl = (u) => typeof u === 'string' && (
  u === HIVE_FAVICON_HREF
  || (u.startsWith('data:image/svg+xml') && u.includes('%235b9bf8'))
  || /^(?:chrome|safari-web|moz)-extension:\/\/[^/]+\/agent-icon\.png(?:[?#].*)?$/i.test(u)
  || (Boolean(agentIconUrl()) && u === agentIconUrl())
);
export const cleanLabel = (v) => String(v || 'Hive Agent').trim().slice(0, 36) || 'Hive Agent';
export const urlOrigin = (u) => String(u || '').match(/^([a-z][a-z0-9+.-]*:\/\/[^/?#]+)/i)?.[1]?.toLowerCase() || '';
export const normalizeDedupUrl = (raw) => {
  const m = String(raw || '').trim().match(/^(https?):\/\/([^/?#]+)(\/[^?#]*)?(\?[^#]*)?(#.*)?$/i);
  if (!m) return '';
  const proto = m[1].toLowerCase();
  let host = m[2].toLowerCase();
  if (proto === 'http') host = host.replace(/:80$/, '');
  else if (proto === 'https') host = host.replace(/:443$/, '');
  let p = m[3] || '/';
  while (p.length > 1 && p.endsWith('/')) p = p.slice(0, -1);
  const q = m[4] || '';
  const h = m[5] && (m[5].startsWith('#/') || m[5].startsWith('#!')) ? m[5] : '';
  return `${proto}://${host}${p}${q}${h}`;
};
export const normAgentTab = (v, now = Date.now()) => (v && typeof v === 'object'
  ? { label: cleanLabel(v.label), taskId: Number(v.taskId) || 0, agentId: Number(v.agentId) || 0, windowId: Number(v.windowId) || 0, url: typeof v.url === 'string' ? v.url : '', createdAt: v.createdAt !== undefined && v.createdAt !== null ? Number(v.createdAt) || 0 : now, lastUsedAt: v.lastUsedAt !== undefined && v.lastUsedAt !== null ? Number(v.lastUsedAt) || 0 : (v.createdAt !== undefined && v.createdAt !== null ? Number(v.createdAt) || 0 : now), keepOpen: Boolean(v.keepOpen), takenOver: Boolean(v.takenOver), grouped: Boolean(v.grouped && hasNativeTabGroups()) }
  : { label: cleanLabel(v), taskId: 0, agentId: 0, windowId: 0, url: '', createdAt: now, lastUsedAt: now, keepOpen: false, takenOver: false, grouped: false });
export const isActiveAgentTab = (id) => { const tid = Number(id), m = agentTabs.get(tid); return Boolean(tid && !takenOverTabs.has(tid) && m && !m.takenOver); };

export async function isOwnerActiveTab(cur) {
  if (!cur?.active) return false;
  if (hiveAgentWindowId != null && cur.windowId === hiveAgentWindowId && isActiveAgentTab(cur.id)) {
    const w = await chrome.windows?.get?.(cur.windowId)?.catch?.(() => null);
    return Boolean(w?.focused);
  }
  return true;
}
export const dropAgentTab = (id) => {
  lastMarkMeta.delete(id);
  clearMarkRetry(id);
  if (!agentTabs.delete(id)) return false;
  if (![...agentTabs.values()].some((m) => !m.takenOver)) {
    hiveGroupIds.clear();
    hiveAgentWindowId = null;
  }
  return true;
};
export const syncAgentBadge = () => {
  let n = 0; for (const m of agentTabs.values()) if (!m.takenOver) n++;
  chrome.action?.setBadgeText?.({ text: n ? String(n) : '' })?.catch?.(() => {});
  if (n) chrome.action?.setBadgeBackgroundColor?.({ color: '#5b9bf8' })?.catch?.(() => {});
};
// @synthesis: prune takenOver/expired (>24h) entries and cap stored hiveAgentTabs to 24 newest with 256-char URLs so storage.session.set never exceeds Safari quota.
export const boundedAgentTabEntries = (now = Date.now()) => [...agentTabs.entries()]
  .filter(([, m]) => m && !m.takenOver && (now - Math.max(Number(m.lastUsedAt) || 0, Number(m.createdAt) || 0)) <= AGENT_TAB_STORE_TTL_MS)
  .sort((a, b) => Math.max(Number(b[1].lastUsedAt) || 0, Number(b[1].createdAt) || 0) - Math.max(Number(a[1].lastUsedAt) || 0, Number(a[1].createdAt) || 0))
  .slice(0, MAX_STORED_AGENT_TABS)
  .map(([id, m]) => [id, { ...m, label: cleanLabel(m.label), url: typeof m.url === 'string' ? m.url.slice(0, MAX_STORED_URL_LEN) : '' }]);
export const syncAgentTabs = () => {
  syncAgentBadge();
  const payload = { hiveAgentTabs: boundedAgentTabEntries() };
  if (hiveAgentWindowId != null || shouldUseDedicatedAgentWindow()) payload.hiveAgentWindowId = hiveAgentWindowId;
  try { chrome.storage?.session?.set?.(payload)?.catch?.(() => {}); } catch {}
  try { chrome.storage?.local?.set?.(payload)?.catch?.(() => {}); } catch {}
};
const readStoreKey = async (key) => {
  const sv = (await chrome.storage?.session?.get?.(key)?.catch?.(() => null))?.[key];
  return sv !== undefined && (!Array.isArray(sv) || sv.length) ? sv : (await chrome.storage?.local?.get?.(key)?.catch?.(() => null))?.[key];
};
export const loadAgentTabs = async () => {
  if (agentTabsLoaded && (agentTabs.size || hiveAgentWindowId != null)) return;
  agentTabsLoaded = true;
  for (const item of (await readStoreKey('hiveAgentTabs')) || []) {
    if (Array.isArray(item) && item[0] && !agentTabs.has(Number(item[0]))) agentTabs.set(Number(item[0]), normAgentTab(item[1]));
    else if (typeof item === 'number' && !agentTabs.has(item)) agentTabs.set(item, normAgentTab('Hive Agent'));
  }
  if (hiveAgentWindowId == null) {
    const wid = Number(await readStoreKey('hiveAgentWindowId'));
    if (Number.isFinite(wid) && wid > 0) hiveAgentWindowId = wid;
  }
  syncAgentBadge();
};
export const trackAgentTab = (tabId, patch = {}) => {
  if (!tabId) return null;
  const now = Date.now(), prev = agentTabs.get(tabId);
  const meta = { label: patch.label ? cleanLabel(patch.label) : (prev?.label || 'Hive Agent'), taskId: Number(patch.taskId) || prev?.taskId || 0, agentId: Number(patch.agentId) || prev?.agentId || 0, windowId: Number(patch.windowId) || prev?.windowId || 0, url: patch.url ? String(patch.url) : (prev?.url || ''), createdAt: prev?.createdAt || now, lastUsedAt: now, keepOpen: patch.keepOpen !== undefined ? Boolean(patch.keepOpen) : Boolean(prev?.keepOpen), takenOver: patch.takenOver !== undefined ? Boolean(patch.takenOver) : Boolean(prev?.takenOver), grouped: patch.grouped !== undefined ? Boolean(patch.grouped) : Boolean(prev?.grouped) };
  agentTabs.set(tabId, meta); syncAgentTabs(); return meta;
};
export const touchAgentTab = (tabId, taskId = 0, agentId = 0) => {
  const m = agentTabs.get(Number(tabId)); if (!m || m.takenOver) return;
  m.lastUsedAt = Date.now(); if (Number(taskId) > 0 && !m.taskId) m.taskId = Number(taskId); if (Number(agentId) > 0 && !m.agentId) m.agentId = Number(agentId); syncAgentTabs();
};
export async function ensureHiveTabGroup(tabId, windowId) {
  if (!tabId || !hasNativeTabGroups()) return null;
  const tab = await chrome.tabs?.get?.(tabId)?.catch?.(() => null);
  const wid = windowId ?? tab?.windowId, key = wid ?? 'default';
  const task = (groupLocks.get(key) || Promise.resolve()).catch(() => {}).then(async () => {
    try {
      const existing = typeof chrome.tabGroups.query === 'function' ? (await chrome.tabGroups.query(wid != null ? { windowId: wid, title: 'Hive' } : { title: 'Hive' }).catch(() => []))?.[0] : null;
      const cand = existing?.id ?? (wid != null ? hiveGroupIds.get(wid) : undefined);
      if (cand != null) {
        if (tab?.groupId === cand) {
          if (wid != null) hiveGroupIds.set(wid, cand);
          if (existing && (existing.color !== 'blue' || existing.title !== 'Hive')) await chrome.tabGroups.update(cand, { title: 'Hive', color: 'blue', collapsed: false }).catch(() => {});
          return cand;
        }
        try {
          const gid = (await chrome.tabs.group({ groupId: cand, tabIds: [tabId] })) ?? cand;
          if (wid != null) hiveGroupIds.set(wid, gid);
          if (!existing || existing.color !== 'blue' || existing.title !== 'Hive') await chrome.tabGroups.update(gid, { title: 'Hive', color: 'blue', collapsed: false }).catch(() => {});
          return gid;
        } catch { if (wid != null && hiveGroupIds.get(wid) === cand) hiveGroupIds.delete(wid); }
      }
      const gid = await chrome.tabs.group({ tabIds: [tabId] }); if (gid == null) return null;
      if (wid != null) hiveGroupIds.set(wid, gid);
      await chrome.tabGroups.update(gid, { title: 'Hive', color: 'blue', collapsed: false }).catch(() => {});
      return gid;
    } catch { return null; }
  });
  groupLocks.set(key, task); task.finally(() => { if (groupLocks.get(key) === task) groupLocks.delete(key); });
  return task;
}
export async function moveAdjacentToAgentTabs(tabId, windowId) {
  if (!tabId || typeof chrome.tabs?.move !== 'function') return;
  try {
    let targetIndex = -1;
    if (typeof chrome.tabs?.query === 'function') {
      const list = (await chrome.tabs.query(windowId != null ? { windowId } : {}).catch(() => null)) || [];
      let curIdx = null, maxAgentIdx = -1;
      for (const t of list) {
        if (typeof t?.index !== 'number' || !Number.isFinite(t.index)) continue;
        if (t.id === tabId) { curIdx = t.index; continue; }
        if (isActiveAgentTab(t.id) && t.index > maxAgentIdx) maxAgentIdx = t.index;
      }
      if (maxAgentIdx >= 0) targetIndex = curIdx != null && curIdx <= maxAgentIdx ? maxAgentIdx : maxAgentIdx + 1;
    }
    await chrome.tabs.move(tabId, { index: targetIndex });
  } catch {}
}
export async function requireAgentTab(tabId, toolName, { taskId = 0, agentId = 0, ensureGroup = true } = {}) {
  await loadAgentTabs();
  const id = Number(tabId);
  if (!isActiveAgentTab(id)) {
    throw new Error(`Refused to run ${toolName} on tab ${Number.isFinite(id) && id ? id : tabId}: that tab was opened by the owner, not by an agent. Call browser_open(url, tab=0) to open a new background tab, or reuse a [Hive agent] tab you already opened.`);
  }
  touchAgentTab(id, taskId, agentId);
  if (ensureGroup && hasNativeTabGroups()) {
    const m = agentTabs.get(id), gid = await ensureHiveTabGroup(id);
    if (gid != null && m && !m.grouped) { m.grouped = true; syncAgentTabs(); }
  }
  return id;
}
