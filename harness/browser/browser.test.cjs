const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { test } = require('node:test');
const vm = require('node:vm');

const code = f => readFileSync(`${__dirname}/${f}`, 'utf8');
const hiveSrc = code('hive.js').replace(/^export /gm, '');
const hivePageFns = vm.runInNewContext(`${hiveSrc}\n({ HIVE_FAVICON_HREF, badgeAgentPage, unbadgeAgentPage })`, { URL, URLSearchParams, Response, AbortController, AbortSignal, setTimeout, clearTimeout, JSON, crypto, navigator: {}, chrome: { storage: { local: { get: async () => ({}), set: async () => {} } } } });
const stripEsm = (s) => s.replace(/^import\s[\s\S]*?from\s+['"][^'"]+['"];?$/gm, '').replace(/^import\s+['"][^'"]+['"];?$/gm, '').replace(/^export /gm, '');
const WORKER_FILES = ['upload_guard.js', 'agent_tabs.js', 'safari_isolation.js', 'agent_reaper.js', 'dom_actions.js', 'clipper.js', 'worker.js'];
const workerAll = () => WORKER_FILES.map((f) => code(f)).join('\n');
const workerSrc = ['upload_guard.js', 'agent_tabs.js', 'safari_isolation.js', 'agent_reaper.js', 'dom_actions.js', 'worker.js']
  .map((f) => stripEsm(code(f)))
  .join('\n')
  .split('async function run(c, call)')[0];
const clipSrc = stripEsm(code('clipper.js'));
const workerCtx = (chrome) => vm.runInNewContext(`${workerSrc}\n({ TOOLS, RUN })`, { chrome, setTimeout, clearTimeout, ...hivePageFns });
const clipCtx = (chrome, api) => vm.runInNewContext(`const inTab = async (tab, func, args = []) => (await chrome.scripting.executeScript({ target: { tabId: tab }, func, args }))[0]?.result;\nconst conf = async () => (await chrome.storage.local.get('hive')).hive;\n${clipSrc}\n({ clipPage, saveIdeaClip, flushIdeaQueue })`, { chrome, api, URL });
const handlers = (tabs, windows) => workerCtx({ tabs, windows }).RUN;
const plain = (v) => JSON.parse(JSON.stringify(v));

function hive({ fetch } = {}) {
  const stored = {};
  const lib = vm.runInNewContext(`${hiveSrc}\n({ LOCAL, api, directFetch, parseTicket, serverLabel, joinTicket, joinLocal, reconnectLocal, HIVE_FAVICON_HREF, badgeAgentPage, unbadgeAgentPage })`, {
    URL, URLSearchParams, Response, AbortController, AbortSignal, setTimeout, clearTimeout, JSON, crypto, fetch,
    navigator: { userAgent: 'Chrome', userAgentData: { brands: [{ brand: 'Google Chrome' }] } },
    chrome: {
      storage: { local: { get: async () => stored, set: async (o) => Object.assign(stored, o) } },
    },
  });
  return { lib, stored };
}

test('background screenshots never select or capture another tab or fullscreen Space', async () => {
  await assert.rejects(handlers({ get: async () => ({ active: false }) }).browser_screenshot({ tab: 12 }), /background/);
  await assert.rejects(
    handlers({ get: async () => ({ active: true, windowId: 7 }) }, { get: async () => ({ state: 'fullscreen', focused: false }) }).browser_screenshot({ tab: 12 }),
    /Space/,
  );
});

test('new agent tabs open in the background and prefer non-fullscreen windows', async () => {
  let updated = false;
  const h = handlers(
    {
      create: async (o) => { assert.equal(o.active, false); assert.equal(o.windowId, 2); return { id: 12 }; },
      get: async () => ({ id: 12, status: 'complete', active: false }),
      update: async (id, o) => { assert.equal(id, 12); assert.equal(o.active, false); updated = true; return { id: 12 }; },
    },
    { getAll: async () => [{ id: 1, state: 'fullscreen' }, { id: 2, state: 'normal' }] },
  );
  await h.browser_open({ tab: 0, url: 'https://example.com' });
  await h.browser_open({ tab: 12, url: 'https://example.com/2' });
  assert.equal(updated, true);
});

test('background browser_type, browser_type_password, and iframe runJs never steal OS focus', async () => {
  const src = workerAll();
  const pw = code('upload_guard.js').slice(code('upload_guard.js').indexOf('function typePasswordInPage'));
  assert.ok(!pw.includes('.focus('), 'browser_type_password must not call focus()');
  assert.ok(src.includes('w.focus = () => {}') && src.includes("querySelectorAll('iframe')"), 'runJs must suppress focus/dialogs in top window and iframes');
  assert.ok(src.includes('if (document.hasFocus()) el.scrollIntoView'), 'browser_click must skip scrollIntoView in background tabs');
  assert.ok(!/chrome\.windows\??\.update\b/.test(src), 'worker modules must never call windows.update');
  assert.ok(src.includes('shouldUseDedicatedAgentWindow()') && src.includes('chrome.windows.create({ url, focused: false })'), 'windows.create must be gated to dedicated background Safari windows with focused: false');
  assert.ok(!/tabs\.update\([^)]*active:\s*true/.test(src), 'worker modules must never activate tabs via tabs.update');
  const runType = async (focused) => {
    const events = [], execs = [], focusOpts = [];
    const el = {
      isContentEditable: true, textContent: 'old', get innerText() { return this.textContent; },
      matches: () => true,
      focus: (o) => { focusOpts.push(o); },
      dispatchEvent: (ev) => { events.push(ev.type); return true; },
    };
    const h = workerCtx({
      storage: { local: { get: async () => ({ hiveAgentTabs: [[1, { label: 'Agent' }]] }), set: async () => {} } },
      scripting: { executeScript: async ({ func, args }) => [{ result: vm.runInNewContext(`(${func.toString()})`, {
        document: {
          hasFocus: () => focused, querySelector: () => el,
          execCommand: (cmd, _ui, val) => { execs.push([cmd, val ?? null]); if (cmd === 'insertText') el.textContent = val; return true; },
        },
        Event: class { constructor(type) { this.type = type; } },
        InputEvent: class { constructor(type, opts) { this.type = type; this.data = opts?.data; } },
      })(...args) }] },
    }).RUN;
    const msg = await h.browser_type({ tab: 1, i: 2, text: 'hello bg', enter: false });
    return { msg, focusOpts, events, execs, text: el.textContent };
  };
  const bg = await runType(false);
  assert.deepEqual([bg.focusOpts.length, bg.text], [0, 'hello bg']);
  assert.ok(bg.events.includes('input') && bg.events.includes('change'));
  assert.match(bg.msg, /hello bg/);
  const fg = await runType(true);
  assert.deepEqual(plain(fg.focusOpts), [{ preventScroll: true }]);
  assert.equal(fg.text, 'hello bg');
  assert.deepEqual(plain(fg.execs), [['selectAll', null], ['insertText', 'hello bg']]);
});

test('HTTPS Edge pairing link pairs directly over fetch and saves canonical server URL', async () => {
  const calls = [];
  const edge = 'https://hive-edge.example.workers.dev';
  const fetch = async (url, init) => {
    calls.push([url, init.method, init.headers?.authorization, init.body]);
    const body = url.endsWith('/api/pair') ? '{"token":"edge-token"}' : '{"ok":true}';
    return new Response(body, { status: 200, headers: { 'content-type': 'application/json' } });
  };
  const { lib, stored } = hive({ fetch });
  assert.deepEqual({ ...lib.parseTicket(`${edge}#secret123456`) }, { server: edge, code: 'secret123456' });
  assert.deepEqual({ ...lib.parseTicket(`${edge}?code=abc123`) }, { server: edge, code: 'abc123' });
  assert.equal(lib.parseTicket(`hive://${'a'.repeat(64)}#code`), null);
  assert.equal(lib.serverLabel(edge), 'hive-edge.example.workers.dev');
  const c = await lib.joinTicket(`${edge}#secret123456`);
  assert.equal(c.server, edge);
  assert.equal(stored.hive.token, 'edge-token');
  assert.equal(calls.length, 1);
  assert.equal(calls[0][0], `${edge}/api/pair`);
  assert.equal(JSON.parse(calls[0][3]).code, 'secret123456');
  await lib.api(c, '/api/node/hello', {});
  assert.equal(calls.length, 2);
  assert.equal(calls[1][2], 'Bearer edge-token');
});

test('local Hive Server pairs directly on 127.0.0.1:8790', async () => {
  const direct = [];
  const fetch = async (url, init) => {
    direct.push([url, init.method, init.credentials]);
    const body = url.endsWith('/api/pair') ? '{"token":"local-token"}' : '{"ok":true}';
    return new Response(body, { status: 200, headers: { 'content-type': 'application/json' } });
  };
  const { lib, stored } = hive({ fetch });
  const c = await lib.joinLocal();
  assert.equal(c.server, 'http://127.0.0.1:8790');
  assert.equal(stored.hive.token, 'local-token');
  assert.equal(lib.serverLabel(lib.LOCAL), 'Local Hive');
  await lib.api(c, '/api/node/hello', {});
  assert.equal(direct.length, 3);
});

test('410 moved_to switches the extension to join the new Hive Server', async () => {
  const next = 'https://hive-next.example.workers.dev';
  const fetch = async () => new Response(
    JSON.stringify({ error: 'This Hive Server has moved.', moved_to: next }),
    { status: 410, headers: { 'content-type': 'application/json' } }
  );
  const { lib, stored } = hive({ fetch });
  await assert.rejects(() => lib.api({ server: 'http://127.0.0.1:8790', token: 'tok' }, '/api/node/next?id=b1'), /moved/);
  assert.equal(stored.joining, next);
});

