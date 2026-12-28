import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
  deriveProjects, deriveProjectLead, renderCalmRailShellHtml, createCalmRailV5Controller,
  createDynamicTabsState, renderDynamicRpTabBarHtml, scopeStorageKey, defaultRpTabs,
  activeBackingSubagent, filterVisibleSessionTasks, isTaskInProgress, fileTypeIconSvg,
  renderPromptTimelineHtml, normalizePromptTrace, buildProjectFileTree, extractSessionMentionedFiles, renderThoughtDisclosureHtml,
} from './calm-rail-v5.js';
import { devicesPageHtml, taskOutcomeWorkspaceHtml, stepRowHtml } from './panels.js';
import { decorateTaskWorkspaceHtml, taskProof, foldLogBlocks } from './chat.js';
import { summarizeStepGroup } from './trace-craft.js';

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

test('v2 Wave-2: Antigravity single empty New Tab launcher, in-place conversion, Terminal, Active Subagents & all-closable tabs', async () => {
  await withFakeDom(async ({ store, listeners, clickAttr, getHtml }) => {
    const tabs = createDynamicTabsState('hive');
    assert.deepEqual(tabs.getTabs().map(t => [t.kind, t.title, t.closable]), [['empty', 'New Tab', true]]);
    assert.equal(tabs.replaceTab('empty:1', { kind: 'files' }).kind, 'files');
    const f1 = tabs.addTab({ kind: 'file', path: 'src/app.js' });
    const b1 = tabs.addTab({ kind: 'browser', url: 'http://localhost:3000', forceNew: true });
    const b2 = tabs.addTab({ kind: 'browser', url: 'https://example.com', forceNew: true });
    const s1 = tabs.addTab({ kind: 'subagent', subId: 'sub-42', title: 'UI Auditor' });
    const em = tabs.openEmptyTab();
    assert.ok(f1.closable && b1.closable && b2.closable && s1.closable && em.kind === 'empty' && b1.id !== b2.id);
    assert.ok(store.has(scopeStorageKey('hive')), 'tabs persisted per scope in localStorage');
    tabs.getBrowserState(b1.id).draftUrl = 'http://localhost:3000/a';
    tabs.getBrowserState(b2.id).draftUrl = 'https://example.com/b';
    assert.notEqual(tabs.getBrowserState(b1.id).draftUrl, tabs.getBrowserState(b2.id).draftUrl);
    assert.equal(tabs.closeTab('files'), true, 'all tabs including files are closable');
    assert.equal(tabs.closeTab(b2.id), true);
    for (const t of tabs.getTabs()) tabs.closeTab(t.id);
    assert.deepEqual(tabs.getTabs().map(t => t.kind), ['empty'], 'closing last tab resets cleanly to one empty tab');

    const bar = renderDynamicRpTabBarHtml({
      tabs: [{ id: 'subagents', kind: 'subagents', title: 'Subagents', closable: true }, f1],
      activeTabId: 'subagents',
      subagents: [{ id: 's1', status: 'working' }, { id: 's2', status: 'done' }],
      esc,
    });
    assert.ok(bar.html.includes('data-v5-rp-add="1"') && !bar.html.includes('v5-rp-add-menu') && bar.html.includes('Subagents (1)') && bar.html.includes(`data-v5-rp-close-tab="${f1.id}"`));

    const now = 1_769_600_000_000, apiCalls = [];
    const st = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 }],
      tasks: [{ id: 1, agent_id: 10, project: 'hive', title: 'Work', status: 'working', updated: now }],
    };
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async (url, body, method) => {
        apiCalls.push({ url, body, method });
        if (url.includes('/terminal')) return { ok: true, stdout: 'hello world\n', stderr: '', exit_code: 0, cwd: '/Users/you/hive' };
        if (url.includes('/subagent/')) return { subagent: { id: 'sub-9', task_id: 99, name: 'Helper', status: 'working' }, log: [{ id: 1, who: 'agent', text: 'Subagent reply' }] };
        return { ok: true, log: [], subagents: [{ id: 'sub-9', task_id: 99, name: 'Helper', status: 'working', activity: 'Running tests' }] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderSubagentLogs: rows => rows.map(r => `<div>${r.text}</div>`).join(''),
      renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 0));
    ctl.openRightPanel();
    assert.deepEqual(ctl.getRightPanelTabs().map(t => t.kind), ['empty'], 'right panel opens with ONE single empty New Tab');
    assert.ok(getHtml().includes('Open File') && getHtml().includes('Terminal') && getHtml().includes('Browser') && getHtml().includes('Review Changes') && getHtml().includes('Active Subagents') && getHtml().includes('Helper'));
    // Clicking Active Subagent converts empty tab in-place to subagent:sub-9
    await clickAttr({ v5LauncherSub: 'sub-9', v5LauncherTab: 'empty:1' });
    await new Promise(r => setTimeout(r, 0));
    assert.deepEqual(ctl.getRightPanelTabs().map(t => t.id), ['subagent:sub-9']);
    assert.ok(getHtml().includes('Subagent reply'));
    // Clicking + opens fresh empty New Tab, then Terminal converts in-place & executes POST /api/projects/hive/terminal
    await clickAttr({ v5RpAdd: '1' });
    const emTab = ctl.getRightPanelTabs().find(t => t.kind === 'empty');
    assert.ok(emTab);
    await clickAttr({ v5LauncherAct: 'terminal', v5LauncherTab: emTab.id });
    assert.ok(ctl.getRightPanelTabs().some(t => t.kind === 'terminal'));
    const termTab = ctl.getRightPanelTabs().find(t => t.kind === 'terminal');
    for (const cb of listeners.get('submit') || []) await cb({ preventDefault() {}, target: { id: 'v5-term-form', dataset: { v5TermTab: termTab.id }, querySelector: () => ({ value: 'echo hi' }) } });
    await new Promise(r => setTimeout(r, 0));
    assert.ok(apiCalls.some(c => c.url === '/api/projects/hive/terminal' && c.body?.cmd === 'echo hi') && getHtml().includes('hello world'));
    for (const cb of listeners.get('auxclick') || []) cb({ button: 1, preventDefault() {}, target: { closest: () => ({ dataset: { v5RpTabWrap: termTab.id } }) } });
    assert.ok(!ctl.getRightPanelTabs().some(t => t.id === termTab.id), 'middle-click closes terminal tab');
  });
});

