/** WebSocket tunnel forwarding, host message dispatch, and disconnect grace handling for HiveEdgeHubDO. */

import type { AppRecord, EdgeWebSocket, PendingHttp, PendingWsOpen, PendingWsRebind, SocketMeta, TunnelOrigin } from './edge_shared.ts';
import { HTTP_CHUNK_BYTES, HTTP_TIMEOUT_MS, MAX_REBIND_QUEUE, WS_OPEN_TIMEOUT_MS, WS_TEXT_INLINE_BYTES, base64ToBytes, bytesToBase64, concatBytes, gunzipBytes, jsonRes, mergeState, safeJsonObject } from './edge_shared.ts';

export interface HubTunnelContext {
  localSockets: Map<EdgeWebSocket, SocketMeta>;
  pendingRpc: Map<string, EdgeWebSocket>;
  pendingHttp: Map<string, PendingHttp>;
  pendingWsOpen: Map<string, PendingWsOpen>;
  pendingWsChunks: Map<string, Uint8Array[]>;
  tunnelOrigins: Map<string, TunnelOrigin>;
  pendingWsRebind: Map<string, PendingWsRebind>;
  graceQueuedFrames: Map<string, Array<string | ArrayBuffer>>;
  hostGraceTimer: ReturnType<typeof setTimeout> | null;
  hostGraceMs(): number;
  lastHostSeen(): number;
  recordDevice(meta: SocketMeta): void;
  getApp(slug: string): Promise<AppRecord | null>;
  putApp(app: AppRecord): Promise<void>;
  socketsForTag(tag: string): EdgeWebSocket[];
  socketMeta(ws: EdgeWebSocket): SocketMeta | null;
  sendJson(ws: EdgeWebSocket, payload: unknown): boolean;
  finishHttp(id: string, res: Response): void;
  finishWsOpen(id: string, res: Response): void;
  clearTunnelState(id: string): void;
  closeTunnelSocket(id: string, code: number, reason: string): void;
  closeAllTunnels(code: number, reason: string): void;
  acceptSocket(meta: SocketMeta, tag: string, extraTags?: string[]): Response;
}

export function sendWsTextToHost(hub: HubTunnelContext, host: EdgeWebSocket, id: string, raw: string | ArrayBuffer): boolean {
  const text = typeof raw === 'string' ? raw : new TextDecoder().decode(raw), bytes = new TextEncoder().encode(text);
  if (bytes.length <= WS_TEXT_INLINE_BYTES) return hub.sendJson(host, { type: 'ws_msg', id, data: text });
  let ok = hub.sendJson(host, { type: 'ws_msg_start', id });
  for (let off = 0; ok && off < bytes.length; off += HTTP_CHUNK_BYTES) ok = hub.sendJson(host, { type: 'ws_msg_chunk', id, data_b64: bytesToBase64(bytes.subarray(off, off + HTTP_CHUNK_BYTES)) });
  return ok ? hub.sendJson(host, { type: 'ws_msg_end', id }) : false;
}

export async function buildHttpResponse(status: number, headersObj: unknown, body: Uint8Array | string, isHead = false): Promise<Response> {
  const headers = new Headers(); let edgeGzip = false;
  if (headersObj && typeof headersObj === 'object') for (const [k, v] of Object.entries(headersObj as Record<string, unknown>)) { const lk = k.toLowerCase(); if (typeof v === 'string') { if (lk === 'x-hive-edge-gzip' && v === '1') { edgeGzip = true; continue; } if ((!isHead && lk === 'content-length') || lk === 'transfer-encoding' || lk === 'connection' || lk === 'content-encoding') continue; headers.set(k, v); } }
  const outBody = !isHead && edgeGzip && body instanceof Uint8Array && status !== 204 && status !== 304 ? await gunzipBytes(body) : body;
  return new Response(isHead || status === 204 || status === 304 ? null : outBody, { status, headers });
}

