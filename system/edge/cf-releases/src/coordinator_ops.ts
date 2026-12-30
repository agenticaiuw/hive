/**
 * SQLite job queue & builder lifecycle handlers for CiCoordinatorDO.
 */

import { jsonRes, postGitHubCommitStatus } from './github.ts';
import type { Platform, ReleasesEnv, RunMode, SqlStorage } from './types.ts';

export interface CoordinatorCtx {
  sql: SqlStorage;
  env: ReleasesEnv;
  expireStaleRunningJobs: (nowMs: number) => void;
  jobToJson: (row: Record<string, unknown>) => Record<string, unknown>;
}

export async function handleEnqueue(ctx: CoordinatorCtx, req: Request, url: URL, nowMs: number): Promise<Response> {
  const body = (await req.json()) as {
    sha: string;
    ref: string;
    event: string;
    pr_number?: number;
    is_fork?: boolean;
    changed_files?: string[];
    targets: Array<{ platform: Platform; runMode: RunMode }>;
    extra?: Record<string, unknown>;
    origin?: string;
  };
  const sha = String(body.sha || '').trim();
  const ref = String(body.ref || '').trim();
  const prNum = Number(body.pr_number || 0);
  const isFork = body.is_fork ? 1 : 0;
  const filesJson = JSON.stringify(Array.isArray(body.changed_files) ? body.changed_files : []);
  const extraJson = JSON.stringify(body.extra && typeof body.extra === 'object' ? body.extra : {});
  const origin = String(body.origin || url.origin);

  // Cancel superseded queued jobs for the same PR or branch ref (only queued, never running).
  if (prNum > 0) {
    ctx.sql.exec(
      `UPDATE ci_jobs SET status = 'completed', conclusion = 'cancelled', summary = 'Superseded by newer PR push', finished_at = ?, updated_at = ? WHERE pr_number = ? AND status = 'queued' AND sha != ?`,
      nowMs,
      nowMs,
      prNum,
      sha
    );
  } else if (ref) {
    ctx.sql.exec(
      `UPDATE ci_jobs SET status = 'completed', conclusion = 'cancelled', summary = 'Superseded by newer push', finished_at = ?, updated_at = ? WHERE ref = ? AND pr_number = 0 AND status = 'queued' AND sha != ?`,
      nowMs,
      nowMs,
      ref,
      sha
    );
  }

  const createdJobs: Array<Record<string, unknown>> = [];
  for (const t of body.targets || []) {
    ctx.sql.exec(
      `INSERT INTO ci_jobs(sha, ref, event, pr_number, platform, run_mode, is_fork, changed_files_json, extra_json, status, phase, created_at, updated_at) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, 'queued', 'queued', ?, ?)`,
      sha,
      ref,
      body.event || 'push',
      prNum,
      t.platform,
      t.runMode,
      isFork,
      filesJson,
      extraJson,
      nowMs,
      nowMs
    );
    const row = ctx.sql.exec(`SELECT * FROM ci_jobs WHERE id = last_insert_rowid()`).toArray()[0];
    if (row) {
      const job = ctx.jobToJson(row);
      createdJobs.push(job);
      await postGitHubCommitStatus(
        ctx.env,
        sha,
        'pending',
        t.platform,
        `Queued ${t.runMode} on warm ${t.platform} builder`,
        `${origin}/ci/runs/${job.id}`
      );
    }
  }
  return jsonRes({ ok: true, jobs: createdJobs });
}

export async function handleBuilderClaim(ctx: CoordinatorCtx, req: Request, nowMs: number): Promise<Response> {
  const body = (await req.json().catch(() => ({}))) as {
    builder_id?: string;
    platform?: string;
    arch?: string;
    capabilities?: string[];
  };
  const builderId = String(body.builder_id || '').trim();
  const platform = body.platform === 'linux' || body.platform === 'mac' ? body.platform : '';
  if (!builderId || !platform) return jsonRes({ error: 'builder_id and platform (linux|mac) required' }, 400);

  ctx.expireStaleRunningJobs(nowMs);
  ctx.sql.exec(
    `INSERT INTO builders(builder_id, platform, arch, capabilities_json, last_seen) VALUES(?, ?, ?, ?, ?)
     ON CONFLICT(builder_id) DO UPDATE SET platform = excluded.platform, arch = excluded.arch, capabilities_json = excluded.capabilities_json, last_seen = excluded.last_seen`,
    builderId,
    platform,
    String(body.arch || ''),
    JSON.stringify(Array.isArray(body.capabilities) ? body.capabilities : []),
    nowMs
  );

  const next = ctx.sql
    .exec(`SELECT * FROM ci_jobs WHERE status = 'queued' AND platform = ? ORDER BY id ASC LIMIT 1`, platform)
    .toArray()[0];
  if (!next) return jsonRes({ ok: true, job: null });

  ctx.sql.exec(
    `UPDATE ci_jobs SET status = 'running', builder_id = ?, phase = 'claimed', updated_at = ? WHERE id = ? AND status = 'queued'`,
    builderId,
    nowMs,
    next.id
  );
  const updated = ctx.sql.exec(`SELECT * FROM ci_jobs WHERE id = ?`, next.id).toArray()[0];
  return jsonRes({ ok: true, job: updated ? ctx.jobToJson(updated) : null });
}

