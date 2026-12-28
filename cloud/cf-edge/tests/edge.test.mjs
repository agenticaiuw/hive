import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import crypto from 'node:crypto';
import zlib from 'node:zlib';
import { DatabaseSync } from 'node:sqlite';

import { handleEdgeRequest, HiveEdgeHubDO } from '../src/index.ts';

class MockWebSocket {
  constructor() {
    this.peer = null; this.sent = []; this.listeners = new Map(); this.attachment = null;
    this.readyState = 1; this.closed = false; this.onPeerMessage = null; this.onPeerClose = null;
  }
  accept() {}
  serializeAttachment(value) { this.attachment = structuredClone(value); }
  deserializeAttachment() { return this.attachment; }
  addEventListener(event, fn) { if (!this.listeners.has(event)) this.listeners.set(event, []); this.listeners.get(event).push(fn); }
  send(data) {
    if (this.closed) throw new Error('socket closed');
    if (this.peer) {
      this.peer.sent.push(data);
      for (const fn of this.peer.listeners.get('message') || []) fn({ data });
      if (this.peer.onPeerMessage) this.peer.onPeerMessage(data);
    }
  }
  close(code = 1000, reason = '') {
    if (this.closed) return;
    this.closed = true; this.readyState = 3; this.closeCode = code; this.closeReason = reason;
    if (this.peer && !this.peer.closed) {
      this.peer.closed = true; this.peer.readyState = 3; this.peer.closeCode = code; this.peer.closeReason = reason;
      for (const fn of this.peer.listeners.get('close') || []) fn({ code, reason });
      if (this.peer.onPeerClose) this.peer.onPeerClose();
    }
  }
  popJson() { assert.ok(this.sent.length > 0, 'expected at least one WebSocket message'); return JSON.parse(this.sent.shift()); }
}

class MockWebSocketPair {
  constructor() { const a = new MockWebSocket(), b = new MockWebSocket(); a.peer = b; b.peer = a; this[0] = a; this[1] = b; }
}
globalThis.WebSocketPair = MockWebSocketPair;

function createMockD1(d1Rows) {
  const db = new DatabaseSync(':memory:');
  const wrapStmt = (query, vals = []) => ({
    bind(...nextVals) { return wrapStmt(query, nextVals); },
    async run() {
      if (/insert into hive_apps/i.test(query)) d1Rows.set(vals[0], { slug: vals[0], title: vals[1], description: vals[2], version: vals[3], is_public: vals[4], updated_at: vals[5] });
      else if (/delete from hive_apps/i.test(query)) d1Rows.delete(vals[0]);
      db.prepare(query).run(...vals);
      return { success: true };
    },
    async first() { return db.prepare(query).get(...vals) || null; },
    async all() { return { results: db.prepare(query).all(...vals) }; },
  });
  return { async exec(query) { db.exec(query); }, prepare(query) { return wrapStmt(query); } };
}

function createTestEnv(token = 'edge-secret-token', { d1 = true, r2 = true, hostGraceMs = undefined } = {}) {
  const sqlite = new DatabaseSync(':memory:'), taggedSockets = new Map(), r2Store = new Map(), d1Rows = new Map();
  let hubInstance = null, doFetchCount = 0;
  const ctx = {
    storage: {
      sql: {
        exec(query, ...bindings) {
          const stmt = sqlite.prepare(query);
          if (/^\s*select\b/i.test(query)) { const rows = stmt.all(...bindings); return { toArray: () => rows, one: () => rows[0] }; }
          stmt.run(...bindings); return { toArray: () => [] };
        },
      },
      async get() { return undefined; }, async put() {}, async delete() { return false; },
    },
    acceptWebSocket(ws, tags = []) {
      taggedSockets.set(ws, new Set(tags));
      ws.onPeerMessage = (data) => { void hubInstance.webSocketMessage(ws, data); };
      ws.onPeerClose = () => { taggedSockets.delete(ws); void hubInstance.webSocketClose(ws); };
    },
    getWebSockets(tag) {
      const out = [];
      for (const [ws, tags] of taggedSockets.entries()) if (!ws.closed && (!tag || tags.has(tag))) out.push(ws);
      return out;
    },
  };
  const env = {
    EDGE_TOKEN: token,
    HIVE_EDGE_MODE: 'single-path',
    ...(hostGraceMs !== undefined ? { HOST_GRACE_MS: hostGraceMs } : {}),
    ASSETS: r2 ? {
      async put(key, value) { r2Store.set(key, String(value)); },
      async get(key) { if (!r2Store.has(key)) return null; const val = r2Store.get(key); return { text: async () => val }; },
      async delete(key) { r2Store.delete(key); },
    } : undefined,
    DB: d1 ? createMockD1(d1Rows) : undefined,
    HIVE_HUB: {
      idFromName(name) { return name; },
      get() { if (!hubInstance) hubInstance = new HiveEdgeHubDO(ctx, env); return { fetch: (req) => { doFetchCount += 1; return hubInstance.fetch(req); } }; },
    },
  };
  return { env, r2Store, d1Rows, getDoFetchCount: () => doFetchCount };
}

