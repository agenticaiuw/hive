// Dynamic right-sidebar tab state (Antigravity-style single empty New Tab launcher), per-scope persistence, and tab bar renderer.
import { fileTypeIconSvg, isSubOwnerWaiting, isSubWorking } from './calm-rail-v5-model.js';
import { parseFileLineTarget } from './trace-craft.js';

export const RP_TABS_KEY_PREFIX = 'hive.v5.rightPanelTabs.';
export const RP_VALID_KINDS = ['empty', 'files', 'file', 'changes', 'subagents', 'subagent', 'browser', 'terminal'];
const ico = (b, sz = 13, sw = 1.9) => `<svg width="${sz}" height="${sz}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const PLUS_IC = ico('<line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/>');

export const defaultRpTabs = () => [{ id: 'empty:1', kind: 'empty', title: 'New Tab', fullTitle: 'New Tab', closable: true }];
export const fileBaseName = p => parseFileLineTarget(p).path.split(/[\\/]/).filter(Boolean).pop() || 'File';
const shortHost = u => String(u || '').replace(/^https?:\/\/(?:www\.)?/i, '').replace(/\/$/, '').slice(0, 22) || 'Browser';
export const scopeStorageKey = scope => `${RP_TABS_KEY_PREFIX}${String(scope || '').trim().toLowerCase().replace(/[^a-z0-9._:-]+/g, '_') || 'global'}`;

export function normalizeRpTab(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const kind = String(raw.kind || '').trim(), id = String(raw.id || (kind === 'empty' ? 'empty:1' : kind)).trim();
  if (!RP_VALID_KINDS.includes(kind) || !id) return null;
  const path = kind === 'file' ? String(raw.path || '').trim() : '';
  const subId = kind === 'subagent' ? String(raw.subId || '').trim() : '';
  const url = kind === 'browser' ? String(raw.url || '').trim() : '';
  const def = { empty: 'New Tab', files: 'Files', changes: 'Changes', subagents: 'Subagents', terminal: 'Terminal', browser: url ? shortHost(url) : 'Browser', file: fileBaseName(path), subagent: 'Subagent' }[kind];
  const title = String(raw.title || def).trim() || def;
  return { id, kind, title, fullTitle: String(raw.fullTitle || path || url || title).trim(), closable: true, ...(path ? { path } : {}), ...(subId ? { subId } : {}), ...(url ? { url } : {}) };
}

export function loadPersistedRpTabs(scope, fallbackTab = '') {
  try {
    const raw = globalThis.localStorage?.getItem?.(scopeStorageKey(scope));
    if (raw) {
      const p = JSON.parse(raw), seen = new Set();
      const ded = (Array.isArray(p?.tabs) ? p.tabs : []).map(normalizeRpTab).filter(t => t && !seen.has(t.id) && (seen.add(t.id), true));
      if (ded.length) return { tabs: ded, activeTabId: ded.some(t => t.id === p?.activeTabId) ? p.activeTabId : ded[0].id };
    }
  } catch {}
  if (fallbackTab && fallbackTab !== 'empty' && ['files', 'changes', 'subagents', 'browser', 'terminal'].includes(fallbackTab)) {
    const t = normalizeRpTab({ id: fallbackTab, kind: fallbackTab, closable: true });
    return { tabs: [t], activeTabId: t.id };
  }
  const tabs = defaultRpTabs();
  return { tabs, activeTabId: tabs[0].id };
}

export function savePersistedRpTabs(scope, tabs, activeTabId) {
  try {
    const compact = (tabs || []).map(t => ({ id: t.id, kind: t.kind, title: t.title, closable: true, ...(t.path ? { path: t.path } : {}), ...(t.subId ? { subId: t.subId } : {}), ...(t.url ? { url: t.url } : {}) }));
    globalThis.localStorage?.setItem?.(scopeStorageKey(scope), JSON.stringify({ tabs: compact, activeTabId }));
  } catch {}
}

export function createDynamicTabsState(initialScope = 'global', initialTab = '') {
  let scope = String(initialScope || 'global').trim() || 'global', browserSeq = 1, emptySeq = 1, termSeq = 1;
  let { tabs, activeTabId } = loadPersistedRpTabs(scope, initialTab);
  const fileStates = new Map(), browserStates = new Map(), terminalStates = new Map();
  const mkFile = (path = '', line = null, lineEnd = null, viewMode = 'file', inlineDiff = '') => ({ path, project: '', loading: false, error: '', data: null, mode: line ? 'raw' : 'rendered', viewMode: viewMode === 'diff' ? 'diff' : 'file', diff: String(inlineDiff || ''), diffLoading: false, diffLoaded: Boolean(inlineDiff), copied: false, findOpen: false, findQuery: '', targetLine: line || null, targetLineEnd: lineEnd || null, jumpSeq: line ? 1 : 0, seq: 0 });
  const mkBrowser = (url = '') => ({ url, draftUrl: url, pickMode: false, history: url ? [url] : [], historyIdx: url ? 0 : -1, reloadSeq: 0, links: { saved: [], discovered: [] }, linksLoading: false, consoleErrors: [] });
  const mkTerminal = () => ({ cmdDraft: '', running: false, entries: [], cwd: '' });
  const hydrate = () => {
    for (const t of tabs) {
      if (t.kind === 'file' && !fileStates.has(t.id)) fileStates.set(t.id, mkFile(t.path));
      if (t.kind === 'browser' && !browserStates.has(t.id)) browserStates.set(t.id, mkBrowser(t.url));
      if (t.kind === 'terminal' && !terminalStates.has(t.id)) terminalStates.set(t.id, mkTerminal());
      const em = String(t.id).match(/^empty:(\d+)$/); if (em) emptySeq = Math.max(emptySeq, Number(em[1]));
      const bm = String(t.id).match(/^browser-(\d+)$/); if (bm) browserSeq = Math.max(browserSeq, Number(bm[1]));
      const tm = String(t.id).match(/^terminal-(\d+)$/); if (tm) termSeq = Math.max(termSeq, Number(tm[1]));
    }
  };
  hydrate();
  const persist = () => savePersistedRpTabs(scope, tabs, activeTabId);
  const getActiveTab = () => tabs.find(t => t.id === activeTabId) || tabs[0] || null;

  const buildSpecTab = (spec = {}, excludeId = '') => {
    const kind = String(spec.kind || '').trim();
    if (!RP_VALID_KINDS.includes(kind)) return null;
    if (kind === 'empty') { let id = `empty:${++emptySeq}`; while (tabs.some(t => t.id === id && t.id !== excludeId)) id = `empty:${++emptySeq}`; return { tab: normalizeRpTab({ id, kind: 'empty', title: 'New Tab', closable: true }), reuse: null }; }
    if (['files', 'changes', 'subagents'].includes(kind)) { const ex = tabs.find(t => t.kind === kind && t.id !== excludeId); return ex ? { tab: ex, reuse: ex } : { tab: normalizeRpTab({ id: kind, kind, closable: true }), reuse: null }; }
    if (kind === 'file') {
      const parsed = parseFileLineTarget(spec.path || ''), cleanPath = parsed.path, line = Number(spec.line || parsed.line || 0) || null, lineEnd = Number(spec.lineEnd || parsed.lineEnd || 0) || null, vMode = spec.viewMode === 'diff' ? 'diff' : 'file', inlDiff = String(spec.inlineDiff || spec.diff || '');
      if (!cleanPath) return buildSpecTab({ kind: 'files' }, excludeId);
      const id = `file:${cleanPath}`, ex = tabs.find(t => t.id === id && t.id !== excludeId);
      if (ex) { if (spec.title) ex.title = spec.title; const st = fileStates.get(id) || (fileStates.set(id, mkFile(cleanPath, line, lineEnd, vMode, inlDiff)), fileStates.get(id)); if (spec.viewMode) st.viewMode = vMode; if (inlDiff) { st.diff = inlDiff; st.diffLoaded = true; st.diffLoading = false; } if (line) { st.targetLine = line; st.targetLineEnd = lineEnd; st.mode = 'raw'; st.jumpSeq = (st.jumpSeq || 0) + 1; } return { tab: ex, reuse: ex }; }
      const tab = normalizeRpTab({ id, kind: 'file', path: cleanPath, title: spec.title || fileBaseName(cleanPath), fullTitle: cleanPath, closable: true });
      fileStates.set(id, mkFile(cleanPath, line, lineEnd, vMode, inlDiff)); return { tab, reuse: null };
    }
    if (kind === 'subagent') {
      const subId = String(spec.subId || '').trim(); if (!subId) return buildSpecTab({ kind: 'subagents' }, excludeId);
      const id = `subagent:${subId}`, ex = tabs.find(t => t.id === id && t.id !== excludeId);
      if (ex) { if (spec.title) ex.title = spec.title; return { tab: ex, reuse: ex }; }
      return { tab: normalizeRpTab({ id, kind: 'subagent', subId, title: spec.title || 'Subagent', fullTitle: spec.title || subId, closable: true }), reuse: null };
    }
    const isTerm = kind === 'terminal', stMap = isTerm ? terminalStates : browserStates;
    if (!spec.forceNew) { const ex = tabs.find(t => t.kind === kind && t.id !== excludeId); if (ex) { if (!stMap.has(ex.id)) stMap.set(ex.id, isTerm ? mkTerminal() : mkBrowser(ex.url)); return { tab: ex, reuse: ex }; } }
    let id = tabs.some(t => t.id === kind && t.id !== excludeId) ? `${kind}-${isTerm ? ++termSeq : ++browserSeq}` : kind;
    while (tabs.some(t => t.id === id && t.id !== excludeId)) id = `${kind}-${isTerm ? ++termSeq : ++browserSeq}`;
    const url = isTerm ? '' : String(spec.url || '').trim(), tab = normalizeRpTab({ id, kind, ...(url ? { url } : {}), title: spec.title || (isTerm ? 'Terminal' : (url ? shortHost(url) : 'Browser')), closable: true });
    stMap.set(id, isTerm ? mkTerminal() : mkBrowser(url)); return { tab, reuse: null };
  };
  const openEmptyTab = () => { const ex = tabs.find(t => t.kind === 'empty'); if (ex) { activeTabId = ex.id; persist(); return ex; } const built = buildSpecTab({ kind: 'empty' }); tabs = [...tabs, built.tab]; activeTabId = built.tab.id; persist(); return built.tab; };
  const replaceTab = (tabId, spec = {}) => {
    const idx = tabs.findIndex(t => t.id === tabId); if (idx < 0) return addTab(spec);
    const built = buildSpecTab(spec, tabId); if (!built) return null;
    fileStates.delete(tabId); browserStates.delete(tabId); terminalStates.delete(tabId);
    if (built.reuse) { tabs = tabs.filter(t => t.id !== tabId); activeTabId = built.reuse.id; persist(); return built.reuse; }
    const next = [...tabs]; next[idx] = built.tab; tabs = next; activeTabId = built.tab.id; persist(); return built.tab;
  };
  const addTab = (spec = {}) => {
    const kind = String(spec.kind || '').trim(); if (!RP_VALID_KINDS.includes(kind)) return null;
    if (kind === 'empty') return openEmptyTab();
    const cur = getActiveTab(); if (cur?.kind === 'empty' && !spec.keepEmpty) return replaceTab(cur.id, spec);
    const built = buildSpecTab(spec); if (!built) return null;
    if (built.reuse) { activeTabId = built.reuse.id; persist(); return built.reuse; }
    tabs = [...tabs, built.tab]; activeTabId = built.tab.id; persist(); return built.tab;
  };
  const closeTab = tabId => {
    const idx = tabs.findIndex(t => t.id === tabId); if (idx < 0) return false;
    const removed = tabs[idx]; tabs = tabs.filter(t => t.id !== tabId); fileStates.delete(tabId); browserStates.delete(tabId); terminalStates.delete(tabId);
    if (!tabs.length) tabs = defaultRpTabs();
    if (activeTabId === removed.id) activeTabId = (tabs[Math.max(0, idx - 1)] || tabs[0]).id;
    persist(); return true;
  };
  const activateTab = tabId => { const hit = tabs.find(t => t.id === tabId); if (!hit) return false; activeTabId = hit.id; persist(); return true; };
  const switchScope = nextScope => { const n = String(nextScope || 'global').trim() || 'global'; if (n === scope) return false; persist(); scope = n; const l = loadPersistedRpTabs(scope, ''); tabs = l.tabs; activeTabId = l.activeTabId; hydrate(); return true; };
  const updateTabMeta = (tabId, patch = {}) => { const t = tabs.find(x => x.id === tabId); if (!t) return; if (patch.title) t.title = String(patch.title).trim(); if (patch.fullTitle) t.fullTitle = String(patch.fullTitle).trim(); if (patch.url !== undefined) { t.url = String(patch.url || '').trim(); if (t.kind === 'browser' && t.url && !patch.title) t.title = shortHost(t.url); } persist(); };
  return {
    getScope: () => scope, getTabs: () => tabs.map(t => ({ ...t })), getActiveTabId: () => activeTabId, getActiveTab,
    isAddMenuOpen: () => false, setAddMenuOpen: () => {},
    getFileState: id => (fileStates.has(id) ? fileStates.get(id) : (fileStates.set(id, mkFile(tabs.find(t => t.id === id)?.path)), fileStates.get(id))),
    getBrowserState: id => (browserStates.has(id) ? browserStates.get(id) : (browserStates.set(id, mkBrowser(tabs.find(t => t.id === id)?.url)), browserStates.get(id))),
    getTerminalState: id => (terminalStates.has(id) ? terminalStates.get(id) : (terminalStates.set(id, mkTerminal()), terminalStates.get(id))),
    openEmptyTab, replaceTab, addTab, closeTab, activateTab, switchScope, updateTabMeta, persist,
  };
}

export function renderDynamicRpTabBarHtml({ tabs = null, activeTabId = '', fallbackTab = '', subagents = [], changesState = {}, browserState = {}, browserStatesById = null, esc }) {
  let list = Array.isArray(tabs) && tabs.length ? tabs : null, curId = activeTabId || '';
  if (!list) {
    if (fallbackTab && fallbackTab !== 'empty' && RP_VALID_KINDS.includes(fallbackTab)) {
      list = [normalizeRpTab({ id: fallbackTab, kind: fallbackTab, url: fallbackTab === 'browser' ? (browserState?.url || '') : '', closable: true })];
      curId = list[0].id;
    } else {
      list = defaultRpTabs();
      curId = list[0].id;
    }
  } else if (!list.some(t => t.id === curId)) curId = list[0].id;
  const ownerWait = (subagents || []).filter(isSubOwnerWaiting).length;
  const runningCnt = (subagents || []).filter(isSubWorking).length;
  const changedCnt = Array.isArray(changesState?.files) ? changesState.files.length : 0;
  const tabHtml = list.map(t => {
    const isOn = t.id === curId;
    let label = t.title, lead = '';
    if (t.kind === 'subagents') {
      label = ownerWait > 0 ? `Subagents (${ownerWait} waiting)` : (runningCnt > 0 ? `Subagents (${runningCnt})` : 'Subagents');
      if (ownerWait > 0) lead = '<span class="v5-dot cobalt" aria-hidden="true"></span>';
    }
    else if (t.kind === 'changes') label = changedCnt > 0 ? `Changes (${changedCnt})` : 'Changes';
    else if (t.kind === 'file') lead = fileTypeIconSvg(t.path || t.title);
    else if (t.kind === 'browser') { const liveUrl = String((browserStatesById?.get?.(t.id) || (isOn ? browserState : null))?.url || t.url || '').trim(); if (liveUrl) lead = '<span class="v5-dot good" aria-hidden="true"></span>'; label = t.title || (liveUrl ? shortHost(liveUrl) : 'Browser'); }
    const btn = `<button type="button" class="v5-rp-tab${isOn ? ' on' : ''}" data-v5-rp-tab-id="${esc(t.id)}" data-v5-rptab="${esc(t.kind)}" role="tab" aria-selected="${isOn}" title="${esc(t.fullTitle || label)}">${lead}<span class="v5-rp-tab-lbl">${esc(label)}</span></button>`;
    return `<span class="v5-rp-tab-wrap${isOn ? ' on' : ''}" data-v5-rp-tab-wrap="${esc(t.id)}">${btn}<button type="button" class="v5-rp-tab-x" data-v5-rp-close-tab="${esc(t.id)}" aria-label="Close ${esc(label)}" title="Close tab">×</button></span>`;
  }).join('');
  const addBtn = `<span class="v5-rp-add-wrap"><button type="button" class="v5-rp-add-btn" data-v5-rp-add="1" aria-label="New tab" title="New tab">${PLUS_IC}</button></span>`;
  return { html: `<div class="v5-rp-tabs-bar"><div class="v5-rp-tabs" role="tablist" aria-label="Inspector tabs">${tabHtml}</div>${addBtn}</div>`, activeTab: list.find(t => t.id === curId) || list[0] };
}