export async function forwardWsToHost(hub: HubTunnelContext, req: Request): Promise<Response> {
  const hosts = hub.socketsForTag('host');
  if (!hosts.length) { const lastSeen = hub.lastHostSeen(), ago = lastSeen > 0 ? ` (last seen ${Math.max(1, Math.round((Date.now() - lastSeen) / 1000))}s ago)` : ''; return jsonRes({ error: `Host computer is offline${ago}. Waiting for host to reconnect.`, host_offline: true, edge_online: true, last_seen: lastSeen }, 503); }
  const host = hosts[hosts.length - 1], url = new URL(req.url), headers: Record<string, string> = {};
  for (const [k, v] of req.headers.entries()) { const lk = k.toLowerCase(); if (lk !== 'host' && lk !== 'connection' && lk !== 'content-length' && lk !== 'accept-encoding' && !lk.startsWith('cf-') && !lk.startsWith('x-forwarded-')) headers[lk] = v; }
  const id = crypto.randomUUID(), path = `${url.pathname}${url.search}`, reqUpgrade = (req.headers.get('upgrade') || '').toLowerCase() === 'websocket';
  return await new Promise<Response>((resolve) => {
    const timer = setTimeout(() => { hub.sendJson(host, { type: 'ws_close', id }); hub.finishWsOpen(id, jsonRes({ error: 'Host timed out answering WebSocket upgrade.', host_timeout: true, edge_online: true }, 504)); }, WS_OPEN_TIMEOUT_MS);
    hub.pendingWsOpen.set(id, { resolve, timer, reqUpgrade, path, headers });
    if (!hub.sendJson(host, { type: 'ws_open', id, path, headers })) hub.finishWsOpen(id, jsonRes({ error: 'Host connection dropped while opening WebSocket.', host_offline: true, edge_online: true }, 503));
  });
}

export async function forwardHttpToHost(hub: HubTunnelContext, req: Request): Promise<Response> {
  const hosts = hub.socketsForTag('host');
  if (!hosts.length) { const lastSeen = hub.lastHostSeen(), ago = lastSeen > 0 ? ` (last seen ${Math.max(1, Math.round((Date.now() - lastSeen) / 1000))}s ago)` : ''; return jsonRes({ error: `Host computer is offline${ago}. Waiting for host to reconnect.`, host_offline: true, edge_online: true, last_seen: lastSeen }, 503); }
  const host = hosts[hosts.length - 1], url = new URL(req.url), headers: Record<string, string> = {};
  for (const [k, v] of req.headers.entries()) { const lk = k.toLowerCase(); if (lk !== 'host' && lk !== 'connection' && lk !== 'content-length' && lk !== 'accept-encoding' && !lk.startsWith('cf-') && !lk.startsWith('x-forwarded-')) headers[lk] = v; }
  const method = req.method.toUpperCase(), rawBody = method === 'GET' || method === 'HEAD' ? new Uint8Array(0) : new Uint8Array(await req.arrayBuffer()), id = crypto.randomUUID(), path = `${url.pathname}${url.search}`;
  return await new Promise<Response>((resolve) => {
    const timer = setTimeout(() => hub.finishHttp(id, jsonRes({ error: 'Host timed out answering request.', host_timeout: true, edge_online: true }, 504)), HTTP_TIMEOUT_MS);
    hub.pendingHttp.set(id, { resolve, timer, method }); let ok = false;
    if (rawBody.length <= HTTP_CHUNK_BYTES) ok = hub.sendJson(host, { type: 'http_req', id, method, path, headers, body_b64: bytesToBase64(rawBody) });
    else { ok = hub.sendJson(host, { type: 'http_req_start', id, method, path, headers }); for (let off = 0; ok && off < rawBody.length; off += HTTP_CHUNK_BYTES) ok = hub.sendJson(host, { type: 'http_req_chunk', id, data_b64: bytesToBase64(rawBody.subarray(off, off + HTTP_CHUNK_BYTES)) }); if (ok) ok = hub.sendJson(host, { type: 'http_req_end', id }); }
    if (!ok) hub.finishHttp(id, jsonRes({ error: 'Host connection dropped while sending request.', host_offline: true, edge_online: true }, 503));
  });
}

