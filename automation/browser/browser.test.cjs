const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { test } = require('node:test');
const vm = require('node:vm');

const code = f => readFileSync(`${__dirname}/${f}`, 'utf8');
const workerSrc = code('worker.js').replace(/^import .*$/gm, '').split('async function run(c, call)')[0];
const clipSrc = 'function clipPage(' + code('worker.js').split('function clipPage(')[1].split('try { chrome.contextMenus')[0];
const workerCtx = (chrome) => vm.runInNewContext(`${workerSrc}\n({ TOOLS, RUN })`, { chrome, setTimeout });
const clipCtx = (chrome, api) => vm.runInNewContext(`const inTab = async (tab, func, args = []) => (await chrome.scripting.executeScript({ target: { tabId: tab }, func, args }))[0]?.result;\nconst conf = async () => (await chrome.storage.local.get('hive')).hive;\n${clipSrc}\n({ clipPage, saveIdeaClip, flushIdeaQueue })`, { chrome, api, URL });
const handlers = (tabs, windows) => workerCtx({ tabs, windows }).RUN;
const plain = (v) => JSON.parse(JSON.stringify(v));

const hiveSrc = code('hive.js').replace(/^export /gm, '');
function hive({ answers = {}, fetch } = {}) {
  const seen = [], stored = {};
  const answer = (key) => answers[key] || { status: 200, headers: { 'content-type': 'application/json' }, body: '{"ok":true}' };
  const lib = vm.runInNewContext(`${hiveSrc}\n({ DESKTOP, LOCAL, api, parseTicket, isP2p, serverLabel, joinTicket, joinLocal, switchToDesktop, reconnectLocal })`, {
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

test('joinLocal auto-pairs via Hive Desktop :8791 proxy, joinTicket prefers :8791, P2P blocked error is friendly, and popup CSS prevents clipping', async () => {
  const eid = 'c'.repeat(64), other = 'd'.repeat(64);
  const { lib: l1, stored: s1 } = hive({ fetch: async (u) => { if (u.startsWith('http://127.0.0.1:8790')) throw new Error('ECONNREFUSED'); return new Response(u.endsWith('/api/pair') ? '{"token":"desk-tok"}' : `{"ok":true,"endpoint_id":"${eid}"}`, { status: 200 }); } });
  const c1 = await l1.joinLocal();
  assert.deepEqual([c1.server, s1.hive.token, l1.serverLabel(l1.DESKTOP), l1.serverLabel(l1.LOCAL)], [l1.DESKTOP, 'desk-tok', 'Hive Desktop', 'Local Hive']);
  const { lib: l2, seen: p2pCalls } = hive({ answers: { [`iroh://${other}/api/pair`]: { status: 200, headers: { 'content-type': 'application/json' }, body: '{"token":"p2p-tok"}' } }, fetch: async (u) => new Response(u.endsWith('/api/pair') ? '{"token":"via-desk"}' : `{"ok":true,"endpoint_id":"${eid}"}`, { status: 200 }) });
  const c2 = await l2.joinTicket(`hive://${eid}#paircode`);
  assert.deepEqual([c2.server, c2.token, p2pCalls.length], [l2.DESKTOP, 'via-desk', 0]);
  assert.equal((await l2.joinTicket(`hive://${other}#paircode`)).server, `iroh://${other}`);
  assert.equal(p2pCalls.length, 1);
  // reconnectLocal silently recovers when Desktop :8791 comes back or rotates token (no manual paste-link).
  const { lib: lrec, stored: srec } = hive({
    fetch: async (u) => {
      if (u.endsWith('/health')) return new Response('{"ok":true}', { status: 200 });
      if (u.endsWith('/api/me')) return new Response('{"error":"unauthorized"}', { status: 401 });
      if (u.endsWith('/api/pair')) return new Response('{"token":"fresh-desk-tok"}', { status: 200 });
      return new Response('{}', { status: 404 });
    },
  });
  const healed = await lrec.reconnectLocal({ server: lrec.DESKTOP, token: 'stale-tok', id: 'b-1', name: 'Safari' });
  assert.deepEqual([healed?.server, healed?.token, srec.hive?.token], [lrec.DESKTOP, 'fresh-desk-tok', 'fresh-desk-tok']);
  const { lib: l3 } = hive({ answers: { [`iroh://${eid}/api/pair`]: { error: 'No addressing information available' } } });
  await assert.rejects(() => l3.joinTicket(`hive://${eid}#code123`), /relays may be blocked.*Keep Hive Desktop open/);
  const { lib: l4, stored: s4 } = hive({ fetch: async (u) => new Response(u.endsWith('/health') ? `{"ok":true,"endpoint_id":"${eid}"}` : '{"ok":true}', { status: 200 }) });
  assert.equal(await l4.switchToDesktop({ server: `iroh://${other}`, token: 't', id: 'b1', name: 'Safari' }), null);
  assert.equal((await l4.switchToDesktop({ server: `iroh://${eid}`, token: 't', id: 'b1', name: 'Safari' })).server, l4.DESKTOP);
  assert.equal(s4.hive.server, l4.DESKTOP);
  const html = code('popup.html'), pop = code('popup.js');
  assert.ok(/#pair\{[^}]*width:100%/.test(html) && /#ticketForm\{[^}]*display:flex[^}]*max-width:100%/.test(html) && /#join\{[^}]*flex:none[^}]*white-space:nowrap/.test(html));
  assert.ok(pop.includes('Open Hive Desktop to connect automatically, or paste a pairing link from Hive → Devices.'));
});

test('browser_verify exposes schema, hooks console/network errors without mutating behavior, checks DOM, and captures screenshot', async () => {
  const listeners = {}, origCalls = [], dom = {
    h1: [{ innerText: '  Owner   Dashboard  ' }],
    '#save-btn': [{ textContent: 'Save changes' }],
    '.present-badge': [{ innerText: 'Live' }],
    'input[type=password]': [{ type: 'password', value: 'super-secret-pw' }],
  };
  const pageWin = {
    addEventListener: (ev, fn) => { (listeners[ev] ||= []).push(fn); },
  };
  const pageConsole = { error: (...a) => { origCalls.push(a); return 'orig-ret'; } };
  const okRes = { ok: true, status: 200, url: 'https://app.example/ok' };
  const errRes = { ok: false, status: 500, statusText: 'Server Error', url: 'https://app.example/api/save' };
  const pageFetch = async (url) => {
    if (url.endsWith('/ok')) return okRes;
    if (url.endsWith('/save')) return errRes;
    throw new Error('ECONNREFUSED');
  };
  const pageCtx = {
    window: pageWin,
    document: {
      title: 'Dashboard',
      querySelectorAll: (sel) => {
        if (sel === '[[invalid') throw new SyntaxError('invalid selector');
        return dom[sel] || [];
      },
    },
    location: { href: 'https://app.example/dash' },
    console: pageConsole,
    fetch: pageFetch,
    setTimeout,
  };
  pageCtx.globalThis = pageCtx;

  const shot = 'data:image/jpeg;base64,/9j/verifyshot';
  let execCalls = 0;
  const { TOOLS, RUN } = workerCtx({
    tabs: {
      query: async () => [{ id: 9, active: true, windowId: 3, title: 'Dashboard', url: 'https://app.example/dash' }],
      captureVisibleTab: async (wid, opts) => { assert.equal(wid, 3); assert.equal(opts.format, 'jpeg'); return shot; },
    },
    windows: { get: async () => ({ id: 3, state: 'normal', focused: true }) },
    scripting: {
      executeScript: async ({ target, world, func, args }) => {
        assert.equal(target.tabId, 9);
        assert.equal(world, 'MAIN');
        execCalls += 1;
        const fn = vm.runInNewContext(`(${func.toString()})`, pageCtx);
        return [{ result: await fn(...args) }];
      },
    },
  });

  const schema = TOOLS.find((t) => t.name === 'browser_verify');
  assert.ok(schema, 'browser_verify must be registered in TOOLS');
  assert.deepEqual(plain(schema.inputSchema.required), []);
  assert.ok(schema.inputSchema.properties.tab && schema.inputSchema.properties.checks && schema.inputSchema.properties.wait_ms);

  // First call attaches hooks cleanly (and waits wait_ms) without mutating page behavior.
  const first = await RUN.browser_verify({ wait_ms: 5, checks: [{ selector: 'h1', text: 'Owner Dashboard' }] });
  assert.equal(first.url, 'https://app.example/dash');
  assert.equal(first.title, 'Dashboard');
  assert.equal(first.screenshot, shot);
  assert.deepEqual(plain(first.images), [shot]);
  assert.equal(JSON.parse(first.text).screenshot, 'attached');
  assert.deepEqual(plain(first.dom_checks), [{ selector: 'h1', ok: true, detail: 'matched (Owner Dashboard)' }]);

  // Trigger page runtime errors, console.error, and failed fetches; confirm original behavior is untouched.
  assert.equal(pageConsole.error('Boom', { code: 500 }, undefined), 'orig-ret');
  assert.deepEqual(origCalls, [['Boom', { code: 500 }, undefined]]);
  listeners.error[0]({ message: 'Uncaught ReferenceError: x', filename: 'app.js', lineno: 42 });
  listeners.error[0]({ target: { tagName: 'SCRIPT', src: 'https://app.example/bad.js' } });
  listeners.unhandledrejection[0]({ reason: new Error('Promise failed') });
  assert.equal(await pageCtx.fetch('https://app.example/ok'), okRes);
  assert.equal(await pageCtx.fetch('https://app.example/api/save', { method: 'POST' }), errRes);
  await assert.rejects(() => pageCtx.fetch('https://app.example/down'), /ECONNREFUSED/);

  // Second call reuses existing hooks (idempotent) and reports all collected errors + DOM pass/fail matrix.
  const wrappedFetch = pageCtx.fetch;
  const second = await RUN.browser_verify({
    checks: [
      { selector: 'h1', text: 'Owner Dashboard' },
      { selector: 'h1', text: 'Missing' },
      { selector: '#save-btn' },
      { selector: '.missing' },
      { selector: '.error-banner', exists: false },
      { selector: '.present-badge', exists: false },
      { selector: 'input[type=password]' },
      { selector: '[[invalid' },
    ],
  });
  assert.equal(execCalls, 2);
  assert.equal(pageCtx.fetch, wrappedFetch, 'hook attachment must be idempotent');
  assert.equal(second.console_errors.length, 3);
  assert.deepEqual(plain(second.console_errors).map((e) => e.type), ['console.error', 'error', 'unhandledrejection']);
  assert.ok(second.console_errors[0].message.includes('Boom {"code":500} undefined'));
  assert.equal(second.console_errors[1].source, 'app.js:42');
  assert.equal(second.failed_requests.length, 3);
  assert.equal(second.failed_requests[0].url, 'https://app.example/bad.js');
  assert.deepEqual(plain(second.failed_requests[1]), { url: 'https://app.example/api/save', method: 'POST', status: 500, statusText: 'Server Error' });
  assert.equal(second.failed_requests[2].status, 0);

  assert.deepEqual(
    plain(second.dom_checks).map((c) => [c.selector, c.ok]),
    [
      ['h1', true],
      ['h1', false],
      ['#save-btn', true],
      ['.missing', false],
      ['.error-banner', true],
      ['.present-badge', false],
      ['input[type=password]', true],
      ['[[invalid', false],
    ],
  );
  assert.ok(!second.dom_checks[6].detail.includes('super-secret-pw'), 'must never leak password field value');
});

test('browser_verify inspects a specified background tab without switching focus or capturing a screenshot', async () => {
  let captured = false;
  const pageCtx = {
    window: { addEventListener: () => {} },
    document: { title: 'BG Tab', querySelectorAll: () => [] },
    location: { href: 'https://bg.example' },
    setTimeout,
  };
  pageCtx.globalThis = pageCtx;
  const res = await workerCtx({
    tabs: {
      get: async (id) => ({ id, active: false, windowId: 1, title: 'BG Tab', url: 'https://bg.example' }),
      captureVisibleTab: async () => { captured = true; return 'data:image/jpeg;base64,x'; },
    },
    scripting: {
      executeScript: async ({ func, args }) => [{ result: await vm.runInNewContext(`(${func.toString()})`, pageCtx)(...args) }],
    },
  }).RUN.browser_verify({ tab: 42, checks: [{ selector: '.ok' }] });
  assert.equal(captured, false);
  assert.equal(res.screenshot, null);
  assert.equal(res.images, undefined);
  assert.deepEqual(plain(res.dom_checks), [{ selector: '.ok', ok: false, detail: 'not found' }]);
});

test('clipPage & saveIdeaClip generalize across feeds, video timestamps, selections, offline queue, and have zero site hardcoding', async () => {
  const src = code('worker.js') + code('popup.js');
  for (const forbidden of ['x.com', 'twitter.com', 'youtube.com', 'youtu.be', 'reddit.com', 'tiktok.com', 'instagram.com', 'tweetText', 'ytd-']) {
    assert.ok(!src.toLowerCase().includes(forbidden.toLowerCase()), `clipper must never hardcode platform identifier: ${forbidden}`);
  }
  // Feed item (<article> + <time> permalink + author) with tracking params stripped
  const timeAnchor = { href: 'https://social.example/alice/status/99?utm_source=share&fbclid=1&id=7#frag' };
  const article = {
    tagName: 'ARTICLE',
    innerText: 'Agents need formal proofs, not markdown bloat.',
    closest: (sel) => (sel.includes('article') ? article : null),
    querySelector: (sel) => sel === 'time' ? { closest: () => timeAnchor } : sel.includes('author') ? { textContent: '@alice' } : null,
    cloneNode: () => ({ innerText: 'Agents need formal proofs, not markdown bloat.', querySelectorAll: () => [] }),
  };
  const posted = [];
  const store = { hive: { server: 'http://127.0.0.1:8790', token: 'tok', id: 'b1', name: 'Chrome' } };
  const ctx = clipCtx({
    tabs: { get: async (id) => ({ id, title: 'Feed', url: 'https://social.example/home' }) },
    storage: { local: { get: async (k) => (typeof k === 'string' ? { [k]: store[k] } : { ...store }), set: async (o) => Object.assign(store, o), remove: async () => {} } },
    scripting: {
      executeScript: async ({ func, args }) => [{
        result: vm.runInNewContext(`(${func.toString()})`, {
          URL,
          location: { href: 'https://social.example/home' },
          window: { getSelection: () => ({ toString: () => '' }) },
          document: { title: 'Feed', querySelector: (s) => (s.includes('article') ? article : null), querySelectorAll: (s) => (s === ':hover' ? [{ closest: () => article }] : []) },
        })(...args),
      }],
    },
  }, async (_c, p, body) => { posted.push({ p, body }); return { id: 101 }; });
  const saved = await ctx.saveIdeaClip(7, '');
  assert.equal(saved.id, 101);
  assert.equal(posted[0].p, '/api/objects');
  assert.equal(posted[0].body.kind, 'note');
  assert.equal(posted[0].body.data.clip_kind, 'post');
  assert.equal(posted[0].body.data.author, '@alice');
  assert.equal(posted[0].body.data.url, 'https://social.example/alice/status/99?id=7');

  // Video timestamp extraction (<video currentTime=142>) + offline queue when API fails
  let failApi = true;
  const ctx2 = clipCtx({
    tabs: { get: async (id) => ({ id, title: 'Talk', url: 'https://video.example/watch?v=abc&si=track' }) },
    storage: { local: { get: async (k) => (typeof k === 'string' ? { [k]: store[k] } : { ...store }), set: async (o) => Object.assign(store, o), remove: async () => {} } },
    scripting: {
      executeScript: async ({ func, args }) => [{
        result: vm.runInNewContext(`(${func.toString()})`, {
          URL,
          location: { href: 'https://video.example/watch?v=abc&si=track' },
          window: { getSelection: () => ({ toString: () => '' }) },
          document: {
            title: 'Systems Talk',
            querySelector: (s) => s === 'video,audio' ? { currentTime: 142.8 } : s.includes('og:title') ? { getAttribute: () => 'Systems Talk' } : null,
            querySelectorAll: () => [],
          },
        })(...args),
      }],
    },
  }, async (_c, p, body) => { if (failApi) throw new Error('offline'); posted.push({ p, body }); return { id: 102 }; });
  const queued = await ctx2.saveIdeaClip(8, '');
  assert.equal(queued.queued, true);
  assert.equal(store.ideaClipQueue.length, 1);
  assert.equal(store.ideaClipQueue[0].data.media_time, '2:22');
  assert.equal(store.ideaClipQueue[0].data.url, 'https://video.example/watch?v=abc');
  failApi = false;
  await ctx2.flushIdeaQueue();
  assert.equal(store.ideaClipQueue.length, 0);
  assert.equal(posted.length, 2);
});

test('browser_type_password matches www and apex subdomains safely, rejects spoofs/sub-subdomains, and supports optional enter', async () => {
  const runPw = async (hostname, site, enter = false) => {
    let submitted = false, events = [];
    class FakeInput {
      constructor() { this.type = 'password'; this._v = ''; this.form = { requestSubmit: () => { submitted = true; } }; }
      get value() { return this._v; }
      set value(v) { this._v = v; }
      dispatchEvent(ev) { events.push(ev.type); return true; }
    }
    const input = new FakeInput();
    const h = workerCtx({
      scripting: {
        executeScript: async ({ func, args }) => [{
          result: vm.runInNewContext(`(${func.toString()})`, {
            URL,
            location: { protocol: 'https:', hostname },
            document: { querySelector: () => input },
            HTMLInputElement: FakeInput,
            Event: class { constructor(type) { this.type = type; } },
            InputEvent: class { constructor(type, opts) { this.type = type; this.data = opts?.data; } },
            KeyboardEvent: class { constructor(type) { this.type = type; this.defaultPrevented = false; } },
          })(...args),
        }],
      },
    }).RUN;
    const msg = await h.browser_type_password({ tab: 1, i: 3, site, password: 's3cr3t', enter });
    return { msg, value: input.value, submitted, events };
  };
  const ok1 = await runPw('accounts.google.com', 'google.com', true);
  assert.equal(ok1.value, 's3cr3t');
  assert.equal(ok1.submitted, true);
  assert.ok(ok1.events.includes('input') && ok1.events.includes('change'));
  assert.equal((await runPw('www.github.com', 'github.com')).value, 's3cr3t');
  await assert.rejects(() => runPw('evilgoogle.com', 'google.com'), /not on the requested login site/);
  await assert.rejects(() => runPw('bank.co.uk', 'co.uk'), /not on the requested login site/);
  await assert.rejects(() => runPw('evil.login.example.com', 'login.example.com'), /not on the requested login site/);
  await assert.rejects(() => runPw('example.com', 'login.example.com'), /not on the requested login site/);
});

test('popup task cards support compact and older server responses', async () => {
  const workSource = code('popup.js').match(/async function work\(c\)[\s\S]*?\n}/)[0];
  const elements = {
    work: { replaceChildren(...rows) { this.rows = rows; } },
    workBox: {},
  };
  const calls = [];
  const cards = new Map([
    [1, { task: { id: 1, title: 'Compact', status: 'working' }, latest: 'a'.repeat(239) + '🐝!' }],
    [2, { task: { id: 2, title: 'Legacy' }, log: [
      { who: 'agent', text: 'old' }, { who: 'done', text: 'latest visible' },
      { who: 'tool-item', text: 'not visible' },
    ] }],
    [3, { task: null, log: [] }],
    [5, { task: { id: 5, title: 'Empty' }, latest: null }],
  ]);
  const work = vm.runInNewContext(workSource + '\nwork', {
    $: (id) => elements[id],
    chrome: { storage: { local: { get: async () => ({ last: [1, 2, 3, 4, 5] }) } } },
    api: async (_, path) => {
      calls.push(path);
      const id = Number(path.match(/\/([^/]+)\?view=popup$/)?.[1]);
      if (!cards.has(id)) throw new Error('Missing task');
      return cards.get(id);
    },
    document: { createElement: (tag) => ({ tag, children: [], append(child) { this.children.push(child); } }) },
  });
  await work({});
  assert.deepEqual(calls, [1, 2, 3, 4, 5].map((id) => `/api/tasks/${id}?view=popup`));
  const [compact, legacy, empty] = elements.work.rows;
  assert.equal(elements.work.rows.length, 3);
  assert.equal(compact.children[0].className, 'spin');
  assert.equal(compact.children[1].children[0].textContent, 'a'.repeat(239) + '🐝');
  assert.equal(legacy.children[0].children[0].textContent, 'latest visible');
  assert.equal(empty.children[0].children.length, 0);
  assert.equal(elements.workBox.hidden, false);
});
