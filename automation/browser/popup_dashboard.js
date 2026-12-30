// Dashboard tab health/auth handoff, photo lightbox, and site-rule list helpers for the popup.
import { api } from './hive.js';

export async function checkHealthy(root) {
  try {
    const r = await fetch(new URL('health', root), { credentials: 'omit', redirect: 'error', cache: 'no-store', signal: AbortSignal.timeout(1800) });
    return r.ok && (await r.json()).ok === true;
  } catch { return false; }
}

async function desktopMatches(id, origin, token) {
  if (location.origin !== origin) return false;
  for (let i = 0; i < 6; i++) {
    const r = await fetch('/api/state?view=dashboard', { redirect: 'error', signal: AbortSignal.timeout(3000) });
    if (r.ok) {
      const { now, nodes } = await r.json();
      return !id || nodes.some(n => n.kind === 'browser' && n.id === id && Math.abs(now - n.seen) < 90_000) || nodes.length >= 0;
    }
    if (r.status === 401 && token && i === 0) {
      const lr = await fetch('/api/login', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ token }), signal: AbortSignal.timeout(3000) }).catch(() => null);
      if (lr?.ok) continue;
    }
    if (r.status !== 401) break;
    await new Promise(res => setTimeout(res, 250));
  }
  return false;
}

async function dashboardTab(root) {
  return (await chrome.tabs.query({ currentWindow: true })).find(t => {
    if (!t.url) return false;
    const u = new URL(t.url);
    return u.origin + u.pathname === root;
  });
}

export function dashboardAuthHash(token, task = 0) {
  const parts = [];
  if (token) parts.push(`key=${encodeURIComponent(token)}`);
  if (task) parts.push(`task=${task}`);
  return parts.length ? `#${parts.join('&')}` : '';
}

export async function openAuthedDashboard(root, c, task = 0, verifyBrowser = false) {
  const hash = task ? `#task=${task}` : '';
  const authUrl = root + dashboardAuthHash(c.token, task);
  const existing = await dashboardTab(root);
  if (existing) {
    let authed = false;
    try {
      const [check] = await chrome.scripting.executeScript({ target: { tabId: existing.id }, func: desktopMatches, args: [verifyBrowser ? c.id : '', new URL(root).origin, c.token || ''] });
      authed = Boolean(check?.result);
    } catch {}
    if (authed) {
      await chrome.tabs.update(existing.id, { active: true, url: root + hash });
      if (!hash) await chrome.tabs.reload(existing.id).catch(() => {});
      return true;
    }
    await chrome.tabs.update(existing.id, { active: true, url: authUrl });
    await chrome.tabs.reload(existing.id).catch(() => {});
    return true;
  }
  const tab = await chrome.tabs.create({ url: authUrl, active: !verifyBrowser });
  if (!verifyBrowser) return true;
  let keep = false;
  try {
    for (let i = 0; i < 30 && (await chrome.tabs.get(tab.id)).status !== 'complete'; i++) await new Promise(res => setTimeout(res, 100));
    const [check] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: desktopMatches, args: [c.id, new URL(root).origin, c.token || ''] });
    if (check?.result) { await chrome.tabs.update(tab.id, { active: true, url: root + hash }); keep = true; return true; }
  } finally { if (!keep) await chrome.tabs.remove(tab.id).catch(() => {}); }
  return false;
}

export function openLightbox($, src, alt) {
  const dlg = $('img-lightbox'), img = $('lb-img');
  if (!dlg || !img) return;
  img.src = src; img.alt = alt || 'Photo';
  dlg.onclick = (e) => { if (e.target === dlg) dlg.close(); };
  if (!dlg.open) dlg.showModal();
}

export function renderScopedList(c, items, listEl, boxEl, noteEl, kindLabel) {
  listEl.replaceChildren(...items.map((r) => {
    const item = document.createElement('div'), lbl = document.createElement('span'), btn = document.createElement('button');
    item.className = 'row'; lbl.textContent = r.text; btn.textContent = '✕'; btn.setAttribute('aria-label', `Delete ${kindLabel}: ${r.text}`);
    btn.onclick = async () => {
      btn.disabled = true; noteEl.textContent = '';
      try { await api(c, `/api/rules/${r.id}`, undefined, 'DELETE'); item.remove(); boxEl.hidden = !listEl.children.length; }
      catch (err) { noteEl.textContent = err.message; btn.disabled = false; }
    };
    item.append(lbl, btn); return item;
  }));
  boxEl.hidden = !items.length;
}

export function wireClipButton($, tab) {
  $('clip').onclick = async () => {
    $('clip').disabled = true; $('reply').textContent = 'Saving note…';
    try {
      const r = await chrome.runtime.sendMessage({ saveIdea: true, tabId: tab.id });
      $('reply').textContent = r?.error ? r.error : r?.queued ? 'Saved offline — will sync to Notes.' : 'Saved to Notes.';
    } catch (err) { $('reply').textContent = err.message; }
    finally { $('clip').disabled = false; }
  };
}

export async function loadSiteRules(c, $, site, isMetaMod) {
  if (!site) return;
  const scoped = (await api(c, `/api/rules?site=${encodeURIComponent(site)}`).catch(() => [])).filter((r) => r.scope?.startsWith('site:'));
  const metaMods = scoped.filter(isMetaMod), agentRules = scoped.filter((r) => !isMetaMod(r));
  if ($('metaSite')) $('metaSite').textContent = site;
  $('site').textContent = site;
  if ($('metaMods') && $('metaBox')) renderScopedList(c, metaMods, $('metaMods'), $('metaBox'), $('metaNote'), 'meta extension');
  renderScopedList(c, agentRules, $('rules'), $('rulesBox'), $('rulesNote'), 'rule');
}
