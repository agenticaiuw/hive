/**
 * CiCoordinatorDO: SQLite-backed CI job queue, warm builder registry, and GitHub commit status reporter.
 */

export interface SqlCursor {
  toArray(): Array<Record<string, unknown>>;
}
export interface SqlStorage {
  exec(query: string, ...bindings: unknown[]): SqlCursor;
}
export interface DurableObjectStorageLike {
  sql?: SqlStorage;
}
export interface DurableObjectStateLike {
  storage: DurableObjectStorageLike;
}

export interface R2MultipartUploadLike {
  uploadPart(partNumber: number, value: ReadableStream | ArrayBuffer | Uint8Array | string): Promise<{ partNumber: number; etag: string }>;
  complete(uploadedParts: Array<{ partNumber: number; etag: string }>): Promise<{ key: string; size?: number; etag?: string }>;
  abort(): Promise<void>;
}

export interface R2ObjectBodyLike {
  key?: string;
  size: number;
  etag?: string;
  httpEtag?: string;
  uploaded?: Date;
  httpMetadata?: { contentType?: string; cacheControl?: string };
  body: ReadableStream | Uint8Array | string;
  text(): Promise<string>;
  arrayBuffer(): Promise<ArrayBuffer>;
}

export interface R2ListResultLike {
  objects: Array<{ key: string; size: number; etag?: string; httpEtag?: string; uploaded?: Date }>;
  truncated?: boolean;
  cursor?: string;
}

export interface R2ReleasesBucketLike {
  get(key: string, options?: { range?: { offset?: number; length?: number; suffix?: number } }): Promise<R2ObjectBodyLike | null>;
  head(key: string): Promise<Omit<R2ObjectBodyLike, 'body' | 'text' | 'arrayBuffer'> | null>;
  put(key: string, value: ReadableStream | ArrayBuffer | Uint8Array | string | null, options?: Record<string, unknown>): Promise<{ key: string; size?: number; etag?: string } | unknown>;
  delete(key: string | string[]): Promise<void>;
  list(options?: { prefix?: string; cursor?: string; limit?: number }): Promise<R2ListResultLike>;
  createMultipartUpload?(key: string, options?: Record<string, unknown>): Promise<R2MultipartUploadLike>;
  resumeMultipartUpload?(key: string, uploadId: string): R2MultipartUploadLike;
}

export interface CiNamespaceLike {
  idFromName(name: string): unknown;
  get(id: unknown): { fetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> };
}

export interface ReleasesEnv {
  RELEASES?: R2ReleasesBucketLike;
  CI_HUB?: CiNamespaceLike;
  BUILDER_TOKEN?: string;
  GITHUB_WEBHOOK_SECRET?: string;
  GITHUB_TOKEN?: string;
  GITHUB_REPO?: string;
  FOCUS_FORTRESS_WEBHOOK_URL?: string;
  FOCUS_FORTRESS_TOKEN?: string;
  JOB_LEASE_MS?: string | number;
}

export type Platform = 'linux' | 'mac';
export type RunMode = 'check' | 'release' | 'phone';

export interface CiJobRow {
  id: number;
  sha: string;
  ref: string;
  event: string;
  pr_number: number;
  platform: Platform;
  run_mode: RunMode;
  is_fork: number;
  changed_files_json: string;
  extra_json: string;
  status: 'queued' | 'running' | 'completed';
  conclusion: string;
  builder_id: string;
  phase: string;
  summary: string;
  log_tail: string;
  artifacts_json: string;
  created_at: number;
  updated_at: number;
  finished_at: number;
}

