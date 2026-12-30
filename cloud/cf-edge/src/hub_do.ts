/** HiveEdgeHubDO: Cloudflare Workers Free Tier SQLite Durable Object + D1/R2 Add-on Marketplace. */

import type { AppRecord, D1DatabaseLike, D1PreparedStatementLike, DurableObjectNamespaceLike, DurableObjectStateLike, DurableObjectStorageLike, EdgeEnv, EdgeWebSocket, MarketplaceAddonMeta, PendingHttp, PendingWsOpen, PendingWsRebind, R2BucketLike, SocketMeta, SqlCursor, SqlStorage, TunnelOrigin } from './edge_shared.ts';
import { DEFAULT_CSP, HOST_GRACE_MS, MAX_APP_BYTES, buildPortableBundle, buildPortableServerSource, cleanSlug, injectEdgeRuntime, isAuthorized, jsonRes, mergeState, safeJsonObject, sha256Hex, timingSafeEqualStr, wsUpgradeResponse } from './edge_shared.ts';
import { dispatchWebSocketClose, dispatchWebSocketMessage, forwardHttpToHost, forwardWsToHost, scheduleTunnelRebind } from './hub_ws.ts';
import type { HubTunnelContext } from './hub_ws.ts';
import { canonicalJson, handleMarketplaceRequest, stripPiiAndSecrets } from './marketplace.ts';

export { buildPortableBundle, buildPortableServerSource, canonicalJson, cleanSlug, handleMarketplaceRequest, isAuthorized, jsonRes, sha256Hex, stripPiiAndSecrets, timingSafeEqualStr };
export type { AppRecord, D1DatabaseLike, D1PreparedStatementLike, DurableObjectNamespaceLike, DurableObjectStateLike, DurableObjectStorageLike, EdgeEnv, EdgeWebSocket, MarketplaceAddonMeta, R2BucketLike, SqlCursor, SqlStorage };

