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
  assert.ok(htmlOp.includes('5 acks / 12 shown'));
  const htmlHabits = knowledgePageHtml({ mem, objects: [], kinds: [], creds: [], tab: 'habits_prefs', query: '', openId: '', learnOpen: false, learnSteps: [], learnFocus: '', addCredOpen: false, credQuery: '', now: 0, ago: () => '', scopeName: x => x, esc });
  assert.ok(htmlHabits.includes('4 shown') && !htmlHabits.includes('0 acks'));
  // Clickable bi-directional usage history + Ambient Manager Decision Inbox / Undo / Research Backing.
  const { usageHistoryHtml, managerBtnHtml, knowledgeManagerHtml } = await load();
  const uHtml = usageHistoryHtml([{ kind: 'ack', task_id: 42, session_title: 'Build feature', trigger: 'end_turn', note: 'guided fix', at: 1000 }], false, 2000, () => '1s', esc);
  assert.ok(uHtml.includes('Build feature') && uHtml.includes('openChat(42)') && uHtml.includes('Open session'));
  const health = { rules: { active: 10, archived: 2 }, memories: { active: 25, archived: 4 }, open_decisions: [{ id: 7, title: 'Port conflict', scope: '', data: { summary: '8080 vs 9000', recommendation: 'keep_newer' } }], archived: { rules: [{ id: 3, text: 'Old rule' }], memories: [], objects: [] }, research_backing: [{ area: 'Active Acknowledgments', summary: 'Counts active acks.', sources: ['MemRL (2025)'] }] };
  assert.ok(managerBtnHtml(health).includes('Manager (1)'));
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
  const failed = { id: 12, agent_role: 'worker', provider: 'codex', needs_is_error: true };
  const providers = [{ id: 'antigravity', label: 'Antigravity', default: true }, { id: 'codex', label: 'Codex' }];
  const retry = clarifyNeedsHtml(failed, 'Request rejected', esc, providers);
  assert.match(retry, /switchTaskProvider\(12,&quot;codex&quot;\)">Retry with Codex/);
  assert.ok(retry.indexOf('Retry with Codex') < retry.indexOf('Switch to Antigravity'));
  assert.ok(!retry.includes('Switch to Codex'));
  assert.equal(clarifyNeedsHtml({ ...failed, agent_role: 'external' }, 'Error', esc, providers), '<div>Error</div>');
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
  assert.ok(infHtml.includes('Adjusted by 1 rule/memory') && !infHtml.includes('R4') && infHtml.includes('used stub') && infHtml.includes('verified live') && infHtml.includes("openHiveTarget('hive://settings?tab=rules')") && infHtml.includes('Open ›'));
  const infRichHtml = influenceMsgHtml({
    text: JSON.stringify({
      items: [
        { kind: 'rule', id: 12, title: 'Verify builds live', default_action: 'assumed green', changed_to: 'ran full suite' },
        { kind: 'memory', id: 7, title: 'Preferred editor', default_action: 'used nano', changed_to: 'opened Neovim' },
        { kind: 'memory', id: 8, default_action: 'used light theme', changed_to: 'kept dark theme' },
      ],
    }),
  }, esc);
  assert.ok(infRichHtml.includes('Adjusted by 3 rules & memories') && infRichHtml.includes('Verify builds live') && infRichHtml.includes('Preferred editor') && infRichHtml.includes('Knowledge Base') && infRichHtml.includes('Would have:') && infRichHtml.includes('Changed to:') && infRichHtml.includes("openHiveTarget('hive://settings?tab=rules')") && infRichHtml.includes("openHiveTarget('hive://knowledge?tab=facts')") && !infRichHtml.includes('R12') && !infRichHtml.includes('M7'));
});

test('Workspace keeps unread replies visible and Logs keep full two-way replies (R315)', async () => {
  const { sessionContent, splitWorkspaceReplies, stripTrailingEndTurn } = await load();
  const rows = [
    { id:1,task_id:1,who:'session input',text:'Setup' },
    { id:2,task_id:1,who:'agent',text:'First' },
    { id:3,task_id:1,who:'owner',text:'Follow up' },
    { id:4,task_id:1,who:'model input',text:'Question' },
    { id:5,task_id:1,who:'agent',text:'**Advice**\n- Point one\n{"done":true}' },
    { id:6,task_id:1,who:'done',text:'**Advice**\n- Point one' },
    { id:7,task_id:1,who:'agent',text:'Verified live' },
    { id:8,task_id:1,who:'progress',text:'Checking' },
    { id:9,task_id:1,who:'done',text:'Review complete' },
  ];
  const { replies, logs } = sessionContent({id:1}, rows);
  assert.deepEqual(replies.map(r=>r.text),['Verified live','**Advice**\n- Point one','First']);
  assert.deepEqual(logs.map(r=>r.id),[1,2,3,5,7,8,9]);
  const split = splitWorkspaceReplies(rows, replies);
  assert.deepEqual(split.visible.map(r=>r.id), [5, 7]);
  assert.deepEqual(split.earlier.map(r=>r.id), [2]);
  assert.equal(sessionContent({id:1, mode:'external'}, rows).logs, rows);
  assert.equal(stripTrailingEndTurn('{"ok":true}'),'{"ok":true}');
  assert.equal(rows.length,9);
});
test('Decision buttons only select and leave one main reply field', async () => {
  const { decisionHtml } = await load();
  const task = {need:'Which one?', why:'Choose a color', clarify:{options:[{label:'Gold',recommended:true},{label:'Blue'}]}};
  const html = decisionHtml(task,1,String);
  assert.match(html,/Choose a color/);
  assert.match(html,/data-option="1" aria-pressed="true"/);
  assert.doesNotMatch(html,/<input|<textarea|onclick=/);
  assert.doesNotMatch(decisionHtml(task,null,String),/aria-pressed="true"/);
});
test('Life Coach accepts follow-ups and never clears a newer draft on acknowledgement', async () => {
  const html = fs.readFileSync(path.join(__dirname,'../../product-design/web/planner.html'),'utf8');
  const world = { calls: [], ta:{value:'First',style:{},focus(){}}, viewMode:'memory',
    window:{hive:{clearDraft(){}},addEventListener(){}}, LP:{running:true}, renderBar(){}, setTimeout(){},clearTimeout(){} };
  world.act = p => { world.calls.push(p); };
  world.$ = name => name === 's-in' ? world.ta : null;
  const vm = require('node:vm');
  vm.runInNewContext(html.slice(html.indexOf('const receipts='),html.indexOf('function renderBar()')),world);
  world.runCoach(world.ta.value);
  assert.equal(world.ta.value,'');
  world.viewMode='horizon';
  world.ta.value='Second';
  world.runCoach(world.ta.value);
  assert.deepEqual(world.calls.map(x=>x.instruction),['First','Second']);
  assert.equal(world.calls[1].horizon,'horizon');
  world.ta.value='Editing';
  world.coachReceipt({id:world.calls[1].receipt,ok:true,queued:true});
  world.coachReceipt({id:world.calls[0].receipt,ok:false});
  assert.equal(world.ta.value,'Editing');
});
test('A current question lives next to the Workspace composer, with past requests retained',async()=>{
  const {sessionContent,decisionHtml}=await load();
  const task={id:9,status:'needs',why:'Device unreachable',need:'Connect the device.'};
  const rows=[{id:1,who:'needs you',text:'Older request'},{id:2,who:'needs you',text:task.need}];
  assert.deepEqual(sessionContent(task,rows).logs.map(r=>r.id),[1]);
  assert.deepEqual(sessionContent({...task,status:'done'},rows).logs,rows);
  assert.equal(decisionHtml(task,null,String),'<strong>Connect the device.</strong><div>Device unreachable</div>');
});

test('Hive panel totals follow the visible session through filtering, completion and refresh', () => {
  const html = fs.readFileSync(path.join(__dirname,'../../product-design/web/mcp-tasks.html'),'utf8');
  const el = {}, world = {window:{},document:{getElementById:id=>el[id]??={setAttribute(){}}}};
  const part = (from,to) => html.slice(html.indexOf(from),html.indexOf(to,html.indexOf(from)));
  require('node:vm').runInNewContext(part('const $=','/*HIVE_KIT_VIZ*/')+part('function setDisplay(','async function callPanel')+part("$('filters').onclick","$('ref').onclick")+'function notifySize(){}',world);
  const tasks = Array.from({length:71},(_,id)=>({id,status:id<55?'done':'idle'}));
  tasks.push({id:75,status:'dropped'},{id:76,status:'open',agent_name:'codex:other'});
  const refresh = () => world.render({session:'here',tasks});
  const count = () => (el.rows.innerHTML.match(/data-done=/g)||[]).length;
  const pick = id => el.filters.onclick({target:{id,matches:()=>true}});
  refresh();
  assert.deepEqual([el.all.textContent,el.open.textContent,el.completed.textContent,count()],['All 71','Open 16','Completed 55',71]);
  pick('open'); assert.equal(count(),16);
  tasks[55].status='done'; refresh(); assert.equal(count(),15);
  pick('completed'); assert.equal(count(),56);
  pick('all'); assert.equal(count(),71);
  const row=world.rowHtml({status:'done',title:'Review',outcome:'Full result'});
  assert.match(row,/<details><summary>.*Review.*<\/summary>.*Full result.*<\/details>/);
  el.panel={classList:{toggle(){}}};
  world.applyContext({displayMode:'inline'});
  assert.equal(el.panel.open,false);
  el.panel.open=true;
  refresh(); world.applyContext({displayMode:'inline'});
  assert.equal(el.panel.open,true);
  el.panel.open=false;
  world.applyContext({displayMode:'fullscreen'});
  assert.ok(el.panel.open && el.totals.hidden);
});

test('review is explicit, reversible and scoped to the result the owner saw', async () => {
  const {isReviewed} = await load();
  const t = {status:'done', updated:120, checked_at:150, reviewed_at:0};
  assert.equal(isReviewed(t),false);
  assert.equal(isReviewed({...t, reviewed_at:120}),true);
  assert.equal(isReviewed({...t, reviewed_at:120,updated:121}),false);
  assert.equal(isReviewed({...t, updated:0}),false);
});

test('planner review retains week view, active edits, dashed flexible blocks, and only unchanged selections', () => {
  const html = fs.readFileSync(path.join(__dirname,'../../product-design/web/planner.html'),'utf8');
  const vm = require('node:vm');
  const block = {kind:'calendar', id:'a', status:'pending',start:'2026-12-21T12:00:00',end:'2026-12-21T13:00:00',title:'Lunch',goal_ids:[1,88]};
  const payload = {section:'calendar',goals:[{id:1,title:'Study'}],lp:{plan:{local_now:'2026-12-21T10:00:00-06:00',items:[block]}}};
  const world = vm.createContext({window:{addEventListener(){}},render(){},structuredClone});
  const run = code => vm.runInContext(code,world);
  run(html.slice(html.indexOf('const BOOT='),html.indexOf('function renderBar()')).replace('/*planner*/{}',JSON.stringify(payload)));
  assert.equal(run('dayCount'),7);
  assert.equal(run('visibleDays().length'),7);
  assert.equal(run('goalsFor(ITEMS[0]).length'),1);
  assert.equal(run('chosen(ITEMS[0])'),false);
  run("dayOffset=7;toggle(ITEMS[0]);updatePlanner(structuredClone(BOOT))");
  assert.equal(run("dayOffset===7&&chosen(ITEMS[0])"),true);
  run("editObj={id:'a'};const next=structuredClone(BOOT);next.lp.plan.items[0].title='Changed';updatePlanner(next)");
  assert.equal(run('ITEMS[0].title'),'Lunch');
  run('editObj=null;resumeUpdates()');
  assert.equal(run('ITEMS[0].title'),'Changed');
  assert.equal(run('chosen(ITEMS[0])'),false);
  assert.ok(html.includes('border:1.5px dashed var(--pc)'), 'Life Coach flexible task blocks must render with dashed borders');
  assert.ok(!html.includes('>Coach</button>') && !html.includes('>Check-In<') && !html.includes('>Notes${'), 'Life Coach must remove redundant Coach/Notes/Check-In tabs');
});

