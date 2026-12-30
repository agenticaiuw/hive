/**
 * Shared types for Hive Cloudflare Releases, OTA & CI Coordinator Worker.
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
  uploadPart(
    partNumber: number,
    value: ReadableStream | ArrayBuffer | Uint8Array | string
  ): Promise<{ partNumber: number; etag: string }>;
  complete(
    uploadedParts: Array<{ partNumber: number; etag: string }>
  ): Promise<{ key: string; size?: number; etag?: string }>;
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
  get(
    key: string,
    options?: { range?: { offset?: number; length?: number; suffix?: number } }
  ): Promise<R2ObjectBodyLike | null>;
  head(key: string): Promise<Omit<R2ObjectBodyLike, 'body' | 'text' | 'arrayBuffer'> | null>;
  put(
    key: string,
    value: ReadableStream | ArrayBuffer | Uint8Array | string | null,
    options?: Record<string, unknown>
  ): Promise<{ key: string; size?: number; etag?: string } | unknown>;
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
  IOS_OTA_WEBHOOK_URL?: string;
  IOS_OTA_WEBHOOK_TOKEN?: string;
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
