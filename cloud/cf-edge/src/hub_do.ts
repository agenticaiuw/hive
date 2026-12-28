/** HiveEdgeHubDO: Cloudflare Workers Free Tier SQLite Durable Object + D1/R2 Add-on Marketplace. */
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
interface SocketMeta { kind: 'host' | 'client' | 'room' | 'tunnel'; deviceId: string; name: string; platform: string; slug?: string; wsId?: string; path?: string; connectedAt: number; }
interface TunnelOrigin { wsId: string; path: string; headers: Record<string, string>; }
interface PendingWsRebind { timer: ReturnType<typeof setTimeout>; queued: Array<string | ArrayBuffer>; }
interface PendingHttp { resolve: (res: Response) => void; timer: ReturnType<typeof setTimeout>; method?: string; status?: number; headers?: Record<string, string>; chunks?: Uint8Array[]; }
interface PendingWsOpen { resolve: (res: Response) => void; timer: ReturnType<typeof setTimeout>; reqUpgrade: boolean; path: string; headers: Record<string, string>; }
const HTTP_CHUNK_BYTES = 512 * 1024, WS_TEXT_INLINE_BYTES = 350 * 1024, HTTP_TIMEOUT_MS = 75_000, WS_OPEN_TIMEOUT_MS = 15_000, HOST_GRACE_MS = 15_000, MAX_REBIND_QUEUE = 32, MAX_APP_BYTES = 2 * 1024 * 1024;
const SLUG_RE = /^[a-z0-9][a-z0-9-]{0,62}$/;
const DEFAULT_CSP = "default-src 'self' 'unsafe-inline' data: blob:; connect-src 'self' https: wss:; img-src 'self' data: blob: https:; media-src 'self' data: blob: https:; font-src 'self' data:; form-action 'none'";
function bytesToBase64(bytes: Uint8Array): string { if (!bytes.length) return ''; let bin = ''; for (let i = 0; i < bytes.length; i += 8192) bin += String.fromCharCode(...bytes.subarray(i, i + 8192)); return btoa(bin); }
function base64ToBytes(b64: string): Uint8Array { if (!b64) return new Uint8Array(0); const bin = atob(b64), out = new Uint8Array(bin.length); for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i); return out; }
function concatBytes(parts: Uint8Array[]): Uint8Array { const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0)); let off = 0; for (const p of parts) { out.set(p, off); off += p.length; } return out; }
async function gunzipBytes(bytes: Uint8Array): Promise<Uint8Array> { if (!bytes.length || typeof DecompressionStream === 'undefined') return bytes; try { const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip')); return new Uint8Array(await new Response(stream).arrayBuffer()); } catch { return bytes; } }
export function jsonRes(data: unknown, status = 200, extra?: Record<string, string>): Response { return new Response(JSON.stringify(data), { status, headers: { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store', ...(extra || {}) } }); }
export function cleanSlug(raw: string): string | null { const s = String(raw || '').trim().toLowerCase().replace(/[^a-z0-9-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 63); return SLUG_RE.test(s) ? s : null; }
export function timingSafeEqualStr(a: string, b: string): boolean { if (a.length !== b.length) return false; let diff = 0; for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i); return diff === 0; }
export function isAuthorized(req: Request, env: EdgeEnv): boolean { const secret = (env.EDGE_TOKEN || '').trim(); if (!secret) return true; const auth = req.headers.get('authorization') || '', bearer = auth.startsWith('Bearer ') ? auth.slice(7).trim() : ''; if (bearer && timingSafeEqualStr(bearer, secret)) return true; const qTok = new URL(req.url).searchParams.get('token')?.trim() || ''; return Boolean(qTok && timingSafeEqualStr(qTok, secret)); }
export async function sha256Hex(text: string): Promise<string> { const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))); return Array.from(digest, (b) => b.toString(16).padStart(2, '0')).join(''); }
function wsUpgradeResponse(client: EdgeWebSocket): Response { try { return new Response(null, { status: 101, webSocket: client } as ResponseInit); } catch { return { status: 101, ok: true, webSocket: client, headers: new Headers({ upgrade: 'websocket' }) } as unknown as Response; } }

interface SqlDriver { run(sql: string, ...args: unknown[]): Promise<void>; first<T = Record<string, unknown>>(sql: string, ...args: unknown[]): Promise<T | null>; all<T = Record<string, unknown>>(sql: string, ...args: unknown[]): Promise<T[]>; }
const MARKET_INIT = new WeakSet<object>(), STRIP_STATE_KEYS = new Set(['state_json', 'state', 'owner_view_state', 'view_state']);
const SECRET_KEY_RE = /(?:^|_|-)(?:pass(?:word)?|secret|token|api[-_]?key|auth(?:orization)?|cookie|session|credential|private[-_]?key)(?:$|_|-)/i;
const MARKET_META_COLS = 'slug, title, description, kind, category, tags_json, oss_engines_json, author, repo_url, preview_url, how_to_use, tweakable, votes, sha256, updated_at';
export function canonicalJson(val: unknown): string {
  if (val === null || typeof val !== 'object') return JSON.stringify(val);
  if (Array.isArray(val)) return '[' + val.map((v) => canonicalJson(v === undefined ? null : v)).join(',') + ']';
  const obj = val as Record<string, unknown>, keys = Object.keys(obj).filter((k) => obj[k] !== undefined).sort();
  return '{' + keys.map((k) => JSON.stringify(k) + ':' + canonicalJson(obj[k])).join(',') + '}';
}
export function stripPiiAndSecrets(raw: string): { text: string; stripped: number } {
  let text = String(raw ?? ''), stripped = 0;
  const rules: Array<[RegExp, string | ((...args: string[]) => string)]> = [
    [/(https?:\/\/)([^:@\s"'<>]+:[^@\s"'<>]+)@/gi, (_m, proto) => `${proto}[redacted-credentials]@`],
    [/\bBearer\s+[A-Za-z0-9._~+/=-]{8,}/gi, 'Bearer [redacted-token]'],
    [/\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{6,}\b/g, '[redacted-token]'],
    [/\b(?:sk[-_](?:proj[-_]|ant[-_]|live[-_]|test[-_])?[A-Za-z0-9_-]{8,}|gh[pousr]_[A-Za-z0-9_]{8,}|github_pat_[A-Za-z0-9_]{10,}|xox[bpars]-[A-Za-z0-9-]{8,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{20,})\b/g, '[redacted-token]'],
    [/(^|[^A-Za-z0-9])(?:\/Users\/|\/home\/|[A-Za-z]:(?:\\{1,2}|\/)[Uu]sers(?:\\{1,2}|\/))[^\\/\s"'`,;)\]}>?#]+/g, (_m, pre) => `${pre}~`],
    [/\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b/g, '[redacted-email]'],
    [/(?<![A-Za-z0-9_-])(?:\+[1-9]\d{0,2}[-.\s]?(?:\(?\d{2,4}\)?[-.\s]?){2,4}\d{2,4}|(?:1[-.\s])?\(\d{3}\)[-.\s]?\d{3}[-.\s]\d{4}|(?:1[-.\s])?\b\d{3}[-.\s]\d{3}[-.\s]\d{4}\b|\b[2-9]\d{2}-\d{4}\b)(?![A-Za-z0-9_-])/g, (m) => { const d = m.replace(/\D/g, ''); return d.length >= 7 && d.length <= 15 ? '[redacted-phone]' : m; }],
  ];
  for (const [re, rep] of rules) text = text.replace(re, (...args: string[]) => { const next = typeof rep === 'function' ? rep(...args) : rep; if (next !== args[0]) stripped += 1; return next; });
  return { text, stripped };
}
function hasNonEmptyState(v: unknown): boolean {
  if (v === null || v === undefined) return false;
  if (typeof v === 'string') { const t = v.trim(); return Boolean(t && t !== '{}' && t !== '[]' && t !== 'null'); }
  return Array.isArray(v) ? v.length > 0 : typeof v === 'object' ? Object.keys(v as Record<string, unknown>).length > 0 : true;
}
function scrubMarketValue(val: unknown, key = ''): { value: unknown; stripped: number } {
  if (typeof val === 'string') { if (key && SECRET_KEY_RE.test(key) && val.trim()) return { value: '[redacted-token]', stripped: 1 }; const r = stripPiiAndSecrets(val); return { value: r.text, stripped: r.stripped }; }
  if (Array.isArray(val)) { let stripped = 0; return { value: val.map((x) => { const r = scrubMarketValue(x, key); stripped += r.stripped; return r.value; }), stripped }; }
  if (val && typeof val === 'object') { let stripped = 0; const value: Record<string, unknown> = {}; for (const [k, v] of Object.entries(val as Record<string, unknown>)) { if (STRIP_STATE_KEYS.has(k)) { if (hasNonEmptyState(v)) stripped += 1; continue; } const r = scrubMarketValue(v, k); stripped += r.stripped; value[k] = r.value; } return { value, stripped }; }
  return { value: val, stripped: 0 };
}
function cleanStrList(raw: unknown): { list: string[]; stripped: number } {
  const arr = Array.isArray(raw) ? raw : typeof raw === 'string' ? raw.split(',') : []; let stripped = 0; const list: string[] = [];
  for (const item of arr) { const r = stripPiiAndSecrets(String(item ?? '').trim()); stripped += r.stripped; if (r.text) list.push(r.text); }
  return { list, stripped };
}
function parseJsonList(raw: unknown): string[] { if (Array.isArray(raw)) return raw.map(String); try { const p = JSON.parse(String(raw || '[]')); return Array.isArray(p) ? p.map(String) : []; } catch { return []; } }
function rowToAddonMeta(r: Record<string, unknown>): MarketplaceAddonMeta {
  const slug = String(r.slug || '');
  return { slug, title: String(r.title || slug), description: String(r.description || ''), kind: String(r.kind || 'addon'), category: String(r.category || ''), tags: parseJsonList(r.tags_json), oss_engines: parseJsonList(r.oss_engines_json), author: String(r.author || 'community'), repo_url: String(r.repo_url || ''), preview_url: String(r.preview_url || ''), how_to_use: String(r.how_to_use || ''), tweakable: Number(r.tweakable ?? 1) !== 0, votes: Number(r.votes || 0), sha256: String(r.sha256 || ''), url: `/api/marketplace/bundles/${slug}`, updated_at: Number(r.updated_at || 0) };
}
function makeSqlDriver(db?: D1DatabaseLike, doSql?: SqlStorage): SqlDriver | null {
  if (db) {
    const prep = (sql: string, args: unknown[]) => { const st = db.prepare(sql); return args.length ? st.bind(...args) : st; };
    return { async run(sql, ...args) { await prep(sql, args).run(); }, async first<T = Record<string, unknown>>(sql: string, ...args: unknown[]) { return (await prep(sql, args).first<T>()) ?? null; }, async all<T = Record<string, unknown>>(sql: string, ...args: unknown[]) { const st = prep(sql, args); if (st.all) { const res = await st.all<T>(); return Array.isArray(res?.results) ? res.results : []; } const one = await st.first<T>(); return one ? [one] : []; } };
  }
  return doSql ? { async run(sql, ...args) { doSql.exec(sql, ...args); }, async first<T = Record<string, unknown>>(sql: string, ...args: unknown[]) { return (doSql.exec(sql, ...args).toArray()[0] as T | undefined) ?? null; }, async all<T = Record<string, unknown>>(sql: string, ...args: unknown[]) { return doSql.exec(sql, ...args).toArray() as T[]; } } : null;
}
async function ensureMarketplaceSchema(dbKey: object, drv: SqlDriver): Promise<void> {
  if (MARKET_INIT.has(dbKey)) return;
  await drv.run("CREATE TABLE IF NOT EXISTS marketplace_addons (slug TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', description TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL DEFAULT 'addon', category TEXT NOT NULL DEFAULT '', tags_json TEXT NOT NULL DEFAULT '[]', oss_engines_json TEXT NOT NULL DEFAULT '[]', author TEXT NOT NULL DEFAULT 'community', repo_url TEXT NOT NULL DEFAULT '', preview_url TEXT NOT NULL DEFAULT '', how_to_use TEXT NOT NULL DEFAULT '', tweakable INTEGER NOT NULL DEFAULT 1, votes INTEGER NOT NULL DEFAULT 0, sha256 TEXT NOT NULL DEFAULT '', bundle_json TEXT NOT NULL DEFAULT '', updated_at INTEGER NOT NULL DEFAULT 0)");
  try { await drv.run('CREATE VIRTUAL TABLE IF NOT EXISTS marketplace_fts USING fts5(slug, title, description, tags, category, oss_engines, author)'); } catch { /* non-FTS fallback */ }
  MARKET_INIT.add(dbKey);
}
function fallbackRankAddons(addons: MarketplaceAddonMeta[], terms: string[]): MarketplaceAddonMeta[] {
  return addons.map((a) => { const hi = `${a.slug} ${a.title} ${a.tags.join(' ')} ${a.category} ${a.oss_engines.join(' ')}`.toLowerCase(), lo = `${a.description} ${a.author}`.toLowerCase(); return { a, hits: terms.reduce((s, t) => s + (hi.includes(t) ? 3 : lo.includes(t) ? 1 : 0), 0) }; }).filter((x) => x.hits > 0).sort((x, y) => y.hits - x.hits || y.a.votes - x.a.votes || y.a.updated_at - x.a.updated_at).map((x) => x.a);
}
export async function handleMarketplaceRequest(req: Request, env: EdgeEnv, doSql?: SqlStorage): Promise<Response | null> {
  const url = new URL(req.url), p = url.pathname, method = req.method.toUpperCase();
  if (!p.startsWith('/api/marketplace/')) return null;
  const r2: R2BucketLike | null = env.ASSETS || null, storage: 'd1+r2' | 'do-sqlite' = env.DB && r2 ? 'd1+r2' : 'do-sqlite';
  const dbKey = (env.DB || doSql) as object | undefined, drv = makeSqlDriver(env.DB, doSql);
  if (!dbKey || !drv) return jsonRes({ error: 'Marketplace storage unavailable.' }, 503);
  await ensureMarketplaceSchema(dbKey, drv);
  if ((p === '/api/marketplace/index.json' || p === '/api/marketplace/search') && method === 'GET') {
    const terms = (url.searchParams.get('q') || '').trim().toLowerCase().match(/[a-z0-9_]+/g) || [];
    let addons: MarketplaceAddonMeta[] = [];
    if (terms.length > 0) {
      try {
        addons = (await drv.all<Record<string, unknown>>('SELECT a.slug, a.title, a.description, a.kind, a.category, a.tags_json, a.oss_engines_json, a.author, a.repo_url, a.preview_url, a.how_to_use, a.tweakable, a.votes, a.sha256, a.updated_at, bm25(marketplace_fts, 4.0, 4.0, 1.0, 3.0, 3.0, 3.0, 1.0) AS rank FROM marketplace_fts JOIN marketplace_addons a ON a.slug = marketplace_fts.slug WHERE marketplace_fts MATCH ? ORDER BY rank ASC, a.votes DESC, a.updated_at DESC LIMIT 200', terms.map((t) => `"${t}"*`).join(' OR '))).map(rowToAddonMeta);
      } catch {
        addons = fallbackRankAddons((await drv.all<Record<string, unknown>>(`SELECT ${MARKET_META_COLS} FROM marketplace_addons ORDER BY votes DESC, updated_at DESC LIMIT 200`)).map(rowToAddonMeta), terms);
      }
    } else addons = (await drv.all<Record<string, unknown>>(`SELECT ${MARKET_META_COLS} FROM marketplace_addons ORDER BY votes DESC, updated_at DESC LIMIT 200`)).map(rowToAddonMeta);
    return jsonRes({ ok: true, registry: `${url.origin}/api/marketplace/index.json`, storage, addons });
  }
  if (p === '/api/marketplace/publish' && method === 'POST') {
    if (!isAuthorized(req, env)) return jsonRes({ error: 'Unauthorized: provide valid EDGE_TOKEN.' }, 401);
    let body: Record<string, unknown>; try { body = (await req.json()) as Record<string, unknown>; } catch { return jsonRes({ error: 'Invalid JSON body' }, 400); }
    const rawApp = (body.app && typeof body.app === 'object' && !Array.isArray(body.app) ? body.app : body) as Record<string, unknown>;
    const slug = cleanSlug(String(rawApp.slug || rawApp.title || '')), rawHtml = String(rawApp.html || '');
    if (!slug) return jsonRes({ error: 'Valid app.slug is required (lowercase letters, digits, hyphens).' }, 400);
    if (!rawHtml.trim() || rawHtml.length > MAX_APP_BYTES) return jsonRes({ error: 'Non-empty app.html under 2 MB is required.' }, 400);
    let stripped = 0;
    for (const k of STRIP_STATE_KEYS) { if (hasNonEmptyState(rawApp[k])) stripped += 1; if (rawApp !== body && hasNonEmptyState(body[k])) stripped += 1; }
    const sc = (v: unknown, fb = '') => { const r = stripPiiAndSecrets(String(v ?? fb).trim()); stripped += r.stripped; return r.text; };
    const htmlRes = stripPiiAndSecrets(rawHtml); stripped += htmlRes.stripped;
    const title = sc(rawApp.title, slug) || slug, description = sc(rawApp.description, ''), kind = sc(rawApp.kind, 'addon') || 'addon';
    const category = sc(rawApp.category, ''), author = sc(rawApp.author, 'community') || 'community';
    const repo_url = sc(rawApp.repo_url, ''), preview_url = sc(rawApp.preview_url, ''), how_to_use = sc(rawApp.how_to_use, '');
    const tweakable = rawApp.tweakable === undefined ? true : Boolean(rawApp.tweakable);
    const tagsRes = cleanStrList(rawApp.tags), engRes = cleanStrList(rawApp.oss_engines);
    const rulesRes = scrubMarketValue(Array.isArray(body.rules) ? body.rules : []), permsRes = cleanStrList(Array.isArray(body.permissions) ? body.permissions : []);
    stripped += tagsRes.stripped + engRes.stripped + rulesRes.stripped + permsRes.stripped;
    const bundleObj: Record<string, unknown> = { format: 'hive-addon-v1', app: { slug, title, description, html: htmlRes.text, kind, category, tags: tagsRes.list, oss_engines: engRes.list, author, repo_url, preview_url, how_to_use, tweakable }, rules: rulesRes.value, permissions: permsRes.list };
    if (body.demo_state !== undefined && body.demo_state !== null) { const ds = scrubMarketValue(body.demo_state); stripped += ds.stripped; bundleObj.demo_state = ds.value; }
    const bundleJson = canonicalJson(bundleObj);
    if (bundleJson.length > MAX_APP_BYTES) return jsonRes({ error: 'Sanitized bundle exceeds 2 MB limit.' }, 413);
    const sha256 = await sha256Hex(bundleJson), updatedAt = Date.now();
    if (r2) await r2.put(`marketplace/bundles/${slug}.hive-addon.json`, bundleJson, { httpMetadata: { contentType: 'application/json; charset=utf-8' }, customMetadata: { sha256 } });
    await drv.run('INSERT INTO marketplace_addons (slug, title, description, kind, category, tags_json, oss_engines_json, author, repo_url, preview_url, how_to_use, tweakable, votes, sha256, bundle_json, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?) ON CONFLICT(slug) DO UPDATE SET title=excluded.title, description=excluded.description, kind=excluded.kind, category=excluded.category, tags_json=excluded.tags_json, oss_engines_json=excluded.oss_engines_json, author=excluded.author, repo_url=excluded.repo_url, preview_url=excluded.preview_url, how_to_use=excluded.how_to_use, tweakable=excluded.tweakable, sha256=excluded.sha256, bundle_json=excluded.bundle_json, updated_at=excluded.updated_at', slug, title, description, kind, category, JSON.stringify(tagsRes.list), JSON.stringify(engRes.list), author, repo_url, preview_url, how_to_use, tweakable ? 1 : 0, sha256, r2 ? '' : bundleJson, updatedAt);
    try { await drv.run('DELETE FROM marketplace_fts WHERE slug = ?', slug); await drv.run('INSERT INTO marketplace_fts (slug, title, description, tags, category, oss_engines, author) VALUES (?, ?, ?, ?, ?, ?, ?)', slug, title, description, tagsRes.list.join(' '), category, engRes.list.join(' '), author); } catch { /* ignore if FTS5 unavailable */ }
    return jsonRes({ ok: true, slug, sha256, url: `/api/marketplace/bundles/${slug}`, stripped_count: stripped, storage });
  }
  const bundleMatch = p.match(/^\/api\/marketplace\/bundles\/([a-z0-9-]+?)(?:\.hive-addon\.json)?$/);
  if (bundleMatch && method === 'GET') {
    const slug = bundleMatch[1], meta = await drv.first<{ sha256?: string; bundle_json?: string }>('SELECT sha256, bundle_json FROM marketplace_addons WHERE slug = ? LIMIT 1', slug);
    let text = ''; if (r2) { const obj = await r2.get(`marketplace/bundles/${slug}.hive-addon.json`); if (obj) text = await obj.text(); }
    if (!text && meta?.bundle_json) text = String(meta.bundle_json);
    if (!text) return jsonRes({ error: `Add-on bundle "${slug}" not found.` }, 404);
    const sha256 = String(meta?.sha256 || '') || (await sha256Hex(text));
    return new Response(text, { status: 200, headers: { 'content-type': 'application/json; charset=utf-8', 'x-hive-sha256': sha256, 'cache-control': 'public, max-age=300' } });
  }
  if (bundleMatch && method === 'DELETE') {
    if (!isAuthorized(req, env)) return jsonRes({ error: 'Unauthorized: provide valid EDGE_TOKEN.' }, 401);
    const slug = bundleMatch[1]; await drv.run('DELETE FROM marketplace_addons WHERE slug = ?', slug);
    try { await drv.run('DELETE FROM marketplace_fts WHERE slug = ?', slug); } catch { /* ignore */ }
    if (r2) await r2.delete(`marketplace/bundles/${slug}.hive-addon.json`);
    return jsonRes({ ok: true, slug, deleted: true, storage });
  }
  const voteMatch = p.match(/^\/api\/marketplace\/vote\/([a-z0-9-]+)$/);
  if (voteMatch && method === 'POST') {
    const slug = voteMatch[1], exists = await drv.first<{ votes?: number }>('SELECT votes FROM marketplace_addons WHERE slug = ? LIMIT 1', slug);
    if (!exists) return jsonRes({ error: `Add-on "${slug}" not found.` }, 404);
    await drv.run('UPDATE marketplace_addons SET votes = votes + 1 WHERE slug = ?', slug);
    const updated = await drv.first<{ votes?: number }>('SELECT votes FROM marketplace_addons WHERE slug = ? LIMIT 1', slug);
    return jsonRes({ ok: true, slug, votes: Number(updated?.votes ?? Number(exists.votes || 0) + 1) });
  }
  return jsonRes({ error: 'Not found' }, 404);
}
function safeJsonObject(raw: unknown): Record<string, unknown> { if (raw && typeof raw === 'object' && !Array.isArray(raw)) return raw as Record<string, unknown>; if (typeof raw === 'string') { try { const parsed = JSON.parse(raw); if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return parsed; } catch { /* ignore */ } } return {}; }
function mergeState(base: Record<string, unknown>, patch: Record<string, unknown>): Record<string, unknown> {
  const next: Record<string, unknown> = { ...base };
  for (const [k, v] of Object.entries(patch)) { if (v === null) delete next[k]; else if (v && typeof v === 'object' && !Array.isArray(v) && next[k] && typeof next[k] === 'object' && !Array.isArray(next[k])) next[k] = mergeState(next[k] as Record<string, unknown>, v as Record<string, unknown>); else next[k] = v; }
  return next;
}
function injectEdgeRuntime(html: string, app: AppRecord): string {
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
  private scheduleTunnelRebind(host: EdgeWebSocket): void {
    if (this.hostGraceTimer !== null) { clearTimeout(this.hostGraceTimer); this.hostGraceTimer = null; }
    const surviving: TunnelOrigin[] = [];
    for (const t of this.socketsForTag('tunnel')) {
      const id = this.socketMeta(t)?.wsId, orig = id ? this.tunnelOrigins.get(id) : undefined;
      if (!id || !orig) continue;
      surviving.push(orig);
      const prev = this.pendingWsRebind.get(id); if (prev) clearTimeout(prev.timer);
      const queued = prev?.queued || this.graceQueuedFrames.get(id) || []; this.graceQueuedFrames.delete(id);
      const timer = setTimeout(() => { if (this.pendingWsRebind.has(id)) this.closeTunnelSocket(id, 1001, 'host rebind timeout'); }, WS_OPEN_TIMEOUT_MS);
      (timer as any).unref?.();
      this.pendingWsRebind.set(id, { timer, queued });
    }
    if (!surviving.length) return;
    const kick = setTimeout(() => {
      if (!this.socketsForTag('host').includes(host)) return;
      for (const orig of surviving) {
        if (!this.socketsForTag(`tun:${orig.wsId}`).length) { this.clearTunnelState(orig.wsId); continue; }
        if (!this.sendJson(host, { type: 'ws_open', id: orig.wsId, path: orig.path, headers: orig.headers })) this.closeTunnelSocket(orig.wsId, 1001, 'host offline');
      }
    }, 0);
    (kick as any).unref?.();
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
    return Array.from(this.localSockets.entries()).filter(([, m]) => {
      if (tag === 'tunnel') return m.kind === 'tunnel';
      if (tag.startsWith('tun:')) return m.kind === 'tunnel' && `tun:${m.wsId || ''}` === tag;
      return (m.kind === 'room' ? `room:${m.slug || ''}` : m.kind) === tag;
    }).map(([ws]) => ws);
  }
  private socketMeta(ws: EdgeWebSocket): SocketMeta | null { return this.localSockets.get(ws) || ((ws.deserializeAttachment?.() as SocketMeta | null) ?? null); }
  private sendJson(ws: EdgeWebSocket, payload: unknown): boolean { try { ws.send(JSON.stringify(payload)); return true; } catch { return false; } }
  private lastHostSeen(): number { this.ensureSchema(); return this.ctx.storage.sql ? Number(this.ctx.storage.sql.exec("SELECT max(last_seen) AS ls FROM edge_devices WHERE role = 'host'").toArray()[0]?.ls || 0) : 0; }
  private finishHttp(id: string, res: Response): void { const p = this.pendingHttp.get(id); if (!p) return; clearTimeout(p.timer); this.pendingHttp.delete(id); p.resolve(res); }
  private finishWsOpen(id: string, res: Response): void { const p = this.pendingWsOpen.get(id); if (!p) return; clearTimeout(p.timer); this.pendingWsOpen.delete(id); p.resolve(res); }
  private sendWsTextToHost(host: EdgeWebSocket, id: string, raw: string | ArrayBuffer): boolean {
    const text = typeof raw === 'string' ? raw : new TextDecoder().decode(raw);
    const bytes = new TextEncoder().encode(text);
    if (bytes.length <= WS_TEXT_INLINE_BYTES) return this.sendJson(host, { type: 'ws_msg', id, data: text });
    let ok = this.sendJson(host, { type: 'ws_msg_start', id });
    for (let off = 0; ok && off < bytes.length; off += HTTP_CHUNK_BYTES) ok = this.sendJson(host, { type: 'ws_msg_chunk', id, data_b64: bytesToBase64(bytes.subarray(off, off + HTTP_CHUNK_BYTES)) });
    return ok ? this.sendJson(host, { type: 'ws_msg_end', id }) : false;
  }
  private async forwardWsToHost(req: Request): Promise<Response> {
    const hosts = this.socketsForTag('host');
    if (!hosts.length) { const lastSeen = this.lastHostSeen(), ago = lastSeen > 0 ? ` (last seen ${Math.max(1, Math.round((Date.now() - lastSeen) / 1000))}s ago)` : ''; return jsonRes({ error: `Host computer is offline${ago}. Waiting for host to reconnect.`, host_offline: true, edge_online: true, last_seen: lastSeen }, 503); }
    const host = hosts[hosts.length - 1], url = new URL(req.url), headers: Record<string, string> = {};
    for (const [k, v] of req.headers.entries()) { const lk = k.toLowerCase(); if (lk !== 'host' && lk !== 'connection' && lk !== 'content-length' && lk !== 'accept-encoding' && !lk.startsWith('cf-') && !lk.startsWith('x-forwarded-')) headers[lk] = v; }
    const id = crypto.randomUUID(), path = `${url.pathname}${url.search}`, reqUpgrade = (req.headers.get('upgrade') || '').toLowerCase() === 'websocket';
    return await new Promise<Response>((resolve) => {
      const timer = setTimeout(() => { this.sendJson(host, { type: 'ws_close', id }); this.finishWsOpen(id, jsonRes({ error: 'Host timed out answering WebSocket upgrade.', host_timeout: true, edge_online: true }, 504)); }, WS_OPEN_TIMEOUT_MS);
      this.pendingWsOpen.set(id, { resolve, timer, reqUpgrade, path, headers });
      if (!this.sendJson(host, { type: 'ws_open', id, path, headers })) this.finishWsOpen(id, jsonRes({ error: 'Host connection dropped while opening WebSocket.', host_offline: true, edge_online: true }, 503));
    });
  }
  private async buildHttpResponse(status: number, headersObj: unknown, body: Uint8Array | string, isHead = false): Promise<Response> {
    const headers = new Headers(); let edgeGzip = false;
    if (headersObj && typeof headersObj === 'object') for (const [k, v] of Object.entries(headersObj as Record<string, unknown>)) { const lk = k.toLowerCase(); if (typeof v === 'string') { if (lk === 'x-hive-edge-gzip' && v === '1') { edgeGzip = true; continue; } if ((!isHead && lk === 'content-length') || lk === 'transfer-encoding' || lk === 'connection' || lk === 'content-encoding') continue; headers.set(k, v); } }
    const outBody = !isHead && edgeGzip && body instanceof Uint8Array && status !== 204 && status !== 304 ? await gunzipBytes(body) : body;
    return new Response(isHead || status === 204 || status === 304 ? null : outBody, { status, headers });
  }
  private async forwardHttpToHost(req: Request): Promise<Response> {
    const hosts = this.socketsForTag('host');
    if (!hosts.length) { const lastSeen = this.lastHostSeen(), ago = lastSeen > 0 ? ` (last seen ${Math.max(1, Math.round((Date.now() - lastSeen) / 1000))}s ago)` : ''; return jsonRes({ error: `Host computer is offline${ago}. Waiting for host to reconnect.`, host_offline: true, edge_online: true, last_seen: lastSeen }, 503); }
    const host = hosts[hosts.length - 1], url = new URL(req.url), headers: Record<string, string> = {};
    for (const [k, v] of req.headers.entries()) { const lk = k.toLowerCase(); if (lk !== 'host' && lk !== 'connection' && lk !== 'content-length' && lk !== 'accept-encoding' && !lk.startsWith('cf-') && !lk.startsWith('x-forwarded-')) headers[lk] = v; }
    const method = req.method.toUpperCase(), rawBody = method === 'GET' || method === 'HEAD' ? new Uint8Array(0) : new Uint8Array(await req.arrayBuffer()), id = crypto.randomUUID(), path = `${url.pathname}${url.search}`;
    return await new Promise<Response>((resolve) => {
      const timer = setTimeout(() => this.finishHttp(id, jsonRes({ error: 'Host timed out answering request.', host_timeout: true, edge_online: true }, 504)), HTTP_TIMEOUT_MS);
      this.pendingHttp.set(id, { resolve, timer, method }); let ok = false;
      if (rawBody.length <= HTTP_CHUNK_BYTES) ok = this.sendJson(host, { type: 'http_req', id, method, path, headers, body_b64: bytesToBase64(rawBody) });
      else { ok = this.sendJson(host, { type: 'http_req_start', id, method, path, headers }); for (let off = 0; ok && off < rawBody.length; off += HTTP_CHUNK_BYTES) ok = this.sendJson(host, { type: 'http_req_chunk', id, data_b64: bytesToBase64(rawBody.subarray(off, off + HTTP_CHUNK_BYTES)) }); if (ok) ok = this.sendJson(host, { type: 'http_req_end', id }); }
      if (!ok) this.finishHttp(id, jsonRes({ error: 'Host connection dropped while sending request.', host_offline: true, edge_online: true }, 503));
    });
  }
  private acceptSocket(meta: SocketMeta, tag: string, extraTags: string[] = []): Response {
    const PairCtor = (globalThis as Record<string, any>).WebSocketPair; if (!PairCtor) return jsonRes({ error: 'WebSocketPair unavailable in this runtime' }, 501);
    if (meta.kind === 'host') for (const old of this.socketsForTag('host')) if (this.socketMeta(old)?.deviceId === meta.deviceId) { try { old.close(1000, 'replaced'); } catch {} this.localSockets.delete(old); }
    const pair = new PairCtor(), [client, server]: [EdgeWebSocket, EdgeWebSocket] = [pair[0], pair[1]];
    this.localSockets.set(server, meta); server.serializeAttachment?.(meta);
    if (this.ctx.acceptWebSocket) this.ctx.acceptWebSocket(server, [tag, `dev:${meta.deviceId}`, ...extraTags]);
    else { server.accept?.(); server.addEventListener?.('message', (ev: any) => { void this.webSocketMessage(server, ev?.data ?? ''); }); server.addEventListener?.('close', () => { void this.webSocketClose(server); }); server.addEventListener?.('error', () => { void this.webSocketClose(server); }); }
    this.recordDevice(meta);
    if (meta.kind === 'host') this.scheduleTunnelRebind(server);
    return wsUpgradeResponse(client);
  }
  async webSocketMessage(ws: EdgeWebSocket, raw: string | ArrayBuffer): Promise<void> {
    const meta = this.socketMeta(ws); if (!meta) return;
    if (meta.kind === 'tunnel' && meta.wsId) {
      const rb = this.pendingWsRebind.get(meta.wsId);
      if (rb) { if (rb.queued.length < MAX_REBIND_QUEUE) rb.queued.push(raw); return; }
      const hosts = this.socketsForTag('host');
      if (!hosts.length) {
        if (this.hostGraceTimer !== null) {
          const q = this.graceQueuedFrames.get(meta.wsId) || [];
          if (q.length < MAX_REBIND_QUEUE) { q.push(raw); this.graceQueuedFrames.set(meta.wsId, q); }
          return;
        }
        try { ws.close(1001, 'host offline'); } catch {}
        return;
      }
      if (!this.sendWsTextToHost(hosts[hosts.length - 1], meta.wsId, raw)) { try { ws.close(1001, 'host offline'); } catch {} }
      return;
    }
    let msg: Record<string, any>;
    try { msg = JSON.parse(typeof raw === 'string' ? raw : new TextDecoder().decode(raw)); } catch { this.sendJson(ws, { type: 'error', error: 'Invalid JSON frame' }); return; }
    if (msg.type === 'ping') { this.sendJson(ws, { type: 'pong', ts: msg.ts ?? Date.now(), edge_ts: Date.now() }); return; }
    if (meta.kind === 'client' && msg.type === 'rpc_req') {
      const hosts = this.socketsForTag('host');
      if (!hosts.length) { this.sendJson(ws, { type: 'rpc_res', id: msg.id ?? null, status: 503, error: 'Host computer is offline. Keep Hive running on your Mac or PC.' }); return; }
      const reqId = String(msg.id || crypto.randomUUID()); this.pendingRpc.set(reqId, ws);
      this.sendJson(hosts[hosts.length - 1], { ...msg, id: reqId, from: meta.deviceId, from_name: meta.name }); return;
    }
    if (meta.kind === 'host') {
      this.recordDevice(meta);
      if (msg.type === 'http_res' && msg.id) { const p = this.pendingHttp.get(String(msg.id)); this.finishHttp(String(msg.id), await this.buildHttpResponse(Number(msg.status || 200), msg.headers, typeof msg.body_b64 === 'string' ? base64ToBytes(msg.body_b64) : String(msg.body ?? ''), p?.method === 'HEAD')); }
      else if (msg.type === 'http_res_start' && msg.id) { const p = this.pendingHttp.get(String(msg.id)); if (p) { p.status = Number(msg.status || 200); p.headers = safeJsonObject(msg.headers) as Record<string, string>; p.chunks = []; } }
      else if (msg.type === 'http_res_chunk' && msg.id) { const p = this.pendingHttp.get(String(msg.id)); if (p?.chunks && typeof msg.data_b64 === 'string') p.chunks.push(base64ToBytes(msg.data_b64)); }
      else if (msg.type === 'http_res_end' && msg.id) { const p = this.pendingHttp.get(String(msg.id)); if (p) this.finishHttp(String(msg.id), await this.buildHttpResponse(p.status ?? 200, p.headers, concatBytes(p.chunks || []), p.method === 'HEAD')); }
      else if (msg.type === 'ws_open_res' && msg.id) {
        const id = String(msg.id), status = Number(msg.status || 401), pending = this.pendingWsOpen.get(id);
        if (!pending) {
          const existing = this.socketsForTag(`tun:${id}`), rb = this.pendingWsRebind.get(id);
          if (rb) { clearTimeout(rb.timer); this.pendingWsRebind.delete(id); }
          if (existing.length > 0) {
            if (status !== 101) this.closeTunnelSocket(id, 1001, 'host rejected rebind');
            else if (rb?.queued.length) for (const frame of rb.queued) if (!this.sendWsTextToHost(ws, id, frame)) { this.closeTunnelSocket(id, 1001, 'host offline'); break; }
          } else if (status === 101) this.sendJson(ws, { type: 'ws_close', id });
          return;
        }
        if (status !== 101) { this.finishWsOpen(id, await this.buildHttpResponse(status, msg.headers, typeof msg.body_b64 === 'string' ? base64ToBytes(msg.body_b64) : String(msg.body ?? ''))); }
        else if (!pending.reqUpgrade) { this.sendJson(ws, { type: 'ws_close', id }); this.finishWsOpen(id, jsonRes({ error: 'WebSocket upgrade required.' }, 426, { upgrade: 'websocket' })); }
        else {
          this.tunnelOrigins.set(id, { wsId: id, path: pending.path, headers: pending.headers });
          this.finishWsOpen(id, this.acceptSocket({ kind: 'tunnel', wsId: id, deviceId: id, name: 'phone', platform: 'ios', path: pending.path, connectedAt: Date.now() }, 'tunnel', [`tun:${id}`]));
        }
      }
      else if (msg.type === 'ws_msg' && msg.id && typeof msg.data === 'string') {
        const id = String(msg.id), targets = this.socketsForTag(`tun:${id}`);
        if (!targets.length) this.sendJson(ws, { type: 'ws_close', id });
        else { try { targets[0].send(msg.data); } catch { try { targets[0].close(1011, 'send failed'); } catch {} this.sendJson(ws, { type: 'ws_close', id }); } }
      }
      else if (msg.type === 'ws_msg_start' && msg.id) { this.pendingWsChunks.set(String(msg.id), []); }
      else if (msg.type === 'ws_msg_chunk' && msg.id && typeof msg.data_b64 === 'string') { const arr = this.pendingWsChunks.get(String(msg.id)); if (arr) arr.push(base64ToBytes(msg.data_b64)); }
      else if (msg.type === 'ws_msg_end' && msg.id) {
        const id = String(msg.id), parts = this.pendingWsChunks.get(id); this.pendingWsChunks.delete(id);
        if (parts) {
          const text = new TextDecoder().decode(concatBytes(parts)), targets = this.socketsForTag(`tun:${id}`);
          if (!targets.length) this.sendJson(ws, { type: 'ws_close', id });
          else { try { targets[0].send(text); } catch { try { targets[0].close(1011, 'send failed'); } catch {} this.sendJson(ws, { type: 'ws_close', id }); } }
        }
      }
      else if (msg.type === 'ws_close' && msg.id) {
        const id = String(msg.id); this.closeTunnelSocket(id, 1000, 'closed by host');
      }
      else if (msg.type === 'rpc_res' && msg.id) { const target = this.pendingRpc.get(String(msg.id)); if (target) { this.pendingRpc.delete(String(msg.id)); this.sendJson(target, msg); } }
      else if (msg.type === 'event') { const tid = typeof msg.target === 'string' ? msg.target : ''; for (const c of this.socketsForTag('client')) if (!tid || this.socketMeta(c)?.deviceId === tid) this.sendJson(c, msg); }
      return;
    }
    if (meta.kind === 'room' && meta.slug) {
      const peers = this.socketsForTag(`room:${meta.slug}`);
      if (msg.type === 'state_patch' && msg.patch && typeof msg.patch === 'object' && !Array.isArray(msg.patch)) {
        const app = await this.getApp(meta.slug); if (!app) { this.sendJson(ws, { type: 'error', error: 'App not found' }); return; }
        app.state = mergeState(app.state, msg.patch as Record<string, unknown>); app.version += 1; app.updated_at = Date.now(); await this.putApp(app);
        const upd = { type: 'state_update', slug: meta.slug, version: app.version, patch: msg.patch, state: app.state, from: meta.deviceId, peers: peers.length };
        for (const p of peers) this.sendJson(p, upd);
      } else if (msg.type === 'broadcast') {
        const frame = { type: 'message', slug: meta.slug, from: meta.deviceId, name: meta.name, payload: msg.payload ?? null, at: Date.now() };
        for (const p of peers) if (p !== ws) this.sendJson(p, frame);
      }
    }
  }
  async webSocketClose(ws: EdgeWebSocket): Promise<void> {
    const meta = this.socketMeta(ws); this.localSockets.delete(ws);
    for (const [id, waiting] of this.pendingRpc.entries()) if (waiting === ws) this.pendingRpc.delete(id);
    if (meta?.kind === 'tunnel' && meta.wsId) {
      this.clearTunnelState(meta.wsId);
      if (this.hostGraceTimer !== null && this.socketsForTag('tunnel').filter((t) => t !== ws).length === 0) {
        clearTimeout(this.hostGraceTimer); this.hostGraceTimer = null;
      }
      for (const h of this.socketsForTag('host')) this.sendJson(h, { type: 'ws_close', id: meta.wsId });
      return;
    }
    if (meta?.kind === 'host' && this.socketsForTag('host').filter((h) => h !== ws).length === 0) {
      const lastSeen = this.lastHostSeen();
      for (const id of Array.from(this.pendingHttp.keys())) this.finishHttp(id, jsonRes({ error: 'Host disconnected — reconnecting…', host_offline: true, edge_online: true, last_seen: lastSeen }, 503));
      for (const id of Array.from(this.pendingWsOpen.keys())) this.finishWsOpen(id, jsonRes({ error: 'Host disconnected — reconnecting…', host_offline: true, edge_online: true, last_seen: lastSeen }, 503));
      this.pendingWsChunks.clear();
      for (const [id, rb] of this.pendingWsRebind.entries()) { clearTimeout(rb.timer); if (rb.queued.length) this.graceQueuedFrames.set(id, rb.queued); this.pendingWsRebind.delete(id); }
      if (this.socketsForTag('tunnel').length > 0) {
        if (this.hostGraceTimer !== null) clearTimeout(this.hostGraceTimer);
        const graceMs = this.hostGraceMs();
        if (graceMs <= 0) this.closeAllTunnels(1001, 'host disconnected');
        else {
          this.hostGraceTimer = setTimeout(() => { this.hostGraceTimer = null; if (this.socketsForTag('host').length === 0) this.closeAllTunnels(1001, 'host disconnected'); }, graceMs);
          (this.hostGraceTimer as any).unref?.();
        }
      }
    }
    if (meta?.kind === 'room' && meta.slug) {
      const peers = this.socketsForTag(`room:${meta.slug}`).filter((p) => p !== ws);
      for (const peer of peers) this.sendJson(peer, { type: 'presence', slug: meta.slug, peers: peers.length });
    }
  }
  async webSocketError(ws: EdgeWebSocket): Promise<void> { await this.webSocketClose(ws); }
  async fetch(req: Request): Promise<Response> {
    const url = new URL(req.url), p = url.pathname, method = req.method.toUpperCase();
    if (p === '/health' && method === 'GET') { const hosts = this.socketsForTag('host'); return jsonRes({ ok: true, service: 'hive-edge', transport: 'cloudflare-edge', mode: this.env.HIVE_EDGE_MODE || 'single-path', free_tier: true, sqlite_do: Boolean(this.ctx.storage.sql), d1_bound: Boolean(this.env.DB), r2_bound: Boolean(this.env.ASSETS), host_online: hosts.length > 0, hosts_connected: hosts.length, last_host_seen: this.lastHostSeen() }); }
    if ((p === '/ws/host' || p === '/ws/client') && method === 'GET') { const kind: 'host' | 'client' = p === '/ws/host' ? 'host' : 'client'; return this.acceptSocket({ kind, deviceId: url.searchParams.get('device') || `${kind}-${crypto.randomUUID().slice(0, 8)}`, name: url.searchParams.get('name') || kind, platform: url.searchParams.get('platform') || 'unknown', connectedAt: Date.now() }, kind); }
    if (p === '/api/status' && method === 'GET') { const hosts = this.socketsForTag('host').map((w) => this.socketMeta(w)).filter(Boolean), clients = this.socketsForTag('client').map((w) => this.socketMeta(w)).filter(Boolean), tunnels = this.socketsForTag('tunnel').map((w) => this.socketMeta(w)).filter(Boolean), apps = await this.listApps(); return jsonRes({ ok: true, service: 'hive-edge', mode: this.env.HIVE_EDGE_MODE || 'single-path', sqlite_do: Boolean(this.ctx.storage.sql), d1_bound: Boolean(this.env.DB), r2_bound: Boolean(this.env.ASSETS), hosts_connected: hosts.length, clients_connected: clients.length, tunnels_connected: tunnels.length, hosts, clients, apps_count: apps.length, last_host_seen: this.lastHostSeen() }); }
    if (p.startsWith('/api/marketplace/')) { const mRes = await handleMarketplaceRequest(req, this.env, this.ctx.storage.sql); if (mRes) return mRes; }
    if (p === '/api/apps' && method === 'GET' && isAuthorized(req, this.env)) return jsonRes({ ok: true, apps: await this.listApps() });
    if (p === '/api/publish' && method === 'POST') {
      let body: Record<string, any>;
      try { body = (await req.json()) as Record<string, any>; } catch { return jsonRes({ error: 'Invalid JSON body' }, 400); }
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
      if (this.socketsForTag('host').length > 0) return this.forwardHttpToHost(req);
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
      if (!app) {
        if (this.socketsForTag('host').length > 0) return this.forwardHttpToHost(req);
        return jsonRes({ error: `App "${slug}" not found.` }, 404);
      }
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
      if (!app) {
        if (this.socketsForTag('host').length > 0) return this.forwardHttpToHost(req);
        return jsonRes({ error: `App "${slug}" not found.` }, 404);
      }
      if (!app.is_public && !isAuthorized(req, this.env)) return jsonRes({ error: 'Unauthorized' }, 401);
      return new Response(injectEdgeRuntime(app.html, app), { status: 200, headers: { 'content-type': 'text/html; charset=utf-8', 'content-security-policy': this.env.PUBLIC_APP_CSP || DEFAULT_CSP, 'x-content-type-options': 'nosniff', 'cache-control': 'no-cache' } });
    }
    if (method === 'GET' && (p === '/phone/device' || (req.headers.get('upgrade') || '').toLowerCase() === 'websocket')) {
      return this.forwardWsToHost(req);
    }
    return this.forwardHttpToHost(req);
  }
}
