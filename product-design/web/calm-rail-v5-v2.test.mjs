import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
  deriveProjects, renderCalmRailShellHtml, createCalmRailV5Controller,
  createDynamicTabsState, renderDynamicRpTabBarHtml, scopeStorageKey,
} from './calm-rail-v5.js';
import { devicesPageHtml, taskOutcomeWorkspaceHtml } from './panels.js';
import { decorateTaskWorkspaceHtml } from './chat.js';

const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

function withFakeDom(fn) {
  const store = new Map(), listeners = new Map(), docListeners = new Map();
  let html = '', hashNow = '';
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return html; }, set innerHTML(v) { html = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, cb) { (listeners.get(t) || listeners.set(t, []).get(t)).push(cb); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location, origLS = globalThis.localStorage;
  globalThis.document = {
    title: '', body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null,
    getElementById: id => (id === 'v5-root' ? fakeRoot : null), querySelector: () => null,
    addEventListener(t, cb) { (docListeners.get(t) || docListeners.set(t, []).get(t)).push(cb); },
  };
  globalThis.history = { replaceState(_s, _t, u) { hashNow = String(u || ''); } };
  globalThis.location = { get hash() { return hashNow; }, set hash(v) { hashNow = String(v || ''); } };
  globalThis.localStorage = { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v) };
  const clickAttr = async (dataset, extra = {}) => {
    for (const cb of listeners.get('click') || []) {
      await cb({ preventDefault() {}, stopPropagation() {}, ...extra, target: { closest: sel => (sel.includes('data-v5-') ? { dataset, title: extra.title || '', textContent: extra.textContent || '' } : null) } });
    }
  };
  return Promise.resolve().then(() => fn({ store, listeners, docListeners, clickAttr, getHtml: () => html, getHash: () => hashNow, setHashVal: v => { hashNow = v; } }))
    .finally(() => { globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc; globalThis.localStorage = origLS; });
}

