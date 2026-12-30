// @synthesis: Retargeted web dashboard regression suite from retired legacy product-design/web/ shell to shared Svelte 5 app (product-design/app/src/) while preserving all standalone HTML tool tests.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

const WEB_DIR = path.join(__dirname, '../../apps/ui/web');
const APP_DIR = path.join(__dirname, '../../apps/ui');
const APP_SRC = path.join(APP_DIR, 'src');

function readAllSrc(dir, out = []) {
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, ent.name);
    if (ent.isDirectory()) readAllSrc(full, out);
    else if (/\.(svelte|ts|css)$/.test(ent.name) && !ent.name.endsWith('.test.ts')) {
      out.push({ rel: path.relative(APP_SRC, full), text: fs.readFileSync(full, 'utf8') });
    }
  }
  return out;
}

test('Enter submits, Shift+Enter and IME Enter preserve multiline composition', async () => {
  const { sendsOnEnter } = await import(pathToFileURL(path.join(__dirname, 'chat-utils.js')).href);
  assert.equal(sendsOnEnter({ key: 'Enter' }), true);
  assert.equal(sendsOnEnter({ key: 'Enter', shiftKey: true }), false);
  assert.equal(sendsOnEnter({ key: 'Enter', isComposing: true }), false);
  assert.equal(sendsOnEnter({ key: 'a' }), false);
});

test('Hive panel totals follow the visible session through filtering, completion and refresh', () => {
  const html = fs.readFileSync(path.join(WEB_DIR, 'mcp-tasks.html'), 'utf8');
  const el = {}, world = { window: {}, document: { getElementById: id => el[id] ??= { setAttribute() {} } } };
  const part = (from, to) => html.slice(html.indexOf(from), html.indexOf(to, html.indexOf(from)));
  vm.runInNewContext(part('const $=', '/*HIVE_KIT_VIZ*/') + part('function setDisplay(', 'async function callPanel') + part("$('filters').onclick", "$('ref').onclick") + 'function notifySize(){}', world);
  const tasks = Array.from({ length: 71 }, (_, id) => ({ id, status: id < 55 ? 'done' : 'idle' }));
  tasks.push({ id: 75, status: 'dropped' }, { id: 76, status: 'open', agent_name: 'codex:other' });
  const refresh = () => world.render({ session: 'here', tasks });
  const count = () => (el.rows.innerHTML.match(/data-done=/g) || []).length;
  const pick = id => el.filters.onclick({ target: { id, matches: () => true } });
  refresh();
  assert.deepEqual([el.all.textContent, el.open.textContent, el.completed.textContent, count()], ['All 71', 'Open 16', 'Completed 55', 71]);
  pick('open'); assert.equal(count(), 16);
  tasks[55].status = 'done'; refresh(); assert.equal(count(), 15);
  pick('completed'); assert.equal(count(), 56);
  pick('all'); assert.equal(count(), 71);
  const row = world.rowHtml({ status: 'done', title: 'Review', outcome: 'Full result' });
  assert.match(row, /<details><summary>.*Review.*<\/summary>.*Full result.*<\/details>/);
  el.panel = { classList: { toggle() {} } };
  world.applyContext({ displayMode: 'inline' });
  assert.equal(el.panel.open, false);
  el.panel.open = true;
  refresh(); world.applyContext({ displayMode: 'inline' });
  assert.equal(el.panel.open, true);
  el.panel.open = false;
  world.applyContext({ displayMode: 'fullscreen' });
  assert.ok(el.panel.open && el.totals.hidden);
});

