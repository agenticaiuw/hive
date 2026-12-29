/**
 * Hive Cloudflare Releases, OTA & CI Coordinator Worker (Workers + R2 + SQLite Durable Object).
 */

import {
  CiCoordinatorDO,
  classifyChangedFiles,
  constantTimeEqual,
  isBuilderAuthorized,
  jsonRes,
} from './coordinator_do.ts';
import type { Platform, R2ReleasesBucketLike, ReleasesEnv, RunMode } from './coordinator_do.ts';

export { CiCoordinatorDO, classifyChangedFiles, isBuilderAuthorized, jsonRes };
export type { ReleasesEnv };

const DO_NAME = 'hive-ci-main';

const ROOT_OTA_ALIASES: Record<string, string> = {
  '/manifest.plist': 'latest/manifest.plist',
  '/phone.json': 'latest/phone.json',
  '/source.json': 'latest/source.json',
  '/icon.png': 'latest/icon.png',
  '/index.html': 'latest/index.html',
  '/Hive.ipa': 'latest/Hive.ipa',
  '/Hive-Unsigned.ipa': 'latest/Hive-Unsigned.ipa',
};

const MUTABLE_META_FILES = new Set([
  'version',
  'phone-version',
  'android-version',
  'phone.json',
  'manifest.plist',
  'source.json',
  'releases.json',
  'hive-winget.yaml',
]);

function corsHeaders(req: Request): Record<string, string> {
  return {
    'access-control-allow-origin': req.headers.get('origin') || '*',
    'access-control-allow-methods': 'GET, HEAD, POST, PUT, DELETE, OPTIONS',
    'access-control-allow-headers': 'Authorization, Content-Type, If-None-Match, Range, X-Hive-Builder-Token',
    'access-control-expose-headers': 'ETag, Content-Length, Content-Range, Accept-Ranges',
    vary: 'Origin',
  };
}

function attachCors(res: Response, req: Request): Response {
  const headers = new Headers(res.headers);
  for (const [k, v] of Object.entries(corsHeaders(req))) {
    if (!headers.has(k)) headers.set(k, v);
  }
  return new Response(res.body, { status: res.status, headers });
}

export function cleanR2Key(raw: string): string | null {
  const decoded = decodeURIComponent(raw).replace(/^\/+/, '').trim();
  if (!decoded || decoded.includes('..') || decoded.includes('\\') || /[\x00-\x1f]/.test(decoded)) {
    return null;
  }
  return decoded;
}

export function inferContentType(key: string): string {
  const name = key.split('/').pop()?.toLowerCase() || '';
  if (name.endsWith('.plist')) return 'application/xml; charset=utf-8';
  if (name.endsWith('.json')) return 'application/json; charset=utf-8';
  if (name.endsWith('.html')) return 'text/html; charset=utf-8';
  if (name.endsWith('.yaml') || name.endsWith('.yml')) return 'text/yaml; charset=utf-8';
  if (name.endsWith('.png')) return 'image/png';
  if (name.endsWith('.zip')) return 'application/zip';
  if (name.endsWith('.dmg')) return 'application/x-apple-diskimage';
  if (name.endsWith('.ipa') || name.endsWith('.apk') || name.endsWith('.exe') || name.endsWith('.msix')) {
    return 'application/octet-stream';
  }
  if (name === 'version' || name === 'phone-version' || name === 'android-version') {
    return 'text/plain; charset=utf-8';
  }
  return 'application/octet-stream';
}

function cacheControlForKey(key: string): string {
  if (key.startsWith('v/')) return 'public, max-age=31536000, immutable';
  const base = key.split('/').pop() || '';
  if (MUTABLE_META_FILES.has(base)) return 'public, max-age=0, must-revalidate';
  return 'public, max-age=60, stale-while-revalidate=300';
}