test('wrangler.jsonc and package.json configure Workers Free Tier SQLite HiveEdgeHubDO', () => {
  const cfg = JSON.parse(fs.readFileSync(new URL('../wrangler.jsonc', import.meta.url), 'utf8'));
  const pkg = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
  assert.equal(cfg.name, 'hive-edge'); assert.equal(cfg.main, 'src/index.ts');
  assert.equal(cfg.durable_objects.bindings[0].name, 'HIVE_HUB'); assert.equal(cfg.durable_objects.bindings[0].class_name, 'HiveEdgeHubDO');
  assert.deepEqual(cfg.migrations[0].new_sqlite_classes, ['HiveEdgeHubDO']);
  assert.equal(cfg.vars.HIVE_EDGE_MODE, 'single-path'); assert.equal(pkg.name, 'hive-cf-edge'); assert.equal(pkg.type, 'module');
});

test('health endpoint is public while device tunnel and publish routes enforce EDGE_TOKEN', async () => {
  const { env } = createTestEnv('top-secret');
  const healthRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/health'), env);
  assert.equal(healthRes.status, 200);
  const health = await healthRes.json();
  assert.equal(health.ok, true); assert.equal(health.service, 'hive-edge'); assert.equal(health.free_tier, true); assert.equal(health.sqlite_do, true);
  for (const [method, path] of [['GET', '/api/status'], ['POST', '/api/publish'], ['GET', '/ws/host'], ['GET', '/ws/client'], ['POST', '/api/marketplace/publish'], ['DELETE', '/api/marketplace/bundles/demo']]) {
    const denied = await handleEdgeRequest(new Request(`https://hive-edge.example.workers.dev${path}`, { method }), env);
    assert.equal(denied.status, 401, `expected 401 for unauthenticated ${method} ${path}`);
  }
  const okStatus = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/status', { headers: { authorization: 'Bearer top-secret' } }), env);
  assert.equal(okStatus.status, 200);
  const st = await okStatus.json();
  assert.equal(st.sqlite_do, true); assert.equal(st.d1_bound, true); assert.equal(st.r2_bound, true);
});

test('authenticated device WebSocket tunnel routes ping/pong, RPC requests, and offline 503', async () => {
  const { env } = createTestEnv('dev-tok'), auth = { authorization: 'Bearer dev-tok' };
  const hostRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/host?device=mac-1&name=MacBook&platform=macos', { headers: auth }), env);
  const clientRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/client?device=iphone-1&name=iPhone&platform=ios', { headers: auth }), env);
  assert.equal(hostRes.status, 101); assert.equal(clientRes.status, 101);
  const hostWs = hostRes.webSocket, clientWs = clientRes.webSocket;
  const status = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/status', { headers: auth }), env)).json();
  assert.equal(status.hosts_connected, 1); assert.equal(status.clients_connected, 1);
  clientWs.send(JSON.stringify({ type: 'ping', ts: 12345 }));
  const pong = clientWs.popJson(); assert.equal(pong.type, 'pong'); assert.equal(pong.ts, 12345); assert.equal(typeof pong.edge_ts, 'number');
  clientWs.send(JSON.stringify({ type: 'rpc_req', id: 'req-42', method: 'GET', path: '/api/state' }));
  const forwarded = hostWs.popJson(); assert.equal(forwarded.type, 'rpc_req'); assert.equal(forwarded.id, 'req-42'); assert.equal(forwarded.from, 'iphone-1');
  hostWs.send(JSON.stringify({ type: 'rpc_res', id: 'req-42', status: 200, body: { tasks: 3 } }));
  const reply = clientWs.popJson(); assert.equal(reply.type, 'rpc_res'); assert.equal(reply.id, 'req-42'); assert.equal(reply.status, 200); assert.deepEqual(reply.body, { tasks: 3 });
  hostWs.close();
  clientWs.send(JSON.stringify({ type: 'rpc_req', id: 'req-43', method: 'GET', path: '/api/state' }));
  const offline = clientWs.popJson(); assert.equal(offline.type, 'rpc_res'); assert.equal(offline.status, 503); assert.match(offline.error, /offline/i);
});

