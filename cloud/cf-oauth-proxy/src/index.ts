/**
 * Hive Cloudflare Workers Free Plan OAuth & Subscription Proxy
 *
 * Implements Pocket-style Codex CLI OAuth 2.0 PKCE + serialized single-flight token refresh
 * inside a SQLite-backed Durable Object (available on Cloudflare Workers Free tier), plus
 * Claude Code and Google Antigravity OAuth token vaults with explicit WAF/403 diagnostics.
 *
 * Security:
 * - Every mutating/proxy route requires `Authorization: Bearer <PROXY_SECRET>` (set via `wrangler secret put PROXY_SECRET`).
 * - Refresh tokens are serialized inside `TokenVaultDO` so concurrent requests never race & invalidate rotating tokens.
 */

export interface Env {
  TOKEN_VAULT: DurableObjectNamespace;
  PROXY_SECRET?: string;
  CODEX_CLIENT_ID?: string;
  CODEX_AUTH_BASE?: string;
  CODEX_API_BASE?: string;
  CLAUDE_TOKEN_URL?: string;
  CLAUDE_API_BASE?: string;
}

export interface StoredToken {
  provider: 'codex' | 'claude' | 'antigravity';
  access_token: string;
  refresh_token: string;
  id_token?: string;
  account_id?: string;
  expires_at: number; // unix ms
  updated_at: number;
}

const DEFAULT_CODEX_CLIENT_ID = 'app_EMoamEEZ73f0CkXaXp7hrann';
const DEFAULT_CODEX_AUTH_BASE = 'https://auth.openai.com';
const DEFAULT_CODEX_API_BASE = 'https://chatgpt.com/backend-api/codex';
const DEFAULT_CLAUDE_TOKEN_URL = 'https://console.anthropic.com/v1/oauth/token';
const DEFAULT_CLAUDE_API_BASE = 'https://api.anthropic.com/v1';

export function base64UrlEncode(bytes: Uint8Array): string {
  let bin = '';
  for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
  return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

export async function createPkcePair(): Promise<{ verifier: string; challenge: string; state: string }> {
  const rand = (n: number) => {
    const b = new Uint8Array(n);
    crypto.getRandomValues(b);
    return base64UrlEncode(b);
  };
  const verifier = rand(48);
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier)));
  return { verifier, challenge: base64UrlEncode(digest), state: rand(24) };
}

export function buildCodexAuthorizeUrl(opts: {
  clientId?: string;
  authBase?: string;
  redirectUri: string;
  challenge: string;
  state: string;
}): string {
  const base = (opts.authBase || DEFAULT_CODEX_AUTH_BASE).replace(/\/$/, '');
  const u = new URL(`${base}/oauth/authorize`);
  u.searchParams.set('response_type', 'code');
  u.searchParams.set('client_id', opts.clientId || DEFAULT_CODEX_CLIENT_ID);
  u.searchParams.set('redirect_uri', opts.redirectUri);
  u.searchParams.set('scope', 'openid profile email offline_access');
  u.searchParams.set('code_challenge', opts.challenge);
  u.searchParams.set('code_challenge_method', 'S256');
  u.searchParams.set('id_token_add_organizations', 'true');
  u.searchParams.set('codex_cli_simplified_flow', 'true');
  u.searchParams.set('state', opts.state);
  return u.toString();
}

export function extractJwtExpMs(token: string, fallbackMs = Date.now() + 50 * 60_000): number {
  try {
    const parts = token.split('.');
    if (parts.length < 2) return fallbackMs;
    const b64 = parts[1].replace(/-/g, '+').replace(/_/g, '/');
    const pad = b64 + '='.repeat((4 - (b64.length % 4)) % 4);
    const json = JSON.parse(atob(pad));
    if (typeof json.exp === 'number' && json.exp > 1e9) return json.exp * 1000;
  } catch { /* ignore */ }
  return fallbackMs;
}

export function parseImportedAuth(provider: 'codex' | 'claude' | 'antigravity', body: any): StoredToken {
  const src = body?.tokens && typeof body.tokens === 'object' ? body.tokens : body?.claudeAiOauth || body || {};
  const access_token = String(src.access_token || src.accessToken || '').trim();
  const refresh_token = String(src.refresh_token || src.refreshToken || '').trim();
  if (!access_token && !refresh_token) throw new Error(`Missing access_token or refresh_token for ${provider}`);
  const rawExp = Number(src.expires_at || src.expiresAt || 0);
  const expires_at = rawExp > 1e12 ? rawExp : rawExp > 1e9 ? rawExp * 1000 : extractJwtExpMs(access_token);
  return {
    provider,
    access_token,
    refresh_token,
    id_token: String(src.id_token || '').trim() || undefined,
    account_id: String(src.account_id || src.accountId || '').trim() || undefined,
    expires_at,
    updated_at: Date.now(),
  };
}

