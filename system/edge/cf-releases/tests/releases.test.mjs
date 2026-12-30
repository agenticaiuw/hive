import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

import {
  CiCoordinatorDO,
  classifyChangedFiles,
  handleReleasesRequest,
} from '../src/index.ts';

function createMockR2() {
  const store = new Map();
  const multiparts = new Map();
  let seq = 0;
  return {
    store,
    async get(key, opts) {
      if (!store.has(key)) return null;
      const entry = store.get(key);
      let buf = entry.bytes;
      if (opts?.range) {
        const off = opts.range.offset ?? 0;
        const len = opts.range.length ?? (buf.length - off);
        buf = buf.subarray(off, off + len);
      }
      return {
        key,
        size: buf.length,
        etag: entry.etag,
        httpEtag: `"${entry.etag}"`,
        httpMetadata: entry.httpMetadata,
        body: buf,
        async text() {
          return Buffer.from(buf).toString('utf8');
        },
        async arrayBuffer() {
          return buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);
        },
      };
    },
    async head(key) {
      if (!store.has(key)) return null;
      const entry = store.get(key);
      return {
        key,
        size: entry.bytes.length,
        etag: entry.etag,
        httpEtag: `"${entry.etag}"`,
        httpMetadata: entry.httpMetadata,
      };
    },
    async put(key, value, opts = {}) {
      let bytes;
      if (value instanceof Uint8Array) bytes = Buffer.from(value);
      else if (value instanceof ArrayBuffer) bytes = Buffer.from(new Uint8Array(value));
      else if (typeof value === 'string') bytes = Buffer.from(value, 'utf8');
      else if (value && typeof value.getReader === 'function') {
        const chunks = [];
        const r = value.getReader();
        while (true) {
          const { done, value: ch } = await r.read();
          if (done) break;
          chunks.push(Buffer.from(ch));
        }
        bytes = Buffer.concat(chunks);
      } else {
        bytes = Buffer.alloc(0);
      }
      const etag = crypto.createHash('md5').update(bytes).digest('hex');
      store.set(key, { bytes, etag, httpMetadata: opts.httpMetadata || {} });
      return { key, size: bytes.length, etag };
    },
    async delete(key) {
      for (const k of Array.isArray(key) ? key : [key]) store.delete(k);
    },
    async list(opts = {}) {
      const prefix = opts.prefix || '';
      const objects = [];
      for (const [key, v] of store.entries()) {
        if (key.startsWith(prefix)) objects.push({ key, size: v.bytes.length, etag: v.etag, httpEtag: `"${v.etag}"` });
      }
      return { objects, truncated: false };
    },
    async createMultipartUpload(key, opts = {}) {
      const uploadId = `mp-${++seq}`;
      multiparts.set(uploadId, { key, opts, parts: new Map() });
      return { uploadId };
    },
    resumeMultipartUpload(key, uploadId) {
      const rec = multiparts.get(uploadId);
      return {
        async uploadPart(partNumber, value) {
          const buf = value instanceof Uint8Array
            ? Buffer.from(value)
            : Buffer.from(await new Response(value).arrayBuffer());
          const etag = crypto.createHash('md5').update(buf).digest('hex');
          rec.parts.set(partNumber, { bytes: buf, etag });
          return { partNumber, etag };
        },
        async complete(parts) {
          const sorted = [...parts].sort((a, b) => a.partNumber - b.partNumber);
          const merged = Buffer.concat(sorted.map((p) => rec.parts.get(p.partNumber).bytes));
          const etag = crypto.createHash('md5').update(merged).digest('hex');
          store.set(key, { bytes: merged, etag, httpMetadata: rec.opts.httpMetadata || {} });
          multiparts.delete(uploadId);
          return { key, size: merged.length, etag };
        },
        async abort() {
          multiparts.delete(uploadId);
        },
      };
    },
  };
}

