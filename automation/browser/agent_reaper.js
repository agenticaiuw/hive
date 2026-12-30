// Agent tab badging, takeover/close lifecycle, reuse lookup, orphan adoption, and idle/done reaping.
import { api, badgeAgentPage, unbadgeAgentPage } from './hive.js';
import {
  agentIconUrl, agentTabs, cleanLabel, clearMarkRetry, dropAgentTab, ensureHiveTabGroup,
  hasNativeTabGroups, hiveAgentWindowId, hiveGroupIds, IDLE_TAB_TTL_MS, isActiveAgentTab,
  isOwnerActiveTab, isSafariBrowser, lastMarkMeta, loadAgentTabs, MARK_TIMEOUT_MS, markLocks,
  markPending, markRetryTimers, MAX_TABS_PER_TASK, normAgentTab, normalizeDedupUrl, raceTimeout,
  REAP_GRACE_MS, REAP_INTERVAL_MS, setHiveAgentWindowId, syncAgentTabs, takenOverTabs, urlOrigin,
} from './agent_tabs.js';

const ACTIVE_TASK_STATUSES = new Set(['working', 'open']);
const taskPriority = (s) => (s === 'working' ? 0 : s === 'needs' ? 1 : s === 'open' ? 2 : 3);
const labelPrefix = (lbl) => String(lbl || '').replace(/…|\.\.\.$/, '').trim().toLowerCase();
const taskMatchesLabel = (t, lbl) => { const p = labelPrefix(lbl), ttl = String(t?.title || '').trim().toLowerCase(); return Boolean(p && ttl && (ttl.startsWith(p) || p.startsWith(ttl))); };
let lastReapPoll = 0, reaping = false;

