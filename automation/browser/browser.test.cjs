const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { test } = require('node:test');
const vm = require('node:vm');

const code = f => readFileSync(`${__dirname}/${f}`, 'utf8');
const workerSrc = code('worker.js').replace(/^import .*$/gm, '').split('async function run(c, call)')[0];
const handlers = (tabs) => vm.runInNewContext(`${workerSrc}\nRUN`, { chrome: { tabs }, setTimeout });

const hiveSrc = code('hive.js').replace(/^export /gm, '');
function hive({ peers = [], answers = {}, fetch } = {}) {
  const seen = [], stored = {};
  const answer = (url) => answers[url] || { status: 200, headers: { 'content-type': 'application/json' }, body: '{"ok":true}' };
  const lib = vm.runInNewContext(`${hiveSrc}\n({ api, findServer, joinTailnet, joinLocal })`, {
    URL, Response, AbortSignal, JSON, crypto, fetch,
    navigator: { userAgent: 'Chrome', userAgentData: { brands: [{ brand: 'Google Chrome' }] } },
    chrome: {
      storage: { local: { get: async () => stored, set: async (o) => Object.assign(stored, o) } },
      runtime: {
        sendMessage: async ({ tailnet, op, args }) => {
          if (op === 'peers') return peers;
          const [u, i] = args;
          seen.push([tailnet, op, u, i.method, i.headers?.authorization, i.body]);
          return answer(u);
        },
      },
    },
  });
  return { lib, seen, stored };
}

const peer = (hostName, dnsName, online = true, ips = ['100.64.0.9']) => ({ online, hostName, dnsName, ips });

test('background screenshots never select or capture another tab', async () => {
  await assert.rejects(handlers({ get: async () => ({ active: false }) }).browser_screenshot({ tab: 12 }), /background/);
});

test('new agent tabs open in the background', async () => {
  await handlers({
    create: async (o) => { assert.equal(o.active, false); return { id: 12 }; },
    get: async () => ({ id: 12, status: 'complete' }),
  }).browser_open({ tab: 0, url: 'https://example.com' });
});

test('tailnet discovery picks the healthy online hive peer', async () => {
  const { lib } = hive({
    peers: [
      peer('hive', 'hive.example.ts.net.', false),
      peer('hive-1', 'hive-1.example.ts.net.'),
      peer('hive-2', 'hive-2.example.ts.net.'),
    ],
    answers: { 'http://hive-1.example.ts.net/health': { status: 200, headers: {}, body: '{"ok":false}' } },
  });
  assert.equal(await lib.findServer(), 'http://hive-2.example.ts.net');
});

test('local Hive Server is reached directly without tailnet', async () => {
  const direct = [];
  const fetch = async (url, init) => {
    direct.push([url, init.method, init.credentials]);
    const body = url.endsWith('/api/pair/tailnet') ? '{"token":"local-token"}' : '{"ok":true}';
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
  const fetch = async () => new Response(
    '{"error":"This Hive Server has moved.","moved_to":"http://hive-1.tail1234.ts.net"}',
    { status: 410, headers: { 'content-type': 'application/json' } }
  );
  const { lib, stored } = hive({ fetch });
  await assert.rejects(() => lib.api({ server: 'http://127.0.0.1:8790', token: 'tok' }, '/api/node/next?id=b1'), /moved/);
  assert.equal(stored.joining, 'http://hive-1.tail1234.ts.net');
});
