const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { runInNewContext } = require('node:vm');
const path = require('node:path');
const moduleSource = fs.readFileSync(path.join(__dirname, '../../product-design/web/chat.js'), 'utf8');
const load = () => import('data:text/javascript;base64,' + Buffer.from(moduleSource).toString('base64'));

test('Enter submits, Shift+Enter and IME Enter preserve multiline composition', async () => {
  const { sendsOnEnter } = await load();
  assert.equal(sendsOnEnter({ key: 'Enter' }), true);
  assert.equal(sendsOnEnter({ key: 'Enter', shiftKey: true }), false);
  assert.equal(sendsOnEnter({ key: 'Enter', isComposing: true }), false);
  assert.equal(sendsOnEnter({ key: 'a' }), false);
});

test('file selection, drop, paste and removal share an upload queue that survives failures', async () => {
  const { attachments, MAX_ATTACHMENT } = await load();
  const element = () => ({ children: [], append(...children) { this.children.push(...children); }, replaceChildren(...children) { this.children = children; } });
  const priorDocument = global.document, priorReader = global.FileReader;
  global.document = { createElement: element, createTextNode: text => ({ text }) };
  global.FileReader = class { async readAsDataURL(file) { this.result = 'data:;base64,' + Buffer.from(await file.arrayBuffer()).toString('base64'); this.onload(); } };
  try {
    const events = {}, list = element(), picker = {}, errors = [], uploaded = [];
    let fail = true;
    const queue = attachments({ root: { addEventListener: (name, cb) => events[name] = cb }, picker, list, error: e => errors.push(e), upload: async (name, data) => { if (fail) throw Error('Offline'); uploaded.push([name, Buffer.from(data, 'base64').toString()]); return { path: `/files/${name}` }; } });
    picker.files = [new File(['text'], 'note.txt')]; picker.onchange();
    events.drop({ dataTransfer: { files: [new File(['image'], 'photo.png', { type: 'image/png' })] }, preventDefault() {} });
    events.paste({ clipboardData: { files: [new File(['paste'], 'pasted.png')] }, preventDefault() {} });
    events.paste({ clipboardData: { files: [], items: [{ kind: 'file', getAsFile: () => new File(['shot'], 'shot.png', { type: 'image/png' }) }] }, preventDefault() {} });
    assert.equal(queue.count, 4);
    picker.files = [{ size: MAX_ATTACHMENT + 1, name: 'huge.bin' }]; picker.onchange();
    assert.equal(errors.length, 1); assert.equal(queue.count, 4);
    const batch = queue.snapshot();
    await assert.rejects(queue.text(batch), /Offline/); assert.equal(queue.count, 4);
    fail = false;
    assert.equal(await queue.text(batch), 'Attachment: /files/note.txt\nAttachment: /files/photo.png\nAttachment: /files/pasted.png\nAttachment: /files/shot.png');
    assert.deepEqual(uploaded, [['note.txt', 'text'], ['photo.png', 'image'], ['pasted.png', 'paste'], ['shot.png', 'shot']]);
    await queue.text(batch); assert.equal(uploaded.length, 4, 'successful uploads are reused on retry');
    picker.files = [new File(['new'], 'new.txt')]; picker.onchange();
    queue.clear(batch); assert.equal(queue.count, 1, 'new attachments survive an in-flight send');
    list.children[0].children.at(-1).onclick(); assert.equal(queue.count, 0);
  } finally { global.document = priorDocument; global.FileReader = priorReader; }
});

test('Index My Life exposes opt-out exclusions, continuous sync, and clean single start action without depth tiers', async () => {
  const { LEARN_EXCLUSIONS, personalAuditCardHtml } = await load();
  const esc = s => String(s || '');
  assert.equal(LEARN_EXCLUSIONS.length, 4);
  const htmlOn = personalAuditCardHtml(true, [], '', esc);
  assert.ok(htmlOn.includes('Index My Life') && htmlOn.includes('Continuous sync: On') && htmlOn.includes('Start indexing') && !htmlOn.includes('Broad (~20 min)') && !htmlOn.includes('100×') && !htmlOn.includes('Sensitive'));
  const htmlOff = personalAuditCardHtml(true, ['finances'], '', esc, { continuous: false });
  assert.ok(htmlOff.includes('Continuous sync: Off') && htmlOff.includes('Exclude:') && htmlOff.includes('Focus or extra exclusions…'));
});

