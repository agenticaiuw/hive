// Toolbar popup: ask Hive about the current page, manage site rules, reconnect via Tailscale, and open the dashboard.
import { api, conf, joinLocal, tailnet } from './hive.js';
import { attachments, sendsOnEnter } from './chat.js';
const $ = (id) => document.getElementById(id);

const desktop = 'http://127.0.0.1:8791/';
async function healthy(root) {
  try { const r = await fetch(new URL('health', root), { credentials: 'omit', redirect: 'error', cache: 'no-store', signal: AbortSignal.timeout(1800) }); return r.ok && (await r.json()).ok === true; }
  catch { return false; }
}
async function desktopMatches(id, origin) {
  if (location.origin !== origin) return false;
  for (let i = 0; i < 5; i++) {
    const r = await fetch('/api/state?view=dashboard', { redirect: 'error', signal: AbortSignal.timeout(3000) });
    if (r.ok) { const { now, nodes } = await r.json(); return nodes.some(n => n.kind === 'browser' && n.id === id && Math.abs(now - n.seen) < 90_000); }
    if (r.status !== 401) break;
    await new Promise(res => setTimeout(res, 250));
  }
  return false;
}
async function dashboardTab(root) {
  return (await chrome.tabs.query({ currentWindow: true })).find(t => { if (!t.url) return false; const u = new URL(t.url); return u.origin + u.pathname === root; });
}
async function openDashboard(c, task = 0) {
  const hash = task ? `#task=${task}` : '';
  const root = new URL('/', c.server).href;
  if (await healthy(root)) { const tab = await dashboardTab(root); return tab ? chrome.tabs.update(tab.id, { active: true, url: root + hash }) : chrome.tabs.create({ url: root + hash }); }
  if (await healthy(desktop)) {
    const existing = await dashboardTab(desktop), tab = existing || await chrome.tabs.create({ url: desktop, active: false });
    let keep = false;
    try {
      for (let i = 0; i < 30 && (await chrome.tabs.get(tab.id)).status !== 'complete'; i++) await new Promise(res => setTimeout(res, 100));
      const [check] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: desktopMatches, args: [c.id, new URL(desktop).origin] });
      if (check?.result) { await chrome.tabs.update(tab.id, { active: true, url: desktop + hash }); keep = true; return; }
    } finally { if (!existing && !keep) await chrome.tabs.remove(tab.id).catch(() => {}); }
  }
  throw new Error('To open this dashboard, connect this computer to the same Tailscale network or open its paired Hive desktop app.');
}

async function show() {
  const c = await conf(); $('main').hidden = !c; if (!c) return;
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  let site = ''; try { site = /^https?:$/.test(new URL(tab.url).protocol) ? new URL(tab.url).hostname : ''; } catch {}
  let sending = false, pollReq = 0;
  const files = attachments({ root: document.body, picker: $('files'), list: $('attachments'), upload: (name, data) => api(c, `/api/files?node=browser&name=${encodeURIComponent(name)}`, { data }), error: message => { $('reply').textContent = message; } });
  $('attach').onclick = () => $('files').click();
  async function waitReply(reqId) {
    for (let i = 0; i < 180 && pollReq === reqId; i++) {
      await new Promise(res => setTimeout(res, 2000));
      if (pollReq !== reqId) return;
      const res = await api(c, `/api/requests/${reqId}`).catch(() => null);
      const st = res?.request?.status;
      if (st && st !== 'new' && st !== 'planning') {
        $('reply').textContent = res.request.reply || 'Orchestrator finished.';
        const ids = (res.tasks || []).map((t) => t.id);
        if (ids.length) { await chrome.storage.local.set({ last: ids }); work(c); }
        return;
      }
    }
  }
  $('ask').onsubmit = async (e) => {
    e.preventDefault(); const draft = $('text').value, batch = files.snapshot(); if (sending || (!draft.trim() && !batch.length)) return;
    sending = true; $('send').disabled = true; $('reply').textContent = batch.length ? 'Uploading…' : 'Sending…';
    try {
      const text = [draft.trim(), await files.text(batch)].filter(Boolean).join('\n\n');
      const r = await api(c, '/api/requests', { text, node: `${c.name} (browser)`, context: { browser: c.id, ...(site ? { site, url: tab.url, title: tab.title } : {}) } });
      if ($('text').value === draft) $('text').value = ''; files.clear(batch);
      $('reply').textContent = 'Sent to Orchestrator — planning…';
      if (r.id) { pollReq = r.id; waitReply(r.id); }
    } catch (err) { $('reply').textContent = err.message; }
    finally { sending = false; $('send').disabled = false; }
  };
  work(c); setInterval(() => work(c), 3000);
  $('text').onkeydown = (e) => { if (sendsOnEnter(e)) { e.preventDefault(); $('ask').requestSubmit(); } };
  if (site) {
    const rules = (await api(c, `/api/rules?site=${encodeURIComponent(site)}`).catch(() => [])).filter((r) => r.scope?.startsWith('site:'));
    $('site').textContent = site;
    $('rules').replaceChildren(...rules.map((r) => {
      const item = document.createElement('div'), lbl = document.createElement('span'), btn = document.createElement('button');
      item.className = 'row'; lbl.textContent = r.text; btn.textContent = '✕'; btn.setAttribute('aria-label', `Delete rule: ${r.text}`);
      btn.onclick = async () => {
        btn.disabled = true; $('rulesNote').textContent = '';
        try { await api(c, `/api/rules/${r.id}`, undefined, 'DELETE'); item.remove(); $('rulesBox').hidden = !$('rules').children.length; }
        catch (err) { $('rulesNote').textContent = err.message; btn.disabled = false; }
      };
      item.append(lbl, btn); return item;
    }));
    $('rulesBox').hidden = !rules.length;
  }
}

