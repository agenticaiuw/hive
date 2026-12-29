// Browser node worker: registers browser_* tools, executes agent tool calls, and applies site rules on page load.
import { api, badgeAgentPage, conf, HIVE_FAVICON_HREF, joinLocal, joinTicket, reconnectLocal, unbadgeAgentPage } from './hive.js';

const str = (d) => ({ type: 'string', description: d }), num = (d) => ({ type: 'number', description: d });
const tool = (name, description, properties, required, extra) => ({ name, description, inputSchema: { type: 'object', properties, required }, ...extra });
const TAB = num('The tab id of a [Hive agent] tab you opened via browser_open (or shown as [Hive agent] in browser_tabs). Owner-opened tabs are refused.'), EL = num('The element number from browser_read.');
const TOOLS = [
  tool('browser_tabs', "The open tabs in the owner's browser: id, title, address, active state, and whether each is a [Hive agent] tab or an [owner tab]. Read-only.", {}, []),
  tool('browser_open', 'Load an address in a new background tab (tab=0), or reuse a background [Hive agent] tab you already opened; never navigates the owner\'s active or pre-existing tabs. Automatically marked as Hive-owned and auto-closed when your task finishes unless keep_open=true.', { url: str('The address.'), tab: num('Optional background [Hive agent] tab id you previously opened; 0 for a new background tab.'), keep_open: { type: 'boolean', description: 'Set true ONLY when the owner explicitly asked to keep the page open for them to view.' } }, ['url', 'tab']),
  tool('browser_read', "Read a [Hive agent] tab's title, text, and numbered links, buttons and fields (for browser_click and browser_type). Refuses owner-opened tabs; call browser_open(url, tab=0) first.", { tab: TAB }, ['tab']),
  tool('browser_click', 'Click element i of a [Hive agent] tab you opened.', { tab: TAB, i: EL }, ['tab', 'i']),
  tool('browser_type', 'Type into field i of a [Hive agent] tab you opened, replacing what it held; enter presses Enter after.', { tab: TAB, i: EL, text: str('What to type.'), enter: { type: 'boolean', description: 'Press Enter after.' } }, ['tab', 'i', 'text', 'enter']),
  tool('browser_js', "Run JavaScript in a [Hive agent] tab's page and get the value of its last expression (a promise is awaited).", { tab: TAB, code: str('JavaScript.') }, ['tab', 'code']),
  tool('browser_screenshot', 'See an already visible tab without switching tabs. For background tabs, use browser_read or browser_js.', { tab: num('The tab id (from browser_tabs or browser_open).') }, ['tab'], { lock: 'screen' }),
  tool('browser_verify', 'Verify a tab in one shot: attaches/reads runtime error & failed fetch hooks, evaluates DOM checks, and captures a screenshot.', {
    tab: num('Optional tab id; defaults to the active tab.'), wait_ms: num('Optional milliseconds to wait before reading errors and evaluating checks.'),
    checks: { type: 'array', description: 'Optional DOM assertions to evaluate.', items: { type: 'object', properties: { selector: str('CSS selector to query.'), text: str('Optional substring expected in matched element text.'), exists: { type: 'boolean', description: 'Set false to assert the selector matches nothing (default true).' } }, required: ['selector'] } },
  }, [], { lock: 'screen' }),
  tool('browser_close', 'Close a background [Hive agent] tab you opened. Refuses owner-opened or active tabs.', { tab: TAB }, ['tab']),
];
const NOTES = "The owner's own browser, signed in to their sites: browser_* tools. Only read, click, type, run JS on, or close [Hive agent] tabs you opened with browser_open(url, tab=0) — never pre-existing owner tabs. Tabs stay in the background; never call window.focus(), location.reload() on pages with unsaved state, or native OS dialogs/file pickers, and close tabs you open when done.";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const inTab = async (tab, func, args = []) => {
  const [r] = (await chrome.scripting.executeScript({ target: { tabId: tab }, func, args })) || [];
  if (r?.error) throw new Error(String(r.error?.message || r.error));
  return r?.result;
};
const withTimeout = (p, ms, label) => {
  let timer;
  const race = Promise.race([
    Promise.resolve(p),
    new Promise((_, rej) => { timer = setTimeout(() => rej(new Error(`${label} timed out after ${Math.round(ms / 1000)}s`)), ms); }),
  ]);
  return race.finally(() => { if (timer !== undefined && typeof clearTimeout === 'function') clearTimeout(timer); });
};

const LOAD_TIMEOUT_MS = 15_000, TAB_GET_TIMEOUT_MS = 3_000;
async function loaded(tab) {
  const deadline = Date.now() + LOAD_TIMEOUT_MS;
  let last = null;
  while (Date.now() < deadline) {
    let x;
    try { x = await withTimeout(chrome.tabs.get(tab), TAB_GET_TIMEOUT_MS, 'tabs.get'); } catch { break; }
    if (x) last = x;
    if (x?.status === 'complete' && !x.pendingUrl) return x;
    await sleep(250);
  }
  return (await withTimeout(chrome.tabs.get(tab), TAB_GET_TIMEOUT_MS, 'tabs.get').catch(() => null)) || last || { id: tab, title: '', url: '' };
}

async function runJs(tab, code) {
  // Never let agent scripts (including inside same-origin iframes) steal OS focus or pop native dialogs in background tabs.
  const runGuarded = async (c) => {
    const saved = [];
    if (!document.hasFocus()) {
      const wins = [window, ...Array.from(document.querySelectorAll('iframe'), (f) => { try { return f.contentWindow; } catch { return null; } }).filter(Boolean)];
      for (const w of wins) try {
        const ef = w.HTMLElement.prototype.focus;
        saved.push([w, w.focus, ef, w.alert, w.confirm, w.prompt]);
        w.focus = () => {}; w.alert = () => {}; w.confirm = () => false; w.prompt = () => null;
        w.HTMLElement.prototype.focus = function(o) { return ef.call(this, Object.assign({ preventScroll: true }, o || {})); };
      } catch {}
    }
    try { return { value: await (0, eval)(c) }; }
    catch (e) { return { error: String(e?.message || e) }; }
    finally { for (const [w, wf, ef, a, cf, p] of saved) try { w.focus = wf; w.HTMLElement.prototype.focus = ef; w.alert = a; w.confirm = cf; w.prompt = p; } catch {} }
  };
  try { await chrome.userScripts.getScripts(); } catch {
    const isSafari = /Safari/i.test(navigator.userAgent || '') && !/Chrome|Chromium|Edg/i.test(navigator.userAgent || '');
    const hint = isSafari ? 'Allow Hive in Safari Settings → Extensions' : 'Turn on "Allow user scripts" for Hive in chrome://extensions';
    const [r] = await chrome.scripting.executeScript({ target: { tabId: tab }, world: 'ISOLATED', func: runGuarded, args: [code] })
      .catch((e) => { throw new Error(`${e.message}. ${hint} to let it run here.`); });
    if (r?.error || r?.result?.error) throw new Error(String(r.error || r.result.error));
    if (!r?.result) throw new Error('The browser returned no JavaScript execution result.');
    return r.result.value;
  }
  const [r] = await chrome.userScripts.execute({ target: { tabId: tab }, js: [{ code: `return (${runGuarded})(${JSON.stringify(code)}).then(r => { if (r.error) throw new Error(r.error); return r.value; });` }], world: 'USER_SCRIPT' });
  if (r?.error) throw new Error(r.error);
  return r?.result;
}