export class HiveEdgeHubDO {
  private ctx: DurableObjectStateLike; private env: EdgeEnv; private schemaReady = false;
  private localSockets = new Map<EdgeWebSocket, SocketMeta>(); private pendingRpc = new Map<string, EdgeWebSocket>(); private pendingHttp = new Map<string, PendingHttp>(); private pendingWsOpen = new Map<string, PendingWsOpen>(); private pendingWsChunks = new Map<string, Uint8Array[]>();
  private tunnelOrigins = new Map<string, TunnelOrigin>(); private pendingWsRebind = new Map<string, PendingWsRebind>(); private graceQueuedFrames = new Map<string, Array<string | ArrayBuffer>>(); private hostGraceTimer: ReturnType<typeof setTimeout> | null = null;
  constructor(ctx: DurableObjectStateLike, env: EdgeEnv) { this.ctx = ctx; this.env = env; }
  private hostGraceMs(): number { const r = this.env.HOST_GRACE_MS; return r !== undefined && r !== '' && Number.isFinite(Number(r)) ? Math.max(0, Number(r)) : HOST_GRACE_MS; }
  private clearTunnelState(id: string): void { this.tunnelOrigins.delete(id); this.graceQueuedFrames.delete(id); this.pendingWsChunks.delete(id); const rb = this.pendingWsRebind.get(id); if (rb) { clearTimeout(rb.timer); this.pendingWsRebind.delete(id); } }
  private closeTunnelSocket(id: string, code: number, reason: string): void { this.clearTunnelState(id); for (const t of this.socketsForTag(`tun:${id}`)) { try { t.close(code, reason); } catch {} this.localSockets.delete(t); } }
  private closeAllTunnels(code: number, reason: string): void {
    for (const id of Array.from(this.tunnelOrigins.keys())) this.clearTunnelState(id);
    for (const t of this.socketsForTag('tunnel')) { const m = this.socketMeta(t); if (m?.wsId) this.clearTunnelState(m.wsId); try { t.close(code, reason); } catch {} this.localSockets.delete(t); }
  }
  private ensureSchema(): void {
    if (this.schemaReady || !this.ctx.storage.sql) return;
    this.ctx.storage.sql.exec("CREATE TABLE IF NOT EXISTS edge_apps (slug TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', description TEXT NOT NULL DEFAULT '', html TEXT NOT NULL DEFAULT '', state_json TEXT NOT NULL DEFAULT '{}', version INTEGER NOT NULL DEFAULT 1, is_public INTEGER NOT NULL DEFAULT 1, updated_at INTEGER NOT NULL DEFAULT 0)");
    this.ctx.storage.sql.exec("CREATE TABLE IF NOT EXISTS edge_devices (id TEXT PRIMARY KEY, role TEXT NOT NULL, name TEXT NOT NULL DEFAULT '', platform TEXT NOT NULL DEFAULT '', connected_at INTEGER NOT NULL DEFAULT 0, last_seen INTEGER NOT NULL DEFAULT 0)");
    this.schemaReady = true;
  }
  private async getApp(slug: string): Promise<AppRecord | null> {
    this.ensureSchema(); let rec: AppRecord | null = null;
    if (this.ctx.storage.sql) { const rows = this.ctx.storage.sql.exec('SELECT slug, title, description, html, state_json, version, is_public, updated_at FROM edge_apps WHERE slug = ? LIMIT 1', slug).toArray(); if (rows.length > 0) { const r = rows[0]; rec = { slug: String(r.slug), title: String(r.title || ''), description: String(r.description || ''), html: String(r.html || ''), state: safeJsonObject(r.state_json), version: Number(r.version || 1), is_public: Number(r.is_public ?? 1) !== 0, updated_at: Number(r.updated_at || 0) }; } } else rec = (await this.ctx.storage.get<AppRecord>(`app:${slug}`)) || null;
    if (rec && !rec.html && this.env.ASSETS) { const obj = await this.env.ASSETS.get(`apps/${slug}/index.html`); if (obj) rec.html = await obj.text(); }
    return rec;
  }
  private async putApp(app: AppRecord): Promise<void> {
    this.ensureSchema(); const stateStr = JSON.stringify(app.state);
    if (this.ctx.storage.sql) this.ctx.storage.sql.exec('INSERT INTO edge_apps (slug, title, description, html, state_json, version, is_public, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(slug) DO UPDATE SET title=excluded.title, description=excluded.description, html=excluded.html, state_json=excluded.state_json, version=excluded.version, is_public=excluded.is_public, updated_at=excluded.updated_at', app.slug, app.title, app.description, app.html, stateStr, app.version, app.is_public ? 1 : 0, app.updated_at); else await this.ctx.storage.put(`app:${app.slug}`, app);
    if (this.env.ASSETS) { await this.env.ASSETS.put(`apps/${app.slug}/index.html`, app.html, { httpMetadata: { contentType: 'text/html; charset=utf-8' } }); await this.env.ASSETS.put(`apps/${app.slug}/state.json`, stateStr, { httpMetadata: { contentType: 'application/json; charset=utf-8' } }); }
    if (this.env.DB) { try { if (this.env.DB.exec) await this.env.DB.exec('CREATE TABLE IF NOT EXISTS hive_apps (slug TEXT PRIMARY KEY, title TEXT, description TEXT, version INTEGER, is_public INTEGER, updated_at INTEGER)'); await this.env.DB.prepare('INSERT INTO hive_apps (slug, title, description, version, is_public, updated_at) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(slug) DO UPDATE SET title=excluded.title, description=excluded.description, version=excluded.version, is_public=excluded.is_public, updated_at=excluded.updated_at').bind(app.slug, app.title, app.description, app.version, app.is_public ? 1 : 0, app.updated_at).run(); } catch { /* best-effort D1 mirror */ } }
  }
  private async deleteApp(slug: string): Promise<void> {
    this.ensureSchema(); if (this.ctx.storage.sql) this.ctx.storage.sql.exec('DELETE FROM edge_apps WHERE slug = ?', slug); else await this.ctx.storage.delete(`app:${slug}`);
    if (this.env.ASSETS) { await this.env.ASSETS.delete(`apps/${slug}/index.html`); await this.env.ASSETS.delete(`apps/${slug}/state.json`); }
    if (this.env.DB) { try { await this.env.DB.prepare('DELETE FROM hive_apps WHERE slug = ?').bind(slug).run(); } catch { /* ignore */ } }
  }
  private async listApps(): Promise<Array<Omit<AppRecord, 'html' | 'state'> & { peers: number }>> {
    this.ensureSchema(); const out: Array<Omit<AppRecord, 'html' | 'state'> & { peers: number }> = [];
    if (this.ctx.storage.sql) { for (const r of this.ctx.storage.sql.exec('SELECT slug, title, description, version, is_public, updated_at FROM edge_apps ORDER BY updated_at DESC LIMIT 200').toArray()) { const slug = String(r.slug); out.push({ slug, title: String(r.title || ''), description: String(r.description || ''), version: Number(r.version || 1), is_public: Number(r.is_public ?? 1) !== 0, updated_at: Number(r.updated_at || 0), peers: this.socketsForTag(`room:${slug}`).length }); } }
    else if (this.ctx.storage.list) { for (const app of (await this.ctx.storage.list<AppRecord>({ prefix: 'app:' })).values()) out.push({ slug: app.slug, title: app.title, description: app.description, version: app.version, is_public: app.is_public, updated_at: app.updated_at, peers: this.socketsForTag(`room:${app.slug}`).length }); }
    return out;
  }
  private recordDevice(meta: SocketMeta): void { this.ensureSchema(); if (!this.ctx.storage.sql || meta.kind === 'room' || meta.kind === 'tunnel') return; this.ctx.storage.sql.exec('INSERT INTO edge_devices (id, role, name, platform, connected_at, last_seen) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET role=excluded.role, name=excluded.name, platform=excluded.platform, last_seen=excluded.last_seen', meta.deviceId, meta.kind, meta.name, meta.platform, meta.connectedAt, Date.now()); }
  private socketsForTag(tag: string): EdgeWebSocket[] {
    if (this.ctx.getWebSockets) return this.ctx.getWebSockets(tag);
    return Array.from(this.localSockets.entries()).filter(([, m]) => tag === 'tunnel' ? m.kind === 'tunnel' : tag.startsWith('tun:') ? m.kind === 'tunnel' && `tun:${m.wsId || ''}` === tag : (m.kind === 'room' ? `room:${m.slug || ''}` : m.kind) === tag).map(([ws]) => ws);
  }
  private socketMeta(ws: EdgeWebSocket): SocketMeta | null { return this.localSockets.get(ws) || ((ws.deserializeAttachment?.() as SocketMeta | null) ?? null); }
  private sendJson(ws: EdgeWebSocket, payload: unknown): boolean { try { ws.send(JSON.stringify(payload)); return true; } catch { return false; } }
  private lastHostSeen(): number { this.ensureSchema(); return this.ctx.storage.sql ? Number(this.ctx.storage.sql.exec("SELECT max(last_seen) AS ls FROM edge_devices WHERE role = 'host'").toArray()[0]?.ls || 0) : 0; }
  private finishHttp(id: string, res: Response): void { const p = this.pendingHttp.get(id); if (!p) return; clearTimeout(p.timer); this.pendingHttp.delete(id); p.resolve(res); }
  private finishWsOpen(id: string, res: Response): void { const p = this.pendingWsOpen.get(id); if (!p) return; clearTimeout(p.timer); this.pendingWsOpen.delete(id); p.resolve(res); }
  private tunnelCtx(): HubTunnelContext {
    const self = this;
    return {
      localSockets: this.localSockets, pendingRpc: this.pendingRpc, pendingHttp: this.pendingHttp, pendingWsOpen: this.pendingWsOpen, pendingWsChunks: this.pendingWsChunks,
      tunnelOrigins: this.tunnelOrigins, pendingWsRebind: this.pendingWsRebind, graceQueuedFrames: this.graceQueuedFrames,
      get hostGraceTimer() { return self.hostGraceTimer; }, set hostGraceTimer(v) { self.hostGraceTimer = v; },
      hostGraceMs: () => this.hostGraceMs(), lastHostSeen: () => this.lastHostSeen(), recordDevice: (m) => this.recordDevice(m),
      getApp: (s) => this.getApp(s), putApp: (a) => this.putApp(a), socketsForTag: (t) => this.socketsForTag(t), socketMeta: (w) => this.socketMeta(w),
      sendJson: (w, d) => this.sendJson(w, d), finishHttp: (i, r) => this.finishHttp(i, r), finishWsOpen: (i, r) => this.finishWsOpen(i, r),
      clearTunnelState: (i) => this.clearTunnelState(i), closeTunnelSocket: (i, c, r) => this.closeTunnelSocket(i, c, r), closeAllTunnels: (c, r) => this.closeAllTunnels(c, r),
      acceptSocket: (m, t, x) => this.acceptSocket(m, t, x),
    };
  }
  private acceptSocket(meta: SocketMeta, tag: string, extraTags: string[] = []): Response {
    const PairCtor = (globalThis as Record<string, any>).WebSocketPair; if (!PairCtor) return jsonRes({ error: 'WebSocketPair unavailable in this runtime' }, 501);
    if (meta.kind === 'host') for (const old of this.socketsForTag('host')) if (this.socketMeta(old)?.deviceId === meta.deviceId) { try { old.close(1000, 'replaced'); } catch {} this.localSockets.delete(old); }
    const pair = new PairCtor(), [client, server]: [EdgeWebSocket, EdgeWebSocket] = [pair[0], pair[1]];
    this.localSockets.set(server, meta); server.serializeAttachment?.(meta);
    if (this.ctx.acceptWebSocket) this.ctx.acceptWebSocket(server, [tag, `dev:${meta.deviceId}`, ...extraTags]);
    else { server.accept?.(); server.addEventListener?.('message', (ev: any) => { void this.webSocketMessage(server, ev?.data ?? ''); }); server.addEventListener?.('close', () => { void this.webSocketClose(server); }); server.addEventListener?.('error', () => { void this.webSocketClose(server); }); }
    this.recordDevice(meta);
    if (meta.kind === 'host') scheduleTunnelRebind(this.tunnelCtx(), server);
    return wsUpgradeResponse(client);
  }
  async webSocketMessage(ws: EdgeWebSocket, raw: string | ArrayBuffer): Promise<void> { await dispatchWebSocketMessage(this.tunnelCtx(), ws, raw); }
  async webSocketClose(ws: EdgeWebSocket): Promise<void> { dispatchWebSocketClose(this.tunnelCtx(), ws); }
  async webSocketError(ws: EdgeWebSocket): Promise<void> { await this.webSocketClose(ws); }
  async fetch(req: Request): Promise<Response> {
    const url = new URL(req.url), p = url.pathname, method = req.method.toUpperCase();
    if (p === '/health' && method === 'GET') { const hosts = this.socketsForTag('host'); return jsonRes({ ok: true, service: 'hive-edge', transport: 'cloudflare-edge', mode: this.env.HIVE_EDGE_MODE || 'single-path', free_tier: true, sqlite_do: Boolean(this.ctx.storage.sql), d1_bound: Boolean(this.env.DB), r2_bound: Boolean(this.env.ASSETS), host_online: hosts.length > 0, hosts_connected: hosts.length, last_host_seen: this.lastHostSeen() }); }
    if ((p === '/ws/host' || p === '/ws/client') && method === 'GET') { const kind: 'host' | 'client' = p === '/ws/host' ? 'host' : 'client'; return this.acceptSocket({ kind, deviceId: url.searchParams.get('device') || `${kind}-${crypto.randomUUID().slice(0, 8)}`, name: url.searchParams.get('name') || kind, platform: url.searchParams.get('platform') || 'unknown', connectedAt: Date.now() }, kind); }
    if (p === '/api/status' && method === 'GET') { const hosts = this.socketsForTag('host').map((w) => this.socketMeta(w)).filter(Boolean), clients = this.socketsForTag('client').map((w) => this.socketMeta(w)).filter(Boolean), tunnels = this.socketsForTag('tunnel').map((w) => this.socketMeta(w)).filter(Boolean), apps = await this.listApps(); return jsonRes({ ok: true, service: 'hive-edge', mode: this.env.HIVE_EDGE_MODE || 'single-path', sqlite_do: Boolean(this.ctx.storage.sql), d1_bound: Boolean(this.env.DB), r2_bound: Boolean(this.env.ASSETS), hosts_connected: hosts.length, clients_connected: clients.length, tunnels_connected: tunnels.length, hosts, clients, apps_count: apps.length, last_host_seen: this.lastHostSeen() }); }
    if (p.startsWith('/api/marketplace/')) { const mRes = await handleMarketplaceRequest(req, this.env, this.ctx.storage.sql); if (mRes) return mRes; }
    if (p === '/api/apps' && method === 'GET' && isAuthorized(req, this.env)) return jsonRes({ ok: true, apps: await this.listApps() });
    if (p === '/api/publish' && method === 'POST') {
      let body: Record<string, any>; try { body = (await req.json()) as Record<string, any>; } catch { return jsonRes({ error: 'Invalid JSON body' }, 400); }
      const slug = cleanSlug(String(body.slug || body.title || '')), html = String(body.html || '');
      if (!slug) return jsonRes({ error: 'Valid slug is required (lowercase letters, digits, hyphens).' }, 400);
      if (!html.trim() || html.length > MAX_APP_BYTES) return jsonRes({ error: 'Non-empty HTML under 2 MB is required.' }, 400);
      const existing = await this.getApp(slug);
      const app: AppRecord = { slug, title: String(body.title || existing?.title || slug).trim(), description: String(body.description || existing?.description || '').trim(), html, state: body.state && typeof body.state === 'object' && !Array.isArray(body.state) ? body.state : existing?.state || {}, version: (existing?.version || 0) + 1, is_public: body.public === undefined ? existing?.is_public ?? true : Boolean(body.public), updated_at: Date.now() };
      await this.putApp(app);
      for (const peer of this.socketsForTag(`room:${slug}`)) this.sendJson(peer, { type: 'app_updated', slug, version: app.version, state: app.state });
      return jsonRes({ ok: true, slug: app.slug, title: app.title, version: app.version, public: app.is_public, url: `/app/${app.slug}`, ws_url: `/app/${app.slug}/ws`, export_url: `/api/export/${app.slug}`, d1_synced: Boolean(this.env.DB), r2_synced: Boolean(this.env.ASSETS) });
    }
    const delMatch = p.match(/^\/api\/apps\/([a-z0-9-]+)$/);
    if (delMatch && method === 'DELETE') {
      if (isAuthorized(req, this.env)) { await this.deleteApp(delMatch[1]); return jsonRes({ ok: true, slug: delMatch[1], deleted: true }); }
      if (this.socketsForTag('host').length > 0) return forwardHttpToHost(this.tunnelCtx(), req);
      return jsonRes({ error: 'Unauthorized: provide valid EDGE_TOKEN.' }, 401);
    }
    const exportMatch = p.match(/^\/api\/export\/([a-z0-9-]+)$/);
    if (exportMatch && method === 'GET') {
      const app = await this.getApp(exportMatch[1]); if (!app) return jsonRes({ error: `Published app "${exportMatch[1]}" not found.` }, 404);
      if (!app.is_public && !isAuthorized(req, this.env)) return jsonRes({ error: 'Unauthorized' }, 401);
      if (url.searchParams.get('format') === 'html') return new Response(injectEdgeRuntime(app.html, app), { status: 200, headers: { 'content-type': 'text/html; charset=utf-8', 'content-disposition': `attachment; filename="${app.slug}.html"`, 'cache-control': 'no-store' } });
      return jsonRes(await buildPortableBundle(app), 200, { 'content-disposition': `attachment; filename="${app.slug}-portable.json"` });
    }
    const appWsMatch = p.match(/^\/app\/([a-z0-9-]+)\/ws$/);
    if (appWsMatch && method === 'GET') {
      const slug = appWsMatch[1], app = await this.getApp(slug); if (!app) return jsonRes({ error: `App "${slug}" not found.` }, 404);
      if (!app.is_public && !isAuthorized(req, this.env)) return jsonRes({ error: 'Unauthorized' }, 401);
      const res = this.acceptSocket({ kind: 'room', slug, deviceId: url.searchParams.get('peer') || `peer-${crypto.randomUUID().slice(0, 8)}`, name: url.searchParams.get('name') || 'guest', platform: url.searchParams.get('platform') || 'browser', connectedAt: Date.now() }, `room:${slug}`);
      const peers = this.socketsForTag(`room:${slug}`), latest = peers[peers.length - 1];
      if (latest) this.sendJson(latest, { type: 'sync', slug, version: app.version, state: app.state, peers: peers.length });
      for (const peer of peers) if (peer !== latest) this.sendJson(peer, { type: 'presence', slug, peers: peers.length });
      return res;
    }
    const appStateMatch = p.match(/^\/app\/([a-z0-9-]+)\/state$/);
    if (appStateMatch) {
      const slug = appStateMatch[1], app = await this.getApp(slug);
      if (!app) return this.socketsForTag('host').length > 0 ? forwardHttpToHost(this.tunnelCtx(), req) : jsonRes({ error: `App "${slug}" not found.` }, 404);
      if (!app.is_public && !isAuthorized(req, this.env)) return jsonRes({ error: 'Unauthorized' }, 401);
      if (method === 'GET') return jsonRes({ ok: true, slug, version: app.version, state: app.state, peers: this.socketsForTag(`room:${slug}`).length });
      if (method === 'POST') {
        let patch: Record<string, unknown>; try { patch = safeJsonObject(await req.json()); } catch { return jsonRes({ error: 'Invalid JSON state patch' }, 400); }
        app.state = mergeState(app.state, patch); app.version += 1; app.updated_at = Date.now(); await this.putApp(app);
        const peers = this.socketsForTag(`room:${slug}`);
        for (const peer of peers) this.sendJson(peer, { type: 'state_update', slug, version: app.version, patch, state: app.state, peers: peers.length });
        return jsonRes({ ok: true, slug, version: app.version, state: app.state });
      }
    }
    const appMatch = p.match(/^\/app\/([a-z0-9-]+)$/);
    if (appMatch && method === 'GET') {
      const slug = appMatch[1], app = await this.getApp(slug);
      if (!app) return this.socketsForTag('host').length > 0 ? forwardHttpToHost(this.tunnelCtx(), req) : jsonRes({ error: `App "${slug}" not found.` }, 404);
      if (!app.is_public && !isAuthorized(req, this.env)) return jsonRes({ error: 'Unauthorized' }, 401);
      return new Response(injectEdgeRuntime(app.html, app), { status: 200, headers: { 'content-type': 'text/html; charset=utf-8', 'content-security-policy': this.env.PUBLIC_APP_CSP || DEFAULT_CSP, 'x-content-type-options': 'nosniff', 'cache-control': 'no-cache' } });
    }
    if (method === 'GET' && (p === '/phone/device' || (req.headers.get('upgrade') || '').toLowerCase() === 'websocket')) return forwardWsToHost(this.tunnelCtx(), req);
    return forwardHttpToHost(this.tunnelCtx(), req);
  }
}
