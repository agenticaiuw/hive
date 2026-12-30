/**
 * CiCoordinatorDO: SQLite-backed CI job queue, warm builder registry, and GitHub commit status reporter.
 */

import {
  handleBuilderClaim,
  handleBuilderComplete,
  handleBuilderHeartbeat,
  handleEnqueue,
  handleInternalStatus,
} from './coordinator_ops.ts';
import type { CoordinatorCtx } from './coordinator_ops.ts';
import {
  classifyChangedFiles,
  constantTimeEqual,
  isBuilderAuthorized,
  jsonRes,
  postGitHubCommitStatus,
} from './github.ts';
import type {
  CiJobRow,
  CiNamespaceLike,
  DurableObjectStateLike,
  DurableObjectStorageLike,
  Platform,
  R2ListResultLike,
  R2MultipartUploadLike,
  R2ObjectBodyLike,
  R2ReleasesBucketLike,
  ReleasesEnv,
  RunMode,
  SqlCursor,
  SqlStorage,
} from './types.ts';

export { classifyChangedFiles, constantTimeEqual, isBuilderAuthorized, jsonRes, postGitHubCommitStatus };
export type {
  CiJobRow,
  CiNamespaceLike,
  DurableObjectStateLike,
  DurableObjectStorageLike,
  Platform,
  R2ListResultLike,
  R2MultipartUploadLike,
  R2ObjectBodyLike,
  R2ReleasesBucketLike,
  ReleasesEnv,
  RunMode,
  SqlCursor,
  SqlStorage,
};

const DEFAULT_LEASE_MS = 30 * 60 * 1000;

export class CiCoordinatorDO {
  private readonly sql: SqlStorage;
  private readonly env: ReleasesEnv;
  private initialized = false;

  constructor(state: DurableObjectStateLike, env: ReleasesEnv) {
    if (!state.storage.sql) throw new Error('SQLite Durable Object storage required');
    this.sql = state.storage.sql;
    this.env = env;
  }

  private ensureSchema(): void {
    if (this.initialized) return;
    this.sql.exec(`CREATE TABLE IF NOT EXISTS ci_jobs (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      sha TEXT NOT NULL,
      ref TEXT NOT NULL DEFAULT '',
      event TEXT NOT NULL DEFAULT 'push',
      pr_number INTEGER NOT NULL DEFAULT 0,
      platform TEXT NOT NULL,
      run_mode TEXT NOT NULL DEFAULT 'check',
      is_fork INTEGER NOT NULL DEFAULT 0,
      changed_files_json TEXT NOT NULL DEFAULT '[]',
      extra_json TEXT NOT NULL DEFAULT '{}',
      status TEXT NOT NULL DEFAULT 'queued',
      conclusion TEXT NOT NULL DEFAULT '',
      builder_id TEXT NOT NULL DEFAULT '',
      phase TEXT NOT NULL DEFAULT '',
      summary TEXT NOT NULL DEFAULT '',
      log_tail TEXT NOT NULL DEFAULT '',
      artifacts_json TEXT NOT NULL DEFAULT '[]',
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL,
      finished_at INTEGER NOT NULL DEFAULT 0
    )`);
    this.sql.exec(`CREATE INDEX IF NOT EXISTS idx_ci_jobs_status_platform ON ci_jobs(status, platform, id)`);
    this.sql.exec(`CREATE INDEX IF NOT EXISTS idx_ci_jobs_sha ON ci_jobs(sha, id)`);
    this.sql.exec(`CREATE TABLE IF NOT EXISTS builders (
      builder_id TEXT PRIMARY KEY,
      platform TEXT NOT NULL,
      arch TEXT NOT NULL DEFAULT '',
      capabilities_json TEXT NOT NULL DEFAULT '[]',
      last_seen INTEGER NOT NULL
    )`);
    this.initialized = true;
  }

  private expireStaleRunningJobs(nowMs: number): void {
    const leaseMs = Number(this.env.JOB_LEASE_MS || DEFAULT_LEASE_MS) || DEFAULT_LEASE_MS;
    const cutoff = nowMs - leaseMs;
    this.sql.exec(
      `UPDATE ci_jobs SET status = 'queued', builder_id = '', phase = 'requeued after stale lease', updated_at = ? WHERE status = 'running' AND updated_at < ?`,
      nowMs,
      cutoff
    );
  }

  private jobToJson(row: Record<string, unknown>): Record<string, unknown> {
    const parse = (raw: unknown, fallback: unknown) => {
      try {
        return JSON.parse(String(raw || ''));
      } catch {
        return fallback;
      }
    };
    return {
      id: Number(row.id),
      sha: String(row.sha || ''),
      ref: String(row.ref || ''),
      event: String(row.event || ''),
      pr_number: Number(row.pr_number || 0),
      platform: String(row.platform || ''),
      run_mode: String(row.run_mode || 'check'),
      is_fork: Boolean(row.is_fork),
      changed_files: parse(row.changed_files_json, []),
      extra: parse(row.extra_json, {}),
      status: String(row.status || 'queued'),
      conclusion: String(row.conclusion || ''),
      builder_id: String(row.builder_id || ''),
      phase: String(row.phase || ''),
      summary: String(row.summary || ''),
      log_tail: String(row.log_tail || ''),
      artifacts: parse(row.artifacts_json, []),
      created_at: Number(row.created_at || 0),
      updated_at: Number(row.updated_at || 0),
      finished_at: Number(row.finished_at || 0),
    };
  }

  private ctx(): CoordinatorCtx {
    return {
      sql: this.sql,
      env: this.env,
      expireStaleRunningJobs: (nowMs) => this.expireStaleRunningJobs(nowMs),
      jobToJson: (row) => this.jobToJson(row),
    };
  }

  async fetch(req: Request): Promise<Response> {
    this.ensureSchema();
    const url = new URL(req.url);
    const p = url.pathname;
    const method = req.method.toUpperCase();
    const nowMs = Date.now();
    const ctx = this.ctx();

    if (method === 'POST' && p === '/internal/enqueue') return handleEnqueue(ctx, req, url, nowMs);
    if (method === 'POST' && p === '/api/builders/claim') return handleBuilderClaim(ctx, req, nowMs);
    if (method === 'POST' && p === '/api/builders/heartbeat') return handleBuilderHeartbeat(ctx, req, nowMs);
    if (method === 'POST' && p === '/api/builders/complete') return handleBuilderComplete(ctx, req, url, nowMs);
    if (method === 'GET' && p === '/internal/status') return handleInternalStatus(ctx, nowMs);

    const runMatch = /^\/internal\/runs\/(\d+)$/.exec(p);
    if (method === 'GET' && runMatch) {
      const row = this.sql.exec(`SELECT * FROM ci_jobs WHERE id = ?`, Number(runMatch[1])).toArray()[0];
      if (!row) return jsonRes({ error: 'Run not found' }, 404);
      return jsonRes({ ok: true, job: this.jobToJson(row) });
    }

    return jsonRes({ error: 'Not found' }, 404);
  }
}
