// Dynamic right-sidebar tab state, per-scope localStorage persistence, and tab bar + `+` popover renderer.
import { isSubOwnerWaiting } from './calm-rail-v5-model.js';

export const RP_TABS_KEY_PREFIX = 'hive.v5.rightPanelTabs.';
export const RP_VALID_KINDS = ['files', 'file', 'changes', 'subagents', 'subagent', 'browser'];
const ico = (b, sz = 13, sw = 1.7) => `<svg width="${sz}" height="${sz}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const TAB_IC = {
  plus: ico('<line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/>', 13, 1.9),
  file: ico('<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/>'),
  browser: ico('<circle cx="12" cy="12" r="9"/><line x1="3" y1="12" x2="21" y2="12"/><path d="M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>'),
  subagent: ico('<circle cx="12" cy="8" r="4"/><path d="M5 20a7 7 0 0 1 14 0"/>'),
  changes: ico('<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M8.5 6h5a4.5 4.5 0 0 1 4.5 4.5v5"/><path d="M6 8.5v9"/>'),
};
export const defaultRpTabs = () => [{ id: 'files', kind: 'files', title: 'Files', closable: false }, { id: 'changes', kind: 'changes', title: 'Changes', closable: false }, { id: 'subagents', kind: 'subagents', title: 'Subagents', closable: false }];
export const fileBaseName = p => String(p || '').split('#')[0].trim().split(/[\\/]/).filter(Boolean).pop() || 'File';
const shortHost = u => String(u || '').replace(/^https?:\/\/(?:www\.)?/i, '').replace(/\/$/, '').slice(0, 22) || 'Browser';
export const scopeStorageKey = scope => `${RP_TABS_KEY_PREFIX}${String(scope || '').trim().toLowerCase().replace(/[^a-z0-9._:-]+/g, '_') || 'global'}`;

export function normalizeRpTab(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const kind = String(raw.kind || '').trim(), id = String(raw.id || kind).trim();
  if (!RP_VALID_KINDS.includes(kind) || !id) return null;
  const closable = raw.closable !== undefined ? Boolean(raw.closable) : !['files', 'changes', 'subagents'].includes(id);
  const path = kind === 'file' ? String(raw.path || '').trim() : '', subId = kind === 'subagent' ? String(raw.subId || '').trim() : '', url = kind === 'browser' ? String(raw.url || '').trim() : '';
  const def = { files: 'Files', changes: 'Changes', subagents: 'Subagents', browser: url ? shortHost(url) : 'Browser', file: fileBaseName(path), subagent: 'Subagent' }[kind];
  const title = String(raw.title || def).trim() || def;
  return { id, kind, title, fullTitle: String(raw.fullTitle || path || url || title).trim(), closable, ...(path ? { path } : {}), ...(subId ? { subId } : {}), ...(url ? { url } : {}) };
}

export function loadPersistedRpTabs(scope, fallbackTab = 'subagents') {
  try {
    const raw = globalThis.localStorage?.getItem?.(scopeStorageKey(scope));
    if (raw) {
      const p = JSON.parse(raw), seen = new Set();
      const ded = (Array.isArray(p?.tabs) ? p.tabs : []).map(normalizeRpTab).filter(t => t && !seen.has(t.id) && (seen.add(t.id), true));
      if (ded.length) return { tabs: ded, activeTabId: ded.some(t => t.id === p?.activeTabId) ? p.activeTabId : ded[0].id };
    }
  } catch {}
  const tabs = defaultRpTabs();
  return { tabs, activeTabId: tabs.some(t => t.id === fallbackTab) ? fallbackTab : 'subagents' };
}

export function savePersistedRpTabs(scope, tabs, activeTabId) {
  try {
    const compact = (tabs || []).map(t => ({ id: t.id, kind: t.kind, title: t.title, closable: Boolean(t.closable), ...(t.path ? { path: t.path } : {}), ...(t.subId ? { subId: t.subId } : {}), ...(t.url ? { url: t.url } : {}) }));
    globalThis.localStorage?.setItem?.(scopeStorageKey(scope), JSON.stringify({ tabs: compact, activeTabId }));
  } catch {}
}

export function createDynamicTabsState(initialScope = 'global', initialTab = 'subagents') {
  let scope = String(initialScope || 'global').trim() || 'global', browserSeq = 1, addMenuOpen = false;
  let { tabs, activeTabId } = loadPersistedRpTabs(scope, initialTab);
  const fileStates = new Map(), browserStates = new Map();
  const mkFile = (path = '') => ({ path, project: '', loading: false, error: '', data: null, mode: 'rendered', copied: false, findOpen: false, findQuery: '', seq: 0 });
  const mkBrowser = (url = '') => ({ url, draftUrl: url, pickMode: false, history: url ? [url] : [], historyIdx: url ? 0 : -1, reloadSeq: 0, links: { saved: [], discovered: [] }, linksLoading: false, consoleErrors: [] });
  const hydrate = () => { for (const t of tabs) { if (t.kind === 'file' && !fileStates.has(t.id)) fileStates.set(t.id, mkFile(t.path)); if (t.kind === 'browser' && !browserStates.has(t.id)) browserStates.set(t.id, mkBrowser(t.url)); } };
  hydrate();
  const persist = () => savePersistedRpTabs(scope, tabs, activeTabId);
  const getActiveTab = () => tabs.find(t => t.id === activeTabId) || tabs[0] || null;
  const addTab = (spec = {}) => {
    const kind = String(spec.kind || '').trim();
    if (!RP_VALID_KINDS.includes(kind)) return null;
    addMenuOpen = false;
    if (['files', 'changes', 'subagents'].includes(kind)) {
      const ex = tabs.find(t => t.kind === kind);
      if (ex) { activeTabId = ex.id; persist(); return ex; }
      const tab = normalizeRpTab({ id: kind, kind, closable: false });
      tabs = [...tabs, tab]; activeTabId = tab.id; persist(); return tab;
    }
    if (kind === 'file') {
      const cleanPath = String(spec.path || '').split('#')[0].trim();
      if (!cleanPath) return addTab({ kind: 'files' });
      const id = `file:${cleanPath}`, ex = tabs.find(t => t.id === id);
      if (ex) { if (spec.title) ex.title = spec.title; activeTabId = ex.id; if (!fileStates.has(id)) fileStates.set(id, mkFile(cleanPath)); persist(); return ex; }
      const tab = normalizeRpTab({ id, kind: 'file', path: cleanPath, title: spec.title || fileBaseName(cleanPath), fullTitle: cleanPath, closable: true });
      tabs = [...tabs, tab]; fileStates.set(id, mkFile(cleanPath)); activeTabId = id; persist(); return tab;
    }
    if (kind === 'subagent') {
      const subId = String(spec.subId || '').trim();
      if (!subId) return addTab({ kind: 'subagents' });
      const id = `subagent:${subId}`, ex = tabs.find(t => t.id === id);
      if (ex) { if (spec.title) ex.title = spec.title; activeTabId = ex.id; persist(); return ex; }
      const tab = normalizeRpTab({ id, kind: 'subagent', subId, title: spec.title || 'Subagent', fullTitle: spec.title || subId, closable: true });
      tabs = [...tabs, tab]; activeTabId = id; persist(); return tab;
    }
    if (!spec.forceNew) { const ex = tabs.find(t => t.kind === 'browser'); if (ex) { activeTabId = ex.id; if (!browserStates.has(ex.id)) browserStates.set(ex.id, mkBrowser(ex.url)); persist(); return ex; } }
    let id = tabs.some(t => t.id === 'browser') ? `browser-${++browserSeq}` : 'browser';
    while (tabs.some(t => t.id === id)) id = `browser-${++browserSeq}`;
    const url = String(spec.url || '').trim(), tab = normalizeRpTab({ id, kind: 'browser', url, title: spec.title || (url ? shortHost(url) : 'Browser'), closable: true });
    tabs = [...tabs, tab]; browserStates.set(id, mkBrowser(url)); activeTabId = id; persist(); return tab;
  };
  const closeTab = tabId => {
    const idx = tabs.findIndex(t => t.id === tabId);
    if (idx < 0 || !tabs[idx].closable) return false;
    const removed = tabs[idx];
    tabs = tabs.filter(t => t.id !== tabId); fileStates.delete(tabId); browserStates.delete(tabId);
    if (!tabs.length) tabs = defaultRpTabs();
    if (activeTabId === removed.id) activeTabId = (tabs[Math.max(0, idx - 1)] || tabs[0]).id;
    addMenuOpen = false; persist(); return true;
  };
  const activateTab = tabId => { const hit = tabs.find(t => t.id === tabId); if (!hit) return false; activeTabId = hit.id; addMenuOpen = false; persist(); return true; };
  const switchScope = nextScope => { const n = String(nextScope || 'global').trim() || 'global'; if (n === scope) return false; persist(); scope = n; const l = loadPersistedRpTabs(scope, getActiveTab()?.kind || 'subagents'); tabs = l.tabs; activeTabId = l.activeTabId; addMenuOpen = false; hydrate(); return true; };
  const updateTabMeta = (tabId, patch = {}) => { const t = tabs.find(x => x.id === tabId); if (!t) return; if (patch.title) t.title = String(patch.title).trim(); if (patch.fullTitle) t.fullTitle = String(patch.fullTitle).trim(); if (patch.url !== undefined) { t.url = String(patch.url || '').trim(); if (t.kind === 'browser' && t.url && !patch.title) t.title = shortHost(t.url); } persist(); };
  return {
    getScope: () => scope, getTabs: () => tabs.map(t => ({ ...t })), getActiveTabId: () => activeTabId, getActiveTab,
    isAddMenuOpen: () => addMenuOpen, setAddMenuOpen: v => { addMenuOpen = Boolean(v); },
    getFileState: id => (fileStates.has(id) ? fileStates.get(id) : (fileStates.set(id, mkFile(tabs.find(t => t.id === id)?.path)), fileStates.get(id))),
    getBrowserState: id => (browserStates.has(id) ? browserStates.get(id) : (browserStates.set(id, mkBrowser(tabs.find(t => t.id === id)?.url)), browserStates.get(id))),
    addTab, closeTab, activateTab, switchScope, updateTabMeta, persist,
  };
}

export function renderDynamicRpTabBarHtml({ tabs = null, activeTabId = '', fallbackTab = 'files', addMenuOpen = false, subagents = [], changesState = {}, browserState = {}, browserStatesById = null, esc }) {
  let list = Array.isArray(tabs) && tabs.length ? tabs : defaultRpTabs(), curId = activeTabId || fallbackTab || list[0]?.id || 'files';
  if (!Array.isArray(tabs) || !tabs.length) {
    if (fallbackTab === 'browser' && !list.some(t => t.kind === 'browser')) list = [...list, normalizeRpTab({ id: 'browser', kind: 'browser', url: browserState?.url || '', closable: true })];
    if (!list.some(t => t.id === curId)) curId = list.find(t => t.kind === fallbackTab)?.id || list[0].id;
  } else if (!list.some(t => t.id === curId)) curId = list[0].id;
  const ownerWait = (subagents || []).filter(isSubOwnerWaiting).length, changedCnt = Array.isArray(changesState?.files) ? changesState.files.length : 0;
  const tabHtml = list.map(t => {
    const isOn = t.id === curId;
    let label = t.title, lead = '';
    if (t.kind === 'subagents') { label = ownerWait > 0 ? `Subagents (${ownerWait} waiting)` : (subagents.length ? `Subagents (${subagents.length})` : 'Subagents'); if (ownerWait > 0) lead = '<span class="v5-dot cobalt" aria-hidden="true"></span>'; }
    else if (t.kind === 'changes') label = changedCnt > 0 ? `Changes (${changedCnt})` : 'Changes';
    else if (t.kind === 'browser') { const liveUrl = String((browserStatesById?.get?.(t.id) || (isOn ? browserState : null))?.url || t.url || '').trim(); if (liveUrl) lead = '<span class="v5-dot good" aria-hidden="true"></span>'; label = t.title || (liveUrl ? shortHost(liveUrl) : 'Browser'); }
    const btn = `<button type="button" class="v5-rp-tab${isOn ? ' on' : ''}" data-v5-rp-tab-id="${esc(t.id)}" data-v5-rptab="${esc(t.kind)}" role="tab" aria-selected="${isOn}" title="${esc(t.fullTitle || label)}">${lead}<span class="v5-rp-tab-lbl">${esc(label)}</span></button>`;
    return t.closable ? `<span class="v5-rp-tab-wrap${isOn ? ' on' : ''}" data-v5-rp-tab-wrap="${esc(t.id)}">${btn}<button type="button" class="v5-rp-tab-x" data-v5-rp-close-tab="${esc(t.id)}" aria-label="Close ${esc(label)}" title="Close tab">×</button></span>` : btn;
  }).join('');
  const addMenu = addMenuOpen ? `<div id="v5-rp-add-menu" class="v5-rp-add-menu" role="menu" aria-label="Add panel tab"><button type="button" class="v5-ctx-item" role="menuitem" data-v5-rp-add-act="open-file"><span class="v5-rp-mi">${TAB_IC.file}<span>Open File…</span></span></button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-rp-add-act="new-browser"><span class="v5-rp-mi">${TAB_IC.browser}<span>New Browser Tab</span></span></button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-rp-add-act="inspect-subagent"><span class="v5-rp-mi">${TAB_IC.subagent}<span>Inspect Subagent</span></span></button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-rp-add-act="changes"><span class="v5-rp-mi">${TAB_IC.changes}<span>Project Changes</span></span></button></div>` : '';
  const addBtn = `<span class="v5-rp-add-wrap"><button type="button" class="v5-rp-add-btn${addMenuOpen ? ' on' : ''}" data-v5-rp-add="1" aria-haspopup="menu" aria-expanded="${Boolean(addMenuOpen)}" aria-label="Add panel tab" title="New panel tab">${TAB_IC.plus}</button>${addMenu}</span>`;
  return { html: `<div class="v5-rp-tabs-bar"><div class="v5-rp-tabs" role="tablist" aria-label="Inspector tabs">${tabHtml}</div>${addBtn}</div>`, activeTab: list.find(t => t.id === curId) || list[0] };
}