test('Standalone HTML tools (mcp-tasks, knowledge, hive-kit, setup, codex-panel) remain intact and waiting_on renders Up next', () => {
  for (const keep of ['knowledge.html', 'hive-kit.html', 'setup.html', 'mcp-tasks.html', 'codex-panel.html']) {
    assert.ok(fs.existsSync(path.join(WEB_DIR, keep)), `standalone HTML ${keep} must remain intact`);
  }
  const kbHtml = fs.readFileSync(path.join(WEB_DIR, 'knowledge.html'), 'utf8');
  assert.ok(kbHtml.includes('Context Summary') && !kbHtml.includes("['transcripts','Transcriptions'") && !kbHtml.includes('data-native="hive://memory/vault"'));
  assert.ok(kbHtml.includes("mod&&e.key.toLowerCase()==='k'") && kbHtml.includes('class="kb-kbd"'));
  assert.ok(!/Life Coach|Stage in Life Coach|\/api\/life\/|life_planner|coach_sources/i.test(kbHtml));

  const mcpHtml = fs.readFileSync(path.join(WEB_DIR, 'mcp-tasks.html'), 'utf8');
  assert.ok(mcpHtml.includes('class="mcp-img"') && mcpHtml.includes('openMcpLightbox'));
  const mEl = {}, mWorld = { window: {}, document: { getElementById: id => mEl[id] ??= { setAttribute() {} } } };
  const mPart = (a, b) => mcpHtml.slice(mcpHtml.indexOf(a), mcpHtml.indexOf(b, mcpHtml.indexOf(a)));
  vm.runInNewContext(mPart('const $=', '/*HIVE_KIT_VIZ*/') + mPart('function setDisplay(', 'async function callPanel') + 'function notifySize(){}', mWorld);
  mWorld.render({ session: 's1', tasks: [{ id: 19, title: 'Build API', status: 'working' }, { id: 20, title: 'Deploy UI', status: 'waiting_on', depends_on: 19 }] });
  assert.ok(mEl.rows.innerHTML.includes('◷ Up next') && mEl.rows.innerHTML.includes('Up next — after Build API') && !String(mEl['needs-bar'].innerHTML || '').includes('Deploy UI'));
});

test('Retired legacy web dashboard shell is removed and shared Svelte 5 app enforces core UI invariants', () => {
  for (const retired of ['index.html', 'chat.js', 'panels.js', 'app.css', 'calm-rail-v5.js', 'calm-rail-v5.css', 'composer-inline.js', 'trace-craft.js', 'focus.js', 'planner.html', 'life-os.html', 'catchup.html']) {
    assert.ok(!fs.existsSync(path.join(WEB_DIR, retired)), `retired legacy web file ${retired} must stay deleted`);
  }
  const files = readAllSrc(APP_SRC);
  assert.ok(files.length >= 20, 'expected shared Svelte 5 app source files');
  for (const { rel, text } of files) {
    assert.ok(!/Life Coach|Stage in Life Coach|\/api\/life\/|life_planner|coach_sources/i.test(text), `Life Coach reference leaked in ${rel}`);
    assert.ok(!/toggleCalmRailV5|Classic layout|Switch to Classic|layout-toggle/i.test(text), `legacy layout toggle leaked in ${rel}`);
  }
  const topBar = fs.readFileSync(path.join(APP_SRC, 'components/shell/TopBar.svelte'), 'utf8');
  const sidebar = fs.readFileSync(path.join(APP_SRC, 'components/shell/Sidebar.svelte'), 'utf8');
  const detail = fs.readFileSync(path.join(APP_SRC, 'components/inspector/TaskDetailView.svelte'), 'utf8');
  const lightbox = fs.readFileSync(path.join(APP_SRC, 'components/shared/ImageLightbox.svelte'), 'utf8');
  const timeline = fs.readFileSync(path.join(APP_SRC, 'components/views/PromptTimeline.svelte'), 'utf8');
  const review = fs.readFileSync(path.join(APP_SRC, 'components/inspector/StructuredReviewCard.svelte'), 'utf8');
  const appCss = fs.readFileSync(path.join(APP_SRC, 'styles/app.css'), 'utf8');
  const tokensCss = fs.readFileSync(path.join(APP_SRC, 'styles/tokens.css'), 'utf8');

  assert.ok(topBar.includes("'Prompts'") && topBar.includes("'Not started'") && topBar.includes("'In progress'") && topBar.includes("'Done'"));
  assert.ok(sidebar.includes('data-nav-home="1"') && sidebar.includes('data-nav-addons="1"') && sidebar.includes('data-sidebar-seg="projects"') && sidebar.includes('data-sidebar-seg="sessions"'));
  assert.ok(!detail.includes('outcome-frame') && detail.includes('data-legacy-html-fallback') && detail.includes('⌘E') && detail.includes('⌘L') && detail.includes('<span>Updates</span>') && detail.includes('New update available') && !detail.includes('outcome/view?rev='));
  assert.ok(lightbox.includes('data-lb-prev="1"') && lightbox.includes('data-lb-next="1"') && lightbox.includes('data-lb-count="1"') && lightbox.includes('data-lb-quote="1"'));
  assert.ok(timeline.includes('data-prompt-timeline="1"') && !timeline.includes('>You<') && !timeline.includes('v5-tl-replies'));
  assert.ok(review.includes('data-structured-review=') && review.includes('data-clarify-option='));
  assert.ok(!/text-transform\s*:\s*uppercase|gradient\(|@keyframes\s+pulse/i.test(appCss + '\n' + tokensCss));
});
