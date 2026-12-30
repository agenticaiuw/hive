const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { test } = require('node:test');
const vm = require('node:vm');

const code = f => readFileSync(`${__dirname}/${f}`, 'utf8');
const hiveSrc = code('hive.js').replace(/^export /gm, '');
const hivePageFns = vm.runInNewContext(`${hiveSrc}\n({ HIVE_FAVICON_HREF, badgeAgentPage, unbadgeAgentPage })`, {
  URL, URLSearchParams, Response, AbortController, AbortSignal, setTimeout, clearTimeout, JSON, crypto, navigator: {},
  chrome: { storage: { local: { get: async () => ({}), set: async () => {} } } },
});
const stripEsm = (s) => s.replace(/^import\s[\s\S]*?from\s+['"][^'"]+['"];?$/gm, '').replace(/^import\s+['"][^'"]+['"];?$/gm, '').replace(/^export /gm, '');
const workerSrc = ['upload_guard.js', 'agent_tabs.js', 'safari_isolation.js', 'agent_reaper.js', 'dom_actions.js', 'worker.js']
  .map((f) => stripEsm(code(f)))
  .join('\n')
  .split('async function run(c, call)')[0];

function makeHarness({ tabUrl = 'https://example.com/upload', domEl = null, byId = {} } = {}) {
  const executed = [], tabs = new Map([[77, { id: 77, url: tabUrl, status: 'complete', active: false }]]);
  const ctx = vm.runInNewContext(`${workerSrc}\n({ RUN, isLocalhostUrl, checkBrowserJsUploadGuard })`, {
    setTimeout, clearTimeout, navigator: { userAgent: 'Chrome' }, ...hivePageFns,
    chrome: {
      storage: { local: { get: async () => ({ hiveAgentTabs: [[77, { label: 'Agent', url: tabUrl }]] }), set: async () => {} } },
      tabs: { get: async (id) => tabs.get(id) || null },
      userScripts: { getScripts: async () => [], execute: async ({ js }) => { executed.push(js?.[0]?.code || ''); return [{ result: 'ran' }]; } },
      scripting: { executeScript: async ({ func, args }) => [{ result: vm.runInNewContext(`(${func.toString()})`, {
        window: {}, MouseEvent: class { constructor(type) { this.type = type; } },
        document: { hasFocus: () => false, querySelector: () => domEl, getElementById: (id) => byId[id] || null },
      })(...args) }] },
    },
  });
  return { ctx, executed };
}

test('browser_js on non-localhost tab blocks localhost/127.0.0.1/[::1], file://, showOpenFilePicker, and input[type=file].click()', async () => {
  for (const [payload, pat] of [
    ["fetch('http://localhost:8790/api/files/1')", /localhost/i],
    ["fetch('https://localhost/secret')", /localhost/i],
    ["fetch('http://127.0.0.1:8790/health')", /localhost/i],
    ["fetch('https://[::1]:3000/token')", /localhost/i],
    ["fetch('file:///etc/passwd')", /file:\/\//i],
    ['window.showOpenFilePicker()', /showOpenFilePicker/i],
    ["document.querySelector('input[type=file]').click()", /input\[type=file\]/i],
    ['document.querySelector(\'input[type="file"]\')?.click()', /input\[type=file\]/i],
    ["const i = document.createElement('input'); i.type = 'file'; i.click();", /input\[type=file\]/i],
  ]) {
    const h = makeHarness({ tabUrl: 'https://example.com/form' });
    await assert.rejects(() => h.ctx.RUN.browser_js({ tab: 77, code: payload }), pat, `expected block for: ${payload}`);
    assert.equal(h.executed.length, 0);
  }
  for (const safe of ['document.title', "fetch('https://example.com/api/items')", "fetch('https://localhost.example.com/api')", "document.querySelector('button.submit').click()", "Boolean(document.querySelector('input[type=file]'))"]) {
    const h = makeHarness({ tabUrl: 'https://example.com/form' });
    assert.equal(await h.ctx.RUN.browser_js({ tab: 77, code: safe }), 'ran');
    assert.equal(h.executed.length, 1);
  }
});

test('browser_js allows localhost origin tabs and rejects lookalike hosts', async () => {
  for (const localUrl of ['http://localhost:8790/', 'http://127.0.0.1:3000/app', 'https://[::1]:8443/view', 'http://demo.localhost:5173/']) {
    const h = makeHarness({ tabUrl: localUrl });
    assert.equal(h.ctx.isLocalhostUrl(localUrl), true);
    assert.equal(await h.ctx.RUN.browser_js({ tab: 77, code: "fetch('http://localhost:8790/health')" }), 'ran');
    assert.equal(h.executed.length, 1);
  }
  const { isLocalhostUrl } = makeHarness().ctx;
  assert.equal(isLocalhostUrl('https://localhost.evil.com/'), false);
  assert.equal(isLocalhostUrl('https://127.0.0.1.evil.com/'), false);
  assert.equal(isLocalhostUrl('file:///Users/you/index.html'), false);
});

test('browser_click refuses <input type="file"> and labels targeting one while allowing normal elements', async () => {
  const mkNode = (tagName, extra = {}) => {
    const events = []; let clicks = 0;
    return { tagName, events, get clicks() { return clicks; }, getAttribute: (k) => extra.attrs?.[k] ?? '', closest: (s) => (s === 'label' ? extra.closestLabel || null : null), querySelector: (s) => (s.includes('file') ? extra.nestedFile || null : null), dispatchEvent: (e) => { events.push(e.type); return true; }, click: () => { clicks++; }, ...extra };
  };
  const fileEl = mkNode('INPUT', { type: 'file' });
  const cases = [
    [mkNode('INPUT', { type: 'file' }), {}],
    [mkNode('LABEL', { htmlFor: 'up', attrs: { for: 'up' } }), { up: fileEl }],
    [mkNode('LABEL', { control: fileEl }), {}],
    [mkNode('LABEL', { nestedFile: fileEl }), {}],
    [mkNode('SPAN', { closestLabel: mkNode('LABEL', { htmlFor: 'up' }) }), { up: fileEl }],
  ];
  for (const [domEl, byId] of cases) {
    const h = makeHarness({ domEl, byId });
    await assert.rejects(() => h.ctx.RUN.browser_click({ tab: 77, i: 1 }), /Refused to click a file input/i);
    assert.equal(domEl.clicks, 0); assert.deepEqual(domEl.events, []);
  }
  for (const domEl of [mkNode('BUTTON'), mkNode('LABEL', { htmlFor: 'name', control: mkNode('INPUT', { type: 'text' }) })]) {
    const h = makeHarness({ domEl });
    assert.equal(await h.ctx.RUN.browser_click({ tab: 77, i: 1 }), 'Clicked.');
    assert.equal(domEl.clicks, 1);
  }
});
