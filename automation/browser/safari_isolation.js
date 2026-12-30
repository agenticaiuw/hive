// Dedicated Safari background window isolation, tab creation, and Chrome/Safari tab lifecycle listeners.
import {
  agentTabs, dropAgentTab, ensureHiveTabGroup, hasNativeTabGroups, hiveAgentWindowId,
  hiveGroupIds, isActiveAgentTab, isHiveFaviconUrl, isSafariBrowser, lastMarkMeta,
  loadAgentTabs, moveAdjacentToAgentTabs, setHiveAgentWindowId, shouldUseDedicatedAgentWindow,
  syncAgentTabs, takenOverTabs, trackAgentTab,
} from './agent_tabs.js';
import { markAgentTab } from './agent_reaper.js';

let agentWindowLock = Promise.resolve(), creatingInAgentWindow = false;

export async function createDedicatedSafariTab(url, metaPatch = null) {
  const runLocked = agentWindowLock.catch(() => {}).then(async () => {
    let tab = null, wid = null;
    creatingInAgentWindow = true;
    try {
      if (hiveAgentWindowId != null) {
        const win = await chrome.windows?.get?.(hiveAgentWindowId)?.catch?.(() => null);
        const wTabs = win && typeof chrome.tabs?.query === 'function' ? await chrome.tabs.query({ windowId: hiveAgentWindowId }).catch(() => null) : null;
        if (Boolean(win && Array.isArray(wTabs) && wTabs.length > 0 && wTabs.every((t) => isActiveAgentTab(t.id)))) {
          tab = await chrome.tabs.create({ url, active: false, windowId: hiveAgentWindowId }).catch(() => null);
          wid = tab?.windowId ?? hiveAgentWindowId;
        } else setHiveAgentWindowId(null);
      }
      if (!tab?.id) {
        // On macOS Safari, chrome.windows.create({ focused: false }) steals focus/Space at the AppKit layer.
        // Whenever any normal Safari window already exists, open a background tab inside it instead.
        const wins = await chrome.windows?.getAll?.({ windowTypes: ['normal'] })?.catch?.(() => null);
        const list = Array.isArray(wins) ? wins : [];
        if (list.length > 0) {
          const agentWinIds = new Set([...agentTabs.values()].filter((m) => !m.takenOver && m.windowId > 0).map((m) => m.windowId));
          const target = list.find((w) => agentWinIds.has(w.id) && w.state !== 'fullscreen')
            || list.find((w) => agentWinIds.has(w.id))
            || list.find((w) => !w.focused && w.state !== 'fullscreen')
            || list.find((w) => w.state !== 'fullscreen')
            || list.find((w) => !w.focused)
            || list[0];
          if (target?.id != null) {
            tab = await chrome.tabs.create({ url, active: false, windowId: target.id }).catch(() => null);
            wid = tab?.windowId ?? target.id;
            if (tab?.id != null && typeof chrome.tabs?.query === 'function') {
              const wTabs = await chrome.tabs.query({ windowId: wid }).catch(() => null);
              const pure = Array.isArray(wTabs) && wTabs.length > 0 && wTabs.every((t) => t.id === tab.id || isActiveAgentTab(t.id));
              setHiveAgentWindowId(pure ? wid : null);
            }
          }
        } else {
          // Zero normal Safari windows exist: macOS Safari OS limitation requires creating one window.
          let win = await chrome.windows.create({ url, focused: false }).catch(() => null);
          if (!win?.id) win = await chrome.windows.create({ url }).catch(() => null);
          if (win?.id != null) {
            wid = win.id;
            tab = Array.isArray(win.tabs) ? win.tabs[0] : null;
            if (!tab?.id && typeof chrome.tabs?.query === 'function') tab = (await chrome.tabs.query({ windowId: wid }).catch(() => []))?.[0] || null;
            if (tab?.id) setHiveAgentWindowId(wid);
          }
        }
      }
      if (tab?.id != null) {
        const resolvedWid = tab.windowId ?? wid;
        if (metaPatch) trackAgentTab(tab.id, { ...metaPatch, url, grouped: false, windowId: resolvedWid });
        else if (hiveAgentWindowId != null) syncAgentTabs();
        if (hiveAgentWindowId == null) await moveAdjacentToAgentTabs(tab.id, resolvedWid);
        return { tab, grouped: false, windowId: resolvedWid };
      }
      return null;
    } finally { creatingInAgentWindow = false; }
  });
  agentWindowLock = runLocked.catch(() => {});
  return runLocked;
}

