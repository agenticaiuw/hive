/**
 * Hive Cloudflare Releases, OTA & CI Coordinator Worker (Workers + R2 + SQLite Durable Object).
 */

import { CiCoordinatorDO, classifyChangedFiles, isBuilderAuthorized, jsonRes } from './coordinator_do.ts';
import type { ReleasesEnv } from './coordinator_do.ts';
import { verifyGitHubSignature } from './github.ts';
import { renderPortalHtml, renderRunHtml } from './portal.ts';
import {
  ROOT_OTA_ALIASES,
  attachCors,
  cleanR2Key,
  corsHeaders,
  inferContentType,
  serveR2Object,
} from './r2_serve.ts';
import {
  handleListReleases,
  handleMultipartUpload,
  handlePromoteRelease,
  handleSingleUpload,
} from './r2_upload.ts';
import { handleGitHubWebhook, handleManualDispatch } from './webhook.ts';

export {
  CiCoordinatorDO,
  classifyChangedFiles,
  cleanR2Key,
  inferContentType,
  isBuilderAuthorized,
  jsonRes,
  verifyGitHubSignature,
};
export type { ReleasesEnv };

const DO_NAME = 'hive-ci-main';

function getCoordinator(env: ReleasesEnv) {
  if (!env.CI_HUB) throw new Error('CI_HUB Durable Object binding missing');
  return env.CI_HUB.get(env.CI_HUB.idFromName(DO_NAME));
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

  if (p === '/webhook/github' && method === 'POST') {
    return attachCors(await handleGitHubWebhook(req, url, env, getCoordinator), req);
  }

  // Manual job dispatch & builder endpoints (BUILDER_TOKEN authenticated)
  if (
    p === '/api/jobs/dispatch' ||
    p.startsWith('/api/builders/') ||
    p.startsWith('/api/upload/') ||
    p === '/api/releases/promote'
  ) {
    if (!isBuilderAuthorized(req, env)) {
      return attachCors(jsonRes({ error: 'Unauthorized: valid BUILDER_TOKEN required.' }, 401), req);
    }
  }

  if (p === '/api/jobs/dispatch' && method === 'POST') {
    return attachCors(await handleManualDispatch(req, url, env, getCoordinator), req);
  }

  if (p.startsWith('/api/builders/') && method === 'POST') {
    const rawText = await req.text();
    let forwardedBody = rawText;
    if (p === '/api/builders/complete') {
      try {
        forwardedBody = JSON.stringify({
          ...(JSON.parse(rawText || '{}') as Record<string, unknown>),
          origin: url.origin,
        });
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

  if (p.startsWith('/api/upload/multipart/')) {
    const mpRes = await handleMultipartUpload(req, url, p, method, env);
    if (mpRes) return attachCors(mpRes, req);
  }

  if (p.startsWith('/api/upload/') && method === 'PUT') {
    return attachCors(await handleSingleUpload(req, url, p, env), req);
  }

  if (p === '/api/releases/promote' && method === 'POST') {
    return attachCors(await handlePromoteRelease(req, url, env), req);
  }

  if (p === '/api/ci/runs' && method === 'GET') {
    return attachCors(await getCoordinator(env).fetch(new Request(`${url.origin}/internal/status`)), req);
  }

  const runHtmlMatch = /^\/ci\/runs\/(\d+)$/.exec(p);
  if (runHtmlMatch && method === 'GET') {
    const doRes = await getCoordinator(env).fetch(new Request(`${url.origin}/internal/runs/${runHtmlMatch[1]}`));
    if (!doRes.ok) return attachCors(doRes, req);
    const data = (await doRes.json()) as { job: Record<string, unknown> };
    if (url.searchParams.get('format') === 'json') return attachCors(jsonRes(data), req);
    return attachCors(
      new Response(renderRunHtml(data.job), {
        status: 200,
        headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' },
      }),
      req
    );
  }

  if (p === '/api/releases/list' && method === 'GET') {
    return attachCors(await handleListReleases(url, env), req);
  }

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
