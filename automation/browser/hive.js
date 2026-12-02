// Shared Hive server transport, local/tailnet pairing, and embedded Go/WASM Tailscale node.
export const conf = async () => (await chrome.storage.local.get('hive')).hive;
export const LOCAL = 'http://127.0.0.1:8790';
const local = (url) => { try { return new URL(url).origin === LOCAL; } catch { return false; } };

export async function startTailnet(store) {
  await import('./wasm_exec.js');
  const go = new Go();
  const wasm = await (await fetch(chrome.runtime.getURL('tailnet.wasm'))).arrayBuffer();
  go.run((await WebAssembly.instantiate(wasm, go.importObject)).instance);
  const state = await store.load();
  if (!state.hostname) store.save('hostname', (state.hostname = `hive-browser-${crypto.randomUUID().slice(0, 8)}`));
  const err = hiveTailnet.start({ getState: (k) => state[k] || '', setState: (k, v) => { state[k] = v; store.save(k, v); } }, state.hostname, store.status);
  if (err) throw new Error(err);
  return { fetch: (url, init) => hiveTailnet.fetch(url, init), peers: async () => hiveTailnet.peers() };
}

export const tailnetStorage = {
  load: async () => Object.fromEntries(Object.entries(await chrome.storage.local.get(null)).filter(([k]) => k.startsWith('ts:')).map(([k, v]) => [k.slice(3), v])),
  save: (k, v) => chrome.storage.local.set({ [`ts:${k}`]: v }),
  status: (s) => chrome.storage.local.set({ tailnet: s }),
};

async function direct(url, { timeout, ...init } = {}) {
  try {
    const r = await fetch(url, { ...init, credentials: 'omit', signal: AbortSignal.timeout(timeout || 40_000) });
    return { status: r.status, headers: Object.fromEntries(r.headers), body: await r.text() };
  } catch (e) { return { error: String(e?.message || e) }; }
}

let opening;
export const tailnet = {
  call: async (op, ...args) => {
    await (opening ||= chrome.offscreen?.createDocument({ url: 'offscreen.html', reasons: ['WORKERS'], justification: "Runs Tailscale's client to reach Hive." }).catch(() => {}).finally(() => { opening = null; }));
    return chrome.runtime.sendMessage({ tailnet: 'call', op, args });
  },
  fetch: (url, init) => (local(url) ? direct(url, init) : tailnet.call('fetch', url, init)),
  peers: () => tailnet.call('peers'),
};

async function request(url, { signal, ...init }) {
  const r = await tailnet.fetch(url, init);
  if (r?.error) throw new Error(r.error);
  return new Response(r.status === 204 ? null : r.body, { status: r.status, headers: r.headers });
}

export async function api(c, path, body, method) {
  const r = await request(c.server + path, {
    method: method || (body === undefined ? 'GET' : 'POST'),
    headers: { authorization: `Bearer ${c.token}`, 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(40_000),
  });
  if (r.status === 204) return null;
  const j = await r.json().catch(() => ({}));
  if (r.status === 410 && j.moved_to) {
    await chrome.storage.local.set({ joining: j.moved_to === 'auto' ? true : j.moved_to, pairNote: 'Your Hive Server moved. Reconnecting…' });
  }
  if (!r.ok) throw new Error(j.error || `Hive answered ${r.status}`);
  return j;
}

export async function findServer(selected) {
  const peers = await tailnet.peers();
  if (peers?.error) throw new Error(peers.error);
  const failures = [];
  const matches = await Promise.all(peers.map(async (p) => {
    const host = p.dnsName.replace(/\.$/, '') || p.ips[0];
    if (!p.online || !/^hive(?:-\d+)?$/i.test(p.hostName) || !host) return;
    const server = `http://${host}`;
    if (selected && server !== selected) return;
    try { const r = await request(`${server}/health`, { timeout: 5000 }); if (r.ok && (await r.json()).ok === true) return server; }
    catch (err) { failures.push(`${host}: ${err.message || err}`); }
  }));
  const servers = [...new Set(matches.filter(Boolean))].sort();
  if (!servers.length && failures.length) throw Object.assign(new Error(`Hive connection failed. ${failures.sort()[0]}. Retrying…`), { again: true });
  if (servers.length > 1) throw Object.assign(new Error('Choose your Hive Server.'), { servers });
  return servers[0] || null;
}

export async function joinLocal() {
  const r = await direct(`${LOCAL}/health`, { timeout: 2000 });
  try { if (r.status !== 200 || JSON.parse(r.body).ok !== true) return null; } catch { return null; }
  return pair(LOCAL);
}

export async function joinTailnet(selected) {
  const server = await findServer(selected);
  if (!server) throw Object.assign(new Error('Looking for your Hive Server… Make sure it is on and signed in to the same Tailscale account.'), { again: true });
  return pair(server);
}

async function pair(server) {
  const brands = (navigator.userAgentData?.brands || []).map((b) => b.brand);
  const safari = !brands.length && /Safari/.test(navigator.userAgent) && !/Chrom/.test(navigator.userAgent);
  const name = safari ? (/iPhone|iPad/.test(navigator.userAgent) ? 'Safari on iPhone' : 'Safari') : brands.find((b) => !/Not.A.Brand|Chromium/i.test(b)) || 'Chrome';
  const r = await request(`${server}/api/pair/tailnet`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ kind: 'browser', name }) });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || `Hive answered ${r.status}`);
  if (!j.token) throw new Error('Hive did not return a browser pairing.');
  const prev = await conf();
  const c = { server, token: j.token, id: prev?.id || `browser-${crypto.randomUUID().slice(0, 8)}`, name };
  await chrome.storage.local.set(prev?.server === server ? { hive: c } : { hive: c, last: [] });
  return c;
}