async function verifyInPage(checks, waitMs) {
  const KEY = Symbol.for('hive.verify'), push = (arr, item) => { if (arr.length >= 50) arr.shift(); arr.push(item); };
  let state = globalThis[KEY];
  if (!state) {
    state = { console_errors: [], failed_requests: [] };
    try { Object.defineProperty(globalThis, KEY, { value: state, configurable: true }); } catch { globalThis[KEY] = state; }
    window.addEventListener('error', (e) => {
      if (e?.target && e.target !== window) { const url = e.target.src || e.target.href; if (url) push(state.failed_requests, { url: String(url).slice(0, 300), status: 0, error: `${(e.target.tagName || 'resource').toLowerCase()} load error` }); return; }
      push(state.console_errors, { type: 'error', message: String(e?.message || e?.error?.message || 'Script error').slice(0, 500), ...(e?.filename ? { source: `${e.filename}:${e.lineno || 0}` } : {}) });
    }, true);
    window.addEventListener('unhandledrejection', (e) => { const r = e?.reason; push(state.console_errors, { type: 'unhandledrejection', message: String(r?.message || r || 'Unhandled promise rejection').slice(0, 500) }); });
    if (typeof console !== 'undefined' && typeof console.error === 'function') {
      const origErr = console.error;
      try { console.error = function (...args) { try { push(state.console_errors, { type: 'console.error', message: args.map((a) => (a instanceof Error ? a.message || String(a) : typeof a === 'string' ? a : (() => { try { return JSON.stringify(a) ?? String(a); } catch { return String(a); } })())).join(' ').slice(0, 500) }); } catch {} return Reflect.apply(origErr, this, args); }; } catch {}
    }
    if (typeof globalThis.fetch === 'function') {
      const origFetch = globalThis.fetch;
      try {
        globalThis.fetch = function (...args) {
          const req = args[0], url = typeof req === 'string' ? req : (req && typeof req === 'object' && 'url' in req ? String(req.url) : String(req || ''));
          const method = String((args[1]?.method) || (req && typeof req === 'object' && req.method) || 'GET').toUpperCase();
          return Reflect.apply(origFetch, this, args).then(
            (res) => { try { if (res && !res.ok && res.status >= 400) push(state.failed_requests, { url: String(res.url || url).slice(0, 300), method, status: res.status, statusText: String(res.statusText || '') }); } catch {} return res; },
            (err) => { try { push(state.failed_requests, { url: url.slice(0, 300), method, status: 0, error: String(err?.message || err || 'Network error').slice(0, 200) }); } catch {} throw err; },
          );
        };
      } catch {}
    }
  }
  if (waitMs > 0) await new Promise((r) => setTimeout(r, waitMs));
  const txt = (el) => String((el.innerText ?? el.textContent ?? '') || ('value' in el && el.type !== 'password' ? el.value || '' : '')).trim().replace(/\s+/g, ' ');
  const dom_checks = (Array.isArray(checks) ? checks : []).map((chk) => {
    const selector = String(chk?.selector || ''); if (!selector) return { selector, ok: false, detail: 'missing selector' };
    let matches; try { matches = Array.from(document.querySelectorAll(selector)); } catch (e) { return { selector, ok: false, detail: `invalid selector: ${e?.message || e}` }; }
    const wantExists = chk.exists !== false, wantText = chk.text !== undefined && chk.text !== null ? String(chk.text) : null;
    if (!wantExists) {
      if (wantText !== null && wantText !== '') return matches.find((el) => txt(el).includes(wantText)) ? { selector, ok: false, detail: `expected absent with text ${JSON.stringify(wantText)}` } : { selector, ok: true, detail: 'absent' };
      return matches.length === 0 ? { selector, ok: true, detail: 'absent (0 matches)' } : { selector, ok: false, detail: `expected absent, found ${matches.length}` };
    }
    if (!matches.length) return { selector, ok: false, detail: 'not found' };
    if (wantText !== null) { const hit = matches.find((el) => txt(el).includes(wantText)), sample = txt(hit || matches[0]).slice(0, 120); return hit ? { selector, ok: true, detail: `matched (${sample})` } : { selector, ok: false, detail: `found ${matches.length}, text mismatch (got ${JSON.stringify(sample)})` }; }
    const sample = txt(matches[0]).slice(0, 120);
    return { selector, ok: true, detail: sample ? `found ${matches.length} (${sample})` : `found ${matches.length}` };
  });
  return { url: String(location.href || ''), title: String(document.title || ''), console_errors: state.console_errors.slice(), failed_requests: state.failed_requests.slice(), dom_checks };
}
async function captureVisible(t, required) {
  if (!t.active) { if (required) throw new Error('This tab is in the background. Use browser_read or browser_js; screenshots never switch the owner’s tabs.'); return null; }
  const w = await chrome.windows?.get?.(t.windowId).catch(() => null);
  if (w && w.state === 'fullscreen' && !w.focused) { if (required) throw new Error('This window is fullscreen in another Space. Use browser_read or browser_js so screenshots never switch the owner’s screen.'); return null; }
  return required ? chrome.tabs.captureVisibleTab(t.windowId, { format: 'jpeg', quality: 80 }) : (chrome.tabs.captureVisibleTab?.(t.windowId, { format: 'jpeg', quality: 80 }).catch(() => null) ?? null);
}

const agentTabs = new Map();
const hiveGroupIds = new Map(), groupLocks = new Map(), takenOverTabs = new Set(), lastMarkMeta = new Map();
const markLocks = new Map(), markPending = new Map(), markRetryTimers = new Map();
const IDLE_TAB_TTL_MS = 90_000, REAP_INTERVAL_MS = 10_000, REAP_GRACE_MS = 5_000, MAX_TABS_PER_TASK = 4, MARK_TIMEOUT_MS = 4_000;
const ACTIVE_TASK_STATUSES = new Set(['working', 'open']);
const taskPriority = (s) => (s === 'working' ? 0 : s === 'needs' ? 1 : s === 'open' ? 2 : 3);
let agentTabsLoaded = false, lastReapPoll = 0, reaping = false;
let hiveAgentWindowId = null, agentWindowLock = Promise.resolve(), creatingInAgentWindow = false;
const hasNativeTabGroups = () => typeof chrome.tabs?.group === 'function' && typeof chrome.tabGroups?.update === 'function';
const agentIconUrl = () => chrome.runtime?.getURL?.('agent-icon.png') || '';
const isSafariBrowser = () => /^safari-web-extension:/i.test(agentIconUrl())
  || (typeof navigator === 'object' && /Safari/i.test(navigator?.userAgent || '') && !/Chrome|Chromium|Edg|Firefox|OPR/i.test(navigator?.userAgent || ''));
