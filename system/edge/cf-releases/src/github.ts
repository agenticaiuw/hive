/**
 * Auth helpers, changed-file classification, and GitHub webhook / commit status utilities.
 */

import type { Platform, ReleasesEnv, RunMode } from './types.ts';

export function jsonRes(data: unknown, status = 200, extra?: Record<string, string>): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: {
      'content-type': 'application/json; charset=utf-8',
      'cache-control': 'no-store',
      ...extra,
    },
  });
}

export function constantTimeEqual(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}

export function isBuilderAuthorized(req: Request, env: ReleasesEnv): boolean {
  const expected = String(env.BUILDER_TOKEN || '').trim();
  if (!expected) return false;
  const auth = req.headers.get('authorization') || '';
  const bearer = auth.toLowerCase().startsWith('bearer ') ? auth.slice(7).trim() : '';
  const hdr = (req.headers.get('x-hive-builder-token') || '').trim();
  const tok = bearer || hdr;
  return Boolean(tok) && constantTimeEqual(tok, expected);
}

export function classifyChangedFiles(
  files: string[],
  event: string,
  ref: string,
  isFork: boolean
): Array<{ platform: Platform; runMode: RunMode }> {
  const isMainPush = event === 'push' && ref === 'refs/heads/main';
  const isTagPush = event === 'push' && ref.startsWith('refs/tags/v');
  const isManual = event === 'manual';
  const hasList = files.length > 0;

  const touchesLinux =
    isManual ||
    isTagPush ||
    !hasList ||
    files.some((f) =>
      /^(Cargo\.(toml|lock)|cloud\/|product-design\/|automation\/phone\/(Cargo\.toml|lib\.rs|provision\.rs|ios\/Cargo\.toml|ios\/launcher\.rs)|automation\/browser\/|scripts\/verify-ci|cloud\/cf-releases\/)/.test(f)
    );

  const touchesMac =
    isManual ||
    isTagPush ||
    !hasList ||
    files.some(
      (f) =>
        !/^automation\/desktop\/windows\//.test(f) &&
        /^(Cargo\.(toml|lock)|cloud\/|product-design\/|automation\/desktop\/|automation\/phone\/|automation\/browser\/|scripts\/verify-ci)/.test(f)
    );

  const touchesRelease =
    isManual ||
    isTagPush ||
    !hasList ||
    files.some(
      (f) =>
        !/(\.(test)\.(cjs|mjs|js|sh)$|^product-design\/verify\/|(^|\/)SPECS\.md$)/.test(f) &&
        /^(Cargo\.(toml|lock)|cloud\/|automation\/desktop\/|automation\/phone\/(Cargo\.toml|lib\.rs)|automation\/browser\/|product-design\/)/.test(f)
    );

  const touchesPhone =
    isManual ||
    !hasList ||
    files.some((f) =>
      /^(automation\/browser\/([^/]+\.(js|html|png)|manifest\.json)|cloud\/p2p\.rs|automation\/phone\/ios\/.+|automation\/phone\/provision\.rs|product-design\/web\/chat\.js|product-design\/icon\.png)$/.test(f)
    );

  const out: Array<{ platform: Platform; runMode: RunMode }> = [];
  if (touchesLinux) {
    const mode: RunMode = !isFork && (isMainPush || isTagPush || isManual) && touchesRelease ? 'release' : 'check';
    out.push({ platform: 'linux', runMode: mode });
  }
  if (touchesMac) {
    let mode: RunMode = 'check';
    if (!isFork && (isMainPush || isTagPush || isManual)) {
      if (touchesRelease) mode = 'release';
      else if (touchesPhone) mode = 'phone';
    }
    out.push({ platform: 'mac', runMode: mode });
  }
  return out;
}

export async function postGitHubCommitStatus(
  env: ReleasesEnv,
  sha: string,
  state: 'pending' | 'success' | 'failure' | 'error',
  platform: Platform,
  description: string,
  targetUrl?: string
): Promise<{ ok: boolean; status?: number; error?: string }> {
  const token = String(env.GITHUB_TOKEN || '').trim();
  const repo = String(env.GITHUB_REPO || 'agenticaiuw/hive').trim();
  if (!token || !repo || !/^[0-9a-f]{7,40}$/i.test(sha)) {
    return { ok: false, error: 'github status reporting skipped (missing token/repo/sha)' };
  }
  let fullSha = sha;
  if (fullSha.length < 40) {
    try {
      const cRes = await fetch(`https://api.github.com/repos/${repo}/commits/${fullSha}`, {
        headers: {
          authorization: `Bearer ${token}`,
          accept: 'application/vnd.github+json',
          'user-agent': 'hive-releases-worker',
        },
      });
      if (cRes.ok) {
        const cJson = (await cRes.json()) as { sha?: string };
        if (cJson.sha && /^[0-9a-f]{40}$/i.test(cJson.sha)) fullSha = cJson.sha;
      }
    } catch {
      // fall through with original sha
    }
  }
  const cleanDesc = description.replace(/\s+/g, ' ').trim().slice(0, 138) || `Hive CI (${platform})`;
  const payload: Record<string, string> = {
    state,
    context: `hive-ci/${platform}`,
    description: cleanDesc,
  };
  if (targetUrl) payload.target_url = targetUrl;
  try {
    const res = await fetch(`https://api.github.com/repos/${repo}/statuses/${fullSha}`, {
      method: 'POST',
      headers: {
        authorization: `Bearer ${token}`,
        accept: 'application/vnd.github+json',
        'content-type': 'application/json',
        'user-agent': 'hive-releases-worker',
      },
      body: JSON.stringify(payload),
    });
    if (!res.ok) {
      return { ok: false, status: res.status, error: (await res.text()).slice(0, 240) };
    }
    return { ok: true, status: res.status };
  } catch (err) {
    return { ok: false, error: String(err) };
  }
}

export async function verifyGitHubSignature(
  secret: string,
  signatureHeader: string | null,
  rawBody: Uint8Array
): Promise<boolean> {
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

export function collectPushChangedFiles(payload: Record<string, unknown>): string[] {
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

export async function fetchPrChangedFiles(env: ReleasesEnv, repo: string, prNumber: number): Promise<string[]> {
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
