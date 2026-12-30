/**
 * Authenticated R2 single/multipart uploads, release promotion, and listing routes.
 */

import { jsonRes } from './github.ts';
import { cleanR2Key, inferContentType, purgeEdgeCaches } from './r2_serve.ts';
import type { ReleasesEnv } from './types.ts';

export async function handleMultipartUpload(
  req: Request,
  url: URL,
  p: string,
  method: string,
  env: ReleasesEnv
): Promise<Response | null> {
  if (!env.RELEASES) return jsonRes({ error: 'RELEASES R2 bucket not bound' }, 503);
  if (p === '/api/upload/multipart/start' && method === 'POST') {
    const b = (await req.json().catch(() => ({}))) as { key?: string; contentType?: string };
    const key = cleanR2Key(String(b.key || ''));
    if (!key) return jsonRes({ error: 'Invalid upload key' }, 400);
    if (!env.RELEASES.createMultipartUpload) return jsonRes({ error: 'R2 multipart upload unavailable' }, 501);
    const up = await env.RELEASES.createMultipartUpload(key, {
      httpMetadata: { contentType: b.contentType || inferContentType(key) },
    });
    return jsonRes({ ok: true, key, uploadId: (up as unknown as { uploadId: string }).uploadId });
  }
  if (p === '/api/upload/multipart/part' && method === 'PUT') {
    const key = cleanR2Key(url.searchParams.get('key') || '');
    const uploadId = (url.searchParams.get('uploadId') || '').trim();
    const partNumber = Number(url.searchParams.get('partNumber') || 0);
    if (!key || !uploadId || partNumber < 1) {
      return jsonRes({ error: 'key, uploadId, and partNumber>=1 required' }, 400);
    }
    if (!env.RELEASES.resumeMultipartUpload) return jsonRes({ error: 'R2 multipart upload unavailable' }, 501);
    const up = env.RELEASES.resumeMultipartUpload(key, uploadId);
    const uploaded = await up.uploadPart(partNumber, req.body || new Uint8Array(0));
    return jsonRes({ ok: true, partNumber: uploaded.partNumber, etag: uploaded.etag });
  }
  if (p === '/api/upload/multipart/complete' && method === 'POST') {
    const b = (await req.json().catch(() => ({}))) as {
      key?: string;
      uploadId?: string;
      parts?: Array<{ partNumber: number; etag: string }>;
    };
    const key = cleanR2Key(String(b.key || ''));
    const uploadId = String(b.uploadId || '').trim();
    if (!key || !uploadId || !Array.isArray(b.parts) || !b.parts.length) {
      return jsonRes({ error: 'key, uploadId, and parts required' }, 400);
    }
    if (!env.RELEASES.resumeMultipartUpload) return jsonRes({ error: 'R2 multipart upload unavailable' }, 501);
    const up = env.RELEASES.resumeMultipartUpload(key, uploadId);
    const obj = await up.complete(b.parts);
    if (key.startsWith('latest/')) await purgeEdgeCaches(url.origin, [key]);
    return jsonRes({ ok: true, key, etag: obj?.etag || '', size: obj?.size || 0 });
  }
  return null;
}

export async function handleSingleUpload(req: Request, url: URL, p: string, env: ReleasesEnv): Promise<Response> {
  if (!env.RELEASES) return jsonRes({ error: 'RELEASES R2 bucket not bound' }, 503);
  const key = cleanR2Key(p.slice('/api/upload/'.length));
  if (!key) return jsonRes({ error: 'Invalid upload key' }, 400);
  const hdrCt = (req.headers.get('content-type') || '').trim();
  const inferred = inferContentType(key);
  const contentType = hdrCt && !hdrCt.startsWith('text/plain') && hdrCt !== 'application/octet-stream' ? hdrCt : inferred;
  const body = await req.arrayBuffer();
  const putRes = (await env.RELEASES.put(key, body, { httpMetadata: { contentType } })) as {
    etag?: string;
    size?: number;
  } | null;
  if (key.startsWith('latest/')) await purgeEdgeCaches(url.origin, [key]);
  return jsonRes({ ok: true, key, size: body.byteLength, etag: putRes?.etag || '' });
}

export async function handlePromoteRelease(req: Request, url: URL, env: ReleasesEnv): Promise<Response> {
  if (!env.RELEASES) return jsonRes({ error: 'RELEASES R2 bucket not bound' }, 503);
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
  if (!sha || !tag) return jsonRes({ error: 'sha and tag required' }, 400);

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
  if (b.write_version !== false && promoted.includes(`${tag}/Hive-Mac.zip`)) {
    const verKey = `${tag}/version`;
    await env.RELEASES.put(verKey, `${sha.slice(0, 12)}\n`, {
      httpMetadata: { contentType: 'text/plain; charset=utf-8' },
    });
    promoted.push(verKey);
  }
  if (promoted.length) await purgeEdgeCaches(url.origin, promoted);

  let mdmNotified = false;
  if (b.ios_updated && env.IOS_OTA_WEBHOOK_URL) {
    try {
      const hdrs: Record<string, string> = { 'content-type': 'application/json' };
      if (env.IOS_OTA_WEBHOOK_TOKEN) hdrs.authorization = `Bearer ${env.IOS_OTA_WEBHOOK_TOKEN}`;
      const mRes = await fetch(env.IOS_OTA_WEBHOOK_URL, {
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
  return jsonRes({ ok: true, sha, tag, promoted, mdm_notified: mdmNotified });
}

export async function handleListReleases(url: URL, env: ReleasesEnv): Promise<Response> {
  if (!env.RELEASES) return jsonRes({ error: 'RELEASES R2 bucket not bound' }, 503);
  const prefix = url.searchParams.get('prefix') ?? 'latest/';
  const listed = await env.RELEASES.list({ prefix, limit: 200 });
  return jsonRes({
    ok: true,
    prefix,
    objects: listed.objects.map((o) => ({
      key: o.key,
      size: o.size,
      etag: o.httpEtag || o.etag || '',
      uploaded: o.uploaded || null,
    })),
  });
}
