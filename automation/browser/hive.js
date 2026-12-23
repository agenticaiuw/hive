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

export async function directFetch(server, path, { timeout, ...init } = {}) {
  try {
    const r = await fetch(server.replace(/\/+$/, '') + path, { ...init, credentials: 'omit', signal: AbortSignal.timeout(timeout || 40_000) });
    return { status: r.status, headers: Object.fromEntries(r.headers), body: await r.text() };
  } catch (e) { return { error: String(e?.message || e) }; }
}

async function request(server, path, { signal, ...init } = {}) {
  const r = await directFetch(server, path, init);
  if (r?.error) throw new Error(r.error);
  return new Response(r.status === 204 ? null : r.body, { status: r.status, headers: r.headers });
}

export async function api(c, path, body, method) {
  const r = await request(c.server, path, {
    method: method || (body === undefined ? 'GET' : 'POST'),
    headers: { authorization: `Bearer ${c.token}`, 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(40_000),
  });
  if (r.status === 204) return null;
  const j = await r.json().catch(() => ({}));
  if (r.status === 410 && j.moved_to) {
    await chrome.storage.local.set({ joining: j.moved_to, pairNote: 'Your Hive Server moved. Paste its new pairing link if needed.' });
  }
  if (!r.ok) throw new Error(j.error || `Hive answered ${r.status}`);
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
  const candidates = [];
  if (c?.server && /^https?:\/\//i.test(c.server)) candidates.push(c.server.replace(/\/+$/, ''));
  if (!candidates.includes(LOCAL)) candidates.push(LOCAL);
  for (const base of candidates) {
    if (!(await probeHealth(base))) continue;
    if (c?.token) {
      const me = await directFetch(base, '/api/me', { headers: { authorization: `Bearer ${c.token}` }, timeout: 3000 });
      try {
        if (me.status === 200 && JSON.parse(me.body).ok === true) {
          const next = { ...c, server: base };
          await chrome.storage.local.set({ hive: next, pairNote: '' });
          return next;
        }
      } catch {}
    }
    if (base === LOCAL) {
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
  const prev = await conf();
  const c = { server, token: j.token, id: prev?.id || `browser-${crypto.randomUUID().slice(0, 8)}`, name, engine, platform };
  await chrome.storage.local.set(prev?.server === server ? { hive: c } : { hive: c, last: [] });
  return c;
}