test('published app serves HTML, syncs multiplayer room WebSockets, mirrors D1/R2, and exports portable bundle', async () => {
  const { env, r2Store, d1Rows } = createTestEnv('pub-tok'), auth = { authorization: 'Bearer pub-tok', 'content-type': 'application/json' };
  const pubRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/publish', {
    method: 'POST', headers: auth,
    body: JSON.stringify({ slug: 'trivia-night', title: 'Trivia Night', description: 'Live multiplayer quiz hosted on the owner free Cloudflare account.', html: '<!doctype html><html><head><title>Trivia</title></head><body><h1>Trivia</h1></body></html>', state: { round: 1, scores: { alice: 10 } }, public: true }),
  }), env);
  assert.equal(pubRes.status, 200);
  const pub = await pubRes.json();
  assert.equal(pub.ok, true); assert.equal(pub.slug, 'trivia-night'); assert.equal(pub.version, 1); assert.equal(pub.url, '/app/trivia-night'); assert.equal(pub.ws_url, '/app/trivia-night/ws'); assert.equal(pub.export_url, '/api/export/trivia-night');
  assert.ok(r2Store.has('apps/trivia-night/index.html')); assert.equal(d1Rows.get('trivia-night')?.title, 'Trivia Night');
  const htmlRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/app/trivia-night'), env);
  assert.equal(htmlRes.status, 200);
  const html = await htmlRes.text();
  assert.ok(html.includes('window.hiveEdge = api;')); assert.ok(html.includes('/app/trivia-night/ws')); assert.ok(htmlRes.headers.get('content-security-policy')?.includes("default-src 'self'"));
  const wsResA = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/app/trivia-night/ws?peer=alice&name=Alice'), env);
  const wsResB = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/app/trivia-night/ws?peer=bob&name=Bob'), env);
  assert.equal(wsResA.status, 101); assert.equal(wsResB.status, 101);
  const peerA = wsResA.webSocket, peerB = wsResB.webSocket;
  const syncA = peerA.popJson(); assert.equal(syncA.type, 'sync'); assert.equal(syncA.version, 1); assert.equal(syncA.state.round, 1);
  const presenceA = peerA.popJson(); assert.equal(presenceA.type, 'presence'); assert.equal(presenceA.peers, 2);
  const syncB = peerB.popJson(); assert.equal(syncB.type, 'sync'); assert.equal(syncB.peers, 2);
  peerA.send(JSON.stringify({ type: 'state_patch', patch: { round: 2, scores: { bob: 15 } } }));
  await new Promise((r) => setTimeout(r, 15));
  const updA = peerA.popJson(), updB = peerB.popJson();
  assert.equal(updA.type, 'state_update'); assert.equal(updB.type, 'state_update'); assert.equal(updB.version, 2); assert.deepEqual(updB.state, { round: 2, scores: { alice: 10, bob: 15 } });
  peerA.send(JSON.stringify({ type: 'broadcast', payload: { buzzer: 'alice' } }));
  const msgB = peerB.popJson(); assert.equal(msgB.type, 'message'); assert.equal(msgB.from, 'alice'); assert.deepEqual(msgB.payload, { buzzer: 'alice' });
  const exportRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/export/trivia-night'), env);
  assert.equal(exportRes.status, 200);
  const bundle = await exportRes.json();
  assert.equal(bundle.format, 'hive-portable-app-v1'); assert.equal(bundle.zero_lock_in, true); assert.equal(bundle.version, 2);
  for (const file of ['index.html', 'state.json', 'server.mjs', 'package.json', 'Dockerfile', 'README.md']) assert.ok(typeof bundle.files[file] === 'string' && bundle.files[file].length > 10);
  assert.deepEqual(JSON.parse(bundle.files['state.json']), { round: 2, scores: { alice: 10, bob: 15 } });
  assert.equal(bundle.sha256, crypto.createHash('sha256').update(bundle.files['index.html']).digest('hex'));
  assert.ok(bundle.files.Dockerfile.includes('FROM node:22-alpine'));
  const htmlExportRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/export/trivia-night?format=html'), env);
  assert.equal(htmlExportRes.status, 200); assert.match(htmlExportRes.headers.get('content-disposition') || '', /trivia-night\.html/);
  const delRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/apps/trivia-night', { method: 'DELETE', headers: { authorization: 'Bearer pub-tok' } }), env);
  assert.equal(delRes.status, 200); assert.equal(r2Store.has('apps/trivia-night/index.html'), false); assert.equal(d1Rows.has('trivia-night'), false);
});

test('private apps require auth on app, room WebSocket, state, and export routes while HTTP state patches broadcast', async () => {
  const { env } = createTestEnv('priv-tok'), auth = { authorization: 'Bearer priv-tok', 'content-type': 'application/json' };
  const pub = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/publish', { method: 'POST', headers: auth, body: JSON.stringify({ slug: 'team-notes', title: 'Team Notes', html: '<div>Private board</div>', state: { count: 0 }, public: false }) }), env);
  assert.equal(pub.status, 200);
  for (const path of ['/app/team-notes', '/app/team-notes/ws', '/app/team-notes/state', '/api/export/team-notes']) {
    assert.equal((await handleEdgeRequest(new Request(`https://hive-edge.example.workers.dev${path}`), env)).status, 401);
  }
  const ws = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/app/team-notes/ws?token=priv-tok'), env)).webSocket;
  assert.equal(ws.popJson().type, 'sync');
  const patchRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/app/team-notes/state', { method: 'POST', headers: auth, body: JSON.stringify({ count: 7 }) }), env);
  assert.equal(patchRes.status, 200); assert.equal(ws.popJson().state.count, 7);
});

