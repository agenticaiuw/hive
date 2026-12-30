// Shared Hive server transport and direct HTTPS/HTTP pairing.
export const conf = async () => (await chrome.storage.local.get('hive')).hive;
export const LOCAL = 'http://127.0.0.1:8790';

/** Parse an `https://` or `http://` Hive Server URL or pairing link (`https://host#<code>` or `?code=<code>`). */
export function parseTicket(raw) {
  const s = String(raw || '').trim();
  if (!/^https?:\/\//i.test(s)) return null;
  try {
    const u = new URL(s);
    if (u.protocol !== 'https:' && u.protocol !== 'http:') return null;
    const frag = u.hash.slice(1).trim();
    const rawCode = frag || u.searchParams.get('code') || '';
    const code = rawCode.replace(/^code=/i, '').trim();
    u.hash = '';
    u.search = '';
    return { server: u.href.replace(/\/+$/, ''), code };
  } catch {
    return null;
  }
}

export function serverLabel(server) {
  const s = String(server || '').replace(/\/+$/, '');
  if (s === LOCAL) return 'Local Hive';
  try { return new URL(server).hostname; } catch { return s; }
}

export async function directFetch(server, path, { timeout, signal, ...init } = {}) {
  const ms = Number(timeout) > 0 ? Number(timeout) : 40_000, ac = typeof AbortController === 'function' ? new AbortController() : null;
  let timer, onAbort, timedOut = false;
  try {
    const reqSignal = ac ? ac.signal : (signal || AbortSignal?.timeout?.(ms));
    const done = fetch(server.replace(/\/+$/, '') + path, { ...init, credentials: 'omit', ...(reqSignal ? { signal: reqSignal } : {}) })
      .then(async (r) => ({ status: r.status, headers: Object.fromEntries(r.headers), body: await r.text() }));
    if (!ac || typeof setTimeout !== 'function') return await done;
    done.catch(() => {});
    const raced = new Promise((_, rej) => {
      const fail = (err, to) => { timedOut = timedOut || to; try { ac.abort(err); } catch {} rej(err); };
      timer = setTimeout(() => fail(Object.assign(new Error(`Request timed out after ${Math.round(ms / 1000)}s`), { name: 'TimeoutError', timedOut: true }), true), ms);
      if (signal) {
        const abort = () => fail(signal.reason instanceof Error ? signal.reason : new Error('Request aborted'), false);
        if (signal.aborted) abort(); else { onAbort = abort; signal.addEventListener('abort', onAbort, { once: true }); }
      }
    });
    return await Promise.race([done, raced]);
  } catch (e) {
    return { error: String(e?.message || e), timedOut: Boolean(timedOut || e?.name === 'TimeoutError' || e?.timedOut), aborted: Boolean(signal?.aborted) };
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    if (signal && onAbort) signal.removeEventListener('abort', onAbort);
  }
}

async function request(server, path, init = {}) {
  const r = await directFetch(server, path, init);
  if (r?.error) throw Object.assign(new Error(r.error), r.timedOut ? { name: 'TimeoutError', timedOut: true } : {}, r.aborted ? { aborted: true } : {});
  return new Response(r.status === 204 ? null : r.body, { status: r.status, headers: r.headers });
}

export async function api(c, path, body, method, opts = {}) {
  const r = await request(c.server, path, {
    method: method || (body === undefined ? 'GET' : 'POST'),
    headers: { authorization: `Bearer ${c.token}`, 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    timeout: opts?.timeout || 40_000, signal: opts?.signal,
  });
  if (r.status === 204) return null;
  const j = await r.json().catch(() => ({}));
  if (r.status === 410 && j.moved_to) {
    await chrome.storage.local.set({ joining: j.moved_to, pairNote: 'Your Hive Server moved. Paste its new pairing link if needed.' });
  }
  if (!r.ok) throw Object.assign(new Error(j.error || `Hive answered ${r.status}`), { status: r.status });
  return j;
}

async function probeHealth(base, timeout = 2000) {
  const r = await directFetch(base, '/health', { timeout });
  if (r.status !== 200) return null;
  try { const j = JSON.parse(r.body); return j?.ok === true ? j : null; } catch { return null; }
}

export async function joinLocal() {
  if (!(await probeHealth(LOCAL))) return null;
  try { return await pair(LOCAL, ''); } catch { return null; }
}

/** Auto-heal browser connection whenever the configured server or Local Hive (:8790) comes back or rotates tokens. */
export async function reconnectLocal(c) {
  const configured = c?.server && /^https?:\/\//i.test(c.server) ? c.server.replace(/\/+$/, '') : '';
  const candidates = configured ? [configured] : [];
  if (!candidates.includes(LOCAL)) candidates.push(LOCAL);
  const canRepairLocal = !configured || configured === LOCAL;
  for (const base of candidates) {
    const health = await probeHealth(base);
    if (!health) continue;
    if (c?.token && !(base === LOCAL && health.remote_bridge === true)) {
      const me = await directFetch(base, '/api/me', { headers: { authorization: `Bearer ${c.token}` }, timeout: 3000 });
      try {
        if (me.status === 200 && JSON.parse(me.body).ok === true) {
          const next = { ...c, server: base };
          if (base !== configured) await chrome.storage.local.set({ hive: next, pairNote: '' });
          return next;
        }
      } catch {}
    }
    if (base === LOCAL && (canRepairLocal || health.remote_bridge === true)) {
      try {
        const paired = await pair(base, '');
        await chrome.storage.local.set({ pairNote: '' });
        return paired;
      } catch {}
    }
  }
  return null;
}

export async function joinTicket(raw) {
  const t = parseTicket(raw);
  if (!t) throw new Error('Paste an https:// (or http://) pairing link from Hive → Settings.');
  return pair(t.server, t.code);
}

async function pair(server, code) {
  const brands = (navigator.userAgentData?.brands || []).map((b) => b.brand);
  const safari = !brands.length && /Safari/.test(navigator.userAgent) && !/Chrom/.test(navigator.userAgent);
  const ios = safari && /iPhone|iPad/.test(navigator.userAgent);
  const engine = safari ? 'safari' : 'chromium', platform = ios ? 'ios' : 'desktop';
  const name = safari ? (ios ? 'Safari on iPhone' : 'Safari') : brands.find((b) => !/Not.A.Brand|Chromium/i.test(b)) || 'Chrome';
  const r = await request(server, '/api/pair', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ code, kind: 'browser', name }) });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || `Hive answered ${r.status}`);
  if (!j.token) throw new Error('Hive did not return a browser pairing.');
  const rawServer = typeof j.server === 'string' ? j.server.trim() : '';
  const targetServer = /^https?:\/\//i.test(rawServer) ? rawServer.replace(/\/+$/, '') : server;
  const prev = await conf();
  const c = { server: targetServer, token: j.token, id: prev?.id || `browser-${crypto.randomUUID().slice(0, 8)}`, name, engine, platform };
  await chrome.storage.local.set(prev?.server === targetServer ? { hive: c } : { hive: c, last: [] });
  return c;
}