export function scheduleTunnelRebind(hub: HubTunnelContext, host: EdgeWebSocket): void {
  if (hub.hostGraceTimer !== null) { clearTimeout(hub.hostGraceTimer); hub.hostGraceTimer = null; }
  const surviving: TunnelOrigin[] = [];
  for (const t of hub.socketsForTag('tunnel')) {
    const id = hub.socketMeta(t)?.wsId, orig = id ? hub.tunnelOrigins.get(id) : undefined;
    if (!id || !orig) continue;
    surviving.push(orig);
    const prev = hub.pendingWsRebind.get(id); if (prev) clearTimeout(prev.timer);
    const queued = prev?.queued || hub.graceQueuedFrames.get(id) || []; hub.graceQueuedFrames.delete(id);
    const timer = setTimeout(() => { if (hub.pendingWsRebind.has(id)) hub.closeTunnelSocket(id, 1001, 'host rebind timeout'); }, WS_OPEN_TIMEOUT_MS);
    (timer as any).unref?.();
    hub.pendingWsRebind.set(id, { timer, queued });
  }
  if (!surviving.length) return;
  const kick = setTimeout(() => {
    if (!hub.socketsForTag('host').includes(host)) return;
    for (const orig of surviving) {
      if (!hub.socketsForTag(`tun:${orig.wsId}`).length) { hub.clearTunnelState(orig.wsId); continue; }
      if (!hub.sendJson(host, { type: 'ws_open', id: orig.wsId, path: orig.path, headers: orig.headers })) hub.closeTunnelSocket(orig.wsId, 1001, 'host offline');
    }
  }, 0);
  (kick as any).unref?.();
}

