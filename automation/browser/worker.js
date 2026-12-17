// Browser node worker: registers browser_* tools, executes agent tool calls, and applies site rules on page load.
import { api, conf, isP2p, joinLocal, joinTicket, p2p, reconnectLocal, startP2p, p2pStorage as storage } from './hive.js';

const str = (d) => ({ type: 'string', description: d }), num = (d) => ({ type: 'number', description: d });
const tool = (name, description, properties, required, extra) => ({ name, description, inputSchema: { type: 'object', properties, required }, ...extra });
const TAB = num('The tab id (from browser_tabs or browser_open).'), EL = num('The element number from browser_read.');
const TOOLS = [
  tool('browser_tabs', "The open tabs in the owner's browser: id, title, address, and which are in front.", {}, []),
  tool('browser_open', 'Load an address in a new background tab, or in tab, and wait for it; returns the tab id.', { url: str('The address.'), tab: num('A tab to load it in; 0 for a new background tab.') }, ['url', 'tab']),
  tool('browser_read', "A tab's title, text, and its numbered links, buttons and fields (for browser_click and browser_type).", { tab: TAB }, ['tab']),
  tool('browser_click', 'Click element i of a tab.', { tab: TAB, i: EL }, ['tab', 'i']),
  tool('browser_type', 'Type into field i of a tab, replacing what it held; enter presses Enter after.', { tab: TAB, i: EL, text: str('What to type.'), enter: { type: 'boolean', description: 'Press Enter after.' } }, ['tab', 'i', 'text', 'enter']),
  tool('browser_js', "Run JavaScript in a tab's page and get the value of its last expression (a promise is awaited).", { tab: TAB, code: str('JavaScript.') }, ['tab', 'code']),
  tool('browser_screenshot', 'See an already visible tab without switching tabs. For background tabs, use browser_read or browser_js.', { tab: TAB }, ['tab'], { lock: 'screen' }),
  tool(
    'browser_verify',
    'Verify a tab in one shot: attaches/reads runtime error & failed fetch hooks, evaluates DOM checks, and captures a screenshot.',
    {
      tab: num('Optional tab id; defaults to the active tab.'),
      checks: {
        type: 'array',
        description: 'Optional DOM assertions to evaluate.',
        items: {
          type: 'object',
          properties: {
            selector: str('CSS selector to query.'),
            text: str('Optional substring expected in matched element text.'),
            exists: { type: 'boolean', description: 'Set false to assert the selector matches nothing (default true).' },
          },
          required: ['selector'],
        },
      },
      wait_ms: num('Optional milliseconds to wait before reading errors and evaluating checks.'),
    },
    [],
    { lock: 'screen' },
  ),
  tool('browser_close', 'Close a tab.', { tab: TAB }, ['tab']),
];
const NOTES = "The owner's own browser, signed in to their sites: browser_* tools. Tabs stay in the background; never call window.focus(), location.reload() on pages with unsaved state, or native OS dialogs/file pickers, and close tabs you open when done.";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const inTab = async (tab, func, args = []) => (await chrome.scripting.executeScript({ target: { tabId: tab }, func, args }))[0]?.result;
const withTimeout = (p, ms, label) => Promise.race([p, new Promise((_, rej) => setTimeout(() => rej(new Error(`${label} timed out after ${Math.round(ms / 1000)}s`)), ms))]);

async function loaded(tab) {
  for (let t = 0; t < 60; t++) {
    let x; try { x = await chrome.tabs.get(tab); } catch { break; }
    if (x.status === 'complete' && !x.pendingUrl) return x;
    await sleep(250);
  }
  return chrome.tabs.get(tab);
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
    const [r] = await chrome.scripting.executeScript({ target: { tabId: tab }, world: 'ISOLATED', func: runGuarded, args: [code] })
      .catch((e) => { throw new Error(`${e.message}. Turning on "Allow user scripts" for Hive in chrome://extensions lets it run here.`); });
    if (r?.error || r?.result?.error) throw new Error(String(r.error || r.result.error));
    if (!r?.result) throw new Error('The browser returned no JavaScript execution result.');
    return r.result.value;
  }
  const [r] = await chrome.userScripts.execute({ target: { tabId: tab }, js: [{ code: `return (${runGuarded})(${JSON.stringify(code)}).then(r => { if (r.error) throw new Error(r.error); return r.value; });` }], world: 'USER_SCRIPT' });
  if (r?.error) throw new Error(r.error);
  return r?.result;
}