test('HTTP-over-WebSocket host tunnel forwards Hive API calls, chunks large bodies, and returns instant 503 offline', async () => {
  const { env } = createTestEnv('tun-tok');
  const off = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/state', { headers: { authorization: 'Bearer hive-device-tok' } }), env);
  assert.equal(off.status, 503); assert.equal((await off.json()).host_offline, true);
  const hostWs = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/host?device=vm-1&name=linux-vm&platform=linux', { headers: { authorization: 'Bearer tun-tok' } }), env)).webSocket;
  assert.equal((await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/health'), env)).json()).host_online, true);
  hostWs.onPeerMessage = (raw) => {
    const m = JSON.parse(raw);
    if (m.type === 'http_req' && m.path === '/api/state?v=1') hostWs.send(JSON.stringify({ type: 'http_res', id: m.id, status: 200, headers: { 'content-type': 'application/json', etag: '"e1"' }, body_b64: Buffer.from(JSON.stringify({ ok: true, auth: m.headers.authorization })).toString('base64') }));
    else if (m.type === 'http_req' && m.path === '/api/files/big') {
      hostWs.send(JSON.stringify({ type: 'http_res_start', id: m.id, status: 200, headers: { 'content-type': 'application/octet-stream' } }));
      hostWs.send(JSON.stringify({ type: 'http_res_chunk', id: m.id, data_b64: Buffer.from('hello ').toString('base64') }));
      hostWs.send(JSON.stringify({ type: 'http_res_chunk', id: m.id, data_b64: Buffer.from('cloudflare-edge').toString('base64') }));
      hostWs.send(JSON.stringify({ type: 'http_res_end', id: m.id }));
    } else if (m.type === 'http_req' && m.path === '/api/apps') hostWs.send(JSON.stringify({ type: 'http_res', id: m.id, status: 200, headers: { 'content-type': 'application/json' }, body_b64: Buffer.from('{"source":"hive-host"}').toString('base64') }));
    else if (m.type === 'http_req' && m.path === '/app/airpods-hifi-audio') hostWs.send(JSON.stringify({ type: 'http_res', id: m.id, status: 200, headers: { 'content-type': 'text/html; charset=utf-8' }, body_b64: Buffer.from('<h1>AirPods Hi-Fi Audio</h1>').toString('base64') }));
    else if (m.type === 'http_req' && m.method === 'DELETE' && m.path === '/api/apps/airpods-hifi-audio') hostWs.send(JSON.stringify({ type: 'http_res', id: m.id, status: 200, headers: { 'content-type': 'application/json' }, body_b64: Buffer.from('{"ok":true,"deleted_on_host":true}').toString('base64') }));
  };
  const r1 = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/state?v=1', { headers: { authorization: 'Bearer hive-device-tok' } }), env);
  assert.equal(r1.status, 200); assert.equal(r1.headers.get('etag'), '"e1"'); assert.deepEqual(await r1.json(), { ok: true, auth: 'Bearer hive-device-tok' });
  const rBig = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/files/big'), env);
  assert.equal(await rBig.text(), 'hello cloudflare-edge');
  const rApps = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/apps', { headers: { authorization: 'Bearer hive-device-tok' } }), env);
  assert.equal((await rApps.json()).source, 'hive-host');
  const rHostApp = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/app/airpods-hifi-audio', { headers: { authorization: 'Bearer hive-device-tok' } }), env);
  assert.equal(rHostApp.status, 200); assert.match(await rHostApp.text(), /AirPods Hi-Fi Audio/);
  const rHostDel = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/apps/airpods-hifi-audio', { method: 'DELETE', headers: { authorization: 'Bearer hive-device-tok' } }), env);
  assert.equal(rHostDel.status, 200); assert.equal((await rHostDel.json()).deleted_on_host, true);
  hostWs.onPeerMessage = () => {};
  const inflight = handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/node/poll'), env);
  hostWs.close();
  assert.equal((await inflight).status, 503);
});

test('marketplace publish strips PII, secrets, local home paths, and personal state_json with verified sha256 on D1+R2', async () => {
  const { env, r2Store, getDoFetchCount } = createTestEnv('mkt-tok', { d1: true, r2: true });
  const auth = { authorization: 'Bearer mkt-tok', 'content-type': 'application/json' };
  const unauthPub = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/publish', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ app: { slug: 'x', html: '<h1>x</h1>' } }) }), env);
  assert.equal(unauthPub.status, 401);
  const unauthDel = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/bundles/video-trimmer', { method: 'DELETE' }), env);
  assert.equal(unauthDel.status, 401);
  const dirtyHtml = [
    '<h1>Video Trimmer</h1>',
    '<p>Email alice.smith@example.com or call (608) 555-0199 / +1-415-555-2671</p>',
    '<pre>/Users/you/projects/secret.mp4 /home/example/.env C:\\Users\\example\\Documents\\notes.txt</pre>',
    '<script>const h="Bearer eyJhbGciOiJIUzI1NiJ9.payload123456.sig123456",a="sk-proj-secret1234567890",g="gh' + 'p_1234567890abcdef1234567890abcdef1234",s="xox' + 'b-123456789012-123456789012-abcdefghijklmnop",k="AKIA' + 'IOSFODNN7EXAMPLE";</script>',
  ].join('\n');
  const pubRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/publish', {
    method: 'POST', headers: auth,
    body: JSON.stringify({
      app: {
        slug: 'video-trimmer', title: 'Video Trimmer for alice.smith@example.com', description: 'Trim video clips visually with FFmpeg',
        html: dirtyHtml, kind: 'interface', category: 'media', tags: ['video', 'editing'], oss_engines: ['ffmpeg'], author: 'community-dev',
        state_json: JSON.stringify({ personal_notes: 'do not leak', account: 'alice.smith@example.com' }),
      },
      rules: [{ text: 'Never hardcode /Users/you/creds or sk-live1234567890', scope: 'project:video-trimmer' }],
      permissions: ['files'],
    }),
  }), env);
  assert.equal(pubRes.status, 200);
  const pub = await pubRes.json();
  assert.equal(pub.ok, true); assert.equal(pub.slug, 'video-trimmer'); assert.equal(pub.url, '/api/marketplace/bundles/video-trimmer');
  assert.equal(pub.storage, 'd1+r2'); assert.ok(pub.stripped_count >= 12, `expected >= 12 stripped, got ${pub.stripped_count}`);
  assert.match(pub.sha256, /^[0-9a-f]{64}$/);
  assert.ok(r2Store.has('marketplace/bundles/video-trimmer.hive-addon.json'));
  assert.equal(getDoFetchCount(), 0, 'D1+R2 marketplace publish should bypass Durable Object');

  const dlRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/bundles/video-trimmer'), env);
  assert.equal(dlRes.status, 200);
  assert.equal(dlRes.headers.get('content-type'), 'application/json; charset=utf-8');
  assert.equal(dlRes.headers.get('x-hive-sha256'), pub.sha256);
  assert.equal(dlRes.headers.get('cache-control'), 'public, max-age=300');
  const bundleText = await dlRes.text();
  assert.equal(crypto.createHash('sha256').update(bundleText).digest('hex'), pub.sha256);
  for (const leaked of ['alice.smith@example.com', '555-0199', '555-2671', '/Users/you', '/home/example', 'C:\\Users\\example', 'eyJhbGci', 'sk-proj-secret', 'sk-live1234', 'gh' + 'p_1234567890', 'xoxb-123456', 'AKIA' + 'IOSFODNN7EXAMPLE', 'personal_notes', 'state_json']) {
    assert.equal(bundleText.includes(leaked), false, `bundle leaked sensitive token: ${leaked}`);
  }
  const bundle = JSON.parse(bundleText);
  assert.equal(bundle.format, 'hive-addon-v1'); assert.equal(bundle.app.state_json, undefined);
  assert.ok(bundle.app.html.includes('~/projects/secret.mp4')); assert.ok(bundle.app.html.includes('~/.env')); assert.ok(bundle.app.html.includes('~\\Documents\\notes.txt'));
  assert.deepEqual(bundle.permissions, ['files']);
});