function parseRangeHeader(rangeHdr: string | null, totalSize: number): { offset: number; length: number; end: number } | null {
  if (!rangeHdr || totalSize <= 0) return null;
  const m = /^bytes=(\d*)-(\d*)$/i.exec(rangeHdr.trim());
  if (!m) return null;
  let start = m[1] ? Number(m[1]) : -1;
  let end = m[2] ? Number(m[2]) : -1;
  if (start === -1 && end >= 0) {
    const suffix = Math.min(end, totalSize);
    start = totalSize - suffix;
    end = totalSize - 1;
  } else if (start >= 0) {
    if (end === -1 || end >= totalSize) end = totalSize - 1;
  } else {
    return null;
  }
  if (start < 0 || start > end || start >= totalSize) return null;
  return { offset: start, length: end - start + 1, end };
}

async function purgeEdgeCaches(origin: string, keys: string[]): Promise<void> {
  const cache = (globalThis as unknown as { caches?: { default?: Cache } }).caches?.default;
  if (!cache) return;
  const urls = new Set<string>();
  for (const key of keys) {
    urls.add(`${origin}/${key}`);
    if (key === 'latest/Hive-Mac.zip') {
      urls.add(`${origin}/latest/Hive.app.zip`);
      urls.add(`${origin}/releases/download/latest/Hive.app.zip`);
    }
    if (key.startsWith('latest/')) {
      const asset = key.slice('latest/'.length);
      urls.add(`${origin}/releases/download/latest/${asset}`);
      const rootAlias = `/${asset}`;
      if (ROOT_OTA_ALIASES[rootAlias]) urls.add(`${origin}${rootAlias}`);
    }
  }
  urls.add(`${origin}/`);
  await Promise.allSettled([...urls].map((u) => cache.delete(new Request(u, { method: 'GET' }))));
}

async function serveR2Object(req: Request, bucket: R2ReleasesBucketLike, key: string): Promise<Response> {
  const method = req.method.toUpperCase();
  const cache = (globalThis as unknown as { caches?: { default?: Cache } }).caches?.default;
  const url = new URL(req.url);
  const isImmutable = key.startsWith('v/');
  const cacheable = (method === 'GET' || method === 'HEAD') && !req.headers.has('range') && !url.searchParams.has('t') && !url.searchParams.has('ts');
  const cacheKey = new Request(`${url.origin}/${key}`, { method: 'GET' });
  if (cache && cacheable && isImmutable) {
    const hit = await cache.match(cacheKey);
    if (hit) {
      return method === 'HEAD' ? new Response(null, { status: hit.status, headers: hit.headers }) : hit;
    }
  }

  const headObj = await bucket.head(key);
  if (!headObj && key.endsWith('/Hive.app.zip')) {
    return serveR2Object(req, bucket, `${key.slice(0, -'/Hive.app.zip'.length)}/Hive-Mac.zip`);
  }
  if (!headObj) return jsonRes({ error: `Artifact not found: ${key}` }, 404);
  const etag = headObj.httpEtag || (headObj.etag ? `"${headObj.etag.replace(/"/g, '')}"` : '');
  const ifNoneMatch = req.headers.get('if-none-match');
  if (etag && ifNoneMatch && ifNoneMatch.split(',').some((t) => t.trim() === etag || t.trim() === '*')) {
    return new Response(null, {
      status: 304,
      headers: {
        etag,
        'cache-control': cacheControlForKey(key),
      },
    });
  }

  const rangeSpec = parseRangeHeader(req.headers.get('range'), headObj.size);
  const contentType = headObj.httpMetadata?.contentType || inferContentType(key);
  const headers: Record<string, string> = {
    'content-type': contentType,
    'cache-control': cacheControlForKey(key),
    'accept-ranges': 'bytes',
  };
  if (etag) headers.etag = etag;
  const filename = key.split('/').pop() || 'artifact';
  if (/\.(dmg|zip|ipa|apk|exe|msix)$/i.test(filename)) {
    headers['content-disposition'] = `attachment; filename="${filename}"`;
  }

  if (method === 'HEAD') {
    if (rangeSpec) {
      headers['content-length'] = String(rangeSpec.length);
      headers['content-range'] = `bytes ${rangeSpec.offset}-${rangeSpec.end}/${headObj.size}`;
      return new Response(null, { status: 206, headers });
    }
    headers['content-length'] = String(headObj.size);
    return new Response(null, { status: 200, headers });
  }

  const obj = rangeSpec
    ? await bucket.get(key, { range: { offset: rangeSpec.offset, length: rangeSpec.length } })
    : await bucket.get(key);
  if (!obj) return jsonRes({ error: `Artifact not found: ${key}` }, 404);

  if (rangeSpec) {
    headers['content-length'] = String(rangeSpec.length);
    headers['content-range'] = `bytes ${rangeSpec.offset}-${rangeSpec.end}/${headObj.size}`;
    return new Response(obj.body as BodyInit, { status: 206, headers });
  }

  headers['content-length'] = String(obj.size ?? headObj.size);
  const res = new Response(obj.body as BodyInit, { status: 200, headers });
  if (cache && cacheable && isImmutable && (obj.size ?? headObj.size) < 50 * 1024 * 1024) {
    await cache.put(cacheKey, res.clone());
  }
  return res;
}