test('reconnectLocal recovers local token rotation, rejects invalid links, and popup CSS prevents clipping', async () => {
  const { lib: lrec, stored: srec } = hive({
    fetch: async (u) => {
      if (u.endsWith('/health')) return new Response('{"ok":true}', { status: 200 });
      if (u.endsWith('/api/me')) return new Response('{"error":"unauthorized"}', { status: 401 });
      if (u.endsWith('/api/pair')) return new Response('{"token":"fresh-local-tok"}', { status: 200 });
      return new Response('{}', { status: 404 });
    },
  });
  const healed = await lrec.reconnectLocal({ server: lrec.LOCAL, token: 'stale-tok', id: 'b-1', name: 'Safari' });
  assert.deepEqual([healed?.server, healed?.token, srec.hive?.token], [lrec.LOCAL, 'fresh-local-tok', 'fresh-local-tok']);
  await assert.rejects(() => lrec.joinTicket('bad-link'), /Paste an https:\/\//);
  // A transient blip on a configured remote Edge server must NOT overwrite pairing with local :8790.
  const remoteUrl = 'https://edge.example.workers.dev';
  let localPairCalled = false;
  const { lib: lrem, stored: srem } = hive({
    fetch: async (u) => {
      if (u.startsWith(remoteUrl)) throw new Error('network down');
      if (u === `${lrem.LOCAL}/health`) return new Response('{"ok":true}', { status: 200 });
      if (u === `${lrem.LOCAL}/api/me`) return new Response('{"error":"unauthorized"}', { status: 401 });
      if (u === `${lrem.LOCAL}/api/pair`) { localPairCalled = true; return new Response('{"token":"wrong"}', { status: 200 }); }
      return new Response('{}', { status: 404 });
    },
  });
  const remRes = await lrem.reconnectLocal({ server: remoteUrl, token: 'edge-tok', id: 'b-2', name: 'Safari' });
  assert.deepEqual([remRes, localPairCalled, srem.hive], [null, false, undefined]);
  const html = code('popup.html'), pop = code('popup.js');
  assert.ok(/#pair\{[^}]*width:100%/.test(html) && /#ticketForm\{[^}]*display:flex[^}]*max-width:100%/.test(html) && /#join\{[^}]*flex:none[^}]*white-space:nowrap/.test(html));
  assert.ok(pop.includes('Run local Hive Server to connect automatically, or paste a pairing link from Hive → Settings.'));
  assert.ok(html.includes('id="workLabel"') && pop.includes('/api/state?view=popup') && pop.includes('Active agents'));
  assert.ok(html.includes('Meta extensions on') && html.includes('id="metaMods"') && html.includes('Agent rules on') && pop.includes('String(r.code || \'\').trim()'), 'Popup must separate Meta extensions from Agent rules');
  assert.ok(html.includes('--honey:#5b9bf8') && !html.includes('#f0b43a'), 'Popup must use obsidian blue tokens (no yellow accent)');
  assert.ok(html.includes('class="footer-acts"') && html.includes('class="footer-meta"'), 'Popup footer must separate host status from action buttons to prevent truncation');
  assert.ok(pop.includes('dashboardAuthHash') && pop.includes('openAuthedDashboard') && pop.includes('seenSessions'), 'Popup must pass #key token when opening dashboard and deduplicate active sessions');
});

test('browser_verify exposes schema, hooks console/network errors without mutating behavior, checks DOM, and captures screenshot', async () => {
  const listeners = {}, origCalls = [], dom = {
    h1: [{ innerText: '  Owner   Dashboard  ' }], '#save-btn': [{ textContent: 'Save changes' }],
    '.present-badge': [{ innerText: 'Live' }], 'input[type=password]': [{ type: 'password', value: 'super-secret-pw' }],
  };
  const pageConsole = { error: (...a) => { origCalls.push(a); return 'orig-ret'; } };
  const okRes = { ok: true, status: 200, url: 'https://app.example/ok' }, errRes = { ok: false, status: 500, statusText: 'Server Error', url: 'https://app.example/api/save' };
  const pageCtx = {
    window: { addEventListener: (ev, fn) => { (listeners[ev] ||= []).push(fn); } },
    document: { title: 'Dashboard', querySelectorAll: (sel) => { if (sel === '[[invalid') throw new SyntaxError('invalid selector'); return dom[sel] || []; } },
    location: { href: 'https://app.example/dash' }, console: pageConsole, setTimeout,
    fetch: async (url) => (url.endsWith('/ok') ? okRes : url.endsWith('/save') ? errRes : Promise.reject(new Error('ECONNREFUSED'))),
  };
  pageCtx.globalThis = pageCtx;
  const shot = 'data:image/jpeg;base64,/9j/verifyshot'; let execCalls = 0;
  const { TOOLS, RUN } = workerCtx({
    tabs: {
      query: async () => [{ id: 9, active: true, windowId: 3, title: 'Dashboard', url: 'https://app.example/dash' }],
      captureVisibleTab: async (wid, opts) => { assert.equal(wid, 3); assert.equal(opts.format, 'jpeg'); return shot; },
    },
    windows: { get: async () => ({ id: 3, state: 'normal', focused: true }) },
    scripting: { executeScript: async ({ target, world, func, args }) => { assert.equal(target.tabId, 9); assert.equal(world, 'MAIN'); execCalls += 1; return [{ result: await vm.runInNewContext(`(${func.toString()})`, pageCtx)(...args) }]; } },
  });
  const schema = TOOLS.find((t) => t.name === 'browser_verify');
  assert.ok(schema, 'browser_verify must be registered in TOOLS');
  assert.deepEqual(plain(schema.inputSchema.required), []);
  assert.ok(schema.inputSchema.properties.tab && schema.inputSchema.properties.checks && schema.inputSchema.properties.wait_ms);
  const first = await RUN.browser_verify({ wait_ms: 5, checks: [{ selector: 'h1', text: 'Owner Dashboard' }] });
  assert.deepEqual([first.url, first.title, first.screenshot, JSON.parse(first.text).screenshot], ['https://app.example/dash', 'Dashboard', shot, 'attached']);
  assert.deepEqual(plain(first.images), [shot]);
  assert.deepEqual(plain(first.dom_checks), [{ selector: 'h1', ok: true, detail: 'matched (Owner Dashboard)' }]);
  assert.equal(pageConsole.error('Boom', { code: 500 }, undefined), 'orig-ret');
  assert.deepEqual(origCalls, [['Boom', { code: 500 }, undefined]]);
  listeners.error[0]({ message: 'Uncaught ReferenceError: x', filename: 'app.js', lineno: 42 });
  listeners.error[0]({ target: { tagName: 'SCRIPT', src: 'https://app.example/bad.js' } });
  listeners.unhandledrejection[0]({ reason: new Error('Promise failed') });
  assert.equal(await pageCtx.fetch('https://app.example/ok'), okRes);
  assert.equal(await pageCtx.fetch('https://app.example/api/save', { method: 'POST' }), errRes);
  await assert.rejects(() => pageCtx.fetch('https://app.example/down'), /ECONNREFUSED/);
  const wrappedFetch = pageCtx.fetch;
  const second = await RUN.browser_verify({ checks: [{ selector: 'h1', text: 'Owner Dashboard' }, { selector: 'h1', text: 'Missing' }, { selector: '#save-btn' }, { selector: '.missing' }, { selector: '.error-banner', exists: false }, { selector: '.present-badge', exists: false }, { selector: 'input[type=password]' }, { selector: '[[invalid' }] });
  assert.equal(execCalls, 2); assert.equal(pageCtx.fetch, wrappedFetch, 'hook attachment must be idempotent');
  assert.deepEqual(plain(second.console_errors).map((e) => e.type), ['console.error', 'error', 'unhandledrejection']);
  assert.ok(second.console_errors[0].message.includes('Boom {"code":500} undefined'));
  assert.equal(second.console_errors[1].source, 'app.js:42');
  assert.equal(second.failed_requests.length, 3); assert.equal(second.failed_requests[0].url, 'https://app.example/bad.js');
  assert.deepEqual(plain(second.failed_requests[1]), { url: 'https://app.example/api/save', method: 'POST', status: 500, statusText: 'Server Error' });
  assert.equal(second.failed_requests[2].status, 0);
  assert.deepEqual(plain(second.dom_checks).map((c) => [c.selector, c.ok]), [['h1', true], ['h1', false], ['#save-btn', true], ['.missing', false], ['.error-banner', true], ['.present-badge', false], ['input[type=password]', true], ['[[invalid', false]]);
  assert.ok(!second.dom_checks[6].detail.includes('super-secret-pw'), 'must never leak password field value');
});

test('browser_verify inspects a specified background tab without switching focus or capturing a screenshot', async () => {
  let captured = false;
  const pageCtx = { window: { addEventListener: () => {} }, document: { title: 'BG Tab', querySelectorAll: () => [] }, location: { href: 'https://bg.example' }, setTimeout };
  pageCtx.globalThis = pageCtx;
  const res = await workerCtx({
    tabs: { get: async (id) => ({ id, active: false, windowId: 1, title: 'BG Tab', url: 'https://bg.example' }), captureVisibleTab: async () => { captured = true; return 'data:image/jpeg;base64,x'; } },
    scripting: { executeScript: async ({ func, args }) => [{ result: await vm.runInNewContext(`(${func.toString()})`, pageCtx)(...args) }] },
  }).RUN.browser_verify({ tab: 42, checks: [{ selector: '.ok' }] });
  assert.deepEqual([captured, res.screenshot, res.images], [false, null, undefined]);
  assert.deepEqual(plain(res.dom_checks), [{ selector: '.ok', ok: false, detail: 'not found' }]);
});

test('clipPage & saveIdeaClip generalize across feeds, video timestamps, selections, offline queue, and have zero site hardcoding', async () => {
  const src = workerAll() + code('popup.js');
  for (const forbidden of ['x.com', 'twitter.com', 'youtube.com', 'youtu.be', 'reddit.com', 'tiktok.com', 'instagram.com', 'tweetText', 'ytd-']) {
    assert.ok(!src.toLowerCase().includes(forbidden.toLowerCase()), `clipper must never hardcode platform identifier: ${forbidden}`);
  }
  const timeAnchor = { href: 'https://social.example/alice/status/99?utm_source=share&fbclid=1&id=7#frag' };
  const article = {
    tagName: 'ARTICLE', innerText: 'Agents need formal proofs, not markdown bloat.',
    closest: (sel) => (sel.includes('article') ? article : null),
    querySelector: (sel) => sel === 'time' ? { closest: () => timeAnchor } : sel.includes('author') ? { textContent: '@alice' } : null,
    cloneNode: () => ({ innerText: 'Agents need formal proofs, not markdown bloat.', querySelectorAll: () => [] }),
  };
  const posted = [], store = { hive: { server: 'http://127.0.0.1:8790', token: 'tok', id: 'b1', name: 'Chrome' } };
  const storageApi = { local: { get: async (k) => (typeof k === 'string' ? { [k]: store[k] } : { ...store }), set: async (o) => Object.assign(store, o), remove: async () => {} } };
  const ctx = clipCtx({
    tabs: { get: async (id) => ({ id, title: 'Feed', url: 'https://social.example/home' }) }, storage: storageApi,
    scripting: { executeScript: async ({ func, args }) => [{ result: vm.runInNewContext(`(${func.toString()})`, { URL, location: { href: 'https://social.example/home' }, window: { getSelection: () => ({ toString: () => '' }) }, document: { title: 'Feed', querySelector: (s) => (s.includes('article') ? article : null), querySelectorAll: (s) => (s === ':hover' ? [{ closest: () => article }] : []) } })(...args) }] },
  }, async (_c, p, body) => { posted.push({ p, body }); return { id: 101 }; });
  const saved = await ctx.saveIdeaClip(7, '');
  assert.deepEqual([saved.id, posted[0].p, posted[0].body.kind, posted[0].body.data.clip_kind, posted[0].body.data.author, posted[0].body.data.url], [101, '/api/objects', 'note', 'post', '@alice', 'https://social.example/alice/status/99?id=7']);
  let failApi = true;
  const ctx2 = clipCtx({
    tabs: { get: async (id) => ({ id, title: 'Talk', url: 'https://video.example/watch?v=abc&si=track' }) }, storage: storageApi,
    scripting: { executeScript: async ({ func, args }) => [{ result: vm.runInNewContext(`(${func.toString()})`, { URL, location: { href: 'https://video.example/watch?v=abc&si=track' }, window: { getSelection: () => ({ toString: () => '' }) }, document: { title: 'Systems Talk', querySelector: (s) => s === 'video,audio' ? { currentTime: 142.8 } : s.includes('og:title') ? { getAttribute: () => 'Systems Talk' } : null, querySelectorAll: () => [] } })(...args) }] },
  }, async (_c, p, body) => { if (failApi) throw new Error('offline'); posted.push({ p, body }); return { id: 102 }; });
  const queued = await ctx2.saveIdeaClip(8, '');
  assert.deepEqual([queued.queued, store.ideaClipQueue.length, store.ideaClipQueue[0].data.media_time, store.ideaClipQueue[0].data.url], [true, 1, '2:22', 'https://video.example/watch?v=abc']);
  failApi = false; await ctx2.flushIdeaQueue();
  assert.deepEqual([store.ideaClipQueue.length, posted.length], [0, 2]);
});

test('browser_type_password matches www and apex subdomains safely, rejects spoofs/sub-subdomains, and supports optional enter', async () => {
  const runPw = async (hostname, site, enter = false) => {
    let submitted = false, events = [];
    class FakeInput {
      constructor() { this.type = 'password'; this._v = ''; this.form = { requestSubmit: () => { submitted = true; } }; }
      get value() { return this._v; } set value(v) { this._v = v; }
      dispatchEvent(ev) { events.push(ev.type); return true; }
    }
    const input = new FakeInput();
    const h = workerCtx({
      storage: { local: { get: async () => ({ hiveAgentTabs: [[1, { label: 'Agent' }]] }), set: async () => {} } },
      scripting: {
      executeScript: async ({ func, args }) => {
        try { return [{ result: vm.runInNewContext(`(${func.toString()})`, { URL, location: { protocol: 'https:', hostname }, document: { querySelector: () => input }, HTMLInputElement: FakeInput, Event: class { constructor(type) { this.type = type; } }, InputEvent: class { constructor(type, opts) { this.type = type; this.data = opts?.data; } }, KeyboardEvent: class { constructor(type) { this.type = type; this.defaultPrevented = false; } } })(...args) }]; }
        catch { return [{ result: null }]; } // Chrome & Safari swallow uncaught exceptions inside executeScript as result: null
      },
    },
    }).RUN;
    const msg = await h.browser_type_password({ tab: 1, i: 3, site, password: 's3cr3t', enter });
    return { msg, value: input.value, submitted, events };
  };
  const ok1 = await runPw('accounts.google.com', 'google.com', true);
  assert.equal(ok1.msg, 'Filled the saved password.');
  assert.equal(ok1.value, 's3cr3t'); assert.equal(ok1.submitted, true); assert.ok(ok1.events.includes('input') && ok1.events.includes('change'));
  assert.equal((await runPw('www.github.com', 'github.com')).value, 's3cr3t');
  for (const [host, site] of [['evilgoogle.com', 'google.com'], ['bank.co.uk', 'co.uk'], ['evil.login.example.com', 'login.example.com'], ['example.com', 'login.example.com'], ['other.example', 'social.example'], ['news.portal.example', 'account.portal.example']]) {
    await assert.rejects(() => runPw(host, site), (err) => /Refused to type saved password for .* on tab host .*: host mismatch/.test(err.message) && err.message.includes(host) && err.message.includes(site) && /not on the requested login site/.test(err.message));
  }
  const hNull = workerCtx({
    storage: { local: { get: async () => ({ hiveAgentTabs: [[1, { label: 'Agent' }]] }), set: async () => {} } },
    scripting: { executeScript: async () => [{ result: null }] },
  }).RUN;
  await assert.rejects(() => hNull.browser_type_password({ tab: 1, i: 3, site: 'social.example', password: 's3cr3t', enter: false }), /Refused to type saved password for social\.example: browser script returned no result/);
});

test('popup composer embeds Image 1 chips inline in #text and persists/restores drafts safely across close, failure, and in-flight typing', async () => {
  const html = code('popup.html'), popSrc = code('popup.js');
  assert.ok(html.includes('id="text" contenteditable="true"') && !html.includes('id="attachments"'), 'popup #text must be inline contenteditable without a separate attachment strip above it');
  const helpersSrc = popSrc.replace(/^import .*$/gm, '').split('async function healthy(')[0];
  const makeNode = (tag, nodeType = 1, text = '') => {
    const attrs = {}, listeners = {};
    return {
      tagName: String(tag || '').toUpperCase(), nodeType, nodeValue: text, className: '', dataset: {}, childNodes: [], parentNode: null,
      setAttribute(k, v) { attrs[k] = String(v); if (k === 'data-att-id') this.dataset.attId = String(v); },
      getAttribute(k) { return attrs[k] ?? null; },
      append(...kids) { for (const k of kids) { k.parentNode = this; this.childNodes.push(k); } },
      replaceChildren(...kids) { this.childNodes = []; this.append(...kids); },
      remove() { if (this.parentNode) this.parentNode.childNodes = this.parentNode.childNodes.filter(x => x !== this); this.parentNode = null; },
      addEventListener(ev, fn) { (listeners[ev] ||= []).push(fn); },
      dispatch(ev, arg = {}) { for (const fn of listeners[ev] || []) fn(arg); },
      contains(x) { return x === this || this.childNodes.some(c => c.contains?.(x)); },
      querySelectorAll(sel) {
        const out = [], m = sel.match(/^\[data-att-id="([^"]+)"\]$/);
        const match = (el) => el.nodeType === 1 && (sel === '[data-att-id]' ? el.getAttribute('data-att-id') != null : sel === '.attachment-img[data-att-id]' ? el.className.includes('attachment-img') && el.getAttribute('data-att-id') != null : sel === '.att-open' ? el.className.includes('att-open') : m ? el.getAttribute('data-att-id') === m[1] : false);
        const walk = (el) => { for (const c of el.childNodes || []) { if (match(c)) out.push(c); walk(c); } }; walk(this); return out;
      },
      querySelector(sel) { return this.querySelectorAll(sel)[0] || null; },
    };
  };
  const stored = {}, storage = {
    get: async (keys) => { const out = {}; for (const k of (Array.isArray(keys) ? keys : [keys])) if (k in stored) out[k] = stored[k]; return out; },
    set: async (obj) => { Object.assign(stored, obj); },
    remove: async (keys) => { for (const k of (Array.isArray(keys) ? keys : [keys])) delete stored[k]; },
  }, winEv = {}, docEv = {};
  const mount = () => {
    const editor = makeNode('div'), root = makeNode('body'), picker = {}, previews = [];
    const doc = { visibilityState: 'visible', createElement: (t) => makeNode(t, 1), createTextNode: (t) => makeNode('#text', 3, t), addEventListener: (ev, fn) => { (docEv[ev] ||= []).push(fn); } };
    const ctx = vm.runInNewContext(`const MAX_ATTACHMENT = 25 * 1024 * 1024;\n${helpersSrc}\n({ readComposerText, inlineComposer })`, {
      document: doc, window: { addEventListener: (ev, fn) => { (winEv[ev] ||= []).push(fn); } },
      URL: { createObjectURL: (f) => `blob:${f.name}`, revokeObjectURL() {} }, File,
      fetch: async (url) => ({ blob: async () => new Blob([Buffer.from(url.split(',')[1] || '', 'base64')], { type: 'image/png' }) }),
      FileReader: class { async readAsDataURL(f) { this.result = 'data:image/png;base64,' + Buffer.from(await f.arrayBuffer()).toString('base64'); this.onload(); } },
    });
    return { comp: ctx.inlineComposer({ root, editor, picker, storage, upload: async (name) => ({ path: `/files/${name}` }), error: () => {}, onPreview: (src, name) => previews.push([src, name]) }), editor, picker, doc, previews };
  };
  const p1 = mount(); p1.picker.files = [new File(['png1'], 'shot1.png', { type: 'image/png' })]; p1.picker.onchange();
  await new Promise(r => setTimeout(r, 20));
  const chips1 = p1.editor.querySelectorAll('.attachment-img[data-att-id]');
  assert.equal(chips1.length, 1); assert.equal(chips1[0].querySelector('.att-open').textContent, 'Image 1');
  chips1[0].querySelector('.att-open').onclick({}); assert.deepEqual(p1.previews, [['blob:shot1.png', 'shot1.png']]);
  p1.editor.append(makeNode('#text', 3, 'fix youtube sidebar')); p1.editor.dispatch('input');
  for (const fn of winEv.pagehide || []) fn(); p1.doc.visibilityState = 'hidden'; for (const fn of docEv.visibilitychange || []) fn();
  assert.deepEqual([stored.popupDraft, stored.popupDraftFiles?.length], [' fix youtube sidebar', 1]);
  const p2 = mount(); await p2.comp.restoreDraft();
  assert.deepEqual([p2.comp.readText().trim(), p2.editor.querySelectorAll('.attachment-img[data-att-id]').length], ['fix youtube sidebar', 1]);
  const snapFail = p2.comp.snapshot(), draftFail = p2.comp.readText(); assert.equal(snapFail.length, 1);
  p2.editor.append(makeNode('#text', 3, ' + also dark mode')); p2.editor.dispatch('input');
  p2.comp.clearSent(snapFail, draftFail);
  assert.equal(p2.comp.readText().trim(), 'fix youtube sidebar + also dark mode');
  assert.equal(p2.editor.querySelectorAll('[data-att-id]').length, 0);
  assert.equal(stored.popupDraftFiles, undefined); assert.ok(stored.popupDraft.includes('also dark mode'));
  const draftOk = p2.comp.readText(); p2.comp.clearSent([], draftOk);
  assert.deepEqual([p2.comp.readText(), stored.popupDraft], ['', undefined]);
});

function makeAgentTabHarness({ initialLocal = {}, hasSession = true, api, nativeTabGroups = false, windows, runtimeOrigin = '', navigator: nav = undefined, executeScriptImpl = null, markTimeoutMs = null } = {}) {
  const guardFns = vm.runInNewContext(`${stripEsm(code('upload_guard.js'))}\n({ isLocalhostUrl, checkBrowserJsUploadGuard, clickElementInPage, typePasswordInPage })`, {});
  let src = ['agent_tabs.js', 'safari_isolation.js', 'agent_reaper.js', 'dom_actions.js']
    .map((f) => stripEsm(code(f)))
    .join('\n');
  src = src.slice(src.indexOf('const agentTabs = new Map();'));
  const runIdx = src.indexOf('const RUN = {');
  src = src.slice(0, src.indexOf('const sleep =')) + src.slice(runIdx);
  if (markTimeoutMs != null) src = src.replace('MARK_TIMEOUT_MS = 4_000', `MARK_TIMEOUT_MS = ${markTimeoutMs}`);
  const start = 0, end = src.length;
  assert.ok(start >= 0 && end > start);
  const tabs = new Map([
    [101, { id: 101, windowId: 1, active: true, status: 'complete', title: 'YouTube Video', url: 'https://www.youtube.com/watch?v=abc' }],
    [102, { id: 102, windowId: 1, active: false, status: 'complete', title: 'Owner Background Tab', url: 'https://docs.example.com' }],
  ]);
  const windowsMap = new Map(windows || [[1, { id: 1, state: 'normal', focused: true }]]);
  const groups = new Map();
  let nextId = 200, nextWinId = 50, nextGroupId = 70;
  const tabCreated = [], updated = [], removed = [], moved = [], groupCalls = [], groupUpdates = [], ungroupCalls = [], winCreated = [], winUpdated = [], winRemoved = [];
  const badges = [], badgeColors = [], scriptCalls = [], cssCalls = [], listeners = {};
  const sessionStore = {}, localStore = { ...initialLocal };
  const storage = { local: { get: async (k) => ({ [k]: localStore[k] }), set: async (o) => Object.assign(localStore, o) } };
  if (hasSession) storage.session = { get: async (k) => ({ [k]: sessionStore[k] }), set: async (o) => Object.assign(sessionStore, o) };
  const windowsApi = {
    getAll: async () => [...windowsMap.values()],
    get: async (id) => { const w = windowsMap.get(id); if (!w) throw new Error('missing window'); return w; },
    create: async (opts) => {
      winCreated.push({ ...opts }); const wid = nextWinId++, w = { id: wid, state: 'normal', focused: !!opts?.focused, tabs: [] };
      if (opts?.url) { const t = { id: nextId++, windowId: wid, active: true, status: 'complete', title: 'Agent Page', url: opts.url }; tabs.set(t.id, t); w.tabs.push(t); }
      windowsMap.set(wid, w); return w;
    },
    update: async (id, patch) => { winUpdated.push([id, patch]); return windowsMap.get(id); },
    remove: async (id) => { winRemoved.push(id); windowsMap.delete(id); },
    onRemoved: { addListener: (fn) => { listeners.winRemoved = fn; } },
  };
  const tabsApi = {
    onRemoved: { addListener: (fn) => { listeners.removed = fn; } }, onCreated: { addListener: (fn) => { listeners.created = fn; } }, onUpdated: { addListener: (fn) => { listeners.updated = fn; } },
    query: async (q = {}) => [...tabs.values()].filter((t) => q.windowId == null || t.windowId === q.windowId),
    get: async (id) => { const t = tabs.get(id); if (!t) throw new Error('missing'); return t; },
    create: async (opts) => { tabCreated.push({ ...opts }); const t = { id: nextId++, windowId: opts.windowId ?? 1, active: !!opts.active, status: 'complete', title: 'Agent Page', url: opts.url }; tabs.set(t.id, t); return t; },
    update: async (id, patch) => { updated.push([id, patch]); return Object.assign(tabs.get(id), patch); },
    move: async (id, opts) => { moved.push([id, opts]); const t = tabs.get(id); if (t && opts.windowId != null) t.windowId = opts.windowId; return t; },
    remove: async (id) => { removed.push(id); tabs.delete(id); },
  };
  let tabGroupsApi;
  if (nativeTabGroups) {
    tabsApi.group = async ({ groupId, tabIds }) => {
      groupCalls.push({ groupId, tabIds: [...tabIds] }); let gid = groupId;
      if (gid != null) { if (!groups.has(gid)) throw new Error('missing group'); }
      else { gid = nextGroupId++; groups.set(gid, { id: gid, windowId: tabs.get(tabIds[0])?.windowId ?? 1, title: '', color: 'grey', collapsed: false }); }
      for (const tid of tabIds) { const t = tabs.get(tid); if (t) t.groupId = gid; }
      return gid;
    };
    tabsApi.ungroup = async (tabIds) => { const ids = Array.isArray(tabIds) ? tabIds : [tabIds]; ungroupCalls.push(ids); for (const tid of ids) { const t = tabs.get(tid); if (t) t.groupId = -1; } };
    tabGroupsApi = {
      query: async (q = {}) => [...groups.values()].filter((g) => (q.windowId == null || g.windowId === q.windowId) && (q.title == null || g.title === q.title)),
      update: async (gid, patch) => { groupUpdates.push([gid, patch]); const g = groups.get(gid); if (!g) throw new Error('missing group'); return Object.assign(g, patch); },
      onRemoved: { addListener: (fn) => { listeners.groupRemoved = fn; } },
    };
  }
  const inTabCalls = [], runJsCalls = [];
  const ctx = vm.runInNewContext(
    `${src.slice(start, end)}\n({ RUN, agentTabs, hiveGroupIds, getHiveAgentWindowId: () => hiveAgentWindowId, badgeAgentPage, unbadgeAgentPage, HIVE_FAVICON_HREF, isHiveFaviconUrl, isSafariBrowser, isIosBrowser, shouldUseDedicatedAgentWindow, markAgentTab, rebadgeActiveAgentTabs, detectOrphanedAgentTabs, ensureHiveTabGroup, moveAdjacentToAgentTabs, releaseAgentTab, takeoverAgentTab, closeAgentTabByUser, closeAllAgentTabs, reapAgentTabs, loadAgentTabs, syncAgentTabs, boundedAgentTabEntries, IDLE_TAB_TTL_MS, REAP_GRACE_MS, AGENT_TAB_STORE_TTL_MS, MAX_STORED_AGENT_TABS, MAX_STORED_URL_LEN })`,
    {
      api, setTimeout, clearTimeout, ...hivePageFns, ...guardFns, ...(nav ? { navigator: nav } : {}),
      chrome: {
        action: { setBadgeText: async (o) => { badges.push(o.text); }, setBadgeBackgroundColor: async (o) => { badgeColors.push(o.color); } },
        ...(runtimeOrigin ? { runtime: { getURL: (p) => `${runtimeOrigin}/${p}` } } : {}),
        storage, windows: windowsApi, tabs: tabsApi, ...(tabGroupsApi ? { tabGroups: tabGroupsApi } : {}),
        scripting: { insertCSS: async (opts) => { cssCalls.push(opts); }, executeScript: async (opts) => { scriptCalls.push(opts); return executeScriptImpl ? executeScriptImpl(opts) : [{ result: 'ok' }]; } },
      },
      loaded: async (id) => tabs.get(id), verifyInPage: () => {},
      inTab: async (tab, ...rest) => { inTabCalls.push([tab, rest.length]); return 'ok'; },
      runJs: async (tab, codeStr) => { runJsCalls.push([tab, codeStr]); return 'ok'; },
      captureVisible: async () => null,
    },
  );
  return { ctx, tabs, windowsMap, groups, tabCreated, updated, removed, moved, groupCalls, groupUpdates, ungroupCalls, winCreated, winUpdated, winRemoved, badges, badgeColors, scriptCalls, cssCalls, inTabCalls, runJsCalls, listeners, sessionStore, localStore };
}

test('browser_open never hijacks owner active/unowned tabs, uses obsidian blue badges (zero yellow), and browser_close protects owner tabs', async () => {
  const workerCode = workerAll();
  assert.ok(!/#(?:d99a26|f0b43a)|rgba\(240,\s*180,\s*58|color:\s*['"]yellow['"]/i.test(workerCode), 'worker.js must use #5b9bf8 obsidian blue with zero yellow accents');
  const { ctx, tabs, updated, removed, badges, badgeColors, scriptCalls, localStore } = makeAgentTabHarness();
  const out1 = await ctx.RUN.browser_open({ url: 'https://www.youtube.com/playlist?list=WL', tab: 101, _owner_label: 'Index My Life' });
  assert.match(out1, /^Tab 200:/); assert.equal(tabs.get(101).url, 'https://www.youtube.com/watch?v=abc');
  assert.equal(updated.length, 0); assert.equal(ctx.agentTabs.get(200).label, 'Index My Life'); assert.equal(ctx.agentTabs.get(200).takenOver, false);
  assert.ok(badges.includes('1') && badgeColors.every((c) => c === '#5b9bf8'));
  assert.ok(scriptCalls.some((c) => c.target?.tabId === 200 && c.args?.[0] === 'Index My Life'));
  assert.ok(localStore.hiveAgentTabs?.some(([id]) => id === 200), 'agentTabs must persist to local storage for Safari wakes');
  const out2 = await ctx.RUN.browser_open({ url: 'https://example.org', tab: 102, _owner_label: 'Grant Scout' });
  assert.match(out2, /^Tab 201:/); assert.equal(tabs.get(102).url, 'https://docs.example.com'); assert.ok(badges.includes('2'));
  const tabList = await ctx.RUN.browser_tabs();
  assert.match(tabList, /200 \[Hive agent: Index My Life\]:/); assert.match(tabList, /201 \[Hive agent: Grant Scout\]:/);
  assert.match(tabList, /101 \(front\) \[owner tab — open a new tab with browser_open\(tab=0\)\]:/);
  assert.match(tabList, /102 \[owner tab — open a new tab with browser_open\(tab=0\)\]:/);
  assert.doesNotMatch(tabList, /101.*Hive agent/);
  const out3 = await ctx.RUN.browser_open({ url: 'https://www.youtube.com/feed/subscriptions', tab: 200, _owner_label: 'Index My Life' });
  assert.match(out3, /^Tab 200:/); assert.equal(updated.length, 1); assert.deepEqual([updated[0][0], updated[0][1].active], [200, false]);
  await assert.rejects(() => ctx.RUN.browser_close({ tab: 101 }), /Refused to run browser_close on tab 101/);
  await assert.rejects(() => ctx.RUN.browser_close({ tab: 102 }), /Refused to run browser_close on tab 102/);
  assert.equal(await ctx.RUN.browser_close({ tab: 200 }), 'Closed.');
  assert.deepEqual(removed, [200]); assert.equal(badges[badges.length - 1], '1');
  assert.doesNotMatch(code('popup.html'), /Save to Ideas|Idea Space/);
  assert.doesNotMatch(code('popup.js'), /Sent to Orchestrator|Hive → Devices|Saving to Ideas/);
  assert.doesNotMatch(workerCode, /Save to Hive Ideas/); assert.doesNotMatch(code('manifest.json'), /Save to Hive Ideas/); assert.doesNotMatch(code('hive.js'), /Hive → Devices/);
});

test('SPA title/favicon MutationObserver resists YouTube/X-style overwrites consistently (grouped & ungrouped), renders viewport border, and cleans up on Take over', async () => {
  const { ctx } = makeAgentTabHarness();
  assert.ok(!/#(?:d99a26|f0b43a)|rgba\(240,\s*180,\s*58|color:\s*['"]yellow['"]/i.test(code('hive.js')), 'hive.js must use #5b9bf8 obsidian blue with zero yellow accents');
  const makePageDom = (title) => {
    const makeEl = (tag) => {
      const attrs = {};
      return {
        tagName: String(tag).toUpperCase(), id: '', className: '', textContent: '', childNodes: [], parentNode: null,
        setAttribute(k, v) { attrs[k] = String(v); if (k === 'id') this.id = String(v); },
        getAttribute(k) { return attrs[k] ?? null; },
        removeAttribute(k) { delete attrs[k]; },
        append(...kids) { for (const k of kids) { k.parentNode = this; this.childNodes.push(k); } },
        remove() { if (this.parentNode) this.parentNode.childNodes = this.parentNode.childNodes.filter((x) => x !== this); this.parentNode = null; },
        querySelector(sel) {
          const cls = sel.startsWith('.') ? sel.slice(1) : null;
          const find = (n) => { for (const c of n.childNodes || []) { if (cls && c.className === cls) return c; const r = find(c); if (r) return r; } return null; };
          return find(this);
        },
      };
    };
    const head = makeEl('head'), root = makeEl('html'), origIcon = makeEl('link'), appleIcon = makeEl('link');
    origIcon.setAttribute('rel', 'icon'); origIcon.setAttribute('href', 'https://video.example/orig.ico');
    appleIcon.setAttribute('rel', 'apple-touch-icon'); appleIcon.setAttribute('href', 'https://video.example/touch.png');
    head.append(origIcon, appleIcon); root.append(head);
    const allNodes = (n, out = []) => { for (const c of n.childNodes || []) { out.push(c); allNodes(c, out); } return out; };
    const doc = {
      title, head, documentElement: root,
      createElement: (t) => makeEl(t),
      getElementById: (id) => allNodes(root).find((n) => n.id === id) || null,
      querySelector: () => null,
      querySelectorAll: (sel) => allNodes(root).filter((n) => {
        if (sel.includes('data-hive-orig-rel')) return n.tagName === 'LINK' && n.getAttribute('data-hive-orig-rel') != null;
        if (sel.includes('link[rel~="icon"]')) return n.tagName === 'LINK' && /icon/i.test(n.getAttribute('rel') || '');
        return false;
      }),
    };
    return { doc, head, origIcon, appleIcon, makeEl };
  };
  // 1. Ungrouped (Safari) YouTube/X SPA simulation: blue-hexagon favicon + ● prefix + viewport border frame + pill + idempotent MutationObserver.
  const { doc, head, origIcon, appleIcon, makeEl } = makePageDom('Playlists - YouTube');
  const sent = []; let obsCb = null, obsDisconnected = false, obsTarget = null, obsCount = 0, takeRecordsCalls = 0;
  class FakeObserver {
    constructor(cb) { obsCb = cb; obsCount++; }
    observe(t) { obsTarget = t; }
    takeRecords() { takeRecordsCalls++; return []; }
    disconnect() { obsDisconnected = true; }
  }
  const win = {};
  vm.runInNewContext(`(${ctx.badgeAgentPage.toString()})('Safari Sweep', 200, false)`, {
    window: win, document: doc, MutationObserver: FakeObserver, setTimeout, clearTimeout,
    chrome: { runtime: { sendMessage: async (m) => { sent.push(m); } } },
  });
  // Re-running badgeAgentPage is idempotent (must not spawn duplicate MutationObservers).
  vm.runInNewContext(`(${ctx.badgeAgentPage.toString()})('Safari Sweep', 200, false)`, {
    window: win, document: doc, MutationObserver: FakeObserver, setTimeout, clearTimeout,
    chrome: { runtime: { sendMessage: async (m) => { sent.push(m); } } },
  });
  assert.equal(obsCount, 1, 'MutationObserver installation must be idempotent');
  assert.equal(doc.title, '● Playlists - YouTube'); assert.ok(!doc.title.includes('[Hive]')); assert.equal(obsTarget, head);
  assert.equal(origIcon.getAttribute('rel'), 'hive-orig-icon');
  assert.equal(appleIcon.getAttribute('rel'), 'hive-orig-icon');
  const hiveFav = doc.getElementById('__hive_agent_favicon');
  assert.ok(hiveFav && hiveFav.getAttribute('href') === ctx.HIVE_FAVICON_HREF, 'must inject consistent blue-hexagon SVG Hive favicon');
  const frame = doc.getElementById('__hive_agent_viewport_frame'), topBar = doc.getElementById('__hive_agent_top_bar'), pill = doc.getElementById('__hive_agent_tab_badge');
  assert.ok(frame && frame.getAttribute('style').includes('inset:0') && frame.getAttribute('style').includes('rgba(91,155,248,0.72)') && frame.getAttribute('style').includes('z-index:2147483646'));
  assert.ok(topBar && topBar.getAttribute('style').includes('height:2px') && topBar.getAttribute('style').includes('#5b9bf8'));
  assert.ok(pill && pill.getAttribute('style').includes('rgba(17,19,23,.94)') && !pill.getAttribute('style').includes('f0b43a'));
  assert.equal(pill.querySelector('.__hive_lbl').textContent, 'Hive: Safari Sweep');
  // Simulate YouTube/X SPA overwriting title, mutating existing icon rel, and injecting a new shortcut icon.
  doc.title = 'History / X';
  origIcon.setAttribute('rel', 'icon');
  const spaIcon = makeEl('link'); spaIcon.setAttribute('rel', 'shortcut icon'); spaIcon.setAttribute('href', '/x-unread.ico'); head.append(spaIcon);
  obsCb([{ target: spaIcon, addedNodes: [spaIcon], removedNodes: [] }]);
  assert.equal(doc.title, '● History / X');
  assert.equal(origIcon.getAttribute('rel'), 'hive-orig-icon');
  assert.equal(spaIcon.getAttribute('rel'), 'hive-orig-icon');
  assert.equal(doc.getElementById('__hive_agent_favicon').getAttribute('rel'), 'icon');
  assert.equal(head.childNodes[head.childNodes.length - 1].id, '__hive_agent_favicon', 'Hive favicon moves to end of <head> after neutralizing SPA icons');
  assert.ok(takeRecordsCalls >= 2, 'apply() must drain self-mutations via takeRecords() to prevent loops');
  // Close button messages worker; Take over strips viewport frame, pill, bar, favicon, disconnects observer, restores title & icons, and stops restoring on further SPA mutations.
  pill.querySelector('.__hive_close').onclick(); assert.deepEqual(plain(sent[0]), { hiveAgentTab: 'close', tabId: 200 });
  pill.querySelector('.__hive_takeover').onclick(); assert.deepEqual(plain(sent[1]), { hiveAgentTab: 'takeover', tabId: 200 });
  assert.equal(obsDisconnected, true); assert.equal(doc.title, 'History / X');
  assert.equal(origIcon.getAttribute('rel'), 'icon'); assert.equal(appleIcon.getAttribute('rel'), 'apple-touch-icon'); assert.equal(spaIcon.getAttribute('rel'), 'shortcut icon');
  for (const id of ['__hive_agent_tab_badge', '__hive_agent_viewport_frame', '__hive_agent_top_bar', '__hive_agent_favicon']) assert.equal(doc.getElementById(id), null);
  doc.title = 'Subscriptions - YouTube';
  const postTakeoverIcon = makeEl('link'); postTakeoverIcon.setAttribute('rel', 'icon'); postTakeoverIcon.setAttribute('href', '/yt.ico'); head.append(postTakeoverIcon);
  obsCb();
  assert.equal(doc.title, 'Subscriptions - YouTube', 'must stop restoring title after Take over');
  assert.equal(postTakeoverIcon.getAttribute('rel'), 'icon', 'must stop neutralizing favicons after Take over');
  // 2. Chrome grouped tab (grouped=true) & external harness (default label): 100% identical blue-hexagon favicon, ● prefix, MutationObserver, viewport frame, and pill.
  const gPage = makePageDom('Pull Requests');
  let gObserved = false, gObsCb = null, gDisconnected = false;
  class GroupObs { constructor(cb) { gObsCb = cb; } observe() { gObserved = true; } takeRecords() { return []; } disconnect() { gDisconnected = true; } }
  const gWin = {};
  vm.runInNewContext(`(${ctx.badgeAgentPage.toString()})('', 201, true)`, {
    window: gWin, document: gPage.doc, MutationObserver: GroupObs, setTimeout, clearTimeout,
    chrome: { runtime: { sendMessage: async () => {} } },
  });
  assert.equal(gPage.doc.title, '● Pull Requests');
  assert.equal(gPage.origIcon.getAttribute('rel'), 'hive-orig-icon');
  assert.equal(gPage.doc.getElementById('__hive_agent_favicon')?.getAttribute('href'), ctx.HIVE_FAVICON_HREF);
  assert.equal(gObserved, true);
  assert.ok(gPage.doc.getElementById('__hive_agent_viewport_frame') && gPage.doc.getElementById('__hive_agent_top_bar') && gPage.doc.getElementById('__hive_agent_tab_badge'));
  assert.equal(gPage.doc.getElementById('__hive_agent_tab_badge').querySelector('.__hive_lbl').textContent, 'Hive Agent');
  gPage.doc.title = 'Pull Requests · Updated'; gObsCb();
  assert.equal(gPage.doc.title, '● Pull Requests · Updated');
  vm.runInNewContext(`(${ctx.unbadgeAgentPage.toString()})()`, { window: gWin, document: gPage.doc, clearTimeout });
  assert.equal(gDisconnected, true); assert.equal(gPage.doc.title, 'Pull Requests · Updated');
  assert.equal(gPage.origIcon.getAttribute('rel'), 'icon'); assert.equal(gPage.doc.getElementById('__hive_agent_viewport_frame'), null);
});

test('agent tabs reuse same-origin/capped tabs, track child tabs, re-badge on tabs.onUpdated, opt out on Take over, and auto-close on completion & 3m idle TTL', async () => {
  const h = makeAgentTabHarness({ hasSession: false }); // Safari mode without windows.create (iOS/fallback): local storage only!
  // 1. Same task opening same origin reuses existing background tab instead of leaking duplicates.
  await h.ctx.RUN.browser_open({ url: 'https://mail.google.com/mail/u/0/#inbox', tab: 0, _owner_label: 'Safari Web & Cloud Delta Swe', _task_id: 42 });
  await h.ctx.RUN.browser_open({ url: 'https://mail.google.com/mail/u/0/#sent', tab: 0, _owner_label: 'Safari Web & Cloud Delta Swe', _task_id: 42 });
  assert.equal(h.updated.length, 1); assert.equal(h.updated[0][0], 200); assert.equal(h.tabs.has(201), false);
  // 2. Child tab spawned via target="_blank" / openerTabId inherits task tracking and gets badged.
  h.tabs.set(205, { id: 205, windowId: 1, active: false, status: 'loading', title: 'Google Drive', url: 'https://drive.google.com/file/1', openerTabId: 200 });
  await h.listeners.created(h.tabs.get(205)); assert.equal(h.ctx.agentTabs.get(205).taskId, 42);
  // 3. tabs.onUpdated re-injects badge on SPA title/favIconUrl overwrites & status=complete while ignoring our own ● title / Hive favicon and debouncing stale favIconUrl loops.
  const beforeScripts = h.scriptCalls.length;
  await h.listeners.updated(200, { title: '● Inbox' }); assert.equal(h.scriptCalls.length, beforeScripts);
  await h.listeners.updated(200, { favIconUrl: h.ctx.HIVE_FAVICON_HREF }); assert.equal(h.scriptCalls.length, beforeScripts);
  await h.listeners.updated(200, { title: 'Playlists - YouTube' }); assert.equal(h.scriptCalls.length, beforeScripts + 1);
  await h.listeners.updated(200, { favIconUrl: 'https://video.example/favicon.ico' }); assert.equal(h.scriptCalls.length, beforeScripts + 2);
  await h.listeners.updated(200, { favIconUrl: 'https://video.example/favicon.ico' }); assert.equal(h.scriptCalls.length, beforeScripts + 2, 'repeated identical favIconUrl must be debounced against loops');
  await h.listeners.updated(200, { status: 'complete' }); assert.equal(h.scriptCalls.length, beforeScripts + 3);
  // 4. Open a second tab for task 42 and Take it over + keep_open tab + label-only tab (current hive-server format).
  await h.ctx.RUN.browser_open({ url: 'https://discord.com/channels/1', tab: 0, _owner_label: 'Safari Web & Cloud Delta Swe', _task_id: 42 });
  await h.ctx.RUN.browser_open({ url: 'https://docs.example/keep', tab: 0, _owner_label: 'Safari Web & Cloud Delta Swe', _task_id: 42, keep_open: true });
  await h.ctx.RUN.browser_open({ url: 'https://hub.example/tasks', tab: 0, _owner_label: 'Grant Scout Daily' });
  const discordId = 201, keepId = 202, labelOnlyId = 203;
  assert.equal(await h.ctx.takeoverAgentTab(discordId), true); assert.equal(h.ctx.agentTabs.get(discordId).takenOver, true);
  await assert.rejects(() => h.ctx.RUN.browser_close({ tab: discordId }), /Refused to run browser_close on tab 201/);
  const scriptsBeforeTakeoverUpdate = h.scriptCalls.length;
  await h.listeners.updated(discordId, { status: 'complete', title: 'Discord' });
  assert.equal(h.scriptCalls.length, scriptsBeforeTakeoverUpdate, 'taken-over tab must never be re-badged');
  // 5. While tasks 42 and 77 are working, reapAgentTabs binds label-only tab -> taskId 77 and closes nothing.
  const t0 = Date.now();
  const c1 = await h.ctx.reapAgentTabs({}, { now: t0 + 15_000, force: true, fetchWorking: async () => [{ id: 42, title: 'Safari Web & Cloud Delta Sweep', status: 'working' }, { id: 77, title: 'Grant Scout Daily Run', status: 'working' }] });
  assert.deepEqual(plain(c1), []); assert.equal(h.ctx.agentTabs.get(labelOnlyId).taskId, 77);
  // 6. Task 42 pausing in needs closes non-keepOpen tabs (200, 205) while preserving keepOpen tab (202); once done -> releases keepOpen (202) cleanly without closing, keeps takenOver (201) and active task 77 (203).
  assert.deepEqual(plain(await h.ctx.reapAgentTabs({}, { now: t0 + 25_000, force: true, fetchWorking: async () => [{ id: 42, status: 'needs' }, { id: 77, title: 'Grant Scout Daily Run', status: 'working' }] })).sort((a, b) => a - b), [200, 205]);
  assert.ok(h.tabs.has(discordId) && h.tabs.has(keepId) && h.tabs.has(labelOnlyId));
  assert.equal(h.scriptCalls.some((c) => c.target?.tabId === keepId && c.func?.name === 'unbadgeAgentPage'), false, 'needs must keep keep_open tab badged while awaiting human');
  const c2 = await h.ctx.reapAgentTabs({}, { now: t0 + 30_000, force: true, fetchWorking: async () => [{ id: 42, status: 'done' }, { id: 77, title: 'Grant Scout Daily Run', status: 'working' }] });
  assert.deepEqual(plain(c2), []); assert.ok(h.tabs.has(discordId) && h.tabs.has(keepId) && h.tabs.has(labelOnlyId));
  assert.ok(h.scriptCalls.some((c) => c.target?.tabId === keepId && c.func?.name === 'unbadgeAgentPage'), 'finishing a task must unbadge keep_open tabs');
  // 7. Safari restart simulation: fresh worker recovers tabs from local storage (no session storage), browser_read refreshes lastUsedAt, then >3m idle TTL reaps 203!
  const h2 = makeAgentTabHarness({ initialLocal: { hiveAgentTabs: h.localStore.hiveAgentTabs }, hasSession: false });
  for (const [id, url] of [[discordId, 'https://discord.com/channels/1'], [keepId, 'https://docs.example/keep'], [labelOnlyId, 'https://hub.example/tasks']]) h2.tabs.set(id, { id, windowId: 1, active: false, status: 'complete', title: 'T', url });
  await h2.ctx.loadAgentTabs();
  h2.ctx.agentTabs.get(labelOnlyId).lastUsedAt = t0 - 10_000;
  await h2.ctx.RUN.browser_read({ tab: labelOnlyId });
  assert.ok(h2.ctx.agentTabs.get(labelOnlyId).lastUsedAt >= t0, 'browser_read must refresh lastUsedAt');
  assert.deepEqual(plain(await h2.ctx.reapAgentTabs(null, { now: h2.ctx.agentTabs.get(labelOnlyId).lastUsedAt + h2.ctx.IDLE_TAB_TTL_MS - 1000, force: true })), []);
  assert.deepEqual(plain(await h2.ctx.reapAgentTabs(null, { now: h2.ctx.agentTabs.get(labelOnlyId).lastUsedAt + h2.ctx.IDLE_TAB_TTL_MS + 1000, force: true })), [labelOnlyId]);
  assert.ok(h2.tabs.has(discordId) && h2.tabs.has(keepId), 'idle TTL must never close takenOver or keepOpen tabs');
  // 8. User Close button removes tab cleanly even if active.
  h2.tabs.get(keepId).active = true; assert.equal(await h2.ctx.closeAgentTabByUser(keepId), true); assert.equal(h2.tabs.has(keepId), false);
});

test('Chrome/Chromium native tabGroups groups agent tabs into one blue Hive group and strictly refuses pre-existing owner tabs', async () => {
  const manifest = JSON.parse(code('manifest.json'));
  assert.ok(manifest.permissions.includes('tabGroups'), 'manifest.json must request tabGroups permission');
  const h = makeAgentTabHarness({ nativeTabGroups: true, runtimeOrigin: 'chrome-extension://hive-ext-id' });
  // Open two agent tabs (concurrently, one standalone with label + one external harness without label) -> share ONE blue "Hive" tab group and identical badgeAgentPage indicator.
  await Promise.all([
    h.ctx.RUN.browser_open({ url: 'https://alpha.example', tab: 0, _owner_label: 'Research', _task_id: 11 }),
    h.ctx.RUN.browser_open({ url: 'https://beta.example', tab: 0 }),
  ]);
  assert.equal(h.groups.size, 1, 'concurrent agent opens in same window must share a single Hive group');
  const [gid, group] = [...h.groups.entries()][0];
  assert.deepEqual([group.title, group.color, group.collapsed], ['Hive', 'blue', false]);
  assert.equal(h.tabs.get(200).groupId, gid); assert.equal(h.tabs.get(201).groupId, gid);
  assert.ok(h.groupUpdates.some(([id, p]) => id === gid && p.title === 'Hive' && p.color === 'blue' && p.collapsed === false));
  const badgeCalls = h.scriptCalls.filter((c) => c.func?.name === 'badgeAgentPage');
  assert.ok(badgeCalls.length >= 2 && badgeCalls.every((c) => c.args[2] === true && c.args[3] === 'chrome-extension://hive-ext-id/agent-icon.png'), 'natively grouped tabs must pass grouped=true and CSP-proof agent-icon.png URL to badgeAgentPage');
  // Even on grouped Chrome tabs, SPA title/favicon updates re-apply the consistent Hive indicator while ignoring agent-icon.png to avoid loops.
  const preSpa = h.scriptCalls.length;
  await h.listeners.updated(200, { favIconUrl: 'chrome-extension://hive-ext-id/agent-icon.png' });
  assert.equal(h.scriptCalls.length, preSpa, 'agent-icon.png favIconUrl must not trigger re-badge loop');
  await h.listeners.updated(200, { title: 'History / X' });
  await h.listeners.updated(200, { favIconUrl: 'https://social.example/favicon.ico' });
  assert.equal(h.scriptCalls.length, preSpa + 2);
  // Pre-existing owner tabs (both background 102 and active 101) are strictly refused — never clicked, read, scripted, badged, grouped, or closed.
  const preRefuseScripts = h.scriptCalls.length;
  await assert.rejects(() => h.ctx.RUN.browser_click({ tab: 102, i: 1 }), /Refused to run browser_click on tab 102.*opened by the owner/);
  await assert.rejects(() => h.ctx.RUN.browser_js({ tab: 101, code: '1+1' }), /Refused to run browser_js on tab 101.*opened by the owner/);
  await assert.rejects(() => h.ctx.RUN.browser_close({ tab: 102 }), /Refused to run browser_close on tab 102.*opened by the owner/);
  assert.equal(h.tabs.get(102).groupId, undefined, 'background owner tab must never be pulled into Hive group');
  assert.equal(h.tabs.get(101).groupId, undefined, 'active owner tab must never be pulled into Hive group');
  assert.equal(h.scriptCalls.length, preRefuseScripts, 'refused owner tabs must never be badged');
  assert.equal(h.groups.size, 1);
  // Taking over an agent tab ungroups it cleanly and immediately revokes agent access.
  await h.ctx.takeoverAgentTab(201);
  assert.deepEqual(plain(h.ungroupCalls), [[201]]);
  assert.equal(h.tabs.get(201).groupId, -1);
  await assert.rejects(() => h.ctx.RUN.browser_read({ tab: 201 }), /Refused to run browser_read on tab 201/);
  // Auto-close via closeAllAgentTabs closes remaining agent tab 200, keeps taken-over 201, and clears group tracking.
  const closed = await h.ctx.closeAllAgentTabs();
  assert.deepEqual(plain(closed), [200]);
  assert.equal(await h.ctx.RUN.browser_close({ tab: 200 }), 'Tab 200 is already closed.');
  assert.equal(await h.ctx.RUN.browser_close({ tab: 999999 }), 'Tab 999999 is already closed.');
  assert.equal(h.ctx.hiveGroupIds.size, 0);
  assert.ok(h.tabs.has(201) && h.tabs.has(102) && h.tabs.has(101));
  assert.deepEqual([h.winCreated.length, h.winUpdated.length], [0, 0]);
  // Fullscreen-only Chrome window still explicitly targets that window in background and groups cleanly.
  const fs = makeAgentTabHarness({ nativeTabGroups: true, windows: [[9, { id: 9, state: 'fullscreen', focused: true }]] });
  await fs.ctx.RUN.browser_open({ url: 'https://fs-chrome.example', tab: 0, _owner_label: 'FS Research', _task_id: 12 });
  assert.deepEqual([fs.winCreated.length, fs.winUpdated.length], [0, 0]);
  assert.deepEqual(plain(fs.tabCreated), [{ url: 'https://fs-chrome.example', active: false, windowId: 9 }]);
  assert.equal(fs.groups.size, 1);
  assert.equal([...fs.groups.values()][0].title, 'Hive');
});

test('Desktop Safari avoids windows.create focus-steal when any normal window exists (reuses existing window with active:false), only creating a background window when zero windows exist, and preserves Safari favicon cache', async () => {
  // 1. Existing Safari window (7) holding an owner tab: zero windows.create, zero windows.update, tabs created strictly with active:false, skipFavicon:true, no MAIN-world verifyInPage hang.
  const fs = makeAgentTabHarness({ hasSession: false, runtimeOrigin: 'safari-web-extension://safari-test-ext', windows: [[7, { id: 7, state: 'fullscreen', focused: true }]] });
  fs.tabs.set(107, { id: 107, windowId: 7, active: true, status: 'complete', title: 'Owner Fullscreen', url: 'https://owner.example' });
  assert.equal(fs.ctx.isSafariBrowser(), true);
  assert.equal(fs.ctx.shouldUseDedicatedAgentWindow(), true);
  await Promise.all([
    fs.ctx.RUN.browser_open({ url: 'https://first.example', tab: 0, _owner_label: 'Scout', _task_id: 21, _agent_id: 501 }),
    fs.ctx.RUN.browser_open({ url: 'https://second.example', tab: 0, _owner_label: 'Scout 2', _task_id: 22, _agent_id: 502 }),
  ]);
  assert.equal(fs.winCreated.length, 0, 'Desktop Safari must NOT call windows.create when any normal window exists');
  assert.equal(fs.winUpdated.length, 0, 'Desktop Safari must never call windows.update');
  assert.deepEqual(plain(fs.tabCreated), [
    { url: 'https://first.example', active: false, windowId: 7 },
    { url: 'https://second.example', active: false, windowId: 7 },
  ]);
  assert.equal(fs.ctx.getHiveAgentWindowId(), null, 'owner window holding owner tabs must not be marked pure agent window');
  assert.equal(fs.tabs.get(101).active, true, 'owner active tab stays untouched');
  assert.equal(fs.scriptCalls.some((c) => c.world === 'MAIN'), false, 'Safari browser_open must skip MAIN-world verifyInPage pre-injection to avoid WebKit scripting hangs');
  const badgeCalls = fs.scriptCalls.filter((c) => c.func?.name === 'badgeAgentPage');
  assert.ok(badgeCalls.length >= 2 && badgeCalls.every((c) => c.args[2] === false && c.args[3] === '' && c.args[4] === true), 'Safari tabs must pass grouped=false, empty icon URL, and skipFavicon=true so site favicons are never poisoned in Safari Favicon Cache');
  // tabs.onUpdated favIconUrl changes on Safari must NOT trigger re-badging.
  const preFavUpdate = fs.scriptCalls.length;
  await fs.listeners.updated(200, { favIconUrl: 'https://first.example/favicon.ico' });
  assert.equal(fs.scriptCalls.length, preFavUpdate, 'Safari must ignore site favIconUrl updates');
  // Execute the actual badgeAgentPage call captured for Safari to verify ● prefix + frame + bar + pill are applied while original site <link rel="icon"> stays untouched.
  const mk = (tag) => {
    const attrs = {};
    return {
      tagName: String(tag).toUpperCase(), id: '', className: '', textContent: '', childNodes: [], parentNode: null,
      setAttribute(k, v) { attrs[k] = String(v); if (k === 'id') this.id = String(v); },
      getAttribute(k) { return attrs[k] ?? null; }, removeAttribute(k) { delete attrs[k]; },
      append(...kids) { for (const k of kids) { k.parentNode = this; this.childNodes.push(k); } },
      remove() { if (this.parentNode) this.parentNode.childNodes = this.parentNode.childNodes.filter((x) => x !== this); },
      querySelector(sel) {
        const cls = sel.startsWith('.') ? sel.slice(1) : null;
        const find = (n) => { for (const c of n.childNodes || []) { if (cls && c.className === cls) return c; const r = find(c); if (r) return r; } return null; };
        return find(this);
      },
    };
  };
  const head = mk('head'), root = mk('html'), origIcon = mk('link');
  origIcon.setAttribute('rel', 'icon'); origIcon.setAttribute('href', '/orig.ico'); head.append(origIcon); root.append(head);
  const all = (n, out = []) => { for (const c of n.childNodes || []) { out.push(c); all(c, out); } return out; };
  const doc = {
    title: 'Docs', head, documentElement: root, createElement: mk,
    getElementById: (id) => all(root).find((n) => n.id === id) || null, querySelector: () => null,
    querySelectorAll: (sel) => all(root).filter((n) => (sel.includes('data-hive-orig-rel') ? n.getAttribute('data-hive-orig-rel') != null : /\bicon\b/.test(n.getAttribute('rel') || ''))),
  };
  vm.runInNewContext(`(${badgeCalls[0].func.toString()})(...args)`, { window: {}, document: doc, chrome: {}, args: badgeCalls[0].args });
  assert.equal(doc.title, '● Docs');
  assert.equal(doc.getElementById('__hive_agent_favicon'), null, 'Safari must never inject __hive_agent_favicon');
  assert.equal(origIcon.getAttribute('rel'), 'icon', 'Safari must keep original site favicon intact');
  assert.equal(origIcon.getAttribute('data-hive-orig-rel'), null);
  assert.ok(doc.getElementById('__hive_agent_viewport_frame') && doc.getElementById('__hive_agent_top_bar') && doc.getElementById('__hive_agent_tab_badge'));
  // Prefer non-focused normal window over focused window, and prefer window already holding an agent tab over empty non-focused window.
  const safariMulti = makeAgentTabHarness({ hasSession: false, runtimeOrigin: 'safari-web-extension://safari-multi', windows: [[1, { id: 1, state: 'normal', focused: true }], [2, { id: 2, state: 'normal', focused: false }], [3, { id: 3, state: 'normal', focused: false }]] });
  await safariMulti.ctx.RUN.browser_open({ url: 'https://m1.example', tab: 0, _owner_label: 'M1', _task_id: 31, _agent_id: 601 });
  assert.equal(safariMulti.winCreated.length, 0);
  assert.equal(safariMulti.tabCreated[0].windowId, 2, 'must prefer non-focused normal window 2 over focused window 1');
  safariMulti.windowsMap.get(2).focused = true;
  safariMulti.windowsMap.get(1).focused = false;
  await safariMulti.ctx.RUN.browser_open({ url: 'https://m2.example', tab: 0, _owner_label: 'M2', _task_id: 32, _agent_id: 602 });
  assert.equal(safariMulti.tabCreated[1].windowId, 2, 'must prefer window 2 already holding an active Hive agent tab');
  // Zero Safari windows: creates ONE background window (focused:false) and reuses it across concurrent opens.
  const zero = makeAgentTabHarness({ hasSession: false, runtimeOrigin: 'safari-web-extension://safari-zero', windows: [] });
  zero.tabs.clear();
  await Promise.all([
    zero.ctx.RUN.browser_open({ url: 'https://zero1.example', tab: 0, _owner_label: 'Z1', _task_id: 41, _agent_id: 701 }),
    zero.ctx.RUN.browser_open({ url: 'https://zero2.example', tab: 0, _owner_label: 'Z2', _task_id: 42, _agent_id: 702 }),
  ]);
  assert.deepEqual(plain(zero.winCreated), [{ url: 'https://zero1.example', focused: false }]);
  assert.deepEqual(plain(zero.tabCreated), [{ url: 'https://zero2.example', active: false, windowId: 50 }]);
  assert.equal(zero.ctx.getHiveAgentWindowId(), 50);
  assert.equal(zero.localStore.hiveAgentWindowId, 50, 'dedicated Safari window ID must persist across worker wakes');
  // Inside unfocused pure agent window 50, tab 200 has active:true yet agents can reuse & close it; if owner focuses that window, browser_close protects it.
  await zero.ctx.RUN.browser_open({ url: 'https://zero1.example/page2', tab: 200, _owner_label: 'Z1', _task_id: 41, _agent_id: 701 });
  assert.equal(zero.tabs.get(200).url, 'https://zero1.example/page2');
  zero.tabs.get(200).active = true;
  zero.windowsMap.get(50).focused = true;
  await assert.rejects(() => zero.ctx.RUN.browser_close({ tab: 200 }), /Refused to close active tab 200/);
  zero.windowsMap.get(50).focused = false;
  // Background popup inside pure agent window without openerTabId inherits agent ownership & badges, while owner Start Page tab is NOT hijacked.
  zero.tabs.set(205, { id: 205, windowId: 50, active: false, status: 'loading', title: 'Popup', url: 'https://popup.example/report' });
  await zero.listeners.created(zero.tabs.get(205));
  assert.equal(zero.ctx.agentTabs.get(205)?.taskId, 41);
  zero.tabs.set(206, { id: 206, windowId: 50, active: true, status: 'complete', title: 'Start Page', url: 'favorites://' });
  await zero.listeners.created(zero.tabs.get(206));
  assert.equal(zero.ctx.agentTabs.has(206), false, 'owner Start Page tab in agent window must not be hijacked');
  // Once an owner tab exists in window 50, next open still does NOT call windows.create (avoids Space steal!).
  await zero.ctx.RUN.browser_open({ url: 'https://no-steal.example', tab: 0, _owner_label: 'Z3', _task_id: 43, _agent_id: 703 });
  assert.equal(zero.winCreated.length, 1, 'must NOT create a second window once a normal window exists');
  assert.equal(zero.ctx.getHiveAgentWindowId(), null);
  // Reap closes remaining active agent tabs cleanly (protecting grace window first), leaves owner tab 206 intact.
  assert.deepEqual(plain(await zero.ctx.reapAgentTabs({}, { now: Date.now() + 1_000, force: true, fetchWorking: async () => [] })), []);
  const reaped = await zero.ctx.reapAgentTabs({}, { now: Date.now() + zero.ctx.REAP_GRACE_MS + 1_000, force: true, fetchWorking: async () => [] });
  assert.deepEqual(plain(reaped).sort((a, b) => a - b), [200, 201, 202, 205]);
  assert.ok(zero.tabs.has(206));
  // 2. iOS Safari: single-window platform — MUST NOT call windows.create, keeps skipFavicon=true and right-aligns in existing window.
  const ios = makeAgentTabHarness({
    hasSession: false,
    runtimeOrigin: 'safari-web-extension://ios-test-ext',
    navigator: { userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1' },
    windows: [[1, { id: 1, state: 'normal', focused: true }]],
  });
  assert.equal(ios.ctx.isSafariBrowser(), true);
  assert.equal(ios.ctx.isIosBrowser(), true);
  assert.equal(ios.ctx.shouldUseDedicatedAgentWindow(), false);
  await ios.ctx.RUN.browser_open({ url: 'https://ios.example', tab: 0, _owner_label: 'Mobile Scout', _task_id: 25 });
  assert.deepEqual([ios.winCreated.length, ios.winUpdated.length], [0, 0]);
  assert.deepEqual(plain(ios.tabCreated), [{ url: 'https://ios.example', active: false, windowId: 1 }]);
  // 3. Non-Safari fallback (no tabGroups): prefers non-fullscreen window, moves adjacent to agent tabs, zero windows.create.
  const multi = makeAgentTabHarness({ hasSession: false, windows: [[1, { id: 1, state: 'fullscreen', focused: true }], [2, { id: 2, state: 'normal', focused: false }]] });
  await multi.ctx.RUN.browser_open({ url: 'https://multi.example', tab: 0, _owner_label: 'Multi', _task_id: 22 });
  assert.deepEqual([multi.winCreated.length, multi.winUpdated.length], [0, 0]);
  assert.deepEqual(plain(multi.tabCreated), [{ url: 'https://multi.example', active: false, windowId: 2 }]);
  assert.deepEqual(plain(multi.moved), [[200, { index: -1 }]]);
  const adj = makeAgentTabHarness({ hasSession: false });
  adj.tabs.get(101).index = 0; adj.tabs.get(102).index = 1;
  await adj.ctx.RUN.browser_open({ url: 'https://agent1.example', tab: 0, _owner_label: 'Sweep', _task_id: 23 });
  adj.tabs.get(200).index = 2;
  adj.tabs.set(103, { id: 103, windowId: 1, index: 3, active: false, status: 'complete', title: 'Owner Later Tab', url: 'https://owner.example' });
  await adj.ctx.RUN.browser_open({ url: 'https://agent2.example', tab: 0, _owner_label: 'Sweep', _task_id: 23 });
  assert.deepEqual(plain(adj.moved), [[200, { index: -1 }], [201, { index: 3 }]]);
  assert.equal(adj.tabs.get(101).active, true);
  assert.equal(adj.tabs.get(201).active, false);
});

test('concurrent subagents on Safari never wedge on stalled executeScript, retry failed early onUpdated badges, isolate tab reuse per agent, and re-apply badgeAgentPage on DOMContentLoaded/load', async () => {
  // 1. 4 concurrent subagents opening Safari tabs: 1st tab's executeScript stalls past MARK_TIMEOUT_MS, yet all 4 return fast in ONE dedicated window without hanging!
  let failOnce = true;
  const h = makeAgentTabHarness({
    hasSession: false,
    runtimeOrigin: 'safari-web-extension://subagent-test',
    markTimeoutMs: 40,
    executeScriptImpl: async (opts) => {
      if (opts.target.tabId === 200 && failOnce) { failOnce = false; return new Promise(() => {}); }
      return [{ result: 'ok' }];
    },
  });
  const t0 = Date.now();
  const outs = await Promise.all([
    h.ctx.RUN.browser_open({ url: 'https://www.facebook.com/groups/joins/', tab: 0, _owner_label: 'Community Groups & Board', _task_id: 3073, _agent_id: 598 }),
    h.ctx.RUN.browser_open({ url: 'https://groups.google.com/a/example.edu/all-groups', tab: 0, _owner_label: 'Docs & KB', _task_id: 3078, _agent_id: 603 }),
    h.ctx.RUN.browser_open({ url: 'https://grants.example.org/funding/', tab: 0, _owner_label: 'Grants & Sponsors', _task_id: 3077, _agent_id: 602 }),
    h.ctx.RUN.browser_open({ url: 'https://portal.example.org/directory', tab: 0, _owner_label: 'Directory Catalog', _task_id: 3076, _agent_id: 601 }),
  ]);
  assert.equal(outs.length, 4);
  assert.ok(Date.now() - t0 < 2000, 'bounded markAgentTab timeout must prevent 45s browser_open stalls under concurrent subagents');
  assert.equal(h.winCreated.length, 0, '4 concurrent subagents must reuse existing Safari window instead of stealing focus via windows.create');
  assert.equal(h.tabCreated.every((c) => c.windowId === 1 && c.active === false), true);
  for (const tid of [200, 201, 202, 203]) assert.ok(h.ctx.agentTabs.has(tid), `subagent tab ${tid} must be tracked`);
  // Two different subagents opening the same origin must NOT steal/reuse each other's tab.
  const sameOriginOtherAgent = await h.ctx.RUN.browser_open({ url: 'https://www.facebook.com/groups/feed/', tab: 0, _owner_label: 'Community Groups & Board', _task_id: 0, _agent_id: 777 });
  assert.match(sameOriginOtherAgent, /^Tab 204:/, 'distinct subagent agentId must open its own tab instead of hijacking agent 598 tab');
  // Failed early tabs.onUpdated injection must NOT latch lastMarkMeta and suppress the next retry on title/complete.
  let throwEarly = true;
  const retryH = makeAgentTabHarness({
    hasSession: false,
    runtimeOrigin: 'safari-web-extension://retry-test',
    executeScriptImpl: async () => { if (throwEarly) { throwEarly = false; throw new Error('page loading'); } return [{ result: 'ok' }]; },
  });
  await retryH.ctx.RUN.browser_open({ url: 'https://retry.example', tab: 0, _owner_label: 'Subagent Retry', _task_id: 91, _agent_id: 610 });
  throwEarly = true;
  const beforeRetry = retryH.scriptCalls.length;
  await retryH.listeners.updated(200, { title: 'Error 404 (Not Found)' });
  await retryH.listeners.updated(200, { title: 'Error 404 (Not Found)' });
  assert.equal(retryH.scriptCalls.length, beforeRetry + 2, 'failed early onUpdated must immediately retry on the next identical title event instead of throttling');
  // badgeAgentPage injected during readyState=loading re-applies ● prefix & upgrades observer to <head> on DOMContentLoaded/load, and unbinds cleanly on Take over.
  const mk = (tag) => {
    const attrs = {};
    return {
      tagName: String(tag).toUpperCase(), id: '', className: '', textContent: '', childNodes: [], parentNode: null,
      setAttribute(k, v) { attrs[k] = String(v); if (k === 'id') this.id = String(v); },
      getAttribute(k) { return attrs[k] ?? null; }, removeAttribute(k) { delete attrs[k]; },
      append(...kids) { for (const k of kids) { k.parentNode = this; this.childNodes.push(k); } },
      remove() { if (this.parentNode) this.parentNode.childNodes = this.parentNode.childNodes.filter((x) => x !== this); this.parentNode = null; },
      querySelector(sel) {
        const cls = sel.startsWith('.') ? sel.slice(1) : null;
        const find = (n) => { for (const c of n.childNodes || []) { if (cls && c.className === cls) return c; const r = find(c); if (r) return r; } return null; };
        return find(this);
      },
    };
  };
  const root = mk('html'), docListeners = new Map(), winListeners = new Map(), obsTargets = [];
  const all = (n, out = []) => { for (const c of n.childNodes || []) { out.push(c); all(c, out); } return out; };
  const doc = {
    readyState: 'loading', title: '', head: null, documentElement: root, createElement: mk,
    addEventListener: (ev, fn) => docListeners.set(ev, fn),
    removeEventListener: (ev, fn) => { if (docListeners.get(ev) === fn) docListeners.delete(ev); },
    getElementById: (id) => all(root).find((n) => n.id === id) || null, querySelector: () => null, querySelectorAll: () => [],
  };
  const win = {
    addEventListener: (ev, fn) => winListeners.set(ev, fn),
    removeEventListener: (ev, fn) => { if (winListeners.get(ev) === fn) winListeners.delete(ev); },
  };
  class TrackObs { observe(t) { obsTargets.push(t); } takeRecords() { return []; } disconnect() {} }
  vm.runInNewContext(`(${h.ctx.badgeAgentPage.toString()})('Subagent Scout', 200, false, '', true)`, { window: win, document: doc, MutationObserver: TrackObs, chrome: {} });
  assert.equal(doc.title, '● Subagent Scout');
  assert.equal(obsTargets[0], root);
  assert.ok(docListeners.has('DOMContentLoaded') && winListeners.has('load'));
  // Simulate HTML parser finishing <head> and setting real page title before DOMContentLoaded fires.
  const head = mk('head'); doc.head = head; root.append(head); doc.title = 'Error 404 (Not Found)'; doc.readyState = 'interactive';
  docListeners.get('DOMContentLoaded')();
  assert.equal(doc.title, '● Error 404 (Not Found)');
  assert.equal(obsTargets[obsTargets.length - 1], head, 'DOMContentLoaded must upgrade MutationObserver target to document.head');
  doc.title = 'Hydrated Title'; doc.readyState = 'complete';
  winListeners.get('load')();
  assert.equal(doc.title, '● Hydrated Title');
  win.__hiveAgentCleanup();
  assert.equal(docListeners.size, 0);
  assert.equal(winListeners.size, 0);
  // Clean up any pending retry timers.
  await h.ctx.closeAllAgentTabs({ includeKeepOpen: true });
  await retryH.ctx.closeAllAgentTabs({ includeKeepOpen: true });
});

test('auto-close cleanup closes task tabs via closeAllAgentTabs without closing taken-over user tabs or touching windows', async () => {
  const h = makeAgentTabHarness({ hasSession: false });
  await h.ctx.RUN.browser_open({ url: 'https://keep.example', tab: 0, _owner_label: 'TaskA', _task_id: 31 });
  await h.ctx.RUN.browser_open({ url: 'https://drop.example', tab: 0, _owner_label: 'TaskA', _task_id: 31 });
  await h.ctx.RUN.browser_open({ url: 'https://other.example', tab: 0, _owner_label: 'TaskB', _task_id: 32 });
  await h.ctx.takeoverAgentTab(200);
  // Task-scoped cleanup closes only task 31's non-taken-over tab (201), keeping task 32 (202) and taken-over (200).
  const cTask = await h.ctx.closeAllAgentTabs({ taskId: 31 });
  assert.deepEqual(plain(cTask), [201]);
  // Full cleanup closes remaining active agent tab (202), preserves user's taken-over tab (200), and never creates/removes windows.
  const cAll = await h.ctx.closeAllAgentTabs();
  assert.deepEqual(plain(cAll), [202]);
  assert.deepEqual([h.winCreated.length, h.winRemoved.length], [0, 0]);
  assert.ok(h.tabs.has(200));
});

test('popup task cards support compact and older server responses', async () => {
  const workSource = code('popup.js').match(/async function work\(c\)[\s\S]*?\n}/)[0];
  const elements = { work: { replaceChildren(...rows) { this.rows = rows; } }, workBox: {} }, calls = [];
  const cards = new Map([
    [1, { task: { id: 1, title: 'Compact', status: 'working' }, latest: 'a'.repeat(239) + '🐝!' }],
    [2, { task: { id: 2, title: 'Legacy' }, log: [{ who: 'agent', text: 'old' }, { who: 'done', text: 'latest visible' }, { who: 'tool-item', text: 'not visible' }] }],
    [3, { task: null, log: [] }],
    [5, { task: { id: 5, title: 'Empty' }, latest: null }],
  ]);
  const work = vm.runInNewContext(workSource + '\nwork', {
    $: (id) => elements[id], chrome: { storage: { local: { get: async () => ({ last: [1, 2, 3, 4, 5] }) } } },
    api: async (_, path) => { calls.push(path); const id = Number(path.match(/\/api\/tasks\/([^/]+)\?view=popup$/)?.[1]); if (!cards.has(id)) throw new Error('Missing task'); return cards.get(id); },
    document: { createElement: (tag) => ({ tag, children: [], append(child) { this.children.push(child); } }) },
  });
  await work({});
  assert.deepEqual(calls, ['/api/state?view=popup&ids=1%2C2%2C3%2C4%2C5', ...[1, 2, 3, 4, 5].map((id) => `/api/tasks/${id}?view=popup`)]);
  const [compact, legacy, empty] = elements.work.rows;
  assert.deepEqual([elements.work.rows.length, compact.children[0].className, compact.children[1].children[1].textContent, legacy.children[1].children[1].textContent, empty.children[1].children.length, elements.workBox.hidden], [3, 'spin', 'a'.repeat(239) + '🐝', 'latest visible', 1, false]);
});

function makeKeepaliveHarness({ initialConf = null, api, reconnectLocal = async () => null, joinLocal = async () => null, pollTimeoutMs = 40, helloIntervalMs = 50, fastRetryMs = 20 } = {}) {
  const src = code('worker.js');
  const start = src.indexOf("const KEEPALIVE_ALARM = 'hive-keepalive'"), end = src.indexOf('\nchrome.runtime.onMessage.addListener(', start);
  assert.ok(start >= 0 && end > start, 'keepalive block must exist in worker.js');
  const slice = src.slice(start, end)
    .replace('POLL_TIMEOUT_MS = 55_000', `POLL_TIMEOUT_MS = ${pollTimeoutMs}`)
    .replace('HELLO_INTERVAL_MS = 45_000', `HELLO_INTERVAL_MS = ${helloIntervalMs}`)
    .replace('FAST_RETRY_MS = 1_000', `FAST_RETRY_MS = ${fastRetryMs}`);
  let currentConf = initialConf;
  const alarmsCreated = [], alarmsCleared = [], listeners = {}, timers = new Set(), intervals = [];
  const trackTimeout = (fn, ms) => { const id = setTimeout(() => { timers.delete(id); fn(); }, ms); timers.add(id); return id; };
  const trackClear = (id) => { timers.delete(id); clearTimeout(id); };
  const chrome = {
    alarms: { create: (n, i) => alarmsCreated.push([n, i]), clear: (n) => alarmsCleared.push(n), onAlarm: { addListener: (fn) => { listeners.onAlarm = fn; } } },
    runtime: { getManifest: () => ({ version: '2.0.3' }), onStartup: { addListener: (fn) => { listeners.onStartup = fn; } }, onInstalled: { addListener: (fn) => { listeners.onInstalled = fn; } } },
    tabs: { onActivated: { addListener: (fn) => { listeners.tabsActivated = fn; } }, onUpdated: { addListener: (fn) => { listeners.tabsUpdated = fn; } } },
    windows: { onFocusChanged: { addListener: (fn) => { listeners.winFocusChanged = fn; } } },
    storage: { onChanged: { addListener: (fn) => { listeners.storageChanged = fn; } } },
  };
  const ctx = vm.runInNewContext(
    `${slice}\n({ getState: () => ({ running, offline, lastHelloAt, pollStartedAt, activePoll, lastTickAt }), setState: (p) => { if ('pollStartedAt' in p) pollStartedAt = p.pollStartedAt; if ('lastTickAt' in p) lastTickAt = p.lastTickAt; }, wakeLoop })`,
    {
      chrome, AbortController, AbortSignal, Date, console: { warn: () => {} },
      navigator: { userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Version/18.0 Safari/605.1.15' },
      setTimeout: trackTimeout, clearTimeout: trackClear, setInterval: (fn, ms) => { intervals.push([fn, ms]); return intervals.length; },
      REAP_INTERVAL_MS: 10_000, TOOLS: [], NOTES: 'test', agentTabs: new Map(),
      conf: async () => currentConf, api, reconnectLocal, joinLocal,
      run: () => {}, reapAgentTabs: async () => [], pending: () => {}, flushIdeaQueue: () => {},
    },
  );
  return {
    ctx, listeners, alarmsCreated, alarmsCleared, intervals, setConf: (c) => { currentConf = c; },
    dispose: () => { currentConf = null; try { ctx.getState().activePoll?.abort(); } catch {} for (const id of [...timers]) clearTimeout(id); timers.clear(); },
  };
}

test('manifest.json has alarms permission & version 2.0.3, worker.js never calls windows.update or activates tabs, and package.sh stamps Safari manifest version', () => {
  const manifest = JSON.parse(code('manifest.json')), workerCode = workerAll(), pkgSh = readFileSync(`${__dirname}/../../apps/mac/package.sh`, 'utf8');
  assert.ok(manifest.permissions.includes('alarms') && manifest.version === '2.0.3');
  assert.ok(!/chrome\.windows\??\.update\b/.test(workerCode) && !/tabs\.update\([^)]*active:\s*true/.test(workerCode));
  assert.ok(workerCode.includes('shouldUseDedicatedAgentWindow()') && workerCode.includes('chrome.windows.create({ url, focused: false })'));
  assert.ok(/POLL_TIMEOUT_MS = 55_000/.test(workerCode) && /HELLO_INTERVAL_MS = 45_000/.test(workerCode));
  assert.ok(pkgSh.includes('d["version"]=f"2.0.{n}"') && pkgSh.includes('$ext/Contents/Resources/manifest.json'));
});

test('chrome.alarms keepalive registers hive-keepalive & wake listeners, restarts loop on alarm wake, and refreshes hello during idle poll', async () => {
  const calls = []; let releasePoll = null;
  const h = makeKeepaliveHarness({
    pollTimeoutMs: 500, helloIntervalMs: 30,
    api: async (_c, path) => { calls.push(path); if (path === '/api/node/hello') return { ok: true }; if (path.startsWith('/api/node/next')) return new Promise((r) => { releasePoll = () => r(null); }); return null; },
  });
  try {
    await new Promise((r) => setTimeout(r, 15));
    assert.deepEqual(plain(h.alarmsCreated), [['hive-keepalive', { periodInMinutes: 1 }]]);
    assert.ok(h.alarmsCreated[0][1].periodInMinutes >= 1, 'Safari MV3 clamps/drops sub-1m alarms');
    assert.ok(h.listeners.onAlarm && h.listeners.onStartup && h.listeners.onInstalled && h.listeners.tabsActivated && h.listeners.tabsUpdated && h.listeners.winFocusChanged);
    assert.equal(h.ctx.getState().running, false);
    h.setConf({ id: 'browser-test', name: 'Safari', server: 'https://edge.example.workers.dev', token: 'tok' });
    h.listeners.onAlarm({ name: 'hive-keepalive' });
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(h.ctx.getState().running, true);
    assert.deepEqual([calls.filter((p) => p === '/api/node/hello').length, calls.filter((p) => p.startsWith('/api/node/next')).length], [1, 1]);
    h.listeners.tabsActivated(); h.listeners.tabsUpdated(); h.listeners.winFocusChanged();
    assert.equal(h.alarmsCreated.length, 1, 'tab/focus wake events must not reset alarm countdown');
    await new Promise((r) => setTimeout(r, 40));
    h.listeners.onAlarm({ name: 'hive-keepalive' });
    await new Promise((r) => setTimeout(r, 20));
    assert.deepEqual([calls.filter((p) => p === '/api/node/hello').length, calls.filter((p) => p.startsWith('/api/node/next')).length], [2, 1]);
    h.listeners.onInstalled(); assert.ok(h.alarmsCleared.includes('hive'));
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(calls.filter((p) => p === '/api/node/hello').length, 3, 'onInstalled must force an immediate hello even inside HELLO_INTERVAL_MS');
    h.listeners.onStartup();
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(calls.filter((p) => p === '/api/node/hello').length, 4, 'onStartup must force an immediate hello even inside HELLO_INTERVAL_MS');
  } finally { if (releasePoll) releasePoll(); h.dispose(); }
});

test('AbortController hung-poll timeout, 502/503/504 fast reconnect, and stale-poll wake recover without wedging running=true', async () => {
  let seenSignal = null;
  const { lib } = hive({
    fetch: async (url, init) => {
      if (url.endsWith('/hang')) { seenSignal = init.signal; return new Promise(() => {}); }
      return new Response('Bad Gateway', { status: 502, headers: { 'content-type': 'text/plain' } });
    },
  });
  await assert.rejects(() => lib.api({ server: 'https://edge.example.workers.dev', token: 'tok' }, '/hang', undefined, 'GET', { timeout: 30 }), (e) => e.name === 'TimeoutError' && e.timedOut === true);
  assert.equal(seenSignal?.aborted, true);
  await assert.rejects(() => lib.api({ server: 'https://edge.example.workers.dev', token: 'tok' }, '/err'), (e) => e.status === 502);

  const events = []; let nextAttempt = 0, firstSignal = null, fourthSignal = null;
  const h = makeKeepaliveHarness({
    initialConf: { id: 'browser-safari', name: 'Safari', server: 'https://edge.example.workers.dev', token: 'tok' },
    pollTimeoutMs: 60, helloIntervalMs: 500, fastRetryMs: 20,
    api: async (_c, path, _b, _m, opts) => {
      events.push(path);
      if (path === '/api/node/hello') return { ok: true };
      if (path.startsWith('/api/node/next')) {
        nextAttempt += 1;
        if (nextAttempt === 1) { firstSignal = opts?.signal; return new Promise(() => {}); }
        if (nextAttempt === 2) throw Object.assign(new Error('Hive answered 503'), { status: 503 });
        if (nextAttempt === 3) return null;
        if (nextAttempt === 4) { fourthSignal = opts?.signal; return new Promise(() => {}); }
        return new Promise(() => {});
      }
      return null;
    },
  });
  try {
    for (let i = 0; i < 60 && nextAttempt < 4; i++) await new Promise((r) => setTimeout(r, 10));
    assert.equal(firstSignal?.aborted, true); assert.ok(nextAttempt === 4 && events.filter((p) => p === '/api/node/hello').length >= 3);
    assert.equal(h.ctx.getState().running, true); assert.equal(fourthSignal?.aborted, false);
    h.ctx.setState({ pollStartedAt: Date.now() - 120_000 });
    h.listeners.winFocusChanged();
    for (let i = 0; i < 20 && nextAttempt < 5; i++) await new Promise((r) => setTimeout(r, 10));
    assert.equal(fourthSignal?.aborted, true); assert.ok(nextAttempt >= 5 && h.ctx.getState().running === true);
    h.setConf(null); h.ctx.getState().activePoll?.abort();
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(h.ctx.getState().running, false);
  } finally { h.dispose(); }
});

test('popup persists Ask Hive direct replies across close/reopen and routes submissions to POST /api/sessions (never /api/requests)', () => {
  const html = code('popup.html'), js = code('popup.js');
  assert.ok(html.includes('id="askBox"') && html.includes('id="askBody"') && html.includes('id="askDismiss"'), 'popup.html must provide persistent Latest answer card with dismiss button');
  assert.ok(js.includes("LAST_ASK_KEY = 'popupLastAsk'") && js.includes('syncLastAsk(prevAsk, true)') && js.includes('renderLastAsk(') && js.includes("a.target = '_blank'"), 'popup.js must persist, resume, and render clickable direct Ask Hive replies across popup close/reopen');
  assert.ok(js.includes("api(c, '/api/sessions', { prompt,") && js.includes('/api/tasks/${taskId}?view=popup') && !js.includes('/api/requests'), 'popup.js must submit directly to POST /api/sessions and poll /api/tasks/:id?view=popup (zero /api/requests calls)');
});

test('strict agent-only tab ownership refuses all interaction/read/close tools on pre-existing owner tabs (active & background) and allows them on agent-opened tabs', async () => {
  const workerCode = workerAll();
  assert.ok(!workerCode.includes('controlledTabs') && !workerCode.includes('ensureControlGroup'), 'controlledTabs and ensureControlGroup must be completely removed');
  assert.ok(workerCode.includes('requireAgentTab'), 'worker.js must enforce requireAgentTab');
  for (const nativeTabGroups of [false, true]) {
    const h = makeAgentTabHarness({ nativeTabGroups, runtimeOrigin: nativeTabGroups ? 'chrome-extension://ext1' : 'safari-web-extension://ext2' });
    // Pre-existing owner tabs: active (101) AND background (102).
    for (const ownerTab of [101, 102]) {
      await assert.rejects(() => h.ctx.RUN.browser_read({ tab: ownerTab }), new RegExp(`Refused to run browser_read on tab ${ownerTab}: that tab was opened by the owner`));
      await assert.rejects(() => h.ctx.RUN.browser_click({ tab: ownerTab, i: 1 }), new RegExp(`Refused to run browser_click on tab ${ownerTab}: that tab was opened by the owner`));
      await assert.rejects(() => h.ctx.RUN.browser_type({ tab: ownerTab, i: 1, text: 'hi', enter: false }), new RegExp(`Refused to run browser_type on tab ${ownerTab}: that tab was opened by the owner`));
      await assert.rejects(() => h.ctx.RUN.browser_type_password({ tab: ownerTab, i: 1, site: 'example.com', password: 'pw', enter: false }), new RegExp(`Refused to run browser_type_password on tab ${ownerTab}: that tab was opened by the owner`));
      await assert.rejects(() => h.ctx.RUN.browser_js({ tab: ownerTab, code: 'document.title' }), new RegExp(`Refused to run browser_js on tab ${ownerTab}: that tab was opened by the owner`));
      await assert.rejects(() => h.ctx.RUN.browser_close({ tab: ownerTab }), new RegExp(`Refused to run browser_close on tab ${ownerTab}: that tab was opened by the owner`));
    }
    assert.deepEqual([h.inTabCalls.length, h.runJsCalls.length, h.scriptCalls.length, h.groupCalls.length, h.updated.length, h.removed.length], [0, 0, 0, 0, 0, 0], 'refused calls must never execute scripts, badge, group, update, or remove owner tabs');
    assert.equal(h.tabs.get(101).groupId, undefined); assert.equal(h.tabs.get(102).groupId, undefined);
    // tabs.onUpdated on unowned owner tabs never badges or groups them.
    await h.listeners.updated(101, { status: 'complete', title: 'Owner Active' });
    await h.listeners.updated(102, { status: 'complete', title: 'Owner Background' });
    assert.deepEqual([h.scriptCalls.length, h.groupCalls.length], [0, 0]);
    // browser_open with an owner tab ID opens a brand-new background tab instead of navigating the owner's tab.
    const opened = await h.ctx.RUN.browser_open({ url: 'https://billing.example/dashboard', tab: 102, _owner_label: 'Billing Check', _task_id: 55 });
    assert.match(opened, /^Tab 200:/);
    assert.equal(h.tabs.get(102).url, 'https://docs.example.com', 'owner background tab URL must remain untouched');
    assert.equal(h.tabs.get(101).url, 'https://www.youtube.com/watch?v=abc', 'owner active tab URL must remain untouched');
    assert.equal(h.updated.length, 0);
    // Subsequent browser_read / browser_click / browser_type / browser_type_password / browser_js / browser_close ALL succeed on the new agent-owned tab 200.
    assert.equal(await h.ctx.RUN.browser_read({ tab: 200 }), 'ok');
    assert.equal(await h.ctx.RUN.browser_click({ tab: 200, i: 1 }), 'ok');
    assert.equal(await h.ctx.RUN.browser_type({ tab: 200, i: 2, text: 'hello', enter: false }), 'ok');
    assert.equal(await h.ctx.RUN.browser_type_password({ tab: 200, i: 3, site: 'billing.example', password: 'pw', enter: false }), 'ok');
    assert.equal(await h.ctx.RUN.browser_js({ tab: 200, code: '1+1' }), 'ok');
    assert.deepEqual([h.inTabCalls.length, h.runJsCalls.length], [4, 1]);
    assert.equal(await h.ctx.RUN.browser_close({ tab: 200 }), 'Closed.');
    assert.deepEqual(h.removed, [200]);
  }
});

test('CSP-proof agent-icon.png favicon works on Chromium strict-CSP sites while Safari preserves site favicons untouched to avoid domain cache poisoning', async () => {
  const manifest = JSON.parse(code('manifest.json'));
  assert.ok(
    Array.isArray(manifest.web_accessible_resources)
      && manifest.web_accessible_resources.some((r) => Array.isArray(r.resources) && r.resources.includes('agent-icon.png') && Array.isArray(r.matches) && r.matches.includes('<all_urls>')),
    'manifest.json must expose agent-icon.png in web_accessible_resources for <all_urls>',
  );
  const png = readFileSync(`${__dirname}/agent-icon.png`);
  assert.deepEqual([...png.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 'agent-icon.png must be a valid PNG');
  assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [64, 64], 'agent-icon.png must be 64x64');

  const chromeIconUrl = 'chrome-extension://abcdefghijklmnop/agent-icon.png';
  const safariIconUrl = 'safari-web-extension://00000000-1111-2222-3333-444444444444/agent-icon.png';
  const hc = makeAgentTabHarness({ nativeTabGroups: true, runtimeOrigin: 'chrome-extension://abcdefghijklmnop' });
  assert.equal(hc.ctx.isSafariBrowser(), false);
  assert.equal(hc.ctx.isHiveFaviconUrl(safariIconUrl), true);
  assert.equal(hc.ctx.isHiveFaviconUrl(chromeIconUrl), true);
  assert.equal(hc.ctx.isHiveFaviconUrl(hc.ctx.HIVE_FAVICON_HREF), true);
  assert.equal(hc.ctx.isHiveFaviconUrl('https://billing.example/favicon.ico'), false);

  await hc.ctx.RUN.browser_open({ url: 'https://billing.example/home', tab: 0, _owner_label: 'Stripe CSP', _task_id: 88 });
  const chromeBadge = hc.scriptCalls.find((c) => c.target?.tabId === 200 && c.func?.name === 'badgeAgentPage');
  assert.ok(chromeBadge && chromeBadge.args[3] === chromeIconUrl && chromeBadge.args[4] === false, 'Chromium markAgentTab must pass chrome-extension agent-icon.png with skipFavicon=false');
  const preLoop = hc.scriptCalls.length;
  await hc.listeners.updated(200, { favIconUrl: chromeIconUrl });
  assert.equal(hc.scriptCalls.length, preLoop);

  const mk = (tag) => {
    const attrs = {};
    return {
      tagName: String(tag).toUpperCase(), id: '', className: '', textContent: '', childNodes: [], parentNode: null,
      setAttribute(k, v) { attrs[k] = String(v); if (k === 'id') this.id = String(v); },
      getAttribute(k) { return attrs[k] ?? null; }, removeAttribute(k) { delete attrs[k]; },
      append(...kids) { for (const k of kids) { k.parentNode = this; this.childNodes.push(k); } },
      remove() { if (this.parentNode) this.parentNode.childNodes = this.parentNode.childNodes.filter((x) => x !== this); this.parentNode = null; },
      querySelector(sel) {
        const cls = sel.startsWith('.') ? sel.slice(1) : null;
        const find = (n) => { for (const c of n.childNodes || []) { if (cls && c.className === cls) return c; const r = find(c); if (r) return r; } return null; };
        return find(this);
      },
    };
  };
  const makeHead = () => {
    const head = mk('head'), root = mk('html');
    const rels = ['icon', 'shortcut icon', 'apple-touch-icon', 'apple-touch-icon-precomposed', 'mask-icon'];
    const links = rels.map((rel, idx) => { const l = mk('link'); l.setAttribute('rel', rel); l.setAttribute('href', `/orig-${idx}.ico`); head.append(l); return l; });
    root.append(head);
    const all = (n, out = []) => { for (const c of n.childNodes || []) { out.push(c); all(c, out); } return out; };
    const doc = {
      title: 'Strict CSP Dashboard', head, documentElement: root, createElement: mk,
      getElementById: (id) => all(root).find((n) => n.id === id) || null, querySelector: () => null,
      querySelectorAll: (sel) => all(root).filter((n) => (sel.includes('data-hive-orig-rel') ? n.tagName === 'LINK' && n.getAttribute('data-hive-orig-rel') != null : n.tagName === 'LINK' && /icon/i.test(n.getAttribute('rel') || ''))),
    };
    return { doc, head, links, rels };
  };

  // 1. Chromium with extIconUrl -> uses CSP-proof PNG extension URL with type="image/png", neutralizes all 5 icon link types, and restores all on Take over.
  const p1 = makeHead();
  const win1 = {};
  vm.runInNewContext(`(${chromeBadge.func.toString()})(...args)`, { window: win1, document: p1.doc, chrome: { runtime: { sendMessage: async () => {} } }, args: chromeBadge.args });
  const fav1 = p1.doc.getElementById('__hive_agent_favicon');
  assert.deepEqual([fav1?.getAttribute('rel'), fav1?.getAttribute('type'), fav1?.getAttribute('href')], ['icon', 'image/png', chromeIconUrl]);
  for (const l of p1.links) assert.equal(l.getAttribute('rel'), 'hive-orig-icon');
  p1.doc.getElementById('__hive_agent_tab_badge').querySelector('.__hive_takeover').onclick();
  assert.equal(p1.doc.getElementById('__hive_agent_favicon'), null);
  assert.deepEqual(p1.links.map((l) => l.getAttribute('rel')), p1.rels, 'Take over must restore icon, shortcut icon, apple-touch-icon, apple-touch-icon-precomposed, and mask-icon');
  assert.ok(p1.links.every((l) => l.getAttribute('data-hive-orig-rel') === null));

  // 2. Non-Safari without extIconUrl -> cleanly falls back to HIVE_FAVICON_HREF with type="image/svg+xml".
  const p2 = makeHead();
  vm.runInNewContext(`(${hc.ctx.badgeAgentPage.toString()})('Fallback', 201, false, '')`, { window: {}, document: p2.doc, chrome: {} });
  const fav2 = p2.doc.getElementById('__hive_agent_favicon');
  assert.deepEqual([fav2?.getAttribute('rel'), fav2?.getAttribute('type'), fav2?.getAttribute('href')], ['icon', 'image/svg+xml', hc.ctx.HIVE_FAVICON_HREF]);

  // 3. Safari (via safari-web-extension:// runtime OR Safari UA) skips favicon mutation completely while keeping ● title prefix, frame, top bar, and pill — and even cleans up a legacy __hive_agent_favicon if present.
  const hs = makeAgentTabHarness({ hasSession: false, runtimeOrigin: 'safari-web-extension://00000000-1111-2222-3333-444444444444' });
  assert.equal(hs.ctx.isSafariBrowser(), true);
  const hsUa = makeAgentTabHarness({ hasSession: false, navigator: { userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15' } });
  assert.equal(hsUa.ctx.isSafariBrowser(), true);
  await hs.ctx.RUN.browser_open({ url: 'https://dash.example/home', tab: 0, _owner_label: 'Edge Check', _task_id: 89 });
  const safariBadge = hs.scriptCalls.find((c) => c.target?.tabId === 200 && c.func?.name === 'badgeAgentPage');
  assert.deepEqual([safariBadge?.args[3], safariBadge?.args[4]], ['', true]);
  const p3 = makeHead();
  let obsOpts = null;
  class SpyObs { observe(_t, o) { obsOpts = o; } takeRecords() { return []; } disconnect() {} }
  vm.runInNewContext(`(${safariBadge.func.toString()})(...args)`, { window: {}, document: p3.doc, MutationObserver: SpyObs, chrome: {}, args: safariBadge.args });
  assert.equal(p3.doc.title, '● Strict CSP Dashboard');
  assert.equal(p3.doc.getElementById('__hive_agent_favicon'), null);
  assert.deepEqual(p3.links.map((l) => l.getAttribute('rel')), p3.rels, 'Safari must leave all 5 site icon rels untouched');
  assert.equal(obsOpts?.attributes, undefined, 'Safari observer must not watch rel/href link attribute changes');
  assert.ok(p3.doc.getElementById('__hive_agent_viewport_frame') && p3.doc.getElementById('__hive_agent_top_bar') && p3.doc.getElementById('__hive_agent_tab_badge'));
  // Defense in depth: even calling badgeAgentPage directly with a Safari UA or safari-web-extension:// URL refuses to touch <link rel="icon"> and cleans up any legacy injected icon.
  const p4 = makeHead();
  p4.links[0].setAttribute('data-hive-orig-rel', 'icon'); p4.links[0].setAttribute('rel', 'hive-orig-icon');
  const legacy = mk('link'); legacy.setAttribute('id', '__hive_agent_favicon'); legacy.setAttribute('rel', 'icon'); legacy.setAttribute('href', hc.ctx.HIVE_FAVICON_HREF); p4.head.append(legacy);
  vm.runInNewContext(`(${hc.ctx.badgeAgentPage.toString()})('Safari Direct', 202, false, safariUrl)`, {
    window: {}, document: p4.doc, navigator: { userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Version/18.0 Safari/605.1.15' }, chrome: {}, safariUrl: safariIconUrl,
  });
  assert.equal(p4.doc.getElementById('__hive_agent_favicon'), null, 'Safari must remove any legacy __hive_agent_favicon');
  assert.deepEqual(p4.links.map((l) => l.getAttribute('rel')), p4.rels, 'Safari must restore any legacy neutralized icon rels');
});

test('remote_bridge auto-pairs Safari directly to Cloud VM, heals stale remote tokens, and triggers on alarm wake', async () => {
  const cloud = 'https://cloud.example';
  const { lib: lJoin, stored: sJoin } = hive({
    fetch: async (u) => {
      if (u === `${lJoin.LOCAL}/health`) return new Response('{"ok":true,"remote_bridge":true}', { status: 200 });
      if (u === `${lJoin.LOCAL}/api/pair`) return new Response(JSON.stringify({ token: 'vm-fresh-1', server: `${cloud}/` }), { status: 200 });
      return new Response('{}', { status: 404 });
    },
  });
  const joined = await lJoin.joinLocal();
  assert.deepEqual([joined?.server, joined?.token, sJoin.hive?.server, sJoin.hive?.token], [cloud, 'vm-fresh-1', cloud, 'vm-fresh-1']);

  const seenUrls = [];
  const { lib: lHeal, stored: sHeal } = hive({
    fetch: async (u) => {
      seenUrls.push(u);
      if (u === `${cloud}/health`) return new Response('{"ok":true}', { status: 200 });
      if (u === `${cloud}/api/me`) return new Response('{"error":"unauthorized"}', { status: 401 });
      if (u === `${lHeal.LOCAL}/health`) return new Response('{"ok":true,"remote_bridge":true}', { status: 200 });
      if (u === `${lHeal.LOCAL}/api/pair`) return new Response(JSON.stringify({ token: 'vm-healed-2', server: cloud }), { status: 200 });
      return new Response('{}', { status: 404 });
    },
  });
  const healed = await lHeal.reconnectLocal({ server: cloud, token: 'stale-vm-tok', id: 'b-9', name: 'Safari' });
  assert.deepEqual([healed?.server, healed?.token, sHeal.hive?.server, sHeal.hive?.token], [cloud, 'vm-healed-2', cloud, 'vm-healed-2']);
  assert.ok(!seenUrls.includes(`${lHeal.LOCAL}/api/me`), 'remote_bridge must skip spurious LOCAL /api/me probe');

  let joinCalls = 0, daemonReady = false, releasePoll = null;
  const apiCalls = [];
  const h = makeKeepaliveHarness({
    pollTimeoutMs: 500, helloIntervalMs: 500,
    joinLocal: async () => {
      joinCalls += 1;
      if (!daemonReady) return null;
      const c = { id: 'b-alarm', name: 'Safari', server: cloud, token: 'vm-alarm-3' };
      h.setConf(c);
      return c;
    },
    api: async (_c, path) => {
      apiCalls.push(path);
      if (path === '/api/node/hello') return { ok: true };
      if (path.startsWith('/api/node/next')) return new Promise((r) => { releasePoll = () => r(null); });
      return null;
    },
  });
  try {
    await new Promise((r) => setTimeout(r, 20));
    assert.deepEqual([h.ctx.getState().running, apiCalls.length], [false, 0]);
    const callsBeforeAlarm = joinCalls;
    daemonReady = true;
    h.listeners.onAlarm({ name: 'hive-keepalive' });
    for (let i = 0; i < 30 && !apiCalls.some((p) => p.startsWith('/api/node/next')); i++) await new Promise((r) => setTimeout(r, 10));
    assert.equal(joinCalls, callsBeforeAlarm + 1, 'concurrent here() + wakeLoop() on alarm must dedupe joinLocal()');
    assert.deepEqual(apiCalls, ['/api/node/hello', '/api/node/next?id=b-alarm']);
    assert.equal(h.ctx.getState().running, true);
  } finally { if (releasePoll) releasePoll(); h.dispose(); }
});

test('reapAgentTabs preserves tabs while owning agent has active (working/open) task, closes non-keepOpen tabs on needs/idle/dropped/done, keeps keepOpen on needs, detects orphans, and honors grace window', async () => {
  const h = makeAgentTabHarness({ hasSession: false });
  await h.ctx.RUN.browser_open({ url: 'https://app.example/feed', tab: 0, _owner_label: 'Old Done Task', _task_id: 2612, _agent_id: 9 });
  assert.equal(h.ctx.agentTabs.get(200).url, 'https://app.example/feed', 'agentTabs must persist URL');
  const t0 = Date.now();
  assert.deepEqual(plain(await h.ctx.reapAgentTabs({}, { now: t0 + 30_000, force: true, fetchWorking: async () => [{ id: 2578, agent_id: 9, status: 'working' }, { id: 2612, agent_id: 9, status: 'done' }] })), []);
  assert.equal(h.ctx.agentTabs.get(200).taskId, 2578);
  assert.deepEqual(plain(await h.ctx.reapAgentTabs({}, { now: t0 + 45_000, force: true, fetchWorking: async () => [{ id: 2578, agent_id: 9, status: 'open' }] })), []);
  await h.ctx.RUN.browser_read({ tab: 200 });
  const touchAt = h.ctx.agentTabs.get(200).lastUsedAt;
  assert.deepEqual(plain(await h.ctx.reapAgentTabs({}, { now: touchAt + h.ctx.REAP_GRACE_MS - 500, force: true, fetchWorking: async () => [] })), []);
  assert.deepEqual(plain(await h.ctx.reapAgentTabs({}, { now: touchAt + h.ctx.REAP_GRACE_MS + 500, force: true, fetchWorking: async () => [{ id: 2578, agent_id: 9, status: 'needs' }] })), [200]);
  assert.equal(h.tabs.has(200), false);
  // Idle & dropped tasks close non-keepOpen tabs immediately after grace window.
  await h.ctx.RUN.browser_open({ url: 'https://idle.example', tab: 0, _owner_label: 'Idle Task', _task_id: 3001, _agent_id: 10 });
  await h.ctx.RUN.browser_open({ url: 'https://drop.example', tab: 0, _owner_label: 'Drop Task', _task_id: 3002, _agent_id: 11 });
  assert.deepEqual(plain(await h.ctx.reapAgentTabs({}, { now: Date.now() + h.ctx.REAP_GRACE_MS + 500, force: true, fetchWorking: async () => [{ id: 3001, agent_id: 10, status: 'idle' }, { id: 3002, agent_id: 11, status: 'dropped' }] })).sort((a, b) => a - b), [201, 202]);
  assert.ok(h.ctx.IDLE_TAB_TTL_MS <= 90_000, 'idle fallback TTL must be tightened to <= 90s');
});

test('SW restart recovers persisted agentTabs, rebadges active tabs, recovers URL changes on onUpdated, restores SPA-stripped overlay & empty title, and reaps orphaned [Hive] tabs', async () => {
  const workerSrcText = code('worker.js');
  assert.ok(workerSrcText.includes('setInterval(() => { reapNow(false); }, REAP_INTERVAL_MS);'), 'reap interval must run unconditionally even when in-memory agentTabs starts empty after SW wake');
  // 1. SW restart: hydrate from local storage (no session storage), rebadgeActiveAgentTabs re-applies badgeAgentPage, URL change re-triggers markAgentTab.
  const seeded = [[301, { label: 'Hydrated Task', taskId: 901, agentId: 77, windowId: 1, url: 'https://portal.example.org/start', createdAt: 1000, lastUsedAt: 1000, keepOpen: false, takenOver: false, grouped: false }]];
  const h = makeAgentTabHarness({ hasSession: false, runtimeOrigin: 'safari-web-extension://sw-wake', initialLocal: { hiveAgentTabs: seeded } });
  h.tabs.set(301, { id: 301, windowId: 1, active: false, status: 'complete', title: 'Grants Portal', url: 'https://portal.example.org/start' });
  h.tabs.set(302, { id: 302, windowId: 1, active: false, status: 'complete', title: '[Hive] Crashed Tab', url: 'https://stale.example' });
  h.tabs.set(303, { id: 303, windowId: 1, active: false, status: 'complete', title: '● Owner Unread Mail', url: 'https://mail.example' });
  await h.ctx.rebadgeActiveAgentTabs();
  assert.ok(h.scriptCalls.some((c) => c.target?.tabId === 301 && c.func?.name === 'badgeAgentPage'), 'SW wake must re-badge persisted agent tabs');
  const preUrlHit = h.scriptCalls.length;
  await h.listeners.updated(301, { url: 'https://portal.example.org/step2' });
  assert.equal(h.scriptCalls.length, preUrlHit + 1, 'tabs.onUpdated url change must re-apply badge even when title/status omitted');
  assert.equal(h.ctx.agentTabs.get(301).url, 'https://portal.example.org/step2');
  // 2. Orphan detection adopts legacy [Hive] tab 302 without touching owner tab 303 or active owner tab 101, then reap closes both 301 (done task) and 302 (orphan).
  const orphans = await h.ctx.detectOrphanedAgentTabs();
  assert.deepEqual(plain(orphans), [302]);
  const reaped = await h.ctx.reapAgentTabs({}, { now: Date.now() + 10_000, force: true, fetchWorking: async () => [{ id: 901, status: 'done' }] });
  assert.deepEqual(plain(reaped).sort((a, b) => a - b), [301, 302]);
  assert.ok(h.tabs.has(303) && h.tabs.has(101), 'must never adopt or close owner tabs');
  // 3. badgeAgentPage MutationObserver restores ● prefix when SPA sets document.title = "", re-adds stripped overlay/frame, and re-targets when document.head is replaced.
  const mk = (tag) => {
    const attrs = {};
    return {
      tagName: String(tag).toUpperCase(), id: '', className: '', textContent: '', childNodes: [], parentNode: null,
      setAttribute(k, v) { attrs[k] = String(v); if (k === 'id') this.id = String(v); },
      getAttribute(k) { return attrs[k] ?? null; }, removeAttribute(k) { delete attrs[k]; },
      append(...kids) { for (const k of kids) { k.parentNode = this; this.childNodes.push(k); } },
      remove() { if (this.parentNode) this.parentNode.childNodes = this.parentNode.childNodes.filter((x) => x !== this); this.parentNode = null; },
      querySelector(sel) {
        const cls = sel.startsWith('.') ? sel.slice(1) : null;
        const find = (n) => { for (const c of n.childNodes || []) { if (cls && c.className === cls) return c; const r = find(c); if (r) return r; } return null; };
        return find(this);
      },
    };
  };
  const head1 = mk('head'), root = mk('html'); root.append(head1);
  const all = (n, out = []) => { for (const c of n.childNodes || []) { out.push(c); all(c, out); } return out; };
  const doc = {
    readyState: 'complete', title: 'App Store Connect', head: head1, documentElement: root, createElement: mk,
    getElementById: (id) => all(root).find((n) => n.id === id) || null, querySelector: () => null, querySelectorAll: () => [],
  };
  let obsCb = null; const obsTargets = [];
  class Obs { constructor(cb) { obsCb = cb; } observe(t) { obsTargets.push(t); } takeRecords() { return []; } disconnect() {} }
  vm.runInNewContext(`(${h.ctx.badgeAgentPage.toString()})('ASC Check', 301, false, '', true)`, { window: {}, document: doc, MutationObserver: Obs, setTimeout, clearTimeout, chrome: {} });
  assert.equal(doc.title, '● App Store Connect');
  doc.title = '';
  doc.getElementById('__hive_agent_viewport_frame').remove();
  doc.getElementById('__hive_agent_tab_badge').remove();
  const head2 = mk('head'); doc.head = head2; root.append(head2);
  obsCb([{ target: head1, addedNodes: [], removedNodes: [] }]);
  assert.equal(doc.title, '● ASC Check', 'empty title mutation must immediately restore ● prefix');
  assert.ok(doc.getElementById('__hive_agent_viewport_frame') && doc.getElementById('__hive_agent_tab_badge'), 'stripped overlay must be restored on mutation');
  assert.equal(obsTargets[obsTargets.length - 1], head2, 'observer must re-target when document.head is replaced');
});

test('browser_open deduplicates live [Hive agent] tabs on the same normalized URL across agents/tasks without clobbering different URLs', async () => {
  const h = makeAgentTabHarness({ hasSession: false, runtimeOrigin: 'safari-web-extension://dedup-test' });
  const first = await h.ctx.RUN.browser_open({ url: 'https://Example.COM:443/docs/guide/', tab: 0, _owner_label: 'Docs A', _task_id: 501, _agent_id: 11 });
  assert.match(first, /^Tab 200:/);
  const dup = await h.ctx.RUN.browser_open({ url: 'https://example.com/docs/guide#overview', tab: 0, _owner_label: 'Docs B', _task_id: 502, _agent_id: 12 });
  assert.match(dup, /^Tab 200:/, 'same normalized URL must reuse live [Hive agent] tab 200 instead of opening a duplicate');
  assert.equal(h.tabCreated.length, 1, 'no second tab should be created for identical normalized URL');
  const diffPath = await h.ctx.RUN.browser_open({ url: 'https://example.com/docs/other', tab: 0, _owner_label: 'Docs B', _task_id: 502, _agent_id: 12 });
  assert.match(diffPath, /^Tab 201:/, 'different URL path on same origin for another agent must still get its own tab');
  assert.equal(h.tabCreated.length, 2);
});

test('Safari tab.id renumbering, shared-window active orphan adoption, durable identity & Take over cleanup, and keepalive retry alarm/reconnect force-reap', async () => {
  // 1. badgeAgentPage stamps dataset + sessionStorage identity, pings heartbeat every 60s, and Take over / unbadgeAgentPage clear both.
  const { ctx } = makeAgentTabHarness({ runtimeOrigin: 'safari-web-extension://4717' });
  const attrs = {}, sess = new Map(), intervals = [], cleared = [];
  const doc = {
    readyState: 'complete', title: 'Data Access', head: { append() {} },
    documentElement: { dataset: {}, setAttribute(k, v) { attrs[k] = v; }, getAttribute(k) { return attrs[k] ?? null; }, removeAttribute(k) { delete attrs[k]; }, append() {} },
    createElement: (t) => ({ tagName: t.toUpperCase(), style: {}, setAttribute() {}, querySelector() { return null; }, append() {}, remove() {} }),
    getElementById: () => null, querySelector: () => null, querySelectorAll: () => [],
  };
  const win = {}; const hbMsgs = [];
  vm.runInNewContext(`(${ctx.badgeAgentPage.toString()})('Token Task', 1245553, false, '', true, { taskId: 4660, agentId: 961, keepOpen: false, openedAt: 5000 })`, {
    window: win, document: doc, location: { href: 'https://console.cloud.google.com/auth/scopes' },
    sessionStorage: { getItem: (k) => sess.get(k) ?? null, setItem: (k, v) => sess.set(k, v), removeItem: (k) => sess.delete(k) },
    setInterval: (fn, ms) => { intervals.push([fn, ms]); return intervals.length; }, clearInterval: (id) => cleared.push(id),
    chrome: { runtime: { id: 'ext-1', sendMessage: async (m) => { hbMsgs.push(m); return { alive: true }; } } },
  });
  assert.equal(doc.documentElement.dataset.hiveAgentOwned, '1');
  assert.equal(doc.documentElement.dataset.hiveAgentTask, '4660');
  assert.equal(JSON.parse(sess.get('__hive_agent_tab')).taskId, 4660);
  assert.equal(intervals[0][1], 60_000);
  await intervals[0][0]();
  assert.equal(hbMsgs[0]?.hiveAgentTab, 'heartbeat');
  win.__hiveAgentCleanup();
  assert.equal(doc.documentElement.dataset.hiveAgentOwned, undefined);
  assert.equal(sess.has('__hive_agent_tab'), false);
  assert.ok(cleared.length >= 1, 'cleanup must stop heartbeat timer');

  // 2. Shared-window Safari renumbering: 1245553 -> 1259576 (active!) & 1223261 -> 1259575; owner tab 1259573 & takenOver tab 1259577 stay safe.
  const markers = new Map([
    [1259575, { owned: true, takenOver: false, taskId: 4660, agentId: 961, label: 'Token Task', keepOpen: false, openedAt: 4000 }],
    [1259576, { owned: true, takenOver: false, taskId: 4660, agentId: 961, label: 'Token Task', keepOpen: false, openedAt: 4500 }],
    [1259577, { takenOver: true }],
  ]);
  const hs = makeAgentTabHarness({
    hasSession: false, runtimeOrigin: 'safari-web-extension://4717',
    initialLocal: { hiveAgentTabs: [[1245553, { label: 'Token Task', taskId: 4660, agentId: 961, windowId: 1, url: 'https://console.cloud.google.com/auth/scopes', createdAt: 4500, lastUsedAt: 4500, keepOpen: false, takenOver: false }]] },
    executeScriptImpl: async (opts) => [{ result: markers.get(opts?.target?.tabId) ?? null }],
  });
  hs.tabs.clear();
  hs.tabs.set(1259573, { id: 1259573, windowId: 1, active: false, status: 'complete', title: 'Member List', url: 'https://groups.google.com/g/demo-team/members' });
  hs.tabs.set(1259574, { id: 1259574, windowId: 1, active: false, status: 'complete', title: '● Owner Unread', url: 'https://mail.example' });
  hs.tabs.set(1259575, { id: 1259575, windowId: 1, active: false, status: 'complete', title: '● Project configuration', url: 'https://console.cloud.google.com/auth/overview/create' });
  hs.tabs.set(1259576, { id: 1259576, windowId: 1, active: true, status: 'complete', title: '● Data Access', url: 'https://console.cloud.google.com/auth/scopes' });
  hs.tabs.set(1259577, { id: 1259577, windowId: 1, active: false, status: 'complete', title: '● Kept Tab', url: 'https://keep.example' });
  const tabList = await hs.ctx.RUN.browser_tabs();
  assert.match(tabList, /1259575 \[Hive agent: Token Task\]/);
  assert.match(tabList, /1259576 \(front\) \[Hive agent: Token Task\]/);
  assert.match(tabList, /1259573 \[owner tab/); assert.match(tabList, /1259574 \[owner tab/); assert.match(tabList, /1259577 \[owner tab/);
  assert.equal(hs.ctx.agentTabs.has(1245553), false, 'stale renumbered ID must be replaced');
  // browser_open reuses renumbered tab instead of duplicating; browser_close fallback closes stale tab by {task_id, url} and refuses owner tab.
  const reused = await hs.ctx.RUN.browser_open({ url: 'https://console.cloud.google.com/auth/overview/create', tab: 0, _owner_label: 'Token Task', _task_id: 4660 });
  assert.match(reused, /^Tab 1259575:/); assert.equal(hs.tabCreated.length, 0);
  const fbClose = await hs.ctx.RUN.browser_close({ tab: 1245553, task_id: 4660, url: 'https://console.cloud.google.com/auth/scopes', _auto_close: true });
  assert.deepEqual(plain(fbClose), { closed: true, tab: 1259576, text: 'Closed tab 1259576.' });
  await assert.rejects(() => hs.ctx.RUN.browser_close({ tab: 0, task_id: 4660, url: 'https://groups.google.com/g/demo-team/members' }), /Refused to run browser_close/);
  assert.ok(hs.tabs.has(1259573) && hs.tabs.has(1259574) && hs.tabs.has(1259577));
  // Reap closes remaining finished non-keepOpen orphan 1259575 while preserving owner & takenOver tabs.
  const reaped = await hs.ctx.reapAgentTabs({}, { now: Date.now() + 10_000, force: true, fetchWorking: async () => [{ id: 4660, status: 'done' }] });
  assert.deepEqual(plain(reaped), [1259575]);

  // 3. Reconnect & transient error retry schedule backup alarm + trigger force reap.
  let pollN = 0, reapForced = 0, release = null;
  const hk = makeKeepaliveHarness({
    initialConf: { id: 'browser-safari', name: 'Safari', server: 'https://edge.example', token: 'tok' },
    pollTimeoutMs: 500, helloIntervalMs: 500, fastRetryMs: 10,
    api: async (_c, path) => {
      if (path === '/api/node/hello') return { ok: true };
      if (path.startsWith('/api/node/next')) { pollN++; if (pollN === 1) throw Object.assign(new Error('503'), { status: 503 }); return new Promise((r) => { release = () => r(null); }); }
      return null;
    },
  });
  // Verify RETRY_ALARM + force-reap wiring in worker.js directly & transient retry alarm creation.
  try {
    await new Promise((r) => setTimeout(r, 40));
    assert.ok(hk.alarmsCreated.some(([n]) => n === 'hive-retry'), 'transient error retry must schedule hive-retry alarm');
    assert.ok(code('worker.js').includes('reapAgentTabs(c, { force: true })'), 'loop reconnect must force-reap tabs');
    void reapForced;
  } finally { if (release) release(); hk.dispose(); }
});

test('chat-utils.js decouples popup.js from product-design/web/chat.js', async () => {
  const { MAX_ATTACHMENT, sendsOnEnter } = await import('./chat-utils.js');
  assert.equal(MAX_ATTACHMENT, 25 * 1024 * 1024);
  assert.deepEqual([sendsOnEnter({ key: 'Enter' }), sendsOnEnter({ key: 'Enter', shiftKey: true }), sendsOnEnter({ key: 'Enter', isComposing: true }), sendsOnEnter({ key: 'a' })], [true, false, false, false]);
  assert.ok(code('popup.js').includes("from './chat-utils.js'") && !code('popup.js').includes("from './chat.js'"));
});

// @synthesis: compact test harnesses under 1500 LOC budget while adding bounded syncAgentTabs quota and worker sleep-gap poll recovery tests.
test('syncAgentTabs bounds storage payloads against session quota and worker sleep-gap tick aborts dead polls immediately', async () => {
  const h = makeAgentTabHarness({ hasSession: true }), now = Date.now(), longUrl = `https://oauth.example/cb?token=${'x'.repeat(600)}`;
  h.ctx.agentTabs.set(1, { label: 'Taken Over', taskId: 1, agentId: 1, windowId: 1, url: longUrl, createdAt: now, lastUsedAt: now, keepOpen: false, takenOver: true, grouped: false });
  h.ctx.agentTabs.set(2, { label: 'Expired 25h', taskId: 2, agentId: 1, windowId: 1, url: longUrl, createdAt: now - 90_000_000, lastUsedAt: now - 90_000_000, keepOpen: false, takenOver: false, grouped: false });
  for (let i = 0; i < 30; i++) h.ctx.agentTabs.set(100 + i, { label: `Tab ${i}`, taskId: 10 + i, agentId: 1, windowId: 1, url: longUrl, createdAt: now - 60_000, lastUsedAt: now - (30 - i) * 1000, keepOpen: false, takenOver: false, grouped: false });
  h.ctx.syncAgentTabs();
  for (const saved of [h.sessionStore.hiveAgentTabs, h.localStore.hiveAgentTabs]) {
    assert.equal(saved.length, 24);
    assert.ok(!saved.some(([id]) => id === 1 || id === 2));
    assert.deepEqual(plain(saved.map(([id]) => id).slice(0, 3)), [129, 128, 127]);
    assert.ok(saved.every(([, m]) => m.url.length === 256));
  }
  let pollN = 0, helloN = 0, sig1 = null;
  const hk = makeKeepaliveHarness({
    initialConf: { id: 'browser-sleep', name: 'Safari', server: 'https://edge.example', token: 'tok' }, pollTimeoutMs: 5_000, helloIntervalMs: 5_000, fastRetryMs: 20,
    api: async (_c, path, _b, _m, opts) => {
      if (path === '/api/node/hello') { helloN++; return { ok: true }; }
      if (path.startsWith('/api/node/next')) { pollN++; if (pollN === 1) sig1 = opts?.signal; return new Promise(() => {}); }
      return null;
    },
  });
  try {
    for (let i = 0; i < 40 && pollN < 1; i++) await new Promise((r) => setTimeout(r, 10));
    assert.deepEqual([pollN, helloN, sig1?.aborted], [1, 1, false]);
    const sleepTick = hk.intervals[hk.intervals.length - 1][0];
    sleepTick(); assert.equal(sig1?.aborted, false);
    hk.ctx.setState({ lastTickAt: Date.now() - 120_000 }); sleepTick();
    for (let i = 0; i < 40 && pollN < 2; i++) await new Promise((r) => setTimeout(r, 10));
    assert.deepEqual([sig1?.aborted, pollN, helloN], [true, 2, 2]);
  } finally { hk.dispose(); }
});