test('v2 Phase 1: flat 1px-hairline list, minimal header, clean core rail (no Chat/Work/Objects/Logs) & Always-On in Settings + Cmd+K', () => {
  const now = 1_769_600_000_000;
  const st = {
    now, approvals: [], apps: [], nodes: [{ name: 'Cloud VM', kind: 'vm', seen: now - 500, online: true }], objects: [],
    always_on_agents: [{ id: 'orchestrator', name: 'Orchestrator', status: 'watching' }],
    projects: [
      { slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 },
      { slug: 'Hive', name: 'Hive', path: '/Users/you/hive', has_folder: true },
    ],
    tasks: [
      { id: 1, agent_id: 10, project: 'hive', title: 'Flat hairline check', status: 'done', mode: 'checklist', updated: now - 1000, reviewed_at: 0 },
      { id: 2, agent_id: 10, project: 'Hive', title: 'Active task', status: 'working', mode: 'checklist', updated: now - 500 },
    ],
  };
  const derived = deriveProjects(st);
  assert.equal(derived.filter(p => p.slug.toLowerCase() === 'hive').length, 1, 'case-insensitive ensure() must deduplicate Hive / hive projects');
  const html = renderCalmRailShellHtml({
    state: st, ui: { route: 'agent', projectSlug: 'hive', agentTab: 'tasks', agentTaskFilter: 'done' },
    projects: derived, views: [], market: [],
    rightPanel: { open: false, changesState: { branch: 'main' } }, esc,
  });
  const rail = html.slice(html.indexOf('id="v5-rail"'), html.indexOf('</aside>'));
  const subBar = html.slice(html.indexOf('class="v5-sub-bar"'), html.indexOf('class="v5-agent-wrap"'));
  assert.ok(html.includes('class="v5-flat-list"') && !html.includes('<div class="v5-card"><div class="v5-srow'), 'task list uses flat 1px-hairline container, not outer boxed card');
  assert.ok(subBar.includes('>hive<') && subBar.includes('>main<') && subBar.includes('data-v5-runtime-menu="1"') && subBar.includes('data-v5-rp-toggle="1"'));
  assert.ok(!subBar.includes('>Running in Cloud<') && !subBar.includes('v5-rt-badge') && !subBar.includes('Panel ('), 'minimal header omits heavy runtime pill & Panel (N) pill');
  // Core left sidebar has ONLY Home, Add-ons, Projects | Sessions, Knowledge, Settings — ZERO Chat, Work, Objects!
  assert.ok(rail.includes('data-v5-route="home"') && rail.includes('data-v5-route="addons"') && rail.includes('data-v5-railtab="projects"') && rail.includes('data-v5-railtab="sessions"') && rail.includes('data-v5-route="view"') && rail.includes('data-v5-settings="1"'));
  assert.ok(!rail.includes('data-v5-route="chat"') && !rail.includes('data-v5-route="work"') && !rail.includes('data-v5-route="objects"') && !rail.includes('>Chat<') && !rail.includes('>Work<') && !rail.includes('>Objects<'), 'R645: unrequested Chat, Work, and Objects must NOT render in left sidebar');
  assert.ok(!rail.includes('Always-On') && !rail.includes('Projects (') && !rail.includes('v5-rail-loc'));
  // Standalone Logs tab/button removed from project/session filter bar
  assert.ok(!html.includes('data-v5-atab-sess="logs"') && !html.includes('>Logs<'), 'standalone Logs button must be removed from project/session filter bar');
  assert.ok(html.includes('data-v5-task-menu="1"') && !html.includes('data-v5-toggle-read='), 'Done row uses hover ••• menu without repeating first-layer action buttons');

  const webDir = import.meta.dirname;
  assert.ok(!fs.existsSync(path.join(webDir, 'calm-rail-v5-modes.js')) && !fs.existsSync(path.join(webDir, 'calm-rail-v5-lenses.js')), 'unrequested modes.js and lenses.js files must be deleted');
  const aoRoute = renderCalmRailShellHtml({ state: st, ui: { route: 'alwayson' }, projects: derived, views: [], market: [], esc });
  assert.ok(aoRoute.includes('Always-On') && aoRoute.includes('data-v5-alwayson="orchestrator"'), '#alwayson route remains intact');
  const idxSrc = fs.readFileSync(path.join(webDir, 'index.html'), 'utf8');
  assert.ok(idxSrc.includes("add('View','Always-On'") && idxSrc.includes('openAlwaysOnRoute'), 'Always-On wired in Cmd+K and Settings');
  assert.ok(!idxSrc.includes("add('View','Chat'") && !idxSrc.includes("add('View','Work'") && !idxSrc.includes("add('View','Objects'") && !idxSrc.includes("add('View','Logs'"), 'Cmd+K palette must omit removed Chat/Work/Objects/Logs views');
});

