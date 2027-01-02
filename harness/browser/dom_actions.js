// Browser DOM helpers, in-page verification hooks, and browser_* tool handlers.
import {
  agentTabs, cleanLabel, dropAgentTab, isActiveAgentTab,
  isOwnerActiveTab, isSafariBrowser, loadAgentTabs, normalizeDedupUrl,
  requireAgentTab, syncAgentTabs, takenOverTabs, touchAgentTab, trackAgentTab,
} from './agent_tabs.js';
import { createBackgroundTab } from './safari_isolation.js';
import {
  detectOrphanedAgentTabs, findReusableTab, findSameUrlAgentTab, markAgentTab, readTabHiveMarker,
} from './agent_reaper.js';
import { checkBrowserJsUploadGuard, clickElementInPage, runJs, typePasswordInPage } from './upload_guard.js';

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export const inTab = async (tab, func, args = []) => {
  const [r] = (await chrome.scripting.executeScript({ target: { tabId: tab }, func, args })) || [];
  if (r?.error) throw new Error(String(r.error?.message || r.error));
  return r?.result;
};
export const withTimeout = (p, ms, label) => {
  let timer;
  const race = Promise.race([
    Promise.resolve(p),
    new Promise((_, rej) => { timer = setTimeout(() => rej(new Error(`${label} timed out after ${Math.round(ms / 1000)}s`)), ms); }),
  ]);
  return race.finally(() => { if (timer !== undefined && typeof clearTimeout === 'function') clearTimeout(timer); });
};

const LOAD_TIMEOUT_MS = 15_000, TAB_GET_TIMEOUT_MS = 3_000;
export async function loaded(tab) {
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

export async function verifyInPage(checks, waitMs) {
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

export async function captureVisible(t, required) {
  if (!t.active) { if (required) throw new Error('This tab is in the background. Use browser_read or browser_js; screenshots never switch the owner’s tabs.'); return null; }
  const w = await chrome.windows?.get?.(t.windowId).catch(() => null);
  if (w && w.state === 'fullscreen' && !w.focused) { if (required) throw new Error('This window is fullscreen in another Space. Use browser_read or browser_js so screenshots never switch the owner’s screen.'); return null; }
  return required ? chrome.tabs.captureVisibleTab(t.windowId, { format: 'jpeg', quality: 80 }) : (chrome.tabs.captureVisibleTab?.(t.windowId, { format: 'jpeg', quality: 80 }).catch(() => null) ?? null);
}

export const RUN = {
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
    const bgCreate = async () => { const res = await createBackgroundTab(url, { label, taskId: tid, agentId: aid, keepOpen }); openWinId = res.windowId; openGrouped = res.grouped; return res.tab; };
    let t; const wantNorm = normalizeDedupUrl(url);
    const reuseSameUrl = async (cur) => {
      const prevMeta = agentTabs.get(cur.id);
      openWinId = cur.windowId; openGrouped = Boolean(prevMeta?.grouped);
      const curHash = String(cur.url || '').match(/#.*$/)?.[0] || '', wantHash = String(url || '').match(/#.*$/)?.[0] || '';
      const alreadyThere = Boolean(wantNorm) && normalizeDedupUrl(cur.url) === wantNorm && (!wantHash || wantHash === curHash) && cur.status !== 'loading';
      t = alreadyThere ? cur : await chrome.tabs.update(cur.id, { url, active: false });
      const keepOwner = Boolean(prevMeta && ((prevMeta.agentId > 0 && aid > 0 && prevMeta.agentId !== aid) || (prevMeta.taskId > 0 && tid > 0 && prevMeta.taskId !== tid)));
      trackAgentTab(cur.id, { label: keepOwner ? prevMeta.label : label, taskId: keepOwner ? prevMeta.taskId : tid, agentId: keepOwner ? prevMeta.agentId : aid, url, keepOpen: keepOpen || prevMeta?.keepOpen, windowId: openWinId });
      markAgentTab(cur.id, keepOwner ? prevMeta.label : label, { windowId: openWinId, grouped: openGrouped, skipGroup: true }).catch(() => {});
    };
    if (reqTab) {
      try {
        const cur = await chrome.tabs.get(reqTab).catch(() => null);
        if (cur && !(await isOwnerActiveTab(cur)) && isActiveAgentTab(reqTab)) {
          if (wantNorm && normalizeDedupUrl(cur.url) === wantNorm && cur.status !== 'loading') await reuseSameUrl(cur);
          else {
            t = await chrome.tabs.update(reqTab, { url, active: false });
            openWinId = cur.windowId; openGrouped = Boolean(agentTabs.get(reqTab)?.grouped);
            trackAgentTab(reqTab, { label, taskId: tid, agentId: aid, url, keepOpen: keepOpen || agentTabs.get(reqTab)?.keepOpen, windowId: openWinId });
            markAgentTab(reqTab, label, { windowId: openWinId, grouped: openGrouped, skipGroup: true }).catch(() => {});
          }
        } else { const dup = await findSameUrlAgentTab(url); if (dup) await reuseSameUrl(dup); else t = await bgCreate(); }
      } catch { t = await bgCreate(); }
    } else {
      const dup = await findSameUrlAgentTab(url);
      if (dup) await reuseSameUrl(dup);
      else {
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
    const out = await inTab(id, clickElementInPage, [i]);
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
    const out = await inTab(id, typePasswordInPage, [i, site, password, !!enter]);
    if (out && typeof out === 'object') { if (out.error) throw new Error(String(out.error)); if (typeof out.text === 'string' && out.text.trim()) return out.text; }
    if (typeof out === 'string' && out.trim() && out !== 'null' && out !== 'undefined') return out;
    throw new Error(`Refused to type saved password for ${site || '(unknown)'}: browser script returned no result.`);
  },
  browser_js: async ({ tab, code, _task_id, task_id, taskId, _agent_id, agent_id, agentId }) => {
    const id = await requireAgentTab(tab, 'browser_js', { taskId: Number(_task_id || task_id || taskId || 0) || 0, agentId: Number(_agent_id || agent_id || agentId || 0) || 0 });
    const cur = typeof chrome.tabs?.get === 'function' ? await chrome.tabs.get(id).catch(() => null) : null;
    const blocked = checkBrowserJsUploadGuard(String(cur?.url || cur?.pendingUrl || agentTabs.get(id)?.url || ''), code);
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
    if (id > 0 && typeof chrome.tabs?.get === 'function') {
      const cur = await chrome.tabs.get(id).catch(() => null);
      if (!cur) {
        if (dropAgentTab(id)) syncAgentTabs();
        return `Tab ${id} is already closed.`;
      }
    }
    throw new Error(`Refused to run browser_close on tab ${Number.isFinite(id) && id ? id : tab}: that tab was opened by the owner, not by an agent. Call browser_open(url, tab=0) to open a new background tab, or reuse a [Hive agent] tab you already opened.`);
  },
};