function createTestEnv(overrides = {}) {
  const sqlite = new DatabaseSync(':memory:');
  const r2 = createMockR2();
  let doInst = null;
  const ctx = {
    storage: {
      sql: {
        exec(query, ...bindings) {
          const stmt = sqlite.prepare(query);
          if (/^\s*select\b/i.test(query)) {
            const rows = stmt.all(...bindings);
            return { toArray: () => rows };
          }
          stmt.run(...bindings);
          return { toArray: () => [] };
        },
      },
    },
  };
  const env = {
    RELEASES: r2,
    BUILDER_TOKEN: 'builder-secret-123',
    GITHUB_WEBHOOK_SECRET: 'gh-webhook-secret-456',
    GITHUB_TOKEN: 'gh-token-789',
    GITHUB_REPO: 'agenticaiuw/hive',
    CI_HUB: {
      idFromName(name) {
        return name;
      },
      get() {
        if (!doInst) doInst = new CiCoordinatorDO(ctx, env);
        return { fetch: (req) => doInst.fetch(req) };
      },
    },
    ...overrides,
  };
  return { env, r2 };
}

function signWebhook(secret, body) {
  return 'sha256=' + crypto.createHmac('sha256', secret).update(body).digest('hex');
}

test('upload, multipart upload, promote, OTA root aliases, and Range 206 work end-to-end', async () => {
  const { env } = createTestEnv();

  // Unauthenticated upload rejected
  const badPut = await handleReleasesRequest(
    new Request('https://hive-releases.pages.dev/api/upload/latest/version', { method: 'PUT', body: 'abc' }),
    env
  );
  assert.equal(badPut.status, 401);

  // Authenticated upload to versioned prefix + multipart upload
  const sha = 'abcdef123456';
  const plist = '<?xml version="1.0"?><plist><dict><key>title</key><string>Hive</string></dict></plist>';
  const putPlist = await handleReleasesRequest(
    new Request(`https://hive-releases.pages.dev/api/upload/v/${sha}/manifest.plist`, {
      method: 'PUT',
      headers: { authorization: 'Bearer builder-secret-123' },
      body: plist,
    }),
    env
  );
  assert.equal(putPlist.status, 200);

  // Multipart upload for large binary
  const mpStart = await handleReleasesRequest(
    new Request('https://hive-releases.pages.dev/api/upload/multipart/start', {
      method: 'POST',
      headers: { authorization: 'Bearer builder-secret-123', 'content-type': 'application/json' },
      body: JSON.stringify({ key: `v/${sha}/Hive-Mac.zip` }),
    }),
    env
  );
  assert.equal(mpStart.status, 200);
  const { uploadId } = await mpStart.json();

  const p1 = await (await handleReleasesRequest(
    new Request(`https://hive-releases.pages.dev/api/upload/multipart/part?key=v/${sha}/Hive-Mac.zip&uploadId=${uploadId}&partNumber=1`, {
      method: 'PUT',
      headers: { authorization: 'Bearer builder-secret-123' },
      body: 'PK_HEADER_',
    }),
    env
  )).json();
  const p2 = await (await handleReleasesRequest(
    new Request(`https://hive-releases.pages.dev/api/upload/multipart/part?key=v/${sha}/Hive-Mac.zip&uploadId=${uploadId}&partNumber=2`, {
      method: 'PUT',
      headers: { authorization: 'Bearer builder-secret-123' },
      body: 'ZIP_BODY',
    }),
    env
  )).json();
  const mpDone = await handleReleasesRequest(
    new Request('https://hive-releases.pages.dev/api/upload/multipart/complete', {
      method: 'POST',
      headers: { authorization: 'Bearer builder-secret-123', 'content-type': 'application/json' },
      body: JSON.stringify({ key: `v/${sha}/Hive-Mac.zip`, uploadId, parts: [p1, p2] }),
    }),
    env
  );
  assert.equal(mpDone.status, 200);

  // Promote v/<sha> -> latest
  const promo = await handleReleasesRequest(
    new Request('https://hive-releases.pages.dev/api/releases/promote', {
      method: 'POST',
      headers: { authorization: 'Bearer builder-secret-123', 'content-type': 'application/json' },
      body: JSON.stringify({ sha, tag: 'latest' }),
    }),
    env
  );
  assert.equal(promo.status, 200);
  const promoJson = await promo.json();
  assert.ok(promoJson.promoted.includes('latest/manifest.plist'));
  assert.ok(promoJson.promoted.includes('latest/Hive-Mac.zip'));
  assert.ok(promoJson.promoted.includes('latest/version'));

  // Serve root /manifest.plist, /latest/version, /releases/download/latest/Hive-Mac.zip, and Range 206
  const manifestRes = await handleReleasesRequest(new Request('https://hive-releases.pages.dev/manifest.plist'), env);
  assert.equal(manifestRes.status, 200);
  assert.match(manifestRes.headers.get('content-type') || '', /application\/xml/);
  assert.equal(await manifestRes.text(), plist);

  const verRes = await handleReleasesRequest(new Request('https://hive-releases.pages.dev/latest/version'), env);
  assert.equal((await verRes.text()).trim(), sha);

  const rangeRes = await handleReleasesRequest(
    new Request('https://hive-releases.pages.dev/releases/download/latest/Hive-Mac.zip', {
      headers: { range: 'bytes=0-8' },
    }),
    env
  );
  assert.equal(rangeRes.status, 206);
  assert.equal(rangeRes.headers.get('content-range'), 'bytes 0-8/18');
  assert.equal(await rangeRes.text(), 'PK_HEADER');

  // Hive.app.zip alias works on both latest/ and v/<sha>/ prefixes
  for (const aliasPath of ['/latest/Hive.app.zip', `/v/${sha}/Hive.app.zip`, '/releases/download/latest/Hive.app.zip']) {
    const aliasRes = await handleReleasesRequest(new Request(`https://hive-releases.pages.dev${aliasPath}`, { method: 'HEAD' }), env);
    assert.equal(aliasRes.status, 200, `expected 200 for ${aliasPath}`);
    assert.equal(aliasRes.headers.get('content-length'), '18');
  }

  // Path traversal rejected
  const traversal = await handleReleasesRequest(new Request('https://hive-releases.pages.dev/latest/..%2Fsecret'), env);
  assert.equal(traversal.status, 400);
});