const scheduleMarkRetry = (tabId, label, opts = {}) => {
  if (typeof setTimeout !== 'function' || !isActiveAgentTab(tabId) || markRetryTimers.has(tabId)) return;
  const timer = setTimeout(() => {
    markRetryTimers.delete(tabId);
    if (!isActiveAgentTab(tabId)) return;
    markAgentTab(tabId, label, { ...opts, retry: false }).catch(() => {});
  }, 600);
  timer?.unref?.();
  markRetryTimers.set(tabId, timer);
};
async function runMarkAgentTab(tabId, label, opts = {}) {
  if (!isActiveAgentTab(tabId)) return false;
  const meta = agentTabs.get(Number(tabId)), lbl = cleanLabel(label || meta?.label);
  let grouped = Boolean(opts.grouped && hasNativeTabGroups());
  if (hasNativeTabGroups() && !opts.skipGroup) grouped = (await ensureHiveTabGroup(tabId, opts.windowId)) != null;
  if (!isActiveAgentTab(tabId)) return false;
  if (meta && meta.grouped !== grouped) { meta.grouped = grouped; syncAgentTabs(); }
  const skipFavicon = isSafariBrowser(), extIconUrl = skipFavicon ? '' : agentIconUrl();
  if (chrome.scripting?.insertCSS) raceTimeout(chrome.scripting.insertCSS({ target: { tabId }, css: '@keyframes __hivePulse{0%,100%{opacity:1;box-shadow:0 0 0 0 rgba(91,155,248,.6)}50%{opacity:.55;box-shadow:0 0 0 5px rgba(91,155,248,0)}}' }), MARK_TIMEOUT_MS).catch(() => {});
  if (!chrome.scripting?.executeScript) return true;
  const tabMeta = { taskId: meta?.taskId || 0, agentId: meta?.agentId || 0, keepOpen: Boolean(meta?.keepOpen), openedAt: meta?.createdAt || Date.now() };
  try {
    const res = await raceTimeout(chrome.scripting.executeScript({ target: { tabId }, func: badgeAgentPage, args: [lbl, tabId, grouped, extIconUrl, skipFavicon, tabMeta] }), MARK_TIMEOUT_MS);
    const ok = !res?.[0]?.error;
    if (ok) clearMarkRetry(tabId);
    else if (opts.retry !== false) scheduleMarkRetry(tabId, lbl, { windowId: opts.windowId, grouped, skipGroup: true });
    return ok;
  } catch {
    if (opts.retry !== false) scheduleMarkRetry(tabId, lbl, { windowId: opts.windowId, grouped, skipGroup: true });
    return false;
  }
}
export function markAgentTab(tabId, label, opts = {}) {
  const id = Number(tabId);
  if (!isActiveAgentTab(id)) return Promise.resolve(false);
  if (markLocks.has(id)) { markPending.set(id, { label, opts }); return markLocks.get(id).catch(() => false); }
  const task = (async () => {
    let ok = await runMarkAgentTab(id, label, opts);
    while (markPending.has(id) && isActiveAgentTab(id)) {
      const next = markPending.get(id); markPending.delete(id);
      ok = (await runMarkAgentTab(id, next.label, next.opts)) || ok;
    }
    return ok;
  })();
  markLocks.set(id, task);
  task.finally(() => { if (markLocks.get(id) === task) markLocks.delete(id); });
  return task;
}
export async function releaseAgentTab(tabId, { markTakenOver = true } = {}) {
  await loadAgentTabs(); const id = Number(tabId); if (!id) return false;
  lastMarkMeta.delete(id); clearMarkRetry(id);
  if (markTakenOver) takenOverTabs.add(id);
  const m = agentTabs.get(id);
  const tabWinId = m?.windowId || (hiveAgentWindowId != null ? (await chrome.tabs?.get?.(id)?.catch?.(() => null))?.windowId || 0 : 0);
  if (markTakenOver && hiveAgentWindowId != null && tabWinId === hiveAgentWindowId) setHiveAgentWindowId(null);
  if (m) {
    if (markTakenOver) m.takenOver = true;
    if (![...agentTabs.values()].some((x) => !x.takenOver)) { hiveGroupIds.clear(); setHiveAgentWindowId(null); }
    syncAgentTabs();
  }
  await chrome.tabs?.ungroup?.([id])?.catch?.(() => {});
  if (chrome.scripting?.executeScript) await raceTimeout(chrome.scripting.executeScript({ target: { tabId: id }, func: unbadgeAgentPage }), MARK_TIMEOUT_MS).catch(() => {});
  return Boolean(m);
}
export const takeoverAgentTab = (tabId) => releaseAgentTab(tabId, { markTakenOver: true });
export async function closeAgentTabByUser(tabId) {
  await loadAgentTabs(); const id = Number(tabId); if (!id) return false;
  await chrome.tabs.remove(id).catch(() => {});
  if (dropAgentTab(id)) syncAgentTabs();
  return true;
}
export async function closeAllAgentTabs({ taskId = 0, includeKeepOpen = false } = {}) {
  await loadAgentTabs();
  const closed = []; let dirty = false;
  for (const [id, meta] of [...agentTabs.entries()]) {
    if (meta.takenOver || (!includeKeepOpen && meta.keepOpen) || (taskId > 0 && meta.taskId !== taskId)) continue;
    await chrome.tabs?.remove?.(id).catch(() => {});
    if (dropAgentTab(id)) { closed.push(id); dirty = true; }
  }
  if (dirty) syncAgentTabs();
  return closed;
}
export async function findSameUrlAgentTab(url) {
  const want = normalizeDedupUrl(url); if (!want) return null;
  for (const [id, meta] of [...agentTabs.entries()]) {
    if (!isActiveAgentTab(id)) continue;
    const cur = await chrome.tabs.get(id).catch(() => null);
    if (!cur) { dropAgentTab(id); syncAgentTabs(); continue; }
    if (await isOwnerActiveTab(cur)) continue;
    if (normalizeDedupUrl(cur.url) === want || (!cur.url && normalizeDedupUrl(meta.url) === want)) return cur;
  }
  return null;
}
export async function findReusableTab(url, label, taskId, agentId = 0) {
  const sameOwner = (id, m) => isActiveAgentTab(id) && !m.keepOpen
    && !(agentId > 0 && m.agentId > 0 && m.agentId !== agentId)
    && (taskId > 0 ? m.taskId === taskId : (label !== 'Hive Agent' && m.label === label));
  const wantOrigin = urlOrigin(url), owned = [];
  for (const [id, meta] of [...agentTabs.entries()]) {
    if (!sameOwner(id, meta)) continue;
    const cur = await chrome.tabs.get(id).catch(() => null);
    if (!cur) { dropAgentTab(id); syncAgentTabs(); continue; }
    if (await isOwnerActiveTab(cur)) continue;
    if (wantOrigin && urlOrigin(cur.url) === wantOrigin) return id;
    owned.push([id, meta.lastUsedAt || meta.createdAt || 0]);
  }
  if (owned.length >= MAX_TABS_PER_TASK) { owned.sort((a, b) => a[1] - b[1]); return owned[0][0]; }
  return 0;
}
export async function rebadgeActiveAgentTabs() {
  await loadAgentTabs();
  const tasks = [];
  for (const [id, meta] of [...agentTabs.entries()]) {
    if (meta.takenOver) continue;
    tasks.push(markAgentTab(id, meta.label || 'Hive Agent', { windowId: meta.windowId, grouped: meta.grouped }).catch(() => false));
  }
  return Promise.all(tasks);
}
export async function readTabHiveMarker(tabId) {
  if (!tabId || !chrome.scripting?.executeScript) return null;
  try {
    const res = await raceTimeout(chrome.scripting.executeScript({
      target: { tabId },
      func: () => {
        if (window.__hiveAgentTakenOver) return { takenOver: true };
        const r = document.documentElement;
        let p = null; try { const raw = typeof sessionStorage !== 'undefined' ? sessionStorage.getItem('__hive_agent_tab') : null; if (raw) p = JSON.parse(raw); } catch {}
        const owned = r?.dataset?.hiveAgentOwned === '1' || r?.getAttribute?.('data-hive-agent-owned') === '1' || Boolean(document.getElementById?.('__hive_agent_tab_badge')) || Boolean(p);
        if (!owned) return null;
        return { owned: true, takenOver: false, taskId: Number(p?.taskId) || Number(r?.dataset?.hiveAgentTask || r?.getAttribute?.('data-hive-agent-task') || 0) || 0, agentId: Number(p?.agentId) || 0, label: typeof p?.label === 'string' ? p.label : '', keepOpen: Boolean(p?.keepOpen), openedAt: Number(p?.openedAt) || 0 };
      },
    }), 1500);
    const v = res?.[0]?.result;
    return v && typeof v === 'object' ? v : null;
  } catch { return null; }
}
export async function detectOrphanedAgentTabs() {
  if (typeof chrome.tabs?.query !== 'function') return [];
  await loadAgentTabs();
  const all = (await chrome.tabs.query({}).catch(() => null)) || [];
  const liveIds = new Set(all.map((t) => t?.id).filter(Boolean));
  const staleEntries = [...agentTabs.entries()].filter(([id, m]) => !liveIds.has(id) && !m.takenOver);
  const matchStale = (url, tidHint) => {
    const nu = normalizeDedupUrl(url);
    return (tidHint > 0 && staleEntries.find(([, m]) => m.taskId === tidHint && (!nu || !m.url || normalizeDedupUrl(m.url) === nu)))
      || (nu && staleEntries.find(([, m]) => normalizeDedupUrl(m.url) === nu)) || null;
  };
  const found = []; let dirty = false;
  for (const t of all) {
    if (!t?.id || agentTabs.has(t.id) || takenOverTabs.has(t.id)) continue;
    const title = String(t.title || ''), tabUrl = t.url || t.pendingUrl || '', nu = normalizeDedupUrl(tabUrl);
    const isLegacyOrphan = title.startsWith('[Hive] '), isAgentWinOrphan = hiveAgentWindowId != null && t.windowId === hiveAgentWindowId && title.startsWith('● '), urlStaleHit = Boolean(nu && staleEntries.some(([, m]) => normalizeDedupUrl(m.url) === nu));
    if (!isLegacyOrphan && !isAgentWinOrphan && !title.startsWith('● ') && !urlStaleHit) continue;
    const marker = (!isLegacyOrphan && !isAgentWinOrphan) || t.active ? await readTabHiveMarker(t.id) : null;
    if (marker?.takenOver) { takenOverTabs.add(t.id); continue; }
    const isOwned = Boolean(marker?.owned) || (!t.active && (isLegacyOrphan || isAgentWinOrphan)) || (title.startsWith('● ') && urlStaleHit);
    if (!isOwned) continue;
    const matched = matchStale(tabUrl, marker?.taskId || 0);
    if (matched) {
      const idx = staleEntries.indexOf(matched); if (idx >= 0) staleEntries.splice(idx, 1);
      dropAgentTab(matched[0]);
      agentTabs.set(t.id, normAgentTab({ label: marker?.label || matched[1].label || 'Orphaned', taskId: marker?.taskId || matched[1].taskId || 0, agentId: marker?.agentId || matched[1].agentId || 0, windowId: t.windowId, url: tabUrl || matched[1].url || '', createdAt: marker?.openedAt || matched[1].createdAt || 0, lastUsedAt: matched[1].lastUsedAt || marker?.openedAt || 0, keepOpen: Boolean(marker?.keepOpen || matched[1].keepOpen) }, 0));
    } else if (marker?.owned) agentTabs.set(t.id, normAgentTab({ label: marker.label || 'Orphaned', taskId: marker.taskId || 0, agentId: marker.agentId || 0, windowId: t.windowId, url: tabUrl, createdAt: marker.openedAt || 0, lastUsedAt: marker.openedAt || 0, keepOpen: Boolean(marker.keepOpen) }, 0));
    else agentTabs.set(t.id, normAgentTab({ label: 'Orphaned', windowId: t.windowId, url: tabUrl, createdAt: 0, lastUsedAt: 0 }, 0));
    found.push(t.id); dirty = true;
  }
  if (dirty) syncAgentTabs();
  return found;
}
export async function reapAgentTabs(c, { now = Date.now(), force = false, fetchWorking } = {}) {
  if (reaping) return []; reaping = true;
  try {
    await loadAgentTabs();
    if (force || now - lastReapPoll >= REAP_INTERVAL_MS) await detectOrphanedAgentTabs();
    const entries = [...agentTabs.entries()].filter(([, m]) => !m.takenOver);
    if (!entries.length) return [];
    let active = null, needsTasks = null;
    if ((c || fetchWorking) && (force || now - lastReapPoll >= REAP_INTERVAL_MS)) {
      lastReapPoll = now;
      const raw = await (fetchWorking ? fetchWorking() : api(c, '/api/tasks?open=1')).catch(() => null);
      const list = Array.isArray(raw) ? raw : Array.isArray(raw?.tasks) ? raw.tasks : null;
      active = list ? list.filter((t) => !t?.status || ACTIVE_TASK_STATUSES.has(t.status)) : null;
      needsTasks = list ? list.filter((t) => t?.status === 'needs') : null;
    }
    const pickActiveForAgent = (aid) => {
      const hits = active.filter((t) => Number(t?.agent_id ?? t?.agentId) === aid);
      hits.sort((a, b) => taskPriority(a?.status) - taskPriority(b?.status) || (Number(b?.id) || 0) - (Number(a?.id) || 0));
      return hits[0] || null;
    };
    const closed = []; let dirty = false;
    for (const [id, meta] of entries) {
      const lastTouch = Math.max(meta.lastUsedAt || 0, meta.createdAt || 0), withinGrace = now - lastTouch < REAP_GRACE_MS;
      let taskDone = false;
      if (active) {
        const byTask = meta.taskId > 0 ? active.find((t) => Number(t?.id) === meta.taskId) : null;
        const byAgent = meta.agentId > 0 ? pickActiveForAgent(meta.agentId) : null;
        if (byTask) { const aid = Number(byTask.agent_id ?? byTask.agentId) || 0; if (aid > 0 && !meta.agentId) { meta.agentId = aid; dirty = true; } }
        else if (byAgent) { if (Number(byAgent.id) > 0 && meta.taskId !== Number(byAgent.id)) { meta.taskId = Number(byAgent.id); dirty = true; } }
        else if (meta.taskId > 0) taskDone = true;
        else if (meta.label && meta.label !== 'Hive Agent' && meta.label !== 'Orphaned') {
          const hit = active.find((t) => taskMatchesLabel(t, meta.label));
          if (hit?.id) { meta.taskId = Number(hit.id); const aid = Number(hit.agent_id ?? hit.agentId) || 0; if (aid > 0 && !meta.agentId) meta.agentId = aid; dirty = true; }
          else if (!meta.agentId) taskDone = true;
        }
      }
      if (withinGrace) taskDone = false;
      if (meta.keepOpen) {
        const awaitingHuman = Boolean(needsTasks && ((meta.taskId > 0 && needsTasks.some((t) => Number(t?.id) === meta.taskId)) || (meta.agentId > 0 && needsTasks.some((t) => Number(t?.agent_id ?? t?.agentId) === meta.agentId))));
        if (taskDone && !awaitingHuman) await releaseAgentTab(id, { markTakenOver: true });
        continue;
      }
      const shouldClose = taskDone || now - lastTouch > IDLE_TAB_TTL_MS;
      if (!shouldClose) { if (typeof chrome.tabs?.get === 'function' && !(await chrome.tabs.get(id).catch(() => null))) { dropAgentTab(id); dirty = true; } continue; }
      await chrome.tabs.remove(id).catch(() => {}); if (dropAgentTab(id)) { closed.push(id); dirty = true; }
    }
    if (dirty) syncAgentTabs();
    return closed;
  } finally { reaping = false; }
}
