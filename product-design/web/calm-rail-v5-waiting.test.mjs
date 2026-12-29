import test from 'node:test';
import assert from 'node:assert/strict';
import {
  sortSessionSubagents, isSubOwnerWaiting, subNeedsLabel, deriveCanonicalWaiting,
  sessionTransferMeta, deriveProjects, deriveFolderProjects, deriveStandaloneSessions, deriveProjectAgents,
  sidebarRowMeta, isExtTask, taskOutcomeAt, filterVisibleSessionTasks, isTaskNotStarted, isTaskInProgress,
  isTaskUnreadDone, isTaskDone, matchesTaskFilter, countTaskFilterBuckets, canonicalProjectSlug, projectDisplayLabel,
  renderCalmRailShellHtml, renderRightPanelHtml, createCalmRailV5Controller, createOptimisticWaitingGuard,
  mergeFileWithInlineDiff, extractLatestSubagentStep, shouldCollapseSubagentPrompt, renderSubagentPromptDisclosureHtml,
} from './calm-rail-v5.js';
import { sanitizeSubagentLogRows } from './calm-rail-v5-right-panel.js';
import { createOptimisticReadGuard, findProjectMeta } from './chat.js';

const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

test('Load earlier logs pagination, Transfer visibility & context-menu routing, and Subagent waiting-for-input UI', async () => {
  const now = 1_767_300_000_000;

  // 1. sessionTransferMeta exposes Transfer to Hive for any external task even when execution_target is 'vm'
  const extVmTask = { id: 2908, agent_id: 309, project: 'demo-app', title: 'External Mac task', status: 'working', session_is_external: true, execution_target: 'vm', agent_role: 'external', mode: 'external', subagent_owner_waiting_count: 1, waiting_subagent_ids: ['3789'], updated: now };
  assert.deepEqual(sessionTransferMeta(extVmTask), { id: 2908, agentId: 309, isExternal: true, target: 'hive', label: 'Transfer to Hive' });
  assert.equal(sessionTransferMeta({ id: 2909, execution_target: 'vm', agent_role: 'worker', session_is_external: false }), null);

  // 2. Pure helpers & sorting (owner -> 0, working -> 1, error -> 2, parent/harness/queued/open -> 3, done -> 4)
  const subOwner = { id: 'task-3789', task_id: 3789, name: 'Needs Owner', status: 'needs', needs_kind: 'owner', human_required: true, why: 'Need API scope', need: 'Choose read or write scope', updated: now - 300 };
  const subWork = { id: 's-work', name: 'Worker', status: 'working', updated: now - 400 };
  const subErr = { id: 's-err', name: 'Broken', status: 'needs', needs_kind: 'error', needs_is_error: true, updated: now - 200 };
  const subParent = { id: 's-parent', name: 'Child A', status: 'needs', needs_kind: 'parent', updated: now - 100 };
  const subHarness = { id: 's-harness', name: 'Child B', status: 'needs', needs_kind: 'harness', updated: now - 50 };
  const subDone = { id: 's-done', name: 'Finished', status: 'done', updated: now - 10 };
  assert.equal(isSubOwnerWaiting(subOwner), true);
  assert.equal(isSubOwnerWaiting({ id: 'legacy', status: 'needs', human_required: true }), true);
  assert.equal(isSubOwnerWaiting(subParent), false);
  assert.equal(isSubOwnerWaiting({ id: 'legacy-no-kind', status: 'needs', human_required: false }), false);
  assert.equal(isSubOwnerWaiting({ id: 'live-apr', status: 'needs', needs_kind: 'parent', has_pending_approval: true }), true);
  assert.equal(isSubOwnerWaiting(subHarness), false);
  assert.equal(isSubOwnerWaiting(subErr), false);
  assert.equal(subNeedsLabel(subOwner), 'Waiting on you');
  assert.equal(subNeedsLabel(subParent), 'Waiting on lead');
  assert.equal(subNeedsLabel(subHarness), 'Paused by check');
  assert.equal(subNeedsLabel(subErr), 'Error');
  assert.deepEqual(sortSessionSubagents([subDone, subHarness, subParent, subErr, subWork, subOwner]).map(s => s.id), ['task-3789', 's-work', 's-err', 's-harness', 's-parent', 's-done']);

  // 3. 1 owner-waiting child rolls up cleanly to Waiting (1) ONCE without top-level subagent rows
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
  assert.equal(deriveCanonicalWaiting(stWait).total, 1);

  const homeWaitHtml = renderCalmRailShellHtml({ state: stWait, ui: { route: 'home' }, projects: deriveProjects(stWait), views: [], market: [], esc });
  assert.ok(homeWaitHtml.includes('Waiting on you') && homeWaitHtml.includes('1 subagent waiting') && homeWaitHtml.includes('data-v5-open-sub-id="3789"') && homeWaitHtml.includes('1 waiting on you') && homeWaitHtml.includes('v5-flat-list'), 'Home Waiting on you must include parent session once');
  assert.ok(!homeWaitHtml.includes('Needs Owner'), 'Home must never render child subagent as a top-level row');

  const sessWaitHtml = renderCalmRailShellHtml({
    state: stWait,
    ui: { route: 'agent', projectSlug: 'hive', agentTab: 'tasks' },
    projects: deriveProjects(stWait), views: [], market: [],
    agentSubagents: [subOwner],
    rightPanel: { open: true, tab: 'subagents' },
    esc,
  });
  assert.ok(sessWaitHtml.includes('data-v5-atfilt="prompts"') && sessWaitHtml.includes('data-v5-atfilt="not_started"') && sessWaitHtml.includes('<span>Not started</span><span class="v5-fbtn-cnt">0</span>') && sessWaitHtml.includes('<span>In progress</span><span class="v5-fbtn-cnt">1</span>') && sessWaitHtml.includes('<span>Done</span></button>') && !sessWaitHtml.includes('v5-fbtn-unread') && !sessWaitHtml.includes('data-v5-atfilt="unread"'), 'Session filter bar must render exact 4 tabs (Prompts, Not started, In progress, Done) with unread-only Done count');
  assert.ok(sessWaitHtml.includes('Prompts (⌘1 or Alt+1)') && sessWaitHtml.includes('Not started (⌘2 or Alt+2)') && sessWaitHtml.includes('Done (⌘4 or Alt+4)') && !sessWaitHtml.includes('Your tasks') && !sessWaitHtml.includes('Owner tasks'), 'Filter tabs must include shortcut hints and omit Your/Owner tasks');
  assert.ok(!sessWaitHtml.includes('data-v5-atfilt="waiting"') && !sessWaitHtml.includes('data-v5-atfilt="all"') && !sessWaitHtml.includes('Waiting (1)'), 'Session filter bar must omit All and Waiting toggles');
  assert.ok(sessWaitHtml.includes('1 subagent waiting for your reply') && sessWaitHtml.includes('data-v5-open-sub="task-3789"') && sessWaitHtml.includes('Open subagent'), 'Session Tasks list must show quiet nested row with Open subagent');
  assert.ok(sessWaitHtml.includes('data-v5-rp-toggle="1"') && sessWaitHtml.includes('v5-rp-alert-dot') && !sessWaitHtml.includes('Panel (1 waiting)'), 'v2 icon-only right-sidebar toggle shows tiny dot only when subagent waits (no Panel (N) pill)');
  assert.ok(sessWaitHtml.includes('Subagents (1 waiting)') && sessWaitHtml.includes('Waiting on you'), 'Right panel Subagents tab must reflect owner-waiting count and label');
  assert.ok(sessWaitHtml.includes('data-v5-sub-resume-all="1"') && sessWaitHtml.includes('Resume paused (1)') && sessWaitHtml.includes('data-v5-sub-dismiss-all="1"') && sessWaitHtml.includes('Dismiss paused'), 'Right panel must render bulk resume/dismiss controls for paused subagents');
  assert.ok(sessWaitHtml.includes('class="v5-srow v5-sub-row"') && sessWaitHtml.includes('data-v5-sub-retry="3789">Resume</button>') && sessWaitHtml.includes('data-v5-sub-dismiss="3789">Dismiss</button>'), 'Paused subagent row must render inline Resume & Dismiss without nested buttons');

  // 4. 4 parent/harness-paused children keep Waiting (0) and display exact labels in right panel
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
  assert.equal(deriveCanonicalWaiting(stPaused).total, 0);
  const sessPausedHtml = renderCalmRailShellHtml({
    state: stPaused,
    ui: { route: 'agent', projectSlug: 'hive', agentTab: 'tasks', taskLimit: 60 },
    projects: deriveProjects(stPaused), views: [], market: [],
    rightPanel: { open: true, tab: 'subagents' },
    esc,
  });
  assert.ok(!sessPausedHtml.includes('subagent waiting for your reply') && !sessPausedHtml.includes('Waiting (1)'), 'parent/harness pauses must not show owner-waiting row or Waiting (1)');
  assert.ok(sessPausedHtml.includes('>Subagents</span>') && !sessPausedHtml.includes('Subagents (4)') && sessPausedHtml.includes('Waiting on lead') && sessPausedHtml.includes('Paused by check'), 'right panel must reflect 0 running subagents in tab label and label parent/harness pauses accurately');
  assert.ok(sessPausedHtml.includes('Resume paused (4)') && sessPausedHtml.includes('Dismiss paused'), 'right panel must offer bulk wake/dismiss for 4 paused subagents');
  assert.ok(!sessPausedHtml.includes('Panel (4 waiting)') && sessPausedHtml.includes('data-v5-rp-toggle="1"') && !sessPausedHtml.includes('v5-rp-alert-dot'), 'icon-only rpToggleBtn must omit alert dot when only parent/harness pauses exist');

  // 5. Owner-waiting subagent detail renders pause summary, Open task button, header Retry/Dismiss, and clean .v5-sess-comp reply composer
  const subDetailHtml = renderRightPanelHtml({
    open: true, tab: 'subagents', subagents: [subOwner], openSubId: 'task-3789',
    openSubTranscript: { loading: false, name: 'Needs Owner', html: '<div class="msg">Waiting for scope</div>', subagent: subOwner },
    esc,
  });
  assert.ok(subDetailHtml.includes('Waiting on you') && subDetailHtml.includes('Choose read or write scope') && subDetailHtml.includes('Need API scope'));
  assert.ok(subDetailHtml.includes('data-v5-task="3789"') && subDetailHtml.includes('>Open task</button>') && subDetailHtml.includes('id="v5-sub-reply-form"') && subDetailHtml.includes('class="v5-sess-comp v5-sub-reply-form"') && subDetailHtml.includes('class="v5-send"'));
  assert.ok(subDetailHtml.includes('data-v5-sub-retry="3789"') && subDetailHtml.includes('data-v5-sub-dismiss="3789"') && subDetailHtml.includes('>Retry</button>') && subDetailHtml.includes('>Dismiss</button>'));

  // Even when opened by bare task id before subagents[] list arrives, transcript subagent metadata renders header actions, pause summary & reply composer
  const subDetailHydratedHtml = renderRightPanelHtml({
    open: true, tab: 'subagents', subagents: [], openSubId: '3789',
    openSubTranscript: { loading: false, name: 'Needs Owner', html: '<div class="msg">Waiting for scope</div>', subagent: subOwner },
    esc,
  });
  assert.ok(subDetailHydratedHtml.includes('Choose read or write scope') && subDetailHydratedHtml.includes('data-v5-sub-retry="3789"') && subDetailHydratedHtml.includes('id="v5-sub-reply-form"'));

  // 6. Controller wires subagent actions & transfer routing & document.title (standalone Logs tab removed)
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
    assert.ok(!htmlNow.includes('data-v5-atab-sess="logs"') && !htmlNow.includes('>Logs<'), 'standalone Logs button must not render');

    // Context menu handoff-vm on external task invokes /transfer instead of /handoff-node
    for (const fn of rootListeners.get('contextmenu') || []) {
      fn({ preventDefault() {}, clientX: 40, clientY: 60, target: { closest: () => ({ dataset: { v5Proj: 'demo-app' } }) } });
    }
    await clickAttr({ v5CtxAct: 'handoff-vm' });
    await new Promise(r => setTimeout(r, 0));
    assert.ok(apiCalls.some(c => c.url === '/api/sessions/2908/transfer'), 'handoff-vm on external session must call /transfer');
    assert.ok(!apiCalls.some(c => c.url.includes('/handoff-node')), 'handoff-vm on external session must NOT call /handoff-node');

    // Open subagent via bare waiting_subagent_ids string "3789" -> matches task-3789 and renders Open task + reply composer + retry/dismiss actions
    ctl.openSubagent('3789');
    await new Promise(r => setTimeout(r, 0));
    assert.ok(htmlNow.includes('id="v5-sub-reply-form"') && htmlNow.includes('data-v5-task="3789"') && htmlNow.includes('data-v5-sub-retry="3789"') && htmlNow.includes('data-v5-sub-dismiss="3789"'));
    for (const fn of rootListeners.get('submit') || []) await fn({ preventDefault() {}, target: { id: 'v5-sub-reply-form', dataset: { v5SubTaskId: '3789' }, querySelector: () => ({ value: 'Use read scope' }) } });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/3789/message' && c.body?.text === 'Use read scope'), 'subagent reply composer must POST message to /api/tasks/:id/message');

    await clickAttr({ v5SubRetry: '3789' });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/3789/resume'));

    await clickAttr({ v5SubDismiss: '3789' });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/3789/drop'));

    await clickAttr({ v5SubResumeAll: '1' });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/2908/subagents/resume-paused'));

    await clickAttr({ v5SubDismissAll: '1' });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/2908/subagents/dismiss-paused'));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('Sidebar unread-only counts, outcome-based stable ordering, 4 filter tabs with persistence, Transfer guard, and Subagent bulk wake fallback', async () => {
  const now = 1_767_500_000_000;

  // 1. sidebarRowMeta shows only waiting or numeric unread count, never total done or ago fallback
  assert.deepEqual(sidebarRowMeta({ waiting: 2, unreadDone: 5, done: 400 }), { text: '2 waiting', dotCls: ' cobalt', metaCls: ' v5-accent' });
  assert.deepEqual(sidebarRowMeta({ waiting: 1, unreadDone: 0, hasError: true }), { text: '1 waiting', dotCls: ' alert', metaCls: ' v5-accent' });
  assert.deepEqual(sidebarRowMeta({ waiting: 0, unreadDone: 3, done: 381 }), { text: '3', dotCls: ' good', metaCls: ' v5-good' });
  assert.deepEqual(sidebarRowMeta({ waiting: 0, unreadDone: 0, done: 405, fallback: '2m' }), { text: '', dotCls: '', metaCls: '' });
  const soloRailSt = {
    now, projects: [], approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    tasks: [{ id: 1, agent_id: 1, project: '', title: 'Solo idle', session_title: 'Solo Idle', status: 'done', updated: now - 120_000, reviewed_at: now - 60_000 }],
  };
  const soloRailHtml = renderCalmRailShellHtml({ state: soloRailSt, ui: { route: 'home', railTab: 'sessions' }, projects: [], views: [], market: [], esc });
  const soloSlice = soloRailHtml.slice(soloRailHtml.indexOf('id="v5-rail"'), soloRailHtml.indexOf('</aside>'));
  assert.ok(soloSlice.includes('Solo Idle') && !soloSlice.includes('>2m<') && !soloSlice.includes('1 done'), 'sidebar standalone session row must omit volatile ago fallback and total done count');

  // 2. taskOutcomeAt + stable sorting strictly by lastOutcomeAt desc, createdAt desc, label/title asc
  assert.equal(taskOutcomeAt({ status: 'done', completed_at: 500 }), 500);
  assert.equal(taskOutcomeAt({ status: 'done', outcome_at: 900, completed_at: 500 }), 900);
  assert.equal(taskOutcomeAt({ status: 'working', completed_at: 500 }), 0);
  const ordSt = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [
      { slug: 'proj-newer-outcome', name: 'Beta', has_folder: true, last_outcome_at: 5000, created_at: 1000 },
      { slug: 'proj-waiting-volatile', name: 'Alpha', has_folder: true, last_outcome_at: 2000, created_at: 2000 },
      { slug: 'proj-older-outcome', name: 'Gamma', has_folder: true, last_outcome_at: 2000, created_at: 1500 },
    ],
    tasks: [
      { id: 10, agent_id: 10, project: 'proj-waiting-volatile', title: 'Waiting', status: 'needs', at: 2000, updated: now },
      { id: 11, agent_id: 11, project: 'proj-newer-outcome', title: 'Quiet', status: 'done', at: 1000, updated: now - 50000, completed_at: 5000 },
      { id: 12, agent_id: 12, project: '', title: 'Session B', session_title: 'Session B', status: 'working', at: 1000, updated: now, outcome_at: 1000 },
      { id: 13, agent_id: 13, project: '', title: 'Session A', session_title: 'Session A', status: 'done', at: 500, updated: now - 90000, outcome_at: 9000 },
    ],
  };
  assert.deepEqual(deriveFolderProjects(ordSt).map(p => p.slug), ['proj-newer-outcome', 'proj-waiting-volatile', 'proj-older-outcome']);
  assert.deepEqual(deriveStandaloneSessions(ordSt).map(s => s.title), ['Session A', 'Session B']);

  // 3. Exact 4 task filter bucket predicates — ONLY working counts as In progress / running
  const tDep1 = { id: 1, status: 'waiting_on' };
  const tDep2 = { id: 2, status: 'open', blocked_by: [1] };
  const tDep3 = { id: 3, status: 'queued', depends_on_ids: [2] };
  const tDep4 = { id: 4, status: 'open', depends_on: 1 };
  const tProg1 = { id: 5, status: 'working' };
  const tNeed = { id: 6, status: 'needs' };
  const tOpen = { id: 7, status: 'open' };
  const tUnread = { id: 8, status: 'done', updated: 100, reviewed_at: 0 };
  const tRead = { id: 9, status: 'done', updated: 100, reviewed_at: 200 };
  const tDrop = { id: 10, status: 'dropped' };
  const allBucketTasks = [tDep1, tDep2, tDep3, tDep4, tProg1, tNeed, tOpen, tUnread, tRead, tDrop];
  assert.ok([tDep1, tDep2, tDep3, tDep4, tNeed, tOpen].every(isTaskNotStarted) && !isTaskNotStarted(tProg1));
  assert.ok(isTaskInProgress(tProg1) && [tDep1, tDep2, tDep3, tDep4, tNeed, tOpen, tDrop].every(t => !isTaskInProgress(t)));
  assert.ok(isTaskUnreadDone(tUnread) && !isTaskUnreadDone(tRead));
  assert.ok(isTaskDone(tUnread) && isTaskDone(tRead) && !isTaskDone(tProg1));
  assert.deepEqual(countTaskFilterBuckets(allBucketTasks), { notStarted: 6, inProgress: 1, unread: 1, done: 2 });
  assert.ok(matchesTaskFilter(tDep2, 'not_started') && matchesTaskFilter(tOpen, 'not_started') && matchesTaskFilter(tProg1, 'in_progress') && matchesTaskFilter(tUnread, 'unread') && matchesTaskFilter(tRead, 'done'));
  const homeSt4190 = {
    now: 5000, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [{ slug: 'demo', name: 'Demo', has_folder: true, lead_agent_id: 1 }],
    tasks: [tProg1, tOpen, tDep1, tDep3].map(t => ({ ...t, agent_id: 1, project: 'demo', title: `Task ${t.id}` })),
  };
  const homeHtml4190 = renderCalmRailShellHtml({ state: homeSt4190, ui: { route: 'home' }, projects: deriveProjects(homeSt4190), views: [], market: [], esc });
  assert.ok(homeHtml4190.includes('title="Demo (1 running)"'), 'Home sidebar running tooltip must include ONLY status===working tasks (never open/queued/waiting_on)');
  const agentHtml4190 = renderCalmRailShellHtml({ state: homeSt4190, ui: { route: 'agent', projectSlug: 'demo', agentKey: 'a:1', agentTab: 'tasks', agentTaskFilter: 'not_started' }, projects: deriveProjects(homeSt4190), views: [], market: [], esc });
  assert.ok(agentHtml4190.includes('>Queued<') && agentHtml4190.includes('>Waiting<') && agentHtml4190.includes('<span>In progress</span><span class="v5-fbtn-cnt">1</span>'), 'open/queued must label Queued and waiting_on must label Waiting');

  // 4. isExtTask / sessionTransferMeta never flag Hive-native workers/subagents/orchestrators
  assert.equal(isExtTask(null), false);
  assert.equal(isExtTask({ id: 1, agent_role: 'worker', mode: 'external', session_is_external: true }), false);
  assert.equal(isExtTask({ id: 2, agent_role: 'subagent', session_is_external: true }), false);
  assert.equal(isExtTask({ id: 3, agent_role: 'orchestrator', mode: 'external' }), false);
  assert.equal(isExtTask({ id: 4, agent_id: 22, session_is_external: false, mode: 'external' }), false);
  assert.equal(sessionTransferMeta({ id: 1, agent_role: 'worker', mode: 'external', session_is_external: true }), null);
  assert.equal(isExtTask({ id: 5, agent_role: 'external', agent_name: 'codex:s1' }), true);
  assert.equal(sessionTransferMeta({ id: 5, agent_role: 'external', agent_name: 'codex:s1' })?.label, 'Transfer to Hive');

  // 5. localStorage persistence + bulk resume-paused fallback
  const store = new Map();
  const rootListeners = new Map(), apiCalls = [];
  let htmlNow = '';
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location, origLS = globalThis.localStorage;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  globalThis.localStorage = { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v) };
  try {
    const subA = { id: 'task-91', task_id: 91, name: 'Paused A', status: 'needs', needs_kind: 'harness', updated: now - 10 };
    const subB = { id: 'task-92', task_id: 92, name: 'Errored B', status: 'needs', needs_kind: 'error', needs_is_error: true, updated: now - 20 };
    const st = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      projects: [{ slug: 'demo', name: 'demo', path: '/tmp/demo', has_folder: true, lead_agent_id: 5, lead_task_id: 50 }],
      tasks: [{ id: 50, agent_id: 5, project: 'demo', title: 'Lead', status: 'working', updated: now }],
    };
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async (url, body) => {
        apiCalls.push({ url, body });
        if (url.includes('session=1')) return { log: [], has_older: false, subagents: [subA, subB] };
        if (url.endsWith('/subagents/resume-paused')) throw new Error('404 Not Found');
        return { ok: true };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const clickAttr = async dataset => {
      for (const fn of rootListeners.get('click') || []) {
        await fn({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('data-v5-') ? { dataset } : null) } });
      }
    };
    ctl.openProject('demo');
    await new Promise(r => setTimeout(r, 0));
    await clickAttr({ v5Atfilt: 'in_progress' });
    assert.equal(JSON.parse(store.get('hive.v5.taskFilterByScope'))['project:demo'], 'in_progress');
    // Resume paused falls back cleanly to individual /resume calls when bulk endpoint fails
    await clickAttr({ v5SubResumeAll: '1' });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/50/subagents/resume-paused'));
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/91/resume') && apiCalls.some(c => c.url === '/api/tasks/92/resume'));

    // 6. submitting from Home opens full agent page (never floating overlay) on in_progress filter
    const homeTask = { id: 99, agent_id: 9, project: '', title: 'New Home Prompt', status: 'working', updated: now };
    ctl.openRoute('home');
    st.tasks.push(homeTask); byId.set(99, homeTask);
    const homeSubmit = rootListeners.get('submit') || [];
    for (const fn of homeSubmit) {
      await fn({
        preventDefault() {},
        target: { id: 'v5-home-composer', querySelector: () => ({ value: 'Prep AI Chit Chat' }) },
      });
    }
    assert.ok(!htmlNow.includes('id="v5-task-overlay"'), 'Home submit must open full session page, never floating task overlay');
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc; globalThis.localStorage = origLS;
  }
});

