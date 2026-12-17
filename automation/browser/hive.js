// Shared Hive server transport, local/P2P pairing, and embedded Rust/WASM Iroh client.
export const conf = async () => (await chrome.storage.local.get('hive')).hive;
export const LOCAL = 'http://127.0.0.1:8790';
export const DESKTOP = 'http://127.0.0.1:8791';
const P2P_BLOCKED = "Couldn't connect peer-to-peer on this network (relays may be blocked). Keep Hive Desktop open on this computer to connect automatically.";
const friendlyError = (e) => { const s = String(e?.message || e || ''); return /No addressing information available/i.test(s) ? P2P_BLOCKED : s; };

/** Parse `hive://<id>#<code>`, `hive://<id>?code=<code>`, `iroh://<id>`, or bare 64-hex Iroh EndpointId. */
export function parseTicket(raw) {
  const s = String(raw || '').trim();
  const rest = s.startsWith('hive://') ? s.slice(7) : s.startsWith('iroh://') ? s.slice(7) : s;
  let beforeHash = rest, code = '';
  if (rest.includes('#')) { const i = rest.indexOf('#'); beforeHash = rest.slice(0, i); code = rest.slice(i + 1).split('?')[0]; }
  let host = beforeHash;
  if (beforeHash.includes('?')) {
    const i = beforeHash.indexOf('?'); host = beforeHash.slice(0, i);
    if (!code) code = new URLSearchParams(beforeHash.slice(i + 1)).get('code') || '';
  }
  const id = host.replace(/\/+$/, '').toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(id)) return null;
  return { id, code: code.trim() };
}

export const isP2p = (server) => !!parseTicket(server);

export function serverLabel(server) {
  const t = parseTicket(server);
  if (t) return `iroh:${t.id.slice(0, 8)}…`;
  const s = String(server || '').replace(/\/+$/, '');
  if (s === DESKTOP) return 'Hive Desktop';
  if (s === LOCAL) return 'Local Hive';
  try { return new URL(server).hostname; } catch { return String(server || ''); }
}

export async function startP2p(store) {
  const mod = await import('./p2p/hive_p2p.js');
  const wasmUrl = chrome.runtime.getURL('p2p/hive_p2p_bg.wasm');
  await mod.default({ module_or_path: wasmUrl });
  const state = await store.load();
  const secret = await mod.init(state.secret || '');
  if (secret && secret !== state.secret) store.save('secret', secret);
  store.status({ state: 'Running' });
  return {
    fetch: async (endpointId, path, init = {}) => {
      const method = (init.method || 'GET').toUpperCase();
      const headers = JSON.stringify(init.headers || {});
      const body = init.body == null ? '' : String(init.body);
      const timeout = init.timeout || 40_000;
      let timer;
      try {
        const raw = await Promise.race([
          mod.fetch_p2p(endpointId, method, path, headers, body),
          new Promise((_, rej) => { timer = setTimeout(() => rej(new Error('P2P request timed out.')), timeout); }),
        ]);
        const parsed = JSON.parse(raw);
        return parsed?.error ? { ...parsed, error: friendlyError(parsed.error) } : parsed;
      } catch (e) {
        return { error: friendlyError(e) };
      } finally {
        clearTimeout(timer);
      }
    },
  };
}

export const p2pStorage = {
  load: async () => Object.fromEntries(Object.entries(await chrome.storage.local.get(null)).filter(([k]) => k.startsWith('p2p:')).map(([k, v]) => [k.slice(4), v])),
  save: (k, v) => chrome.storage.local.set({ [`p2p:${k}`]: v }),
  status: (s) => chrome.storage.local.set({ p2p: s }),
};

async function direct(url, { timeout, ...init } = {}) {
  try {
    const r = await fetch(url, { ...init, credentials: 'omit', signal: AbortSignal.timeout(timeout || 40_000) });
    return { status: r.status, headers: Object.fromEntries(r.headers), body: await r.text() };
  } catch (e) { return { error: String(e?.message || e) }; }
}