export async function verifyGitHubSignature(secret: string, signatureHeader: string | null, rawBody: Uint8Array): Promise<boolean> {
  if (!secret || !signatureHeader || !signatureHeader.startsWith('sha256=')) return false;
  const sigHex = signatureHeader.slice('sha256='.length).trim().toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(sigHex)) return false;
  const key = await crypto.subtle.importKey(
    'raw',
    new TextEncoder().encode(secret),
    { name: 'HMAC', hash: 'SHA-256' },
    false,
    ['sign']
  );
  const mac = new Uint8Array(await crypto.subtle.sign('HMAC', key, rawBody));
  const expectedHex = [...mac].map((b) => b.toString(16).padStart(2, '0')).join('');
  return constantTimeEqual(sigHex, expectedHex);
}

function collectPushChangedFiles(payload: Record<string, unknown>): string[] {
  const commits = Array.isArray(payload.commits) ? payload.commits : [];
  const out = new Set<string>();
  for (const c of commits) {
    if (!c || typeof c !== 'object') continue;
    const rec = c as Record<string, unknown>;
    for (const k of ['added', 'modified', 'removed']) {
      const arr = rec[k];
      if (Array.isArray(arr)) {
        for (const f of arr) if (typeof f === 'string' && f.trim()) out.add(f.trim());
      }
    }
  }
  return [...out];
}

async function fetchPrChangedFiles(env: ReleasesEnv, repo: string, prNumber: number): Promise<string[]> {
  const tok = String(env.GITHUB_TOKEN || '').trim();
  if (!tok || !repo || prNumber <= 0) return [];
  try {
    const res = await fetch(`https://api.github.com/repos/${repo}/pulls/${prNumber}/files?per_page=100`, {
      headers: {
        authorization: `Bearer ${tok}`,
        accept: 'application/vnd.github+json',
        'user-agent': 'hive-releases-worker',
      },
    });
    if (!res.ok) return [];
    const items = (await res.json()) as Array<{ filename?: string }>;
    return Array.isArray(items) ? items.map((x) => String(x.filename || '').trim()).filter(Boolean) : [];
  } catch {
    return [];
  }
}

function getCoordinator(env: ReleasesEnv) {
  if (!env.CI_HUB) throw new Error('CI_HUB Durable Object binding missing');
  return env.CI_HUB.get(env.CI_HUB.idFromName(DO_NAME));
}