test('marketplace FTS5 search, index.json, voting, vote preservation on re-publish, and delete work on D1+R2', async () => {
  const { env, r2Store } = createTestEnv('fts-tok', { d1: true, r2: true });
  const auth = { authorization: 'Bearer fts-tok', 'content-type': 'application/json' };
  const publish = (app) => handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/publish', { method: 'POST', headers: auth, body: JSON.stringify({ app }) }), env);
  assert.equal((await publish({ slug: 'video-trimmer', title: 'Video Trimmer', description: 'Fast clip cutter', tags: ['video', 'clips'], oss_engines: ['ffmpeg'], html: '<h1>Trimmer</h1>' })).status, 200);
  assert.equal((await publish({ slug: 'video-studio', title: 'Video Studio', description: 'Visual clip timeline', tags: ['video', 'clips'], oss_engines: ['ffmpeg'], html: '<h1>Studio</h1>' })).status, 200);
  assert.equal((await publish({ slug: 'audio-deck', title: 'Audio Deck', description: 'Mix tracks exported from video projects', tags: ['audio'], oss_engines: ['sox'], html: '<h1>Audio</h1>' })).status, 200);

  assert.equal((await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/vote/missing', { method: 'POST' }), env)).status, 404);
  const v1 = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/vote/video-studio', { method: 'POST' }), env)).json();
  const v2 = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/vote/video-studio', { method: 'POST' }), env)).json();
  const v3 = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/vote/video-trimmer', { method: 'POST' }), env)).json();
  assert.equal(v1.votes, 1); assert.equal(v2.votes, 2); assert.equal(v3.votes, 1);

  const idx = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/index.json'), env)).json();
  assert.equal(idx.ok, true); assert.equal(idx.storage, 'd1+r2'); assert.equal(idx.registry, 'https://hive-edge.example.workers.dev/api/marketplace/index.json');
  assert.deepEqual(idx.addons.map((a) => a.slug), ['video-studio', 'video-trimmer', 'audio-deck']);

  const search = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/search?q=video'), env)).json();
  assert.equal(search.ok, true); assert.equal(search.storage, 'd1+r2');
  assert.deepEqual(search.addons.map((a) => a.slug), ['video-studio', 'video-trimmer', 'audio-deck']);

  assert.equal((await publish({ slug: 'video-studio', title: 'Video Studio v2', description: 'Updated clip timeline', tags: ['video', 'clips'], oss_engines: ['ffmpeg'], html: '<h1>Studio v2</h1>' })).status, 200);
  const afterRepub = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/index.json'), env)).json();
  assert.equal(afterRepub.addons.find((a) => a.slug === 'video-studio').votes, 2);

  const delRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/bundles/video-trimmer', { method: 'DELETE', headers: { authorization: 'Bearer fts-tok' } }), env);
  assert.equal(delRes.status, 200); assert.equal(r2Store.has('marketplace/bundles/video-trimmer.hive-addon.json'), false);
  assert.equal((await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/bundles/video-trimmer'), env)).status, 404);
  const searchAfterDel = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/search?q=trimmer'), env)).json();
  assert.equal(searchAfterDel.addons.length, 0);
});

test('marketplace falls back cleanly to DO SQLite when D1 and R2 are unbound', async () => {
  const { env } = createTestEnv('do-tok', { d1: false, r2: false });
  const auth = { authorization: 'Bearer do-tok', 'content-type': 'application/json' };
  assert.equal((await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/publish', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ app: { slug: 'clip-pad', html: '<h1>Clip</h1>' } }) }), env)).status, 401);
  const pubRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/publish', {
    method: 'POST', headers: auth,
    body: JSON.stringify({ app: { slug: 'clip-pad', title: 'Clip Pad', description: 'Zero-config scratchpad for /Users/you/clips', html: '<p>Token ghp_secret1234567890abcd</p>', tags: ['notes', 'clips'], state_json: '{"secret":true}' } }),
  }), env);
  assert.equal(pubRes.status, 200);
  const pub = await pubRes.json();
  assert.equal(pub.ok, true); assert.equal(pub.storage, 'do-sqlite'); assert.ok(pub.stripped_count >= 3);

  const idx = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/index.json'), env)).json();
  assert.equal(idx.ok, true); assert.equal(idx.storage, 'do-sqlite'); assert.equal(idx.addons.length, 1); assert.equal(idx.addons[0].slug, 'clip-pad');
  const qRes = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/search?q=clips'), env)).json();
  assert.equal(qRes.storage, 'do-sqlite'); assert.equal(qRes.addons[0].slug, 'clip-pad');

  const dlRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/bundles/clip-pad'), env);
  assert.equal(dlRes.status, 200); assert.equal(dlRes.headers.get('x-hive-sha256'), pub.sha256); assert.equal(dlRes.headers.get('cache-control'), 'public, max-age=300');
  const txt = await dlRes.text();
  assert.equal(crypto.createHash('sha256').update(txt).digest('hex'), pub.sha256);
  assert.equal(txt.includes('/Users/you'), false); assert.equal(txt.includes('ghp_secret'), false); assert.equal(txt.includes('state_json'), false);

  const vote = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/vote/clip-pad', { method: 'POST' }), env)).json();
  assert.equal(vote.ok, true); assert.equal(vote.votes, 1);
  assert.equal((await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/bundles/clip-pad', { method: 'DELETE' }), env)).status, 401);
  const del = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/bundles/clip-pad', { method: 'DELETE', headers: { authorization: 'Bearer do-tok' } }), env);
  assert.equal(del.status, 200); assert.equal((await del.json()).storage, 'do-sqlite');
  assert.equal((await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/marketplace/bundles/clip-pad'), env)).status, 404);
});

test('HiveEdgeHubDO transparently decompresses x-hive-edge-gzip tunnel responses and strips the internal header', async () => {
  const { env } = createTestEnv('gz-tok');
  const hostWs = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/host?device=vm-gz&name=host&platform=linux', { headers: { authorization: 'Bearer gz-tok' } }), env)).webSocket;
  const payload = { ok: true, items: Array.from({ length: 120 }, (_, i) => ({ id: i + 1, title: `Task #${i + 1}`, status: 'open' })) };
  const rawJson = JSON.stringify(payload), gzBuf = zlib.gzipSync(Buffer.from(rawJson, 'utf8'));
  assert.ok(gzBuf.length + 64 < rawJson.length);
  hostWs.onPeerMessage = (raw) => {
    const m = JSON.parse(raw);
    if (m.type === 'http_req' && m.path === '/api/state') hostWs.send(JSON.stringify({ type: 'http_res', id: m.id, status: 200, headers: { 'content-type': 'application/json; charset=utf-8', 'x-hive-edge-gzip': '1', 'x-custom': 'ok' }, body_b64: gzBuf.toString('base64') }));
  };
  const res = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/state', { headers: { authorization: 'Bearer hive-device-tok' } }), env);
  assert.equal(res.status, 200); assert.equal(res.headers.get('x-hive-edge-gzip'), null); assert.equal(res.headers.get('content-encoding'), null);
  assert.equal(res.headers.get('content-type'), 'application/json; charset=utf-8'); assert.equal(res.headers.get('x-custom'), 'ok');
  const text = await res.text();
  assert.equal(text, rawJson); assert.deepEqual(JSON.parse(text), payload);
});

test('/phone/device WebSocket relay enforces host auth (401), tunnels bidirectional + chunked frames, and handles clean close', async () => {
  const { env } = createTestEnv('phone-edge-tok');
  // 1. Offline host -> 503
  const offRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/phone/device', { headers: { upgrade: 'websocket', authorization: 'Bearer valid-phone-key' } }), env);
  assert.equal(offRes.status, 503); assert.equal((await offRes.json()).host_offline, true);

  // Connect host tunnel
  const hostWs = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/host?device=vm-phone&name=host&platform=linux', { headers: { authorization: 'Bearer phone-edge-tok' } }), env)).webSocket;
  const hostEvents = [];
  let activePhoneId = null;
  const rxChunks = new Map();
  hostWs.onPeerMessage = (raw) => {
    const m = JSON.parse(raw);
    hostEvents.push(m);
    if (m.type === 'ws_open') {
      if (m.headers?.authorization !== 'Bearer valid-phone-key') {
        hostWs.send(JSON.stringify({ type: 'ws_open_res', id: m.id, status: 401, headers: { 'content-type': 'application/json' }, body_b64: Buffer.from(JSON.stringify({ error: 'Invalid iPhone key.' })).toString('base64') }));
      } else {
        activePhoneId = m.id;
        hostWs.send(JSON.stringify({ type: 'ws_open_res', id: m.id, status: 101 }));
      }
    } else if (m.type === 'ws_msg') {
      hostWs.send(JSON.stringify({ type: 'ws_msg', id: m.id, data: JSON.stringify({ echo: JSON.parse(m.data) }) }));
    } else if (m.type === 'ws_msg_start') {
      rxChunks.set(m.id, []);
    } else if (m.type === 'ws_msg_chunk') {
      rxChunks.get(m.id)?.push(Buffer.from(m.data_b64, 'base64'));
    } else if (m.type === 'ws_msg_end') {
      const full = Buffer.concat(rxChunks.get(m.id) || []).toString('utf8');
      rxChunks.delete(m.id);
      hostWs.send(JSON.stringify({ type: 'ws_msg', id: m.id, data: JSON.stringify({ big_len: full.length }) }));
    }
  };

  // 2. Missing / bad phone token -> 401 without upgrading
  const badRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/phone/device', { headers: { upgrade: 'websocket', authorization: 'Bearer wrong-key' } }), env);
  assert.equal(badRes.status, 401);
  assert.deepEqual(await badRes.json(), { error: 'Invalid iPhone key.' });
  assert.equal(badRes.webSocket, undefined);

  // 3. Valid token without Upgrade: websocket -> 426 + host receives ws_close cleanup
  const noUpRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/phone/device', { headers: { authorization: 'Bearer valid-phone-key' } }), env);
  assert.equal(noUpRes.status, 426);
  assert.ok(hostEvents.some((e) => e.type === 'ws_close' && e.id === activePhoneId));

  // 4. Valid token + Upgrade: websocket -> 101 + headers forwarded + bidirectional roundtrip
  const okRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/phone/device', {
    headers: { upgrade: 'websocket', authorization: 'Bearer valid-phone-key', 'x-hive-version': '1.2.3', 'x-hive-build': '42' },
  }), env);
  assert.equal(okRes.status, 101);
  const openEvt = hostEvents.filter((e) => e.type === 'ws_open').at(-1);
  assert.equal(openEvt.path, '/phone/device');
  assert.equal(openEvt.headers['x-hive-version'], '1.2.3');
  assert.equal(openEvt.headers['x-hive-build'], '42');
  const phoneWs = okRes.webSocket;
  const st = await (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/status', { headers: { authorization: 'Bearer phone-edge-tok' } }), env)).json();
  assert.equal(st.tunnels_connected, 1);

  // Small text/JSON frame roundtrip
  phoneWs.send(JSON.stringify({ id: '7', status: 200, body: '{"ready":true}' }));
  assert.deepEqual(phoneWs.popJson(), { echo: { id: '7', status: 200, body: '{"ready":true}' } });

  // Large (>350 KiB) chunked frame phone -> host -> phone
  const bigStr = JSON.stringify({ id: '8', status: 200, body: 'A'.repeat(420_000) });
  phoneWs.send(bigStr);
  assert.deepEqual(phoneWs.popJson(), { big_len: bigStr.length });

  // Large chunked frame host -> phone
  const hugeFromHost = JSON.stringify({ id: '9', payload: 'B'.repeat(400_000) });
  const rawBytes = Buffer.from(hugeFromHost, 'utf8');
  hostWs.send(JSON.stringify({ type: 'ws_msg_start', id: activePhoneId }));
  hostWs.send(JSON.stringify({ type: 'ws_msg_chunk', id: activePhoneId, data_b64: rawBytes.subarray(0, 200_000).toString('base64') }));
  hostWs.send(JSON.stringify({ type: 'ws_msg_chunk', id: activePhoneId, data_b64: rawBytes.subarray(200_000).toString('base64') }));
  hostWs.send(JSON.stringify({ type: 'ws_msg_end', id: activePhoneId }));
  assert.equal(phoneWs.popJson().payload.length, 400_000);

  // Clean phone disconnect -> host receives ws_close
  phoneWs.close();
  assert.ok(hostEvents.some((e) => e.type === 'ws_close' && e.id === activePhoneId));

  // 5. Host restart within 15s grace window keeps iPhone tunnel open and replays ws_open in-place
  const okRes2 = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/phone/device', {
    headers: { upgrade: 'websocket', authorization: 'Bearer valid-phone-key', 'x-hive-version': '1.2.4', 'x-hive-build': '99' },
  }), env);
  assert.equal(okRes2.status, 101);
  const survivingPhoneWs = okRes2.webSocket;
  const survivingTunId = activePhoneId;
  hostWs.close();
  assert.equal(survivingPhoneWs.closed, false, 'iPhone tunnel must remain open during 15s host grace window');
  // Frame sent by phone while host is restarting is queued and delivered upon rebind
  survivingPhoneWs.send(JSON.stringify({ id: 'grace-1', status: 200, body: '{"queued":true}' }));
  assert.equal(survivingPhoneWs.closed, false);

  const rebindEvents = [];
  const hostWs2 = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/host?device=vm-phone&name=host&platform=linux', { headers: { authorization: 'Bearer phone-edge-tok' } }), env)).webSocket;
  hostWs2.onPeerMessage = (raw) => {
    const m = JSON.parse(raw);
    rebindEvents.push(m);
    if (m.type === 'ws_open') hostWs2.send(JSON.stringify({ type: 'ws_open_res', id: m.id, status: 101 }));
    else if (m.type === 'ws_msg') hostWs2.send(JSON.stringify({ type: 'ws_msg', id: m.id, data: JSON.stringify({ rebound_echo: JSON.parse(m.data) }) }));
  };
  await new Promise((r) => setTimeout(r, 15));
  const replayed = rebindEvents.find((e) => e.type === 'ws_open' && e.id === survivingTunId);
  assert.ok(replayed, 'DO must replay ws_open with original wsId when host reconnects within grace window');
  assert.equal(replayed.path, '/phone/device');
  assert.equal(replayed.headers.authorization, 'Bearer valid-phone-key');
  assert.equal(replayed.headers['x-hive-version'], '1.2.4');
  assert.equal(replayed.headers['x-hive-build'], '99');
  assert.equal(survivingPhoneWs.closed, false);
  // Queued frame during grace window + fresh bidirectional frames work on the exact same phone WebSocket
  assert.deepEqual(survivingPhoneWs.popJson(), { rebound_echo: { id: 'grace-1', status: 200, body: '{"queued":true}' } });
  survivingPhoneWs.send(JSON.stringify({ id: 'grace-2', status: 200, body: '{"live":true}' }));
  assert.deepEqual(survivingPhoneWs.popJson(), { rebound_echo: { id: 'grace-2', status: 200, body: '{"live":true}' } });
  hostWs2.close();
  survivingPhoneWs.close();

  // 6. Grace window expiry with 0 hosts closes surviving iPhone tunnels with 1001; non-101 rebind also closes tunnel
  const { env: expEnv } = createTestEnv('phone-exp-tok', { hostGraceMs: 40 });
  const expHost = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/host?device=vm-exp&name=host&platform=linux', { headers: { authorization: 'Bearer phone-exp-tok' } }), expEnv)).webSocket;
  expHost.onPeerMessage = (raw) => {
    const m = JSON.parse(raw);
    if (m.type === 'ws_open') expHost.send(JSON.stringify({ type: 'ws_open_res', id: m.id, status: 101 }));
  };
  const expPhone = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/phone/device', {
    headers: { upgrade: 'websocket', authorization: 'Bearer valid-phone-key' },
  }), expEnv)).webSocket;
  assert.equal(expPhone.closed, false);
  expHost.close();
  assert.equal(expPhone.closed, false, 'tunnel stays open before grace timer expires');
  await new Promise((r) => setTimeout(r, 70));
  assert.equal(expPhone.closed, true, 'tunnel closes once grace timer expires with 0 hosts');
  assert.equal(expPhone.closeCode, 1001);

  // 7. Reconnecting host rejecting rebind (status 401) closes surviving tunnel cleanly
  const { env: rejEnv } = createTestEnv('phone-rej-tok', { hostGraceMs: 5000 });
  const rejHost1 = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/host?device=vm-rej&name=host&platform=linux', { headers: { authorization: 'Bearer phone-rej-tok' } }), rejEnv)).webSocket;
  rejHost1.onPeerMessage = (raw) => { const m = JSON.parse(raw); if (m.type === 'ws_open') rejHost1.send(JSON.stringify({ type: 'ws_open_res', id: m.id, status: 101 })); };
  const rejPhone = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/phone/device', { headers: { upgrade: 'websocket', authorization: 'Bearer valid-phone-key' } }), rejEnv)).webSocket;
  rejHost1.close();
  assert.equal(rejPhone.closed, false);
  const rejHost2 = (await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/host?device=vm-rej&name=host&platform=linux', { headers: { authorization: 'Bearer phone-rej-tok' } }), rejEnv)).webSocket;
  rejHost2.onPeerMessage = (raw) => { const m = JSON.parse(raw); if (m.type === 'ws_open') rejHost2.send(JSON.stringify({ type: 'ws_open_res', id: m.id, status: 401 })); };
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(rejPhone.closed, true, 'tunnel must close if reconnected host rejects ws_open rebind');
  rejHost2.close();
});