test('Knowledge Base renders free-form server categories without closed allowlists or boilerplate subtitles', async () => {
  const { factDomain, normalizeMemoryFacts, knowledgePageHtml } = await load();
  assert.equal(factDomain('facts', 'custom_key', 'commitments'), 'commitments');
  assert.equal(factDomain('facts', 'custom_key', 'research_notes'), 'research_notes');
  assert.equal(factDomain('facts', 'unclassified_key'), 'general');
  const mem = {
    profile: [
      { key: 'approval_policy', value: 'Ask before external sends', category: 'operating_style', exposures: 12, acks: 5, utility: 0.35 },
      { key: 'coffee_pref', value: 'Pour-over', category: 'habits_prefs', exposures: 4, acks: 0, utility: 0.11 },
    ],
    contacts: [{ id: 1, name: 'Sam', relation: 'Collaborator', exposures: 2, acks: 1 }],
    playbooks: [],
  };
  const facts = normalizeMemoryFacts(mem);
  assert.equal(facts[0].domain, 'operating_style'); assert.equal(facts[0].acks, 5); assert.equal(facts[0].exposures, 12);
  const esc = s => String(s || '');
  const htmlAll = knowledgePageHtml({ mem, objects: [], kinds: [], creds: [], tab: 'all', query: '', openId: '', learnOpen: false, learnSteps: [], learnFocus: '', addCredOpen: false, credQuery: '', now: 0, ago: () => '', scopeName: x => x, esc });
  assert.ok(htmlAll.includes('Operating style') && htmlAll.includes('Habits prefs') && htmlAll.includes('Saved Logins'));
  assert.ok(!htmlAll.includes('CoALA/Letta') && !htmlAll.includes('TTL-aware') && !htmlAll.includes('loaded JIT') && !htmlAll.includes('cold retrieval'));
  const htmlOp = knowledgePageHtml({ mem, objects: [], kinds: [], creds: [], tab: 'operating_style', query: '', openId: '', learnOpen: false, learnSteps: [], learnFocus: '', addCredOpen: false, credQuery: '', now: 0, ago: () => '', scopeName: x => x, esc });
  assert.ok(htmlOp.includes('5 acks · 12 shown'));
  const htmlHabits = knowledgePageHtml({ mem, objects: [], kinds: [], creds: [], tab: 'habits_prefs', query: '', openId: '', learnOpen: false, learnSteps: [], learnFocus: '', addCredOpen: false, credQuery: '', now: 0, ago: () => '', scopeName: x => x, esc });
  assert.ok(htmlHabits.includes('4 shown') && !htmlHabits.includes('0 acks'));
  // Clickable bi-directional usage history + Ambient Manager Decision Inbox / Undo / Research Backing.
  const { usageHistoryHtml, managerBtnHtml, knowledgeManagerHtml } = await load();
  const uHtml = usageHistoryHtml([{ kind: 'ack', task_id: 42, session_title: 'Build feature', trigger: 'end_turn', note: 'guided fix', at: 1000 }], false, 2000, () => '1s', esc);
  assert.ok(uHtml.includes('Build feature') && uHtml.includes('openChat(42)') && uHtml.includes('Open session'));
  const health = { rules: { active: 10, archived: 2 }, memories: { active: 25, archived: 4 }, open_decisions: [{ id: 7, title: 'Port conflict', scope: '', data: { summary: '8080 vs 9000', recommendation: 'keep_newer' } }], archived: { rules: [{ id: 3, text: 'Old rule' }], memories: [], objects: [] }, research_backing: [{ area: 'Active Acknowledgments', summary: 'Counts active acks.', sources: ['MemRL (2025)'] }] };
  assert.ok(managerBtnHtml(health).includes('Manager · 1'));
  const mHtml = knowledgeManagerHtml(health, true, 'research', false, x => x, esc);
  assert.ok(mHtml.includes('Port conflict') && mHtml.includes('resolveDecision(7') && mHtml.includes('MemRL (2025)'));
  const aHtml = knowledgeManagerHtml(health, true, 'archived', false, x => x, esc);
  assert.ok(aHtml.includes("restoreArchived('rule',3)"));
  // Proactive 1-click clarification cards + provider switch ONLY on errors (never on owner choices!) + Index My Life AI picker.
  const { clarifyNeedsHtml, isNeedsError, personalAuditCardHtml, autoAllowsHtml } = await load();
  const cHtml = clarifyNeedsHtml({ id: 9, has_view: true, needs_is_error: false, need: 'Choose UI placement', clarify: { options: [{ label: 'Quiet drawer', detail: 'Collapsed', recommended: true }, { label: 'Inline banner', detail: 'Always visible', recommended: false }] } }, 'Choose UI placement', esc, [{ id: 'codex', label: 'Codex', default: false }], true);
  assert.ok(cHtml.includes('Choose in Workspace') && cHtml.includes('Quiet drawer') && !cHtml.includes('★') && cHtml.includes('answerClarify(9,0)') && !cHtml.includes('Switch to Codex'));
  assert.ok(autoAllowsHtml([{ id: 1, title: 'mac_authenticate', scope: '' }], esc).includes('Mac admin password'));
  assert.equal(isNeedsError({ status: 'needs', why: 'Owner choice', need: 'Pick Option 1 or 2' }), false);
  const rHtml = clarifyNeedsHtml({ id: 11, agent_role: 'worker', status: 'needs', needs_is_error: true, why: 'Quota limit reached' }, 'Quota limit reached', esc, [{ id: 'antigravity', label: 'Antigravity', default: true }]);
  assert.ok(rHtml.includes('Switch to Antigravity') && rHtml.includes('switchTaskProvider(11'));
  const pHtml = personalAuditCardHtml(true, [], '', esc, { providers: [{ id: 'antigravity', label: 'Antigravity', signed_in: true, default: true, default_model: 'gemini-4-neon' }], models: { antigravity: ['gemini-4-neon'] }, efforts: { antigravity: { 'gemini-4-neon': ['low', 'medium', 'high', 'xhigh'] } }, provider: 'antigravity', model: 'gemini-4-neon', effort: 'max' });
  assert.ok(pHtml.includes('setLearnAi') && pHtml.includes('gemini-4-neon') && pHtml.includes('Extra high') && !pHtml.includes('>Max<'));
  // Rules sorting, Slide-Over Usage Inspector with contrastive diffs, and Chat Influence Disclosure.
  const { sortRules, usageDrawerHtml, influenceMsgHtml } = await load();
  const sampleRules = [{ id: 1, exposures: 50, acks: 0, fails: 0 }, { id: 2, exposures: 10, acks: 8, fails: 0 }, { id: 3, exposures: 0, acks: 0, fails: 2 }];
  assert.deepEqual(sortRules(sampleRules, 'shown').map(r => r.id), [1, 2, 3]);
  assert.deepEqual(sortRules(sampleRules, 'acked').map(r => r.id), [2, 1, 3]);
  assert.deepEqual(sortRules(sampleRules, 'noise').map(r => r.id), [1, 3, 2]);
  assert.deepEqual(sortRules(sampleRules, 'failed').map(r => r.id), [3, 1, 2]);
  const drHtml = usageDrawerHtml({ id: 4, scope: '', text: 'Always verify', exposures: 12, acks: 3 }, [{ kind: 'influence', task_id: 9, session_title: 'Deploy', default_action: 'skip check', changed_to: 'ran full suite', at: 1000 }], false, 2000, () => '1s', () => 'Global', esc);
  assert.ok(drHtml.includes('Would have: skip check') && drHtml.includes('Changed to: ran full suite') && drHtml.includes('openChat(9)'));
  const infHtml = influenceMsgHtml({ text: JSON.stringify({ items: [{ kind: 'rule', id: 4, default_action: 'used stub', changed_to: 'verified live' }] }) }, esc);
  assert.ok(infHtml.includes('Adjusted by R4') && infHtml.includes('used stub') && infHtml.includes('verified live'));
});

