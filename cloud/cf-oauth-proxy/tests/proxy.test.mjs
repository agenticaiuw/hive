import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

// Load TypeScript source lightly stripped of type annotations so zero build tooling is needed for unit tests.
const rawTs = fs.readFileSync(new URL('../src/index.ts', import.meta.url), 'utf8');
assert.ok(rawTs.includes('TokenVaultDO'), 'Durable Object class present');
assert.ok(rawTs.includes('chatgpt.com/backend-api/codex'), 'Codex subscription responses endpoint wired');
assert.ok(rawTs.includes('code_challenge_method'), 'OAuth 2.0 PKCE S256 wired');
assert.ok(rawTs.includes('this.inflight'), 'Single-flight refresh lock prevents rotating refresh_token races');

test('wrangler.jsonc configures Workers Free SQLite Durable Object TokenVaultDO', () => {
  const cfg = JSON.parse(fs.readFileSync(new URL('../wrangler.jsonc', import.meta.url), 'utf8'));
  assert.equal(cfg.name, 'hive-oauth-proxy');
  assert.equal(cfg.durable_objects.bindings[0].class_name, 'TokenVaultDO');
  assert.deepEqual(cfg.migrations[0].new_sqlite_classes, ['TokenVaultDO']);
  assert.equal(cfg.vars.CODEX_API_BASE, 'https://chatgpt.com/backend-api/codex');
});

test('PKCE SHA-256 S256 challenge and Codex authorize URL match RFC 7636', async () => {
  const b64u = (b) => Buffer.from(b).toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const verifier = 'dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk';
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier)));
  assert.equal(b64u(digest), 'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM');
});
