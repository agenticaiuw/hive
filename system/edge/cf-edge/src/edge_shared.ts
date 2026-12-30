/** Shared types, constants, encoding/auth helpers, and portable bundle builders for Hive Edge Hub. */

export interface SqlCursor { toArray(): Array<Record<string, unknown>>; }
export interface SqlStorage { exec(query: string, ...bindings: unknown[]): SqlCursor; }
export interface DurableObjectStorageLike { sql?: SqlStorage; get<T = unknown>(key: string): Promise<T | undefined>; put(key: string, value: unknown): Promise<void>; delete(key: string): Promise<boolean>; list?<T = unknown>(options?: { prefix?: string }): Promise<Map<string, T>>; }
export interface EdgeWebSocket { accept?(): void; send(data: string | ArrayBuffer): void; close(code?: number, reason?: string): void; addEventListener?(event: string, listener: (ev: any) => void): void; serializeAttachment?(value: unknown): void; deserializeAttachment?(): unknown; readyState?: number; }
export interface DurableObjectStateLike { storage: DurableObjectStorageLike; acceptWebSocket?(ws: EdgeWebSocket, tags?: string[]): void; getWebSockets?(tag?: string): EdgeWebSocket[]; }
export interface D1PreparedStatementLike { bind(...values: unknown[]): D1PreparedStatementLike; run(): Promise<unknown>; first<T = Record<string, unknown>>(): Promise<T | null>; all?<T = Record<string, unknown>>(): Promise<{ results?: T[] }>; }
export interface D1DatabaseLike { exec?(query: string): Promise<unknown>; prepare(query: string): D1PreparedStatementLike; }
export interface R2BucketLike { put(key: string, value: string | ArrayBuffer | Uint8Array, options?: Record<string, unknown>): Promise<unknown>; get(key: string): Promise<{ text(): Promise<string> } | null>; delete(key: string): Promise<void>; }
export interface DurableObjectNamespaceLike { idFromName(name: string): unknown; get(id: unknown): { fetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> }; }
export interface EdgeEnv { HIVE_HUB: DurableObjectNamespaceLike; EDGE_TOKEN?: string; DB?: D1DatabaseLike; ASSETS?: R2BucketLike; HIVE_EDGE_MODE?: string; PUBLIC_APP_CSP?: string; HOST_GRACE_MS?: string | number; }
export interface AppRecord { slug: string; title: string; description: string; html: string; state: Record<string, unknown>; version: number; is_public: boolean; updated_at: number; }
export interface MarketplaceAddonMeta { slug: string; title: string; description: string; kind: string; category: string; tags: string[]; oss_engines: string[]; author: string; repo_url: string; preview_url: string; how_to_use: string; tweakable: boolean; votes: number; sha256: string; url: string; updated_at: number; }
export interface SocketMeta { kind: 'host' | 'client' | 'room' | 'tunnel'; deviceId: string; name: string; platform: string; slug?: string; wsId?: string; path?: string; connectedAt: number; }
export interface TunnelOrigin { wsId: string; path: string; headers: Record<string, string>; }
export interface PendingWsRebind { timer: ReturnType<typeof setTimeout>; queued: Array<string | ArrayBuffer>; }
export interface PendingHttp { resolve: (res: Response) => void; timer: ReturnType<typeof setTimeout>; method?: string; status?: number; headers?: Record<string, string>; chunks?: Uint8Array[]; }
export interface PendingWsOpen { resolve: (res: Response) => void; timer: ReturnType<typeof setTimeout>; reqUpgrade: boolean; path: string; headers: Record<string, string>; }

export const HTTP_CHUNK_BYTES = 512 * 1024, WS_TEXT_INLINE_BYTES = 350 * 1024, HTTP_TIMEOUT_MS = 75_000, WS_OPEN_TIMEOUT_MS = 15_000, HOST_GRACE_MS = 15_000, MAX_REBIND_QUEUE = 32, MAX_APP_BYTES = 2 * 1024 * 1024;
const SLUG_RE = /^[a-z0-9][a-z0-9-]{0,62}$/;
export const DEFAULT_CSP = "default-src 'self' 'unsafe-inline' data: blob:; connect-src 'self' https: wss:; img-src 'self' data: blob: https:; media-src 'self' data: blob: https:; font-src 'self' data:; form-action 'none'";

