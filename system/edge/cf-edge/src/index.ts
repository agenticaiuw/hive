/**
 * Hive Cloudflare Edge Hub entrypoint (Workers Free Tier + SQLite Durable Object + D1/R2 Marketplace).
 */

import { HiveEdgeHubDO, canonicalJson, handleMarketplaceRequest, isAuthorized, jsonRes, stripPiiAndSecrets } from './hub_do.ts';
import type { EdgeEnv, MarketplaceAddonMeta } from './hub_do.ts';

export { HiveEdgeHubDO, canonicalJson, handleMarketplaceRequest, stripPiiAndSecrets };
export type { EdgeEnv, MarketplaceAddonMeta };

function corsHeaders(req: Request): Record<string, string> {
  return {
    'access-control-allow-origin': req.headers.get('origin') || '*',
    'access-control-allow-methods': 'GET, POST, PUT, PATCH, DELETE, OPTIONS',
    'access-control-allow-headers': 'Authorization, Content-Type, If-None-Match',
    'access-control-expose-headers': 'ETag, X-Hive-Sha256',
    vary: 'Origin',
  };
}

function attachCors(res: Response, req: Request): Response {
  if (res.status === 101) return res;
  const headers = new Headers(res.headers);
  for (const [k, v] of Object.entries(corsHeaders(req))) if (!headers.has(k)) headers.set(k, v);
  return new Response(res.body, { status: res.status, headers });
}

export async function handleEdgeRequest(req: Request, env: EdgeEnv): Promise<Response> {
  const url = new URL(req.url), p = url.pathname, method = req.method.toUpperCase();
  if (method === 'OPTIONS') return new Response(null, { status: 204, headers: corsHeaders(req) });
  const hasAuthHdr = Boolean(req.headers.get('authorization'));
  const requiresEdgeAuth =
    p === '/ws/host' || p === '/ws/client' || p === '/api/status' || p === '/api/publish' ||
    (p === '/api/marketplace/publish' && method === 'POST') ||
    (p.startsWith('/api/marketplace/bundles/') && method === 'DELETE') ||
    (p.startsWith('/api/apps/') && method === 'DELETE' && !hasAuthHdr) || (p === '/api/apps' && !hasAuthHdr);
  if (requiresEdgeAuth && !isAuthorized(req, env)) {
    return attachCors(jsonRes({ error: 'Unauthorized: provide valid EDGE_TOKEN.' }, 401), req);
  }
  if (p.startsWith('/api/marketplace/') && env.DB && env.ASSETS) {
    const mRes = await handleMarketplaceRequest(req, env);
    if (mRes) return attachCors(mRes, req);
  }
  const hubName = url.searchParams.get('hub')?.trim() || 'owner-hub';
  const res = await env.HIVE_HUB.get(env.HIVE_HUB.idFromName(hubName)).fetch(req);
  return attachCors(res, req);
}

export default { fetch: handleEdgeRequest };