test('autoAllowsHtml renders toggleable approval permissions even when no auto-allow is saved yet', async () => {
  const {autoAllowsHtml} = await load();
  const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]));
  const policies = [
    {tool:'mac_input', action:'mac_authenticate', label:'Mac admin password', detail:'Auto-fill saved password', configurable:true, allowed:false},
    {tool:'browser', action:'publish_action', label:'Publish, post, or send externally', detail:'Always asks', configurable:false, allowed:false},
  ];
  const html = autoAllowsHtml([], esc, policies);
  assert.ok(html.includes('Approval permissions'), 'should always render approval permissions section in Rules');
  assert.ok(html.includes('setApprovalPolicy') && html.includes('Ask each time'), 'should expose working toggle button');
  assert.ok(html.includes('Always asks'), 'should display non-configurable safeguards clearly');
});

test('image composer tiles render tight clickable previews and mobile web prevents clipping', async () => {
  const { attachments } = await load();
  const element = tag => ({ tag, children: [], append(...c) { this.children.push(...c); }, replaceChildren(...c) { this.children = c; } });
  const priorDoc = global.document, priorURL = global.URL;
  global.document = { createElement: element, createTextNode: text => ({ text }) };
  global.URL = { createObjectURL: () => 'blob:shot', revokeObjectURL() {} };
  try {
    const list = element('div'), picker = {}, previews = [];
    attachments({ root: { addEventListener() {} }, picker, list, upload: async () => ({ path: '/files/1-s.png' }), error() {}, onPreview: (src, name) => previews.push([src, name]) });
    picker.files = [new File(['png'], 'shot.png', { type: 'image/png' })]; picker.onchange();
    const tile = list.children[0];
    assert.equal(tile.className, 'attachment attachment-img');
    assert.equal(tile.children.length, 2, 'image tile should contain only img + corner remove button without filename gap');
    tile.children[0].onclick();
    assert.deepEqual(previews, [['blob:shot', 'shot.png']]);
    tile.children.at(-1).onclick({ stopPropagation() {} });
    assert.equal(list.children.length, 0);
  } finally { global.document = priorDoc; global.URL = priorURL; }
  const html = fs.readFileSync(path.join(__dirname, '../../product-design/web/index.html'), 'utf8');
  const panelsJs = fs.readFileSync(path.join(__dirname, '../../product-design/web/panels.js'), 'utf8');
  const css = fs.readFileSync(path.join(__dirname, '../../product-design/web/app.css'), 'utf8');
  assert.ok(html.includes('href="app.css"') && css.includes('overflow-x:hidden') && html.includes('id="img-lightbox"') && html.includes('id="voice-dl"') && html.includes('openLightbox'));
  assert.ok(html.includes('toggleApprovalEdit') && html.includes('edited_subject') && html.includes('edited_body'), 'web approvals must support inline editing');
  assert.ok(!html.includes("if (action !== 'comment') state.approvals"), 'sending an approval comment must dismiss the approval banner immediately');
  assert.ok((html + panelsJs).includes('hive.pending_view_state') && html.includes('queuePendingViewState') && html.includes('flushPendingViewState'), 'web Workspace state patches must persist and replay across disconnects');
  assert.ok(!html.includes('data-view="rules">Rules<'), 'top nav must not duplicate Rules alongside Knowledge Base');
  assert.ok(html.includes("e.key.toLowerCase() === 'e'") && html.includes('id="sel-reply">Quote<span class="kbd">⌘E</span>'), 'Web Quote button must show ⌘E shortcut label and bind Cmd/Ctrl+E');
  assert.ok(html.includes('openPanelTask') && html.includes('toggleKeepUnreadTask') && html.includes('openOrchestrator'), 'right-sidebar Tasks must support email-style Keep unread and Always-On must expose Orchestrator');
});

test('splitWorkspaceReplies preserves pinned/unread reading text, sortPanelTasks & email-style auto-read work, and renderRichOutcomeHtml renders tables/screenshots/hive links', async () => {
  const { splitWorkspaceReplies, isPanelTaskUnread, sortPanelTasks, shouldAutoMarkReadOnLeave, renderRichOutcomeHtml } = await load();
  const rows = [
    { id: 10, who: 'owner', text: 'first ask' },
    { id: 11, who: 'agent', text: 'long summary user is still reading' },
    { id: 12, who: 'owner', text: 'quick follow-up' },
    { id: 13, who: 'agent', text: 'new reply' },
  ];
  const replies = [rows[3], rows[1]];
  // When reply 11 was already open on screen (pinned) OR checkedLogId < 11, reply 11 MUST stay visible when reply 13 arrives.
  const pinnedSplit = splitWorkspaceReplies(rows, replies, 0, new Set([11]));
  assert.deepEqual(pinnedSplit.visible.map(r => r.id), [11, 13]);
  assert.deepEqual(pinnedSplit.earlier.map(r => r.id), []);
  const unreadSplit = splitWorkspaceReplies(rows, replies, 5, new Set());
  assert.deepEqual(unreadSplit.visible.map(r => r.id), [11, 13]);
  // Once caught up through 11, only 13 stays visible and 11 moves to Earlier replies.
  const caughtUpSplit = splitWorkspaceReplies(rows, replies, 11, new Set());
  assert.deepEqual(caughtUpSplit.visible.map(r => r.id), [13]);
  assert.deepEqual(caughtUpSplit.earlier.map(r => r.id), [11]);

  const tasks = [
    { id: 1, status: 'done', updated: 500, reviewed_at: 500 },    // read done
    { id: 2, status: 'working', updated: 600, reviewed_at: 0 },  // in progress
    { id: 3, status: 'done', updated: 400, reviewed_at: 0 },     // unread done
    { id: 4, status: 'needs', updated: 300, reviewed_at: 0 },    // unread blocked
    { id: 5, status: 'done', updated: 700, reviewed_at: 650 },   // updated after review -> unread done again!
  ];
  assert.equal(isPanelTaskUnread(tasks[0]), false);
  assert.equal(isPanelTaskUnread(tasks[1]), false);
  assert.equal(isPanelTaskUnread(tasks[2]), true);
  assert.equal(isPanelTaskUnread(tasks[3]), true);
  assert.equal(isPanelTaskUnread(tasks[4]), true);
  assert.deepEqual(sortPanelTasks(tasks).map(t => t.id), [5, 2, 1, 3, 4]);
  assert.equal(shouldAutoMarkReadOnLeave(tasks[2], new Set()), true);
  assert.equal(shouldAutoMarkReadOnLeave(tasks[2], new Set([3])), false);
  assert.equal(shouldAutoMarkReadOnLeave(tasks[0], new Set()), false);
  assert.equal(shouldAutoMarkReadOnLeave(tasks[1], new Set()), false);

  const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const rich = renderRichOutcomeHtml('# Findings\n\n| Col A | Col B |\n|---|---|\n| 1 | 2 |\n\n![Proof](/api/files/77)\n\nSee [Rules](hive://knowledge?tab=rules).', esc);
  assert.ok(rich.includes('<h1>Findings</h1>') && rich.includes('<table>') && rich.includes('<th>Col A</th>') && rich.includes('openLightbox(\'/api/files/77\'') && rich.includes("openHiveTarget('hive://knowledge?tab=rules')"));

  // Tasks tab badge must equal unread + in-progress count, and Life Coach schedule must dedup [Hive] duplicates & lay out overlapping events side-by-side without collisions.
  const indexHtml = fs.readFileSync(path.join(__dirname, '../../product-design/web/index.html'), 'utf8');
  const appCss = fs.readFileSync(path.join(__dirname, '../../product-design/web/app.css'), 'utf8');
  assert.ok(indexHtml.includes('unreadTasks.length + activeTasks.length'), 'Web Tasks tab badge must equal unread + in-progress sum');
  assert.ok(appCss.includes('#sel-reply') && appCss.includes('z-index:9500'), 'Web Quote button must float at top z-index');

  const plannerHtml = fs.readFileSync(path.join(__dirname, '../../product-design/web/planner.html'), 'utf8');
  assert.ok(!plannerHtml.includes('Notes${memN?` · '), 'Life Coach Notes tab must not use middle-dot separator');
  const pScript = plannerHtml.match(/<script>([\s\S]*)<\/script>/)[1];
  const fnMatch = pScript.match(/(const normCalTitle=[\s\S]*?function layoutDayEvents[\s\S]*?return out;\n})/);
  assert.ok(fnMatch, 'planner.html must define dedupExistingEvents and layoutDayEvents');
  const { dedupExistingEvents, layoutDayEvents } = new Function('START_HR', 'H_PX', 'parseMin', `${fnMatch[1]};return {dedupExistingEvents,layoutDayEvents};`)(6, 68, iso => {
    const m = String(iso || '').match(/T(\d{2}):(\d{2})/); return m ? +m[1] * 60 + +m[2] : null;
  });
  const rowsCal = [{ id: 'c1', title: 'Credit card payment', start: '2026-12-21T15:30:00-06:00', end: '2026-12-21T16:15:00-06:00', external_id: 'e1' }];
  const deduped = dedupExistingEvents([
    { title: '[Hive] Credit card payment', start: '2026-12-21T15:30:00-06:00', end: '2026-12-21T16:15:00-06:00' },
    { title: 'Dentist', start: '2026-12-21T15:45:00-06:00', end: '2026-12-21T16:30:00-06:00' },
  ], rowsCal);
  assert.deepEqual(deduped.map(e => e.title), ['Dentist'], 'Duplicate [Hive] Apple Calendar events must be deduplicated against Hive blocks');
  const placed = layoutDayEvents([
    { kind: 'prop', a: 15 * 60 + 30, b: 16 * 60 + 15 },
    { kind: 'real', a: 15 * 60 + 45, b: 16 * 60 + 30 },
  ]);
  assert.equal(placed.length, 2);
  assert.equal(placed[0].cols, 2);
  assert.equal(placed[1].cols, 2);
  assert.notEqual(placed[0].col, placed[1].col, 'Overlapping timeline blocks must sit in separate side-by-side columns');
});

