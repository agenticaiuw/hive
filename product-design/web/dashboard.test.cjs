const { readFileSync } = require('node:fs');
const { runInNewContext } = require('node:vm');
const assert = require('node:assert/strict');
const { test } = require('node:test');

const page = readFileSync(require('node:path').join(__dirname, 'index.html'), 'utf8');
// Use the actual inline renderer and chat pagination code without starting the dashboard.
const chatScript = page.slice(page.indexOf('const esc ='), page.indexOf('const WHERE ='));

function dashboard() {
  let parsed = 0;
  let response = [];
  let html = '';
  const scroll = { scrollHeight: 600, clientHeight: 300, scrollTop: 120 };
  const display = {
    set innerHTML(value) { html = value; scroll.scrollHeight = 600 + value.length; },
  };
  const context = {
    $: (selector) => selector === '#scroll' ? scroll : display,
    fetch: async () => response instanceof Error
      ? { ok: false, status: 503, json: async () => ({ error: response.message }) }
      : { ok: true, json: async () => response },
    JSON: {
      parse: (text) => { parsed++; return JSON.parse(text); },
      stringify: JSON.stringify,
    },
  };
  const chat = runInNewContext(chatScript + '\n({ renderChat, loadChat, loadOlder, seed(data, id, canLoadOlder = false) { rows = data; chat = id; older = canLoadOlder; }, setStatus(status) { state.tasks = [{ id: chat, status }]; } })', context);
  return {
    chat, scroll, get html() { return html; }, get parsed() { return parsed; },
    reply(data) { response = data; },
  };
}

test('idle polls skip rebuilding history and render status or log changes', async () => {
  const d = dashboard();
  d.chat.seed([{ id: 1, who: 'tool-item', text: '{"id":"test","tool":"fixture"}' }], 4);
  d.chat.setStatus('working');
  d.chat.renderChat(true);
  assert.equal(d.parsed, 1);
  assert.match(d.html, /class="typing"/);

  d.reply({ log: [] });
  await d.chat.loadChat();
  assert.equal(d.parsed, 1, 'an empty poll must not reparse prior tool rows');
  d.chat.setStatus('done');
  await d.chat.loadChat();
  assert.doesNotMatch(d.html, /class="typing"/);
  const parsedAfterStatus = d.parsed;

  d.reply({ log: [{ id: 2, who: 'done', text: 'Fixture finished' }] });
  await d.chat.loadChat();
  assert.match(d.html, /Fixture finished/);
  assert.ok(d.parsed > parsedAfterStatus);
});

test('loading older rows preserves scroll position relative to the transcript', async () => {
  const d = dashboard();
  d.chat.seed([{ id: 2, who: 'owner', text: 'Second message' }], 0, true);
  d.chat.renderChat(false);
  const startHeight = d.scroll.scrollHeight;
  d.reply([{ id: 1, who: 'owner', text: 'First message' }]);
  await d.chat.loadOlder();
  assert.ok(d.html.indexOf('First message') < d.html.indexOf('Second message'));
  assert.equal(d.scroll.scrollTop, 120 + d.scroll.scrollHeight - startHeight);
});

test('successful empty poll clears an earlier connection error', async () => {
  const d = dashboard();
  await d.chat.loadChat();
  assert.match(d.html, /icon\.png/);
  d.reply(new Error('Fixture offline'));
  await d.chat.loadChat();
  assert.match(d.html, /Fixture offline/);
  d.reply([]);
  await d.chat.loadChat();
  assert.match(d.html, /icon\.png/);
  assert.doesNotMatch(d.html, /Fixture offline/);
});