test('v2 Wave-2: Prompt Timeline default tab, lazy Trace (Thinking + file-type-icon Steps + Subagents), 1:1 target_task_ids parity & honest delegated Task Detail', async () => {
  const now = 1_769_600_000_000;
  // 1. 1:1 target_task_ids parity & root anchor hiding
  const rootAnchor = { id: 100, agent_id: 10, project: 'hive', title: 'Hive Lead', mode: 'direct', status: 'working', updated: now - 200 };
  const ckTarget = { id: 101, agent_id: 10, project: 'hive', title: 'Build Prompt Timeline', mode: 'checklist', status: 'waiting_on', updated: now - 100 };
  const subWorker = { id: 201, agent_id: 20, project: 'hive', parent_task_id: 100, is_subagent: true, mode: 'subagent', status: 'working', title: 'Web Builder', target_task_ids: [101], progress: 'Editing calm-rail-v5-timeline.js', updated: now - 50 };
  const st = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [{ slug: 'hive', name: 'hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 100 }],
    tasks: [rootAnchor, ckTarget, subWorker],
  };
  const ctx = { allTasks: st.tasks, projects: st.projects, subagents: [{ id: 'agent-20', task_id: 201, name: 'Web Builder', status: 'working', target_task_ids: [101], activity: 'Editing calm-rail-v5-timeline.js' }] };
  assert.equal(activeBackingSubagent(ckTarget, ctx)?.name, 'Web Builder');
  assert.equal(isTaskInProgress(ckTarget, ctx), true);
  assert.deepEqual(filterVisibleSessionTasks([rootAnchor, ckTarget], ctx).map(t => t.id), [101], 'root anchor must hide when checklist item is subagent-backed working');
  assert.equal(deriveProjects(st).find(p => p.slug === 'hive').working, 1, 'sidebar active count matches 1:1 with In progress');
  assert.equal(deriveProjectLead('hive', st).leadAgent.working, 1);

  // 2. Honest Task Detail for waiting_on delegated subagent + fileTypeIconSvg on activity steps
  const wsLive = taskOutcomeWorkspaceHtml({
    inspected: ckTarget,
    det: { outcome: '', updated: now - 50, active_subagent: { id: 'agent-20', task_id: 201, name: 'Web Builder', status: 'working', activity: 'Writing timeline.js', model: 'Gemini' }, steps: [{ id: 1, at: now - 60, who: 'files', text: JSON.stringify({ path: 'product-design/web/calm-rail-v5-timeline.js', kind: 'edit', added: 20, removed: 2 }) }] },
    pTasks: st.tasks, subagents: ctx.subagents, hasCanvas: false, kept: false, now, ago: () => 'now', stepInfo: () => ({ kind: 'edit', label: 'edit product-design/web/calm-rail-v5-timeline.js', added: 20, removed: 2 }), esc,
  });
  assert.ok(wsLive.includes('In progress') && !wsLive.includes('Up next') && !wsLive.includes('Waiting on you'), 'delegated running task must show In progress');
  assert.ok(wsLive.includes('Web Builder') && wsLive.includes('Writing timeline.js') && wsLive.includes('data-v5-open-sub="agent-20"') && wsLive.includes('>Inspect</button>'));
  assert.ok(wsLive.includes('v5-ft-ico') && wsLive.includes('data-v5-open-file="product-design/web/calm-rail-v5-timeline.js"'));
  for (const ext of ['a.rs', 'b.swift', 'c.ts', 'd.js', 'e.svelte', 'f.py', 'g.md', 'h.json', 'i.css', 'j.html', 'k.sh', 'l.sql', 'm.toml', 'n.png']) {
    const svg = fileTypeIconSvg(ext);
    assert.ok(svg.includes('<svg class="v5-ft-ico"') && !svg.includes('#f7df1e') && !svg.includes('·'));
  }

  // 3. Prompt Timeline default tab + lazy /api/prompts/:id/trace (Thinking + file-icon Steps + Subagents Inspect)
  await withFakeDom(async ({ clickAttr, getHtml }) => {
    const apiUrls = [];
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async url => {
        apiUrls.push(url);
        if (url.includes('/timeline')) return {
          project: 'hive', has_more: false, next_before_at: 0,
          prompts: [
            { id: 'p-1', at: now - 300_000, text: 'Ship Wave-2 prompt timeline', who: 'owner', sender_name: '', sender_project: '', sender_task_id: 0, attachments: [], tasks: [{ id: 101, title: 'Build Prompt Timeline', status: 'waiting_on', updated: now - 100, unread: false, active_subagent_id: 'agent-20', active_subagent_name: 'Web Builder' }], trace_summary: { steps: 2, subagents: 1, thinking: 1, has_trace: true } },
            { id: 'p-2', at: now - 60_000, text: 'Synced tokens', who: 'handoff', sender_name: 'sinosphere-sans', sender_project: 'sinosphere-sans', sender_task_id: 0, attachments: [], tasks: [], trace_summary: { steps: 0, subagents: 0, thinking: 0, has_trace: false } },
          ],
        };
        if (url.includes('/prompts/p-1/trace')) return {
          thinking: [{ id: 't1', text: 'Inspecting mockup layout and tokens.' }],
          steps: [{ id: 's1', tool: 'edit', path: 'cloud/server/api/assets.rs', added: 2, removed: 1, duration_ms: 14, status: 'done' }, { id: 's2', command: 'cargo test', status: 'working' }],
          subagents: [{ id: 'agent-20', task_id: 201, name: 'Web Builder', status: 'working', model: 'Gemini', effort: 'high' }],
        };
        if (url.includes('/subagent/')) return { subagent: { id: 'agent-20', name: 'Web Builder', status: 'working' }, log: [{ id: 1, who: 'agent', text: 'Live subagent trace' }] };
        return { ok: true, log: [], subagents: ctx.subagents };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderSubagentLogs: rows => rows.map(r => `<div>${r.text}</div>`).join(''),
      renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 10));
    assert.ok(apiUrls.some(u => u === '/api/projects/hive/timeline'));
    assert.ok(getHtml().includes('data-v5-atfilt="prompts"') && getHtml().includes('Ship Wave-2 prompt timeline') && getHtml().includes('Message from') && getHtml().includes('sinosphere-sans') && getHtml().includes('Live trace (2 steps, 1 subagent running)') && !getHtml().includes('·'));
    await clickAttr({ v5TraceToggle: 'p-1' });
    await new Promise(r => setTimeout(r, 10));
    assert.ok(apiUrls.some(u => u.startsWith('/api/prompts/p-1/trace')));
    assert.ok(getHtml().includes('Inspecting mockup layout and tokens.') && getHtml().includes('v5-ft-ico') && getHtml().includes('data-v5-open-file="cloud/server/api/assets.rs"') && getHtml().includes('exec cargo test') && getHtml().includes('data-v5-open-sub="agent-20"'));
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
  assert.ok(!phoneRow.includes('Connected') && phoneRow.includes('<small>Offline</small>'), 'n.online=false must override recent n.seen and show Offline');
  assert.ok(macRow.includes('Connected'), 'n.online=true renders Connected');

  const idxSrc = fs.readFileSync(path.join(import.meta.dirname, 'index.html'), 'utf8');
  assert.ok(idxSrc.includes("let stateEtag = ''") && idxSrc.includes("'If-None-Match': stateEtag") && idxSrc.includes('res.status === 304') && idxSrc.includes("res.headers.get('etag')"), 'index.html tick() must send If-None-Match and handle 304 Not Modified');
});

test('#4605/#4606/#4536/#4555/#4550: trace ANSI+file:line, Thought for Ns, breadcrumbs/:line/Reveal, Cmd+P, @ mentions, stale-fetch guard & path dedup', async () => {
  const stepHtml = stepRowHtml({ kind: 'cmd', label: 'cargo test', output: '\x1b[31merror\x1b[0m at cloud/server/api/state.rs:42\n\x1b[32mok\x1b[0m' }, false, esc, { project: 'hive' });
  assert.ok(stepHtml.includes('v5-ansi-red') && stepHtml.includes('v5-ansi-green') && !stepHtml.includes('\x1b[') && stepHtml.includes('hive://file?path=cloud%2Fserver%2Fapi%2Fstate.rs&amp;project=hive#L42'));
  const tr = normalizePromptTrace({ thinking: [{ id: 'th1', text: 'Checking lines.', duration_ms: 4200 }], steps: [{ id: 'c1', who: 'command', text: 'cargo test\n\x1b[31mFAIL\x1b[0m cloud/server/api/timeline.rs:19' }, { id: 'f1', who: 'files', changes: [{ path: 'product-design/web/chat.js', kind: 'edit', added: 5, removed: 2 }] }, { id: 'skip', tool: 'set_view_state', text: '{}' }, { id: 'e1', who: 'error', text: 'Build failed' }] });
  assert.equal(tr.steps.length, 3); assert.equal(tr.steps[0].label, 'exec cargo test'); assert.equal(tr.steps[1].filePath, 'product-design/web/chat.js'); assert.equal(tr.steps[2].status, 'error');
  const tlHtml = renderPromptTimelineHtml({ timeline: { prompts: [{ id: 'p-1', at: 1_769_600_000_000, text: 'Fix tests', who: 'owner', tasks: [], trace_summary: { steps: 2, thinking: 1, has_trace: true } }] }, projectSlug: 'hive', expandedTraces: new Set(['p-1']), expandedSteps: new Set(['p-1:c1']), traceCache: new Map([['p-1', { loading: false, data: { thinking: tr.thinking, steps: tr.steps.slice(0, 2), subagents: [] } }]]), now: 1_769_600_060_000, esc });
  assert.ok(tlHtml.includes('<details class="v5-tl-think v5-thought-block"') && !tlHtml.includes('<details class="v5-tl-think v5-thought-block" open') && tlHtml.includes('Thought for 4s') && tlHtml.includes('v5-tl-steps-hd') && tlHtml.includes(summarizeStepGroup(tr.steps.slice(0, 2))) && tlHtml.includes('v5-ansi-red') && tlHtml.includes('timeline.rs&amp;project=hive#L19'));
  const appCss = fs.readFileSync(path.join(import.meta.dirname, 'app.css'), 'utf8');
  const v5Css = fs.readFileSync(path.join(import.meta.dirname, 'calm-rail-v5.css'), 'utf8');
  assert.ok(appCss.includes(':not(.v5-thought-block) > summary::before') && v5Css.includes('.v5-thought-block > summary::before { content:none; display:none; }') && v5Css.includes('::-webkit-details-marker'), 'Thought block must render strictly one chevron without duplicate ::before marker');
  const synHtml = renderPromptTimelineHtml({ timeline: { prompts: [] }, tasks: [{ id: 50, title: 'Migrate', quote: 'Please migrate schema', status: 'done', updated: 1_769_600_000_000 }], fallbackLogs: [{ id: 1, task_id: 50, who: 'command', text: 'cargo test\nok' }], now: 1_769_600_060_000, esc });
  assert.ok(synHtml.includes('Please migrate schema') && !synHtml.includes('No prompts in this session yet'));
  const folded = foldLogBlocks([{ id: 1, who: 'thinking', text: 'Plan A', at: 1000 }, { id: 2, who: 'thinking', text: 'Plan B', at: 4000 }], { steps: new Set(['tool']) });
  assert.ok(renderThoughtDisclosureHtml(folded[0], esc).includes('Thought for 3s'));
  assert.equal(deriveProjects({ now: 1_769_600_000_000, projects: [{ slug: 'hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10 }, { slug: 'hive-local', path: '/Users/you/hive/', has_folder: true }], tasks: [{ id: 1, agent_id: 10, project: 'hive', title: 'A', status: 'working', updated: 1000 }, { id: 2, agent_id: 10, project: 'hive-local', title: 'B', status: 'done', updated: 2000 }] }).length, 1);
  const tree = buildProjectFileTree([{ path: 'a/b/c/leaf.rs', rel_path: 'a/b/c/leaf.rs' }, { path: '/var/lib/hive/tmp.log', rel_path: '/var/lib/hive/tmp.log' }, { path: '/api/files/99-shot.png', rel_path: '/api/files/99-shot.png' }]);
  assert.equal(tree.dirs[0].name, 'a/b/c'); assert.equal(tree.fileCount, 1);
  assert.equal(extractSessionMentionedFiles([], [{ id: 's1', updated: 1000, summary: 'old.md' }, { id: 's2', updated: 5000, summary: '/api/files/99-shot.png' }])[0].path, '/api/files/99-shot.png');
  const prf = taskProof({ id: 7, agent_id: 42, status: 'working' }, [{ id: 42, tokens: 12500, runs: 3, last_ok: true }]);
  assert.ok(prf.line.includes('12.5k tok') && prf.help.includes('12,500'));
  const mcpSrc = fs.readFileSync(path.join(import.meta.dirname, 'mcp-tasks.html'), 'utf8');
  assert.ok(mcpSrc.includes('t?.depends_on_ids') && mcpSrc.includes('t?.blocked_by'));
  await withFakeDom(async ({ listeners, docListeners, clickAttr, getHtml }) => {
    const now = 1_769_600_000_000, apiCalls = []; let rejectAlpha;
    const st = { now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [], projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 }, { slug: 'alpha', name: 'Alpha', path: '/Users/you/alpha', has_folder: true, lead_agent_id: 20, lead_task_id: 2 }], tasks: [{ id: 1, agent_id: 10, project: 'hive', title: 'Web UI', status: 'working', updated: now }, { id: 2, agent_id: 20, project: 'alpha', title: 'Alpha', status: 'done', updated: now }] };
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: (url, body, method) => {
        apiCalls.push({ url, body, method });
        if (url === '/api/projects/alpha/files') return new Promise((_, rej) => { rejectAlpha = rej; });
        if (url === '/api/projects/hive/files') return Promise.resolve({ files: [{ path: 'product-design/web/chat.js', rel_path: 'product-design/web/chat.js', name: 'chat.js' }, { path: 'cloud/server/api/state.rs', rel_path: 'cloud/server/api/state.rs', name: 'state.rs' }] });
        if (url.startsWith('/api/file-preview')) return Promise.resolve({ path: 'product-design/web/chat.js', name: 'chat.js', kind: 'code', size: 1200, raw_url: '/api/file-preview?path=product-design%2Fweb%2Fchat.js&raw=1', content: 'l1\nl2\nl3\nl4\nl5' });
        if (url.includes('/terminal')) return Promise.resolve({ ok: true, stdout: '\x1b[32mPASS\x1b[0m product-design/web/chat.js:2', stderr: '', exit_code: 0, cwd: '/Users/you/hive' });
        return Promise.resolve({ ok: true, log: [], subagents: [] });
      },
      esc, byId: () => byId, getState: () => st, renderSessionLogs: () => '', renderSubagentLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('alpha'); ctl.openRightPanel('files'); ctl.openProject('hive'); ctl.openRightPanel('files');
    await new Promise(r => setTimeout(r, 10)); rejectAlpha(new Error('Alpha timed out')); await new Promise(r => setTimeout(r, 10));
    assert.ok(getHtml().includes('chat.js') && !getHtml().includes('Alpha timed out'), 'stale project A rejection must not leak into project B');
    ctl.openFile('product-design/web/chat.js#L2-L3'); await new Promise(r => setTimeout(r, 10));
    assert.ok(!apiCalls.find(c => c.url.startsWith('/api/file-preview')).url.includes('%23L2'));
    assert.ok(getHtml().includes('id="v5-code-line-2" data-v5-line="2" class="v5-code-line is-target"') && getHtml().includes('id="v5-code-line-3" data-v5-line="3" class="v5-code-line is-target"') && getHtml().includes('class="v5-fcrumbs"') && getHtml().includes('data-v5-crumb-dir="product-design/web"') && getHtml().includes('id="v5-file-line-form"') && getHtml().includes('data-v5-file-reveal="product-design/web/chat.js"') && getHtml().includes('>Open</a>'));
    for (const cb of listeners.get('submit') || []) await cb({ preventDefault() {}, target: { id: 'v5-file-line-form', querySelector: () => ({ value: ':5' }) } });
    assert.ok(getHtml().includes('id="v5-code-line-5" data-v5-line="5" class="v5-code-line is-target"'));
    await clickAttr({ v5CrumbDir: 'product-design/web' }); await new Promise(r => setTimeout(r, 10));
    assert.ok(getHtml().includes('value="product-design/web"'));
    for (const cb of docListeners.get('keydown') || []) cb({ metaKey: true, ctrlKey: false, altKey: false, shiftKey: false, key: 'p', preventDefault() {}, stopPropagation() {} });
    await new Promise(r => setTimeout(r, 10)); assert.ok(getHtml().includes('id="v5-qopen-inp"') && getHtml().includes('v5-ft-ico'));
    for (const cb of listeners.get('input') || []) cb({ target: { id: 'v5-qopen-inp', value: 'chat:4' } });
    assert.ok(getHtml().includes('Line 4'));
    for (const cb of listeners.get('keydown') || []) cb({ key: 'Enter', isComposing: false, preventDefault() {}, stopPropagation() {}, target: { id: 'v5-qopen-inp' } });
    await new Promise(r => setTimeout(r, 10));
    assert.ok(!getHtml().includes('id="v5-qopen-inp"') && getHtml().includes('id="v5-code-line-4" data-v5-line="4" class="v5-code-line is-target"'));
    const fakeEd = { id: 'v5-session-inp', value: 'check @state', selectionStart: 12, setSelectionRange() {}, closest: () => ({ dataset: {} }) };
    assert.equal(ctl.getMentionMenu().update(fakeEd)?.items[0]?.relPath, 'cloud/server/api/state.rs');
    assert.ok(ctl.getMentionMenu().renderMenuHtml().includes('v5-ft-ico'));
    assert.equal(ctl.getMentionMenu().pick(0)?.path, 'cloud/server/api/state.rs');
    for (const cb of listeners.get('submit') || []) await cb({ preventDefault() {}, target: { id: 'v5-session-composer', querySelector: () => ({ value: 'inspect' }) } });
    await new Promise(r => setTimeout(r, 10));
    assert.ok(apiCalls.find(c => c.url === '/api/tasks/1/message')?.body?.text?.includes('@cloud/server/api/state.rs'));
    ctl.addRightPanelTab({ kind: 'terminal' }); const tt = ctl.getRightPanelTabs().find(t => t.kind === 'terminal');
    for (const cb of listeners.get('submit') || []) await cb({ preventDefault() {}, target: { id: 'v5-term-form', dataset: { v5TermTab: tt.id }, querySelector: () => ({ value: 'npm test' }) } });
    await new Promise(r => setTimeout(r, 10));
    assert.ok(getHtml().includes('v5-ansi-green') && getHtml().includes('hive://file?path=product-design%2Fweb%2Fchat.js&amp;project=hive#L2'));
  });
});

test('Server contract alignment: typed string prompt IDs (req:/log:/task:/ext:), thinking_duration_ms & Files sidebar artifacts[]', async () => {
  await withFakeDom(async ({ clickAttr, getHtml }) => {
    const now = 1_769_600_000_000, apiUrls = [];
    const st = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      projects: [
        { slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 },
        { slug: 'other', name: 'Other', path: '/Users/you/other', has_folder: true, lead_agent_id: 20, lead_task_id: 2 },
      ],
      tasks: [
        { id: 1, agent_id: 10, project: 'hive', title: 'Render demo', outcome: 'Saved /var/lib/hive/files/zhuyinwen-demo-v3.7.mp4', status: 'done', updated: now - 5000 },
        { id: 2, agent_id: 20, project: 'other', title: 'Other work', status: 'done', updated: now - 1000 },
      ],
    };
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async url => {
        apiUrls.push(url);
        if (url === '/api/projects/hive/timeline') return {
          project: 'hive', has_more: false, next_before_at: 0,
          prompts: [
            { id: 'req:42', at: now - 60000, text: 'Ship typed IDs', who: 'owner', tasks: [], trace_summary: { steps: 1, subagents: 0, thinking: 1, thinking_duration_ms: 4800, has_trace: true } },
            { id: 'log:105', at: now - 30000, text: 'Follow-up log', who: 'owner', tasks: [], trace_summary: { steps: 0, subagents: 0, thinking: 1, thinking_duration_ms: 2100, has_trace: true } },
          ],
        };
        if (url.startsWith('/api/prompts/req%3A42/trace')) return { prompt_id: 'req:42', thinking: [{ at: now - 59000, text: 'Deep reasoning', duration_ms: 4800 }], steps: [], subagents: [] };
        if (url === '/api/projects/hive/files') return {
          ok: true, slug: 'hive', base_dir: '/Users/you/hive',
          files: [{ path: 'README.md', name: 'README.md', size: 120 }],
          artifacts: [
            { id: 0, name: 'zhuyinwen-demo-v3.7.mp4', path: '/api/files/zhuyinwen-demo-v3.7.mp4', url: '/api/files/zhuyinwen-demo-v3.7.mp4', ext: 'mp4', kind: 'video', size: 2048, modified: now, task_id: 1, task_title: 'Render demo', source: 'disk' },
            { id: 12, name: 'old-notes.md', path: '/api/files/12', url: '/api/files/12', ext: 'md', kind: 'doc', size: 512, modified: now - 10000, task_id: 1, task_title: 'Render demo', source: 'db' },
          ],
        };
        if (url === '/api/projects/other/files') return { ok: true, slug: 'other', base_dir: '/Users/you/other', files: [{ path: 'other.rs', name: 'other.rs' }], artifacts: [] };
        if (url.startsWith('/api/file-preview')) return { path: '/api/files/zhuyinwen-demo-v3.7.mp4', name: 'zhuyinwen-demo-v3.7.mp4', kind: 'video', size: 2048, raw_url: '/api/files/zhuyinwen-demo-v3.7.mp4' };
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderSubagentLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 15));
    assert.ok(getHtml().includes('data-v5-prompt-id="req:42"') && getHtml().includes('data-v5-prompt-id="log:105"') && getHtml().includes('Thought for 5s') && getHtml().includes('Thought for 2s'));
    await clickAttr({ v5TraceToggle: 'req:42' });
    await new Promise(r => setTimeout(r, 15));
    assert.ok(apiUrls.some(u => u.startsWith('/api/prompts/req%3A42/trace')) && getHtml().includes('Deep reasoning') && getHtml().includes('Thought for 5s'));

    ctl.openRightPanel('files');
    await new Promise(r => setTimeout(r, 15));
    const h = getHtml();
    assert.ok(h.includes('zhuyinwen-demo-v3.7.mp4') && h.includes('data-v5-open-file="/api/files/zhuyinwen-demo-v3.7.mp4"') && h.includes('old-notes.md') && h.includes('data-v5-open-file="/api/files/12"'));
    assert.ok(h.indexOf('zhuyinwen-demo-v3.7.mp4') < h.indexOf('old-notes.md'), 'artifacts must sort newest-first');
    assert.ok(!h.includes('/var/lib/hive/files/zhuyinwen-demo-v3.7.mp4'), 'disk /api/files artifact must dedup raw /var/lib/hive mention by basename');
    await clickAttr({ v5OpenFile: '/api/files/zhuyinwen-demo-v3.7.mp4' });
    await new Promise(r => setTimeout(r, 15));
    assert.ok(apiUrls.some(u => u.includes('/api/file-preview') && u.includes(encodeURIComponent('/api/files/zhuyinwen-demo-v3.7.mp4'))));
    ctl.openProject('other'); ctl.openRightPanel('files');
    await new Promise(r => setTimeout(r, 15));
    assert.ok(getHtml().includes('other.rs') && !getHtml().includes('zhuyinwen-demo-v3.7.mp4'), 'switching projects must clear previous project artifacts');
  });
});