const DEFAULT_LEASE_MS = 30 * 60 * 1000;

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

  async fetch(req: Request): Promise<Response> {
    this.ensureSchema();
    const url = new URL(req.url);
    const p = url.pathname;
    const method = req.method.toUpperCase();
    const nowMs = Date.now();

    if (method === 'POST' && p === '/internal/enqueue') {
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

      // Cancel superseded queued jobs for the same PR or branch ref (not different commits if running, only queued).
      if (prNum > 0) {
        this.sql.exec(
          `UPDATE ci_jobs SET status = 'completed', conclusion = 'cancelled', summary = 'Superseded by newer PR push', finished_at = ?, updated_at = ? WHERE pr_number = ? AND status = 'queued' AND sha != ?`,
          nowMs,
          nowMs,
          prNum,
          sha
        );
      } else if (ref) {
        this.sql.exec(
          `UPDATE ci_jobs SET status = 'completed', conclusion = 'cancelled', summary = 'Superseded by newer push', finished_at = ?, updated_at = ? WHERE ref = ? AND pr_number = 0 AND status = 'queued' AND sha != ?`,
          nowMs,
          nowMs,
          ref,
          sha
        );
      }

      const createdJobs: Array<Record<string, unknown>> = [];
      for (const t of body.targets || []) {
        this.sql.exec(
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
        const row = this.sql.exec(`SELECT * FROM ci_jobs WHERE id = last_insert_rowid()`).toArray()[0];
        if (row) {
          const job = this.jobToJson(row);
          createdJobs.push(job);
          await postGitHubCommitStatus(
            this.env,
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

    if (method === 'POST' && p === '/api/builders/claim') {
      const body = (await req.json().catch(() => ({}))) as {
        builder_id?: string;
        platform?: string;
        arch?: string;
        capabilities?: string[];
      };
      const builderId = String(body.builder_id || '').trim();
      const platform = body.platform === 'linux' || body.platform === 'mac' ? body.platform : '';
      if (!builderId || !platform) return jsonRes({ error: 'builder_id and platform (linux|mac) required' }, 400);

      this.expireStaleRunningJobs(nowMs);
      this.sql.exec(
        `INSERT INTO builders(builder_id, platform, arch, capabilities_json, last_seen) VALUES(?, ?, ?, ?, ?)
         ON CONFLICT(builder_id) DO UPDATE SET platform = excluded.platform, arch = excluded.arch, capabilities_json = excluded.capabilities_json, last_seen = excluded.last_seen`,
        builderId,
        platform,
        String(body.arch || ''),
        JSON.stringify(Array.isArray(body.capabilities) ? body.capabilities : []),
        nowMs
      );

      const next = this.sql
        .exec(`SELECT * FROM ci_jobs WHERE status = 'queued' AND platform = ? ORDER BY id ASC LIMIT 1`, platform)
        .toArray()[0];
      if (!next) return jsonRes({ ok: true, job: null });

      this.sql.exec(
        `UPDATE ci_jobs SET status = 'running', builder_id = ?, phase = 'claimed', updated_at = ? WHERE id = ? AND status = 'queued'`,
        builderId,
        nowMs,
        next.id
      );
      const updated = this.sql.exec(`SELECT * FROM ci_jobs WHERE id = ?`, next.id).toArray()[0];
      return jsonRes({ ok: true, job: updated ? this.jobToJson(updated) : null });
    }

    if (method === 'POST' && p === '/api/builders/heartbeat') {
      const body = (await req.json().catch(() => ({}))) as {
        builder_id?: string;
        job_id?: number;
        phase?: string;
        log_tail?: string;
      };
      const builderId = String(body.builder_id || '').trim();
      const jobId = Number(body.job_id || 0);
      if (builderId) {
        this.sql.exec(`UPDATE builders SET last_seen = ? WHERE builder_id = ?`, nowMs, builderId);
      }
      if (jobId > 0) {
        this.sql.exec(
          `UPDATE ci_jobs SET phase = COALESCE(NULLIF(?, ''), phase), log_tail = COALESCE(NULLIF(?, ''), log_tail), updated_at = ? WHERE id = ? AND status = 'running'`,
          String(body.phase || '').slice(0, 160),
          String(body.log_tail || '').slice(-12000),
          nowMs,
          jobId
        );
      }
      return jsonRes({ ok: true });
    }

    if (method === 'POST' && p === '/api/builders/complete') {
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
      const row = this.sql.exec(`SELECT * FROM ci_jobs WHERE id = ?`, jobId).toArray()[0];
      if (!row) return jsonRes({ error: 'Job not found' }, 404);

      const conclusion = body.conclusion === 'success' || body.conclusion === 'cancelled' ? body.conclusion : 'failure';
      const summary = String(body.summary || (conclusion === 'success' ? 'Passed' : 'Failed')).slice(0, 500);
      const logTail = String(body.log_tail || '').slice(-16000);
      const artifactsJson = JSON.stringify(Array.isArray(body.artifacts) ? body.artifacts : []);
      this.sql.exec(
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
        this.sql.exec(`UPDATE builders SET last_seen = ? WHERE builder_id = ?`, nowMs, String(body.builder_id));
      }

      const platform = (row.platform === 'mac' ? 'mac' : 'linux') as Platform;
      const ghState = conclusion === 'success' ? 'success' : 'failure';
      const origin = String(body.origin || url.origin);
      const ghRes = await postGitHubCommitStatus(
        this.env,
        String(row.sha || ''),
        ghState,
        platform,
        summary,
        `${origin}/ci/runs/${jobId}`
      );
      const updated = this.sql.exec(`SELECT * FROM ci_jobs WHERE id = ?`, jobId).toArray()[0];
      return jsonRes({ ok: true, job: updated ? this.jobToJson(updated) : null, github_status: ghRes });
    }

    if (method === 'GET' && p === '/internal/status') {
      this.expireStaleRunningJobs(nowMs);
      const jobs = this.sql.exec(`SELECT * FROM ci_jobs ORDER BY id DESC LIMIT 30`).toArray().map((r) => this.jobToJson(r));
      const builders = this.sql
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

    const runMatch = /^\/internal\/runs\/(\d+)$/.exec(p);
    if (method === 'GET' && runMatch) {
      const row = this.sql.exec(`SELECT * FROM ci_jobs WHERE id = ?`, Number(runMatch[1])).toArray()[0];
      if (!row) return jsonRes({ error: 'Run not found' }, 404);
      return jsonRes({ ok: true, job: this.jobToJson(row) });
    }

    return jsonRes({ error: 'Not found' }, 404);
  }
}