test('Optimistic read guard reconciles projects.unread_done_count across stale polls + no Choose in Workspace button', () => {
  const now = 1_767_600_000_000;
  const guard = createOptimisticReadGuard();
  const task = { id: 701, status: 'done', assignee: 'agent', is_subagent: false, project: '/Users/you/hive', updated: 1000, reviewed_at: 0, checked_at: 0, unread_updates: 1 };
  const projects = [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', vm_path: '/opt/hive', unread_done_count: 1 }];
  assert.equal(findProjectMeta('/Users/you/hive', projects)?.slug, 'hive');
  assert.equal(findProjectMeta('/opt/hive/product-design/web', projects)?.slug, 'hive');

  // 1. Single task markRead keeps both task read AND projects[0].unread_done_count === 0 on stale polls
  guard.markRead(task, now, 1000);
  const staleTasks1 = [{ id: 701, status: 'done', assignee: 'agent', is_subagent: false, project: '/Users/you/hive', updated: 1000, reviewed_at: 0, checked_at: 0, unread_updates: 1 }];
  const staleProjs1 = [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', vm_path: '/opt/hive', unread_done_count: 1 }];
  guard.reconcile(staleTasks1, now + 3000, staleProjs1);
  assert.equal(staleTasks1[0].reviewed_at, 1000);
  assert.equal(staleProjs1[0].unread_done_count, 0, 'stale poll must not resurrect unread_done_count after reading a task');

  // 2. markProjectCleared keeps unread_done_count === 0 even if server returns stale count without matching task row, while allowing brand-new tasks
  const guard2 = createOptimisticReadGuard();
  guard2.markProjectCleared('hive', now, 2000, [{ slug: 'hive', path: '/Users/you/hive', unread_done_count: 2 }]);
  const staleProjs2 = [{ slug: 'hive', path: '/Users/you/hive', unread_done_count: 2 }];
  guard2.reconcile([{ id: 702, status: 'done', assignee: 'agent', project: 'hive', updated: 1500, reviewed_at: 0 }], now + 3000, staleProjs2);
  assert.equal(staleProjs2[0].unread_done_count, 0, 'stale poll after Mark all read must keep unread_done_count === 0');
  const freshProjs2 = [{ slug: 'hive', path: '/Users/you/hive', unread_done_count: 1 }];
  guard2.reconcile([{ id: 703, status: 'done', assignee: 'agent', project: 'hive', updated: 2500, reviewed_at: 0 }], now + 4000, freshProjs2);
  assert.equal(freshProjs2[0].unread_done_count, 1, 'newly completed task after Mark all read must preserve unread_done_count === 1');

  // 3. markUnread clears project clear guard and restores unread_done_count +1 on stale read snapshot
  const readTask = { id: 704, status: 'done', assignee: 'agent', project: 'hive', updated: 3000, reviewed_at: 3000 };
  guard2.markUnread(readTask, now + 5000, freshProjs2);
  const staleReadProjs = [{ slug: 'hive', path: '/Users/you/hive', unread_done_count: 0 }];
  const staleReadTasks = [{ id: 704, status: 'done', assignee: 'agent', project: 'hive', updated: 3000, reviewed_at: 3000 }];
  guard2.reconcile(staleReadTasks, now + 6000, staleReadProjs);
  assert.equal(staleReadTasks[0].reviewed_at, 0);
  assert.equal(staleReadProjs[0].unread_done_count, 1);
});

test('Optimistic waiting guard blocks stale poll flicker & task overlay composer never copies session draft', () => {
  const now = 1_767_700_000_000;
  const wg = createOptimisticWaitingGuard(15000);
  const liveTasks = [
    { id: 3863, agent_id: 566, mode: 'checklist', status: 'needs', needs_kind: 'owner', why: 'GPU Worker 503', need: 'Pick retry mode', clarify: { task_id: 3863, question: 'Pick retry mode', options: [{ label: 'Retry 20m' }] }, updated: 5000 },
    { id: 3800, agent_id: 566, mode: 'direct', status: 'needs', needs_kind: 'owner', why: 'GPU Worker 503', need: 'Pick retry mode', updated: 5000 },
  ];
  const liveApprovals = [{ id: 'apr-1', task_id: 3863, agent_id: 566, status: 'pending' }];
  // Simulate an in-flight /api/state request started BEFORE the owner replied
  const staleReqGen = wg.gen();
  const replyGen = wg.markCleared({ taskIds: [3863], tasks: liveTasks, approvals: liveApprovals, now });
  assert.equal(liveTasks[0].status, 'working', 'answered checklist task clears waiting immediately');
  assert.equal(liveTasks[1].status, 'needs', 'unrelated sibling waiting task stays untouched');

  // Stale in-flight poll arrives returning status='needs' -> must NOT flicker Waiting back on answered task!
  const stalePollTasks = [
    { id: 3863, agent_id: 566, mode: 'checklist', status: 'needs', needs_kind: 'owner', why: 'GPU Worker 503', need: 'Pick retry mode', updated: 5000 },
    { id: 3800, agent_id: 566, mode: 'direct', status: 'needs', needs_kind: 'owner', why: 'GPU Worker 503', need: 'Pick retry mode', updated: 5000 },
  ];
  wg.reconcile(stalePollTasks, [], staleReqGen, now + 1500);
  assert.equal(stalePollTasks[0].status, 'working', 'stale poll must not resurrect Waiting label');
  assert.equal(stalePollTasks[1].status, 'needs', 'sibling waiting task remains intact');

  // Genuine newer pause AFTER our reply (requestGen >= replyGen && updated > baseUpdated) IS allowed through
  const newerPauseTasks = [
    { id: 3863, agent_id: 566, mode: 'checklist', status: 'needs', needs_kind: 'owner', why: 'New question', need: 'Confirm next step', updated: 6500 },
  ];
  wg.reconcile(newerPauseTasks, [], replyGen, now + 4000);
  assert.equal(newerPauseTasks[0].status, 'needs', 'genuine new pause after reply must surface');

  // Approval decision also stays suppressed across stale polls
  const aprGen = wg.markCleared({ approvalId: 'apr-1', tasks: [], approvals: liveApprovals, now: now + 5000 });
  assert.equal(liveApprovals.length, 0);
  const staleAps = [{ id: 'apr-1', task_id: 3863, agent_id: 566, status: 'pending' }];
  wg.reconcile([], staleAps, staleReqGen, now + 6000);
  assert.equal(staleAps.length, 0, 'decided approval must not flicker back on stale poll');
  assert.ok(aprGen > replyGen);

  // Full-canvas Task Detail composer must NEVER inherit main project sessDraft when overlayDraft is empty/null
  const projSt = {
    now,
    projects: [{ slug: 'demo-video', name: 'demo-video', has_folder: true, lead_agent_id: 42, lead_task_id: 801 }],
    tasks: [{ id: 801, agent_id: 42, project: 'demo-video', title: 'TTS task', status: 'done', mode: 'checklist', agent_role: 'worker', updated: now - 1000 }],
    approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
  };
  const html = renderCalmRailShellHtml({
    state: projSt,
    ui: { route: 'agent', projectSlug: 'demo-video', agentKey: 'a:42', agentTab: 'tasks', overlayTaskId: 801 },
    projects: deriveProjects(projSt),
    views: [],
    market: [],
    sessDraft: 'main project demo video prompt',
    overlayDraft: null,
    esc,
  });
  const ovHtml = html.slice(html.indexOf('id="v5-task-canvas"'));
  assert.ok(!ovHtml.includes('main project demo video prompt'), 'task detail composer must NEVER copy main project draft');

  // Reverse direction — typing/pasting plain text in task detail composer must NEVER leak into main project composer
  const listeners = new Map();
  let curHtml = '';
  const fakeOvEditor = {
    id: 'v5-session-inp',
    classList: { contains: c => c === 'v5-comp-editor' },
    isContentEditable: true,
    childNodes: [{ nodeType: 3, nodeValue: 'task 801 private reply', textContent: 'task 801 private reply' }],
    dataset: { v5AssocTask: '801' },
    getAttribute: a => (a === 'contenteditable' ? 'true' : null),
    setAttribute() {},
    querySelector: () => null,
    querySelectorAll: () => [],
    closest: sel => (sel === 'form' ? { dataset: { v5AssocTask: '801' } } : null),
  };
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return curHtml; },
    set innerHTML(v) { curHtml = v; },
    contains: () => false,
    querySelector: sel => (sel.includes('#v5-session-inp') ? fakeOvEditor : null),
    querySelectorAll: () => [],
    addEventListener: (ev, fn) => (listeners.get(ev) || listeners.set(ev, []).get(ev)).push(fn),
  };
  const oDoc = globalThis.document, oHist = globalThis.history, oLoc = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    const byId = new Map(projSt.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async () => ({ ok: true, log: [], subagents: [] }),
      esc, byId: () => byId, getState: () => projSt,
      renderSessionLogs: () => '', renderTaskOutcome: () => '<div>Outcome</div>', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('demo-video');
    ctl.openTaskOverlay(801);
    for (const fn of listeners.get('input') || []) fn({ target: fakeOvEditor });
    // Also simulate paste targeting an editor inside the task detail form
    for (const fn of listeners.get('paste') || []) {
      fn({
        target: fakeOvEditor,
        clipboardData: { files: [], items: [], getData: () => ' pasted' },
        preventDefault() {},
      });
    }
    ctl.closeTaskOverlay();
    assert.ok(!curHtml.includes('task 801 private reply'), 'closing task detail must never leak task draft into main project composer');
    assert.ok(!curHtml.includes('id="v5-task-canvas"'), 'task detail must be closed');
    ctl.openTaskOverlay(801);
    const reopenedOv = curHtml.slice(curHtml.indexOf('id="v5-task-canvas"'));
    assert.ok(reopenedOv.includes('task 801 private reply'), 'reopening task detail must preserve its isolated task draft');
  } finally {
    globalThis.document = oDoc; globalThis.history = oHist; globalThis.location = oLoc;
  }
});

