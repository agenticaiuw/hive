import test from 'node:test';
import assert from 'node:assert/strict';
import {
  sortSessionSubagents, isSubOwnerWaiting, subNeedsLabel, computeOwnerWaitCount,
  sessionTransferMeta, deriveProjects, renderCalmRailShellHtml, renderRightPanelHtml,
  createCalmRailV5Controller,
} from './calm-rail-v5.js';

const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

test('#3815/#3819/#3820 Load earlier logs pagination, Transfer visibility & context-menu routing, and Subagent waiting-for-input UI', async () => {
  const now = 1_767_300_000_000;

  // 1. #3819: sessionTransferMeta exposes Transfer to Hive for any external task even when execution_target is 'vm'
  const extVmTask = { id: 2908, agent_id: 309, project: 'demo-app', title: 'External Mac task', status: 'working', session_is_external: true, execution_target: 'vm', agent_role: 'external', mode: 'external', subagent_owner_waiting_count: 1, waiting_subagent_ids: ['3789'], updated: now };
  assert.deepEqual(sessionTransferMeta(extVmTask), { id: 2908, agentId: 309, isExternal: true, target: 'hive', label: 'Transfer to Hive' });
  assert.equal(sessionTransferMeta({ id: 2909, execution_target: 'vm', agent_role: 'worker', session_is_external: false }), null);

  // 2. #3820: Pure helpers & sorting (owner -> 0, working -> 1, error -> 2, parent/harness/queued/open -> 3, done -> 4)
  const subOwner = { id: 'task-3789', task_id: 3789, name: 'Needs Owner', status: 'needs', needs_kind: 'owner', human_required: true, why: 'Need API scope', need: 'Choose read or write scope', updated: now - 300 };
  const subWork = { id: 's-work', name: 'Worker', status: 'working', updated: now - 400 };
  const subErr = { id: 's-err', name: 'Broken', status: 'needs', needs_kind: 'error', needs_is_error: true, updated: now - 200 };
  const subParent = { id: 's-parent', name: 'Child A', status: 'needs', needs_kind: 'parent', updated: now - 100 };
  const subHarness = { id: 's-harness', name: 'Child B', status: 'needs', needs_kind: 'harness', updated: now - 50 };
  const subDone = { id: 's-done', name: 'Finished', status: 'done', updated: now - 10 };
  assert.equal(isSubOwnerWaiting(subOwner), true);
  assert.equal(isSubOwnerWaiting({ id: 'legacy', status: 'needs', human_required: true }), true);
  assert.equal(isSubOwnerWaiting(subParent), false);
  assert.equal(isSubOwnerWaiting(subHarness), false);
  assert.equal(isSubOwnerWaiting(subErr), false);
  assert.equal(subNeedsLabel(subOwner), 'Waiting on you');
  assert.equal(subNeedsLabel(subParent), 'Waiting on parent');
  assert.equal(subNeedsLabel(subHarness), 'Paused by check');
  assert.equal(subNeedsLabel(subErr), 'Error');
  assert.deepEqual(sortSessionSubagents([subDone, subHarness, subParent, subErr, subWork, subOwner]).map(s => s.id), ['task-3789', 's-work', 's-err', 's-harness', 's-parent', 's-done']);

  // 3. #3820: 1 owner-waiting child rolls up cleanly to Waiting (1) ONCE without top-level subagent rows
  const stWait = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 100, subagent_owner_waiting_count: 1 }],
    tasks: [
      { id: 100, agent_id: 10, project: 'hive', title: 'Lead work', session_title: 'Hive Lead', status: 'working', mode: 'direct', subagent_owner_waiting_count: 1, waiting_subagent_ids: ['3789'], updated: now - 100 },
      { id: 3789, agent_id: 20, project: 'hive', parent_task_id: 100, is_subagent: true, title: 'Needs Owner', status: 'needs', needs_kind: 'owner', human_required: true, why: 'Need API scope', need: 'Choose read or write scope', updated: now - 50 },
    ],
  };
  const projWait = deriveProjects(stWait).find(p => p.slug === 'hive');
  assert.equal(projWait.waiting, 1, 'project waiting must roll up 1 owner-waiting subagent once (no double count)');
  assert.equal(projWait.tasks.length, 1, 'subagent must never appear in top-level project tasks');
  assert.equal(computeOwnerWaitCount(stWait), 1);

  const homeWaitHtml = renderCalmRailShellHtml({ state: stWait, ui: { route: 'home' }, projects: deriveProjects(stWait), views: [], market: [], esc });
  assert.ok(homeWaitHtml.includes('Waiting on you') && homeWaitHtml.includes('1 subagent waiting') && homeWaitHtml.includes('data-v5-open-sub-id="3789"') && homeWaitHtml.includes('1 waiting on you'), 'Home Waiting on you must include parent session once');
  assert.ok(!homeWaitHtml.includes('Needs Owner'), 'Home must never render child subagent as a top-level row');

  const sessWaitHtml = renderCalmRailShellHtml({
    state: stWait,
    ui: { route: 'agent', projectSlug: 'hive', agentTab: 'tasks' },
    projects: deriveProjects(stWait), views: [], market: [],
    agentSubagents: [subOwner],
    rightPanel: { open: true, tab: 'subagents' },
    esc,
  });
  assert.ok(sessWaitHtml.includes('Waiting (1)'), 'Session Waiting tab must show Waiting (1)');
  assert.ok(sessWaitHtml.includes('1 subagent waiting for your reply') && sessWaitHtml.includes('data-v5-open-sub="task-3789"') && sessWaitHtml.includes('Open subagent'), 'Session Tasks card must show quiet nested row with Open subagent');
  assert.ok(sessWaitHtml.includes('Panel (1 waiting)'), 'rpToggleBtn must show owner-waiting count ahead of running');
  assert.ok(sessWaitHtml.includes('Subagents (1 waiting)') && sessWaitHtml.includes('Waiting on you'), 'Right panel Subagents tab must reflect owner-waiting count and label');

  // 4. #3820: 4 parent/harness-paused children keep Waiting (0) and display exact labels in right panel
  const stPaused = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 100, subagent_owner_waiting_count: 0 }],
    tasks: [
      { id: 100, agent_id: 10, project: 'hive', title: 'Lead work', session_title: 'Hive Lead', status: 'working', mode: 'direct', subagent_owner_waiting_count: 0, waiting_subagent_ids: [], updated: now - 100 },
      { id: 201, agent_id: 21, project: 'hive', parent_task_id: 100, is_subagent: true, title: 'Child P1', status: 'needs', needs_kind: 'parent', updated: now - 90 },
      { id: 202, agent_id: 22, project: 'hive', parent_task_id: 100, is_subagent: true, title: 'Child P2', status: 'needs', needs_kind: 'parent', updated: now - 80 },
      { id: 203, agent_id: 23, project: 'hive', parent_task_id: 100, is_subagent: true, title: 'Child H1', status: 'needs', needs_kind: 'harness', updated: now - 70 },
      { id: 204, agent_id: 24, project: 'hive', parent_task_id: 100, is_subagent: true, title: 'Child H2', status: 'needs', needs_kind: 'harness', updated: now - 60 },
    ],
  };
  assert.equal(deriveProjects(stPaused).find(p => p.slug === 'hive').waiting, 0);
  assert.equal(computeOwnerWaitCount(stPaused), 0);
  const sessPausedHtml = renderCalmRailShellHtml({
    state: stPaused,
    ui: { route: 'agent', projectSlug: 'hive', agentTab: 'tasks', taskLimit: 60 },
    projects: deriveProjects(stPaused), views: [], market: [],
    rightPanel: { open: true, tab: 'subagents' },
    esc,
  });
  assert.ok(!sessPausedHtml.includes('subagent waiting for your reply') && !sessPausedHtml.includes('Waiting (1)'), 'parent/harness pauses must not show owner-waiting row or Waiting (1)');
  assert.ok(sessPausedHtml.includes('Subagents (4)') && sessPausedHtml.includes('Waiting on parent') && sessPausedHtml.includes('Paused by check'), 'right panel must label parent/harness pauses accurately');
  assert.ok(!sessPausedHtml.includes('Panel (4 waiting)') && sessPausedHtml.includes('<span>Panel</span>'), 'rpToggleBtn must not count parent/harness pauses as waiting');

  // 5. #3820: Subagent detail renders why/need summary + Send reply, Retry subagent, Dismiss when task_id > 0
  const subDetailHtml = renderRightPanelHtml({
    open: true, tab: 'subagents', subagents: [subOwner], openSubId: 'task-3789',
    openSubTranscript: { loading: false, name: 'Needs Owner', html: '<div class="msg">Waiting for scope</div>', subagent: subOwner },
    esc,
  });
  assert.ok(subDetailHtml.includes('Waiting on you') && subDetailHtml.includes('Choose read or write scope') && subDetailHtml.includes('Need API scope'));
  assert.ok(subDetailHtml.includes('id="v5-sub-reply-form"') && subDetailHtml.includes('data-v5-sub-task-id="3789"'));
  assert.ok(subDetailHtml.includes('Send reply') && subDetailHtml.includes('Retry subagent') && subDetailHtml.includes('Dismiss'));
  assert.ok(subDetailHtml.includes('data-v5-sub-retry="3789"') && subDetailHtml.includes('data-v5-sub-dismiss="3789"'));

  // 6. #3815: Load earlier logs button renders when hasOlderLogs is true and controller paginates + wires subagent actions & transfer routing & document.title
  const logsHtml = renderCalmRailShellHtml({
    state: stWait,
    ui: { route: 'agent', projectSlug: 'hive', agentTab: 'logs' },
    projects: deriveProjects(stWait), views: [], market: [],
    agentLogsHtml: '<div class="msg">Recent row</div>', hasOlderLogs: true, loadingOlderLogs: false,
    esc,
  });
  assert.ok(logsHtml.includes('data-v5-load-older-logs="1"') && logsHtml.includes('Load earlier logs'));

  const rootListeners = new Map(), apiCalls = [];
  let htmlNow = '';
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  const fakeDoc = { title: '', body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.document = fakeDoc;
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    const stCtrl = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      projects: [{ slug: 'demo-app', name: 'demo-app', path: '/Users/you/demo-app', has_folder: true, lead_agent_id: 309, lead_task_id: 2908, subagent_owner_waiting_count: 1 }],
      tasks: [extVmTask, { id: 3789, agent_id: 310, project: 'demo-app', parent_task_id: 2908, is_subagent: true, title: 'Needs Owner', status: 'needs', needs_kind: 'owner', human_required: true, why: 'Confirm flag', need: 'Approve --fast', updated: now - 10 }],
    };
    const byId = new Map(stCtrl.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async (url, body, method) => {
        apiCalls.push({ url, body, method });
        if (url.includes('session=1&after=0')) return { log: [{ id: 50, who: 'agent', text: 'Row 50' }, { id: 51, who: 'agent', text: 'Row 51' }], has_older: true, subagents: [subOwner] };
        if (url.includes('session=1&before=50&tail=200')) return { log: [{ id: 48, who: 'agent', text: 'Row 48' }, { id: 49, who: 'agent', text: 'Row 49' }, { id: 50, who: 'agent', text: 'Row 50' }], has_older: false };
        if (url.includes('/subagent/')) return { subagent: subOwner, log: [{ id: 1, who: 'agent', text: 'Need help' }] };
        return { ok: true, agent_id: 309, task_id: 2908 };
      },
      esc, byId: () => byId, getState: () => stCtrl,
      renderSessionLogs: rows => rows.map(r => `<div>${r.id}:${r.text}</div>`).join(''),
      renderSubagentLogs: rows => rows.map(r => `<div>${r.text}</div>`).join(''),
      renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const clickAttr = async dataset => {
      for (const fn of rootListeners.get('click') || []) {
        await fn({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('data-v5-') ? { dataset } : null) } });
      }
    };

    ctl.openProject('demo-app');
    await new Promise(r => setTimeout(r, 0));
    assert.equal(fakeDoc.title, '(1) Hive', 'document.title must show owner-waiting badge');

    // Switch to Logs tab -> Load earlier logs visible -> click prepends deduplicated older rows and hides button
    await clickAttr({ v5AtabSess: 'logs' });
    await new Promise(r => setTimeout(r, 0));
    assert.ok(htmlNow.includes('data-v5-load-older-logs="1"') && htmlNow.includes('50:Row 50'));
    await clickAttr({ v5LoadOlderLogs: '1' });
    await new Promise(r => setTimeout(r, 0));
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/2908?session=1&before=50&tail=200'));
    assert.ok(htmlNow.includes('48:Row 48') && htmlNow.includes('49:Row 49') && (htmlNow.match(/50:Row 50/g) || []).length === 1);
    assert.ok(!htmlNow.includes('data-v5-load-older-logs="1"'), 'Load earlier logs must hide when has_older becomes false');

    // Context menu handoff-vm on external task invokes /transfer instead of /handoff-node
    for (const fn of rootListeners.get('contextmenu') || []) {
      fn({ preventDefault() {}, clientX: 40, clientY: 60, target: { closest: () => ({ dataset: { v5Proj: 'demo-app' } }) } });
    }
    await clickAttr({ v5CtxAct: 'handoff-vm' });
    await new Promise(r => setTimeout(r, 0));
    assert.ok(apiCalls.some(c => c.url === '/api/sessions/2908/transfer'), 'handoff-vm on external session must call /transfer');
    assert.ok(!apiCalls.some(c => c.url.includes('/handoff-node')), 'handoff-vm on external session must NOT call /handoff-node');

    // Open subagent via bare waiting_subagent_ids string "3789" -> matches task-3789 and renders inline reply/retry/dismiss actions
    ctl.openSubagent('3789');
    await new Promise(r => setTimeout(r, 0));
    assert.ok(htmlNow.includes('id="v5-sub-reply-form"') && htmlNow.includes('data-v5-sub-task-id="3789"'));

    for (const fn of rootListeners.get('submit') || []) {
      await fn({ preventDefault() {}, target: { id: 'v5-sub-reply-form', dataset: { v5SubTaskId: '3789' }, querySelector: () => ({ value: 'Use read scope' }) } });
    }
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/3789/message' && c.body?.text === 'Use read scope'));

    await clickAttr({ v5SubRetry: '3789' });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/3789/resume'));

    await clickAttr({ v5SubDismiss: '3789' });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/3789/drop'));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});