// Run the dashboard's inline Activity and pagination code against a minimal display.
async function activityView(id = 4) {
  const page = fs.readFileSync(path.join(__dirname, '../../product-design/web/index.html'), 'utf8');
  const inline = page.slice(page.indexOf('const esc ='), page.indexOf("$('#scroll').onscroll"));
  const scroll = { scrollHeight: 600, clientHeight: 300, scrollTop: 120 };
  const prompt = { value: 'unsent draft' };
  const stats = { parses: 0, renders: 0, sidebar: 0, html: '' };
  const display = {
    set innerHTML(html) { stats.html = html; stats.renders++; scroll.scrollHeight = 600 + html.length; },
  };
  const sandbox = {
    ...await load(), id,
    $: selector => ({ '#view': display, '#scroll': scroll, '#prompt': prompt })[selector],
    JSON: { parse(text) { stats.parses++; return JSON.parse(text); }, stringify: JSON.stringify },
    renderSubRail() { stats.sidebar++; },
    renderObjectiveDash() { display.innerHTML = 'Workspace'; },
    renderSessionTasks() { display.innerHTML = 'Tasks'; },
    async fetch(url) {
      if (url === '/api/drafts') return { ok: true, json: async () => ({}) };
      if (sandbox.reply instanceof Error) throw sandbox.reply;
      return { ok: true, json: async () => sandbox.reply };
    },
  };
  const chat = runInNewContext(inline + `
    view = 'chat'; chat = id; panes[id] = 'chat';
    ({
      loadChat, loadOlder, opened, byId, state,
      get subagents() { return subagents; },
      switchPane(p) { gen++; panes[chat] = p; viewSig = null; },
      switchChat(next) { chat = next; rows = []; older = false; this.switchPane('chat'); }
    })`, sandbox);
  return {
    chat, stats, scroll, prompt,
    poll(reply) { sandbox.reply = reply; return chat.loadChat(); },
    earlier(reply) { sandbox.reply = reply; return chat.loadOlder(); },
  };
}