async function verifyInPage(checks, waitMs) {
  const KEY = Symbol.for('hive.verify');
  const push = (arr, item) => { if (arr.length >= 50) arr.shift(); arr.push(item); };
  let state = globalThis[KEY];
  if (!state) {
    state = { console_errors: [], failed_requests: [] };
    try { Object.defineProperty(globalThis, KEY, { value: state, configurable: true }); }
    catch { globalThis[KEY] = state; }
    window.addEventListener('error', (e) => {
      if (e?.target && e.target !== window) {
        const url = e.target.src || e.target.href;
        if (url) push(state.failed_requests, { url: String(url).slice(0, 300), status: 0, error: `${(e.target.tagName || 'resource').toLowerCase()} load error` });
        return;
      }
      push(state.console_errors, { type: 'error', message: String(e?.message || e?.error?.message || 'Script error').slice(0, 500), ...(e?.filename ? { source: `${e.filename}:${e.lineno || 0}` } : {}) });
    }, true);
    window.addEventListener('unhandledrejection', (e) => {
      const r = e?.reason;
      push(state.console_errors, { type: 'unhandledrejection', message: String(r?.message || r || 'Unhandled promise rejection').slice(0, 500) });
    });
    if (typeof console !== 'undefined' && typeof console.error === 'function') {
      const origErr = console.error;
      try {
        console.error = function (...args) {
          try {
            const msg = args.map((a) => (a instanceof Error ? a.message || String(a) : typeof a === 'string' ? a : (() => { try { return JSON.stringify(a) ?? String(a); } catch { return String(a); } })())).join(' ').slice(0, 500);
            push(state.console_errors, { type: 'console.error', message: msg });
          } catch {}
          return Reflect.apply(origErr, this, args);
        };
      } catch {}
    }
    if (typeof globalThis.fetch === 'function') {
      const origFetch = globalThis.fetch;
      try {
        globalThis.fetch = function (...args) {
          const req = args[0];
          const url = typeof req === 'string' ? req : (req && typeof req === 'object' && 'url' in req ? String(req.url) : String(req || ''));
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
    const selector = String(chk?.selector || '');
    if (!selector) return { selector, ok: false, detail: 'missing selector' };
    let matches;
    try { matches = Array.from(document.querySelectorAll(selector)); }
    catch (e) { return { selector, ok: false, detail: `invalid selector: ${e?.message || e}` }; }
    const wantExists = chk.exists !== false;
    const wantText = chk.text !== undefined && chk.text !== null ? String(chk.text) : null;
    if (!wantExists) {
      if (wantText !== null && wantText !== '') {
        const hit = matches.find((el) => txt(el).includes(wantText));
        return hit ? { selector, ok: false, detail: `expected absent with text ${JSON.stringify(wantText)}` } : { selector, ok: true, detail: 'absent' };
      }
      return matches.length === 0 ? { selector, ok: true, detail: 'absent (0 matches)' } : { selector, ok: false, detail: `expected absent, found ${matches.length}` };
    }
    if (!matches.length) return { selector, ok: false, detail: 'not found' };
    if (wantText !== null) {
      const hit = matches.find((el) => txt(el).includes(wantText));
      const sample = txt(hit || matches[0]).slice(0, 120);
      return hit ? { selector, ok: true, detail: `matched (${sample})` } : { selector, ok: false, detail: `found ${matches.length}, text mismatch (got ${JSON.stringify(sample)})` };
    }
    const sample = txt(matches[0]).slice(0, 120);
    return { selector, ok: true, detail: sample ? `found ${matches.length} (${sample})` : `found ${matches.length}` };
  });
  return { url: String(location.href || ''), title: String(document.title || ''), console_errors: state.console_errors.slice(), failed_requests: state.failed_requests.slice(), dom_checks };
}

async function captureVisible(t, required) {
  if (!t.active) {
    if (required) throw new Error('This tab is in the background. Use browser_read or browser_js; screenshots never switch the owner’s tabs.');
    return null;
  }
  const w = await chrome.windows?.get?.(t.windowId).catch(() => null);
  if (w && w.state === 'fullscreen' && !w.focused) {
    if (required) throw new Error('This window is fullscreen in another Space. Use browser_read or browser_js so screenshots never switch the owner’s screen.');
    return null;
  }
  return required
    ? chrome.tabs.captureVisibleTab(t.windowId, { format: 'jpeg', quality: 80 })
    : (chrome.tabs.captureVisibleTab?.(t.windowId, { format: 'jpeg', quality: 80 }).catch(() => null) ?? null);
}

const RUN = {
  browser_tabs: async () => (await chrome.tabs.query({})).map((t) => `${t.id}${t.active ? ' (front)' : ''}: ${t.title} — ${t.url}`).join('\n'),
  browser_open: async ({ url, tab }) => {
    const bgCreate = async () => {
      const wins = await chrome.windows?.getAll?.({ windowTypes: ['normal'] }).catch(() => null);
      const normal = wins?.find((w) => w.state !== 'fullscreen');
      return chrome.tabs.create(normal ? { url, active: false, windowId: normal.id } : { url, active: false });
    };
    let t;
    if (tab) {
      try {
        const cur = await chrome.tabs.get(tab).catch(() => null);
        t = await chrome.tabs.update(tab, cur?.active ? { url } : { url, active: false });
      } catch { t = await bgCreate(); }
    } else t = await bgCreate();
    const x = await loaded(t.id);
    if (chrome.scripting?.executeScript) Promise.resolve(chrome.scripting.executeScript({ target: { tabId: x.id }, world: 'MAIN', func: verifyInPage, args: [[], 0] })).catch(() => {});
    return `Tab ${x.id}: ${x.title}\n${x.url}`;
  },
  browser_read: ({ tab }) => inTab(tab, () => {
    const sel = 'a[href],button,input,textarea,select,summary,[role=button],[role=link],[role=tab],[role=menuitem],[role=menuitemcheckbox],[role=menuitemradio],[role=checkbox],[role=radio],[role=switch],[role=combobox],[role=option],[role=treeitem],[contenteditable=""],[contenteditable=true]';
    for (const el of document.querySelectorAll('[data-hive]')) delete el.dataset.hive;
    const els = [];
    for (const el of document.querySelectorAll(sel)) {
      const r = el.getBoundingClientRect();
      if (!r.width || !r.height || getComputedStyle(el).visibility === 'hidden' || el.type === 'hidden') continue;
      el.dataset.hive = els.length + 1;
      const label = (el.innerText || (el.type === 'password' ? '' : el.value) || el.getAttribute('aria-label') || el.placeholder || el.title || '').trim().replace(/\s+/g, ' ').slice(0, 80);
      const what = el.tagName === 'A' ? ` → ${el.href.slice(0, 150)}` : el.type ? ` (${el.type})` : '';
      els.push(`[${els.length + 1}] ${el.tagName.toLowerCase()} ${JSON.stringify(label)}${what}`);
    }
    const text = (document.body?.innerText || '').replace(/\n{3,}/g, '\n\n').slice(0, 30000);
    return `${document.title}\n${location.href}\n\n${text}\n\nElements:\n${els.join('\n')}`.slice(0, 60000);
  }),
  browser_click: ({ tab, i }) => inTab(tab, (i) => {
    const el = document.querySelector(`[data-hive="${i}"]`);
    if (!el) return `There's no element ${i} now: read the page again.`;
    if (document.hasFocus()) el.scrollIntoView({ block: 'center' });
    for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup']) el.dispatchEvent(new MouseEvent(t, { bubbles: true, cancelable: true, view: window }));
    el.click(); return 'Clicked.';
  }, [i]),
  browser_type: ({ tab, i, text, enter }) => inTab(tab, (i, text, enter) => {
    const field = 'input:not([type=hidden]),textarea,[contenteditable=""],[contenteditable=true]';
    const hit = document.querySelector(`[data-hive="${i}"]`);
    if (!hit) return `There's no element ${i} now: read the page again.`;
    const el = hit.matches(field) ? hit : hit.querySelector(field);
    if (!el) return `Element ${i} isn't a text field.`;
    const shown = () => (el.isContentEditable ? el.innerText : el.value);
    if (el.isContentEditable) {
      el.focus({ preventScroll: true });
      document.execCommand('selectAll');
      document.execCommand(text ? 'insertText' : 'delete', false, text);
    } else {
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value').set.call(el, text);
      el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: text }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    }
    if (enter) {
      const key = (type) => { const e = new KeyboardEvent(type, { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true }); for (const k of ['keyCode', 'which']) Object.defineProperty(e, k, { get: () => 13 }); el.dispatchEvent(e); return e; };
      const down = key('keydown'); key('keyup'); if (!down.defaultPrevented) el.form?.requestSubmit();
    }
    return `Typed. The field now shows ${JSON.stringify(shown().slice(0, 200))}.`;
  }, [i, text, !!enter]),
  browser_type_password: async ({ tab, i, site, password, enter, credential_error }) => {
    if (credential_error) throw new Error(credential_error);
    if (typeof password !== 'string') throw new Error('No saved password was delivered.');
    return inTab(tab, (i, site, password, enter) => {
      const psl2 = new Set(['co.uk', 'org.uk', 'ac.uk', 'gov.uk', 'co.jp', 'ne.jp', 'or.jp', 'com.au', 'net.au', 'org.au', 'com.cn', 'com.br', 'co.in', 'co.nz', 'com.tw', 'com.hk', 'com.sg', 'co.kr', 'com.mx', 'com.za', 'co.za']);
      const norm = (h) => h.toLowerCase().replace(/^www\./, '');
      let exp; try { exp = norm(new URL(site.includes('://') ? site : `https://${site}`).hostname); } catch { throw new Error('Invalid login site.'); }
      const cur = norm(location.hostname);
      const okHost = cur === exp || (exp.split('.').length === 2 && !psl2.has(exp) && cur.endsWith(`.${exp}`));
      if (!['https:', 'http:'].includes(location.protocol) || !okHost) throw new Error(`The tab (${cur}) is not on the requested login site (${exp}).`);
      const el = document.querySelector(`[data-hive="${i}"]`);
      if (!(el instanceof HTMLInputElement) || el.type !== 'password') throw new Error('Read the page again and select a password field.');
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, password);
      el.dispatchEvent(typeof InputEvent === 'function' ? new InputEvent('input', { bubbles: true, inputType: 'insertText', data: null }) : new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
      if (enter) {
        const key = (type) => { const e = new KeyboardEvent(type, { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true }); for (const k of ['keyCode', 'which']) Object.defineProperty(e, k, { get: () => 13 }); el.dispatchEvent(e); return e; };
        const down = key('keydown'); key('keyup'); if (!down.defaultPrevented) el.form?.requestSubmit();
      }
      return 'Filled the saved password.';
    }, [i, site, password, !!enter]);
  },
  browser_js: async ({ tab, code }) => { const v = await runJs(tab, code); return v === undefined ? 'Done (no value).' : typeof v === 'string' ? v : JSON.stringify(v, null, 1); },
  browser_screenshot: async ({ tab }) => {
    const t = await chrome.tabs.get(tab);
    return { text: `${t.title}\n${t.url}`, images: [await captureVisible(t, true)] };
  },
  browser_verify: async ({ tab, checks, wait_ms } = {}) => {
    const t = tab
      ? await chrome.tabs.get(tab)
      : ((await chrome.tabs.query({ active: true, currentWindow: true })) || [])[0] || ((await chrome.tabs.query({ active: true })) || [])[0];
    if (!t) throw new Error('No active tab to verify.');
    const waitMs = Math.min(Math.max(0, Number(wait_ms) || 0), 30_000);
    const list = Array.isArray(checks) ? checks : [];
    const [res] = (await chrome.scripting.executeScript({ target: { tabId: t.id }, world: 'MAIN', func: verifyInPage, args: [list, waitMs] })) || [];
    const page = res?.result || { url: t.url || '', title: t.title || '', console_errors: [], failed_requests: [], dom_checks: [] };
    const screenshot = await captureVisible(t, false);
    const summary = {
      url: page.url || t.url || '',
      title: page.title || t.title || '',
      console_errors: page.console_errors || [],
      failed_requests: page.failed_requests || [],
      dom_checks: page.dom_checks || [],
      screenshot: screenshot ? 'attached' : null,
    };
    return { ...summary, screenshot, text: JSON.stringify(summary), ...(screenshot ? { images: [screenshot] } : {}) };
  },
  browser_close: async ({ tab }) => { await chrome.tabs.remove(tab); return 'Closed.'; },
};

async function run(c, call) {
  let result;
  try {
    const f = RUN[call.tool]; if (!f) throw new Error(`This browser has no tool called ${call.tool}.`);
    result = await withTimeout(Promise.resolve(f(call.args || {})), 45_000, call.tool);
    if (typeof result !== 'object' || result === null) result = { text: String(result) };
  } catch (e) { result = { error: String(e?.message || e) }; }
  await api(c, '/api/node/result', { id: call.id, result }).catch(() => {});
}

let running = false, offline = false;
async function loop() {
  if (running) return; running = true;
  let retry = false;
  try {
    let hello = 0;
    for (let c = await conf(); c; c = await conf()) {
      if (Date.now() - hello > 60_000) {
        const ios = c.platform === 'ios' || /iPhone|iPad/.test(navigator.userAgent);
        const engine = c.engine || (!navigator.userAgentData?.brands?.length && /Safari/.test(navigator.userAgent) && !/Chrom/.test(navigator.userAgent) ? 'safari' : 'chromium');
        await api(c, '/api/node/hello', { id: c.id, kind: 'browser', name: c.name, engine, platform: ios ? 'ios' : 'desktop', locks: ios ? ['phone:touch'] : [], version: chrome.runtime.getManifest().version, notes: ios ? NOTES + ' This is mobile Safari. Use phone_open_app to open Safari if iOS has suspended the extension. Coordinate with the phone agent before native touch; both share the phone.' : NOTES, tools: TOOLS });
        hello = Date.now();
      }
      offline = false;
      const call = await api(c, `/api/node/next?id=${encodeURIComponent(c.id)}`);
      if (call) run(c, call);
    }
  } catch (e) {
    console.warn('Hive:', e.message);
    offline = true;
    const c = await conf();
    if (c && await reconnectLocal(c).catch(() => null)) { offline = false; retry = true; }
  } finally { running = false; }
  if (retry) loop();
}
chrome.alarms.create('hive', { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener(() => { here(); loop(); pending(); flushIdeaQueue(); });
chrome.runtime.onStartup?.addListener(() => { here(); loop(); pending(); flushIdeaQueue(); });
chrome.storage.onChanged.addListener((ch) => { if (ch.hive?.newValue) { loop(); flushIdeaQueue(); } if (ch.joining?.newValue) pending(); });
loop();

async function here() {
  const c = await conf();
  if (!c) { await joinLocal().catch(() => {}); return; }
  if ((offline || isP2p(c.server)) && await reconnectLocal(c).catch(() => null)) { offline = false; loop(); }
}
here();

if (!chrome.offscreen) {
  let node;
  p2p.call = (op, ...args) => (node ||= startP2p(storage)).then((n) => n[op](...args)).catch((e) => ({ error: String(e?.message || e) }));
}
chrome.runtime.onMessage.addListener((m, _, reply) => {
  if (m.hiveJoin) { pending().then(() => reply(true)); return true; }
  if (m.saveIdea) { saveIdeaClip(m.tabId, m.linkUrl).then(reply, (e) => reply({ error: String(e?.message || e) })); return true; }
  if (m.p2p === 'load') { storage.load().then(reply); return true; }
  if (m.p2p === 'save') storage.save(m.key, m.value);
  if (m.p2p === 'status') storage.status(m.status);
  if (m.p2p === 'call' && !chrome.offscreen) { p2p.call(m.op, ...m.args).then(reply); return true; }
});

// Generalized Web-Standards Idea Space clipper (selection, semantic post/article, video timestamp, or URL; zero site-specific selectors).
function clipPage(linkUrl) {
  const cleanUrl = (raw) => {
    try {
      const u = new URL(raw || location.href, location.href);
      if (!/^https?:$/.test(u.protocol)) return '';
      for (const k of [...u.searchParams.keys()]) if (/^(utm_.*|fbclid|gclid|igshid|igsh|si|mc_cid|mc_eid|ref_src|ref_url)$/i.test(k)) u.searchParams.delete(k);
      if (u.hash && !u.hash.startsWith('#t=')) u.hash = '';
      return u.href;
    } catch { return ''; }
  };
  const meta = (s) => document.querySelector(s)?.getAttribute('content')?.trim() || '';
  const ld = Array.from(document.querySelectorAll('script[type="application/ld+json"]')).flatMap((el) => {
    try { const v = JSON.parse(el.textContent || ''); return Array.isArray(v) ? v : v?.['@graph'] || [v]; } catch { return []; }
  });
  const sel = String(window.getSelection?.() || '').trim();
  const hovered = Array.from(document.querySelectorAll?.(':hover') || []).reverse().find((n) => n.closest?.('article,[role="article"],[role="listitem"],figure'));
  const focus = (window.getSelection?.()?.anchorNode?.nodeType === 1 ? window.getSelection().anchorNode : window.getSelection?.()?.anchorNode?.parentElement)
    || document.activeElement?.closest?.('article,[role="article"],[role="listitem"],figure')
    || hovered
    || document.querySelector('article,[role="article"],main');
  const item = focus?.closest?.('article,[role="article"],[role="listitem"],figure') || (focus?.matches?.('main') ? focus : null);
  const timeLink = item?.querySelector?.('time')?.closest?.('a[href]')?.href || item?.querySelector?.('a[rel~="bookmark"][href],a[itemprop="url"][href]')?.href;
  const canonical = document.querySelector('link[rel="canonical"][href]')?.href || meta('meta[property="og:url"]');
  const url = cleanUrl(linkUrl || timeLink || canonical || location.href);
  const ldAuthor = ld.find((x) => x?.author)?.author;
  const author = (item?.querySelector?.('a[rel~="author"],[itemprop="author"]')?.textContent || (typeof ldAuthor === 'string' ? ldAuthor : ldAuthor?.name) || meta('meta[name="author"],meta[property="article:author"]') || '').trim();
  const media = document.querySelector('video,audio');
  const sec = media && Number.isFinite(media.currentTime) && media.currentTime >= 1 ? Math.floor(media.currentTime) : 0;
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
  const tid = tabId || (await chrome.tabs.query({ active: true, currentWindow: true }))[0]?.id;
  if (!tid) throw new Error('No active tab to save.');
  const tab = await chrome.tabs.get(tid);
  const clip = (await inTab(tid, clipPage, [linkUrl]).catch(() => null)) || { title: (tab.title || tab.url || '').slice(0, 120), text: [tab.title, tab.url].filter(Boolean).join('\n'), url: tab.url || '', author: '', quote: '', clip_kind: 'url', media_time: '' };
  if (!clip.url && !clip.text) throw new Error('Nothing saveable on this tab.');
  const payload = { kind: 'note', status: 'open', title: clip.title, data: { ...clip, saved_at: Date.now() } };
  const c = await conf();
  if (c) try { return { ok: true, ...(await api(c, '/api/objects', payload)) }; } catch {}
  const { ideaClipQueue = [] } = await chrome.storage.local.get('ideaClipQueue');
  await chrome.storage.local.set({ ideaClipQueue: [...ideaClipQueue.slice(-49), payload] });
  return { ok: true, queued: true };
}

async function flushIdeaQueue() {
  const c = await conf(); if (!c) return;
  const { ideaClipQueue = [] } = await chrome.storage.local.get('ideaClipQueue');
  if (!ideaClipQueue.length) return;
  const rest = [];
  for (const item of ideaClipQueue) try { await api(c, '/api/objects', item); } catch { rest.push(item); }
  await chrome.storage.local.set({ ideaClipQueue: rest });
}
try { chrome.contextMenus?.removeAll?.(() => chrome.contextMenus.create({ id: 'hive-save-idea', title: 'Save to Hive Ideas', contexts: ['page', 'selection', 'link'] })); } catch {}
chrome.contextMenus?.onClicked?.addListener((info, tab) => { if (info.menuItemId === 'hive-save-idea' && tab?.id) saveIdeaClip(tab.id, info.linkUrl || '').catch(() => {}); });
chrome.commands?.onCommand?.addListener((cmd) => { if (cmd === 'save-to-ideas') saveIdeaClip().catch(() => {}); });

let busy = false;
async function pending() {
  const { joining } = await chrome.storage.local.get('joining');
  if (!joining || typeof joining !== 'string' || busy) return;
  busy = true;
  try {
    await joinTicket(joining);
    await chrome.storage.local.remove(['joining', 'pairNote']);
  } catch (e) {
    await chrome.storage.local.set({ pairNote: e.message });
    await chrome.storage.local.remove('joining');
  } finally { busy = false; }
}
pending();

const cache = new Map();
async function pageCode(url) {
  let u; try { u = new URL(url); } catch { return []; }
  const c = await conf();
  if (!c || !/^https?:$/.test(u.protocol) || (!isP2p(c.server) && u.origin === new URL(c.server).origin)) return [];
  const key = `${c.server}/${u.hostname}`, hit = cache.get(key);
  if (hit && Date.now() - hit.at < 30_000) return hit.code;
  const rules = await api(c, `/api/rules?site=${encodeURIComponent(u.hostname)}&node=browser`).catch(() => []);
  const code = rules.filter((r) => r.code).map((r) => { try { return JSON.parse(r.code); } catch { return {}; } });
  cache.set(key, { at: Date.now(), code }); return code;
}
chrome.webNavigation.onCommitted.addListener(async ({ tabId, frameId, url }) => {
  if (frameId) return; loop();
  for (const { css, js, redirect } of await pageCode(url)) {
    if (redirect?.from && redirect?.to && new URL(url).pathname === redirect.from) {
      const cur = await chrome.tabs.get(tabId).catch(() => null);
      await chrome.tabs.update(tabId, cur?.active ? { url: new URL(redirect.to, url).href } : { url: new URL(redirect.to, url).href, active: false }).catch(() => {});
      return;
    }
    if (css) chrome.scripting.insertCSS({ target: { tabId }, css }).catch(() => {});
  }
});
const pageJs = async ({ tabId, frameId, url }) => { if (frameId) return; for (const { js } of await pageCode(url)) if (js) runJs(tabId, js).catch((e) => console.warn('Hive rule:', e.message)); };
chrome.webNavigation.onCompleted.addListener(pageJs);
chrome.webNavigation.onHistoryStateUpdated?.addListener(pageJs);