let opening;
export const p2p = {
  call: async (op, ...args) => {
    await (opening ||= chrome.offscreen?.createDocument({ url: 'offscreen.html', reasons: ['WORKERS'], justification: "Runs Hive's peer-to-peer Iroh client." }).catch(() => {}).finally(() => { opening = null; }));
    return chrome.runtime.sendMessage({ p2p: 'call', op, args });
  },
  fetch: (server, path, init) => {
    const t = parseTicket(server);
    return t ? p2p.call('fetch', t.id, path, init) : direct(server.replace(/\/+$/, '') + path, init);
  },
};

async function request(server, path, { signal, ...init } = {}) {
  const r = await p2p.fetch(server, path, init);
  if (r?.error) throw new Error(friendlyError(r.error));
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
  const r = await direct(`${base}/health`, { timeout });
  if (r.status !== 200) return null;
  try { const j = JSON.parse(r.body); return j?.ok === true ? j : null; } catch { return null; }
}

export async function joinLocal() {
  for (const base of [LOCAL, DESKTOP]) {
    if (!(await probeHealth(base))) continue;
    try { return await pair(base, ''); } catch {}
  }
  return null;
}

export async function switchToDesktop(c) {
  const t = c && parseTicket(c.server);
  if (!t) return null;
  const h = await probeHealth(DESKTOP);
  if (!h?.endpoint_id || String(h.endpoint_id).toLowerCase() !== t.id) return null;
  const me = await direct(`${DESKTOP}/api/me`, { headers: { authorization: `Bearer ${c.token}` }, timeout: 3000 });
  try {
    if (me.status === 200 && JSON.parse(me.body).ok === true) {
      const next = { ...c, server: DESKTOP };
      await chrome.storage.local.set({ hive: next, pairNote: '' });
      return next;
    }
  } catch {}
  return pair(DESKTOP, '').catch(() => null);
}

/** Auto-heal browser connection whenever Hive Desktop (:8791) or Local Hive (:8790) comes back or rotates tokens. */
export async function reconnectLocal(c) {
  if (c && isP2p(c.server)) {
    const sw = await switchToDesktop(c).catch(() => null);
    if (sw) return sw;
  }
  const bases = c?.server === LOCAL ? [LOCAL, DESKTOP] : [DESKTOP, LOCAL];
  for (const base of bases) {
    if (!(await probeHealth(base))) continue;
    if (c?.token) {
      const me = await direct(`${base}/api/me`, { headers: { authorization: `Bearer ${c.token}` }, timeout: 3000 });
      try {
        if (me.status === 200 && JSON.parse(me.body).ok === true) {
          const next = { ...c, server: base };
          await chrome.storage.local.set({ hive: next, pairNote: '' });
          return next;
        }
      } catch {}
    }
    try {
      const paired = await pair(base, '');
      await chrome.storage.local.set({ pairNote: '' });
      return paired;
    } catch {}
  }
  return null;
}

export async function joinTicket(raw) {
  const s = String(raw || '').trim();
  const t = parseTicket(s);
  if (t) {
    const h = await probeHealth(DESKTOP);
    if (h && (!h.endpoint_id || String(h.endpoint_id).toLowerCase() === t.id)) return pair(DESKTOP, t.code);
    if (!t.code) throw new Error('Include the pairing code from Hive → Devices (hive://<id>#<code>).');
    return pair(`iroh://${t.id}`, t.code);
  }
  if (/^https?:\/\//i.test(s)) {
    const i = s.indexOf('#');
    const base = (i >= 0 ? s.slice(0, i) : s).replace(/\/+$/, '');
    const code = i >= 0 ? s.slice(i + 1).replace(/^code=/, '') : '';
    return pair(base, code);
  }
  throw new Error('Paste a Hive pairing link (hive://<id>#<code>) from your Hive Server.');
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