test('v2 Phase 1: Dynamic + Right Sidebar tabs, per-tab state, middle-click close & per-scope persistence', async () => {
  await withFakeDom(async ({ store, listeners, clickAttr, getHtml }) => {
    const tabs = createDynamicTabsState('hive', 'files');
    assert.deepEqual(tabs.getTabs().map(t => t.kind), ['files', 'changes', 'subagents']);
    const f1 = tabs.addTab({ kind: 'file', path: 'src/app.js' });
    const b1 = tabs.addTab({ kind: 'browser', url: 'http://localhost:3000', forceNew: true });
    const b2 = tabs.addTab({ kind: 'browser', url: 'https://example.com', forceNew: true });
    const s1 = tabs.addTab({ kind: 'subagent', subId: 'sub-42', title: 'UI Auditor' });
    assert.ok(f1.closable && b1.closable && b2.closable && s1.closable && b1.id !== b2.id);
    assert.ok(store.has(scopeStorageKey('hive')), 'tabs persisted per scope in localStorage');
    tabs.getBrowserState(b1.id).draftUrl = 'http://localhost:3000/a';
    tabs.getBrowserState(b2.id).draftUrl = 'https://example.com/b';
    assert.notEqual(tabs.getBrowserState(b1.id).draftUrl, tabs.getBrowserState(b2.id).draftUrl, 'each browser tab keeps independent state');
    assert.equal(tabs.closeTab('files'), false, 'core tabs are not closable');
    assert.equal(tabs.closeTab(b2.id), true);
    assert.ok(!tabs.getTabs().some(t => t.id === b2.id));

    const bar = renderDynamicRpTabBarHtml({ tabs: tabs.getTabs(), activeTabId: tabs.getActiveTabId(), addMenuOpen: true, esc });
    assert.ok(bar.html.includes('data-v5-rp-add="1"') && bar.html.includes('Open File…') && bar.html.includes('New Browser Tab') && bar.html.includes('Inspect Subagent') && bar.html.includes('Project Changes'));
    assert.ok(bar.html.includes(`data-v5-rp-close-tab="${f1.id}"`) && bar.html.includes('app.js'));

    const now = 1_769_600_000_000;
    const st = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 }],
      tasks: [{ id: 1, agent_id: 10, project: 'hive', title: 'Work', status: 'working', updated: now }],
    };
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async url => url.includes('/subagent/') ? { subagent: { id: 'sub-9', task_id: 99, name: 'Helper' }, log: [{ id: 1, who: 'agent', text: 'Subagent reply' }] } : { ok: true, log: [], subagents: [{ id: 'sub-9', task_id: 99, name: 'Helper', status: 'done' }] },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderSubagentLogs: rows => rows.map(r => `<div>${r.text}</div>`).join(''),
      renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    ctl.openRightPanel('files');
    await clickAttr({ v5RpAdd: '1' });
    assert.ok(getHtml().includes('id="v5-rp-add-menu"'));
    await clickAttr({ v5RpAddAct: 'new-browser' });
    const brTab = ctl.getRightPanelTabs().find(t => t.kind === 'browser');
    assert.ok(brTab && brTab.closable);
    for (const cb of listeners.get('auxclick') || []) cb({ button: 1, preventDefault() {}, target: { closest: () => ({ dataset: { v5RpTabWrap: brTab.id } }) } });
    assert.ok(!ctl.getRightPanelTabs().some(t => t.id === brTab.id), 'middle-click closes closable right-sidebar tab');
    ctl.openSubagent('sub-9');
    await new Promise(r => setTimeout(r, 0));
    assert.ok(ctl.getRightPanelTabs().some(t => t.kind === 'subagent' && t.subId === 'sub-9') && getHtml().includes('Subagent reply'));
  });
});

