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

test('Knowledge normalization, proactive clarify recovery cards, and influence disclosure stay clean', async () => {
  const { normalizeMemoryFacts, clarifyNeedsHtml, isNeedsError, influenceMsgHtml } = await load();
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
  const cHtml = clarifyNeedsHtml({ id: 9, has_view: true, needs_is_error: false, need: 'Choose UI placement', clarify: { options: [{ label: 'Quiet drawer', detail: 'Collapsed', recommended: true }, { label: 'Inline banner', detail: 'Always visible', recommended: false }] } }, 'Choose UI placement', esc, [{ id: 'codex', label: 'Codex', default: false }], true);
  assert.ok(cHtml.includes('Choose in Workspace') && cHtml.includes('Quiet drawer') && !cHtml.includes('★') && cHtml.includes('answerClarify(9,0)') && !cHtml.includes('Switch to Codex'));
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

test('sessionContent separates clean replies from two-way logs and strips trailing end_turn JSON', async () => {
  const { sessionContent, stripTrailingEndTurn } = await load();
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
test('A current question lives next to the Workspace composer, with past requests retained',async()=>{
  const {sessionContent,decisionHtml}=await load();
  const task={id:9,status:'needs',why:'Device unreachable',need:'Connect the device.'};
  const rows=[{id:1,who:'needs you',text:'Older request'},{id:2,who:'needs you',text:task.need}];
  assert.deepEqual(sessionContent(task,rows).logs.map(r=>r.id),[1]);
  assert.deepEqual(sessionContent({...task,status:'done'},rows).logs,rows);
  assert.equal(decisionHtml(task,null,String),'<strong class="dec-prompt">Connect the device.</strong><div class="dec-why">Device unreachable</div>');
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

test('Web index shell invariants, sortPanelTasks, email-style auto-read, and renderRichOutcomeHtml work cleanly', async () => {
  const { isPanelTaskUnread, sortPanelTasks, shouldAutoMarkReadOnLeave, renderRichOutcomeHtml } = await load();
  const html = fs.readFileSync(path.join(__dirname, '../../product-design/web/index.html'), 'utf8');
  const css = fs.readFileSync(path.join(__dirname, '../../product-design/web/app.css'), 'utf8');
  assert.ok(html.includes('href="app.css"') && css.includes('overflow-x:hidden') && html.includes('id="img-lightbox"') && html.includes('openLightbox'));
  assert.ok(!html.includes('toggleApprovalEdit') && !html.includes('onApprovalEditInput') && !html.includes('edited_subject') && !html.includes('edited_body'), 'web approvals must not expose removed inline editing controls or payloads');
  assert.ok(!html.includes('data-view="rules">Rules<') && !html.includes('<main ') && !html.includes('openOrchestrator'), 'legacy <main> shell and Orchestrator UI must be completely purged');
  assert.ok(html.includes("mod && !e.shiftKey && k === 'e'") && html.includes('id="sel-reply">Quote<span class="kbd">⌘E</span>'), 'Web Quote button must show ⌘E shortcut label and bind Cmd/Ctrl+E');
  assert.ok(css.includes('#sel-reply') && css.includes('z-index:9500'), 'Web Quote button must float at top z-index');

  const tasks = [
    { id: 1, status: 'done', updated: 500, reviewed_at: 500 },
    { id: 2, status: 'working', updated: 600, reviewed_at: 0 },
    { id: 3, status: 'done', updated: 400, reviewed_at: 0 },
    { id: 4, status: 'needs', updated: 300, reviewed_at: 0 },
    { id: 5, status: 'done', updated: 700, reviewed_at: 650 },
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
});

test('rich task outcomes render colored diffs, embedded outcome HTML, Settings tabs, Voice TTS, optimistic read guard, and decluttered decision options', async () => {
  const { renderDiffOutcomeHtml, renderRichOutcomeHtml, decisionHtml, PENDING_STATUSES, STATUS_LABELS, inferredTaskProvider, taskDisplayEffort, isNeedsError, isPanelTaskUnread, clarifyKey, activeDecisionTask, createOptimisticReadGuard, decorateTaskWorkspaceHtml } = await load();
  const { taskOutcomeWorkspaceHtml, devicesPageHtml, createReadAloudController } = await import('../../product-design/web/panels.js');
  const esc = t => String(t ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const diffHtml = renderDiffOutcomeHtml('diff --git a/app.rs b/app.rs\n--- a/app.rs\n+++ b/app.rs\n@@ -1 +1 @@\n-old()\n+new()\n', esc), fenced = renderRichOutcomeHtml('```diff\ndiff --git a/x.js b/x.js\n@@ -1 +1 @@\n-a\n+b\n```', esc);
  assert.ok(/class="diff-wrap"/.test(diffHtml) && /data-v5-open-diff="app\.rs"/.test(diffHtml) && /class="add">\+1</.test(diffHtml) && /class="del">-1</.test(diffHtml) && !/class="diff-add"/.test(diffHtml) && /class="diff-wrap"/.test(fenced));
  const wsHtml = taskOutcomeWorkspaceHtml({ inspected: { id: 99, title: 'Refactor', status: 'done', updated: 100 }, det: { outcome: 'Cleaned.', outcome_html: '<div>Chart</div>', outcome_diff: 'diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n-x\n+y', updated: 100, controls: [{ key: 'autonomy_mode', title: 'Autonomy Level', detail: 'Controls approvals', section: 'general', current: 'standard', target_value: 'high', undo_value: 'standard', active: false, button_label: 'Switch to High Autonomy' }], recalled: [{ kind: 'rule', id: 217, title: 'Do not use Cloudflare', quote: 'the rule i said no cf', changed_to: 'Skipped Cloudflare', source: 'influence' }], steps: [{ id: 1, at: 100, who: 'command', text: 'cargo test' }] }, hasCanvas: false, kept: false, now: 120, ago: () => 'now', stepInfo: s => ({ label: s.text }), esc });
  assert.ok(/\/api\/tasks\/99\/outcome\/view/.test(wsHtml) && /class="diff-wrap"/.test(wsHtml) && /Quick Settings/.test(wsHtml) && /Switch to High Autonomy/.test(wsHtml) && /Adapted to 1 preference/.test(wsHtml) && /removeTaskRecalled/.test(wsHtml) && /Activity &amp; logs/.test(wsHtml));
  assert.ok(wsHtml.includes('class="task-ws-ghost"') && wsHtml.includes('>Listen</button>') && (wsHtml.includes('(⌘L)') || wsHtml.includes('(Ctrl+L)')) && !wsHtml.includes('Follow up<span class="kbd">') && !wsHtml.includes('<span class="kbd">L</span>') && !wsHtml.includes('<span class="kbd">R</span>'));
  const devHtml = devicesPageHtml({ state: { nodes: [], autonomy_mode: 'high', approval_policies: [{ tool: 'mac_shell', action: 'git_push', label: 'Non-force git push', detail: 'Allow regular push', configurable: true, allowed: true }] }, settingsTab: 'general', accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(/Export Setup/.test(devHtml) && /Import Setup/.test(devHtml) && /class="settings-nav"/.test(devHtml) && /Autonomy level/.test(devHtml) && !/Reinstall Hive/.test(devHtml));
  const rulesTabHtml = devicesPageHtml({ state: { nodes: [] }, settingsTab: 'rules', accountList: [], sources: [], ago: () => 'now', esc });
  const voiceTabHtml = devicesPageHtml({ state: { nodes: [] }, settingsTab: 'voice', accountList: [], sources: [], ago: () => 'now', esc });
  const kbHtml = fs.readFileSync(path.join(__dirname, '../../product-design/web/knowledge.html'), 'utf8');
  assert.ok(kbHtml.includes('Context Summary') && !kbHtml.includes("['transcripts','Transcriptions'") && voiceTabHtml.includes('tab=transcripts') && !kbHtml.includes('data-native="hive://memory/vault"'));
  assert.ok(rulesTabHtml.includes('Agent Rules') && rulesTabHtml.includes('Context Summary') && rulesTabHtml.includes('Site Playbooks'));
  const idxHtml = fs.readFileSync(path.join(__dirname, '../../product-design/web/index.html'), 'utf8');
  const appCss = fs.readFileSync(path.join(__dirname, '../../product-design/web/app.css'), 'utf8');
  assert.ok(!idxHtml.includes("needs: 'Needs you'") && !fs.existsSync(path.join(__dirname, '../../product-design/web/catchup.html')));
  assert.ok(appCss.includes('.step-box { display:flex; flex-direction:column; gap:6px; padding:4px 0 4px 16px; margin-left:6px; background:transparent; }') && !/\.step-(?:box|detail)\b[^{]*\{[^}]*border-left\s*:\s*[1-9]/i.test(appCss));
  const stopWsHtml = taskOutcomeWorkspaceHtml({ inspected: { id: 99, title: 'Refactor', status: 'done', updated: 100 }, det: { outcome: 'Done', updated: 100 }, ttsSpeaking: true, hasCanvas: false, kept: false, now: 120, ago: () => 'now', stepInfo: s => ({ label: s.text }), esc });
  assert.ok(voiceTabHtml.includes('Read aloud (Kokoro TTS)') && voiceTabHtml.includes('installTtsModel') && stopWsHtml.includes('is-stop') && stopWsHtml.includes('>Stop</span>'));
  let prompted = false;
  const ctrl = createReadAloudController({ api: async () => ({}), getChat: () => 1, getTask: () => ({ id: 99, title: 'Demo', outcome: 'Hello' }), getOutcome: () => null, getTtsStatus: async () => ({ vm_installed: false, size_mb: 310 }), onNeedDownload: () => { prompted = true; }, onStateChange: () => {}, note: () => {} });
  await ctrl.speakTask(99); ctrl.stop(); assert.ok(prompted && !ctrl.isSpeaking());
  assert.ok(idxHtml.includes("mod && !e.shiftKey && k === 'l'") && !idxHtml.includes("mod && !e.shiftKey && k === 'r'") && kbHtml.includes("mod&&e.key.toLowerCase()==='k'") && kbHtml.includes('class="kb-kbd"'));
  assert.ok(inferredTaskProvider({ provider: '', agent_kind: 'claude', agent_name: 'antigravity:conv-1' }) === 'antigravity' && inferredTaskProvider({ provider: '', agent_kind: 'claude', agent_name: 'codex:t1' }) === 'codex' && inferredTaskProvider({ provider: 'codex', agent_kind: 'claude', agent_name: 'antigravity:c1' }) === 'codex' && taskDisplayEffort({ agent_role: 'external', agent_effort: '' }) === '' && taskDisplayEffort({ agent_role: 'external', agent_effort: 'xhigh' }) === 'xhigh');
  assert.ok(STATUS_LABELS.waiting_on === 'Waiting' && PENDING_STATUSES.includes('waiting_on') && !isNeedsError({ status: 'waiting_on', needs_is_error: true, why: 'blocked' }) && !isPanelTaskUnread({ status: 'waiting_on', updated: 100, reviewed_at: 0 }));
  const decW = decorateTaskWorkspaceHtml(taskOutcomeWorkspaceHtml({ inspected: { id: 20, title: 'Deploy UI', status: 'waiting_on', depends_on: 19, updated: 100 }, det: null, pTasks: [{ id: 19, title: 'Build API', status: 'working' }, { id: 20, title: 'Deploy UI', status: 'waiting_on', depends_on: 19 }], hasCanvas: false, kept: false, now: 120, ago: () => 'now', stepInfo: () => ({ label: '' }), esc }), { id: 20, title: 'Deploy UI', status: 'waiting_on', depends_on: 19 }, [{ id: 19, title: 'Build API', status: 'working' }], esc);
  assert.ok(decW.includes('>Up next<') && decW.includes('Waiting on ') && decW.includes('onclick="openPanelTask(19)">Build API</button>') && !decW.includes('dep-chip') && !decW.includes('up-next-note') && decW.includes('task-ws-head') && !decW.includes('>Open</i>') && decorateTaskWorkspaceHtml('<button>Keep unread</button><button>Keeping unread</button>', { id: 1, status: 'done' }, [], esc) === '<button>Mark read</button><button>Mark read</button>');
  const vm = require('node:vm');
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
  const it2 = { id: 41, status: 'done', updated: 4000, reviewed_at: 0, checked_at: 0, unread_updates: 1 };
  const tok41 = guard.markRead(it2, 65000, 5000); guard.confirmRead(41, 5020, tok41);
  const sp2 = [{ id: 41, status: 'done', updated: 5020, reviewed_at: 0 }]; guard.reconcile(sp2, 66000);
  const sn2 = [{ id: 41, status: 'done', updated: 5050, reviewed_at: 0 }]; guard.reconcile(sn2, 67000);
  assert.ok(!isPanelTaskUnread(sp2[0]) && isPanelTaskUnread(sn2[0]));
  const fourOpts = [{ label: 'Import chat history from exports', detail: 'Extract structured timeline entries automatically', recommended: true }, { label: 'Search public archives and indexes', detail: 'Cross-reference historical registries across regions' }, { label: 'Upload scanned notebook pages', detail: 'Run OCR on handwritten notes into searchable profiles' }, { label: 'Build starter template manually', detail: 'Enter names and relationships directly on canvas' }];
  const dHtml = decisionHtml({ need: 'Choose one of the four starting options', why: 'Waiting for owner direction', clarify: { question: 'How would you like to start?', options: fourOpts } }, 2, esc);
  assert.ok(dHtml.includes('class="decision-options"') && dHtml.includes('data-option="3"') && fourOpts.every(o => dHtml.includes(o.label) && dHtml.includes(o.detail)), 'decisionHtml must render crisp stacked options');
  const wOnly = taskOutcomeWorkspaceHtml({ inspected: { id: 702, title: 'Setup', status: 'needs', updated: 1000, why: 'Waiting for owner direction', need: 'Choose one of the four starting options', progress: '[blocked] Choose one of the four starting options', outcome: '[blocked] Choose one of the four starting options' }, det: { why: 'Waiting for owner direction', need: 'Choose one of the four starting options', outcome: '[blocked] Choose one of the four starting options', updated: 1000 }, hasCanvas: false, kept: false, now: 1200, ago: () => 'now', stepInfo: () => ({ label: '' }), esc });
  assert.ok(wOnly.includes('Waiting on') && !wOnly.includes('[blocked]') && (wOnly.match(/Choose one of the four starting options/g) || []).length === 1 && !wOnly.includes('In progress — updates will appear here.'));
  const wClar = taskOutcomeWorkspaceHtml({ inspected: { id: 703, title: 'Setup', status: 'needs', workspace_decision: true, updated: 1000, why: 'Waiting for owner direction', need: 'How would you like to start?', progress: '[blocked] How would you like to start?', clarify: { question: 'How would you like to start?', options: [{ label: 'Path A' }] } }, det: { why: 'Waiting for owner direction', need: 'How would you like to start?', outcome: 'Preliminary scan found 12 relevant files.', updated: 1000 }, hasCanvas: false, kept: false, now: 1200, ago: () => 'now', stepInfo: () => ({ label: '' }), esc });
  assert.ok(!wClar.includes('[blocked]') && !wClar.includes('>Context<') && !wClar.includes('>Waiting on<') && wClar.includes('Preliminary scan found 12 relevant files.'));
  const tDoneEst = taskOutcomeWorkspaceHtml({ inspected: { id: 704, title: 'Build', status: 'done', updated: 1000, estimated_mins: 15, started_at: 10_000, completed_at: 10_000 + 680_000 }, det: { outcome: 'Built', updated: 1000 }, hasCanvas: false, kept: false, now: 700_000, ago: () => '1m', stepInfo: () => ({ label: '' }), esc });
  const tWorkEst = taskOutcomeWorkspaceHtml({ inspected: { id: 705, title: 'Sync', status: 'working', updated: 1000, estimated_mins: 10, started_at: 100_000 }, det: null, hasCanvas: false, kept: false, now: 280_000, ago: () => 'now', stepInfo: () => ({ label: '' }), esc });
  const tDoneOnly = taskOutcomeWorkspaceHtml({ inspected: { id: 706, title: 'Check', status: 'done', updated: 1000, started_at: 10_000, completed_at: 10_000 + 250_000 }, det: { outcome: 'Checked', updated: 1000 }, hasCanvas: false, kept: false, now: 300_000, ago: () => '1m', stepInfo: () => ({ label: '' }), esc });
  assert.ok(tDoneEst.includes('Took 11m 20s') && tWorkEst.includes('3m') && !tWorkEst.includes('Est 10m') && tDoneOnly.includes('Took 4m 10s'));
  const detHtml = renderRichOutcomeHtml('Lead sentence.\n\n<details><summary>Details</summary>\n- Bullet one\n</details>', esc);
  assert.ok(detHtml.includes('<details class="outcome-details"') && detHtml.includes('<summary') && detHtml.includes('Details') && detHtml.includes('<li>Bullet one</li>') && !detHtml.includes('&lt;details&gt;'));
  const lnkImgHtml = renderRichOutcomeHtml('- **[index.html](hive:///Users/you/index.html)**, [Proto 1](/api/files/home-prototype-1.html) and [notes](file:///Users/you/n.md)\n- ![Preview](/api/files/42)', esc);
  assert.ok(lnkImgHtml.includes('<strong><a href="hive:///Users/you/index.html"') && lnkImgHtml.includes('href="/api/files/home-prototype-1.html"') && lnkImgHtml.includes('href="file:///Users/you/n.md"') && lnkImgHtml.includes('<img src="/api/files/42"'));
});

test('approvalPrimaryAction shows Publish now for direct-exec publish_addon approvals', async () => {
  const { approvalPrimaryAction } = await load();
  const act = approvalPrimaryAction({ tool: 'ui', action: 'publish_addon', direct_exec: true });
  assert.equal(act.label, 'Publish now');
  assert.match(act.note, /Marketplace/i);
});

test('pending approval suppresses duplicate Web decision cards, clipped Waiting-on copy deduplicates, and outcome revisions pin while viewing', async () => {
  const { activeDecisionTask, hasPendingApprovalFor } = await load();
  const { taskOutcomeWorkspaceHtml, resolveOutcomeRevisionView, syncViewedOutcomeRev } = await import('../../product-design/web/panels.js');
  const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const longNeed = 'Approve deleting the 74 old redundant items after verifying every kept item is safely organized into the 13 topic lists while all music lists remain untouched.';
  const clippedQ = longNeed.slice(0, 157) + '…';
  const baseTask = { id: 2328, agent_id: 564, title: 'Delete old items', status: 'needs', mode: 'checklist', workspace_decision: true, why: 'Waiting for owner approval', need: longNeed, clarify: { task_id: 2328, question: clippedQ, options: [{ label: 'Delete all', recommended: true }] }, updated: 500 };
  const apr = { id: 'apr-1', task_id: 2086, agent_id: 564, status: 'pending' };
  assert.equal(hasPendingApprovalFor(baseTask, [apr]), true);
  assert.equal(activeDecisionTask(baseTask, baseTask, new Map([[2328, baseTask]]), new Map(), [apr]), null);
  assert.equal(activeDecisionTask({ ...baseTask, has_pending_approval: true }, null, new Map(), new Map(), []), null);
  const aprHtml = taskOutcomeWorkspaceHtml({ inspected: { ...baseTask, has_pending_approval: true }, det: { updated: 500, outcome: '' }, pTasks: [], hasCanvas: false, loading: false, failed: false, ttsSpeaking: false, followUpQueued: false, now: 1000, ago: () => '1m', esc });
  assert.ok(!aprHtml.includes('>Waiting on<') && aprHtml.includes('approval banner above'));
  const normHtml = taskOutcomeWorkspaceHtml({ inspected: baseTask, det: { updated: 500, outcome: 'Verified live list.' }, pTasks: [], hasCanvas: false, loading: false, failed: false, ttsSpeaking: false, followUpQueued: false, now: 1000, ago: () => '1m', esc });
  assert.ok(!normHtml.includes('>Waiting on<') && normHtml.includes('Verified live list.') && !normHtml.includes('‹ Live App'));
  const tOther = { id: 2329, agent_id: 564, title: 'Inspect report', status: 'done', mode: 'checklist', outcome: 'Report verified.', updated: 600 };
  const tMismatched = { ...baseTask, id: 2330, clarify: { task_id: 2328, question: 'Other Q', options: [{ label: 'Opt' }] } };
  assert.equal(activeDecisionTask(baseTask, tOther, new Map([[2328, baseTask], [2329, tOther]]), new Map(), []), null);
  assert.equal(activeDecisionTask(null, tMismatched, new Map([[2328, baseTask], [2330, tMismatched]]), new Map(), []), null);
  const otherOutHtml = taskOutcomeWorkspaceHtml({ inspected: tOther, det: { updated: 600, outcome: 'Report verified.' }, pTasks: [baseTask, tOther], hasCanvas: false, loading: false, failed: false, ttsSpeaking: false, now: 1000, ago: () => '1m', esc, inlineDecision: baseTask, selectedOptionIndex: 0 });
  assert.ok(otherOutHtml.includes('Report verified.') && !otherOutHtml.includes('id="inline-decision"') && !otherOutHtml.includes('Delete all'));
  const rev1 = { id: 701, rev: 1, at: 100_000, status: 'done', why: '', need: '', outcome: 'Version one report', outcome_html: '<div>v1</div>', outcome_diff: '', is_current: false }, rev2 = { id: 0, rev: 2, at: 400_000, status: 'done', why: '', need: '', outcome: 'Version two report', outcome_html: '<div>v2</div>', outcome_diff: '', is_current: true }, revMap = new Map(), revAgo = (n, t) => (n - t) < 60_000 ? 'now' : `${Math.floor((n - t) / 60_000)}m`;
  syncViewedOutcomeRev(revMap, 2884, { updated: 100_000, outcome_history: [{ ...rev1, id: 0, is_current: true }] }, 100_000); syncViewedOutcomeRev(revMap, 2884, { updated: 400_000, outcome_history: [rev1, rev2] }, 400_000);
  const rvPin = resolveOutcomeRevisionView({ outcome_history: [rev1, rev2] }, revMap.get(2884));
  const rvPinHtml = taskOutcomeWorkspaceHtml({ inspected: { id: 2884, title: 'Summary', status: 'done', outcome: rev2.outcome, updated: 400_000 }, det: { id: 2884, updated: 400_000, outcome: rev2.outcome, outcome_html: rev2.outcome_html, outcome_history: [rev1, rev2] }, pTasks: [], hasCanvas: false, now: 400_000, ago: revAgo, esc, revView: revMap.get(2884) });
  const rvLatestHtml = taskOutcomeWorkspaceHtml({ inspected: { id: 2884, title: 'Summary', status: 'done', outcome: rev2.outcome, updated: 400_000 }, det: { id: 2884, updated: 400_000, outcome: rev2.outcome, outcome_html: rev2.outcome_html, outcome_history: [rev1, rev2] }, pTasks: [], hasCanvas: false, now: 400_000, ago: revAgo, esc, revView: { rev: 2, showAll: false } });
  const idxHtml = fs.readFileSync(path.join(__dirname, '..', '..', 'product-design', 'web', 'index.html'), 'utf8');
  assert.ok(rvPin.displayed?.rev === 1 && rvPin.hasNewer && !rvPin.showAll && rvPinHtml.includes('Version one report') && !rvPinHtml.includes('Version two report') && rvPinHtml.includes('New update available') && rvPinHtml.includes('selectOutcomeRev(2884,2)') && rvPinHtml.includes('/api/tasks/2884/outcome/view?rev=701') && !rvPinHtml.includes('class="rev-bar"') && rvLatestHtml.includes('Version two report') && rvLatestHtml.includes('Earlier updates') && rvLatestHtml.includes('v1 — 5m ago') && rvLatestHtml.includes('Version one report') && !rvLatestHtml.includes('class="rev-bar"') && idxHtml.includes('viewedOutcomeRev') && idxHtml.includes('selectOutcomeRev'));
});

test('Unified shell Project -> Agent Session -> Task hierarchy, zoomable lightbox, CSS invariants, Life Coach removal, Logs filtering, and clarify payload', async () => {
  const webDir = path.join(__dirname, '../../product-design/web'), { pathToFileURL } = require('node:url'), indexSrc = fs.readFileSync(path.join(webDir, 'index.html'), 'utf8'), chatSrc = fs.readFileSync(path.join(webDir, 'chat.js'), 'utf8'), panelsSrc = fs.readFileSync(path.join(webDir, 'panels.js'), 'utf8'), v5Src = fs.readFileSync(path.join(webDir, 'calm-rail-v5.js'), 'utf8'), kbSrc = fs.readFileSync(path.join(webDir, 'knowledge.html'), 'utf8'), v5Css = fs.readFileSync(path.join(webDir, 'calm-rail-v5.css'), 'utf8'), mcpSrc = fs.readFileSync(path.join(webDir, 'mcp-tasks.html'), 'utf8');
  assert.ok(!fs.existsSync(path.join(webDir, 'focus.js')) && !fs.existsSync(path.join(webDir, 'planner.html')) && !fs.existsSync(path.join(webDir, 'life-os.html')));
  for (const src of [indexSrc, chatSrc, panelsSrc, v5Src, kbSrc]) assert.ok(!/Life Coach|Stage in Life Coach|\/api\/life\/|life_planner|coach_sources/i.test(src));
  assert.ok(indexSrc.includes('href="calm-rail-v5.css"') && indexSrc.includes("import('./calm-rail-v5.js')") && indexSrc.includes('createCalmRailV5Controller(') && indexSrc.includes('bindStructuredReviewHandlers(') && !indexSrc.includes('toggleCalmRailV5') && !indexSrc.includes('focus.js') && !indexSrc.includes('layout-toggle') && !indexSrc.includes('Life Coach'));
  assert.ok(indexSrc.includes('class="lb-stage"') && indexSrc.includes('class="lb-controls"') && indexSrc.includes('id="lb-native"') && indexSrc.includes('createImageLightboxController') && indexSrc.includes('renderOwnerMessagePartsHtml') && chatSrc.includes('lightboxNativeZoom') && chatSrc.includes('zoomLightboxAt') && chatSrc.includes('class="attachment attachment-img"'));
  assert.ok(mcpSrc.includes('class="mcp-img"') && mcpSrc.includes('openMcpLightbox'));
  assert.ok(panelsSrc.includes('structuredReviewHtml(') && !panelsSrc.includes('Interface Layout') && !panelsSrc.includes('Classic layout') && !panelsSrc.includes('Life Coach') && panelsSrc.includes('inlineDecisionCardHtml('));
  assert.ok(v5Css.includes('max-width:740px') && v5Css.includes('.v5-rbtn.on { background:var(--v5-act); color:var(--fg); font-weight:500; }') && v5Css.includes('.v5-tbtn.on { background:var(--v5-act); color:var(--fg); font-weight:500; }') && v5Css.includes('.sr-opt[aria-pressed="true"] { background:var(--honey-surface); border-color:rgba(91,155,248,.4); color:var(--fg); font-weight:500; }'));
  assert.ok(!/text-transform\s*:\s*uppercase|gradient\(|@keyframes\s+pulse/i.test(v5Css));
  const v5 = await import(pathToFileURL(path.join(webDir, 'calm-rail-v5.js')).href), { lightboxNativeZoom, clampLightboxPan, zoomLightboxAt, foldLogBlocks, stripTrailingEndTurn } = await load(), esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const state = { now: Date.now(), approvals: [], projects: [{ slug: 'hive', name: 'Hive', path: '/tmp/hive' }], apps: [{ slug: 'web-highlighter', title: 'Web Highlighter', kind: 'app', description: 'Highlight web pages' }], objects: [{ id: 1, kind: 'note', title: 'Release plan', summary: 'Ship calmly', updated: Date.now() }], tasks: [{ id: 77, project: 'hive', session_title: 'Release session', title: 'External review task', status: 'needs', agent_role: 'external', agent_name: 'codex:77', agent_id: 9, updated: Date.now() }, { id: 78, project: '/tmp/hive', session_title: 'Release session', title: 'Verify staging build', status: 'working', agent_role: 'external', agent_name: 'codex:77', agent_id: 9, updated: Date.now() - 1000 }] };
  const projects = v5.deriveProjects(state), views = v5.deriveViews(state);
  const html = v5.renderCalmRailShellHtml({ state, ui: { route: 'home' }, projects, views, market: [], esc });
  const projHtml = v5.renderCalmRailShellHtml({ state, ui: { route: 'project', projectSlug: 'hive', projFilter: 'in_progress' }, projects, views, market: [], esc });
  const projUnreadHtml = v5.renderCalmRailShellHtml({ state, ui: { route: 'project', projectSlug: 'hive' }, projects, views, market: [], esc });
  const agentHtml = v5.renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: 'x:codex:77', agentTab: 'tasks', agentTaskFilter: 'in_progress' }, projects, views, market: [], esc });
  const taskHtml = v5.renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 78 }, projects, views, market: [], taskOutcomeHtml: '<div class="task-ws">Working</div>', esc });
  assert.ok((html.match(/<aside\b/g) || []).length === 1 && !html.includes('Classic layout') && !html.includes('Focus layout') && !html.includes('Life Coach') && !html.includes('·'));
  assert.ok(projHtml.includes('1 agent, 2 tasks') && projHtml.includes('data-v5-agent="x:codex:77"') && projHtml.includes('Release session') && !projHtml.includes('·'));
  assert.ok(projUnreadHtml.includes('<span>Not started</span><span class="v5-fbtn-cnt">1</span>') && projUnreadHtml.includes('<span>In progress</span><span class="v5-fbtn-cnt">1</span>') && projUnreadHtml.includes('<span>Done</span>') && !projUnreadHtml.includes('<span>Done</span><span class="v5-fbtn-cnt">') && !projUnreadHtml.includes('v5-fbtn-unread') && !projUnreadHtml.includes('Unread (') && !projUnreadHtml.includes('All (') && !projUnreadHtml.includes('Waiting ('));
  const agentNotStartedHtml = v5.renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: 'x:codex:77', agentTab: 'tasks', agentTaskFilter: 'not_started' }, projects, views, market: [], esc });
  assert.ok(!agentHtml.includes('External review task') && agentNotStartedHtml.includes('External review task') && agentHtml.includes('Verify staging build') && agentHtml.includes('data-v5-atfilt="prompts"') && !agentHtml.includes('<span class="v5-hdr-title" title="hive">hive</span>') && !agentHtml.includes('<h1 class="v5-h1">') && !agentHtml.includes('v5-sess-meta') && agentHtml.includes('id="v5-session-composer"') && agentHtml.includes('data-v5-runtime-menu="1"') && !agentHtml.includes('Live App') && !agentHtml.includes('class="ov-menu"') && !agentHtml.includes('·'));
  assert.ok(taskHtml.includes('id="v5-task-canvas"') && !taskHtml.includes('data-v5-sesstasks') && !taskHtml.includes('id="v5-task-reply"') && !taskHtml.includes('Live App'));
  assert.ok(!html.includes('data-v5-route="new_session"') && !html.includes('New Session') && html.includes('data-v5-railtab="projects"') && html.includes('data-v5-railtab="sessions"') && !html.includes('data-v5-route="view"') && !indexSrc.includes('Open Folder'));
  assert.equal(stripTrailingEndTurn('Done\n```json\n{"done":true}\n```'), 'Done');
  const cleanLogs = foldLogBlocks([{ id: 1, who: 'agent', text: '{"status":"ok"}' }, { id: 2, who: 'ui', text: '<div class="v5-shell">x</div>' }, { id: 3, who: 'agent', text: 'Real output\n{"done":true}' }], { steps: new Set(['tool-item']) });
  assert.deepEqual(cleanLogs.map(r => r.text), ['Real output']);
  const nz = lightboxNativeZoom({ naturalWidth: 2400, naturalHeight: 1600, viewportWidth: 1200, viewportHeight: 800 });
  assert.ok(nz.nativeZoom > 2 && clampLightboxPan({ zoom: 1, panX: 50, panY: 50, fitW: 800, fitH: 600, viewportWidth: 1200, viewportHeight: 800 }).panX === 0);
  assert.equal(zoomLightboxAt({ zoom: 1, panX: 0, panY: 0, nextZoom: 2, cursorX: 700, cursorY: 400, centerX: 600, centerY: 400, fitW: 1000, fitH: 600, viewportWidth: 1200, viewportHeight: 800, maxZoom: 6 }).panX, -100);
  const clarify = { id: 'cl-77', task_id: 77, question: 'Confirm deploy', fields: [{ id: 'env', label: 'Target', kind: 'choice', default: 'staging', options: ['staging', 'prod'] }, { id: 'ok', label: 'Ready', kind: 'confirm', default: true, required: true }] }, posted = [];
  v5.bindStructuredReviewHandlers({ api: async (u, b, m) => { posted.push({ u, b, m }); return { ok: true }; }, getClarify: id => +id === 77 ? clarify : null, onSubmitted() {}, note() {}, rerender() {} });
  await globalThis.__hiveSrSubmit(77, 'cl-77');
  assert.deepEqual([posted.length, posted[0].u, posted[0].b.answers], [1, '/api/tasks/77/clarify', { env: 'staging', ok: true }]);
});