test('HEAD and Range 206 media responses preserve Content-Length, Content-Range, and Accept-Ranges', async () => {
  const { env } = createTestEnv('media-edge-tok');
  const hostUp = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/ws/host?token=media-edge-tok&id=host-media&name=VM', {
    headers: { upgrade: 'websocket' },
  }), env);
  assert.equal(hostUp.status, 101);
  const hostWs = hostUp.webSocket;
  hostWs.addEventListener('message', (ev) => {
    const msg = JSON.parse(String(ev.data));
    if (msg.type !== 'http_req') return;
    if (msg.method === 'HEAD') {
      hostWs.send(JSON.stringify({
        type: 'http_res', id: msg.id, status: 200,
        headers: { 'content-type': 'video/mp4', 'content-length': '2623614', 'accept-ranges': 'bytes' },
        body_b64: '',
      }));
    } else if (msg.headers?.range === 'bytes=0-3') {
      hostWs.send(JSON.stringify({
        type: 'http_res', id: msg.id, status: 206,
        headers: { 'content-type': 'video/mp4', 'content-range': 'bytes 0-3/2623614', 'accept-ranges': 'bytes' },
        body_b64: Buffer.from('ftyp').toString('base64'),
      }));
    }
  });
  const headRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/files/demo.mp4', { method: 'HEAD' }), env);
  assert.equal(headRes.status, 200);
  assert.equal(headRes.headers.get('content-length'), '2623614');
  assert.equal(headRes.headers.get('accept-ranges'), 'bytes');
  assert.equal((await headRes.arrayBuffer()).byteLength, 0);

  const rangeRes = await handleEdgeRequest(new Request('https://hive-edge.example.workers.dev/api/files/demo.mp4', { headers: { range: 'bytes=0-3' } }), env);
  assert.equal(rangeRes.status, 206);
  assert.equal(rangeRes.headers.get('content-range'), 'bytes 0-3/2623614');
  assert.equal(rangeRes.headers.get('accept-ranges'), 'bytes');
  assert.equal(await rangeRes.text(), 'ftyp');
  hostWs.close();
});