function escHtml(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

function renderPortalHtml(origin: string, version: string, artifacts: Array<{ key: string; size: number }>, ciData: { jobs?: Array<Record<string, unknown>>; builders?: Array<Record<string, unknown>> }): string {
  const latestFiles = artifacts.filter((a) => a.key.startsWith('latest/'));
  const rows = latestFiles
    .map((a) => {
      const name = a.key.slice('latest/'.length);
      const mb = a.size >= 1048576 ? `${(a.size / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(a.size / 1024))} KB`;
      return `<tr><td><a href="/latest/${escHtml(name)}">${escHtml(name)}</a></td><td>${mb}</td></tr>`;
    })
    .join('');
  const jobs = (ciData.jobs || [])
    .slice(0, 12)
    .map((j) => {
      const st = String(j.conclusion || j.status || '');
      const color = st === 'success' ? '#34d399' : st === 'failure' ? '#f87171' : '#fbbf24';
      return `<tr><td><a href="/ci/runs/${escHtml(String(j.id))}">#${escHtml(String(j.id))}</a></td><td>${escHtml(String(j.platform))} (${escHtml(String(j.run_mode))})</td><td><code>${escHtml(String(j.sha).slice(0, 12))}</code></td><td style="color:${color}">${escHtml(st)}</td><td>${escHtml(String(j.summary || j.phase || ''))}</td></tr>`;
    })
    .join('');
  return `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Hive Releases &amp; CI</title>
<style>body{margin:0;background:#0b0d12;color:#e5e7eb;font:14px/1.5 -apple-system,BlinkMacSystemFont,sans-serif;padding:28px}.wrap{max-width:920px;margin:0 auto}h1,h2{margin:0 0 12px}code{background:#161b26;padding:2px 6px;border-radius:6px}table{width:100%;border-collapse:collapse;margin-bottom:24px;background:#121620;border-radius:10px;overflow:hidden}th,td{padding:10px 12px;border-bottom:1px solid #1f2533;text-align:left}a{color:#60a5fa;text-decoration:none}</style>
<div class="wrap"><h1>Hive Releases &amp; CI</h1><p>Latest: <code>${escHtml(version || 'uninitialized')}</code> · <a href="${escHtml(origin)}/manifest.plist">iOS OTA manifest.plist</a> · <a href="${escHtml(origin)}/source.json">SideStore source.json</a> · <a href="${escHtml(origin)}/api/ci/runs">JSON CI status</a></p>
<h2>Latest Artifacts</h2><table><thead><tr><th>Artifact</th><th>Size</th></tr></thead><tbody>${rows || '<tr><td colspan="2">No artifacts uploaded yet</td></tr>'}</tbody></table>
<h2>Recent CI Runs</h2><table><thead><tr><th>Run</th><th>Builder</th><th>Commit</th><th>Status</th><th>Summary</th></tr></thead><tbody>${jobs || '<tr><td colspan="5">No CI runs yet</td></tr>'}</tbody></table></div>`;
}

export async function handleReleasesRequest(req: Request, env: ReleasesEnv): Promise<Response> {
  const url = new URL(req.url);
  const p = url.pathname;
  const method = req.method.toUpperCase();
  if (method === 'OPTIONS') return new Response(null, { status: 204, headers: corsHeaders(req) });

  if (p === '/health' && (method === 'GET' || method === 'HEAD')) {
    let latestVersion = '';
    if (env.RELEASES) {
      const vObj = await env.RELEASES.get('latest/version');
      if (vObj) latestVersion = (await vObj.text()).trim();
    }
    let ciSummary: Record<string, unknown> = {};
    if (env.CI_HUB) {
      const stRes = await getCoordinator(env).fetch(new Request(`${url.origin}/internal/status`));
      if (stRes.ok) ciSummary = (await stRes.json()) as Record<string, unknown>;
    }
    return attachCors(
      jsonRes({
        ok: true,
        service: 'hive-releases',
        r2_bound: Boolean(env.RELEASES),
        do_bound: Boolean(env.CI_HUB),
        latest_version: latestVersion || null,
        builders: ciSummary.builders || [],
        recent_jobs: Array.isArray(ciSummary.jobs) ? ciSummary.jobs.slice(0, 5) : [],
      }),
      req
    );
  }

  // GitHub webhook intake (HMAC-SHA256 verified)
  if (p === '/webhook/github' && method === 'POST') {
    const secret = String(env.GITHUB_WEBHOOK_SECRET || '').trim();
    const raw = new Uint8Array(await req.arrayBuffer());
    if (!(await verifyGitHubSignature(secret, req.headers.get('x-hub-signature-256'), raw))) {
      return attachCors(jsonRes({ error: 'Invalid GitHub webhook signature' }, 401), req);
    }
    const ghEvent = (req.headers.get('x-github-event') || '').trim();
    if (ghEvent === 'ping') return attachCors(jsonRes({ ok: true, pong: true }), req);
    let payload: Record<string, unknown>;
    try {
      payload = JSON.parse(new TextDecoder().decode(raw)) as Record<string, unknown>;
    } catch {
      return attachCors(jsonRes({ error: 'Invalid JSON payload' }, 400), req);
    }

    const repoFull = String((payload.repository as Record<string, unknown> | undefined)?.full_name || env.GITHUB_REPO || 'agenticaiuw/hive');
    let sha = '';
    let ref = '';
    let prNumber = 0;
    let isFork = false;
    let changedFiles: string[] = [];

    if (ghEvent === 'push') {
      if (payload.deleted) return attachCors(jsonRes({ ok: true, skipped: 'branch deleted' }), req);
      ref = String(payload.ref || '');
      sha = String(payload.after || '');
      if (ref !== 'refs/heads/main' && !ref.startsWith('refs/tags/v')) {
        return attachCors(jsonRes({ ok: true, skipped: `ignored ref ${ref}` }), req);
      }
      changedFiles = collectPushChangedFiles(payload);
    } else if (ghEvent === 'pull_request') {
      const action = String(payload.action || '');
      if (!['opened', 'synchronize', 'reopened'].includes(action)) {
        return attachCors(jsonRes({ ok: true, skipped: `ignored PR action ${action}` }), req);
      }
      const pr = (payload.pull_request || {}) as Record<string, unknown>;
      const head = (pr.head || {}) as Record<string, unknown>;
      const base = (pr.base || {}) as Record<string, unknown>;
      sha = String(head.sha || '');
      ref = `refs/pull/${payload.number || 0}/merge`;
      prNumber = Number(payload.number || 0);
      const headRepo = String((head.repo as Record<string, unknown> | undefined)?.full_name || '');
      const baseRepo = String((base.repo as Record<string, unknown> | undefined)?.full_name || repoFull);
      isFork = Boolean(headRepo && baseRepo && headRepo !== baseRepo);
      changedFiles = await fetchPrChangedFiles(env, repoFull, prNumber);
    } else {
      return attachCors(jsonRes({ ok: true, skipped: `ignored event ${ghEvent}` }), req);
    }

    if (!/^[0-9a-f]{7,40}$/i.test(sha)) {
      return attachCors(jsonRes({ error: 'Missing commit SHA in webhook payload' }, 400), req);
    }
    const targets = classifyChangedFiles(changedFiles, ghEvent, ref, isFork);
    if (!targets.length) {
      return attachCors(jsonRes({ ok: true, skipped: 'no CI targets affected', sha }), req);
    }
    const doRes = await getCoordinator(env).fetch(
      new Request(`${url.origin}/internal/enqueue`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          sha,
          ref,
          event: ghEvent,
          pr_number: prNumber,
          is_fork: isFork,
          changed_files: changedFiles,
          targets,
          origin: url.origin,
        }),
      })
    );
    return attachCors(doRes, req);
  }

  // Manual job dispatch & builder endpoints (BUILDER_TOKEN authenticated)
  if (p === '/api/jobs/dispatch' || p.startsWith('/api/builders/') || p.startsWith('/api/upload/') || p === '/api/releases/promote') {
    if (!isBuilderAuthorized(req, env)) {
      return attachCors(jsonRes({ error: 'Unauthorized: valid BUILDER_TOKEN required.' }, 401), req);
    }
  }

  if (p === '/api/jobs/dispatch' && method === 'POST') {
    const body = (await req.json().catch(() => ({}))) as {
      sha?: string;
      ref?: string;
      platforms?: Platform[];
      mode?: RunMode;
      extra?: Record<string, unknown>;
    };
    const sha = String(body.sha || '').trim();
    if (!/^[0-9a-f]{7,40}$/i.test(sha)) {
      return attachCors(jsonRes({ error: 'Valid git commit SHA required.' }, 400), req);
    }
    const platforms = Array.isArray(body.platforms) && body.platforms.length ? body.platforms : (['linux', 'mac'] as Platform[]);
    const runMode: RunMode = body.mode === 'check' || body.mode === 'phone' ? body.mode : 'release';
    const targets = platforms
      .filter((x): x is Platform => x === 'linux' || x === 'mac')
      .map((platform) => ({ platform, runMode }));
    const doRes = await getCoordinator(env).fetch(
      new Request(`${url.origin}/internal/enqueue`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          sha,
          ref: String(body.ref || 'refs/heads/main'),
          event: 'manual',
          targets,
          extra: body.extra || {},
          origin: url.origin,
        }),
      })
    );
    return attachCors(doRes, req);
  }

  if (p.startsWith('/api/builders/') && method === 'POST') {
    const rawText = await req.text();
    let forwardedBody = rawText;
    if (p === '/api/builders/complete') {
      try {
        forwardedBody = JSON.stringify({ ...(JSON.parse(rawText || '{}') as Record<string, unknown>), origin: url.origin });
      } catch {
        forwardedBody = JSON.stringify({ origin: url.origin });
      }
    }
    const doRes = await getCoordinator(env).fetch(
      new Request(`${url.origin}${p}`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: forwardedBody,
      })
    );
    return attachCors(doRes, req);
  }

  // R2 Upload API (single PUT or multipart for >95 MB binaries)
  if (p.startsWith('/api/upload/multipart/')) {
    if (!env.RELEASES) return attachCors(jsonRes({ error: 'RELEASES R2 bucket not bound' }, 503), req);
    if (p === '/api/upload/multipart/start' && method === 'POST') {
      const b = (await req.json().catch(() => ({}))) as { key?: string; contentType?: string };
      const key = cleanR2Key(String(b.key || ''));
      if (!key) return attachCors(jsonRes({ error: 'Invalid upload key' }, 400), req);
      if (!env.RELEASES.createMultipartUpload) return attachCors(jsonRes({ error: 'R2 multipart upload unavailable' }, 501), req);
      const up = await env.RELEASES.createMultipartUpload(key, {
        httpMetadata: { contentType: b.contentType || inferContentType(key) },
      });
      return attachCors(jsonRes({ ok: true, key, uploadId: (up as unknown as { uploadId: string }).uploadId }), req);
    }
    if (p === '/api/upload/multipart/part' && method === 'PUT') {
      const key = cleanR2Key(url.searchParams.get('key') || '');
      const uploadId = (url.searchParams.get('uploadId') || '').trim();
      const partNumber = Number(url.searchParams.get('partNumber') || 0);
      if (!key || !uploadId || partNumber < 1) return attachCors(jsonRes({ error: 'key, uploadId, and partNumber>=1 required' }, 400), req);
      if (!env.RELEASES.resumeMultipartUpload) return attachCors(jsonRes({ error: 'R2 multipart upload unavailable' }, 501), req);
      const up = env.RELEASES.resumeMultipartUpload(key, uploadId);
      const uploaded = await up.uploadPart(partNumber, req.body || new Uint8Array(0));
      return attachCors(jsonRes({ ok: true, partNumber: uploaded.partNumber, etag: uploaded.etag }), req);
    }
    if (p === '/api/upload/multipart/complete' && method === 'POST') {
      const b = (await req.json().catch(() => ({}))) as { key?: string; uploadId?: string; parts?: Array<{ partNumber: number; etag: string }> };
      const key = cleanR2Key(String(b.key || ''));
      const uploadId = String(b.uploadId || '').trim();
      if (!key || !uploadId || !Array.isArray(b.parts) || !b.parts.length) {
        return attachCors(jsonRes({ error: 'key, uploadId, and parts required' }, 400), req);
      }
      if (!env.RELEASES.resumeMultipartUpload) return attachCors(jsonRes({ error: 'R2 multipart upload unavailable' }, 501), req);
      const up = env.RELEASES.resumeMultipartUpload(key, uploadId);
      const obj = await up.complete(b.parts);
      if (key.startsWith('latest/')) await purgeEdgeCaches(url.origin, [key]);
      return attachCors(jsonRes({ ok: true, key, etag: obj?.etag || '', size: obj?.size || 0 }), req);
    }
  }

  if (p.startsWith('/api/upload/') && method === 'PUT') {
    if (!env.RELEASES) return attachCors(jsonRes({ error: 'RELEASES R2 bucket not bound' }, 503), req);
    const key = cleanR2Key(p.slice('/api/upload/'.length));
    if (!key) return attachCors(jsonRes({ error: 'Invalid upload key' }, 400), req);
    const hdrCt = (req.headers.get('content-type') || '').trim();
    const inferred = inferContentType(key);
    const contentType = hdrCt && !hdrCt.startsWith('text/plain') && hdrCt !== 'application/octet-stream' ? hdrCt : inferred;
    const body = await req.arrayBuffer();
    const putRes = (await env.RELEASES.put(key, body, { httpMetadata: { contentType } })) as { etag?: string; size?: number } | null;
    if (key.startsWith('latest/')) await purgeEdgeCaches(url.origin, [key]);
    return attachCors(jsonRes({ ok: true, key, size: body.byteLength, etag: putRes?.etag || '' }), req);
  }

  if (p === '/api/releases/promote' && method === 'POST') {
    if (!env.RELEASES) return attachCors(jsonRes({ error: 'RELEASES R2 bucket not bound' }, 503), req);
    const b = (await req.json().catch(() => ({}))) as {
      sha?: string;
      tag?: string;
      assets?: string[];
      write_version?: boolean;
      ios_updated?: boolean;
      build?: number;
    };
    const sha = String(b.sha || '').trim();
    const tag = String(b.tag || 'latest').replace(/[^a-zA-Z0-9._-]/g, '');
    if (!sha || !tag) return attachCors(jsonRes({ error: 'sha and tag required' }, 400), req);

    const prefix = `v/${sha}/`;
    const listed = await env.RELEASES.list({ prefix, limit: 100 });
    const want = Array.isArray(b.assets) && b.assets.length ? new Set(b.assets) : null;
    const promoted: string[] = [];
    for (const item of listed.objects) {
      const name = item.key.slice(prefix.length);
      if (!name || (want && !want.has(name))) continue;
      const src = await env.RELEASES.get(item.key);
      if (!src) continue;
      const dstKey = `${tag}/${name}`;
      await env.RELEASES.put(dstKey, src.body, {
        httpMetadata: { contentType: src.httpMetadata?.contentType || inferContentType(name) },
      });
      promoted.push(dstKey);
    }
    if (b.write_version !== false) {
      const verKey = `${tag}/version`;
      await env.RELEASES.put(verKey, `${sha.slice(0, 12)}\n`, {
        httpMetadata: { contentType: 'text/plain; charset=utf-8' },
      });
      promoted.push(verKey);
    }
    if (promoted.length) await purgeEdgeCaches(url.origin, promoted);

    let mdmNotified = false;
    if (b.ios_updated && env.FOCUS_FORTRESS_WEBHOOK_URL) {
      try {
        const hdrs: Record<string, string> = { 'content-type': 'application/json' };
        if (env.FOCUS_FORTRESS_TOKEN) hdrs.authorization = `Bearer ${env.FOCUS_FORTRESS_TOKEN}`;
        const mRes = await fetch(env.FOCUS_FORTRESS_WEBHOOK_URL, {
          method: 'POST',
          headers: hdrs,
          body: JSON.stringify({
            event: 'ios_ota_updated',
            sha,
            bundle_id: 'app.hive.xctrunner',
            manifest_url: `${url.origin}/manifest.plist`,
            ...(typeof b.build === 'number' && b.build > 0 ? { build: b.build } : {}),
          }),
        });
        mdmNotified = mRes.ok;
      } catch {
        mdmNotified = false;
      }
    }
    return attachCors(jsonRes({ ok: true, sha, tag, promoted, mdm_notified: mdmNotified }), req);
  }

  // Public CI & release inspection endpoints
  if (p === '/api/ci/runs' && method === 'GET') {
    const doRes = await getCoordinator(env).fetch(new Request(`${url.origin}/internal/status`));
    return attachCors(doRes, req);
  }

  const runHtmlMatch = /^\/ci\/runs\/(\d+)$/.exec(p);
  if (runHtmlMatch && method === 'GET') {
    const doRes = await getCoordinator(env).fetch(new Request(`${url.origin}/internal/runs/${runHtmlMatch[1]}`));
    if (!doRes.ok) return attachCors(doRes, req);
    const data = (await doRes.json()) as { job: Record<string, unknown> };
    if (url.searchParams.get('format') === 'json') return attachCors(jsonRes(data), req);
    const j = data.job;
    const html = `<!doctype html><meta charset="utf-8"><title>Hive CI Run #${escHtml(String(j.id))}</title>
<style>body{margin:0;background:#0b0d12;color:#e5e7eb;font:14px/1.5 -apple-system,sans-serif;padding:28px}.wrap{max-width:900px;margin:0 auto}pre{background:#121620;padding:16px;border-radius:10px;overflow:auto;white-space:pre-wrap}a{color:#60a5fa}</style>
<div class="wrap"><p><a href="/">← Hive Releases &amp; CI</a></p><h1>CI Run #${escHtml(String(j.id))} (${escHtml(String(j.platform))} · ${escHtml(String(j.run_mode))})</h1>
<p>Commit: <code>${escHtml(String(j.sha))}</code> · Status: <b>${escHtml(String(j.conclusion || j.status))}</b></p>
<p>${escHtml(String(j.summary || j.phase || ''))}</p>
<pre>${escHtml(String(j.log_tail || '(no log output yet)'))}</pre></div>`;
    return attachCors(new Response(html, { status: 200, headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' } }), req);
  }

  if (p === '/api/releases/list' && method === 'GET') {
    if (!env.RELEASES) return attachCors(jsonRes({ error: 'RELEASES R2 bucket not bound' }, 503), req);
    const prefix = url.searchParams.get('prefix') ?? 'latest/';
    const listed = await env.RELEASES.list({ prefix, limit: 200 });
    return attachCors(
      jsonRes({
        ok: true,
        prefix,
        objects: listed.objects.map((o) => ({ key: o.key, size: o.size, etag: o.httpEtag || o.etag || '', uploaded: o.uploaded || null })),
      }),
      req
    );
  }

  // Public R2 Artifact & OTA routes
  if (method === 'GET' || method === 'HEAD') {
    if (!env.RELEASES) return attachCors(jsonRes({ error: 'RELEASES R2 bucket not bound' }, 503), req);
    if (p === '/') {
      let version = '';
      const vObj = await env.RELEASES.get('latest/version');
      if (vObj) version = (await vObj.text()).trim();
      const listed = await env.RELEASES.list({ prefix: 'latest/', limit: 100 });
      let ciData: { jobs?: Array<Record<string, unknown>>; builders?: Array<Record<string, unknown>> } = {};
      if (env.CI_HUB) {
        const stRes = await getCoordinator(env).fetch(new Request(`${url.origin}/internal/status`));
        if (stRes.ok) ciData = (await stRes.json()) as typeof ciData;
      }
      return attachCors(
        new Response(renderPortalHtml(url.origin, version, listed.objects, ciData), {
          status: 200,
          headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-cache' },
        }),
        req
      );
    }
    if (ROOT_OTA_ALIASES[p]) {
      return attachCors(await serveR2Object(req, env.RELEASES, ROOT_OTA_ALIASES[p]), req);
    }
    const dlMatch = /^\/releases\/download\/(latest|canary)\/(.+)$/.exec(p);
    if (dlMatch) {
      const key = cleanR2Key(`${dlMatch[1]}/${dlMatch[2]}`);
      if (!key) return attachCors(jsonRes({ error: 'Invalid artifact path' }, 400), req);
      return attachCors(await serveR2Object(req, env.RELEASES, key), req);
    }
    if (p.startsWith('/latest/') || p.startsWith('/canary/') || p.startsWith('/v/')) {
      const key = cleanR2Key(p.slice(1));
      if (!key) return attachCors(jsonRes({ error: 'Invalid artifact path' }, 400), req);
      return attachCors(await serveR2Object(req, env.RELEASES, key), req);
    }
  }

  return attachCors(jsonRes({ error: 'Not found' }, 404), req);
}

export default { fetch: handleReleasesRequest };