test('filterVisibleSessionTasks, completed vs paused idle classification, Paused label & scratch standalone breadcrumb parity', () => {
  const now = 1_767_800_000_000;

  // 1. Hide redundant session-root anchor when checklist tasks exist
  const rootIdle = { id: 10, agent_id: 50, mode: 'direct', status: 'idle', title: 'Demo Font ML', session_title: 'Demo Font ML', project: 'font-ml', updated: now - 7200_000 };
  const rootWorking = { id: 11, agent_id: 51, mode: 'worker', status: 'working', title: 'Active Root', updated: now - 1000 };
  const rootFlagged = { id: 12, agent_id: 52, mode: 'external', is_session_root: true, status: 'idle', title: 'Flagged Root', updated: now - 2000 };
  const ckWorking = { id: 20, agent_id: 50, mode: 'checklist', status: 'working', title: 'Train glyph CNN', project: 'font-ml', updated: now - 500 };
  const ckDone = { id: 21, agent_id: 50, mode: 'checklist', status: 'done', title: 'Prepare dataset', project: 'font-ml', updated: now - 1000, reviewed_at: now - 500 };
  const ckIdleDone = { id: 22, agent_id: 50, mode: 'checklist', status: 'idle', title: 'Export weights', project: 'font-ml', completed_at: now - 3000, outcome: 'Saved model.pt', reviewed_at: 0, updated: now - 3000 };
  const ckIdlePaused = { id: 23, agent_id: 50, mode: 'checklist', status: 'idle', title: 'Eval fonts', project: 'font-ml', completed_at: 0, outcome: '', updated: now - 7200_000 };

  assert.deepEqual(filterVisibleSessionTasks([rootIdle, ckWorking, ckDone]).map(t => t.id), [20, 21], 'idle direct root anchor must hide when checklist tasks exist');
  assert.deepEqual(filterVisibleSessionTasks([rootIdle]).map(t => t.id), [10], 'standalone direct session without checklist tasks must remain visible');
  assert.deepEqual(filterVisibleSessionTasks([rootWorking, ckDone]).map(t => t.id), [11, 21], 'actively working root anchor stays visible when no checklist task is active');
  assert.deepEqual(filterVisibleSessionTasks([rootWorking, ckWorking]).map(t => t.id), [20], 'root anchor hides when a checklist task is actively working');
  assert.deepEqual(filterVisibleSessionTasks([rootFlagged, ckDone]).map(t => t.id), [21], 'server-flagged is_session_root anchor hides when checklist tasks exist');

  // 2. Completed idle -> Done (and Unread if unreviewed); non-completed idle -> Paused (not Done)
  assert.equal(isTaskDone(ckIdleDone), true);
  assert.equal(isTaskUnreadDone(ckIdleDone), true);
  assert.equal(isTaskInProgress(ckIdleDone), false);
  assert.equal(isTaskNotStarted(ckIdleDone), false);
  assert.equal(isTaskDone(ckIdlePaused), false);
  assert.equal(isTaskUnreadDone(ckIdlePaused), false);
  assert.equal(isTaskInProgress(ckIdlePaused), false);
  assert.equal(isTaskNotStarted(ckIdlePaused), true);
  assert.deepEqual(countTaskFilterBuckets([ckWorking, ckDone, ckIdleDone, ckIdlePaused]), { notStarted: 1, inProgress: 1, unread: 1, done: 2 });

  const st3969 = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [{ slug: 'font-ml', name: 'font-ml', path: '/tmp/font-ml', has_folder: true, lead_agent_id: 50, lead_task_id: 10 }],
    tasks: [rootIdle, ckWorking, ckDone, ckIdleDone, ckIdlePaused],
  };
  const html3969 = renderCalmRailShellHtml({
    state: st3969,
    ui: { route: 'agent', projectSlug: 'font-ml', agentKey: 'a:50', agentTab: 'tasks', agentTaskFilter: 'not_started' },
    projects: deriveProjects(st3969), views: [], market: [], esc,
  });
  assert.ok(html3969.includes('<span>Not started</span><span class="v5-fbtn-cnt">1</span>') && html3969.includes('<span>In progress</span><span class="v5-fbtn-cnt">1</span>') && html3969.includes('<span>Done</span><span class="v5-fbtn-unread" aria-label="1 unread">1</span>') && !html3969.includes('Unread ('), '3 tab counts must exclude hidden root anchor, keep paused idle out of In progress, and classify completed idle as Done with unread-only count');
  assert.ok(!html3969.includes('Demo Font ML'), 'hidden session-root anchor row must not render inside Tasks list');
  assert.ok(html3969.includes('Eval fonts') && html3969.includes('>Paused<'), 'non-completed idle task must display Paused status label instead of misleading age');

  // 3. Treat scratch, general, _general uniformly as standalone ("") / "General"
  for (const s of ['', 'scratch', 'Scratch', 'general', '_GENERAL']) {
    assert.equal(canonicalProjectSlug(s, [{ slug: 'scratch', name: 'Scratch', has_folder: false }]), '');
    assert.equal(projectDisplayLabel(s, { slug: s, name: 'Scratch' }), 'General');
  }
  const st3970 = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [{ slug: 'scratch', name: 'Scratch', path: '', has_folder: false }],
    tasks: [
      { id: 901, agent_id: 91, project: 'scratch', title: 'Camera-tracked Chinese Checkers game', session_title: 'Camera-tracked Chinese Checkers game', status: 'working', mode: 'direct', agent_name: 'antigravity:a1', agent_role: 'external', updated: now - 100 },
      { id: 902, agent_id: 92, project: 'proj-a', title: 'Shared Name', session_title: 'Shared Name', status: 'working', mode: 'direct', agent_name: 'antigravity:a2', agent_role: 'external', updated: now - 200 },
      { id: 903, agent_id: 93, project: 'proj-b', title: 'Shared Name', session_title: 'Shared Name', status: 'working', mode: 'direct', agent_name: 'antigravity:a3', agent_role: 'external', updated: now - 300 },
      { id: 904, agent_id: 94, project: '', title: '', session_title: '', status: 'idle', mode: 'direct', updated: now - 400 },
      { id: 905, agent_id: 95, project: '', title: '', session_title: '', status: 'idle', mode: 'direct', updated: now - 500 },
    ],
  };
  assert.equal(deriveProjects(st3970).find(p => p.slug === 'scratch'), undefined, 'deriveProjects must not emit a bogus scratch project');
  const htmlAgent = renderCalmRailShellHtml({
    state: st3970, ui: { route: 'agent', agentKey: 'x:antigravity:a1', agentTab: 'tasks' },
    projects: deriveProjects(st3970), views: [], market: [], esc,
  });
  assert.ok(htmlAgent.includes('<span class="v5-hdr-title" title="Camera-tracked Chinese Checkers game">Camera-tracked Chinese Checkers game</span>') && !htmlAgent.includes('>scratch<') && !htmlAgent.includes('>Scratch<'), 'standalone scratch session header must show session title without scratch clutter');
  const htmlTask = renderCalmRailShellHtml({
    state: st3970, ui: { route: 'task', taskId: 901 },
    projects: deriveProjects(st3970), views: [], market: [], esc,
  });
  assert.ok((htmlTask.includes('>General</span></button>') || htmlTask.includes('>General</button>')) && !htmlTask.includes('>scratch<') && !htmlTask.includes('>Scratch<'), 'task route breadcrumb must show General, never scratch');
  const disAgents = deriveProjectAgents(st3970.tasks, st3970.projects);
  assert.equal(disAgents.find(a => a.rep.id === 902).title, 'Shared Name', 'same title across different projects must not collide');
  assert.equal(disAgents.find(a => a.rep.id === 903).title, 'Shared Name', 'same title across different projects must not collide');
  assert.equal(disAgents.find(a => a.rep.id === 904).title, 'Agent session', 'generic Agent session fallback must not be disambiguated');
  assert.equal(disAgents.find(a => a.rep.id === 905).title, 'Agent session', 'generic Agent session fallback must not be disambiguated');
});
test('Empty-need paused subagent stays Paused and Home waiting ALWAYS equals sum of sidebar waiting', () => {
  const now = 1_770_100_000_000, emp = { id: 'sub-empty', task_id: 4100, status: 'needs', needs_kind: 'owner', human_required: false, need: '', why: '' };
  assert.equal(isSubOwnerWaiting(emp), false); assert.equal(subNeedsLabel(emp), 'Paused');

  // Canonical Home == Sidebar waiting parity across folder projects, standalone sessions, deduplicated approvals, server waiting_count, and ignored legacy owner rows
  const st = {
    now, apps: [], objects: [], nodes: [],
    projects: [
      { slug: 'alpha', name: 'Alpha', has_folder: true, lead_agent_id: 10, lead_task_id: 100 },
      { slug: 'beta', name: 'Beta', has_folder: true, lead_agent_id: 20, lead_task_id: 200, waiting_count: 2 },
    ],
    tasks: [
      { id: 100, agent_id: 10, project: 'alpha', title: 'Alpha review', status: 'needs', updated: now - 200 },
      { id: 101, assignee: 'owner', status: 'open', project: 'alpha', title: 'Legacy owner row', updated: now - 250 },
      { id: 200, agent_id: 20, project: 'beta', title: 'Beta deploy', status: 'needs', updated: now - 150 },
      { id: 201, agent_id: 20, project: 'beta', title: 'Beta schema', status: 'needs', updated: now - 140 },
      { id: 300, agent_id: 30, project: '', title: 'Solo question', session_title: 'Solo Assistant', status: 'needs', updated: now - 100 },
    ],
    // Approval for task 100 is already counted on task 100 (must NOT double-count!)
    approvals: [{ id: 'apr-100', task_id: 100, summary: 'Approve alpha command', status: 'pending' }],
  };
  const fp = deriveFolderProjects(st), ss = deriveStandaloneSessions(st);
  const sidebarSum = fp.reduce((n, p) => n + p.waiting, 0) + ss.reduce((n, s) => n + s.waiting, 0);
  const cw = deriveCanonicalWaiting(st, { folderProjects: fp, standaloneSessions: ss });
  assert.equal(sidebarSum, 4, 'alpha(1) + beta(2) + solo(1) = 4 (deduped approval, ignored legacy owner task)');
  assert.equal(cw.total, sidebarSum, 'Home canonical waiting MUST ALWAYS equal sum(sidebar waiting)');
  const homeHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home' }, projects: deriveProjects(st), folderProjects: fp, standaloneSessions: ss, views: [], market: [], esc });
  assert.ok(homeHtml.includes(`<span>Home</span><span class="v5-meta">${sidebarSum}</span>`), 'Home sidebar badge must equal canonical waiting sum');
  assert.ok(homeHtml.includes(`<h2 class="v5-h2">Waiting on you</h2><span class="v5-meta v5-accent">${sidebarSum}</span>`), 'Home Waiting on you header must equal canonical waiting sum');
});