test('GitHub webhook verifies HMAC, enqueues linux+mac jobs, builder claims & posts GitHub commit statuses', async () => {
  const { env } = createTestEnv();
  const postedStatuses = [];
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    postedStatuses.push({ url: String(url), method: init?.method, body: JSON.parse(String(init?.body || '{}')) });
    return new Response(JSON.stringify({ id: postedStatuses.length }), { status: 201 });
  };

  try {
    const pushPayload = JSON.stringify({
      ref: 'refs/heads/main',
      after: '11223344556677889900aabbccddeeff00112233',
      commits: [{ modified: ['system/server/edge.rs', 'apps/mac/RuntimeSync.swift'], added: [], removed: [] }],
      repository: { full_name: 'agenticaiuw/hive' },
    });

    // Bad signature rejected
    const badSig = await handleReleasesRequest(
      new Request('https://hive-releases.pages.dev/webhook/github', {
        method: 'POST',
        headers: { 'x-github-event': 'push', 'x-hub-signature-256': 'sha256=' + '0'.repeat(64) },
        body: pushPayload,
      }),
      env
    );
    assert.equal(badSig.status, 401);

    // Valid signature enqueues linux + mac release jobs and posts pending commit statuses
    const okSig = await handleReleasesRequest(
      new Request('https://hive-releases.pages.dev/webhook/github', {
        method: 'POST',
        headers: { 'x-github-event': 'push', 'x-hub-signature-256': signWebhook('gh-webhook-secret-456', pushPayload) },
        body: pushPayload,
      }),
      env
    );
    assert.equal(okSig.status, 200);
    const enq = await okSig.json();
    assert.equal(enq.jobs.length, 2);
    assert.deepEqual(enq.jobs.map((j) => [j.platform, j.run_mode]), [['linux', 'release'], ['mac', 'release']]);
    assert.equal(postedStatuses.length, 2);
    assert.equal(postedStatuses[0].body.state, 'pending');
    assert.equal(postedStatuses[0].body.context, 'hive-ci/linux');

    // Warm Linux builder claims and completes job -> green status posted
    const claimLinux = await (await handleReleasesRequest(
      new Request('https://hive-releases.pages.dev/api/builders/claim', {
        method: 'POST',
        headers: { authorization: 'Bearer builder-secret-123', 'content-type': 'application/json' },
        body: JSON.stringify({ builder_id: 'linux-arm64-vm', platform: 'linux', arch: 'aarch64' }),
      }),
      env
    )).json();
    assert.equal(claimLinux.job.platform, 'linux');
    assert.equal(claimLinux.job.status, 'running');

    const compLinux = await handleReleasesRequest(
      new Request('https://hive-releases.pages.dev/api/builders/complete', {
        method: 'POST',
        headers: { authorization: 'Bearer builder-secret-123', 'content-type': 'application/json' },
        body: JSON.stringify({
          builder_id: 'linux-arm64-vm',
          job_id: claimLinux.job.id,
          conclusion: 'success',
          summary: 'verify-ci + Linux release binaries passed',
          artifacts: ['hive-server-linux-aarch64'],
        }),
      }),
      env
    );
    assert.equal(compLinux.status, 200);
    const lastStatus = postedStatuses[postedStatuses.length - 1];
    assert.equal(lastStatus.body.state, 'success');
    assert.equal(lastStatus.body.context, 'hive-ci/linux');
    assert.match(lastStatus.body.target_url, /\/ci\/runs\/\d+$/);

    // Health reflects online builder
    const health = await (await handleReleasesRequest(new Request('https://hive-releases.pages.dev/health'), env)).json();
    assert.equal(health.ok, true);
    assert.equal(health.builders[0].builder_id, 'linux-arm64-vm');
    assert.equal(health.builders[0].online, true);
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('classifyChangedFiles marks fork PRs check-only and filters Windows-only paths cleanly', () => {
  assert.deepEqual(
    classifyChangedFiles(['apps/windows/HiveIDE.cs'], 'pull_request', 'refs/pull/1/merge', true),
    []
  );
  assert.deepEqual(
    classifyChangedFiles(['system/server/edge.rs'], 'pull_request', 'refs/pull/2/merge', true),
    [{ platform: 'linux', runMode: 'check' }, { platform: 'mac', runMode: 'check' }]
  );
  assert.deepEqual(
    classifyChangedFiles(['apps/ios/ui/App.swift'], 'push', 'refs/heads/main', false),
    [{ platform: 'mac', runMode: 'phone' }]
  );
  assert.deepEqual(
    classifyChangedFiles(['harness/phone/ios/launcher.rs'], 'push', 'refs/heads/main', false),
    [{ platform: 'linux', runMode: 'check' }, { platform: 'mac', runMode: 'phone' }]
  );
});

test('promote never advances latest/version when Hive-Mac.zip is absent (Linux-only promotion)', async () => {
  const { env } = createTestEnv();
  const macSha = 'aaaa1111bbbb';
  const linuxSha = 'cccc2222dddd';

  // Seed latest/Hive-Mac.zip and latest/version at macSha
  await handleReleasesRequest(
    new Request(`https://hive-releases.pages.dev/api/upload/v/${macSha}/Hive-Mac.zip`, {
      method: 'PUT',
      headers: { authorization: 'Bearer builder-secret-123' },
      body: 'MAC_ZIP_BYTES',
    }),
    env
  );
  const macPromo = await (await handleReleasesRequest(
    new Request('https://hive-releases.pages.dev/api/releases/promote', {
      method: 'POST',
      headers: { authorization: 'Bearer builder-secret-123', 'content-type': 'application/json' },
      body: JSON.stringify({ sha: macSha, tag: 'latest', assets: ['Hive-Mac.zip'], write_version: true }),
    }),
    env
  )).json();
  assert.ok(macPromo.promoted.includes('latest/version'));

  // Promote Linux-only artifact at a newer SHA even if caller passes write_version: true
  await handleReleasesRequest(
    new Request(`https://hive-releases.pages.dev/api/upload/v/${linuxSha}/hive-server-linux-aarch64`, {
      method: 'PUT',
      headers: { authorization: 'Bearer builder-secret-123' },
      body: 'LINUX_BIN',
    }),
    env
  );
  const linuxPromo = await (await handleReleasesRequest(
    new Request('https://hive-releases.pages.dev/api/releases/promote', {
      method: 'POST',
      headers: { authorization: 'Bearer builder-secret-123', 'content-type': 'application/json' },
      body: JSON.stringify({ sha: linuxSha, tag: 'latest', assets: ['hive-server-linux-aarch64'], write_version: true }),
    }),
    env
  )).json();
  assert.ok(linuxPromo.promoted.includes('latest/hive-server-linux-aarch64'));
  assert.ok(!linuxPromo.promoted.includes('latest/version'), 'Linux-only promote must never overwrite latest/version');

  const verRes = await handleReleasesRequest(new Request('https://hive-releases.pages.dev/latest/version'), env);
  assert.equal((await verRes.text()).trim(), macSha);
});