export async function dispatchWebSocketMessage(hub: HubTunnelContext, ws: EdgeWebSocket, raw: string | ArrayBuffer): Promise<void> {
  const meta = hub.socketMeta(ws); if (!meta) return;
  if (meta.kind === 'tunnel' && meta.wsId) {
    const rb = hub.pendingWsRebind.get(meta.wsId);
    if (rb) { if (rb.queued.length < MAX_REBIND_QUEUE) rb.queued.push(raw); return; }
    const hosts = hub.socketsForTag('host');
    if (!hosts.length) {
      if (hub.hostGraceTimer !== null) { const q = hub.graceQueuedFrames.get(meta.wsId) || []; if (q.length < MAX_REBIND_QUEUE) { q.push(raw); hub.graceQueuedFrames.set(meta.wsId, q); } return; }
      try { ws.close(1001, 'host offline'); } catch {} return;
    }
    if (!sendWsTextToHost(hub, hosts[hosts.length - 1], meta.wsId, raw)) { try { ws.close(1001, 'host offline'); } catch {} }
    return;
  }
  let msg: Record<string, any>;
  try { msg = JSON.parse(typeof raw === 'string' ? raw : new TextDecoder().decode(raw)); } catch { hub.sendJson(ws, { type: 'error', error: 'Invalid JSON frame' }); return; }
  if (msg.type === 'ping') { hub.sendJson(ws, { type: 'pong', ts: msg.ts ?? Date.now(), edge_ts: Date.now() }); return; }
  if (meta.kind === 'client' && msg.type === 'rpc_req') {
    const hosts = hub.socketsForTag('host');
    if (!hosts.length) { hub.sendJson(ws, { type: 'rpc_res', id: msg.id ?? null, status: 503, error: 'Host computer is offline. Keep Hive running on your Mac or PC.' }); return; }
    const reqId = String(msg.id || crypto.randomUUID()); hub.pendingRpc.set(reqId, ws);
    hub.sendJson(hosts[hosts.length - 1], { ...msg, id: reqId, from: meta.deviceId, from_name: meta.name }); return;
  }
  if (meta.kind === 'host') {
    hub.recordDevice(meta);
    if (msg.type === 'http_res' && msg.id) { const p = hub.pendingHttp.get(String(msg.id)); hub.finishHttp(String(msg.id), await buildHttpResponse(Number(msg.status || 200), msg.headers, typeof msg.body_b64 === 'string' ? base64ToBytes(msg.body_b64) : String(msg.body ?? ''), p?.method === 'HEAD')); }
    else if (msg.type === 'http_res_start' && msg.id) { const p = hub.pendingHttp.get(String(msg.id)); if (p) { p.status = Number(msg.status || 200); p.headers = safeJsonObject(msg.headers) as Record<string, string>; p.chunks = []; } }
    else if (msg.type === 'http_res_chunk' && msg.id) { const p = hub.pendingHttp.get(String(msg.id)); if (p?.chunks && typeof msg.data_b64 === 'string') p.chunks.push(base64ToBytes(msg.data_b64)); }
    else if (msg.type === 'http_res_end' && msg.id) { const p = hub.pendingHttp.get(String(msg.id)); if (p) hub.finishHttp(String(msg.id), await buildHttpResponse(p.status ?? 200, p.headers, concatBytes(p.chunks || []), p.method === 'HEAD')); }
    else if (msg.type === 'ws_open_res' && msg.id) {
      const id = String(msg.id), status = Number(msg.status || 401), pending = hub.pendingWsOpen.get(id);
      if (!pending) {
        const existing = hub.socketsForTag(`tun:${id}`), rb = hub.pendingWsRebind.get(id);
        if (rb) { clearTimeout(rb.timer); hub.pendingWsRebind.delete(id); }
        if (existing.length > 0) {
          if (status !== 101) hub.closeTunnelSocket(id, 1001, 'host rejected rebind');
          else if (rb?.queued.length) for (const frame of rb.queued) if (!sendWsTextToHost(hub, ws, id, frame)) { hub.closeTunnelSocket(id, 1001, 'host offline'); break; }
        } else if (status === 101) hub.sendJson(ws, { type: 'ws_close', id });
        return;
      }
      if (status !== 101) hub.finishWsOpen(id, await buildHttpResponse(status, msg.headers, typeof msg.body_b64 === 'string' ? base64ToBytes(msg.body_b64) : String(msg.body ?? '')));
      else if (!pending.reqUpgrade) { hub.sendJson(ws, { type: 'ws_close', id }); hub.finishWsOpen(id, jsonRes({ error: 'WebSocket upgrade required.' }, 426, { upgrade: 'websocket' })); }
      else { hub.tunnelOrigins.set(id, { wsId: id, path: pending.path, headers: pending.headers }); hub.finishWsOpen(id, hub.acceptSocket({ kind: 'tunnel', wsId: id, deviceId: id, name: 'phone', platform: 'ios', path: pending.path, connectedAt: Date.now() }, 'tunnel', [`tun:${id}`])); }
    }
    else if (msg.type === 'ws_msg' && msg.id && typeof msg.data === 'string') {
      const id = String(msg.id), targets = hub.socketsForTag(`tun:${id}`);
      if (!targets.length) hub.sendJson(ws, { type: 'ws_close', id });
      else { try { targets[0].send(msg.data); } catch { try { targets[0].close(1011, 'send failed'); } catch {} hub.sendJson(ws, { type: 'ws_close', id }); } }
    }
    else if (msg.type === 'ws_msg_start' && msg.id) hub.pendingWsChunks.set(String(msg.id), []);
    else if (msg.type === 'ws_msg_chunk' && msg.id && typeof msg.data_b64 === 'string') { const arr = hub.pendingWsChunks.get(String(msg.id)); if (arr) arr.push(base64ToBytes(msg.data_b64)); }
    else if (msg.type === 'ws_msg_end' && msg.id) {
      const id = String(msg.id), parts = hub.pendingWsChunks.get(id); hub.pendingWsChunks.delete(id);
      if (parts) {
        const text = new TextDecoder().decode(concatBytes(parts)), targets = hub.socketsForTag(`tun:${id}`);
        if (!targets.length) hub.sendJson(ws, { type: 'ws_close', id });
        else { try { targets[0].send(text); } catch { try { targets[0].close(1011, 'send failed'); } catch {} hub.sendJson(ws, { type: 'ws_close', id }); } }
      }
    }
    else if (msg.type === 'ws_close' && msg.id) hub.closeTunnelSocket(String(msg.id), 1000, 'closed by host');
    else if (msg.type === 'rpc_res' && msg.id) { const target = hub.pendingRpc.get(String(msg.id)); if (target) { hub.pendingRpc.delete(String(msg.id)); hub.sendJson(target, msg); } }
    else if (msg.type === 'event') { const tid = typeof msg.target === 'string' ? msg.target : ''; for (const c of hub.socketsForTag('client')) if (!tid || hub.socketMeta(c)?.deviceId === tid) hub.sendJson(c, msg); }
    return;
  }
  if (meta.kind === 'room' && meta.slug) {
    const peers = hub.socketsForTag(`room:${meta.slug}`);
    if (msg.type === 'state_patch' && msg.patch && typeof msg.patch === 'object' && !Array.isArray(msg.patch)) {
      const app = await hub.getApp(meta.slug); if (!app) { hub.sendJson(ws, { type: 'error', error: 'App not found' }); return; }
      app.state = mergeState(app.state, msg.patch as Record<string, unknown>); app.version += 1; app.updated_at = Date.now(); await hub.putApp(app);
      const upd = { type: 'state_update', slug: meta.slug, version: app.version, patch: msg.patch, state: app.state, from: meta.deviceId, peers: peers.length };
      for (const p of peers) hub.sendJson(p, upd);
    } else if (msg.type === 'broadcast') {
      const frame = { type: 'message', slug: meta.slug, from: meta.deviceId, name: meta.name, payload: msg.payload ?? null, at: Date.now() };
      for (const p of peers) if (p !== ws) hub.sendJson(p, frame);
    }
  }
}

