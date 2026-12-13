const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { test } = require('node:test');
const vm = require('node:vm');

const code = f => readFileSync(`${__dirname}/${f}`, 'utf8');
const workerSrc = code('worker.js').replace(/^import .*$/gm, '').split('async function run(c, call)')[0];
const handlers = (tabs, windows) => vm.runInNewContext(`${workerSrc}\nRUN`, { chrome: { tabs, windows }, setTimeout });

const hiveSrc = code('hive.js').replace(/^export /gm, '');
function hive({ answers = {}, fetch } = {}) {
  const seen = [], stored = {};
  const answer = (key) => answers[key] || { status: 200, headers: { 'content-type': 'application/json' }, body: '{"ok":true}' };
  const lib = vm.runInNewContext(`${hiveSrc}\n({ api, parseTicket, isP2p, joinTicket, joinLocal })`, {
    URL, URLSearchParams, Response, AbortSignal, JSON, crypto, fetch,
    navigator: { userAgent: 'Chrome', userAgentData: { brands: [{ brand: 'Google Chrome' }] } },
    chrome: {
      storage: { local: { get: async () => stored, set: async (o) => Object.assign(stored, o) } },
      runtime: {
        sendMessage: async ({ p2p, op, args }) => {
          const [id, path, init] = args;
          seen.push([p2p, op, id, path, init?.method, init?.headers?.authorization, init?.body]);
          return answer(`iroh://${id}${path}`);
        },
      },
    },
  });
  return { lib, seen, stored };
}

test('background screenshots never select or capture another tab or fullscreen Space', async () => {
  await assert.rejects(handlers({ get: async () => ({ active: false }) }).browser_screenshot({ tab: 12 }), /background/);
  await assert.rejects(
    handlers({ get: async () => ({ active: true, windowId: 7 }) }, { get: async () => ({ state: 'fullscreen', focused: false }) }).browser_screenshot({ tab: 12 }),
    /Space/,
  );
});

test('new agent tabs open in the background and prefer non-fullscreen windows', async () => {
  await handlers(
    {
      create: async (o) => { assert.equal(o.active, false); assert.equal(o.windowId, 2); return { id: 12 }; },
      get: async () => ({ id: 12, status: 'complete', active: false }),
    },
    { getAll: async () => [{ id: 1, state: 'fullscreen' }, { id: 2, state: 'normal' }] },
  ).browser_open({ tab: 0, url: 'https://example.com' });
  await handlers({
    get: async () => ({ id: 12, status: 'complete', active: false }),
    update: async (id, o) => { assert.equal(id, 12); assert.equal(o.active, false); return { id: 12 }; },
  }).browser_open({ tab: 12, url: 'https://example.com/2' });
});

test('background browser_type, browser_type_password, and iframe runJs never steal OS focus', () => {
  const src = code('worker.js');
  const pw = src.slice(src.indexOf('browser_type_password:'), src.indexOf('browser_js:'));
  assert.ok(!pw.includes('.focus('), 'browser_type_password must not call focus()');
  assert.ok(src.includes('w.focus = () => {}') && src.includes("querySelectorAll('iframe')"), 'runJs must suppress focus/dialogs in top window and iframes');
  assert.ok(src.includes('if (document.hasFocus()) el.scrollIntoView'), 'browser_click must skip scrollIntoView in background tabs');
});

test('P2P pairing ticket pairs over Iroh WASM and saves canonical iroh:// server', async () => {
  const eid = 'a'.repeat(64);
  const { lib, seen, stored } = hive({
    answers: { [`iroh://${eid}/api/pair`]: { status: 200, headers: { 'content-type': 'application/json' }, body: '{"token":"p2p-token"}' } },
  });
  assert.deepEqual({ ...lib.parseTicket(`hive://${eid}#secret123456`) }, { id: eid, code: 'secret123456' });
  assert.equal(lib.parseTicket('http://127.0.0.1:8790'), null);
  const c = await lib.joinTicket(`hive://${eid}#secret123456`);
  assert.equal(c.server, `iroh://${eid}`);
  assert.equal(stored.hive.token, 'p2p-token');
  assert.equal(seen.length, 1);
  assert.equal(seen[0][2], eid);
  assert.equal(seen[0][3], '/api/pair');
  assert.equal(JSON.parse(seen[0][6]).code, 'secret123456');
  await lib.api(c, '/api/node/hello', {});
  assert.equal(seen.length, 2);
  assert.equal(seen[1][5], 'Bearer p2p-token');
});

test('local Hive Server is reached directly without P2P WASM', async () => {
  const direct = [];
  const fetch = async (url, init) => {
    direct.push([url, init.method, init.credentials]);
    const body = url.endsWith('/api/pair') ? '{"token":"local-token"}' : '{"ok":true}';
    return new Response(body, { status: 200, headers: { 'content-type': 'application/json' } });
  };
  const { lib, seen, stored } = hive({ fetch });
  const c = await lib.joinLocal();
  assert.equal(c.server, 'http://127.0.0.1:8790');
  assert.equal(stored.hive.token, 'local-token');
  await lib.api(c, '/api/node/hello', {});
  assert.equal(seen.length, 0);
  assert.equal(direct.length, 3);
});

test('410 moved_to switches the extension to join the new Hive Server', async () => {
  const next = `iroh://${'b'.repeat(64)}`;
  const fetch = async () => new Response(
    JSON.stringify({ error: 'This Hive Server has moved.', moved_to: next }),
    { status: 410, headers: { 'content-type': 'application/json' } }
  );
  const { lib, stored } = hive({ fetch });
  await assert.rejects(() => lib.api({ server: 'http://127.0.0.1:8790', token: 'tok' }, '/api/node/next?id=b1'), /moved/);
  assert.equal(stored.joining, next);
});
