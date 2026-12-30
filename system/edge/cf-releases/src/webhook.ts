/**
 * GitHub webhook intake and manual CI job dispatch handlers.
 */

import {
  classifyChangedFiles,
  collectPushChangedFiles,
  fetchPrChangedFiles,
  jsonRes,
  verifyGitHubSignature,
} from './github.ts';
import type { Platform, ReleasesEnv, RunMode } from './types.ts';

type CoordinatorFetcher = (env: ReleasesEnv) => { fetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> };

export async function handleGitHubWebhook(
  req: Request,
  url: URL,
  env: ReleasesEnv,
  getCoordinator: CoordinatorFetcher
): Promise<Response> {
  const secret = String(env.GITHUB_WEBHOOK_SECRET || '').trim();
  const raw = new Uint8Array(await req.arrayBuffer());
  if (!(await verifyGitHubSignature(secret, req.headers.get('x-hub-signature-256'), raw))) {
    return jsonRes({ error: 'Invalid GitHub webhook signature' }, 401);
  }
  const ghEvent = (req.headers.get('x-github-event') || '').trim();
  if (ghEvent === 'ping') return jsonRes({ ok: true, pong: true });
  let payload: Record<string, unknown>;
  try {
    payload = JSON.parse(new TextDecoder().decode(raw)) as Record<string, unknown>;
  } catch {
    return jsonRes({ error: 'Invalid JSON payload' }, 400);
  }

  const repoFull = String(
    (payload.repository as Record<string, unknown> | undefined)?.full_name || env.GITHUB_REPO || 'agenticaiuw/hive'
  );
  let sha = '';
  let ref = '';
  let prNumber = 0;
  let isFork = false;
  let changedFiles: string[] = [];

  if (ghEvent === 'push') {
    if (payload.deleted) return jsonRes({ ok: true, skipped: 'branch deleted' });
    ref = String(payload.ref || '');
    sha = String(payload.after || '');
    if (ref !== 'refs/heads/main' && !ref.startsWith('refs/tags/v')) {
      return jsonRes({ ok: true, skipped: `ignored ref ${ref}` });
    }
    changedFiles = collectPushChangedFiles(payload);
  } else if (ghEvent === 'pull_request') {
    const action = String(payload.action || '');
    if (!['opened', 'synchronize', 'reopened'].includes(action)) {
      return jsonRes({ ok: true, skipped: `ignored PR action ${action}` });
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
    return jsonRes({ ok: true, skipped: `ignored event ${ghEvent}` });
  }

  if (!/^[0-9a-f]{7,40}$/i.test(sha)) {
    return jsonRes({ error: 'Missing commit SHA in webhook payload' }, 400);
  }
  const targets = classifyChangedFiles(changedFiles, ghEvent, ref, isFork);
  if (!targets.length) {
    return jsonRes({ ok: true, skipped: 'no CI targets affected', sha });
  }
  return getCoordinator(env).fetch(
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
}

export async function handleManualDispatch(
  req: Request,
  url: URL,
  env: ReleasesEnv,
  getCoordinator: CoordinatorFetcher
): Promise<Response> {
  const body = (await req.json().catch(() => ({}))) as {
    sha?: string;
    ref?: string;
    platforms?: Platform[];
    mode?: RunMode;
    extra?: Record<string, unknown>;
  };
  const sha = String(body.sha || '').trim();
  if (!/^[0-9a-f]{7,40}$/i.test(sha)) {
    return jsonRes({ error: 'Valid git commit SHA required.' }, 400);
  }
  const platforms =
    Array.isArray(body.platforms) && body.platforms.length ? body.platforms : (['linux', 'mac'] as Platform[]);
  const runMode: RunMode = body.mode === 'check' || body.mode === 'phone' ? body.mode : 'release';
  const targets = platforms
    .filter((x): x is Platform => x === 'linux' || x === 'mac')
    .map((platform) => ({ platform, runMode }));
  return getCoordinator(env).fetch(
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
}