const isIosBrowser = () => typeof navigator === 'object' && /iPhone|iPad|iPod/i.test(navigator?.userAgent || '');
const shouldUseDedicatedAgentWindow = () => isSafariBrowser() && !isIosBrowser() && !hasNativeTabGroups() && typeof chrome.windows?.create === 'function';
const raceTimeout = (p, ms) => {
  const prom = Promise.resolve(p);
  if (typeof setTimeout !== 'function' || !(ms > 0)) return prom;
  let t;
  return Promise.race([prom, new Promise((_, rej) => { t = setTimeout(() => rej(new Error('timeout')), ms); })])
    .finally(() => { if (t !== undefined && typeof clearTimeout === 'function') clearTimeout(t); });
};
const clearMarkRetry = (id) => {
  const t = markRetryTimers.get(id);
  if (t !== undefined) { markRetryTimers.delete(id); if (typeof clearTimeout === 'function') clearTimeout(t); }
};
const isHiveFaviconUrl = (u) => typeof u === 'string' && (
  u === HIVE_FAVICON_HREF
  || (u.startsWith('data:image/svg+xml') && u.includes('%235b9bf8'))
  || /^(?:chrome|safari-web|moz)-extension:\/\/[^/]+\/agent-icon\.png(?:[?#].*)?$/i.test(u)
  || (Boolean(agentIconUrl()) && u === agentIconUrl())
);
const cleanLabel = (v) => String(v || 'Hive Agent').trim().slice(0, 36) || 'Hive Agent';
const urlOrigin = (u) => String(u || '').match(/^([a-z][a-z0-9+.-]*:\/\/[^/?#]+)/i)?.[1]?.toLowerCase() || '';
const normalizeDedupUrl = (raw) => {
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
const labelPrefix = (lbl) => String(lbl || '').replace(/…|\.\.\.$/, '').trim().toLowerCase();
const taskMatchesLabel = (t, lbl) => { const p = labelPrefix(lbl), ttl = String(t?.title || '').trim().toLowerCase(); return Boolean(p && ttl && (ttl.startsWith(p) || p.startsWith(ttl))); };
const normAgentTab = (v, now = Date.now()) => (v && typeof v === 'object'
  ? { label: cleanLabel(v.label), taskId: Number(v.taskId) || 0, agentId: Number(v.agentId) || 0, windowId: Number(v.windowId) || 0, url: typeof v.url === 'string' ? v.url : '', createdAt: v.createdAt !== undefined && v.createdAt !== null ? Number(v.createdAt) || 0 : now, lastUsedAt: v.lastUsedAt !== undefined && v.lastUsedAt !== null ? Number(v.lastUsedAt) || 0 : (v.createdAt !== undefined && v.createdAt !== null ? Number(v.createdAt) || 0 : now), keepOpen: Boolean(v.keepOpen), takenOver: Boolean(v.takenOver), grouped: Boolean(v.grouped && hasNativeTabGroups()) }
  : { label: cleanLabel(v), taskId: 0, agentId: 0, windowId: 0, url: '', createdAt: now, lastUsedAt: now, keepOpen: false, takenOver: false, grouped: false });
const isActiveAgentTab = (id) => { const tid = Number(id), m = agentTabs.get(tid); return Boolean(tid && !takenOverTabs.has(tid) && m && !m.takenOver); };
async function isOwnerActiveTab(cur) {
  if (!cur?.active) return false;
  if (hiveAgentWindowId != null && cur.windowId === hiveAgentWindowId && isActiveAgentTab(cur.id)) {
    const w = await chrome.windows?.get?.(cur.windowId)?.catch?.(() => null);
    return Boolean(w?.focused);
  }
  return true;
}
const dropAgentTab = (id) => {
  lastMarkMeta.delete(id);
  clearMarkRetry(id);
  if (!agentTabs.delete(id)) return false;
  if (![...agentTabs.values()].some((m) => !m.takenOver)) {
    hiveGroupIds.clear();
    hiveAgentWindowId = null;
  }
  return true;
};
const syncAgentBadge = () => {
  let n = 0; for (const m of agentTabs.values()) if (!m.takenOver) n++;
  chrome.action?.setBadgeText?.({ text: n ? String(n) : '' })?.catch?.(() => {});
  if (n) chrome.action?.setBadgeBackgroundColor?.({ color: '#5b9bf8' })?.catch?.(() => {});
};
const syncAgentTabs = () => {
  syncAgentBadge();
  const payload = { hiveAgentTabs: [...agentTabs.entries()] };
  if (hiveAgentWindowId != null || shouldUseDedicatedAgentWindow()) payload.hiveAgentWindowId = hiveAgentWindowId;
  chrome.storage?.session?.set?.(payload)?.catch?.(() => {});
  chrome.storage?.local?.set?.(payload)?.catch?.(() => {});
};
const readStoreKey = async (key) => {
  const sv = (await chrome.storage?.session?.get?.(key)?.catch?.(() => null))?.[key];
  return sv !== undefined && (!Array.isArray(sv) || sv.length) ? sv : (await chrome.storage?.local?.get?.(key)?.catch?.(() => null))?.[key];
};
const loadAgentTabs = async () => {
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
const trackAgentTab = (tabId, patch = {}) => {
  if (!tabId) return null;
  const now = Date.now(), prev = agentTabs.get(tabId);
  const meta = { label: patch.label ? cleanLabel(patch.label) : (prev?.label || 'Hive Agent'), taskId: Number(patch.taskId) || prev?.taskId || 0, agentId: Number(patch.agentId) || prev?.agentId || 0, windowId: Number(patch.windowId) || prev?.windowId || 0, url: patch.url ? String(patch.url) : (prev?.url || ''), createdAt: prev?.createdAt || now, lastUsedAt: now, keepOpen: patch.keepOpen !== undefined ? Boolean(patch.keepOpen) : Boolean(prev?.keepOpen), takenOver: patch.takenOver !== undefined ? Boolean(patch.takenOver) : Boolean(prev?.takenOver), grouped: patch.grouped !== undefined ? Boolean(patch.grouped) : Boolean(prev?.grouped) };
  agentTabs.set(tabId, meta); syncAgentTabs(); return meta;
};
const touchAgentTab = (tabId, taskId = 0, agentId = 0) => {
  const m = agentTabs.get(Number(tabId)); if (!m || m.takenOver) return;
  m.lastUsedAt = Date.now(); if (Number(taskId) > 0 && !m.taskId) m.taskId = Number(taskId); if (Number(agentId) > 0 && !m.agentId) m.agentId = Number(agentId); syncAgentTabs();
};
async function ensureHiveTabGroup(tabId, windowId) {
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
async function moveAdjacentToAgentTabs(tabId, windowId) {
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
async function createDedicatedSafariTab(url, metaPatch = null) {
  const runLocked = agentWindowLock.catch(() => {}).then(async () => {
    let tab = null, wid = null;
    creatingInAgentWindow = true;
    try {
      if (hiveAgentWindowId != null) {
        const win = await chrome.windows?.get?.(hiveAgentWindowId)?.catch?.(() => null);
        const wTabs = win && typeof chrome.tabs?.query === 'function'
          ? await chrome.tabs.query({ windowId: hiveAgentWindowId }).catch(() => null)
          : null;
        const pureAgentWin = Boolean(win && Array.isArray(wTabs) && wTabs.length > 0 && wTabs.every((t) => isActiveAgentTab(t.id)));
        if (pureAgentWin) {
          tab = await chrome.tabs.create({ url, active: false, windowId: hiveAgentWindowId }).catch(() => null);
          wid = tab?.windowId ?? hiveAgentWindowId;
        } else {
          hiveAgentWindowId = null;
        }
      }
      if (!tab?.id) {
        // On macOS Safari, chrome.windows.create({ focused: false }) ignores focused:false at the AppKit layer
        // and switches Space/focus to Safari. Whenever any normal Safari window already exists, open a background
        // tab (active: false) inside it — preferring a window already holding a Hive agent tab, else a non-focused window.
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
              hiveAgentWindowId = pure ? wid : null;
            }
          }
        } else {
          // Zero normal Safari windows exist: macOS Safari OS limitation requires creating one window.
          let win = await chrome.windows.create({ url, focused: false }).catch(() => null);
          if (!win?.id) win = await chrome.windows.create({ url }).catch(() => null);
          if (win?.id != null) {
            wid = win.id;
            tab = Array.isArray(win.tabs) ? win.tabs[0] : null;
            if (!tab?.id && typeof chrome.tabs?.query === 'function') {
              const q = await chrome.tabs.query({ windowId: wid }).catch(() => []);
              tab = q?.[0] || null;
            }
            if (tab?.id) hiveAgentWindowId = wid;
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
    } finally {
      creatingInAgentWindow = false;
    }
  });
  agentWindowLock = runLocked.catch(() => {});
  return runLocked;
}
async function createBackgroundTab(url, metaPatch = null) {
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
async function requireAgentTab(tabId, toolName, { taskId = 0, agentId = 0, ensureGroup = true } = {}) {
  await loadAgentTabs();
  const id = Number(tabId);
  if (!isActiveAgentTab(id)) {
    throw new Error(`Refused to run ${toolName} on tab ${Number.isFinite(id) && id ? id : tabId}: that tab was opened by the owner, not by an agent. Call browser_open(url, tab=0) to open a new background tab, or reuse a [Hive agent] tab you already opened.`);
  }
  touchAgentTab(id, taskId, agentId);
  if (ensureGroup && hasNativeTabGroups()) {
    const m = agentTabs.get(id);
    const gid = await ensureHiveTabGroup(id);
    if (gid != null && m && !m.grouped) { m.grouped = true; syncAgentTabs(); }
  }
  return id;
}
chrome.tabs?.onRemoved?.addListener?.((id) => {
  takenOverTabs.delete(id);
  if (dropAgentTab(id)) syncAgentTabs();
});
chrome.windows?.onRemoved?.addListener?.((wid) => {
  hiveGroupIds.delete(wid);
  if (hiveAgentWindowId != null && wid === hiveAgentWindowId) { hiveAgentWindowId = null; syncAgentTabs(); }
});
chrome.tabGroups?.onRemoved?.addListener?.((g) => { for (const [wid, gid] of [...hiveGroupIds.entries()]) if (gid === g?.id) hiveGroupIds.delete(wid); });
chrome.tabs?.onCreated?.addListener?.(async (t) => {
  if (!t?.id || isActiveAgentTab(t.id)) return;
  await loadAgentTabs();
  if (isActiveAgentTab(t.id)) return;
  let p = t.openerTabId ? agentTabs.get(t.openerTabId) : null;
  if ((!p || p.takenOver) && !creatingInAgentWindow && hiveAgentWindowId != null && t.windowId === hiveAgentWindowId && !t.active && /^https?:/i.test(t.pendingUrl || t.url || '')) {
    for (const [id, m] of agentTabs.entries()) {
      if (isActiveAgentTab(id) && m.windowId === hiveAgentWindowId) { p = m; break; }
    }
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
  const m = agentTabs.get(id);
  const statusHit = ch?.status === 'loading' || ch?.status === 'complete';
  const urlHit = typeof ch?.url === 'string' && ch.url !== '';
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
  if (ok) {
    lastMarkMeta.set(id, {
      at: Date.now(),
      fav: favHit ? ch.favIconUrl : (ch?.status === 'complete' ? '' : (prev?.fav || '')),
      title: titleHit ? ch.title : (ch?.status === 'complete' ? '' : (prev?.title || '')),
    });
  } else {
    lastMarkMeta.delete(id);
  }
});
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
  const meta = agentTabs.get(Number(tabId));
  const lbl = cleanLabel(label || meta?.label);
  let grouped = Boolean(opts.grouped && hasNativeTabGroups());
  if (hasNativeTabGroups() && !opts.skipGroup) grouped = (await ensureHiveTabGroup(tabId, opts.windowId)) != null;
  if (!isActiveAgentTab(tabId)) return false;
  if (meta && meta.grouped !== grouped) { meta.grouped = grouped; syncAgentTabs(); }
  const skipFavicon = isSafariBrowser();
  const extIconUrl = skipFavicon ? '' : agentIconUrl();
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
function markAgentTab(tabId, label, opts = {}) {
  const id = Number(tabId);
  if (!isActiveAgentTab(id)) return Promise.resolve(false);
  if (markLocks.has(id)) {
    markPending.set(id, { label, opts });
    return markLocks.get(id).catch(() => false);
  }
  const task = (async () => {
    let ok = await runMarkAgentTab(id, label, opts);
    while (markPending.has(id) && isActiveAgentTab(id)) {
      const next = markPending.get(id);
      markPending.delete(id);
      ok = (await runMarkAgentTab(id, next.label, next.opts)) || ok;
    }
    return ok;
  })();
  markLocks.set(id, task);
  task.finally(() => { if (markLocks.get(id) === task) markLocks.delete(id); });
  return task;
}
async function releaseAgentTab(tabId, { markTakenOver = true } = {}) {
  await loadAgentTabs(); const id = Number(tabId); if (!id) return false;
  lastMarkMeta.delete(id);
  clearMarkRetry(id);
  if (markTakenOver) takenOverTabs.add(id);
  const m = agentTabs.get(id);
  const tabWinId = m?.windowId || (hiveAgentWindowId != null ? (await chrome.tabs?.get?.(id)?.catch?.(() => null))?.windowId || 0 : 0);
  if (markTakenOver && hiveAgentWindowId != null && tabWinId === hiveAgentWindowId) hiveAgentWindowId = null;
  if (m) {
    if (markTakenOver) m.takenOver = true;
    if (![...agentTabs.values()].some((x) => !x.takenOver)) { hiveGroupIds.clear(); hiveAgentWindowId = null; }
    syncAgentTabs();
  }
  await chrome.tabs?.ungroup?.([id])?.catch?.(() => {});
  if (chrome.scripting?.executeScript) await raceTimeout(chrome.scripting.executeScript({ target: { tabId: id }, func: unbadgeAgentPage }), MARK_TIMEOUT_MS).catch(() => {});
  return Boolean(m);
}
const takeoverAgentTab = (tabId) => releaseAgentTab(tabId, { markTakenOver: true });
async function closeAgentTabByUser(tabId) {
  await loadAgentTabs(); const id = Number(tabId); if (!id) return false;
  await chrome.tabs.remove(id).catch(() => {});
  if (dropAgentTab(id)) syncAgentTabs();
  return true;
}
async function closeAllAgentTabs({ taskId = 0, includeKeepOpen = false } = {}) {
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
async function findSameUrlAgentTab(url) {
  const want = normalizeDedupUrl(url);
  if (!want) return null;
  for (const [id, meta] of [...agentTabs.entries()]) {
    if (!isActiveAgentTab(id)) continue;
    const cur = await chrome.tabs.get(id).catch(() => null);
    if (!cur) { dropAgentTab(id); syncAgentTabs(); continue; }
    if (await isOwnerActiveTab(cur)) continue;
    if (normalizeDedupUrl(cur.url) === want || (!cur.url && normalizeDedupUrl(meta.url) === want)) return cur;
  }
  return null;
}
async function findReusableTab(url, label, taskId, agentId = 0) {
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
async function rebadgeActiveAgentTabs() {
  await loadAgentTabs();
  const tasks = [];
  for (const [id, meta] of [...agentTabs.entries()]) {
    if (meta.takenOver) continue;
    tasks.push(markAgentTab(id, meta.label || 'Hive Agent', { windowId: meta.windowId, grouped: meta.grouped }).catch(() => false));
  }
  return Promise.all(tasks);
}
async function readTabHiveMarker(tabId) {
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
async function detectOrphanedAgentTabs() {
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
    const isLegacyOrphan = title.startsWith('[Hive] ');
    const isAgentWinOrphan = hiveAgentWindowId != null && t.windowId === hiveAgentWindowId && title.startsWith('● ');
    const urlStaleHit = Boolean(nu && staleEntries.some(([, m]) => normalizeDedupUrl(m.url) === nu));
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
    } else if (marker?.owned) {
      agentTabs.set(t.id, normAgentTab({ label: marker.label || 'Orphaned', taskId: marker.taskId || 0, agentId: marker.agentId || 0, windowId: t.windowId, url: tabUrl, createdAt: marker.openedAt || 0, lastUsedAt: marker.openedAt || 0, keepOpen: Boolean(marker.keepOpen) }, 0));
    } else {
      agentTabs.set(t.id, normAgentTab({ label: 'Orphaned', windowId: t.windowId, url: tabUrl, createdAt: 0, lastUsedAt: 0 }, 0));
    }
    found.push(t.id); dirty = true;
  }
  if (dirty) syncAgentTabs();
  return found;
}
async function reapAgentTabs(c, { now = Date.now(), force = false, fetchWorking } = {}) {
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
      const lastTouch = Math.max(meta.lastUsedAt || 0, meta.createdAt || 0);
      const withinGrace = now - lastTouch < REAP_GRACE_MS;
      let taskDone = false;
      if (active) {
        const byTask = meta.taskId > 0 ? active.find((t) => Number(t?.id) === meta.taskId) : null;
        const byAgent = meta.agentId > 0 ? pickActiveForAgent(meta.agentId) : null;
        if (byTask) {
          const aid = Number(byTask.agent_id ?? byTask.agentId) || 0;
          if (aid > 0 && !meta.agentId) { meta.agentId = aid; dirty = true; }
        } else if (byAgent) {
          if (Number(byAgent.id) > 0 && meta.taskId !== Number(byAgent.id)) { meta.taskId = Number(byAgent.id); dirty = true; }
        } else if (meta.taskId > 0) {
          taskDone = true;
        } else if (meta.label && meta.label !== 'Hive Agent' && meta.label !== 'Orphaned') {
          const hit = active.find((t) => taskMatchesLabel(t, meta.label));
          if (hit?.id) {
            meta.taskId = Number(hit.id);
            const aid = Number(hit.agent_id ?? hit.agentId) || 0;
            if (aid > 0 && !meta.agentId) meta.agentId = aid;
            dirty = true;
          } else if (!meta.agentId) taskDone = true;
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
const isLocalhostUrl = (raw) => /^https?:\/\/(?:localhost|127\.0\.0\.1|\[::1\]|[a-z0-9-]+(?:\.[a-z0-9-]+)*\.localhost)(?::\d+)?(?:[/?#]|$)/i.test(String(raw || '').trim());
const checkBrowserJsUploadGuard = (tabUrl, code) => {
  if (isLocalhostUrl(tabUrl)) return null;
  const src = String(code || '');
  if (/\bhttps?:\/\/(?:localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?![a-z0-9.-])/i.test(src)) return 'Refused to run browser_js on a non-localhost tab referencing localhost/127.0.0.1/[::1]: cross-origin localhost bridge access is blocked.';
  if (/\bfile:\/\//i.test(src)) return 'Refused to run browser_js on a non-localhost tab referencing file://: local filesystem access is blocked.';
  if (/\bshowOpenFilePicker\b/.test(src)) return 'Refused to run browser_js referencing showOpenFilePicker: OS file pickers are blocked on non-localhost tabs.';
  if (/(?:input\s*\[\s*type\s*=\s*["']?file["']?\s*\]|\.type\s*=\s*["']file["']|setAttribute\s*\(\s*["']type["']\s*,\s*["']file["']\s*\))/i.test(src) && /(?:\.click\s*\(|\[\s*["']click["']\s*\]\s*\(|new\s+MouseEvent\s*\(\s*["']click["'])/i.test(src)) return 'Refused to run browser_js invoking .click() on input[type=file]: OS file pickers are blocked on non-localhost tabs.';
  return null;
};
const RUN = {
  browser_tabs: async () => {
    await detectOrphanedAgentTabs();
    return (await chrome.tabs.query({})).map((t) => {
      const tag = isActiveAgentTab(t.id) ? ` [Hive agent: ${agentTabs.get(t.id).label}]` : ' [owner tab — open a new tab with browser_open(tab=0)]';
      return `${t.id}${t.active ? ' (front)' : ''}${tag}: ${t.title} — ${t.url}`;
    }).join('\n');
  },
  browser_open: async ({ url, tab, keep_open, _owner_label, _task_id, task_id, taskId, _agent_id, agent_id, agentId }) => {
    await detectOrphanedAgentTabs();
    const label = cleanLabel(_owner_label), tid = Number(_task_id || task_id || taskId || 0) || 0, aid = Number(_agent_id || agent_id || agentId || 0) || 0, keepOpen = Boolean(keep_open), reqTab = Number(tab) || 0;
    let openWinId, openGrouped = false;
    const bgCreate = async () => {
      const res = await createBackgroundTab(url, { label, taskId: tid, agentId: aid, keepOpen });
      openWinId = res.windowId; openGrouped = res.grouped;
      return res.tab;
    };
    let t;
    const wantNorm = normalizeDedupUrl(url);
    const reuseSameUrl = async (cur) => {
      const prevMeta = agentTabs.get(cur.id);
      openWinId = cur.windowId; openGrouped = Boolean(prevMeta?.grouped);
      const curHash = String(cur.url || '').match(/#.*$/)?.[0] || '', wantHash = String(url || '').match(/#.*$/)?.[0] || '';
      const alreadyThere = Boolean(wantNorm) && normalizeDedupUrl(cur.url) === wantNorm && (!wantHash || wantHash === curHash) && cur.status !== 'loading';
      t = alreadyThere ? cur : await chrome.tabs.update(cur.id, { url, active: false });
      const keepOwner = Boolean(prevMeta && ((prevMeta.agentId > 0 && aid > 0 && prevMeta.agentId !== aid) || (prevMeta.taskId > 0 && tid > 0 && prevMeta.taskId !== tid)));
      trackAgentTab(cur.id, {
        label: keepOwner ? prevMeta.label : label,
        taskId: keepOwner ? prevMeta.taskId : tid,
        agentId: keepOwner ? prevMeta.agentId : aid,
        url,
        keepOpen: keepOpen || prevMeta?.keepOpen,
        windowId: openWinId,
      });
      markAgentTab(cur.id, keepOwner ? prevMeta.label : label, { windowId: openWinId, grouped: openGrouped, skipGroup: true }).catch(() => {});
    };
    if (reqTab) {
      try {
        const cur = await chrome.tabs.get(reqTab).catch(() => null);
        // Never navigate the owner's active tab, taken-over tab, or unowned tab; open a fresh background tab instead.
        if (cur && !(await isOwnerActiveTab(cur)) && isActiveAgentTab(reqTab)) {
          if (wantNorm && normalizeDedupUrl(cur.url) === wantNorm && cur.status !== 'loading') {
            await reuseSameUrl(cur);
          } else {
            t = await chrome.tabs.update(reqTab, { url, active: false });
            openWinId = cur.windowId; openGrouped = Boolean(agentTabs.get(reqTab)?.grouped);
            trackAgentTab(reqTab, { label, taskId: tid, agentId: aid, url, keepOpen: keepOpen || agentTabs.get(reqTab)?.keepOpen, windowId: openWinId });
            markAgentTab(reqTab, label, { windowId: openWinId, grouped: openGrouped, skipGroup: true }).catch(() => {});
          }
        } else {
          const dup = await findSameUrlAgentTab(url);
          if (dup) await reuseSameUrl(dup);
          else t = await bgCreate();
        }
      } catch { t = await bgCreate(); }
    } else {
      const dup = await findSameUrlAgentTab(url);
      if (dup) {
        await reuseSameUrl(dup);
      } else {
        const reuse = keepOpen ? 0 : await findReusableTab(url, label, tid, aid);
        if (reuse) {
          t = await chrome.tabs.update(reuse, { url, active: false });
          openWinId = t?.windowId ?? agentTabs.get(reuse)?.windowId; openGrouped = Boolean(agentTabs.get(reuse)?.grouped);
          trackAgentTab(reuse, { label, taskId: tid, agentId: aid, url, windowId: openWinId });
          markAgentTab(reuse, label, { windowId: openWinId, grouped: openGrouped, skipGroup: true }).catch(() => {});
        } else t = await bgCreate();
      }
    }
    const x = await loaded(t.id);
    if (!isSafariBrowser() && chrome.scripting?.executeScript) Promise.resolve(chrome.scripting.executeScript({ target: { tabId: x.id }, world: 'MAIN', func: verifyInPage, args: [[], 0] })).catch(() => {});
    await markAgentTab(x.id, label, { windowId: x.windowId ?? openWinId, grouped: openGrouped });
    touchAgentTab(x.id, tid, aid);
    const latest = (typeof chrome.tabs?.get === 'function' ? await chrome.tabs.get(x.id).catch(() => null) : null) || x;
    return `Tab ${latest.id}: ${latest.title}\n${latest.url}`;
  },
  browser_read: async ({ tab, _task_id, task_id, taskId, _agent_id, agent_id, agentId }) => {
    const id = await requireAgentTab(tab, 'browser_read', { taskId: Number(_task_id || task_id || taskId || 0) || 0, agentId: Number(_agent_id || agent_id || agentId || 0) || 0 });
    return inTab(id, () => {
      const sel = 'a[href],button,input,textarea,select,summary,[role=button],[role=link],[role=tab],[role=menuitem],[role=menuitemcheckbox],[role=menuitemradio],[role=checkbox],[role=radio],[role=switch],[role=combobox],[role=option],[role=treeitem],[contenteditable=""],[contenteditable=true]';
      for (const el of document.querySelectorAll('[data-hive]')) delete el.dataset.hive;
      const els = [];
      for (const el of document.querySelectorAll(sel)) {
        const r = el.getBoundingClientRect(); if (!r.width || !r.height || getComputedStyle(el).visibility === 'hidden' || el.type === 'hidden') continue;
        el.dataset.hive = els.length + 1;
        const label = (el.innerText || (el.type === 'password' ? '' : el.value) || el.getAttribute('aria-label') || el.placeholder || el.title || '').trim().replace(/\s+/g, ' ').slice(0, 80);
        els.push(`[${els.length + 1}] ${el.tagName.toLowerCase()} ${JSON.stringify(label)}${el.tagName === 'A' ? ` → ${el.href.slice(0, 150)}` : el.type ? ` (${el.type})` : ''}`);
      }
      return `${document.title}\n${location.href}\n\n${(document.body?.innerText || '').replace(/\n{3,}/g, '\n\n').slice(0, 30000)}\n\nElements:\n${els.join('\n')}`.slice(0, 60000);
    });
  },
  browser_click: async ({ tab, i, _task_id, task_id, taskId, _agent_id, agent_id, agentId }) => {
    const id = await requireAgentTab(tab, 'browser_click', { taskId: Number(_task_id || task_id || taskId || 0) || 0, agentId: Number(_agent_id || agent_id || agentId || 0) || 0 });
    const out = await inTab(id, (i) => {
      const el = document.querySelector(`[data-hive="${i}"]`); if (!el) return `There's no element ${i} now: read the page again.`;
      const isFile = (n) => Boolean(n && String(n.tagName || '').toUpperCase() === 'INPUT' && String(n.type || n.getAttribute?.('type') || '').toLowerCase() === 'file');
      const lbl = String(el.tagName || '').toUpperCase() === 'LABEL' ? el : el.closest?.('label');
      const forId = lbl ? (lbl.htmlFor || lbl.getAttribute?.('for') || '') : '';
      const lblTarget = lbl ? (lbl.control || (forId ? document.getElementById?.(forId) : null) || lbl.querySelector?.('input[type="file"]')) : null;
      if (isFile(el) || isFile(lblTarget)) return { error: 'Refused to click a file input or label targeting <input type="file">: OS file pickers are blocked for background browser agents.' };
      if (document.hasFocus()) el.scrollIntoView({ block: 'center' });
      for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup']) el.dispatchEvent(new MouseEvent(t, { bubbles: true, cancelable: true, view: window }));
      el.click(); return 'Clicked.';
    }, [i]);
    if (out && typeof out === 'object' && out.error) throw new Error(String(out.error));
    return out;
  },
  browser_type: async ({ tab, i, text, enter, _task_id, task_id, taskId, _agent_id, agent_id, agentId }) => {
    const id = await requireAgentTab(tab, 'browser_type', { taskId: Number(_task_id || task_id || taskId || 0) || 0, agentId: Number(_agent_id || agent_id || agentId || 0) || 0 });
    return inTab(id, (i, text, enter) => {
      const field = 'input:not([type=hidden]),textarea,[contenteditable=""],[contenteditable=true]', hit = document.querySelector(`[data-hive="${i}"]`);
      if (!hit) return `There's no element ${i} now: read the page again.`;
      const el = hit.matches(field) ? hit : hit.querySelector(field); if (!el) return `Element ${i} isn't a text field.`;
      const shown = () => (el.isContentEditable ? (el.innerText ?? el.textContent ?? '') : (el.value ?? ''));
      if (el.isContentEditable) {
        if (document.hasFocus()) { el.focus({ preventScroll: true }); document.execCommand('selectAll'); document.execCommand(text ? 'insertText' : 'delete', false, text); }
        else { el.textContent = text; el.dispatchEvent(typeof InputEvent === 'function' ? new InputEvent('input', { bubbles: true, inputType: text ? 'insertText' : 'deleteContentBackward', data: text || null }) : new Event('input', { bubbles: true })); el.dispatchEvent(new Event('change', { bubbles: true })); }
      } else { Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value').set.call(el, text); el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: text })); el.dispatchEvent(new Event('change', { bubbles: true })); }
      if (enter) { const key = (type) => { const e = new KeyboardEvent(type, { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true }); for (const k of ['keyCode', 'which']) Object.defineProperty(e, k, { get: () => 13 }); el.dispatchEvent(e); return e; }; const down = key('keydown'); key('keyup'); if (!down.defaultPrevented) el.form?.requestSubmit(); }
      return `Typed. The field now shows ${JSON.stringify(shown().slice(0, 200))}.`;
    }, [i, text, !!enter]);
  },
  browser_type_password: async ({ tab, i, site, password, enter, credential_error, _task_id, task_id, taskId, _agent_id, agent_id, agentId }) => {
    const id = await requireAgentTab(tab, 'browser_type_password', { taskId: Number(_task_id || task_id || taskId || 0) || 0, agentId: Number(_agent_id || agent_id || agentId || 0) || 0 });
    if (credential_error) throw new Error(credential_error); if (typeof password !== 'string') throw new Error('No saved password was delivered.');
    const out = await inTab(id, (i, site, password, enter) => {
      try {
        const psl2 = new Set(['co.uk', 'org.uk', 'ac.uk', 'gov.uk', 'co.jp', 'ne.jp', 'or.jp', 'com.au', 'net.au', 'org.au', 'com.cn', 'com.br', 'co.in', 'co.nz', 'com.tw', 'com.hk', 'com.sg', 'co.kr', 'com.mx', 'com.za', 'co.za']);
        const norm = (h) => h.toLowerCase().replace(/^www\./, '');
        let exp; try { exp = norm(new URL(site.includes('://') ? site : `https://${site}`).hostname); } catch { return { error: 'Invalid login site.' }; }
        const cur = norm(location.hostname), okHost = cur === exp || (exp.split('.').length === 2 && !psl2.has(exp) && cur.endsWith(`.${exp}`));
        if (!['https:', 'http:'].includes(location.protocol) || !okHost) return { error: `Refused to type saved password for ${exp} on tab host ${cur || location.protocol || '(unknown)'}: host mismatch (the tab is not on the requested login site).` };
        const el = document.querySelector(`[data-hive="${i}"]`); if (!(el instanceof HTMLInputElement) || el.type !== 'password') return { error: 'Read the page again and select a password field.' };
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, password);
        el.dispatchEvent(typeof InputEvent === 'function' ? new InputEvent('input', { bubbles: true, inputType: 'insertText', data: null }) : new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        if (enter) { const key = (type) => { const e = new KeyboardEvent(type, { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true }); for (const k of ['keyCode', 'which']) Object.defineProperty(e, k, { get: () => 13 }); el.dispatchEvent(e); return e; }; const down = key('keydown'); key('keyup'); if (!down.defaultPrevented) el.form?.requestSubmit(); }
        return { ok: true, text: 'Filled the saved password.' };
      } catch (e) { return { error: String(e?.message || e || 'Failed to fill the saved password.') }; }
    }, [i, site, password, !!enter]);
    if (out && typeof out === 'object') {
      if (out.error) throw new Error(String(out.error));
      if (typeof out.text === 'string' && out.text.trim()) return out.text;
    }
    if (typeof out === 'string' && out.trim() && out !== 'null' && out !== 'undefined') return out;
    throw new Error(`Refused to type saved password for ${site || '(unknown)'}: browser script returned no result.`);
  },
  browser_js: async ({ tab, code, _task_id, task_id, taskId, _agent_id, agent_id, agentId }) => {
    const id = await requireAgentTab(tab, 'browser_js', { taskId: Number(_task_id || task_id || taskId || 0) || 0, agentId: Number(_agent_id || agent_id || agentId || 0) || 0 });
    const cur = typeof chrome.tabs?.get === 'function' ? await chrome.tabs.get(id).catch(() => null) : null;
    const tabUrl = String(cur?.url || cur?.pendingUrl || agentTabs.get(id)?.url || '');
    const blocked = checkBrowserJsUploadGuard(tabUrl, code);
    if (blocked) throw new Error(blocked);
    const v = await runJs(id, code);
    return v === undefined ? 'Done (no value).' : typeof v === 'string' ? v : JSON.stringify(v, null, 1);
  },
  browser_screenshot: async ({ tab }) => { touchAgentTab(tab); const t = await chrome.tabs.get(tab); return { text: `${t.title}\n${t.url}`, images: [await captureVisible(t, true)] }; },
  browser_verify: async ({ tab, checks, wait_ms } = {}) => {
    if (tab) touchAgentTab(tab);
    const t = tab ? await chrome.tabs.get(tab) : ((await chrome.tabs.query({ active: true, currentWindow: true })) || [])[0] || ((await chrome.tabs.query({ active: true })) || [])[0];
    if (!t) throw new Error('No active tab to verify.');
    const waitMs = Math.min(Math.max(0, Number(wait_ms) || 0), 30_000), list = Array.isArray(checks) ? checks : [];
    const [res] = (await chrome.scripting.executeScript({ target: { tabId: t.id }, world: 'MAIN', func: verifyInPage, args: [list, waitMs] })) || [];
    const page = res?.result || { url: t.url || '', title: t.title || '', console_errors: [], failed_requests: [], dom_checks: [] };
    const screenshot = await captureVisible(t, false);
    const summary = { url: page.url || t.url || '', title: page.title || t.title || '', console_errors: page.console_errors || [], failed_requests: page.failed_requests || [], dom_checks: page.dom_checks || [], screenshot: screenshot ? 'attached' : null };
    return { ...summary, screenshot, text: JSON.stringify(summary), ...(screenshot ? { images: [screenshot] } : {}) };
  },
  browser_close: async ({ tab, task_id, taskId, _task_id, _close_task_id, url, _url, _close_url, _auto_close } = {}) => {
    await loadAgentTabs();
    const id = Number(tab) || 0, wantTask = Number(_close_task_id || _task_id || task_id || taskId || 0) || 0, wantUrl = normalizeDedupUrl(_close_url || _url || url || '');
    if (id > 0 && isActiveAgentTab(id)) {
      const cur = await chrome.tabs?.get?.(id)?.catch?.(() => null);
      if (cur) {
        if (!_auto_close && await isOwnerActiveTab(cur)) throw new Error(`Refused to close active tab ${id}: the owner is currently viewing it.`);
        await chrome.tabs.remove(id); if (dropAgentTab(id)) syncAgentTabs();
        return 'Closed.';
      }
    }
    if (wantTask > 0 || wantUrl) {
      await detectOrphanedAgentTabs();
      const all = (await chrome.tabs?.query?.({})?.catch?.(() => null)) || [], hits = [];
      for (const t of all) {
        if (!t?.id || takenOverTabs.has(t.id)) continue;
        const m = agentTabs.get(t.id), marker = m && !m.takenOver ? null : await readTabHiveMarker(t.id);
        if (marker?.takenOver) { takenOverTabs.add(t.id); continue; }
        if (!((m && !m.takenOver) || marker?.owned || String(t.title || '').startsWith('[Hive] ')) || m?.keepOpen || marker?.keepOpen) continue;
        const effTask = m?.taskId || marker?.taskId || 0, tabNorm = normalizeDedupUrl(t.url || m?.url || '');
        const taskHit = wantTask > 0 && effTask === wantTask, urlHit = Boolean(wantUrl && tabNorm && tabNorm === wantUrl);
        if (wantUrl ? urlHit && (!wantTask || !effTask || taskHit) : taskHit) hits.push({ id: t.id, score: (urlHit ? 2 : 0) + (taskHit ? 1 : 0) });
      }
      if (hits.length) {
        hits.sort((a, b) => b.score - a.score);
        const tid = hits[0].id;
        await chrome.tabs.remove(tid); if (id > 0) dropAgentTab(id); dropAgentTab(tid); syncAgentTabs();
        return { closed: true, tab: tid, text: `Closed tab ${tid}.` };
      }
    }
    throw new Error(`Refused to run browser_close on tab ${Number.isFinite(id) && id ? id : tab}: that tab was opened by the owner, not by an agent. Call browser_open(url, tab=0) to open a new background tab, or reuse a [Hive agent] tab you already opened.`);
  },
};

async function run(c, call) {
  let result;
  try {
    const f = RUN[call.tool]; if (!f) throw new Error(`This browser has no tool called ${call.tool}.`);
    const args = call.task && !call.args?._task_id ? { ...(call.args || {}), _task_id: call.task } : (call.args || {});
    if (args.tab) touchAgentTab(args.tab, args._task_id || args.task_id || 0, args._agent_id || args.agent_id || 0);
    result = await withTimeout(Promise.resolve(f(args)), 45_000, call.tool);
    if (result === null || result === undefined) throw new Error(`${call.tool} returned no result from the browser tab.`);
    if (typeof result !== 'object') result = { text: String(result) };
  } catch (e) { result = { error: String(e?.message || e) }; }
  await api(c, '/api/node/result', { id: call.id, result }).catch(() => {});
  reapAgentTabs(c).catch(() => {});
}
const KEEPALIVE_ALARM = 'hive-keepalive', RETRY_ALARM = 'hive-retry', POLL_TIMEOUT_MS = 55_000, POLL_STALE_MS = POLL_TIMEOUT_MS + 5_000;
const HELLO_TIMEOUT_MS = 15_000, HELLO_INTERVAL_MS = 45_000, FAST_RETRY_MS = 1_000, MAX_RETRY_MS = 15_000;
let running = false, offline = false, lastHelloAt = 0, pollStartedAt = 0, loopGen = 0, retryDelay = 0;
let activePoll = null, retryTimer = null, helloInFlight = null, joinInFlight = null, alarmReady = false;
const isTransientError = (e) => !e || e.timedOut || e.pollTimeout || e.aborted || e.name === 'TimeoutError' || e.name === 'AbortError'
  || (Number(e.status) ? [408, 502, 503, 504, 520, 521, 522, 523, 524].includes(Number(e.status)) : !/\b(400|401|403|404|410)\b/.test(String(e.message || e)));
const tryAutoPair = () => (joinInFlight ||= joinLocal().catch(() => null).finally(() => { joinInFlight = null; }));
const ensureKeepaliveAlarm = () => {
  try {
    const p = chrome.alarms?.create?.(KEEPALIVE_ALARM, { periodInMinutes: 1 });
    alarmReady = Boolean(chrome.alarms?.create);
    if (p && typeof p.catch === 'function') p.catch(() => { alarmReady = false; });
  } catch { alarmReady = false; }
};
async function sendHello(c, { force = false } = {}) {
  if (!c) return false;
  if (!force && lastHelloAt > 0 && Date.now() - lastHelloAt < HELLO_INTERVAL_MS) return true;
  if (helloInFlight) return helloInFlight;
  const ua = typeof navigator !== 'undefined' ? (navigator.userAgent || '') : '', brands = typeof navigator !== 'undefined' ? navigator.userAgentData?.brands : null;
  const ios = c.platform === 'ios' || /iPhone|iPad/.test(ua);
  const engine = c.engine || (!brands?.length && /Safari/.test(ua) && !/Chrom/.test(ua) ? 'safari' : 'chromium');
  const payload = { id: c.id, kind: 'browser', name: c.name, engine, platform: ios ? 'ios' : 'desktop', locks: ios ? ['phone:touch'] : [], version: chrome.runtime?.getManifest?.()?.version || '2.0.3', notes: ios ? NOTES + ' This is mobile Safari. Use phone_open_app to open Safari if iOS has suspended the extension. Coordinate with the phone agent before native touch; both share the phone.' : NOTES, tools: TOOLS };
  helloInFlight = api(c, '/api/node/hello', payload, 'POST', { timeout: HELLO_TIMEOUT_MS }).then(() => { lastHelloAt = Date.now(); offline = false; return true; }).finally(() => { helloInFlight = null; });
  return helloInFlight;
}
async function pollNext(c, timeoutMs = POLL_TIMEOUT_MS) {
  const ac = typeof AbortController === 'function' ? new AbortController() : null;
  activePoll = ac; pollStartedAt = Date.now(); let timer, onAbort;
  try {
    const req = api(c, `/api/node/next?id=${encodeURIComponent(c.id)}`, undefined, 'GET', { timeout: timeoutMs, signal: ac?.signal });
    req.catch(() => {});
    const guard = new Promise((_, rej) => {
      timer = setTimeout(() => { const err = Object.assign(new Error(`Poll timed out after ${Math.round(timeoutMs / 1000)}s`), { name: 'TimeoutError', timedOut: true, pollTimeout: true }); try { ac?.abort(err); } catch {} rej(err); }, timeoutMs);
      if (ac?.signal) { onAbort = () => rej(ac.signal.reason instanceof Error ? ac.signal.reason : Object.assign(new Error('Poll aborted'), { name: 'AbortError', aborted: true })); ac.signal.addEventListener('abort', onAbort, { once: true }); }
    });
    return await Promise.race([req, guard]);
  } finally {
    clearTimeout(timer); if (ac?.signal && onAbort) ac.signal.removeEventListener('abort', onAbort);
    if (activePoll === ac) { activePoll = null; pollStartedAt = 0; }
  }
}
const scheduleRetry = (ms) => {
  if (retryTimer) clearTimeout(retryTimer);
  retryTimer = setTimeout(() => { retryTimer = null; loop(); }, Math.max(0, ms));
  try { chrome.alarms?.create?.(RETRY_ALARM, { when: Date.now() + Math.max(60_000, ms) })?.catch?.(() => {}); } catch {}
};
async function loop() {
  if (running) return;
  if (retryTimer) { clearTimeout(retryTimer); retryTimer = null; }
  running = true; const myGen = ++loopGen; let nextDelay = -1, firstPoll = true;
  try {
    let c = await conf();
    if (!c && loopGen === myGen) {
      c = await tryAutoPair();
      if (c && loopGen === myGen) { offline = false; lastHelloAt = 0; }
    }
    for (; c && loopGen === myGen; c = await conf()) {
      const wasOffline = offline || lastHelloAt === 0;
      await sendHello(c); if (loopGen !== myGen) break;
      offline = false;
      try { chrome.alarms?.clear?.(RETRY_ALARM)?.catch?.(() => {}); } catch {}
      if (firstPoll || wasOffline) { firstPoll = false; reapAgentTabs(c, { force: true }).catch(() => {}); }
      const call = await pollNext(c); if (loopGen !== myGen) break;
      retryDelay = 0;
      if (call) run(c, call);
      reapAgentTabs(c).catch(() => {});
    }
  } catch (e) {
    if (loopGen === myGen) {
      console.warn('Hive:', e?.message || e); offline = true; lastHelloAt = 0;
      const c = await conf().catch(() => null);
      if (c && loopGen === myGen) {
        if (e?.pollTimeout) { retryDelay = 0; nextDelay = 50; }
        else {
          const healed = await reconnectLocal(c).catch(() => null);
          if (loopGen === myGen) {
            if (healed && (healed.server !== c.server || healed.token !== c.token)) { offline = false; retryDelay = 0; nextDelay = 0; }
            else if (healed) { offline = false; retryDelay = 0; nextDelay = FAST_RETRY_MS; }
            else { retryDelay = retryDelay ? Math.min(retryDelay * 2, MAX_RETRY_MS) : (isTransientError(e) ? FAST_RETRY_MS : 3_000); nextDelay = retryDelay; }
          }
        }
      }
    }
  } finally { if (loopGen === myGen) { running = false; activePoll = null; pollStartedAt = 0; } }
  if (nextDelay >= 0 && loopGen === myGen) scheduleRetry(nextDelay);
}
function wakeLoop({ heartbeat = false, restart = false } = {}) {
  if (!alarmReady) ensureKeepaliveAlarm();
  if (running) {
    const stale = pollStartedAt > 0 && Date.now() - pollStartedAt > POLL_STALE_MS;
    if (restart || stale) {
      const prev = activePoll; loopGen += 1; running = false; activePoll = null; pollStartedAt = 0; lastHelloAt = 0;
      try { prev?.abort(Object.assign(new Error(restart ? 'Config updated' : 'Stale poll reset'), { name: 'AbortError', aborted: true })); } catch {}
      loop(); return;
    }
    if (heartbeat && Date.now() - lastHelloAt >= HELLO_INTERVAL_MS) conf().then((c) => c && sendHello(c)).catch(() => {});
    return;
  }
  loop();
}
const reapNow = (force = false) => conf().then((c) => reapAgentTabs(c, { force })).catch(() => {});
const wakeAll = (forceHello = false) => { if (forceHello) { lastHelloAt = 0; if (typeof rebadgeActiveAgentTabs === 'function') rebadgeActiveAgentTabs().catch(() => {}); } here(); wakeLoop({ heartbeat: true }); pending(); flushIdeaQueue(); reapNow(true); };
ensureKeepaliveAlarm();
chrome.alarms?.onAlarm?.addListener?.((a) => { if (!a?.name || a.name === KEEPALIVE_ALARM || a.name === RETRY_ALARM || a.name === 'hive') wakeAll(); });
chrome.runtime?.onStartup?.addListener?.(() => { ensureKeepaliveAlarm(); wakeAll(true); });
chrome.runtime?.onInstalled?.addListener?.(() => { chrome.alarms?.clear?.('hive'); ensureKeepaliveAlarm(); wakeAll(true); });
if (typeof globalThis.addEventListener === 'function') globalThis.addEventListener('online', () => wakeAll());
chrome.tabs?.onActivated?.addListener?.(() => wakeLoop());
chrome.tabs?.onUpdated?.addListener?.(() => wakeLoop());
chrome.windows?.onFocusChanged?.addListener?.(() => wakeLoop());
chrome.storage?.onChanged?.addListener?.((ch) => {
  if (ch.hive?.newValue) { const changed = ch.hive.newValue.server !== ch.hive.oldValue?.server || ch.hive.newValue.token !== ch.hive.oldValue?.token; if (changed) lastHelloAt = 0; wakeLoop({ restart: changed }); flushIdeaQueue(); }
  if (ch.joining?.newValue) pending();
});
setInterval(() => { reapNow(false); }, REAP_INTERVAL_MS);
wakeLoop();
async function here() {
  const c = await conf(); if (!c) { if (await tryAutoPair() && !running) wakeLoop({ restart: true }); return; }
  if (offline && await reconnectLocal(c).catch(() => null)) { offline = false; lastHelloAt = 0; wakeLoop({ heartbeat: true }); }
}
here();
chrome.runtime.onMessage.addListener((m, sender, reply) => {
  if (m.hiveAgentTab === 'takeover') { takeoverAgentTab(sender?.tab?.id || m.tabId).then(reply); return true; }
  if (m.hiveAgentTab === 'close') { closeAgentTabByUser(sender?.tab?.id || m.tabId).then(reply); return true; }
  if (m.hiveAgentTab === 'closeAll') { closeAllAgentTabs({ taskId: Number(m.taskId) || 0, includeKeepOpen: Boolean(m.includeKeepOpen) }).then(reply); return true; }
  if (m.hiveAgentTab === 'heartbeat') {
    (async () => {
      const tid = sender?.tab?.id || Number(m.tabId) || 0;
      await loadAgentTabs(); wakeLoop({ heartbeat: true });
      if (tid && (takenOverTabs.has(tid) || agentTabs.get(tid)?.takenOver)) return { alive: false, reason: 'taken_over' };
      const c = await conf().catch(() => null);
      const closed = await reapAgentTabs(c, { force: true }).catch(() => []);
      if (tid && closed.includes(tid)) return { alive: false, reason: 'done' };
      if (tid && !agentTabs.has(tid)) { await detectOrphanedAgentTabs(); if (!agentTabs.has(tid)) return { alive: false, reason: 'unknown' }; }
      return { alive: true };
    })().then(reply, () => reply({ alive: true }));
    return true;
  }
  if (m.hiveJoin) { pending().then(() => reply(true)); return true; }
  if (m.saveIdea) { saveIdeaClip(m.tabId, m.linkUrl).then(reply, (e) => reply({ error: String(e?.message || e) })); return true; }
});
// Generalized Web-Standards Idea Space clipper (selection, semantic post/article, video timestamp, or URL; zero site-specific selectors).
function clipPage(linkUrl) {
  const cleanUrl = (raw) => {
    try {
      const u = new URL(raw || location.href, location.href); if (!/^https?:$/.test(u.protocol)) return '';
      for (const k of [...u.searchParams.keys()]) if (/^(utm_.*|fbclid|gclid|igshid|igsh|si|mc_cid|mc_eid|ref_src|ref_url)$/i.test(k)) u.searchParams.delete(k);
      if (u.hash && !u.hash.startsWith('#t=')) u.hash = '';
      return u.href;
    } catch { return ''; }
  };
  const meta = (s) => document.querySelector(s)?.getAttribute('content')?.trim() || '';
  const ld = Array.from(document.querySelectorAll('script[type="application/ld+json"]')).flatMap((el) => { try { const v = JSON.parse(el.textContent || ''); return Array.isArray(v) ? v : v?.['@graph'] || [v]; } catch { return []; } });
  const sel = String(window.getSelection?.() || '').trim();
  const hovered = Array.from(document.querySelectorAll?.(':hover') || []).reverse().find((n) => n.closest?.('article,[role="article"],[role="listitem"],figure'));
  const focus = (window.getSelection?.()?.anchorNode?.nodeType === 1 ? window.getSelection().anchorNode : window.getSelection?.()?.anchorNode?.parentElement) || document.activeElement?.closest?.('article,[role="article"],[role="listitem"],figure') || hovered || document.querySelector('article,[role="article"],main');
  const item = focus?.closest?.('article,[role="article"],[role="listitem"],figure') || (focus?.matches?.('main') ? focus : null);
  const timeLink = item?.querySelector?.('time')?.closest?.('a[href]')?.href || item?.querySelector?.('a[rel~="bookmark"][href],a[itemprop="url"][href]')?.href;
  const url = cleanUrl(linkUrl || timeLink || document.querySelector('link[rel="canonical"][href]')?.href || meta('meta[property="og:url"]') || location.href);
  const ldAuthor = ld.find((x) => x?.author)?.author;
  const author = (item?.querySelector?.('a[rel~="author"],[itemprop="author"]')?.textContent || (typeof ldAuthor === 'string' ? ldAuthor : ldAuthor?.name) || meta('meta[name="author"],meta[property="article:author"]') || '').trim();
  const media = document.querySelector('video,audio'), sec = media && Number.isFinite(media.currentTime) && media.currentTime >= 1 ? Math.floor(media.currentTime) : 0;
  const media_time = sec ? (sec >= 3600 ? `${Math.floor(sec / 3600)}:${String(Math.floor((sec % 3600) / 60)).padStart(2, '0')}:${String(sec % 60).padStart(2, '0')}` : `${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, '0')}`) : '';
  const itemText = (() => {
    if (!item || sel) return '';
    const clone = item.cloneNode?.(true);
    if (!clone?.querySelectorAll) return (item.innerText || item.textContent || '').trim();
    clone.querySelectorAll('nav,menu,button,[role="toolbar"],[role="menu"],script,style,svg').forEach((n) => n.remove());
    return (clone.innerText || clone.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 600);
  })();
  const pageTitle = (meta('meta[property="og:title"]') || ld.find((x) => x?.headline || x?.name)?.headline || document.title || '').trim();
  const desc = (meta('meta[property="og:description"]') || meta('meta[name="description"]') || '').trim();
  const quote = sel || (item && item.tagName !== 'MAIN' ? itemText : '');
  const body = quote || [pageTitle, desc && desc !== pageTitle ? desc : ''].filter(Boolean).join('\n');
  const clip_kind = sel ? 'highlight' : media_time ? 'media' : (item && item.tagName !== 'MAIN' ? 'post' : 'url');
  const lines = [body.slice(0, 800), [author && `— ${author}`, media_time && `@ ${media_time}`].filter(Boolean).join(' '), url].filter(Boolean);
  return { title: (sel || pageTitle || itemText || url).replace(/\s+/g, ' ').slice(0, 120), text: lines.join('\n'), url, author, quote: quote.slice(0, 800), clip_kind, media_time };
}
async function saveIdeaClip(tabId, linkUrl = '') {
  const tid = tabId || (await chrome.tabs.query({ active: true, currentWindow: true }))[0]?.id; if (!tid) throw new Error('No active tab to save.');
  const tab = await chrome.tabs.get(tid);
  const clip = (await inTab(tid, clipPage, [linkUrl]).catch(() => null)) || { title: (tab.title || tab.url || '').slice(0, 120), text: [tab.title, tab.url].filter(Boolean).join('\n'), url: tab.url || '', author: '', quote: '', clip_kind: 'url', media_time: '' };
  if (!clip.url && !clip.text) throw new Error('Nothing saveable on this tab.');
  const payload = { kind: 'note', status: 'open', title: clip.title, data: { ...clip, saved_at: Date.now() } }, c = await conf();
  if (c) try { return { ok: true, ...(await api(c, '/api/objects', payload)) }; } catch {}
  const { ideaClipQueue = [] } = await chrome.storage.local.get('ideaClipQueue');
  await chrome.storage.local.set({ ideaClipQueue: [...ideaClipQueue.slice(-49), payload] });
  return { ok: true, queued: true };
}
async function flushIdeaQueue() {
  const c = await conf(); if (!c) return;
  const { ideaClipQueue = [] } = await chrome.storage.local.get('ideaClipQueue'); if (!ideaClipQueue.length) return;
  const rest = []; for (const item of ideaClipQueue) try { await api(c, '/api/objects', item); } catch { rest.push(item); }
  await chrome.storage.local.set({ ideaClipQueue: rest });
}
try { chrome.contextMenus?.removeAll?.(() => chrome.contextMenus.create({ id: 'hive-save-idea', title: 'Save Note to Hive', contexts: ['page', 'selection', 'link'] })); } catch {}
chrome.contextMenus?.onClicked?.addListener((info, tab) => { if (info.menuItemId === 'hive-save-idea' && tab?.id) saveIdeaClip(tab.id, info.linkUrl || '').catch(() => {}); });
chrome.commands?.onCommand?.addListener((cmd) => { if (cmd === 'save-to-ideas') saveIdeaClip().catch(() => {}); });
let busy = false;
async function pending() {
  const { joining } = await chrome.storage.local.get('joining'); if (!joining || typeof joining !== 'string' || busy) return;
  busy = true;
  try { await joinTicket(joining); await chrome.storage.local.remove(['joining', 'pairNote']); }
  catch (e) { await chrome.storage.local.set({ pairNote: e.message }); await chrome.storage.local.remove('joining'); }
  finally { busy = false; }
}
pending();
const cache = new Map();
async function pageCode(url) {
  let u; try { u = new URL(url); } catch { return []; }
  const c = await conf();
  if (!c || !/^https?:$/.test(u.protocol) || u.origin === new URL(c.server).origin) return [];
  const key = `${c.server}/${u.hostname}`, hit = cache.get(key);
  if (hit && Date.now() - hit.at < 30_000) return hit.code;
  const rules = await api(c, `/api/rules?site=${encodeURIComponent(u.hostname)}&node=browser`).catch(() => []);
  const code = rules.filter((r) => r.code).map((r) => { try { return JSON.parse(r.code); } catch { return {}; } });
  cache.set(key, { at: Date.now(), code }); return code;
}
const badgeIfAgent = async (tabId) => {
  await loadAgentTabs();
  if (isActiveAgentTab(tabId)) markAgentTab(tabId, agentTabs.get(tabId)?.label || 'Hive Agent').catch(() => {});
};
chrome.webNavigation.onCommitted.addListener(async ({ tabId, frameId, url }) => {
  if (frameId) return; wakeLoop();
  badgeIfAgent(tabId);
  for (const { css, js, redirect } of await pageCode(url)) {
    if (redirect?.from && redirect?.to && new URL(url).pathname === redirect.from) {
      const cur = await chrome.tabs.get(tabId).catch(() => null);
      await chrome.tabs.update(tabId, cur?.active ? { url: new URL(redirect.to, url).href } : { url: new URL(redirect.to, url).href, active: false }).catch(() => {});
      return;
    }
    if (css) chrome.scripting.insertCSS({ target: { tabId }, css }).catch(() => {});
  }
});
chrome.webNavigation.onDOMContentLoaded?.addListener?.(({ tabId, frameId }) => {
  if (!frameId) badgeIfAgent(tabId);
});
const pageJs = async ({ tabId, frameId, url }) => {
  if (frameId) return;
  badgeIfAgent(tabId);
  for (const { js } of await pageCode(url)) if (js) runJs(tabId, js).catch((e) => console.warn('Hive rule:', e.message));
};
chrome.webNavigation.onCompleted.addListener(pageJs);
chrome.webNavigation.onHistoryStateUpdated?.addListener(pageJs);
