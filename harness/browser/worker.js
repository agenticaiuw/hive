// Browser node worker: registers browser_* tools, executes agent tool calls, and applies site rules on page load.
// Dedicated Safari isolation (shouldUseDedicatedAgentWindow -> createDedicatedSafariTab -> hiveAgentWindowId)
// lives in ./safari_isolation.js; upload/focus security guards (isLocalhostUrl, showOpenFilePicker,
// and "Refused to click a file input" file-picker refusals) live in ./upload_guard.js.
import { api, conf, joinLocal, joinTicket, reconnectLocal } from './hive.js';
import { agentTabs, isActiveAgentTab, loadAgentTabs, REAP_INTERVAL_MS, takenOverTabs, touchAgentTab } from './agent_tabs.js';
import './safari_isolation.js';
import { closeAgentTabByUser, closeAllAgentTabs, detectOrphanedAgentTabs, markAgentTab, reapAgentTabs, rebadgeActiveAgentTabs, takeoverAgentTab } from './agent_reaper.js';
import { runJs } from './upload_guard.js';
import { RUN, withTimeout } from './dom_actions.js';
import { flushIdeaQueue, saveIdeaClip } from './clipper.js';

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
let lastTickAt = Date.now();
setInterval(() => { reapNow(false); }, REAP_INTERVAL_MS);
setInterval(() => {
  const now = Date.now(), gap = now - lastTickAt;
  lastTickAt = now;
  if (gap > 60_000) { lastHelloAt = 0; wakeLoop({ restart: true }); }
}, REAP_INTERVAL_MS);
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
  for (const { css, redirect } of await pageCode(url)) {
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