export async function createBackgroundTab(url, metaPatch = null) {
  if (shouldUseDedicatedAgentWindow()) {
    const dedicated = await createDedicatedSafariTab(url, metaPatch);
    if (dedicated?.tab?.id != null) {
      if (metaPatch) markAgentTab(dedicated.tab.id, metaPatch.label, { windowId: dedicated.windowId, grouped: false }).catch(() => {});
      return dedicated;
    }
  }
  const wins = await chrome.windows?.getAll?.({ windowTypes: ['normal'] }).catch(() => null);
  const target = wins?.find((w) => w.state !== 'fullscreen') || wins?.[0];
  const tab = await chrome.tabs.create(target?.id != null ? { url, active: false, windowId: target.id } : { url, active: false });
  const grouped = hasNativeTabGroups(), wid = tab?.windowId ?? target?.id;
  if (tab?.id != null) {
    if (metaPatch) trackAgentTab(tab.id, { ...metaPatch, url, grouped, windowId: wid });
    if (grouped) await ensureHiveTabGroup(tab.id, wid);
    else await moveAdjacentToAgentTabs(tab.id, wid);
    if (metaPatch) markAgentTab(tab.id, metaPatch.label, { windowId: wid, grouped, skipGroup: true }).catch(() => {});
  }
  return { tab, grouped, windowId: wid };
}

chrome.tabs?.onRemoved?.addListener?.((id) => { takenOverTabs.delete(id); if (dropAgentTab(id)) syncAgentTabs(); });
chrome.windows?.onRemoved?.addListener?.((wid) => { hiveGroupIds.delete(wid); if (hiveAgentWindowId != null && wid === hiveAgentWindowId) { setHiveAgentWindowId(null); syncAgentTabs(); } });
chrome.tabGroups?.onRemoved?.addListener?.((g) => { for (const [wid, gid] of [...hiveGroupIds.entries()]) if (gid === g?.id) hiveGroupIds.delete(wid); });
chrome.tabs?.onCreated?.addListener?.(async (t) => {
  if (!t?.id || isActiveAgentTab(t.id)) return;
  await loadAgentTabs();
  if (isActiveAgentTab(t.id)) return;
  let p = t.openerTabId ? agentTabs.get(t.openerTabId) : null;
  if ((!p || p.takenOver) && !creatingInAgentWindow && hiveAgentWindowId != null && t.windowId === hiveAgentWindowId && !t.active && /^https?:/i.test(t.pendingUrl || t.url || '')) {
    for (const [id, m] of agentTabs.entries()) if (isActiveAgentTab(id) && m.windowId === hiveAgentWindowId) { p = m; break; }
  }
  if (!p || p.takenOver) return;
  const grouped = hasNativeTabGroups();
  trackAgentTab(t.id, { label: p.label, taskId: p.taskId, agentId: p.agentId, keepOpen: p.keepOpen, url: t.pendingUrl || t.url || '', grouped, windowId: t.windowId });
  if (!grouped && !(hiveAgentWindowId != null && t.windowId === hiveAgentWindowId)) await moveAdjacentToAgentTabs(t.id, t.windowId);
  markAgentTab(t.id, p.label, { windowId: t.windowId, grouped }).catch(() => {});
});
chrome.tabs?.onUpdated?.addListener?.(async (id, ch) => {
  await loadAgentTabs();
  if (!isActiveAgentTab(id)) return;
  const m = agentTabs.get(id), statusHit = ch?.status === 'loading' || ch?.status === 'complete', urlHit = typeof ch?.url === 'string' && ch.url !== '';
  if (urlHit && m && m.url !== ch.url) { m.url = ch.url; syncAgentTabs(); }
  const titleHit = typeof ch?.title === 'string' && !ch.title.startsWith('● ');
  const favHit = !isSafariBrowser() && typeof ch?.favIconUrl === 'string' && ch.favIconUrl !== '' && !isHiveFaviconUrl(ch.favIconUrl);
  if (!statusHit && !urlHit && !titleHit && !favHit) return;
  const now = Date.now(), prev = lastMarkMeta.get(id);
  if (ch?.status !== 'complete' && prev) {
    if (favHit && !titleHit && !statusHit && !urlHit && prev.fav === ch.favIconUrl && now - prev.at < 1500) return;
    if (!statusHit && !urlHit && now - prev.at < 200 && (!titleHit || prev.title === ch.title) && (!favHit || prev.fav === ch.favIconUrl)) return;
  }
  const ok = await markAgentTab(id, m?.label || 'Hive Agent').catch(() => false);
  if (ok) lastMarkMeta.set(id, { at: Date.now(), fav: favHit ? ch.favIconUrl : (ch?.status === 'complete' ? '' : (prev?.fav || '')), title: titleHit ? ch.title : (ch?.status === 'complete' ? '' : (prev?.title || '')) });
  else lastMarkMeta.delete(id);
});