export function dispatchWebSocketClose(hub: HubTunnelContext, ws: EdgeWebSocket): void {
  const meta = hub.socketMeta(ws); hub.localSockets.delete(ws);
  for (const [id, waiting] of hub.pendingRpc.entries()) if (waiting === ws) hub.pendingRpc.delete(id);
  if (meta?.kind === 'tunnel' && meta.wsId) {
    hub.clearTunnelState(meta.wsId);
    if (hub.hostGraceTimer !== null && hub.socketsForTag('tunnel').filter((t) => t !== ws).length === 0) { clearTimeout(hub.hostGraceTimer); hub.hostGraceTimer = null; }
    for (const h of hub.socketsForTag('host')) hub.sendJson(h, { type: 'ws_close', id: meta.wsId });
    return;
  }
  if (meta?.kind === 'host' && hub.socketsForTag('host').filter((h) => h !== ws).length === 0) {
    const lastSeen = hub.lastHostSeen();
    for (const id of Array.from(hub.pendingHttp.keys())) hub.finishHttp(id, jsonRes({ error: 'Host disconnected — reconnecting…', host_offline: true, edge_online: true, last_seen: lastSeen }, 503));
    for (const id of Array.from(hub.pendingWsOpen.keys())) hub.finishWsOpen(id, jsonRes({ error: 'Host disconnected — reconnecting…', host_offline: true, edge_online: true, last_seen: lastSeen }, 503));
    hub.pendingWsChunks.clear();
    for (const [id, rb] of hub.pendingWsRebind.entries()) { clearTimeout(rb.timer); if (rb.queued.length) hub.graceQueuedFrames.set(id, rb.queued); hub.pendingWsRebind.delete(id); }
    if (hub.socketsForTag('tunnel').length > 0) {
      if (hub.hostGraceTimer !== null) clearTimeout(hub.hostGraceTimer);
      const graceMs = hub.hostGraceMs();
      if (graceMs <= 0) hub.closeAllTunnels(1001, 'host disconnected');
      else { hub.hostGraceTimer = setTimeout(() => { hub.hostGraceTimer = null; if (hub.socketsForTag('host').length === 0) hub.closeAllTunnels(1001, 'host disconnected'); }, graceMs); (hub.hostGraceTimer as any).unref?.(); }
    }
  }
  if (meta?.kind === 'room' && meta.slug) {
    const peers = hub.socketsForTag(`room:${meta.slug}`).filter((p) => p !== ws);
    for (const peer of peers) hub.sendJson(peer, { type: 'presence', slug: meta.slug, peers: peers.length });
  }
}