export async function handleBuilderHeartbeat(ctx: CoordinatorCtx, req: Request, nowMs: number): Promise<Response> {
  const body = (await req.json().catch(() => ({}))) as {
    builder_id?: string;
    job_id?: number;
    phase?: string;
    log_tail?: string;
  };
  const builderId = String(body.builder_id || '').trim();
  const jobId = Number(body.job_id || 0);
  if (builderId) {
    ctx.sql.exec(`UPDATE builders SET last_seen = ? WHERE builder_id = ?`, nowMs, builderId);
  }
  if (jobId > 0) {
    ctx.sql.exec(
      `UPDATE ci_jobs SET phase = COALESCE(NULLIF(?, ''), phase), log_tail = COALESCE(NULLIF(?, ''), log_tail), updated_at = ? WHERE id = ? AND status = 'running'`,
      String(body.phase || '').slice(0, 160),
      String(body.log_tail || '').slice(-12000),
      nowMs,
      jobId
    );
  }
  return jsonRes({ ok: true });
}

export async function handleBuilderComplete(
  ctx: CoordinatorCtx,
  req: Request,
  url: URL,
  nowMs: number
): Promise<Response> {
  const body = (await req.json().catch(() => ({}))) as {
    builder_id?: string;
    job_id?: number;
    conclusion?: string;
    summary?: string;
    log_tail?: string;
    artifacts?: unknown[];
    origin?: string;
  };
  const jobId = Number(body.job_id || 0);
  if (jobId <= 0) return jsonRes({ error: 'job_id required' }, 400);
  const row = ctx.sql.exec(`SELECT * FROM ci_jobs WHERE id = ?`, jobId).toArray()[0];
  if (!row) return jsonRes({ error: 'Job not found' }, 404);

  const conclusion = body.conclusion === 'success' || body.conclusion === 'cancelled' ? body.conclusion : 'failure';
  const summary = String(body.summary || (conclusion === 'success' ? 'Passed' : 'Failed')).slice(0, 500);
  const logTail = String(body.log_tail || '').slice(-16000);
  const artifactsJson = JSON.stringify(Array.isArray(body.artifacts) ? body.artifacts : []);
  ctx.sql.exec(
    `UPDATE ci_jobs SET status = 'completed', conclusion = ?, phase = ?, summary = ?, log_tail = ?, artifacts_json = ?, updated_at = ?, finished_at = ? WHERE id = ?`,
    conclusion,
    conclusion,
    summary,
    logTail,
    artifactsJson,
    nowMs,
    nowMs,
    jobId
  );
  if (body.builder_id) {
    ctx.sql.exec(`UPDATE builders SET last_seen = ? WHERE builder_id = ?`, nowMs, String(body.builder_id));
  }

  const platform = (row.platform === 'mac' ? 'mac' : 'linux') as Platform;
  const ghState = conclusion === 'success' ? 'success' : 'failure';
  const origin = String(body.origin || url.origin);
  const ghRes = await postGitHubCommitStatus(
    ctx.env,
    String(row.sha || ''),
    ghState,
    platform,
    summary,
    `${origin}/ci/runs/${jobId}`
  );
  const updated = ctx.sql.exec(`SELECT * FROM ci_jobs WHERE id = ?`, jobId).toArray()[0];
  return jsonRes({ ok: true, job: updated ? ctx.jobToJson(updated) : null, github_status: ghRes });
}

export function handleInternalStatus(ctx: CoordinatorCtx, nowMs: number): Response {
  ctx.expireStaleRunningJobs(nowMs);
  const jobs = ctx.sql.exec(`SELECT * FROM ci_jobs ORDER BY id DESC LIMIT 30`).toArray().map((r) => ctx.jobToJson(r));
  const builders = ctx.sql
    .exec(`SELECT builder_id, platform, arch, capabilities_json, last_seen FROM builders ORDER BY last_seen DESC LIMIT 20`)
    .toArray()
    .map((b) => ({
      builder_id: String(b.builder_id),
      platform: String(b.platform),
      arch: String(b.arch),
      online: nowMs - Number(b.last_seen || 0) < 90_000,
      last_seen: Number(b.last_seen || 0),
    }));
  return jsonRes({ ok: true, jobs, builders });
}