test('Live subagent activity preview, failover dedup, poll-tick auto-refresh, collapsed prompt wall, and unified inline diff merge', async () => {
  const now = 1_770_200_000_000;
  // 1. Consecutive identical failover notices deduplicate while distinct transitions remain visible
  const deduped = sanitizeSubagentLogRows([
    { id: 1, who: 'hive', text: 'Switched to Codex (rate limited)' },
    { id: 2, who: 'hive', text: 'Switched to Codex (rate limited)' },
    { id: 3, who: 'hive', text: 'Switched provider: Gemini (quota)' },
    { id: 4, who: 'hive', text: 'Switched provider: Gemini (quota)' },
    { id: 5, who: 'agent', text: 'Running verification suite' },
  ]);
  assert.deepEqual(deduped.map(r => r.id), [1, 3, 5], 'consecutive identical failover notices must deduplicate');

  // 2. extractLatestSubagentStep + live .v5-sub-live-bar right beside Working…
  const liveRows = [
    { id: 10, who: 'tool-item', at: now - 15_000, text: JSON.stringify({ tool: 'run_command', arguments: { command: 'npm test' } }) },
    { id: 11, who: 'command', at: now - 4_000, text: 'cargo test --workspace' },
  ];
  const latest = extractLatestSubagentStep(liveRows, { status: 'working', updated: now - 4_000 }, now);
  assert.ok(latest && latest.label.includes('cargo test --workspace') && latest.age === 'now', 'extractLatestSubagentStep must surface latest live step + relative age');
  const rpHtml = renderRightPanelHtml({
    open: true, tab: 'subagents', openSubId: 'sub-9', now,
    subagents: [{ id: 'sub-9', task_id: 909, name: 'Test Runner', status: 'working', updated: now - 4_000 }],
    openSubTranscript: { loading: false, name: 'Test Runner', rows: liveRows, html: '<div class="msg">Running</div>' },
    esc,
  });
  assert.ok(rpHtml.includes('class="v5-sub-live-bar"') && rpHtml.includes('Working…') && rpHtml.includes('cargo test --workspace'), 'open working subagent must render 1-line live latest-step preview beside Working…');

  // 3. Long/delegation subagent prompts collapse behind quiet disclosure by default (not expanded)
  const longDelegation = 'You are the verification engineer.\n### STRICT FILE OWNERSHIP\n- product-design/web/*\n' + 'Check every rule.\n'.repeat(12);
  assert.equal(shouldCollapseSubagentPrompt(longDelegation), true);
  assert.equal(shouldCollapseSubagentPrompt('Fix typo in header'), false);
  const discHtml = renderSubagentPromptDisclosureHtml(longDelegation, { esc });
  assert.ok(discHtml.startsWith('<details class="input-record v5-sub-prompt">') && !discHtml.includes('<details open') && discHtml.includes('Delegated prompt'), 'long delegation prompt must stay collapsed by default behind quiet disclosure');

  // 4. Unified inline diff merges full file with unified diff hunks and tracks old/new line numbers
  const merged = mergeFileWithInlineDiff('const a = 1;\nconst b = 2;\nconst c = 3;\n', '@@ -1,3 +1,3 @@\n const a = 1;\n-const b = 2;\n+const b = 20;\n const c = 3;\n');
  assert.equal(merged.hasDiff, true);
  assert.deepEqual([merged.added, merged.removed], [1, 1]);
  assert.deepEqual(merged.lines.map(l => [l.kind, l.oldLn, l.newLn, l.text]), [
    ['ctx', 1, 1, 'const a = 1;'],
    ['del', 2, null, 'const b = 2;'],
    ['add', null, 2, 'const b = 20;'],
    ['ctx', 3, 3, 'const c = 3;'],
  ]);

  // 5. Open working subagent tab auto-refreshes logs on poll ticks (ctl.sync())
  let subPollCount = 0;
  const stLive = {
    now, approvals: [], apps: [], objects: [], nodes: [],
    projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 10, lead_task_id: 100 }],
    tasks: [{ id: 100, agent_id: 10, project: 'hive', title: 'Lead', status: 'working', mode: 'direct', updated: now - 100 }],
  };
  let html = '';
  const fakeRoot = { id: 'v5-root', hidden: false, get innerHTML() { return html; }, set innerHTML(v) { html = v; }, contains: () => false, querySelector: () => null, querySelectorAll: () => [], addEventListener() {} };
  const od = globalThis.document, oh = globalThis.history, ol = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} }; globalThis.location = { hash: '' };
  try {
    const byId = new Map(stLive.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async url => {
        if (url.includes('/subagent/sub-live')) {
          subPollCount++;
          return { subagent: { id: 'sub-live', task_id: 909, name: 'Live Worker', status: 'working', updated: now }, log: [{ id: subPollCount, who: 'command', at: now, text: `step-${subPollCount}` }] };
        }
        return { ok: true, log: [], subagents: [{ id: 'sub-live', task_id: 909, name: 'Live Worker', status: 'working', updated: now }] };
      },
      esc, byId: () => byId, getState: () => stLive,
      renderSessionLogs: () => '', renderSubagentLogs: rows => rows.map(r => `<div>${esc(r.text)}</div>`).join(''),
      renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 15));
    ctl.openRightPanel('subagents');
    ctl.openSubagent('sub-live');
    await new Promise(r => setTimeout(r, 15));
    const afterOpen = subPollCount;
    assert.ok(afterOpen >= 1 && html.includes('step-1'), 'initial subagent open loads transcript');
    ctl.sync();
    await new Promise(r => setTimeout(r, 15));
    assert.ok(subPollCount > afterOpen && html.includes(`step-${subPollCount}`), 'poll tick sync() must auto-refresh open working subagent transcript');
  } finally { globalThis.document = od; globalThis.history = oh; globalThis.location = ol; }
});