test('idle activity skips tool parsing while refreshing subagents, speaker labels and status', async () => {
  const { chat, stats, prompt, poll } = await activityView();
  chat.byId.set(4, { status: 'working' });
  const tool = { id: 1, who: 'tool-item', text: '{"id":"test","tool":"fixture","output":"ok"}' };
  await poll({ log: [tool, { id: 2, task_id: 7, who: 'agent', text: 'A reply' }] });
  assert.equal(stats.parses, 1);
  assert.match(stats.html, /class="typing"/);
  chat.opened.add(1);
  await poll({ log: [], subagents: [{ id: 3 }] });
  assert.equal(stats.parses, 1);
  assert.equal(stats.renders, 1);
  assert.equal(stats.sidebar, 2);
  assert.equal(chat.subagents[0].id, 3);
  chat.byId.set(7, { agent_role: 'external', agent_name: 'codex:fixture' });
  await poll({ log: [] });
  assert.match(stats.html, /Codex/);
  assert.match(stats.html, /class="steps" open/);
  chat.byId.set(4, { status: 'done' });
  await poll({ log: [] });
  assert.doesNotMatch(stats.html, /class="typing"/);
  await poll({ log: [{ id: 3, who: 'done', text: 'Finished' }] });
  assert.match(stats.html, /Finished/);
  for (const pane of ['dashboard', 'tasks']) {
    chat.switchPane(pane);
    await poll({ log: [] });
    assert.equal(stats.html, pane === 'dashboard' ? 'Workspace' : 'Tasks');
    chat.switchPane('chat');
    await poll({ log: [] });
    assert.match(stats.html, /Finished/);
  }
  assert.equal(prompt.value, 'unsent draft');
});

test('earlier activity preserves scroll position and updates history availability on empty pages', async () => {
  const { stats, scroll, poll, earlier } = await activityView();
  await poll({ log: [{ id: 2, who: 'owner', text: 'Second message' }], has_older: true });
  const height = scroll.scrollHeight;
  await earlier({ log: [{ id: 1, who: 'owner', text: 'First message' }], has_older: true });
  assert.match(stats.html, /First message.*Second message/);
  assert.equal(scroll.scrollTop, 120 + scroll.scrollHeight - height);
  assert.match(stats.html, /Load earlier activity/);
  await earlier({ log: [], has_older: false });
  assert.doesNotMatch(stats.html, /Load earlier activity/);
});

test('switching sessions with equal row counts replaces the previous activity', async () => {
  const { chat, stats, poll } = await activityView();
  await poll({ log: [{ id: 1, who: 'owner', text: 'First session' }] });
  chat.switchChat(5);
  await poll({ log: [{ id: 2, who: 'owner', text: 'Second session' }] });
  assert.match(stats.html, /Second session/);
  assert.doesNotMatch(stats.html, /First session/);
});

test('empty activity recovers from connection errors and reflects planner status', async () => {
  const { chat, stats, poll } = await activityView(0);
  await poll([]);
  assert.match(stats.html, /icon\.png/);
  await poll(new Error('Offline'));
  assert.match(stats.html, /Offline/);
  await poll([]);
  assert.doesNotMatch(stats.html, /Offline/);
  assert.match(stats.html, /icon\.png/);
  chat.state.planning = true;
  await poll([]);
  assert.match(stats.html, /class="typing"/);
});