// The tasks the last thing sent from here went to.
async function work(c) {
  const { last = [] } = await chrome.storage.local.get('last');
  const tasks = (await Promise.all(last.map((id) => api(c, `/api/tasks/${id}?view=popup`).catch(() => null)))).filter((card) => card?.task);
  $('work').replaceChildren(...tasks.map(({ task, latest, log = [] }) => {
    const excerpt = latest === undefined
      ? log.filter((l) => l.who === 'agent' || l.who === 'needs you' || l.who === 'done').at(-1)?.text
      : latest;
    const row = document.createElement('div'), body = document.createElement('span');
    row.className = 'row'; body.textContent = `Open worker #${task.id} · ${task.title}`; row.role = 'button'; row.tabIndex = 0;
    row.onclick = () => openDashboard(c, task.id).catch(e => { $('reply').textContent = e.message; });
    row.onkeydown = e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); row.click(); } };
    if (excerpt) body.append(Object.assign(document.createElement('small'), { textContent: excerpt.slice(0, 240) }));
    if (task.status === 'working') row.append(Object.assign(document.createElement('i'), { className: 'spin' }));
    row.append(body); return row;
  }));
  $('workBox').hidden = !tasks.length;
}

let signIn = false, session = 'checking', probing = false;
async function checkSession() {
  if (probing) return; probing = true; let timer;
  try {
    const c = await conf(); if (!c) return;
    const req = tailnet.fetch(`${c.server}/api/me`, { headers: { authorization: `Bearer ${c.token}` }, timeout: 5000 });
    const res = await Promise.race([req, new Promise(r => { timer = setTimeout(() => r(null), 7000); })]);
    session = res?.status === 200 && JSON.parse(res.body).ok === true ? 'connected' : 'offline';
  } catch { session = 'offline'; }
  finally { clearTimeout(timer); probing = false; await tailscale(); }
}
async function tailscale() {
  const { hive, tailnet: t, joining, pairNote, serverChoices = [] } = await chrome.storage.local.get(['hive', 'tailnet', 'joining', 'pairNote', 'serverChoices']);
  const url = t?.state !== 'Running' && t?.url, connected = hive && session === 'connected';
  const login = $('loginLink'); login.hidden = !joining || !url || connected; if (!login.hidden) login.href = url;
  $('discover').hidden = !hive || session !== 'offline' || !pairNote;
  $('join').textContent = joining ? 'Retry connection' : t?.state === 'Running' && hive ? 'Reconnect to Hive' : 'Sign in with Tailscale';
  $('join').hidden = !!hive && (connected || session === 'checking');
  const host = hive ? new URL(hive.server).hostname : '';
  $('logo').hidden = !!hive; $('server').textContent = !hive ? 'Connect this browser to your Hive' : connected || session === 'checking' ? '' : `Can’t reach ${host}`;
  $('footer').hidden = !hive; $('host').textContent = connected ? host : '';
  if (hive) $('dashboard').href = new URL('/', hive.server).href;
  if (signIn && url) { signIn = false; chrome.tabs.create({ url }).catch(() => { $('pairNote').textContent = 'Continue sign-in using the link below.'; }); }
  $('pairNote').textContent = connected ? '' : pairNote || (joining ? 'Connecting through Tailscale…' : '');
  $('serverChoices').replaceChildren(...(connected ? [] : serverChoices).map(srv => Object.assign(document.createElement('button'), { textContent: new URL(srv).hostname, onclick: () => join(srv) })));
}
chrome.storage.onChanged.addListener((ch) => { if (ch.hive) location.reload(); else if (ch.tailnet || ch.joining || ch.pairNote || ch.serverChoices) tailscale(); });
tailscale();

async function join(server) {
  signIn = true; $('pairNote').textContent = 'Connecting through Tailscale…';
  if (server === undefined) { const saved = (await conf())?.server; server = saved && /^http:\/\/[^/]+\.ts\.net$/i.test(saved) ? saved : true; }
  await chrome.storage.local.set({ joining: server, pairNote: '', serverChoices: [] });
  chrome.runtime.sendMessage({ hiveJoin: true }).catch(() => {});
  await tailscale();
}
$('join').onclick = () => join();
$('discover').onclick = () => join(true);
$('dashboard').onclick = async (e) => {
  e.preventDefault(); if ($('dashboard').ariaBusy === 'true') return;
  $('dashboard').ariaBusy = 'true'; $('dashboardNote').textContent = 'Opening dashboard…';
  try { await openDashboard(await conf()); window.close(); } catch (err) { $('dashboardNote').textContent = err.message; }
  finally { $('dashboard').ariaBusy = 'false'; }
};
conf().then((c) => c || joinLocal()).catch(() => {});
checkSession(); setInterval(checkSession, 15000); show();