export const HIVE_FAVICON_HREF = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'%3E%3Cpolygon points='16,2 28,9 28,23 16,30 4,23 4,9' fill='%23111317' stroke='%235b9bf8' stroke-width='3'/%3E%3Ccircle cx='16' cy='16' r='5.5' fill='%235b9bf8'/%3E%3C/svg%3E";

// Self-contained page indicator (serialized via scripting.executeScript): ● title prefix, throttled
// MutationObserver on <head> against SPA overwrites, blue viewport frame, and pill.
// Swaps the tab favicon to a blue hexagon (prefers CSP-proof extension PNG icon, falls back to SVG data URI)
// only on browsers with tab-scoped favicons (Chrome/Chromium/Firefox); skipped on Safari so WebKit never
// caches Hive's icon globally per domain in ~/Library/Safari/Favicon Cache across normal user tabs.
export function badgeAgentPage(label, tabId, _grouped = false, extIconUrl = '', skipFavicon = false, tabMeta = null) {
  if (window.__hiveAgentTakenOver) return;
  const clean = String(label || 'Hive Agent').trim().slice(0, 36) || 'Hive Agent', dotTag = '● ', legacyTag = '[Hive] ';
  const metaObj = tabMeta && typeof tabMeta === 'object' ? tabMeta : {};
  const taskId = Number(metaObj.taskId) || 0, agentId = Number(metaObj.agentId) || 0, keepOpen = Boolean(metaObj.keepOpen);
  const stripTag = (t) => {
    let s = String(t || '');
    while (s.startsWith(dotTag) || s.startsWith(legacyTag)) s = s.startsWith(dotTag) ? s.slice(dotTag.length) : s.slice(legacyTag.length);
    return s;
  };
  const stampIdentity = () => {
    if (window.__hiveAgentTakenOver) return;
    const r = document.documentElement;
    if (r) try { if (r.dataset) { r.dataset.hiveAgentTask = String(taskId || ''); r.dataset.hiveAgentOwned = '1'; } else { r.setAttribute?.('data-hive-agent-task', String(taskId || '')); r.setAttribute?.('data-hive-agent-owned', '1'); } } catch {}
    try {
      if (typeof sessionStorage !== 'undefined' && sessionStorage?.setItem) {
        let prev = null; try { prev = JSON.parse(sessionStorage.getItem('__hive_agent_tab') || 'null'); } catch {}
        sessionStorage.setItem('__hive_agent_tab', JSON.stringify({ taskId: taskId || Number(prev?.taskId) || 0, agentId: agentId || Number(prev?.agentId) || 0, label: clean, keepOpen: keepOpen || Boolean(prev?.keepOpen), openedAt: Number(metaObj.openedAt) || Number(prev?.openedAt) || Date.now() }));
      }
    } catch {}
  };
  const clearIdentity = () => {
    if (window.__hiveHeartbeatTimer) { if (typeof clearInterval === 'function') clearInterval(window.__hiveHeartbeatTimer); delete window.__hiveHeartbeatTimer; }
    try { if (typeof sessionStorage !== 'undefined' && sessionStorage?.removeItem) sessionStorage.removeItem('__hive_agent_tab'); } catch {}
    try { const r = document.documentElement; if (r?.dataset) { delete r.dataset.hiveAgentTask; delete r.dataset.hiveAgentOwned; } r?.removeAttribute?.('data-hive-agent-task'); r?.removeAttribute?.('data-hive-agent-owned'); } catch {}
  };
  const extFav = typeof extIconUrl === 'string' ? extIconUrl.trim() : '';
  const ua = typeof navigator === 'object' && navigator?.userAgent ? String(navigator.userAgent) : '';
  const noFavicon = Boolean(skipFavicon)
    || /^safari-web-extension:/i.test(extFav)
    || (/Safari/i.test(ua) && !/Chrome|Chromium|Edg|Firefox|OPR/i.test(ua));
  const favHref = extFav || "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'%3E%3Cpolygon points='16,2 28,9 28,23 16,30 4,23 4,9' fill='%23111317' stroke='%235b9bf8' stroke-width='3'/%3E%3Ccircle cx='16' cy='16' r='5.5' fill='%235b9bf8'/%3E%3C/svg%3E";
  const favType = extFav && !/\.svg(?:[?#]|$)/i.test(extFav) && !extFav.startsWith('data:image/svg+xml') ? 'image/png' : 'image/svg+xml';
  if (noFavicon) { delete window.__hiveFavHref; delete window.__hiveFavType; }
  else { window.__hiveFavHref = favHref; window.__hiveFavType = favType; }
  const isIconLink = (l) => {
    const r = String(l?.getAttribute?.('rel') || '').trim().toLowerCase();
    return r !== 'hive-orig-icon' && /(?:^|[\s-])icon(?:$|[\s-])/.test(r);
  };
  const restoreFavicons = () => {
    document.getElementById?.('__hive_agent_favicon')?.remove?.();
    for (const l of document.querySelectorAll?.('link[data-hive-orig-rel]') || []) {
      l.setAttribute('rel', l.getAttribute('data-hive-orig-rel') || 'icon');
      l.removeAttribute?.('data-hive-orig-rel');
    }
  };
  const restoreHead = () => {
    if (window.__hiveTabThrottleTimer) { if (typeof clearTimeout === 'function') clearTimeout(window.__hiveTabThrottleTimer); delete window.__hiveTabThrottleTimer; }
    window.__hiveTabTitleObs?.disconnect?.(); delete window.__hiveTabTitleObs; delete window.__hiveTabObsTarget;
    delete window.__hiveFavHref; delete window.__hiveFavType;
    restoreFavicons();
    if (document.title && (document.title.startsWith(dotTag) || document.title.startsWith(legacyTag))) document.title = stripTag(document.title);
  };
  let busy = false, burst = 0, burstAt = 0;
  const ensureTitle = () => {
    if (window.__hiveAgentTakenOver) return;
    const base = stripTag(document.title);
    const next = base ? dotTag + base : `${dotTag}${clean}`;
    if (document.title !== next) document.title = next;
  };
  const ensureFavicon = () => {
    if (noFavicon || window.__hiveAgentTakenOver || !document.head) return;
    const curHref = window.__hiveFavHref || favHref, curType = window.__hiveFavType || favType;
    let mine = document.getElementById?.('__hive_agent_favicon') || null;
    let neutralized = 0;
    for (const l of document.querySelectorAll?.('link[rel~="icon"],link[rel*="icon" i],link[rel="shortcut icon"],link[rel="apple-touch-icon"],link[rel="apple-touch-icon-precomposed"],link[rel="mask-icon"]') || []) {
      if (l === mine || !isIconLink(l)) continue;
      if (!l.getAttribute('data-hive-orig-rel')) l.setAttribute('data-hive-orig-rel', l.getAttribute('rel') || 'icon');
      l.setAttribute('rel', 'hive-orig-icon');
      neutralized++;
    }
    if (!mine) {
      mine = document.createElement('link');
      mine.id = '__hive_agent_favicon';
      mine.setAttribute('rel', 'icon');
      mine.setAttribute('type', curType);
      mine.setAttribute('href', curHref);
      document.head.append(mine);
    } else {
      let changed = false;
      if (mine.getAttribute('rel') !== 'icon') { mine.setAttribute('rel', 'icon'); changed = true; }
      if (mine.getAttribute('type') !== curType) { mine.setAttribute('type', curType); changed = true; }
      if (mine.getAttribute('href') !== curHref) { mine.setAttribute('href', curHref); changed = true; }
      if (changed || neutralized > 0 || mine.parentNode !== document.head) { mine.remove?.(); document.head.append(mine); }
    }
  };
  const ensureOverlay = () => {
    if (window.__hiveAgentTakenOver) return;
    const root = document.documentElement; if (!root) return;
    if (!document.getElementById?.('__hive_agent_style')) {
      const st = document.createElement('style'); st.id = '__hive_agent_style';
      st.textContent = '@keyframes __hivePulse{0%,100%{opacity:1;box-shadow:0 0 0 0 rgba(91,155,248,.6)}50%{opacity:.55;box-shadow:0 0 0 5px rgba(91,155,248,0)}}';
      (document.head || root).append(st);
    }
    if (!document.getElementById?.('__hive_agent_viewport_frame')) {
      const frame = document.createElement('div'); frame.id = '__hive_agent_viewport_frame';
      frame.setAttribute('aria-hidden', 'true');
      frame.setAttribute('style', 'position:fixed;inset:0;pointer-events:none;box-shadow:inset 0 0 0 3px rgba(91,155,248,0.72),inset 0 0 18px rgba(91,155,248,0.16);z-index:2147483646');
      root.append(frame);
    }
    if (!document.getElementById?.('__hive_agent_top_bar')) {
      const bar = document.createElement('div'); bar.id = '__hive_agent_top_bar';
      bar.setAttribute('aria-hidden', 'true');
      bar.setAttribute('style', 'position:fixed;top:0;left:0;right:0;height:2px;z-index:2147483647;pointer-events:none;background:linear-gradient(90deg,#3b82f6,#5b9bf8,#7ab0ff);box-shadow:0 0 10px rgba(91,155,248,.65),0 1px 4px rgba(91,155,248,.45)');
      root.append(bar);
    }
    let el = document.getElementById?.('__hive_agent_tab_badge');
    if (!el) {
      el = document.createElement('div'); el.id = '__hive_agent_tab_badge';
      el.setAttribute('style', 'position:fixed;right:12px;bottom:12px;z-index:2147483647;display:inline-flex;align-items:center;gap:8px;padding:5px 8px 5px 11px;border-radius:999px;background:rgba(17,19,23,.94);color:#f4f4f6;border:1px solid rgba(91,155,248,.42);box-shadow:0 8px 24px rgba(0,0,0,.5);font:500 12px/1 Inter,-apple-system,BlinkMacSystemFont,system-ui,sans-serif;backdrop-filter:blur(10px);-webkit-backdrop-filter:blur(10px)');
      const dot = document.createElement('span'); dot.setAttribute('style', 'width:7px;height:7px;border-radius:50%;background:#5b9bf8;flex:none;animation:__hivePulse 1.8s ease-in-out infinite');
      const txt = document.createElement('span'); txt.className = '__hive_lbl'; txt.setAttribute('style', 'max-width:200px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap');
      const take = document.createElement('button'); take.type = 'button'; take.className = '__hive_takeover'; take.textContent = 'Take over';
      take.setAttribute('title', 'Keep this tab and stop Hive from controlling or auto-closing it');
      take.setAttribute('style', 'border:1px solid rgba(91,155,248,.4);background:rgba(91,155,248,.14);color:#7ab0ff;border-radius:999px;padding:3px 9px;font:600 11px/1.2 inherit;cursor:pointer;white-space:nowrap');
      take.onclick = () => { cleanup(); chrome.runtime?.sendMessage?.({ hiveAgentTab: 'takeover', tabId })?.catch?.(() => {}); };
      const close = document.createElement('button'); close.type = 'button'; close.className = '__hive_close'; close.textContent = 'Close';
      close.setAttribute('aria-label', 'Close agent tab');
      close.setAttribute('style', 'border:0;background:transparent;color:#a1a1aa;border-radius:999px;padding:3px 6px;font:500 11px/1.2 inherit;cursor:pointer;white-space:nowrap');
      close.onclick = () => { chrome.runtime?.sendMessage?.({ hiveAgentTab: 'close', tabId })?.catch?.(() => {}); };
      el.append(dot, txt, take, close); root.append(el);
    }
    const lbl = el.querySelector?.('.__hive_lbl'); if (lbl) lbl.textContent = clean && clean !== 'Hive Agent' ? `Hive: ${clean}` : 'Hive Agent';
  };
  const apply = () => {
    if (busy || window.__hiveAgentTakenOver) return;
    busy = true;
    try {
      stampIdentity();
      ensureTitle();
      ensureFavicon();
      if (document.documentElement && (!document.getElementById?.('__hive_agent_viewport_frame') || !document.getElementById?.('__hive_agent_top_bar') || !document.getElementById?.('__hive_agent_tab_badge'))) ensureOverlay();
      window.__hiveTabTitleObs?.takeRecords?.();
    } finally { busy = false; }
  };
  const isRelevant = (recs) => {
    if (!Array.isArray(recs) || !recs.length) return true;
    if (!document.title || !document.title.startsWith(dotTag)) return true;
    if (document.documentElement && (!document.getElementById?.('__hive_agent_viewport_frame') || !document.getElementById?.('__hive_agent_top_bar') || !document.getElementById?.('__hive_agent_tab_badge'))) return true;
    if (!noFavicon && document.head && !document.getElementById?.('__hive_agent_favicon')) return true;
    for (const r of recs) {
      const t = r?.target, tag = t?.tagName?.toUpperCase?.() || '';
      if (tag === 'TITLE' || t?.parentNode?.tagName?.toUpperCase?.() === 'TITLE') return true;
      if (!noFavicon && tag === 'LINK') return true;
      for (const n of r?.addedNodes || []) { const nt = n?.tagName?.toUpperCase?.() || ''; if (nt === 'TITLE' || (!noFavicon && nt === 'LINK')) return true; }
      for (const n of r?.removedNodes || []) { if (n?.tagName?.toUpperCase?.() === 'TITLE' || (!noFavicon && n?.id === '__hive_agent_favicon')) return true; }
    }
    return false;
  };
  const onMutate = (recs) => {
    if (busy || window.__hiveAgentTakenOver) return;
    if (document.head && window.__hiveTabObsTarget && window.__hiveTabObsTarget !== document.head) ensureObserver();
    if (!isRelevant(recs)) return;
    const now = Date.now();
    if (now - burstAt > 250) { burstAt = now; burst = 0; }
    if (++burst <= 6 || typeof setTimeout !== 'function') { apply(); return; }
    if (window.__hiveTabThrottleTimer) return;
    window.__hiveTabThrottleTimer = setTimeout(() => { delete window.__hiveTabThrottleTimer; burst = 0; apply(); }, 150);
  };
  const unbindLifecycle = () => {
    if (window.__hiveLifecycleFn) {
      document.removeEventListener?.('DOMContentLoaded', window.__hiveLifecycleFn);
      window.removeEventListener?.('load', window.__hiveLifecycleFn);
      delete window.__hiveLifecycleFn;
    }
  };
  const cleanup = () => {
    window.__hiveAgentTakenOver = true;
    unbindLifecycle();
    clearIdentity();
    restoreHead();
    for (const id of ['__hive_agent_tab_badge', '__hive_agent_viewport_frame', '__hive_agent_top_bar', '__hive_agent_style']) document.getElementById?.(id)?.remove?.();
  };
  const ensureHeartbeat = () => {
    if (window.__hiveHeartbeatTimer || typeof setInterval !== 'function' || typeof chrome !== 'object' || !chrome?.runtime?.sendMessage) return;
    window.__hiveHeartbeatTimer = setInterval(() => {
      if (window.__hiveAgentTakenOver) { clearIdentity(); return; }
      try {
        if ('id' in chrome.runtime && !chrome.runtime.id) { cleanup(); return; }
        const href = typeof location === 'object' && location?.href ? String(location.href) : '';
        Promise.resolve(chrome.runtime.sendMessage({ hiveAgentTab: 'heartbeat', tabId, taskId, url: href }))
          .then((res) => { if (res && res.alive === false) cleanup(); })
          .catch(() => { if ('id' in chrome.runtime && !chrome.runtime.id) cleanup(); });
      } catch { if (chrome?.runtime && 'id' in chrome.runtime && !chrome.runtime.id) cleanup(); }
    }, 60_000);
  };
  const ensureObserver = () => {
    const obsTarget = document.head || document.querySelector?.('title') || document.documentElement;
    if (typeof MutationObserver === 'function' && obsTarget && window.__hiveTabObsTarget !== obsTarget) {
      window.__hiveTabTitleObs?.disconnect?.();
      window.__hiveTabTitleObs = new MutationObserver(onMutate);
      window.__hiveTabObsTarget = obsTarget;
      window.__hiveTabTitleObs.observe(obsTarget, noFavicon ? { childList: true, subtree: true, characterData: true } : { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ['rel', 'href'] });
    }
  };
  window.__hiveAgentCleanup = cleanup;
  if (noFavicon) restoreFavicons();
  apply();
  ensureObserver();
  ensureOverlay();
  ensureHeartbeat();
  unbindLifecycle();
  if (document.readyState !== 'complete') {
    const onLifecycle = () => { if (window.__hiveAgentTakenOver) return; apply(); ensureObserver(); ensureOverlay(); };
    window.__hiveLifecycleFn = onLifecycle;
    if (document.readyState === 'loading') document.addEventListener?.('DOMContentLoaded', onLifecycle, { once: true });
    window.addEventListener?.('load', onLifecycle, { once: true });
  }
}

export function unbadgeAgentPage() {
  if (typeof window.__hiveAgentCleanup === 'function') { window.__hiveAgentCleanup(); return; }
  window.__hiveAgentTakenOver = true;
  if (window.__hiveHeartbeatTimer) { if (typeof clearInterval === 'function') clearInterval(window.__hiveHeartbeatTimer); delete window.__hiveHeartbeatTimer; }
  try { if (typeof sessionStorage !== 'undefined' && sessionStorage?.removeItem) sessionStorage.removeItem('__hive_agent_tab'); } catch {}
  try { const r = document.documentElement; if (r?.dataset) { delete r.dataset.hiveAgentTask; delete r.dataset.hiveAgentOwned; } r?.removeAttribute?.('data-hive-agent-task'); r?.removeAttribute?.('data-hive-agent-owned'); } catch {}
  if (window.__hiveLifecycleFn) {
    document.removeEventListener?.('DOMContentLoaded', window.__hiveLifecycleFn);
    window.removeEventListener?.('load', window.__hiveLifecycleFn);
    delete window.__hiveLifecycleFn;
  }
  if (window.__hiveTabThrottleTimer) { if (typeof clearTimeout === 'function') clearTimeout(window.__hiveTabThrottleTimer); delete window.__hiveTabThrottleTimer; }
  window.__hiveTabTitleObs?.disconnect?.(); delete window.__hiveTabTitleObs; delete window.__hiveTabObsTarget;
  delete window.__hiveFavHref; delete window.__hiveFavType;
  for (const id of ['__hive_agent_tab_badge', '__hive_agent_viewport_frame', '__hive_agent_top_bar', '__hive_agent_style', '__hive_agent_favicon']) document.getElementById?.(id)?.remove?.();
  for (const l of document.querySelectorAll?.('link[data-hive-orig-rel]') || []) { l.setAttribute('rel', l.getAttribute('data-hive-orig-rel') || 'icon'); l.removeAttribute?.('data-hive-orig-rel'); }
  let t = String(document.title || '');
  while (t.startsWith('● ') || t.startsWith('[Hive] ')) t = t.startsWith('● ') ? t.slice(2) : t.slice(7);
  if (document.title && document.title !== t) document.title = t;
}
