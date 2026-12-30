// Session health probing, pairing UI, disconnect, and dashboard button wiring for the popup.
import { conf, directFetch, joinLocal, reconnectLocal, serverLabel } from './hive.js';
import { dashboardAuthHash } from './popup_dashboard.js';

export function initPairing({ $, pairHint, openDashboard }) {
  let session = 'checking', probing = false, retryTimer = 0;

  async function renderPair() {
    const { hive, joining, pairNote } = await chrome.storage.local.get(['hive', 'joining', 'pairNote']);
    const connected = hive && session === 'connected';
    const showForm = !hive || session === 'offline';
    $('ticketForm').hidden = !showForm;
    $('join').disabled = !!joining;
    $('join').textContent = joining ? 'Connecting…' : 'Connect';
    const host = hive ? serverLabel(hive.server) : '';
    $('logo').hidden = !!hive;
    $('server').textContent = !hive ? 'Connect this browser to your Hive' : connected || session === 'checking' ? '' : `Can’t reach ${host}`;
    $('footer').hidden = !hive;
    $('host').textContent = connected ? host : '';
    if ($('disconnect')) $('disconnect').hidden = !hive;
    if (hive) $('dashboard').href = new URL('/', hive.server).href + dashboardAuthHash(hive.token);
    $('pairNote').textContent = connected ? '' : pairNote || (joining ? 'Connecting…' : !hive ? pairHint : '');
  }

  async function checkSession() {
    if (probing) return; probing = true; let timer;
    try {
      let c = await conf();
      if (!c) { c = await joinLocal().catch(() => null); if (!c) return; }
      try {
        const req = directFetch(c.server, '/api/me', { headers: { authorization: `Bearer ${c.token}` }, timeout: 5000 });
        const res = await Promise.race([req, new Promise(r => { timer = setTimeout(() => r(null), 7000); })]);
        session = res?.status === 200 && JSON.parse(res.body).ok === true ? 'connected' : 'offline';
      } catch { session = 'offline'; }
      if (session === 'offline' && await reconnectLocal(c).catch(() => null)) session = 'connected';
    } finally {
      clearTimeout(timer); probing = false; await renderPair();
      clearTimeout(retryTimer);
      if (session !== 'connected') retryTimer = setTimeout(checkSession, 3000);
    }
  }

  chrome.storage.onChanged.addListener((ch) => {
    if (ch.hive) { checkSession(); renderPair(); }
    else if (ch.joining || ch.pairNote) renderPair();
  });
  renderPair();
  if ($('disconnect')) $('disconnect').onclick = async () => {
    await chrome.storage.local.remove(['hive', 'joining', 'pairNote']);
    session = 'offline';
    renderPair();
  };
  $('ticketForm').onsubmit = async (e) => {
    e.preventDefault();
    const ticket = $('ticket').value.trim();
    if (!ticket) { $('pairNote').textContent = 'Paste an https:// pairing link from Hive → Settings.'; return; }
    $('pairNote').textContent = 'Connecting…';
    await chrome.storage.local.set({ joining: ticket, pairNote: '' });
    chrome.runtime.sendMessage({ hiveJoin: true }).catch(() => {});
    await renderPair();
  };
  $('dashboard').onclick = async (e) => {
    e.preventDefault(); if ($('dashboard').ariaBusy === 'true') return;
    $('dashboard').ariaBusy = 'true'; $('dashboardNote').textContent = 'Opening dashboard…';
    try { await openDashboard(await conf()); window.close(); } catch (err) { $('dashboardNote').textContent = err.message; }
    finally { $('dashboard').ariaBusy = 'false'; }
  };
  checkSession(); setInterval(checkSession, 15000);
}