test('rich task outcomes render colored diffs, embedded outcome HTML, Install label, and Setup Export/Import', async () => {
  const { renderDiffOutcomeHtml, renderRichOutcomeHtml, decisionHtml } = await import('../../product-design/web/chat.js');
  const { taskOutcomeWorkspaceHtml, devicesPageHtml, homePageHtml } = await import('../../product-design/web/panels.js');
  const esc = t => String(t ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const diffHtml = renderDiffOutcomeHtml('diff --git a/app.rs b/app.rs\n--- a/app.rs\n+++ b/app.rs\n@@ -1 +1 @@\n-old()\n+new()\n', esc), fenced = renderRichOutcomeHtml('```diff\ndiff --git a/x.js b/x.js\n@@ -1 +1 @@\n-a\n+b\n```', esc);
  assert.ok(/class="diff-card"/.test(diffHtml) && /class="diff-add"/.test(diffHtml) && /class="diff-del"/.test(diffHtml) && /class="diff-card"/.test(fenced));
  const wsHtml = taskOutcomeWorkspaceHtml({ inspected: { id: 99, title: 'Refactor', status: 'done', updated: 100 }, det: { outcome: 'Cleaned.', outcome_html: '<div>Chart</div>', outcome_diff: 'diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n-x\n+y', updated: 100, controls: [{ key: 'autonomy_mode', title: 'Autonomy Level', detail: 'Controls approvals', section: 'general', current: 'standard', target_value: 'high', undo_value: 'standard', active: false, button_label: 'Switch to High Autonomy' }], recalled: [{ kind: 'rule', id: 217, title: 'Do not use Cloudflare', quote: 'the rule i said no cf', changed_to: 'Skipped Cloudflare', source: 'influence' }], steps: [{ id: 1, at: 100, who: 'command', text: 'cargo test' }] }, hasCanvas: false, kept: false, now: 120, ago: () => 'now', stepInfo: s => ({ label: s.text }), esc });
  assert.ok(/\/api\/tasks\/99\/outcome\/view/.test(wsHtml) && /class="diff-card"/.test(wsHtml) && /Quick Settings/.test(wsHtml) && /Switch to High Autonomy/.test(wsHtml) && /Adapted to 1 preference/.test(wsHtml) && /removeTaskRecalled/.test(wsHtml) && /Activity &amp; logs/.test(wsHtml));
  assert.ok((wsHtml.includes('Listen<span class="kbd">⌘L</span>') || wsHtml.includes('Listen<span class="kbd">Ctrl+L</span>')) && !wsHtml.includes('Follow up<span class="kbd">') && !wsHtml.includes('<span class="kbd">L</span>') && !wsHtml.includes('<span class="kbd">R</span>'), 'R362/R525: Web Listen must display ⌘L/Ctrl+L badge and omit redundant Follow up ⌘R button');
  const devHtml = devicesPageHtml({ state: { nodes: [], autonomy_mode: 'high', approval_policies: [{ tool: 'mac_shell', action: 'git_push', label: 'Non-force git push', detail: 'Allow regular push', configurable: true, allowed: true }] }, settingsTab: 'general', accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(/Export Setup/.test(devHtml) && /Import Setup/.test(devHtml) && /class="settings-nav"/.test(devHtml) && /Autonomy level/.test(devHtml) && !/Reinstall Hive/.test(devHtml));
  const rulesTabHtml = devicesPageHtml({ state: { nodes: [] }, settingsTab: 'rules', accountList: [], sources: [], ago: () => 'now', esc });
  const voiceTabHtml = devicesPageHtml({ state: { nodes: [] }, settingsTab: 'voice', accountList: [], sources: [], ago: () => 'now', esc });
  const kbHtml = fs.readFileSync(path.join(__dirname, '../../product-design/web/knowledge.html'), 'utf8');
  assert.ok(kbHtml.includes('Context Summary'), 'Knowledge Base must rename confusing Brief tab to Context Summary');
  assert.ok(!kbHtml.includes("['transcripts','Transcriptions'"), 'Transcriptions must move out of Knowledge Base tabs into Voice Settings');
  assert.ok(voiceTabHtml.includes('tab=transcripts'), 'Voice Settings tab must embed Voice Transcriptions');
  assert.ok(!kbHtml.includes('data-native="hive://memory/vault"'), 'Logins button must be removed from Knowledge Base tab bar');
  assert.ok(!fs.readFileSync(path.join(__dirname, '../../product-design/web/index.html'), 'utf8').includes("needs: 'Needs you'"), 'Web status must use calmer phrasing instead of urgent Needs you');
  // Unified Your Apps + Discover, overflow menu instead of repeated buttons/X, zero ugly Discover screenshots, dependencies & timestamps, and Settings IA.
  const { appsPageHtml, marketCardsHtml, subRailInnerHtml } = await import('../../product-design/web/panels.js');
  const appsHtml = appsPageHtml({
    state: { apps: [{ slug: 'life-coach', title: 'Life Coach', description: 'Calendar planner', tweakable: true }], rules: [{ id: 7, scope: 'site:youtube.com', text: 'Hide shorts', code: '.shorts{display:none}' }] },
    appsTab: 'yours', market: [{ slug: 'life-coach', title: 'Life Coach', description: 'Calendar planner' }], marketQuery: '',
    ruleTab: r => r.code ? 'tweaks' : 'agent', scopeName: s => s, esc,
  });
  const mktHtml = marketCardsHtml([{ slug: 'mac-screen-recorder-audio', title: 'Mac Screen Recorder', description: 'Record screen', preview_url: 'https://example.com/ugly.png' }], [], esc);
  assert.ok(!mktHtml.includes('<img'), 'Discover rows must use crisp icons and never render ugly preview screenshots');
  assert.ok(appsHtml.includes('Your Apps') && appsHtml.includes('Discover'), 'Apps page must unify into Your Apps + Discover tabs');
  assert.ok(!appsHtml.includes('Tweak with Agent') && !appsHtml.includes('>Custom<') && !appsHtml.includes('Meta Extensions'), 'Apps page must drop duplicate Custom/Meta tabs and Tweak with Agent button');
  assert.ok(appsHtml.includes('class="ov-menu"') && appsHtml.includes('Life Coach') && appsHtml.includes('Site Extension'), 'Your Apps must unify apps + site extensions behind overflow menu');
  assert.ok(rulesTabHtml.includes('Agent Rules') && rulesTabHtml.includes('Context Summary') && rulesTabHtml.includes('Site Playbooks'), 'Settings Rules tab must house Agent Rules, Context Summary, and Site Playbooks');
  const railHtml = subRailInnerHtml({
    openSub: null, pTasks: [{ id: 10, title: 'Step 1', status: 'working', updated: 100 }, { id: 11, title: 'Step 2', status: 'open', depends_on: 10, depends_on_json: '[10]', updated: 101 }, { id: 12, title: 'Step 3', status: 'done', updated: 102 }],
    subagents: [], activeTab: 'tasks', both: false, title: 'Tasks', taskBadge: 3, badgeCnt: 3, unreadTasks: [{ id: 12 }], activeTasks: [{ id: 10 }], openPanelTaskId: 10, pt: {}, stepInfo: () => ({ label: '' }), now: 200, ago: () => '2m ago', esc,
  });
  assert.ok(railHtml.includes('class="sub-filter-bar"') && railHtml.includes('After Step 1') && railHtml.includes('2m ago'), 'Tasks rail must pin All/Unread filter bar, dependencies, and per-task timestamps');
  assert.ok(!railHtml.includes('readUnreadAloud'), 'Tasks sidebar must not duplicate Listen button already in top task bar');
  // Top-left back button is a single clean arrow (no redundant Hive logo + text) and Activity & logs rows sit flat without card fills.
  const idxHtml = fs.readFileSync(path.join(__dirname, '../../product-design/web/index.html'), 'utf8');
  const appCss = fs.readFileSync(path.join(__dirname, '../../product-design/web/app.css'), 'utf8');
  assert.ok(idxHtml.includes('class="tab back-arrow"') && !idxHtml.includes('← Hive'), 'Session top-left must show a single back arrow instead of redundant Hive logo/text');
  assert.ok(appCss.includes('.step-box { display:flex; flex-direction:column; gap:6px; padding:4px 0 4px 10px; margin-left:6px; border-left:2px solid var(--line); background:transparent; }'), 'Activity & logs expanded step details must sit flat on canvas without card boxes');
  // Life Coach anchored popover placement & inline block quoting.
  const plannerHtml = fs.readFileSync(path.join(__dirname, '../../product-design/web/planner.html'), 'utf8');
  assert.ok(plannerHtml.includes('class="lp-popover') && plannerHtml.includes('id="m-quote"'), 'Life Coach block popover must anchor next to block with 1-click Quote action');
  assert.ok(plannerHtml.includes('.lp-ev.prop.compact{padding:2px 6px 2px 24px}'), 'Compact calendar blocks must preserve 24px left padding so checkbox never collides with title');
  const vm = require('node:vm');
  const actions = [];
  const pWorld = vm.createContext({
    window: { hive: { state: { embed_composer: true }, action: a => actions.push(a) }, webkit: { messageHandlers: { hive: {} } }, addEventListener() {} },
    render() {}, renderPop() {}, setHi() {}, resumeUpdates() {}, structuredClone,
  });
  vm.runInContext(plannerHtml.slice(plannerHtml.indexOf('const BOOT='), plannerHtml.indexOf('function renderBar()')).replace('/*planner*/{}', JSON.stringify({ lp: { plan: { tz_offset: '-06:00', local_now: '2026-12-22T10:00:00-06:00', items: [] } } })), pWorld);
  const rightPl = vm.runInContext('computePopoverPlacement({left:120,right:260,top:200,bottom:260,width:140,height:60}, 292, 160, 1440, 900, 1150)', pWorld), leftFlip = vm.runInContext('computePopoverPlacement({left:980,right:1130,top:200,bottom:260,width:150,height:60}, 292, 160, 1440, 900, 1146)', pWorld), narrowPl = vm.runInContext('computePopoverPlacement({left:40,right:350,top:180,bottom:240,width:310,height:60}, 292, 160, 390, 844, 385)', pWorld);
  assert.ok(rightPl.side === 'right' && rightPl.left === 270 && leftFlip.side === 'left' && leftFlip.left === 678 && narrowPl.side === 'bottom');
  const qStr = vm.runInContext('buildBlockQuote({kind:"calendar",title:"Email or visit Eric",start:"2026-12-22T13:00:00-06:00",end:"2026-12-22T14:00:00-06:00"})', pWorld);
  assert.ok(qStr.includes('Email or visit Eric') && qStr.includes('1p–2p'), `unexpected block quote: ${qStr}`);
  vm.runInContext('quoteItem({kind:"calendar",title:"Email or visit Eric",start:"2026-12-22T13:00:00-06:00",end:"2026-12-22T14:00:00-06:00"})', pWorld);
  assert.ok(actions.length === 1 && actions[0].kind === 'coach_focus_composer' && actions[0].quote === true && actions[0].quote_text.includes('Email or visit Eric') && actions[0].text.startsWith('\uE000') && actions[0].text.includes('\uE001'));
  const { queuedStripHtml, createReadAloudController } = await import('../../product-design/web/panels.js');
  const stopWsHtml = taskOutcomeWorkspaceHtml({ inspected: { id: 99, title: 'Refactor', status: 'done', updated: 100 }, det: { outcome: 'Done', updated: 100 }, ttsSpeaking: true, hasCanvas: false, kept: false, now: 120, ago: () => 'now', stepInfo: s => ({ label: s.text }), esc });
  const qHtml = queuedStripHtml([{ id: 7, text: 'Follow up after tests finish' }], esc);
  assert.ok(voiceTabHtml.includes('Read aloud voice (Kokoro TTS)') && voiceTabHtml.includes('installTtsModel') && stopWsHtml.includes('■ Stop') && idxHtml.includes('id="top-tts-stop"') && idxHtml.includes('id="queue-btn"') && idxHtml.includes('pendingAuthKey') && qHtml.includes('Queued for next turn (1)') && qHtml.includes('sendQueuedMsgNow(7)') && qHtml.includes('cancelQueuedMsg(7)'));
  let prompted = false, states = [];
  const ctrl = createReadAloudController({ api: async () => ({}), getChat: () => 1, getTask: () => ({ id: 99, title: 'Demo', outcome: 'Hello' }), getOutcome: () => null, getTtsStatus: async () => ({ vm_installed: false, size_mb: 310 }), onNeedDownload: () => { prompted = true; }, onStateChange: on => states.push(on), note: () => {} });
  await ctrl.speakTask(99); ctrl.stop(); assert.ok(prompted && !ctrl.isSpeaking());
  const catchupHtml = fs.readFileSync(path.join(__dirname, '../../product-design/web/catchup.html'), 'utf8');
  assert.ok(idxHtml.includes("mod && !e.shiftKey && k === 'l'") && !idxHtml.includes("mod && !e.shiftKey && k === 'r'") && !idxHtml.includes("if (k === 'r')") && !idxHtml.includes("else if (k === 'l')") && !idxHtml.includes("k === 'j' || k === 'k'"), 'R362/R525: index.html must bind Cmd/Ctrl+L without hijacking Cmd/Ctrl+R and with zero bare letter shortcuts');
  assert.ok(catchupHtml.includes("mod&&e.shiftKey&&k==='r'") && catchupHtml.includes("mod&&e.shiftKey&&k==='o'") && catchupHtml.includes('class="cu-kbd"') && !catchupHtml.includes("e.key==='j'") && !catchupHtml.includes("e.key==='k'") && !catchupHtml.includes("e.key==='r'") && !catchupHtml.includes("e.key==='o'"), 'R362/R322: catchup.html must use arrows + ⇧⌘R / ⇧⌘O with badge');
  assert.ok(kbHtml.includes("mod&&e.key.toLowerCase()==='k'") && kbHtml.includes('class="kb-kbd"') && !kbHtml.includes("e.key==='/'"), 'R362/R322: knowledge.html must replace bare / with ⌘K/Ctrl+K and badge');
  // #1814/#1817/#1819/#1820 + instant click-in sidebar read:
  const { PENDING_STATUSES, STATUS_LABELS, inferredTaskProvider, taskDisplayEffort, isNeedsError, isPanelTaskUnread, clarifyKey, activeDecisionTask, createOptimisticReadGuard, decorateTaskWorkspaceHtml } = await load();
  assert.ok(idxHtml.includes("$('#drop').hidden = !t || t.status === 'dropped';") && idxHtml.includes('answeredClarify.set(') && !idxHtml.includes('finishInspectingPanelTask'));
  assert.ok(inferredTaskProvider({ provider: '', agent_kind: 'claude', agent_name: 'antigravity:conv-1' }) === 'antigravity' && inferredTaskProvider({ provider: '', agent_kind: 'claude', agent_name: 'codex:t1' }) === 'codex' && inferredTaskProvider({ provider: 'codex', agent_kind: 'claude', agent_name: 'antigravity:c1' }) === 'codex' && taskDisplayEffort({ agent_role: 'external', agent_effort: '' }) === '' && taskDisplayEffort({ agent_role: 'external', agent_effort: 'xhigh' }) === 'xhigh');
  assert.ok(STATUS_LABELS.waiting_on === 'Up next' && PENDING_STATUSES.includes('waiting_on') && !isNeedsError({ status: 'waiting_on', needs_is_error: true, why: 'blocked' }) && !isPanelTaskUnread({ status: 'waiting_on', updated: 100, reviewed_at: 0 }));
  const decW = decorateTaskWorkspaceHtml(taskOutcomeWorkspaceHtml({ inspected: { id: 20, title: 'Deploy UI', status: 'waiting_on', depends_on: 19, updated: 100 }, det: null, pTasks: [{ id: 19, title: 'Build API', status: 'working' }, { id: 20, title: 'Deploy UI', status: 'waiting_on', depends_on: 19 }], hasCanvas: false, kept: false, now: 120, ago: () => 'now', stepInfo: () => ({ label: '' }), esc }), { id: 20, title: 'Deploy UI', status: 'waiting_on', depends_on: 19 }, [{ id: 19, title: 'Build API', status: 'working' }], esc);
  assert.ok(decW.includes('◷ Up next') && decW.includes('Up next — after Build API') && !decW.includes('>Open</i>') && decorateTaskWorkspaceHtml('<button>Keep unread</button><button>Keeping unread</button>', { id: 1, status: 'done' }, [], esc) === '<button>Mark read</button><button>Mark read</button>');
  const mcpHtml = fs.readFileSync(path.join(__dirname, '../../product-design/web/mcp-tasks.html'), 'utf8'), mEl = {}, mWorld = { window: {}, document: { getElementById: id => mEl[id] ??= { setAttribute() {} } } }, mPart = (a, b) => mcpHtml.slice(mcpHtml.indexOf(a), mcpHtml.indexOf(b, mcpHtml.indexOf(a)));
  vm.runInNewContext(mPart('const $=', '/*HIVE_KIT_VIZ*/') + mPart('function setDisplay(', 'async function callPanel') + 'function notifySize(){}', mWorld);
  mWorld.render({ session: 's1', tasks: [{ id: 19, title: 'Build API', status: 'working' }, { id: 20, title: 'Deploy UI', status: 'waiting_on', depends_on: 19 }] });
  assert.ok(mEl.rows.innerHTML.includes('◷ Up next') && mEl.rows.innerHTML.includes('Up next — after Build API') && !String(mEl['needs-bar'].innerHTML || '').includes('Deploy UI'));
  const needsT = { id: 30, status: 'needs', workspace_decision: true, need: 'Pick', clarify: { task_id: 30, question: 'Pick', options: [{ label: 'A' }] } }, doneT = { id: 31, status: 'done', need: '' }, staleT = { id: 32, status: 'needs', workspace_decision: true, need: 'Old', clarify: { task_id: 31, question: 'Old', options: [{ label: 'B' }] } }, byId = new Map([[30, needsT], [31, doneT], [32, staleT]]);
  assert.ok(activeDecisionTask(needsT, doneT, byId, new Map()) === null && activeDecisionTask(staleT, null, byId, new Map()) === null && activeDecisionTask(needsT, null, byId, new Map())?.id === 30 && activeDecisionTask(needsT, null, byId, new Map([[30, clarifyKey(needsT)]])) === null);
  const guard = createOptimisticReadGuard(), it = { id: 40, status: 'done', updated: 4000, reviewed_at: 0, checked_at: 0, unread_updates: 2 };
  const t1 = guard.markRead(it, 5000, 5000); const sp = [{ id: 40, status: 'done', updated: 4000, reviewed_at: 0, checked_at: 0, unread_updates: 2 }]; guard.reconcile(sp, 5500);
  const t2 = guard.markUnread(it, 5600); guard.clear(40, t1); const sr = [{ id: 40, status: 'done', updated: 4000, reviewed_at: 5000 }]; guard.reconcile(sr, 5700);
  assert.ok(!isPanelTaskUnread(sp[0]) && sp[0].unread_updates === 0 && isPanelTaskUnread(it) && isPanelTaskUnread(sr[0]) && t2 > t1);
  // Skewed browser wall clock (+60s) keeps stale polls read, syncs confirmed server reviewed_at, and surfaces genuine newer updates immediately.
  const it2 = { id: 41, status: 'done', updated: 4000, reviewed_at: 0, checked_at: 0, unread_updates: 1 };
  const tok41 = guard.markRead(it2, 65000, 5000); guard.confirmRead(41, 5020, tok41);
  const sp2 = [{ id: 41, status: 'done', updated: 5020, reviewed_at: 0 }]; guard.reconcile(sp2, 66000);
  const sn2 = [{ id: 41, status: 'done', updated: 5050, reviewed_at: 0 }]; guard.reconcile(sn2, 67000);
  assert.ok(!isPanelTaskUnread(sp2[0]) && isPanelTaskUnread(sn2[0]));
  // Home title consistency (R368), stacked zero-clipping decision options (R323), and deduplicated waiting/[blocked] task detail:
  const needsHome = { id: 701, status: 'needs', title: 'Organize records', session_title: 'Family Tree Builder', need: 'Choose one of the four starting options', why: 'Waiting for owner direction', clarify: { question: 'How would you like to start your family tree?', options: [{ label: 'Option A' }, { label: 'Option B' }] }, updated: 1000 };
  const hHtml = homePageHtml({ state: { approvals: [], always_on_agents: [], life_planner: { mode: 'off' }, now: 2000 }, sessions: [[needsHome]], auditPlan: null, digestOpen: false, planHidAt: 0, isBgSvc: () => false, waiting: () => false, isScheduled: () => false, fmtSchedule: () => '', isReviewed: () => false, sessionTitle: t => t.session_title || t.title, originPill: () => '', recent: t => t.updated, metaLine: () => '', approvals: () => '', auditPlanHtml: () => '', ago: () => '1m', plural: (n, w) => `${n} ${w}`, esc });
  assert.ok(hHtml.includes('<b>Family Tree Builder</b>') && !hHtml.includes('<b>How would you like to start your family tree?</b>') && /<small[^>]*>How would you like to start your family tree\?<\/small>/.test(hHtml), 'R368: Home needs card must keep sessionTitle as bold heading and put clarifying question in <small>');
  const fourOpts = [{ label: 'Import chat history from exports', detail: 'Extract structured timeline entries automatically', recommended: true }, { label: 'Search public archives and indexes', detail: 'Cross-reference historical registries across regions' }, { label: 'Upload scanned notebook pages', detail: 'Run OCR on handwritten notes into searchable profiles' }, { label: 'Build starter template manually', detail: 'Enter names and relationships directly on canvas' }];
  const dHtml = decisionHtml({ need: 'Choose one of the four starting options', why: 'Waiting for owner direction', clarify: { question: 'How would you like to start?', options: fourOpts } }, 2, esc);
  assert.ok(dHtml.includes('flex-direction:column') && !dHtml.includes('text-overflow:ellipsis') && !dHtml.includes('-webkit-line-clamp') && dHtml.includes('data-option="3"') && fourOpts.every(o => dHtml.includes(o.label) && dHtml.includes(o.detail)), 'R323: decisionHtml must stack all 4 options vertically with zero truncation');
  const wOnly = taskOutcomeWorkspaceHtml({ inspected: { id: 702, title: 'Setup', status: 'needs', updated: 1000, why: 'Waiting for owner direction', need: 'Choose one of the four starting options', progress: '[blocked] Choose one of the four starting options', outcome: '[blocked] Choose one of the four starting options' }, det: { why: 'Waiting for owner direction', need: 'Choose one of the four starting options', outcome: '[blocked] Choose one of the four starting options', updated: 1000 }, hasCanvas: false, kept: false, now: 1200, ago: () => 'now', stepInfo: () => ({ label: '' }), esc });
  assert.ok(wOnly.includes('Waiting on') && !wOnly.includes('[blocked]') && (wOnly.match(/Choose one of the four starting options/g) || []).length === 1 && !wOnly.includes('In progress — updates will appear here.'), 'taskOutcomeWorkspaceHtml must strip [blocked] and never duplicate need below Waiting on');
  const wClar = taskOutcomeWorkspaceHtml({ inspected: { id: 703, title: 'Setup', status: 'needs', workspace_decision: true, updated: 1000, why: 'Waiting for owner direction', need: 'How would you like to start?', progress: '[blocked] How would you like to start?', clarify: { question: 'How would you like to start?', options: [{ label: 'Path A' }] } }, det: { why: 'Waiting for owner direction', need: 'How would you like to start?', outcome: 'Preliminary scan found 12 relevant files.', updated: 1000 }, hasCanvas: false, kept: false, now: 1200, ago: () => 'now', stepInfo: () => ({ label: '' }), esc });
  assert.ok(!wClar.includes('[blocked]') && !wClar.includes('>Context<') && !wClar.includes('>Waiting on<') && wClar.includes('Preliminary scan found 12 relevant files.'), 'active clarify card must suppress verbatim duplicate Context/Waiting on while keeping distinct draft outcomes');
  // Compact Web task timing pill (Est / Took / Elapsed) matches Mac formatting.
  const tDoneEst = taskOutcomeWorkspaceHtml({ inspected: { id: 704, title: 'Build', status: 'done', updated: 1000, estimated_mins: 15, started_at: 10_000, completed_at: 10_000 + 680_000 }, det: { outcome: 'Built', updated: 1000 }, hasCanvas: false, kept: false, now: 700_000, ago: () => '1m', stepInfo: () => ({ label: '' }), esc });
  const tWorkEst = taskOutcomeWorkspaceHtml({ inspected: { id: 705, title: 'Sync', status: 'working', updated: 1000, estimated_mins: 10, started_at: 100_000 }, det: null, hasCanvas: false, kept: false, now: 280_000, ago: () => 'now', stepInfo: () => ({ label: '' }), esc });
  const tDoneOnly = taskOutcomeWorkspaceHtml({ inspected: { id: 706, title: 'Check', status: 'done', updated: 1000, started_at: 10_000, completed_at: 10_000 + 250_000 }, det: { outcome: 'Checked', updated: 1000 }, hasCanvas: false, kept: false, now: 300_000, ago: () => '1m', stepInfo: () => ({ label: '' }), esc });
  assert.ok(tDoneEst.includes('Est 15m / Took 11m 20s') && tWorkEst.includes('Est 10m / Elapsed 3m') && tDoneOnly.includes('Took 4m 10s'), 'taskOutcomeWorkspaceHtml must render compact Est/Took/Elapsed timing badge matching Mac');
  const { renderRichOutcomeHtml: renderOutcomeDetails } = await import('../../product-design/web/chat.js');
  const detHtml = renderOutcomeDetails('Lead sentence.\n\n<details><summary>Details</summary>\n- Bullet one\n</details>', esc);
  assert.ok(detHtml.includes('<details class="outcome-details"') && detHtml.includes('<summary') && detHtml.includes('Details') && detHtml.includes('<li>Bullet one</li>') && !detHtml.includes('&lt;details&gt;'), 'renderRichOutcomeHtml must render native collapsible <details> without raw escaped tags');
  const lnkImgHtml = renderOutcomeDetails('- **[index.html](hive:///Users/you/index.html)**, [Proto 1](/api/files/home-prototype-1.html) and [notes](file:///Users/you/n.md)\n- ![Preview](/api/files/42)', esc);
  assert.ok(lnkImgHtml.includes('<strong><a href="hive:///Users/you/index.html"') && lnkImgHtml.includes('href="/api/files/home-prototype-1.html"') && lnkImgHtml.includes('href="file:///Users/you/n.md"') && lnkImgHtml.includes('<img src="/api/files/42"'), 'renderRichOutcomeHtml must render bold hive:///, /api/files/*, and file:// links and bulleted images');
  // Consolidated Home: ONE unified Agents list ordered Pinned / Needs / Working / Unread with per-session unread badges, never hiding sessions with unread checklist tasks in Digest -> Finished/Paused.
  const { isReviewed: realIsReviewed } = await import('../../product-design/web/chat.js');
  const { isScheduled: realIsScheduled, fmtSchedule: realFmtSchedule } = await import('../../product-design/web/panels.js');
  const waitingPending = t => PENDING_STATUSES.includes(t.status);
  const mkHome = (sessions, digestOpen = true) => homePageHtml({
    state: { approvals: [], always_on_agents: [], life_planner: { mode: 'off' }, now: 9000 },
    sessions, auditPlan: null, digestOpen, planHidAt: 0, isBgSvc: () => false, waiting: waitingPending,
    isScheduled: (t, n) => realIsScheduled(t, PENDING_STATUSES, n), fmtSchedule: realFmtSchedule, isReviewed: realIsReviewed,
    sessionTitle: t => t.session_title || t.title, originPill: () => '', recent: t => t.updated, metaLine: () => 'Antigravity',
    approvals: () => '', auditPlanHtml: () => '', ago: () => '1m', plural: (n, w) => `${n} ${w}`, esc,
  });
  const extIdle = { id: 801, status: 'idle', title: 'Verify turn', session_title: 'External Antigravity Session', project: 'hive', progress: 'Finished turn and verified build', updated: 5000, reviewed_at: 0, agent_role: 'external', agent_name: 'antigravity:conv-1' };
  const extWait = { id: 802, status: 'waiting_on', title: 'Queued step', session_title: 'Up Next Session', project: 'hive', progress: 'Waiting on build', updated: 4900, reviewed_at: 0 };
  const schedItem = { id: 803, status: 'queued', title: 'Nightly audit', session_title: 'Nightly Audit', progress: '[scheduled] Runs at 9:00 AM', updated: 4800, reviewed_at: 0 };
  const pinnedIdle = { id: 804, status: 'idle', title: 'Pinned agent', session_title: 'Pinned Helper', progress: 'Ready for next task', updated: 4700, reviewed_at: 0, pinned: true };
  const needsSess = { id: 805, status: 'needs', title: 'Need check', session_title: 'Needs Session', project: 'hive', need: 'Approve option', updated: 4600, reviewed_at: 0 };
  const workSess = { id: 806, status: 'working', title: 'Run tests', session_title: 'Working Session', project: 'hive', progress: 'Running tests', updated: 4500, reviewed_at: 0 };
  const doneRevOnly = { id: 807, status: 'done', title: 'Old done', session_title: 'Archived Done Session', project: 'hive', outcome: 'Done', updated: 4400, reviewed_at: 4400 };
  // Regression: done session whose focus task IS reviewed (reviewed_at === updated) but contains 2 older unread done checklist tasks.
  const revFocus = { id: 808, status: 'done', title: 'Checklist wrap', session_title: 'Unread Checklist Session', project: 'hive', outcome: 'Wrapped up', updated: 4850, reviewed_at: 4850 };
  const unreadStep1 = { id: 809, status: 'done', mode: 'checklist', title: 'Step 1', outcome: 'Step 1 done', updated: 4820, reviewed_at: 0 };
  const unreadStep2 = { id: 810, status: 'done', mode: 'checklist', title: 'Step 2', outcome: 'Step 2 done', updated: 4810, reviewed_at: 0 };
  const hUnrev = mkHome([[extIdle], [extWait], [schedItem], [pinnedIdle], [needsSess], [workSess], [doneRevOnly], [revFocus, unreadStep1, unreadStep2]]);
  const [beforeDigest, afterDigest = ''] = hUnrev.split('<details class="digest"');
  assert.ok(beforeDigest.includes('<div class="label">Agents</div>') && !beforeDigest.includes('Ready for you') && !beforeDigest.includes('Active Now') && !beforeDigest.includes('Ready to Review') && !beforeDigest.includes('Pinned Agents'), 'Home must consolidate into ONE unified Agents section without fragmented headers');
  assert.ok(beforeDigest.includes('External Antigravity Session') && beforeDigest.includes('Finished turn and verified build') && beforeDigest.includes('Up Next Session') && beforeDigest.includes('Up next') && beforeDigest.includes('Pinned Helper') && beforeDigest.includes('Unread Checklist Session') && beforeDigest.includes('2 unread') && beforeDigest.includes('Archived Done Session'), 'Unified Agents must keep read (0 unread) and unread sessions visible in recency order (R381/R383)');
  assert.ok(beforeDigest.indexOf('External Antigravity Session') < beforeDigest.indexOf('Up Next Session') && beforeDigest.indexOf('Up Next Session') < beforeDigest.indexOf('Unread Checklist Session') && beforeDigest.indexOf('Unread Checklist Session') < beforeDigest.indexOf('Pinned Helper') && beforeDigest.indexOf('Pinned Helper') < beforeDigest.indexOf('Needs Session') && beforeDigest.indexOf('Needs Session') < beforeDigest.indexOf('Working Session') && beforeDigest.indexOf('Working Session') < beforeDigest.indexOf('Archived Done Session'), 'Agents must sort strictly by most recently updated activity descending including 0-unread sessions (R381/R383)');
  assert.ok(afterDigest.includes('1 scheduled') && afterDigest.includes('Nightly Audit') && !afterDigest.includes('Finished') && !afterDigest.includes('Paused') && !afterDigest.includes('Archived Done Session') && !afterDigest.includes('Unread Checklist Session') && !afterDigest.includes('External Antigravity Session') && !afterDigest.includes('Pinned Helper'), 'Only scheduled sessions belong in Digest; read sessions stay visible in Agents (R383)');
  const hRev = mkHome([[{ ...extIdle, reviewed_at: 5000 }], [schedItem], [{ ...pinnedIdle, reviewed_at: 4700 }]]);
  const [revBefore, revAfter = ''] = hRev.split('<details class="digest"');
  assert.ok(revBefore.includes('<div class="label">Agents</div>') && revBefore.includes('Pinned Helper') && revBefore.includes('External Antigravity Session') && revBefore.indexOf('External Antigravity Session') < revBefore.indexOf('Pinned Helper'), 'Reviewed 0-unread sessions must stay in recency-ordered Agents without disappearing (R383)');
  assert.ok(revAfter.includes('1 scheduled') && !revAfter.includes('1 paused') && !revAfter.includes('External Antigravity Session') && !revAfter.includes('Pinned Helper'), 'Digest must only hold scheduled sessions once read sessions stay on Home');
  const hUpdatedAgain = mkHome([[{ ...extIdle, reviewed_at: 5000, updated: 6000 }]]);
  assert.ok(hUpdatedAgain.includes('<div class="label">Agents</div>') && hUpdatedAgain.includes('External Antigravity Session') && !hUpdatedAgain.includes('1 paused'), 'Newer activity keeps session at the top of unified Agents');
  const panelsSrc = fs.readFileSync(path.join(__dirname, '../../product-design/web/panels.js'), 'utf8');
  assert.ok(!panelsSrc.includes('const revRow') && !panelsSrc.includes('const pinRow'), 'panels.js must delete redundant revRow and pinRow helpers');
});

// Run the dashboard's inline Activity and pagination code against a minimal display.
async function activityView(id = 4) {
  const page = fs.readFileSync(path.join(__dirname, '../../product-design/web/index.html'), 'utf8');
  const panels = await import(require('node:url').pathToFileURL(path.join(__dirname, '../../product-design/web/panels.js')).href);
  const inline = page.slice(page.indexOf('const esc ='), page.indexOf("$('#scroll').onscroll"));
  const scroll = { scrollHeight: 600, clientHeight: 300, scrollTop: 120, dataset: {} };
  const prompt = { value: 'unsent draft' };
  const stats = { parses: 0, renders: 0, sidebar: 0, html: '' };
  const display = {
    set innerHTML(html) { stats.html = html; stats.renders++; scroll.scrollHeight = 600 + html.length; },
  };
  const chatMod = await load();
  const sandbox = {
    ...chatMod, ...panels, id,
    stepInfo(row) { stats.parses++; return chatMod.stepInfo(row); },
    $: selector => ({ '#view': display, '#scroll': scroll, '#prompt': prompt })[selector],
    JSON: { parse(text) { stats.parses++; return JSON.parse(text); }, stringify: JSON.stringify },
    renderSubRail() { stats.sidebar++; },
    renderObjectiveDash() { display.innerHTML = 'Workspace'; },
    renderSessionTasks() { display.innerHTML = 'Tasks'; },
    async fetch(url) {
      if (url.startsWith('/api/drafts')) return { ok: true, json: async () => ({}) };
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
  await poll({ log: [], subagents: [{ id: 4, status: 'done', updated: 999 }, { id: 3, status: 'working', updated: 100 }] });
  assert.equal(stats.parses, 1);
  assert.equal(stats.renders, 1);
  assert.equal(stats.sidebar, 2);
  assert.equal(chat.subagents[0].id, 3);
  assert.equal(chat.subagents[1].id, 4);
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
  assert.match(stats.html, /Load earlier logs/);
  await earlier({ log: [], has_older: false });
  assert.doesNotMatch(stats.html, /Load earlier logs/);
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

test('approvalPrimaryAction shows Publish now for direct-exec publish_addon approvals', async () => {
  const { approvalPrimaryAction } = await load();
  const act = approvalPrimaryAction({ tool: 'ui', action: 'publish_addon', direct_exec: true }, false);
  assert.equal(act.label, 'Publish now');
  assert.match(act.note, /Marketplace/i);
});

test('pending approval suppresses duplicate Web decision cards, clipped Waiting-on copy deduplicates, and mixed external+checklist tasks stay visible', async () => {
  const { activeDecisionTask, hasPendingApprovalFor } = await load();
  const { taskOutcomeWorkspaceHtml, homePageHtml } = await import('../../product-design/web/panels.js');
  const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const longNeed = 'Approve deleting the 74 old redundant items after verifying every kept item is safely organized into the 13 topic lists while all music lists remain untouched.';
  const clippedQ = longNeed.slice(0, 157) + '…';
  const baseTask = { id: 2328, agent_id: 564, title: 'Delete old items', status: 'needs', mode: 'checklist', workspace_decision: true, why: 'Waiting for owner approval', need: longNeed, clarify: { task_id: 2328, question: clippedQ, options: [{ label: 'Delete all', recommended: true }] }, updated: 500 };
  const apr = { id: 'apr-1', task_id: 2086, agent_id: 564, status: 'pending' };
  assert.equal(hasPendingApprovalFor(baseTask, [apr]), true);
  assert.equal(activeDecisionTask(baseTask, baseTask, new Map([[2328, baseTask]]), new Map(), [apr]), null);
  assert.equal(activeDecisionTask({ ...baseTask, has_pending_approval: true }, null, new Map(), new Map(), []), null);
  const aprHtml = taskOutcomeWorkspaceHtml({ inspected: { ...baseTask, has_pending_approval: true }, det: { updated: 500, outcome: '' }, pTasks: [], hasCanvas: false, loading: false, failed: false, ttsSpeaking: false, followUpQueued: false, now: 1000, ago: () => '1m', esc });
  assert.ok(!aprHtml.includes('>Waiting on<') && aprHtml.includes('approval banner above'), 'pending approval must suppress duplicate Waiting on copy');
  const normHtml = taskOutcomeWorkspaceHtml({ inspected: baseTask, det: { updated: 500, outcome: 'Verified live list.' }, pTasks: [], hasCanvas: false, loading: false, failed: false, ttsSpeaking: false, followUpQueued: false, now: 1000, ago: () => '1m', esc });
  assert.ok(!normHtml.includes('>Waiting on<') && normHtml.includes('Verified live list.'), 'long need matching clipped clarify question must not duplicate Waiting on');
  const extUnread = { id: 2331, mode: 'external', status: 'done', updated: 2000, reviewed_at: 0, title: 'Homepage plan' };
  const ckRead = { id: 2303, mode: 'checklist', status: 'done', updated: 1500, reviewed_at: 1500, title: 'Prototypes' };
  const hHtml = homePageHtml({ state: { approvals: [], always_on_agents: [], life_planner: { mode: 'off' }, now: 9000 }, sessions: [[extUnread, ckRead]], auditPlan: null, digestOpen: false, planHidAt: 0, isBgSvc: () => false, waiting: () => false, isScheduled: () => false, fmtSchedule: () => '', sessionTitle: t => t.title, originPill: () => '', recent: t => t.updated, metaLine: () => '', approvals: () => '', auditPlanHtml: () => '', ago: () => '1m', plural: (n, w) => `${n} ${w}`, esc });
  assert.match(hHtml, /1 unread/, 'external unread tasks must not be hidden by merged checklist tasks');
  const idxHtml = fs.readFileSync(path.join(__dirname, '..', '..', 'product-design', 'web', 'index.html'), 'utf8');
  assert.ok(idxHtml.includes("x.mode === 'checklist' || x.mode === 'external'"), 'index.html panelTasksFor must preserve external tasks alongside checklist tasks');
  assert.ok(!normHtml.includes('‹ Live App') && idxHtml.includes('data-pane="tasks"') && !idxHtml.includes('Live App'), 'Live App feature must be removed across Web UI');
  assert.ok(idxHtml.includes('rendersDecisionInline') && idxHtml.includes('inlineDecisionCardHtml') && idxHtml.includes('selectedChoiceChipHtml') && idxHtml.includes('#inline-decision [data-option]'), 'Web UI must render ask_owner/needs decisions inline inside scrollable Task Outcomes instead of clipping the page above the composer');
  // #2883: viewing T_other never falls back to session T_waiting, never leaks mismatched clarify.task_id, and syncs renderTop() on auto-selected panel tasks.
  const tOther = { id: 2329, agent_id: 564, title: 'Inspect report', status: 'done', mode: 'checklist', outcome: 'Report verified.', updated: 600 };
  const tMismatched = { ...baseTask, id: 2330, clarify: { task_id: 2328, question: 'Other Q', options: [{ label: 'Opt' }] } };
  assert.equal(activeDecisionTask(baseTask, tOther, new Map([[2328, baseTask], [2329, tOther]]), new Map(), []), null);
  assert.equal(activeDecisionTask(null, tMismatched, new Map([[2328, baseTask], [2330, tMismatched]]), new Map(), []), null);
  const otherOutHtml = taskOutcomeWorkspaceHtml({ inspected: tOther, det: { updated: 600, outcome: 'Report verified.' }, pTasks: [baseTask, tOther], hasCanvas: false, loading: false, failed: false, ttsSpeaking: false, now: 1000, ago: () => '1m', esc, inlineDecision: baseTask, selectedOptionIndex: 0 });
  assert.ok(otherOutHtml.includes('Report verified.') && !otherOutHtml.includes('id="inline-decision"') && !otherOutHtml.includes('Delete all'), 'taskOutcomeWorkspaceHtml must never render another task decision card inside T_other');
  assert.ok(idxHtml.includes('openPanelTaskId ? (byId.get(openPanelTaskId) || null)') && idxHtml.includes('activeDecisionTask(openPanelTaskId ? null :') && !idxHtml.includes('function toggleSubRail(open) { if (!open) openPanelTaskId = 0;'), 'Web index.html must strictly scope focusedNeedTask/activeDecision to openPanelTaskId and keep openPanelTaskId on sidebar collapse');
  // #2884: never-override-while-viewing + append-only outcome revision switcher on Web.
  const { resolveOutcomeRevisionView, syncViewedOutcomeRev } = await import('../../product-design/web/panels.js');
  const rev1 = { id: 701, rev: 1, at: 100_000, status: 'done', why: '', need: '', outcome: 'Version one report', outcome_html: '<div>v1</div>', outcome_diff: '', is_current: false }, rev2 = { id: 0, rev: 2, at: 400_000, status: 'done', why: '', need: '', outcome: 'Version two report', outcome_html: '<div>v2</div>', outcome_diff: '', is_current: true }, revMap = new Map(), revAgo = (n, t) => (n - t) < 60_000 ? 'now' : `${Math.floor((n - t) / 60_000)}m`;
  syncViewedOutcomeRev(revMap, 2884, { updated: 100_000, outcome_history: [{ ...rev1, id: 0, is_current: true }] }, 100_000); syncViewedOutcomeRev(revMap, 2884, { updated: 400_000, outcome_history: [rev1, rev2] }, 400_000);
  const rvPin = resolveOutcomeRevisionView({ outcome_history: [rev1, rev2] }, revMap.get(2884));
  const rvPinHtml = taskOutcomeWorkspaceHtml({ inspected: { id: 2884, title: 'Summary', status: 'done', outcome: rev2.outcome, updated: 400_000 }, det: { id: 2884, updated: 400_000, outcome: rev2.outcome, outcome_html: rev2.outcome_html, outcome_history: [rev1, rev2] }, pTasks: [], hasCanvas: false, now: 400_000, ago: revAgo, esc, revView: revMap.get(2884) });
  const rvAllHtml = taskOutcomeWorkspaceHtml({ inspected: { id: 2884, title: 'Summary', status: 'done', outcome: rev2.outcome, updated: 400_000 }, det: { id: 2884, updated: 400_000, outcome: rev2.outcome, outcome_html: rev2.outcome_html, outcome_history: [rev1, rev2] }, pTasks: [], hasCanvas: false, now: 400_000, ago: revAgo, esc, revView: { rev: 0, showAll: true } });
  const webCss = fs.readFileSync(path.join(__dirname, '..', '..', 'product-design', 'web', 'app.css'), 'utf8');
  assert.ok(rvPin.displayed?.rev === 1 && rvPin.hasNewer && !rvPin.showAll && rvPinHtml.includes('Version one report') && !rvPinHtml.includes('Version two report') && rvPinHtml.includes('New update available') && rvPinHtml.includes('selectOutcomeRev(2884,2)') && rvPinHtml.includes('/api/tasks/2884/outcome/view?rev=701') && rvAllHtml.includes('v1 — 5m ago') && rvAllHtml.includes('Latest — now') && rvAllHtml.indexOf('Version one report') < rvAllHtml.indexOf('Version two report') && idxHtml.includes('viewedOutcomeRev') && idxHtml.includes('selectOutcomeRev') && webCss.includes('.rev-pill.on') && webCss.includes('font-weight:500'));
});

test('Life Coach Must complete toggle, UTC Z/offset timezone conversion, and Enter-to-confirm focus without Confirm buttons', async () => {
  const html = fs.readFileSync(path.join(__dirname, '../../product-design/web/planner.html'), 'utf8'), vm = require('node:vm');
  assert.ok(html.includes('lp-must-pill') && html.includes('data-must=') && html.includes('data-exmust=') && html.includes('id="m-must"') && html.includes('id="ws-must"'));
  assert.ok(!html.includes('· Draft') && !html.includes('id="m-confirm"') && !html.includes('id="ws-confirm"') && html.includes('id="lp-body" tabindex="-1"') && html.includes('id="m-pop" tabindex="-1"') && html.includes('.lp-popover:focus,#lp-body:focus{outline:none}'));
  // 1. Must complete toggle persists, sorts first, and rescheduleItems respects circadian active_window.
  const writes = [], mcPay = { section: 'calendar', goals: [], lp: { active_window: { start_min: 760, end_min: 1530, label: '12:40–01:30' }, plan: { generated_at: 100, tz_offset: '-06:00', local_now: '2026-12-25T10:00:00-06:00', items: [
    { id: 'c1', kind: 'calendar', title: 'Routine review', start: '2026-12-26T14:00:00-06:00', end: '2026-12-26T14:30:00-06:00', status: 'pending', priority: 5, must_complete: false, reminder_ids: ['r1'] },
    { id: 'r1', kind: 'reminder', title: 'Routine review', block_id: 'c1', status: 'pending', priority: 5, must_complete: false },
    { id: 'c2', kind: 'calendar', title: 'Submit grant', start: '2026-12-27T15:00:00-06:00', end: '2026-12-27T15:45:00-06:00', status: 'pending', priority: 5, must_complete: false, reminder_ids: ['r2'] },
    { id: 'r2', kind: 'reminder', title: 'Submit grant', block_id: 'c2', status: 'pending', priority: 5, must_complete: false },
  ], existing_reminders: [{ external_id: 'ar-1', title: 'Call bank', completed: false, must_complete: false }, { external_id: 'ar-2', title: 'Pay rent', completed: false, must_complete: false }] } } };
  const w1 = vm.createContext({ window: { hive: { action: p => { writes.push(p); return Promise.resolve({ ok: true }); } }, addEventListener() {} }, render() {}, renderBar() {}, renderPop() {}, setHi() {}, resumeUpdates() {}, setTimeout() {}, clearTimeout() {}, structuredClone });
  vm.runInContext(html.slice(html.indexOf('const BOOT='), html.indexOf('function renderBar()')).replace('/*planner*/{}', JSON.stringify(mcPay)), w1);
  assert.equal(vm.runInContext("toggleMustComplete('r2', false)", w1), true);
  assert.deepEqual([vm.runInContext("ITEMS.find(x=>x.id==='r2').must_complete", w1), vm.runInContext("ITEMS.find(x=>x.id==='c2').must_complete", w1), vm.runInContext("ITEMS.find(x=>x.id==='c2').priority", w1)], [true, true, 1]);
  assert.equal(vm.runInContext("toggleMustComplete('ex:ar-2', true)", w1), true);
  assert.ok(vm.runInContext("EX_REMS.find(x=>x.external_id==='ar-2').must_complete", w1) && writes.some(w => w.kind === 'planner_update_items' && Array.isArray(w.existing_reminders)));
  assert.deepEqual(Array.from(vm.runInContext("ITEMS.filter(i=>i.kind==='reminder').sort((a,b)=>(isMust(b)?1:0)-(isMust(a)?1:0)).map(i=>i.id)", w1)), ['r2', 'r1']);
  const placedMc = vm.runInContext("prioritizeAsap(['c1', 'c2'], '2026-12-25T10:00:00-06:00')", w1);
  assert.ok(placedMc[0].id === 'c2' && placedMc[0].start === '2026-12-25T12:40:00-06:00' && placedMc[1].s >= 760);
  // 2. UTC Z & mismatched-offset ISO conversion into PLAN.tz_offset while preserving matching/offsetless wall-clock times.
  const tzPay = { section: 'calendar', goals: [], lp: { active_window: { start_min: 760, end_min: 1530 }, plan: { generated_at: 200, tz_offset: '-06:00', local_now: '2026-12-27T12:00:00-06:00',
    items: [{ id: 'c1', kind: 'calendar', title: 'Prep slides', start: '2026-12-27T13:30:00-06:00', end: '2026-12-27T14:30:00-06:00', status: 'pending', priority: 5 }],
    existing_events: [{ title: 'Weekly AI Chit Chat', start: '2026-12-27T19:30:00Z', end: '2026-12-27T21:00:00Z', all_day: false }, { title: 'Evening Sync', start: '2026-12-28T01:00:00Z', end: '2026-12-28T02:00:00Z', all_day: false }], existing_reminders: [] } } };
  const w2 = vm.createContext({ window: { hive: { action: () => Promise.resolve({ ok: true }) }, addEventListener() {} }, render() {}, renderBar() {}, renderPop() {}, setHi() {}, resumeUpdates() {}, setTimeout() {}, clearTimeout() {}, structuredClone });
  vm.runInContext(html.slice(html.indexOf('const BOOT='), html.indexOf('function renderBar()')).replace('/*planner*/{}', JSON.stringify(tzPay)), w2);
  assert.deepEqual([vm.runInContext("parseDay('2026-12-27T19:30:00Z')", w2), vm.runInContext("parseMin('2026-12-27T19:30:00Z')", w2), vm.runInContext("parseMin('2026-12-27T21:00:00Z')", w2)], ['2026-12-27', 810, 900]);
  assert.deepEqual(Array.from(vm.runInContext("blockSpan({start:'2026-12-27T19:30:00Z',end:'2026-12-27T21:00:00Z'},'2026-12-27')", w2)), [810, 900]);
  assert.deepEqual([vm.runInContext("parseDay('2026-12-28T01:00:00Z')", w2), vm.runInContext("parseMin('2026-12-28T01:00:00Z')", w2), vm.runInContext("blockSpan({start:'2026-12-28T01:00:00Z',end:'2026-12-28T02:00:00Z'},'2026-12-28')", w2)], ['2026-12-27', 1140, null]);
  assert.deepEqual(Array.from(vm.runInContext("blockSpan({start:'2026-12-28T01:00:00Z',end:'2026-12-28T02:00:00Z'},'2026-12-27')", w2)), [1140, 1200]);
  assert.match(vm.runInContext("fmtDay('2026-12-28T01:00:00Z')", w2), /Dec 27/);
  assert.deepEqual([vm.runInContext("parseDay('2026-12-27T15:00:00-05:00')", w2), vm.runInContext("parseMin('2026-12-27T15:00:00-05:00')", w2), vm.runInContext("parseMin('2026-12-27T13:30:00-06:00')", w2), vm.runInContext("parseMin('2026-12-27T13:30:00')", w2), vm.runInContext("parseDay('2026-12-27')", w2)], ['2026-12-27', 840, 810, 810, '2026-12-27']);
  assert.equal(vm.runInContext("prioritizeAsap(['c1'], '2026-12-27T13:20:00-06:00')", w2)[0].start, '2026-12-27T15:15:00-06:00');
  vm.runInContext("PLAN.tz_offset=''", w2); const expLoc = new Date('2026-12-27T19:30:00Z');
  assert.equal(vm.runInContext("parseMin('2026-12-27T19:30:00Z')", w2), expLoc.getHours() * 60 + expLoc.getMinutes());
  // 3. Enter-to-confirm works while LP.running, moves focus off buttons/composer, and flashes on already-synced items.
  const scriptSrc = html.slice(html.indexOf('<script>') + 8, html.lastIndexOf('</script>')), actions = [], docListeners = {};
  let winFocused = 0, activeEl = null;
  const makeEl = (id, tag = 'DIV', opts = {}) => ({
    id, tagName: tag, style: {}, dataset: opts.dataset || {}, value: opts.value || '', scrollTop: 0, scrollHeight: 32, blurred: 0, focused: 0, focusOpts: null, _html: '',
    classList: { add() {}, remove() {}, toggle() {}, contains: () => false },
    get innerHTML() { return this._html; },
    set innerHTML(v) {
      this._html = String(v);
      const valOf = eid => (this._html.match(new RegExp(`id="${eid}"[^>]*value="([^"]*)"`)) || [])[1] || '';
      if (id === 'lp-pop') {
        if (this._html.includes('id="m-pop"')) {
          Object.assign(els, { 'm-pop': makeEl('m-pop'), 'm-t': makeEl('m-t', 'INPUT', { value: valOf('m-t') }), 'm-p': makeEl('m-p', 'INPUT', { value: valOf('m-p') || 'projects' }), 'm-cal': makeEl('m-cal', 'INPUT', { value: valOf('m-cal') || 'Hive' }), 'm-d': makeEl('m-d', 'INPUT', { value: valOf('m-d') }), 'm-s': makeEl('m-s', 'INPUT', { value: valOf('m-s') }), 'm-e': makeEl('m-e', 'INPUT', { value: valOf('m-e') }), 'm-n': makeEl('m-n', 'TEXTAREA') });
          for (const bid of ['m-ws', 'm-quote', 'm-must', 'm-asap', 'm-later', 'm-done-hd']) els[bid] = makeEl(bid, 'BUTTON');
        } else delete els['m-pop'];
      }
      if (id === 'lp-body' && this._html.includes('id="ws-wrap"')) {
        Object.assign(els, { 'ws-wrap': makeEl('ws-wrap'), 'ws-title': makeEl('ws-title', 'INPUT', { value: 'Draft Block' }), 'ws-newstep': makeEl('ws-newstep', 'INPUT'), 'ws-newdoc': makeEl('ws-newdoc', 'INPUT') });
        for (const bid of ['ws-quote', 'ws-del', 'ws-done', 'ws-must']) els[bid] = makeEl(bid, 'BUTTON');
      }
      if (id === 'lp-body' && this._html.includes('id="b-addrem"')) Object.assign(els, { 'b-addrem': makeEl('b-addrem', 'BUTTON'), 'lp-scroll': makeEl('lp-scroll'), 'lp-sbody': makeEl('lp-sbody') });
      if (id === 'lp-bar' && this._html.includes('id="b-more"')) els['b-more'] = makeEl('b-more', 'BUTTON');
    },
    focus(o) { this.focused++; this.focusOpts = o || null; activeEl = this; }, blur() { this.blurred++; if (activeEl === this) activeEl = null; },
    select() {}, click() {}, getBoundingClientRect: () => ({ left: 100, right: 240, top: 120, bottom: 180, width: 140, height: 60 }),
    closest: sel => (opts.closest ? opts.closest(sel) : null), querySelector: () => null, querySelectorAll: () => [],
  });
  const els = Object.fromEntries(['lp-bar', 'lp-next-host', 'lp-reply-host', 'lp-custom', 'lp-body', 'lp-steer', 'lp-pop'].map(k => [k, makeEl(k)]));
  const doc = { get activeElement() { return activeEl; }, body: { style: {} }, getElementById: id => els[id] || null, querySelector: () => null, querySelectorAll: () => [], addEventListener: (ev, fn) => { (docListeners[ev] ||= []).push(fn); } };
  const entPay = { section: 'calendar', goals: [], lp: { running: true, plan: { generated_at: 300, tz_offset: '-06:00', local_now: '2026-12-25T13:00:00-06:00', items: [
    { id: 'cal-draft', kind: 'calendar', title: 'Draft Block', start: '2026-12-25T14:00:00-06:00', end: '2026-12-25T15:00:00-06:00', status: 'pending', external_id: '' },
    { id: 'cal-draft-2', kind: 'calendar', title: 'Draft Block 2', start: '2026-12-25T15:30:00-06:00', end: '2026-12-25T16:30:00-06:00', status: 'proposed', external_id: '' },
    { id: 'cal-synced', kind: 'calendar', title: 'Synced Block', start: '2026-12-25T17:00:00-06:00', end: '2026-12-25T18:00:00-06:00', status: 'applied', external_id: 'ek-1' },
  ], existing_events: [], existing_reminders: [] } } };
  const win = { innerWidth: 1280, innerHeight: 800, focus() { winFocused++; }, addEventListener() {}, hive: { state: { embed_composer: true }, action: p => { actions.push(p); return Promise.resolve({ ok: true }); } } };
  const w3 = vm.createContext({ window: win, document: doc, innerWidth: 1280, innerHeight: 800, parent: null, setTimeout: () => 1, clearTimeout() {}, setInterval: () => 1, structuredClone });
  vm.runInContext(scriptSrc.replace('/*planner*/{}', JSON.stringify(entPay)), w3);
  const pressEnter = () => { let prevented = false, stopped = false; const ev = { key: 'Enter', metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, isComposing: false, preventDefault() { prevented = true; }, stopPropagation() { stopped = true; } }; for (const fn of (docListeners.keydown || [])) fn(ev); return { prevented, stopped }; };
  const composerTa = makeEl('s-in', 'TEXTAREA'); activeEl = composerTa;
  win.__plannerTest.openItem('cal-draft', null, false);
  assert.ok(!els['lp-pop'].innerHTML.includes('m-confirm') && composerTa.blurred === 1 && winFocused >= 1 && activeEl === els['m-pop'] && els['m-pop'].focusOpts?.preventScroll === true);
  const e1 = pressEnter(); await new Promise(r => setImmediate(r));
  assert.ok(e1.prevented && actions.some(a => a.kind === 'planner_apply' && a.item_ids.includes('cal-draft')));
  actions.length = 0; const chkBtn = makeEl('chk-2', 'BUTTON', { dataset: { pick: 'cal-draft-2' }, closest: sel => sel.includes('.lp-ev') ? { dataset: { id: 'cal-draft-2' } } : null });
  activeEl = chkBtn; vm.runInContext("toggle(ITEMS.find(i => i.id === 'cal-draft-2'))", w3);
  assert.ok(chkBtn.blurred === 1 && activeEl === els['lp-body']);
  const e2 = pressEnter(); await new Promise(r => setImmediate(r));
  assert.ok(e2.prevented && actions.some(a => a.kind === 'planner_apply' && a.item_ids.includes('cal-draft-2')));
  actions.length = 0; vm.runInContext("selected.clear();toggle(ITEMS.find(i => i.id === 'cal-draft-2'))", w3); activeEl = chkBtn; const pb = chkBtn.blurred;
  const e3 = pressEnter(); await new Promise(r => setImmediate(r));
  assert.ok(e3.prevented && e3.stopped && chkBtn.blurred === pb + 1 && actions.some(a => a.kind === 'planner_apply' && a.item_ids.includes('cal-draft-2')));
  actions.length = 0; win.__plannerTest.openItem('cal-synced', null, false);
  const e4 = pressEnter(); await new Promise(r => setImmediate(r));
  assert.ok(e4.prevented && actions.filter(a => a.kind === 'planner_apply').length === 0 && win.__plannerTest.state.flashMsg === 'Already synced to Calendar');
  win.__plannerTest.openTaskWorkspace('cal-draft');
  assert.ok(!els['lp-body'].innerHTML.includes('ws-confirm') && activeEl === els['lp-body']);
});

test('Unified shell Project -> Agent Session -> Task hierarchy, zoomable lightbox, CSS invariants, and clarify payload', async () => {
  const webDir = path.join(__dirname, '../../product-design/web'), { pathToFileURL } = require('node:url'), indexSrc = fs.readFileSync(path.join(webDir, 'index.html'), 'utf8'), chatSrc = fs.readFileSync(path.join(webDir, 'chat.js'), 'utf8'), panelsSrc = fs.readFileSync(path.join(webDir, 'panels.js'), 'utf8'), v5Css = fs.readFileSync(path.join(webDir, 'calm-rail-v5.css'), 'utf8'), mcpSrc = fs.readFileSync(path.join(webDir, 'mcp-tasks.html'), 'utf8');
  assert.ok(!fs.existsSync(path.join(webDir, 'focus.js')));
  assert.ok(indexSrc.includes('href="calm-rail-v5.css"') && indexSrc.includes("import('./calm-rail-v5.js')") && indexSrc.includes('createCalmRailV5Controller(') && indexSrc.includes('bindStructuredReviewHandlers(') && !indexSrc.includes('toggleCalmRailV5') && !indexSrc.includes('focus.js') && !indexSrc.includes('layout-toggle'));
  assert.ok(indexSrc.includes('class="lb-stage"') && indexSrc.includes('class="lb-controls"') && indexSrc.includes('id="lb-native"') && indexSrc.includes('createImageLightboxController') && indexSrc.includes('renderOwnerMessagePartsHtml') && chatSrc.includes('lightboxNativeZoom') && chatSrc.includes('zoomLightboxAt') && chatSrc.includes('class="attachment attachment-img"'));
  assert.ok(mcpSrc.includes('class="mcp-img"') && mcpSrc.includes('openMcpLightbox'));
  assert.ok(panelsSrc.includes('structuredReviewHtml(') && !panelsSrc.includes('Interface Layout') && !panelsSrc.includes('Classic layout') && panelsSrc.includes('inlineDecisionCardHtml('));
  assert.ok(v5Css.includes('max-width:740px') && v5Css.includes('.v5-rbtn.on { background:var(--v5-act); color:var(--fg); font-weight:500; }') && v5Css.includes('.v5-tbtn.on { background:var(--v5-act); color:var(--fg); font-weight:500; }') && v5Css.includes('.sr-opt[aria-pressed="true"] { background:var(--honey-surface); border-color:rgba(91,155,248,.4); color:var(--fg); font-weight:500; }'));
  assert.ok(!/text-transform\s*:\s*uppercase|gradient\(|@keyframes\s+pulse/i.test(v5Css));
  const v5 = await import(pathToFileURL(path.join(webDir, 'calm-rail-v5.js')).href), { lightboxNativeZoom, clampLightboxPan, zoomLightboxAt } = await load(), esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const state = { now: Date.now(), approvals: [], projects: [{ slug: 'hive', name: 'Hive', path: '/tmp/hive' }], apps: [{ slug: 'life-coach', title: 'Life Coach', kind: 'app', description: 'Daily planner' }], objects: [{ id: 1, kind: 'note', title: 'Release plan', summary: 'Ship calmly', updated: Date.now() }], tasks: [{ id: 77, project: 'hive', session_title: 'Release session', title: 'External review task', status: 'needs', agent_role: 'external', agent_name: 'codex:77', agent_id: 9, updated: Date.now() }, { id: 78, project: '/tmp/hive', session_title: 'Release session', title: 'Verify staging build', status: 'working', agent_role: 'external', agent_name: 'codex:77', agent_id: 9, updated: Date.now() - 1000 }] };
  const projects = v5.deriveProjects(state), views = v5.deriveViews(state);
  const html = v5.renderCalmRailShellHtml({ state, ui: { route: 'home', doneSched: new Set() }, projects, views, market: [], esc });
  const projHtml = v5.renderCalmRailShellHtml({ state, ui: { route: 'project', projectSlug: 'hive' }, projects, views, market: [], esc });
  const agentHtml = v5.renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: 'x:codex:77', agentTab: 'tasks' }, projects, views, market: [], esc });
  const taskHtml = v5.renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 78 }, projects, views, market: [], taskOutcomeHtml: '<div class="task-ws">Working</div>', esc });
  assert.ok((html.match(/<aside\b/g) || []).length === 1 && !html.includes('Classic layout') && !html.includes('Focus layout') && !html.includes('·'));
  assert.ok(projHtml.includes('1 agent, 2 tasks') && projHtml.includes('data-v5-agent="x:codex:77"') && projHtml.includes('Release session') && !projHtml.includes('·'));
  assert.ok(agentHtml.includes('External review task') && agentHtml.includes('Verify staging build') && agentHtml.includes('id="v5-session-composer"') && agentHtml.includes('Transfer to Hive') && !agentHtml.includes('Live App') && !agentHtml.includes('class="ov-menu"') && !agentHtml.includes('·'));
  assert.ok(taskHtml.includes('data-v5-agent="x:codex:77"') && !taskHtml.includes('data-v5-sesstasks') && !taskHtml.includes('id="v5-task-reply"') && !taskHtml.includes('Live App'));
  assert.ok(html.includes('data-v5-route="new_session"') && html.includes('data-v5-railtab="projects"') && html.includes('data-v5-railtab="sessions"') && html.includes('data-v5-route="view"') && !indexSrc.includes('Open Folder'));
  const nz = lightboxNativeZoom({ naturalWidth: 2400, naturalHeight: 1600, viewportWidth: 1200, viewportHeight: 800 });
  assert.ok(nz.nativeZoom > 2 && clampLightboxPan({ zoom: 1, panX: 50, panY: 50, fitW: 800, fitH: 600, viewportWidth: 1200, viewportHeight: 800 }).panX === 0);
  assert.equal(zoomLightboxAt({ zoom: 1, panX: 0, panY: 0, nextZoom: 2, cursorX: 700, cursorY: 400, centerX: 600, centerY: 400, fitW: 1000, fitH: 600, viewportWidth: 1200, viewportHeight: 800, maxZoom: 6 }).panX, -100);
  const clarify = { id: 'cl-77', task_id: 77, question: 'Confirm deploy', fields: [{ id: 'env', label: 'Target', kind: 'choice', default: 'staging', options: ['staging', 'prod'] }, { id: 'ok', label: 'Ready', kind: 'confirm', default: true, required: true }] }, posted = [];
  v5.bindStructuredReviewHandlers({ api: async (u, b, m) => { posted.push({ u, b, m }); return { ok: true }; }, getClarify: id => +id === 77 ? clarify : null, onSubmitted() {}, note() {}, rerender() {} });
  await globalThis.__hiveSrSubmit(77, 'cl-77');
  assert.deepEqual([posted.length, posted[0].u, posted[0].b.answers], [1, '/api/tasks/77/clarify', { env: 'staging', ok: true }]);
});