function jsonRes(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' },
  });
}

function checkAuth(req: Request, env: Env): Response | null {
  const secret = (env.PROXY_SECRET || '').trim();
  if (!secret) return null;
  const hdr = req.headers.get('authorization') || '';
  const tok = hdr.startsWith('Bearer ') ? hdr.slice(7).trim() : '';
  if (tok !== secret) return jsonRes({ error: 'Unauthorized' }, 401);
  return null;
}

/**
 * Single-flight Durable Object holding OAuth tokens + pending PKCE state.
 * Guarantees concurrent requests share one refresh flight so single-use refresh tokens never race.
 */
export class TokenVaultDO {
  private state: DurableObjectState;
  private env: Env;
  private inflight: Map<string, Promise<StoredToken>> = new Map();

  constructor(state: DurableObjectState, env: Env) {
    this.state = state;
    this.env = env;
  }

  private async getToken(provider: string): Promise<StoredToken | null> {
    return (await this.state.storage.get<StoredToken>(`tok:${provider}`)) || null;
  }

  private async putToken(tok: StoredToken): Promise<void> {
    await this.state.storage.put(`tok:${tok.provider}`, tok);
  }

  private async refreshSingleFlight(provider: 'codex' | 'claude' | 'antigravity', force = false): Promise<StoredToken> {
    const existing = await this.getToken(provider);
    if (!existing) throw new Error(`No ${provider} OAuth credentials stored. Sign in or import auth JSON first.`);
    if (!force && existing.access_token && existing.expires_at > Date.now() + 120_000) return existing;
    if (!existing.refresh_token) throw new Error(`${provider} token expired and no refresh_token is stored.`);

    const running = this.inflight.get(provider);
    if (running) return running;

    const job = (async () => {
      try {
        if (provider === 'codex') {
          const authBase = (this.env.CODEX_AUTH_BASE || DEFAULT_CODEX_AUTH_BASE).replace(/\/$/, '');
          const clientId = this.env.CODEX_CLIENT_ID || DEFAULT_CODEX_CLIENT_ID;
          const r = await fetch(`${authBase}/oauth/token`, {
            method: 'POST',
            headers: { 'content-type': 'application/json', 'user-agent': 'codex-cli/1.0' },
            body: JSON.stringify({
              grant_type: 'refresh_token',
              client_id: clientId,
              refresh_token: existing.refresh_token,
            }),
          });
          if (!r.ok) {
            const txt = await r.text();
            throw new Error(`Codex OAuth refresh HTTP ${r.status}: ${txt.slice(0, 240)}`);
          }
          const j: any = await r.json();
          const updated: StoredToken = {
            ...existing,
            access_token: String(j.access_token || existing.access_token),
            refresh_token: String(j.refresh_token || existing.refresh_token),
            id_token: j.id_token ? String(j.id_token) : existing.id_token,
            expires_at: j.expires_in ? Date.now() + Number(j.expires_in) * 1000 : extractJwtExpMs(String(j.access_token || '')),
            updated_at: Date.now(),
          };
          await this.putToken(updated);
          return updated;
        }
        if (provider === 'claude') {
          const r = await fetch(this.env.CLAUDE_TOKEN_URL || DEFAULT_CLAUDE_TOKEN_URL, {
            method: 'POST',
            headers: { 'content-type': 'application/json', 'user-agent': 'claude-code/1.0' },
            body: JSON.stringify({ grant_type: 'refresh_token', refresh_token: existing.refresh_token }),
          });
          if (!r.ok) {
            const txt = await r.text();
            throw new Error(`Claude OAuth refresh HTTP ${r.status} (note: Anthropic WAF often blocks datacenter egress): ${txt.slice(0, 240)}`);
          }
          const j: any = await r.json();
          const updated: StoredToken = {
            ...existing,
            access_token: String(j.access_token || existing.access_token),
            refresh_token: String(j.refresh_token || existing.refresh_token),
            expires_at: j.expires_in ? Date.now() + Number(j.expires_in) * 1000 : Date.now() + 50 * 60_000,
            updated_at: Date.now(),
          };
          await this.putToken(updated);
          return updated;
        }
        throw new Error('Antigravity OAuth refresh must be synced from local `agy` login.');
      } finally {
        this.inflight.delete(provider);
      }
    })();

    this.inflight.set(provider, job);
    return job;
  }