export function bytesToBase64(bytes: Uint8Array): string { if (!bytes.length) return ''; let bin = ''; for (let i = 0; i < bytes.length; i += 8192) bin += String.fromCharCode(...bytes.subarray(i, i + 8192)); return btoa(bin); }
export function base64ToBytes(b64: string): Uint8Array { if (!b64) return new Uint8Array(0); const bin = atob(b64), out = new Uint8Array(bin.length); for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i); return out; }
export function concatBytes(parts: Uint8Array[]): Uint8Array { const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0)); let off = 0; for (const p of parts) { out.set(p, off); off += p.length; } return out; }
export async function gunzipBytes(bytes: Uint8Array): Promise<Uint8Array> { if (!bytes.length || typeof DecompressionStream === 'undefined') return bytes; try { const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip')); return new Uint8Array(await new Response(stream).arrayBuffer()); } catch { return bytes; } }
export function jsonRes(data: unknown, status = 200, extra?: Record<string, string>): Response { return new Response(JSON.stringify(data), { status, headers: { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store', ...(extra || {}) } }); }
export function cleanSlug(raw: string): string | null { const s = String(raw || '').trim().toLowerCase().replace(/[^a-z0-9-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 63); return SLUG_RE.test(s) ? s : null; }
export function timingSafeEqualStr(a: string, b: string): boolean { if (a.length !== b.length) return false; let diff = 0; for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i); return diff === 0; }
export function isAuthorized(req: Request, env: EdgeEnv): boolean { const secret = (env.EDGE_TOKEN || '').trim(); if (!secret) return true; const auth = req.headers.get('authorization') || '', bearer = auth.startsWith('Bearer ') ? auth.slice(7).trim() : ''; if (bearer && timingSafeEqualStr(bearer, secret)) return true; const qTok = new URL(req.url).searchParams.get('token')?.trim() || ''; return Boolean(qTok && timingSafeEqualStr(qTok, secret)); }
export async function sha256Hex(text: string): Promise<string> { const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))); return Array.from(digest, (b) => b.toString(16).padStart(2, '0')).join(''); }
export function wsUpgradeResponse(client: EdgeWebSocket): Response { try { return new Response(null, { status: 101, webSocket: client } as ResponseInit); } catch { return { status: 101, ok: true, webSocket: client, headers: new Headers({ upgrade: 'websocket' }) } as unknown as Response; } }
export function safeJsonObject(raw: unknown): Record<string, unknown> { if (raw && typeof raw === 'object' && !Array.isArray(raw)) return raw as Record<string, unknown>; if (typeof raw === 'string') { try { const parsed = JSON.parse(raw); if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return parsed; } catch { /* ignore */ } } return {}; }
export function mergeState(base: Record<string, unknown>, patch: Record<string, unknown>): Record<string, unknown> {
  const next: Record<string, unknown> = { ...base };
  for (const [k, v] of Object.entries(patch)) { if (v === null) delete next[k]; else if (v && typeof v === 'object' && !Array.isArray(v) && next[k] && typeof next[k] === 'object' && !Array.isArray(next[k])) next[k] = mergeState(next[k] as Record<string, unknown>, v as Record<string, unknown>); else next[k] = v; }
  return next;
}
export function injectEdgeRuntime(html: string, app: AppRecord): string {
  const boot = JSON.stringify({ slug: app.slug, title: app.title, version: app.version, state: app.state, wsPath: `/app/${app.slug}/ws`, statePath: `/app/${app.slug}/state`, exportPath: `/api/export/${app.slug}` }).replace(/</g, '\\u003c');
  const snippet = `<script>(()=>{const cfg=${boot},ls=new Set();let ws=null;const api={slug:cfg.slug,title:cfg.title,version:cfg.version,state:cfg.state,exportUrl:cfg.exportPath,onUpdate(fn){ls.add(fn);return()=>ls.delete(fn);},connect(){if(typeof WebSocket==='undefined'||!location.host)return null;const p=location.protocol==='https:'?'wss:':'ws:';ws=new WebSocket(p+'//'+location.host+cfg.wsPath);ws.onmessage=(ev)=>{try{const m=JSON.parse(ev.data);if(m.state)api.state=m.state;if(typeof m.version==='number')api.version=m.version;for(const fn of ls)fn(m);}catch{}};return ws;},async patchState(patch){if(ws&&ws.readyState===1){ws.send(JSON.stringify({type:'state_patch',patch}));return api.state;}const r=await fetch(cfg.statePath,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(patch)});if(r.ok){const j=await r.json();api.state=j.state||api.state;api.version=j.version||api.version;}return api.state;},broadcast(payload){if(ws&&ws.readyState===1)ws.send(JSON.stringify({type:'broadcast',payload}));}};window.hiveEdge = api;})();</script>`;
  return /<\/head>/i.test(html) ? html.replace(/<\/head>/i, `${snippet}\n</head>`) : /<\/body>/i.test(html) ? html.replace(/<\/body>/i, `${snippet}\n</body>`) : `<!doctype html><meta charset="utf-8"><title>${app.title.replace(/</g, '&lt;')}</title>${snippet}\n${html}`;
}
export function buildPortableServerSource(slug: string): string {
  return [
    "import http from 'node:http'; import fs from 'node:fs'; import path from 'node:path'; import { fileURLToPath } from 'node:url';",
    "const dir = path.dirname(fileURLToPath(import.meta.url)), port = Number(process.env.PORT || 8080);",
    "const htmlPath = path.join(dir, 'index.html'), statePath = path.join(dir, 'state.json');",
    "let state = {}, version = 1; try { state = JSON.parse(fs.readFileSync(statePath, 'utf8')); } catch {}",
    "http.createServer(async (req, res) => {",
    "  const p = new URL(req.url || '/', 'http://127.0.0.1').pathname;",
    `  if (req.method === 'GET' && (p === '/' || p === '/app/${slug}')) { res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' }); return res.end(fs.readFileSync(htmlPath, 'utf8')); }`,
    `  if (req.method === 'GET' && (p === '/api/state' || p === '/app/${slug}/state')) { res.writeHead(200, { 'content-type': 'application/json; charset=utf-8' }); return res.end(JSON.stringify({ slug: ${JSON.stringify(slug)}, version, state })); }`,
    `  if (req.method === 'POST' && (p === '/api/state' || p === '/app/${slug}/state')) { let raw = ''; for await (const c of req) raw += c; try { const patch = JSON.parse(raw || '{}'); if (patch && typeof patch === 'object' && !Array.isArray(patch)) { state = { ...state, ...patch }; version += 1; fs.writeFileSync(statePath, JSON.stringify(state, null, 2)); } res.writeHead(200, { 'content-type': 'application/json; charset=utf-8' }); return res.end(JSON.stringify({ ok: true, version, state })); } catch { res.writeHead(400, { 'content-type': 'application/json' }); return res.end(JSON.stringify({ error: 'Invalid JSON body' })); } }`,
    "  res.writeHead(404, { 'content-type': 'application/json' }); res.end(JSON.stringify({ error: 'Not found' }));",
    `}).listen(port, '0.0.0.0', () => console.log('Hive portable app "${slug}" listening on http://127.0.0.1:' + port));`,
  ].join('\n') + '\n';
}
export async function buildPortableBundle(app: AppRecord): Promise<Record<string, unknown>> {
  const standaloneHtml = injectEdgeRuntime(app.html, app), pkgJson = JSON.stringify({ name: `hive-app-${app.slug}`, version: `1.0.${app.version}`, private: true, type: 'module', scripts: { start: 'node server.mjs' } }, null, 2);
  const dockerfile = 'FROM node:22-alpine\nWORKDIR /app\nCOPY package.json server.mjs index.html state.json ./\nEXPOSE 8080\nCMD ["node", "server.mjs"]\n';
  const readme = `# ${app.title || app.slug}\n\n${app.description || 'Portable open-source Hive app exported with zero lock-in.'}\n\nRun: \`node server.mjs\` or Docker (\`docker build -t ${app.slug} . && docker run -p 8080:8080 ${app.slug}\`).\n`;
  return { format: 'hive-portable-app-v1', slug: app.slug, title: app.title, description: app.description, version: app.version, sha256: await sha256Hex(standaloneHtml), exported_at: Date.now(), zero_lock_in: true, files: { 'index.html': standaloneHtml, 'state.json': JSON.stringify(app.state, null, 2), 'server.mjs': buildPortableServerSource(app.slug), 'package.json': pkgJson, Dockerfile: dockerfile, 'README.md': readme } };
}
