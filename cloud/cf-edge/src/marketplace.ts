/** D1/R2 + DO-SQLite Add-on Marketplace handlers and PII/secret redaction. */

import type { D1DatabaseLike, EdgeEnv, MarketplaceAddonMeta, R2BucketLike, SqlStorage } from './edge_shared.ts';
import { MAX_APP_BYTES, cleanSlug, isAuthorized, jsonRes, sha256Hex } from './edge_shared.ts';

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