  async fetch(req: Request): Promise<Response> {
    const url = new URL(req.url);
    const p = url.pathname;
    try {
      if (p === '/status') {
        const out: Record<string, unknown> = {};
        for (const k of ['codex', 'claude', 'antigravity'] as const) {
          const t = await this.getToken(k);
          out[k] = t ? { configured: true, expires_at: t.expires_at, has_refresh: !!t.refresh_token, account_id: t.account_id || null, updated_at: t.updated_at } : { configured: false };
        }
        return jsonRes({ ok: true, providers: out });
      }
      if (p === '/pkce/put' && req.method === 'POST') {
        const b: any = await req.json();
        await this.state.storage.put(`pkce:${b.state}`, { verifier: b.verifier, redirect_uri: b.redirect_uri, at: Date.now() });
        return jsonRes({ ok: true });
      }
      if (p === '/pkce/take' && req.method === 'POST') {
        const b: any = await req.json();
        const key = `pkce:${b.state}`;
        const rec = await this.state.storage.get(key);
        if (rec) await this.state.storage.delete(key);
        return jsonRes({ ok: !!rec, pkce: rec || null });
      }
      if (p === '/import' && req.method === 'POST') {
        const b: any = await req.json();
        const prov = b.provider as 'codex' | 'claude' | 'antigravity';
        const tok = parseImportedAuth(prov, b.payload || b);
        await this.putToken(tok);
        return jsonRes({ ok: true, provider: prov, expires_at: tok.expires_at, has_refresh: !!tok.refresh_token });
      }
      if (p === '/token' && req.method === 'POST') {
        const b: any = await req.json();
        const tok = await this.refreshSingleFlight(b.provider, !!b.force);
        return jsonRes({ ok: true, token: tok });
      }
      return jsonRes({ error: 'Not found' }, 404);
    } catch (e: any) {
      return jsonRes({ ok: false, error: String(e?.message || e) }, 400);
    }
  }
}

