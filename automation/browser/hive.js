// Shared Hive server transport, local/P2P pairing, and embedded Rust/WASM Iroh client.
export const conf = async () => (await chrome.storage.local.get('hive')).hive;
export const LOCAL = 'http://127.0.0.1:8790';

/** Parse `hive://<id>#<code>`, `hive://<id>?code=<code>`, `iroh://<id>`, or bare 64-hex Iroh EndpointId. */
export function parseTicket(raw) {
  const s = String(raw || '').trim();
  const rest = s.startsWith('hive://') ? s.slice(7) : s.startsWith('iroh://') ? s.slice(7) : s;
  let host = rest, code = '';
  if (rest.includes('#')) { const i = rest.indexOf('#'); host = rest.slice(0, i); code = rest.slice(i + 1); }
  else if (rest.includes('?')) {
    const i = rest.indexOf('?'); host = rest.slice(0, i);
    code = new URLSearchParams(rest.slice(i + 1)).get('code') || '';
  }
  const id = host.replace(/\/+$/, '').toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(id)) return null;
  return { id, code: code.trim() };
}

export const isP2p = (server) => !!parseTicket(server);

export function serverLabel(server) {
  const t = parseTicket(server);
  if (t) return `iroh:${t.id.slice(0, 8)}…`;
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
        return JSON.parse(raw);
      } catch (e) {
        return { error: String(e?.message || e) };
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

export async function joinLocal() {
  const r = await direct(`${LOCAL}/health`, { timeout: 2000 });
  try { if (r.status !== 200 || JSON.parse(r.body).ok !== true) return null; } catch { return null; }
  return pair(LOCAL, '');
}

export async function joinTicket(raw) {
  const s = String(raw || '').trim();
  const t = parseTicket(s);
  if (t) {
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
  const name = safari ? (/iPhone|iPad/.test(navigator.userAgent) ? 'Safari on iPhone' : 'Safari') : brands.find((b) => !/Not.A.Brand|Chromium/i.test(b)) || 'Chrome';
  const r = await request(server, '/api/pair', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ code, kind: 'browser', name }) });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || `Hive answered ${r.status}`);
  if (!j.token) throw new Error('Hive did not return a browser pairing.');
  const prev = await conf();
  const c = { server, token: j.token, id: prev?.id || `browser-${crypto.randomUUID().slice(0, 8)}`, name };
  await chrome.storage.local.set(prev?.server === server ? { hive: c } : { hive: c, last: [] });
  return c;
}