test('Task Detail declutter: minimal top bar, single quiet metadata row under H1, compact clickable deps, zero progress box over outcome', () => {
  const now = 1_769_600_000_000;
  const depA = { id: 11, agent_id: 10, project: 'hive', title: 'Dep A', status: 'working', updated: now - 2000 };
  const depB = { id: 12, agent_id: 10, project: 'hive', title: 'Dep B', status: 'open', updated: now - 1500 };
  const waitTask = {
    id: 13, agent_id: 10, project: 'hive', title: 'Ship final release', status: 'waiting_on',
    depends_on_ids: [11, 12], depends_on_titles: ['Dep A', 'Dep B'],
    progress: 'Waiting for Dep A and Dep B to complete', outcome: 'Release checklist prepared and ready to execute.',
    updated: now - 60_000,
  };
  const wsHtml = decorateTaskWorkspaceHtml(
    taskOutcomeWorkspaceHtml({
      inspected: waitTask, det: { outcome: waitTask.outcome, depends_on_ids: [11, 12], updated: waitTask.updated },
      pTasks: [depA, depB, waitTask], hasCanvas: false, kept: false, now, ago: () => '1m', stepInfo: () => ({ label: '' }), esc,
    }),
    waitTask, [depA, depB, waitTask], esc,
  );
  // 1. No redundant .task-ws-head toolbar bar, no pill status chips, H1 title first followed by single metadata row
  assert.ok(!wsHtml.includes('task-ws-head') && !wsHtml.includes('class="pill'), 'redundant status toolbar bar & pills must be deleted');
  assert.ok(wsHtml.includes('<h1 class="task-ws-title">Ship final release</h1>'));
  assert.ok(wsHtml.indexOf('<h1 class="task-ws-title">') < wsHtml.indexOf('class="task-ws-meta"'), 'single metadata row must render right under H1 title');
  assert.ok(wsHtml.includes('Up next') && wsHtml.includes('1m') && wsHtml.includes('class="task-ws-ghost"') && wsHtml.includes('>Listen</button>') && wsHtml.includes('>Mark done</button>'));
  // 2. Dependencies: strictly ONE compact clickable line, NO duplicate up-next-note sentence, NO dep-chip pills
  assert.ok(wsHtml.includes('class="task-ws-deps"') && wsHtml.includes('Waiting on ') && wsHtml.includes('onclick="openPanelTask(11)">Dep A</button>') && wsHtml.includes('onclick="openPanelTask(12)">Dep B</button>'));
  assert.ok(!wsHtml.includes('dep-chip') && !wsHtml.includes('dep-bar') && !wsHtml.includes('up-next-note'), 'dependencies must omit pill chips and duplicate text sentence');
  // 3. Progress callout box: NEVER rendered when outcome body text is already present
  assert.ok(wsHtml.includes('Release checklist prepared and ready to execute.') && !wsHtml.includes('class="live-prog"') && !wsHtml.includes('Waiting for Dep A and Dep B to complete'), 'progress callout box must never render when outcome body text is present');

  // 4. Top nav bar in full-canvas Task Detail (overlay + direct route) omits repeated task title and keeps only back + stepper + right panel toggle
  const st = { now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [], projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 11 }], tasks: [depA, depB, waitTask] };
  const ovShell = renderCalmRailShellHtml({
    state: st, ui: { route: 'agent', projectSlug: 'hive', overlayTaskId: 13 },
    projects: deriveProjects(st), views: [], market: [],
    overlayOutcomeHtml: wsHtml, unreadNav: { pos: 1, total: 2, hasPrev: false, hasNext: true, projectLabel: 'hive' }, esc,
  });
  const topBar = ovShell.slice(ovShell.indexOf('class="v5-sub-bar v5-task-ov-head"'), ovShell.indexOf('</header>'));
  assert.ok(topBar.includes('data-v5-close-task-overlay="btn"') && topBar.includes('>hive<') && topBar.includes('data-v5-unread-next="1"') && topBar.includes('data-v5-rp-toggle="1"'));
  assert.ok(!topBar.includes('Ship final release') && !topBar.includes('v5-crumb-cur') && !topBar.includes('data-v5-duration='), 'top nav bar must NOT repeat the task title or extra duration badges');
  const directShell = renderCalmRailShellHtml({
    state: st, ui: { route: 'task', taskId: 13 }, projects: deriveProjects(st), views: [], market: [], taskOutcomeHtml: wsHtml, esc,
  });
  const directBar = directShell.slice(directShell.indexOf('id="v5-task-canvas"'), directShell.indexOf('class="v5-agent-wrap"'));
  assert.ok(directBar.includes('data-v5-proj="hive"') && !directBar.includes('Ship final release') && !directBar.includes('v5-crumb-cur'), 'direct #task=N top nav bar must NOT repeat the task title');
});

test('Piggyback fixes: panels.js honors server-authoritative n.online & index.html tracks stateEtag for 304 polls', () => {
  const now = 1_769_600_000_000;
  const html = devicesPageHtml({
    state: {
      now, rules: [],
      nodes: [
        { name: 'My iPhone', kind: 'phone', seen: now - 2000, online: false },
        { name: 'My Mac', kind: 'mac', seen: now - 2000, online: true },
      ],
    },
    settingsTab: 'devices', accountList: [], sources: [], ago: () => 'now', esc,
  });
  const phoneRow = html.slice(html.indexOf('My iPhone'), html.indexOf('</div>', html.indexOf('My iPhone')));
  const macRow = html.slice(html.indexOf('My Mac'), html.indexOf('</div>', html.indexOf('My Mac')));
  assert.ok(!phoneRow.includes('Connected') && phoneRow.includes('<small>now</small>'), 'n.online=false must override recent n.seen');
  assert.ok(macRow.includes('Connected'), 'n.online=true renders Connected');

  const idxSrc = fs.readFileSync(path.join(import.meta.dirname, 'index.html'), 'utf8');
  assert.ok(idxSrc.includes("let stateEtag = ''") && idxSrc.includes("'If-None-Match': stateEtag") && idxSrc.includes('res.status === 304') && idxSrc.includes("res.headers.get('etag')"), 'index.html tick() must send If-None-Match and handle 304 Not Modified');
});