export async function handleWorkerRequest(req: Request, env: Env): Promise<Response> {
  const url = new URL(req.url);
  const p = url.pathname;
  if (p === '/health') return jsonRes({ ok: true, service: 'hive-oauth-proxy', free_tier: true });

  const stub = env.TOKEN_VAULT.get(env.TOKEN_VAULT.idFromName('owner-default'));

  // Public OAuth callback (state-validated against PKCE store)
  if (p === '/auth/codex/callback' && req.method === 'GET') {
    const code = url.searchParams.get('code') || '';
    const state = url.searchParams.get('state') || '';
    if (!code || !state) return jsonRes({ error: 'Missing code or state' }, 400);
    const pkceRes: any = await (await stub.fetch('https://vault/pkce/take', { method: 'POST', body: JSON.stringify({ state }) })).json();
    if (!pkceRes.ok || !pkceRes.pkce) return jsonRes({ error: 'Invalid or expired OAuth state' }, 400);
    const authBase = (env.CODEX_AUTH_BASE || DEFAULT_CODEX_AUTH_BASE).replace(/\/$/, '');
    const clientId = env.CODEX_CLIENT_ID || DEFAULT_CODEX_CLIENT_ID;
    const tr = await fetch(`${authBase}/oauth/token`, {
      method: 'POST',
      headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body: new URLSearchParams({
        grant_type: 'authorization_code',
        client_id: clientId,
        code,
        code_verifier: pkceRes.pkce.verifier,
        redirect_uri: pkceRes.pkce.redirect_uri,
      }),
    });
    if (!tr.ok) return jsonRes({ error: `Token exchange HTTP ${tr.status}`, body: (await tr.text()).slice(0, 300) }, 502);
    const payload = await tr.json();
    await stub.fetch('https://vault/import', { method: 'POST', body: JSON.stringify({ provider: 'codex', payload }) });
    return new Response('<!doctype html><body style="background:#14110f;color:#f6f1e6;font:15px system-ui;padding:32px"><h2>Codex OAuth Connected</h2><p>You can close this tab and return to Hive.</p></body>', { headers: { 'content-type': 'text/html; charset=utf-8' } });
  }

  const denied = checkAuth(req, env);
  if (denied) return denied;

  if (p === '/auth/status' && req.method === 'GET') {
    return stub.fetch('https://vault/status');
  }

  if (p === '/auth/codex/start' && req.method === 'GET') {
    const { verifier, challenge, state } = await createPkcePair();
    const redirectUri = url.searchParams.get('redirect_uri') || `${url.origin}/auth/codex/callback`;
    await stub.fetch('https://vault/pkce/put', { method: 'POST', body: JSON.stringify({ state, verifier, redirect_uri: redirectUri }) });
    const authorize_url = buildCodexAuthorizeUrl({
      clientId: env.CODEX_CLIENT_ID,
      authBase: env.CODEX_AUTH_BASE,
      redirectUri,
      challenge,
      state,
    });
    return jsonRes({ ok: true, authorize_url, state, redirect_uri: redirectUri });
  }

  const importMatch = p.match(/^\/auth\/(codex|claude|antigravity)\/import$/);
  if (importMatch && req.method === 'POST') {
    const payload = await req.json();
    return stub.fetch('https://vault/import', { method: 'POST', body: JSON.stringify({ provider: importMatch[1], payload }) });
  }

  const refreshMatch = p.match(/^\/auth\/(codex|claude|antigravity)\/refresh$/);
  if (refreshMatch && req.method === 'POST') {
    const r = await stub.fetch('https://vault/token', { method: 'POST', body: JSON.stringify({ provider: refreshMatch[1], force: true }) });
    const j: any = await r.json();
    if (!j.ok) return jsonRes(j, 400);
    return jsonRes({ ok: true, provider: refreshMatch[1], expires_at: j.token.expires_at });
  }

  // Pocket-style Codex subscription Responses API forwarder (SSE streaming + auto refresh on 401)
  if (p === '/v1/codex/responses' && req.method === 'POST') {
    const rawBody = await req.text();
    const callUpstream = async (force: boolean) => {
      const tr: any = await (await stub.fetch('https://vault/token', { method: 'POST', body: JSON.stringify({ provider: 'codex', force }) })).json();
      if (!tr.ok) return { err: jsonRes({ error: tr.error || 'Token unavailable' }, 401) };
      const tok: StoredToken = tr.token;
      const headers: Record<string, string> = {
        'authorization': `Bearer ${tok.access_token}`,
        'content-type': 'application/json',
        'accept': req.headers.get('accept') || 'text/event-stream',
        'originator': 'codex_cli_rs',
      };
      if (tok.account_id) headers['chatgpt-account-id'] = tok.account_id;
      const base = (env.CODEX_API_BASE || DEFAULT_CODEX_API_BASE).replace(/\/$/, '');
      const res = await fetch(`${base}/responses`, { method: 'POST', headers, body: rawBody });
      return { res };
    };
    let attempt = await callUpstream(false);
    if (attempt.err) return attempt.err;
    if (attempt.res!.status === 401) attempt = await callUpstream(true);
    if (attempt.err) return attempt.err;
    return new Response(attempt.res!.body, {
      status: attempt.res!.status,
      headers: {
        'content-type': attempt.res!.headers.get('content-type') || 'text/event-stream',
        'cache-control': 'no-store',
      },
    });
  }

  // Claude Code OAuth forwarder (surfaces explicit WAF diagnostic on 403)
  if (p === '/v1/claude/messages' && req.method === 'POST') {
    const rawBody = await req.text();
    const tr: any = await (await stub.fetch('https://vault/token', { method: 'POST', body: JSON.stringify({ provider: 'claude', force: false }) })).json();
    if (!tr.ok) return jsonRes({ error: tr.error }, 401);
    const base = (env.CLAUDE_API_BASE || DEFAULT_CLAUDE_API_BASE).replace(/\/$/, '');
    const res = await fetch(`${base}/messages`, {
      method: 'POST',
      headers: {
        'authorization': `Bearer ${tr.token.access_token}`,
        'anthropic-version': '2023-06-01',
        'anthropic-beta': 'oauth-2025-04-20',
        'content-type': 'application/json',
      },
      body: rawBody,
    });
    if (res.status === 403) {
      return jsonRes({ error: 'Anthropic rejected datacenter OAuth egress (HTTP 403). Run local `claude` CLI on Mac/VM for Claude turns.', status: 403 }, 502);
    }
    return new Response(res.body, { status: res.status, headers: { 'content-type': res.headers.get('content-type') || 'application/json' } });
  }

  return jsonRes({ error: 'Not found' }, 404);
}

export default { fetch: handleWorkerRequest };
