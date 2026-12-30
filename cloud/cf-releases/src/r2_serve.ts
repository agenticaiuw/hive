/**
 * CORS, R2 key hygiene, edge caching, and Range/ETag object serving for Hive Releases.
 */

import { jsonRes } from './github.ts';
import type { R2ReleasesBucketLike } from './types.ts';

export const ROOT_OTA_ALIASES: Record<string, string> = {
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

export function corsHeaders(req: Request): Record<string, string> {
  return {
    'access-control-allow-origin': req.headers.get('origin') || '*',
    'access-control-allow-methods': 'GET, HEAD, POST, PUT, DELETE, OPTIONS',
    'access-control-allow-headers': 'Authorization, Content-Type, If-None-Match, Range, X-Hive-Builder-Token',
    'access-control-expose-headers': 'ETag, Content-Length, Content-Range, Accept-Ranges',
    vary: 'Origin',
  };
}

export function attachCors(res: Response, req: Request): Response {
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

function parseRangeHeader(
  rangeHdr: string | null,
  totalSize: number
): { offset: number; length: number; end: number } | null {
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

export async function purgeEdgeCaches(origin: string, keys: string[]): Promise<void> {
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

export async function serveR2Object(req: Request, bucket: R2ReleasesBucketLike, key: string): Promise<Response> {
  const method = req.method.toUpperCase();
  const cache = (globalThis as unknown as { caches?: { default?: Cache } }).caches?.default;
  const url = new URL(req.url);
  const isImmutable = key.startsWith('v/');
  const cacheable =
    (method === 'GET' || method === 'HEAD') &&
    !req.headers.has('range') &&
    !url.searchParams.has('t') &&
    !url.searchParams.has('ts');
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
