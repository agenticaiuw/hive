const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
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
    assert.equal(queue.count, 3);
    picker.files = [{ size: MAX_ATTACHMENT + 1, name: 'huge.bin' }]; picker.onchange();
    assert.equal(errors.length, 1); assert.equal(queue.count, 3);
    const batch = queue.snapshot();
    await assert.rejects(queue.text(batch), /Offline/); assert.equal(queue.count, 3);
    fail = false;
    assert.equal(await queue.text(batch), 'Attachment: /files/note.txt\nAttachment: /files/photo.png\nAttachment: /files/pasted.png');
    assert.deepEqual(uploaded, [['note.txt', 'text'], ['photo.png', 'image'], ['pasted.png', 'paste']]);
    await queue.text(batch); assert.equal(uploaded.length, 3, 'successful uploads are reused on retry');
    picker.files = [new File(['new'], 'new.txt')]; picker.onchange();
    queue.clear(batch); assert.equal(queue.count, 1, 'new attachments survive an in-flight send');
    list.children[0].children.at(-1).onclick(); assert.equal(queue.count, 0);
  } finally { global.document = priorDocument; global.FileReader = priorReader; }
});

test('Learn About Me uses 5 universal data boundaries with time estimates and no 100x/Sensitive/subtitle slop', async () => {
  const { DEFAULT_LEARN_STEPS, learnStepsForDepth, personalAuditCardHtml } = await load();
  const esc = s => String(s || '');
  assert.equal(DEFAULT_LEARN_STEPS.length, 5);
  const htmlBroad = personalAuditCardHtml(true, DEFAULT_LEARN_STEPS, '', 'thorough', esc);
  assert.ok(htmlBroad.includes('Broad (~20 min)') && htmlBroad.includes('Thorough (~1–2 hr)') && htmlBroad.includes('Deep (~3–6 hr)'));
  assert.ok(!htmlBroad.includes('100×') && !htmlBroad.includes('1,000×') && !htmlBroad.includes('10,000×') && !htmlBroad.includes('Sensitive'));
  const deepSteps = learnStepsForDepth('total', DEFAULT_LEARN_STEPS);
  assert.ok(deepSteps.every(s => s.enabled), 'Deep must enable all 5 sources by default');
  const htmlDeep = personalAuditCardHtml(true, deepSteps, '', 'total', esc);
  assert.ok(htmlDeep.includes('Photos & media libraries') && htmlDeep.includes('Finances & receipts') && htmlDeep.includes('Strictly read-only') && htmlDeep.includes('Start (~3–6 hr)'));
  assert.ok(htmlDeep.includes('Optional focus…'));
});

test('Knowledge Base renders 6 operational categories without boilerplate subtitles and trusts server categories', async () => {
  const { KB_DOMAINS, factDomain, normalizeMemoryFacts, knowledgePageHtml } = await load();
  assert.deepEqual(KB_DOMAINS.map(d => d.id), ['operating_style', 'commitments', 'environment', 'people_orgs', 'biography', 'habits_prefs', 'contacts', 'playbooks', 'vault']);
  assert.equal(factDomain('facts', 'custom_key', 'commitments'), 'commitments');
  assert.equal(factDomain('facts', 'hometown', 'biography'), 'biography');
  assert.equal(factDomain('facts', 'unclassified_key'), 'habits_prefs');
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
  const htmlAll = knowledgePageHtml({ mem, objects: [], kinds: [], creds: [], tab: 'all', query: '', openId: '', learnOpen: false, learnSteps: [], learnFocus: '', learnDepth: 'thorough', addCredOpen: false, credQuery: '', now: 0, ago: () => '', scopeName: x => x, esc });
  assert.ok(htmlAll.includes('Working Style & Guardrails') && htmlAll.includes('Commitments & Schedules') && htmlAll.includes('Background & Life History'));
  assert.ok(!htmlAll.includes('CoALA/Letta') && !htmlAll.includes('TTL-aware') && !htmlAll.includes('loaded JIT') && !htmlAll.includes('cold retrieval'));
  const htmlOp = knowledgePageHtml({ mem, objects: [], kinds: [], creds: [], tab: 'operating_style', query: '', openId: '', learnOpen: false, learnSteps: [], learnFocus: '', learnDepth: 'thorough', addCredOpen: false, credQuery: '', now: 0, ago: () => '', scopeName: x => x, esc });
  assert.ok(htmlOp.includes('5 acks · 12 shown'));
  const htmlHabits = knowledgePageHtml({ mem, objects: [], kinds: [], creds: [], tab: 'habits_prefs', query: '', openId: '', learnOpen: false, learnSteps: [], learnFocus: '', learnDepth: 'thorough', addCredOpen: false, credQuery: '', now: 0, ago: () => '', scopeName: x => x, esc });
  assert.ok(htmlHabits.includes('4 shown') && !htmlHabits.includes('0 acks'));
});
