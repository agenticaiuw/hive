import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
  deriveProjects, deriveProjectLead, renderCalmRailShellHtml, createCalmRailV5Controller,
  createDynamicTabsState, renderDynamicRpTabBarHtml, scopeStorageKey, defaultRpTabs,
  activeBackingSubagent, waitingBlockerLabel, filterVisibleSessionTasks, isTaskInProgress, countTaskFilterBuckets, fileTypeIconSvg, groupFollowUpThreads, formatTaskDurationCompact,
  renderPromptTimelineHtml, normalizePromptTrace, buildProjectFileTree, extractSessionMentionedFiles, renderThoughtDisclosureHtml, renderRightPanelHtml, sanitizeSubagentText, sanitizeSubagentLogRows,
  isTouchMobileDevice, syncVisualViewport, bindVisualViewport, uploadAttachmentWithProgress, prefetchTaskOutcomes, renderUnreadStepperHtml,
} from './calm-rail-v5.js';
import { dedupeTraceSubagents } from './calm-rail-v5-timeline.js';
import { collectPrefetchTaskIds, adjacentPrefetchIds, patchTimelineListInPlace, createOlderDoneController, decorateOlderDoneHtml } from './calm-rail-v5-tabs.js';
import { devicesPageHtml, taskOutcomeWorkspaceHtml, stepRowHtml, formatHonestTiming } from './panels.js';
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
  assert.ok(subBar.includes('data-v5-atfilt="prompts"') && subBar.includes('data-v5-atfilt="done"') && subBar.includes('>Cloud<') && subBar.includes('data-v5-runtime-menu="1"') && subBar.includes('data-v5-rp-toggle="1"') && !subBar.includes('v5-hdr-title') && !html.includes('v5-grp-hd'));
  assert.ok(!subBar.includes('>Running in Cloud<') && !subBar.includes('v5-rt-badge') && !subBar.includes('Panel ('), 'minimal header omits heavy runtime pill & Panel (N) pill');
  // Core left sidebar has ONLY Home, Add-ons, Projects | Sessions, and Settings in footer (Knowledge moved into Settings) — ZERO Chat, Work, Objects!
  assert.ok(rail.includes('data-v5-route="home"') && rail.includes('data-v5-route="addons"') && rail.includes('data-v5-railtab="projects"') && rail.includes('data-v5-railtab="sessions"') && !rail.includes('data-v5-route="view"') && !rail.includes('>Knowledge<') && rail.includes('data-v5-settings="1"') && renderCalmRailShellHtml({ state: st, ui: { route: 'home', settingsOpen: true, settingsTab: 'knowledge' }, projects: derived, views: [{ id: 'notes', label: 'Knowledge Base', kinds: ['note'], items: [{ id: 1, kind: 'note', title: 'Token spec', updated: now }] }], market: [], esc }).includes('Token spec'));
  assert.ok(!rail.includes('data-v5-route="chat"') && !rail.includes('data-v5-route="work"') && !rail.includes('data-v5-route="objects"') && !rail.includes('>Chat<') && !rail.includes('>Work<') && !rail.includes('>Objects<'), 'unrequested Chat, Work, and Objects must NOT render in left sidebar');
  assert.ok(!rail.includes('Always-On') && !rail.includes('Projects (') && rail.includes('v5-rail-loc'));
  // Standalone Logs tab/button removed from project/session filter bar
  assert.ok(!html.includes('data-v5-atab-sess="logs"') && !html.includes('>Logs<'), 'standalone Logs button must be removed from project/session filter bar');
  assert.ok(!html.includes('data-v5-task-menu=') && !html.includes('data-v5-toggle-read=') && !html.includes('v5-row-hover-acts'), 'Done row omits hover buttons and ••• menu (right-click context menu only)');

  const webDir = import.meta.dirname;
  assert.ok(!fs.existsSync(path.join(webDir, 'calm-rail-v5-modes.js')) && !fs.existsSync(path.join(webDir, 'calm-rail-v5-lenses.js')), 'unrequested modes.js and lenses.js files must be deleted');
  const idxSrc = fs.readFileSync(path.join(webDir, 'index.html'), 'utf8');
  assert.ok(!idxSrc.includes("add('View','Always-On'") && !idxSrc.includes('openAlwaysOnRoute'), 'Always-On must be purged from Cmd+K and index.html');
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
    assert.ok(getHtml().includes('Open File') && getHtml().includes('Terminal') && getHtml().includes('Browser') && !getHtml().includes('Review Changes') && !getHtml().includes('data-v5-launcher-act="subagents"') && getHtml().includes('>Subagents<') && getHtml().includes('Helper'));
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

  // 2. Honest Task Detail for waiting_on delegated subagent (even with stale 1h parent updated, timing_paused, and decorateTaskWorkspaceHtml) + fileTypeIconSvg on activity steps
  const staleCk = { ...ckTarget, updated: now - 3_600_000, active_ms: 174_856, human_wait_ms: 13_698, timing_paused: true, depends_on_ids: [201] };
  const agoFmt = (n, ts) => (n - ts) >= 3_600_000 ? '1h' : ((n - ts) <= 60_000 ? 'now' : '5m');
  const wsLive = decorateTaskWorkspaceHtml(taskOutcomeWorkspaceHtml({
    inspected: staleCk,
    det: { outcome: '', updated: now - 3_600_000, active_ms: 260_000, timing_paused: false, active_subagent: { id: 'agent-20', task_id: 201, name: 'Web Builder', status: 'working', activity: 'Writing timeline.js', model: 'Gemini', updated: now - 15_000 }, steps: [{ id: 1, at: now - 15_000, who: 'files', source: 'subagent', subagent_name: 'Web Builder', text: JSON.stringify({ path: 'product-design/web/calm-rail-v5-timeline.js', kind: 'edit', added: 20, removed: 2 }) }] },
    pTasks: st.tasks, subagents: ctx.subagents, hasCanvas: false, kept: false, now, ago: agoFmt, stepInfo: () => ({ kind: 'edit', label: 'edit product-design/web/calm-rail-v5-timeline.js', added: 20, removed: 2 }), esc,
  }), staleCk, st.tasks, esc);
  assert.ok(wsLive.includes('In progress') && !wsLive.includes('Up next') && !wsLive.includes('Waiting on you'), 'delegated running task must show In progress');
  assert.ok(wsLive.includes('>now<') && !wsLive.includes('>1h<'), 'delegated running task header must use fresh subagent timestamp, never stale 1h parent updated');
  assert.ok(wsLive.includes('<details class="task-drawer" open>') && wsLive.includes('Web Builder') && wsLive.includes('Writing timeline.js') && wsLive.includes('data-v5-open-sub="agent-20"') && !wsLive.includes('>Inspect</button>'));
  assert.ok(wsLive.includes('v5-ft-ico') && wsLive.includes('data-v5-open-file="product-design/web/calm-rail-v5-timeline.js"'));
  assert.equal(waitingBlockerLabel({ id: 999, status: 'waiting_on', depends_on_ids: [888] }, { allTasks: [] }), 'Waiting on prerequisite', 'dependency fallback must not leak raw #id');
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
            { id: 'p-2', at: now - 60_000, text: 'Synced tokens', who: 'handoff', sender_name: 'demo-font', sender_project: 'demo-font', sender_task_id: 0, attachments: [], tasks: [], trace_summary: { steps: 0, subagents: 0, thinking: 0, has_trace: false } },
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
    assert.ok(getHtml().includes('data-v5-atfilt="prompts"') && getHtml().includes('Ship Wave-2 prompt timeline') && getHtml().includes('Message from') && getHtml().includes('demo-font') && getHtml().includes('Live trace (2 steps, 1 subagent running)') && !getHtml().includes('·'));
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
  // 1. Title & aligned actions inside .task-ws-head row, zero pill status chips, H1 title before single metadata row
  assert.ok(wsHtml.includes('class="task-ws-head"') && wsHtml.includes('<h1 class="task-ws-title">Ship final release</h1>') && !wsHtml.includes('class="pill'), 'title and aligned actions live in .task-ws-head with zero status pills');
  assert.ok(wsHtml.indexOf('<h1 class="task-ws-title">') < wsHtml.indexOf('class="task-ws-meta"'), 'single metadata row must render right under H1 title');
  assert.ok(wsHtml.includes('Up next') && wsHtml.includes('1m') && wsHtml.includes('class="task-ws-ghost"') && wsHtml.includes('<span>Listen</span>') && wsHtml.includes('>Mark done</button>'));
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

test('Trace ANSI+file:line, Thought for Ns, breadcrumbs/:line/Reveal, Cmd+P, @ mentions, stale-fetch guard & path dedup', async () => {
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
          files: [{ path: 'README.md', name: 'README.md', size: 120, git_status: 'modified', added: 5, removed: 2 }, { path: 'src/index.js', name: 'index.js', size: 320 }],
          artifacts: [
            { id: 0, name: 'demo-v3.7.mp4', path: '/api/files/demo-v3.7.mp4', url: '/api/files/demo-v3.7.mp4', ext: 'mp4', kind: 'video', size: 2048, modified: now, task_id: 1, task_title: 'Render demo', source: 'disk' },
          ],
        };
        if (url === '/api/projects/other/files') return { ok: true, slug: 'other', base_dir: '/Users/you/other', files: [{ path: 'other.rs', name: 'other.rs' }], artifacts: [] };
        if (url.startsWith('/api/file-preview')) return { path: 'README.md', name: 'README.md', kind: 'markdown', content: '# Hi\n', size: 5 };
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderSubagentLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 15));
    assert.ok(getHtml().includes('data-v5-prompt-id="req:42"') && getHtml().includes('data-v5-prompt-id="log:105"') && getHtml().includes('Thought for 5s') && getHtml().includes('Thought for 2s') && !getHtml().includes('v5-tl-who') && !getHtml().includes('>You<'));
    await clickAttr({ v5TraceToggle: 'req:42' });
    await new Promise(r => setTimeout(r, 15));
    assert.ok(apiUrls.some(u => u.startsWith('/api/prompts/req%3A42/trace')) && getHtml().includes('Deep reasoning') && getHtml().includes('Thought for 5s'));

    ctl.openRightPanel('files');
    await new Promise(r => setTimeout(r, 15));
    const h = getHtml();
    assert.ok(h.includes('Changed since last commit') && h.includes('README.md') && h.includes('+5') && h.includes('-2') && !h.includes('demo-v3.7.mp4') && !h.includes('Artifacts'));
    await clickAttr({ v5OpenFile: 'README.md' });
    await new Promise(r => setTimeout(r, 15));
    assert.ok(apiUrls.some(u => u.includes('/api/file-preview') && u.includes('working_tree=1') && u.includes('README.md')));
    ctl.openProject('other'); ctl.openRightPanel('files');
    await new Promise(r => setTimeout(r, 15));
    assert.ok(getHtml().includes('other.rs') && !getHtml().includes('README.md'), 'switching projects must clear previous project files');
  });
});

test('Live Web v2 UX: sticky filter bar, sidebar Mac/Cloud icons, flat pure task-centric timeline (zero Lead replies, zero step left borders), follow-up link, image lightbox & 0ms send', async () => {
  const now = 1_769_700_000_000, webDir = import.meta.dirname;
  const v5Css = fs.readFileSync(path.join(webDir, 'calm-rail-v5.css'), 'utf8');
  const appCss = fs.readFileSync(path.join(webDir, 'app.css'), 'utf8');
  assert.ok(!v5Css.includes('.v5-tl-group.is-cross') && !v5Css.includes('.v5-tl-head.is-cross'));
  assert.match(v5Css, /\.v5-thought-block\s*\{\s*border:0;\s*border-radius:0;\s*background:transparent;/);
  assert.match(v5Css, /\.v5-tl-think\s*\{\s*border:0;\s*border-radius:0;\s*background:transparent;/);
  assert.match(v5Css, /\.v5-thought-body\s*\{[^}]*border-left:0;[^}]*background:transparent;/);
  assert.match(v5Css, /\.v5-tl-think-body\s*\{[^}]*border-left:0;[^}]*background:transparent;/);
  assert.match(v5Css, /\.v5-tl-step-out\s*\{[^}]*border:0;\s*background:transparent;/);
  assert.ok(!v5Css.includes('.v5-tl-replies') && !v5Css.includes('.v5-tl-reply'));
  assert.ok(!/\.step-(?:box|detail)\b[^{]*\{[^}]*border-left\s*:\s*[1-9]/i.test(appCss));
  for (const f of ['calm-rail-v5-timeline.js', 'calm-rail-v5-right-panel.js', 'calm-rail-v5.js', 'calm-rail-v5.css']) {
    const s = fs.readFileSync(path.join(webDir, f), 'utf8');
    assert.ok(!s.includes('·') && !/#(?:f7df1e|eab308|facc15|ffd700|ffeb3b)/i.test(s), `${f} clean`);
  }
  const st = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [{ name: 'Cloud VM', kind: 'vm', seen: now - 500, online: true }],
    projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, default_nodes: ['vm'], lead_agent_id: 10, lead_task_id: 1, unread_done_count: 2 }],
    tasks: [
      { id: 1, agent_id: 10, project: 'hive', title: 'Ship flat timeline', status: 'done', mode: 'checklist', device: 'Cloud VM', updated: now - 5000, reviewed_at: 0 },
      { id: 2, agent_id: 10, project: 'hive', title: 'Verify 0ms send', status: 'done', mode: 'checklist', device: 'Cloud VM', updated: now - 3000, reviewed_at: 0 },
      { id: 3, agent_id: 20, project: '', title: 'Local Mac', session_title: 'Local Mac', status: 'working', mode: 'direct', device: 'This Mac', execution_target: 'mac', updated: now - 1000 },
    ],
  };
  const projShell = renderCalmRailShellHtml({ state: st, ui: { route: 'agent', projectSlug: 'hive', railTab: 'projects' }, projects: deriveProjects(st), views: [], market: [], esc });
  const subBar = projShell.slice(projShell.indexOf('class="v5-sub-bar"'), projShell.indexOf('class="v5-agent-wrap"'));
  assert.ok(subBar.includes('data-v5-atfilt="prompts"') && subBar.includes('data-v5-mark-all-read="1"') && subBar.includes('data-v5-runtime-menu="1"') && subBar.includes('data-v5-rp-toggle="1"') && !subBar.includes('v5-hdr-title') && !projShell.includes('v5-grp-hd'));
  assert.ok(projShell.slice(projShell.indexOf('id="v5-rail"'), projShell.indexOf('</aside>')).includes('v5-rail-loc'));
  const sessShell = renderCalmRailShellHtml({ state: st, ui: { route: 'home', railTab: 'sessions' }, projects: deriveProjects(st), views: [], market: [], esc });
  assert.ok(sessShell.slice(sessShell.indexOf('id="v5-rail"'), sessShell.indexOf('</aside>')).includes('v5-rail-loc'));

  const tlHtml = renderPromptTimelineHtml({
    timeline: { prompts: [
      { id: 'p-1', at: now - 60_000, who: 'owner', text: '> Follow up on “Ship flat timeline”\n\nCheck preview.\n\n[Image 1: shot.png]\nAttachment: /var/lib/hive/files/501-shot.png\nAttachment: /repo/notes.txt', attachments: [{ name: 'b.png', url: 'blob:http://localhost/abc', is_image: true }], tasks: [], replies: [{ id: 'r1', at: now - 30_000, text: 'Looks **great**!\n\n![After](/var/lib/hive/files/502-after.png)' }], trace_summary: { has_trace: false } },
      { id: 'p-2', at: now - 20_000, who: 'handoff', sender_name: '', sender_project: 'demo-font', sender_task_id: 0, text: 'Fonts updated.', tasks: [], trace_summary: { has_trace: false } },
      { id: 'p-3', at: now - 10_000, who: 'handoff', sender_name: '', sender_project: '', sender_task_id: 0, text: 'Check done.', tasks: [], trace_summary: { has_trace: false } },
    ] },
    allTasks: st.tasks, projectSlug: 'hive', now, renderMd: (md, e) => `<p>${e(md).replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')}</p>`, esc,
  });
  assert.ok(tlHtml.includes('class="v5-task-assoc-chip" data-task-assoc="1" data-v5-task="1"') && tlHtml.includes('Ship flat timeline') && !tlHtml.includes('v5-tl-img-btn') && !tlHtml.includes('Attachment: /var/lib/hive') && !tlHtml.includes('[Image 1:'));
  assert.ok(tlHtml.includes('class="attachment attachment-img" data-v5-tl-img="/api/files/501"') && tlHtml.includes('>Image 1</button>') && tlHtml.includes('data-v5-tl-img="blob:http://localhost/abc"') && tlHtml.includes('>Image 2</button>') && tlHtml.includes('data-v5-open-file="/repo/notes.txt"'));
  assert.ok(!tlHtml.includes('v5-tl-replies') && !tlHtml.includes('v5-tl-reply') && !tlHtml.includes('>Lead<') && !tlHtml.includes('Looks') && !tlHtml.includes('502-after.png'), 'pure task-centric timeline must omit Lead prose replies');
  assert.ok(tlHtml.includes('demo-font Lead') && tlHtml.includes('Lead Agent') && !tlHtml.includes('>Agent</button>'));

  await withFakeDom(async ({ listeners, clickAttr, getHtml }) => {
    const lbCalls = [], fakeScroll = { scrollTop: 0, scrollHeight: 900 };
    let resolveMsg = null, rejectMsg = null, tlCalls = 0;
    globalThis.document.getElementById('v5-root').querySelector = sel => (sel === '.v5-agent-scroll' ? fakeScroll : null);
    const ctl = createCalmRailV5Controller({
      api: (url, _b, method) => {
        if (url === '/api/projects/hive/timeline') return Promise.resolve({ project: 'hive', has_more: false, next_before_at: 0, prompts: ++tlCalls === 1 ? [] : [{ id: 'srv-99', at: Date.now(), text: 'Instant prompt', who: 'owner', tasks: [], replies: [], trace_summary: { has_trace: false } }] });
        if (method === 'POST' && url.endsWith('/message')) return new Promise((res, rej) => { resolveMsg = res; rejectMsg = rej; });
        return Promise.resolve({ ok: true, log: [], subagents: [] });
      },
      esc, byId: () => new Map(st.tasks.map(t => [t.id, t])), getState: () => st,
      openLightbox: (src, name) => lbCalls.push({ src, name }), renderMd: (md, e) => `<p>${e(md)}</p>`,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 10));
    await clickAttr({ v5TlImg: '/api/files/501-shot.png', v5TlImgName: '501-shot.png' });
    assert.deepEqual(lbCalls, [{ src: '/api/files/501-shot.png', name: '501-shot.png' }]);
    const mkForm = txt => { const ed = { isContentEditable: true, getAttribute: k => (k === 'contenteditable' ? 'true' : null), setAttribute() {}, innerHTML: txt, childNodes: [{ nodeType: 3, nodeValue: txt }], querySelectorAll: () => [] }; return { id: 'v5-session-composer', querySelector: s => (s === '.v5-comp-editor' ? ed : null), querySelectorAll: s => (s === '.v5-comp-editor' ? [ed] : []) }; };
    const p1 = (async () => { for (const fn of listeners.get('submit') || []) await fn({ preventDefault() {}, target: mkForm('Instant prompt') }); })();
    assert.ok(getHtml().includes('Instant prompt') && getHtml().includes('Sending…') && getHtml().includes('is-optimistic') && fakeScroll.scrollTop === 900);
    resolveMsg({ ok: true }); await p1; await new Promise(r => setTimeout(r, 15));
    assert.ok(getHtml().includes('data-v5-prompt-id="srv-99"') && !getHtml().includes('Sending…'));
    const p2 = (async () => { for (const fn of listeners.get('submit') || []) await fn({ preventDefault() {}, target: mkForm('Failing prompt') }); })();
    assert.ok(getHtml().includes('Failing prompt') && getHtml().includes('Sending…'));
    rejectMsg(new Error('Network down')); await p2;
    assert.ok(!getHtml().includes('Sending…') && getHtml().includes('Queued offline — will retry') && getHtml().includes('data-v5-outbox-drop') && getHtml().includes('Failing prompt'));
    await clickAttr({ v5OutboxDrop: getHtml().match(/data-v5-outbox-drop="([^"]+)"/)[1] });
    const p3 = (async () => { for (const fn of listeners.get('submit') || []) await fn({ preventDefault() {}, target: mkForm('Invalid prompt') }); })();
    rejectMsg(Object.assign(new Error('400 Bad Request'), { status: 400 })); await p3; assert.ok(!getHtml().includes('Queued offline') && !getHtml().slice(0, getHtml().indexOf('v5-composer-dock')).includes('Invalid prompt') && getHtml().includes('Invalid prompt'));
  });
});

test('Prompt Timeline always opens scrolled to latest on open, project/tab switch & new prompt, while preserving scroll on beforeAt > 0 and manual scroll-up', async () => {
  await withFakeDom(async ({ clickAttr, getHtml }) => {
    const now = 1_769_800_000_000, fakeScroll = { scrollTop: 0, scrollHeight: 1200, clientHeight: 400 };
    let hivePolls = 0;
    const st = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      projects: [
        { slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 },
        { slug: 'alpha', name: 'Alpha', path: '/Users/you/alpha', has_folder: true, lead_agent_id: 20, lead_task_id: 2 },
      ],
      tasks: [
        { id: 1, agent_id: 10, project: 'hive', title: 'Hive task', status: 'done', mode: 'checklist', updated: now - 1000 },
        { id: 2, agent_id: 20, project: 'alpha', title: 'Alpha task', status: 'done', mode: 'checklist', updated: now - 500 },
      ],
    };
    globalThis.document.getElementById('v5-root').querySelector = sel => (sel === '.v5-agent-scroll' ? fakeScroll : null);
    const ctl = createCalmRailV5Controller({
      api: async url => {
        if (url === '/api/projects/hive/timeline') {
          hivePolls += 1;
          const prompts = [{ id: 'p-10', at: now - 5000, text: 'Latest 10', who: 'owner', tasks: [], trace_summary: { has_trace: false } }];
          if (hivePolls >= 2) prompts.push({ id: 'p-11', at: now - 2000, text: 'Arrived 11', who: 'owner', tasks: [], trace_summary: { has_trace: false } });
          if (hivePolls >= 3) prompts.push({ id: 'p-12', at: now - 1000, text: 'Arrived 12', who: 'owner', tasks: [], trace_summary: { has_trace: false } });
          return { project: 'hive', has_more: true, next_before_at: now - 10000, prompts };
        }
        if (url.startsWith('/api/projects/hive/timeline?before_at=')) {
          return { project: 'hive', has_more: false, next_before_at: 0, prompts: [{ id: 'p-1', at: now - 50000, text: 'Older 1', who: 'owner', tasks: [], trace_summary: { has_trace: false } }] };
        }
        if (url === '/api/projects/alpha/timeline') {
          return { project: 'alpha', has_more: false, next_before_at: 0, prompts: [{ id: 'a-1', at: now - 3000, text: 'Alpha prompt', who: 'owner', tasks: [], trace_summary: { has_trace: false } }] };
        }
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => new Map(st.tasks.map(t => [t.id, t])), getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });

    // 1. Initial open of Prompts tab scrolls to latest (bottom)
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 10));
    assert.equal(fakeScroll.scrollTop, 1200, 'initial open of Prompts tab must scroll to bottom');

    // 2. New prompt arrival when near bottom snaps to new scrollHeight
    fakeScroll.scrollHeight = 1450;
    fakeScroll.scrollTop = 1000; // dist = 1450 - 1000 - 400 = 50 <= 160
    ctl.sync();
    await new Promise(r => setTimeout(r, 10));
    assert.equal(fakeScroll.scrollTop, 1450, 'new prompt arrival while near bottom must scroll to latest');

    // 3. Manual scroll-up prevents snapping when new prompt arrives AND when loading older prompts (beforeAt > 0)
    fakeScroll.scrollTop = 120; // dist = 1450 - 120 - 400 = 930 > 160
    ctl.sync();
    await new Promise(r => setTimeout(r, 10));
    assert.equal(fakeScroll.scrollTop, 120, 'new prompt arrival while scrolled up must NOT yank user to bottom');
    await clickAttr({ v5TlMore: '1' });
    await new Promise(r => setTimeout(r, 10));
    assert.ok(getHtml().includes('Older 1') && fakeScroll.scrollTop === 120, 'beforeAt > 0 older prompt fetch must NOT snap to bottom');

    // 4. Switching to Done tab and back to Prompts snaps to bottom
    await clickAttr({ v5Atfilt: 'done' });
    fakeScroll.scrollTop = 0;
    await clickAttr({ v5Atfilt: 'prompts' });
    assert.equal(fakeScroll.scrollTop, 1450, 'switching back to Prompts tab must scroll to latest');

    // 5. Switching projects scrolls the new project timeline to bottom
    fakeScroll.scrollTop = 0;
    fakeScroll.scrollHeight = 980;
    ctl.openProject('alpha');
    await new Promise(r => setTimeout(r, 10));
    assert.ok(getHtml().includes('Alpha prompt') && fakeScroll.scrollTop === 980, 'switching projects must scroll timeline to latest');
  });
});

test('Right Side Panel New Tab combines Subagents section (working only + View more, no duplicate top launcher row)', async () => {
  await withFakeDom(async ({ clickAttr, getHtml }) => {
    const now = 1_769_850_000_000;
    const st = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 }],
      tasks: [{ id: 1, agent_id: 10, project: 'hive', title: 'Main', status: 'working', updated: now }],
    };
    const subs = [
      { id: 's-run', task_id: 11, name: 'Active Auditor', status: 'working', activity: 'Scanning DOM' },
      { id: 's-done', task_id: 12, name: 'Finished Helper', status: 'done', summary: 'All done' },
      { id: 's-wait', task_id: 13, name: 'Paused Helper', status: 'needs', human_required: true },
    ];
    const ctl = createCalmRailV5Controller({
      api: async () => ({ ok: true, log: [], subagents: subs }),
      esc, byId: () => new Map(st.tasks.map(t => [t.id, t])), getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 10));
    ctl.openRightPanel();
    const h = getHtml();
    const launchList = h.slice(h.indexOf('class="v5-rp-launch-list"'), h.indexOf('class="v5-rp-sec-hd"'));
    assert.ok(launchList.includes('Open File') && launchList.includes('Terminal') && launchList.includes('Browser') && !launchList.includes('Review Changes') && !launchList.includes('Subagents'), 'top launcher list must omit Review Changes and not repeat Subagents row');
    const secIdx = h.indexOf('class="v5-rp-sec-hd"'), subSec = h.slice(secIdx, h.indexOf('</aside>', secIdx));
    assert.ok(subSec.includes('>Subagents<') && subSec.includes('>1<') && subSec.includes('Active Auditor') && !subSec.includes('Finished Helper') && !subSec.includes('Paused Helper'));
    assert.ok(subSec.includes('data-v5-rp-launch="subagents"') && subSec.includes('View more (2)'));
    await clickAttr({ v5RpLaunch: 'subagents', v5LauncherTab: 'empty:1' });
    assert.ok(ctl.getRightPanelTabs().some(t => t.kind === 'subagents') && getHtml().includes('Finished Helper') && getHtml().includes('Paused Helper'));
  });
});

test('Web fixes: step diff stats & click-to-diff, SVG language logos, clamped Lead replies, 1:1 In-progress parity & task row clickability', async () => {
  const now = 1_769_900_000_000;
  // 1. Multi-path SVG programming language logos (zero monogram text pills, zero banned yellow)
  const logoChecks = [
    ['app.py', '#3776AB', '#E88B25'],
    ['lib.rs', '#DE6B35', ''],
    ['App.swift', '#F05138', ''],
    ['mod.ts', '#3178C6', ''],
    ['ui.js', '#D97706', ''],
    ['Page.svelte', '#FF3E00', ''],
    ['srv.go', '#00ADD8', ''],
    ['Gem.rb', '#CC342D', ''],
    ['Dockerfile', '#2496ED', ''],
  ];
  for (const [fn, c1, c2] of logoChecks) {
    const svg = fileTypeIconSvg(fn);
    assert.ok(svg.includes('<svg class="v5-ft-ico"') && svg.includes(c1) && (!c2 || svg.includes(c2)) && !svg.includes('<text'), `${fn} must render vector brand SVG`);
  }
  const tabBar = renderDynamicRpTabBarHtml({ tabs: [{ id: 'file:app.py', kind: 'file', path: 'src/app.py', title: 'app.py', closable: true }], activeTabId: 'file:app.py', esc }).html;
  assert.ok(tabBar.includes('v5-ft-ico') && tabBar.includes('#3776AB'), 'file tab strip must include vector language SVG');

  // 2. Strict 1:1 In progress parity across shared subagent targets/deps
  const ck1 = { id: 101, agent_id: 10, project: 'hive', title: 'First task', mode: 'checklist', status: 'waiting_on', depends_on_ids: [201], updated: now - 200 };
  const ck2 = { id: 102, agent_id: 10, project: 'hive', title: 'Second task', mode: 'checklist', status: 'waiting_on', depends_on_ids: [201], updated: now - 100 };
  const subW = { id: 201, agent_id: 20, project: 'hive', parent_task_id: 10, is_subagent: true, mode: 'subagent', status: 'working', title: 'Single Worker', target_task_ids: [101, 102], updated: now - 50 };
  const ctx = { allTasks: [ck1, ck2, subW], projects: [{ slug: 'hive', name: 'Hive', has_folder: true }], subagents: [{ id: 'agent-20', task_id: 201, name: 'Single Worker', status: 'working', target_task_ids: [101, 102] }] };
  assert.equal(isTaskInProgress(ck1, ctx), true);
  assert.equal(isTaskInProgress(ck2, ctx), false, '1 running subagent must never mark >1 task In progress simultaneously');
  assert.deepEqual(countTaskFilterBuckets([ck1, ck2], ctx), { notStarted: 1, inProgress: 1, unread: 0, done: 0 });
  const w11 = Array.from({ length: 11 }, (_, i) => ({ id: 5000 + i, agent_id: 50, project: 'hive', mode: 'checklist', status: 'working', title: `Ck ${i}`, updated: now - i * 100 }));
  assert.deepEqual(countTaskFilterBuckets(w11, { allTasks: w11, subagents: Array.from({ length: 4 }, (_, i) => ({ id: `sub-${i}`, task_id: 6000 + i, status: 'working' })), projects: [{ slug: 'hive', has_folder: true }] }), { notStarted: 7, inProgress: 4, unread: 0, done: 0 });
  assert.deepEqual([countTaskFilterBuckets(w11, { allTasks: w11, subagents: [], projects: [{ slug: 'hive', has_folder: true }] }).inProgress, dedupeTraceSubagents([{ id: 'toolu_1', name: 'Auditor', status: 'working' }, { id: 'task-701', task_id: 701, name: 'Auditor', status: 'done', updated: now }])[0].status], [1, 'done']);

  // 3. Click-to-diff from Timeline + Task Detail .v5-step-file-btn, Lead reply 3-line clamp & full task-row clickability
  const longReply = 'Line one summary.\nLine two details.\nLine three notes.\nLine four extra context.\n' + 'verbose '.repeat(30);
  const tr = normalizePromptTrace({ steps: [{ id: 's-edit', tool: 'edit', path: 'src/app.py', diff: '@@ -1,2 +1,3 @@\n-old()\n+new()\n+more()' }] });
  assert.equal(tr.steps[0].added, 2);
  assert.equal(tr.steps[0].removed, 1);

  await withFakeDom(async ({ clickAttr, listeners, getHtml }) => {
    const apiUrls = [], st = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 101 }],
      tasks: [ck1, ck2, { id: 103, agent_id: 10, project: 'hive', title: 'Done task', mode: 'checklist', status: 'done', updated: now - 300 }],
    };
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async url => {
        apiUrls.push(url);
        if (url === '/api/projects/hive/timeline') return { project: 'hive', has_more: false, next_before_at: 0, prompts: [{ id: 'p-1', at: now - 1000, who: 'owner', text: 'Owner priority prompt', tasks: [{ id: 101, title: 'First task', status: 'waiting_on' }], replies: [{ id: 'rep-1', at: now - 500, text: longReply }, { id: 'rep-2', at: now - 200, text: 'Short ok.' }], trace_summary: { steps: 1, has_trace: true } }] };
        if (url.startsWith('/api/prompts/p-1/trace')) return { steps: [{ id: 's-edit', tool: 'edit', path: 'src/app.py', diff: '@@ -1,2 +1,3 @@\n-old()\n+new()\n+more()' }, { id: 's-cmd', tool: 'shell', label: 'npm test', status: 'done', output: '8 passed' }] };
        if (url.startsWith('/api/projects/hive/file?') && url.includes('diff=1')) throw new Error('404');
        if (url.startsWith('/api/projects/hive/diff?')) return { diff: '@@ -5 +5 @@\n-a\n+b' };
        if (url.startsWith('/api/file-preview?')) return { path: 'src/app.py', name: 'app.py', kind: 'code', content: 'new()\nmore()\nprint("ok")\n', size: 26 };
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '<button type="button" class="v5-step-file-btn" data-v5-open-file="src/mod.ts" data-v5-keep-overlay="1">Edited src/mod.ts</button>',
      renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 15));
    // Pure task-centric Prompt Timeline: zero Lead prose replies rendered even if present in payload
    assert.ok(!getHtml().includes('v5-tl-replies') && !getHtml().includes('v5-tl-reply') && !getHtml().includes('Line one summary.') && !getHtml().includes('Short ok.'));
    // Expand trace & verify inline diff stats, zero completed checkmarks, zero Output button (whole step row toggles output), and unified full-file Cursor-style Inline Diff view
    await clickAttr({ v5TraceToggle: 'p-1' });
    await new Promise(r => setTimeout(r, 15));
    assert.ok(getHtml().includes('v5-diff-stat-add">+2') && getHtml().includes('v5-diff-stat-del">-1') && getHtml().includes('data-v5-open-diff="src/app.py"'));
    assert.ok(!getHtml().includes('>Output<') && !getHtml().includes('polyline points="20 6 9 17 4 12"') && getHtml().includes('v5-tl-step-hit') && getHtml().includes('data-v5-step-toggle="p-1:s-cmd"'));
    await clickAttr({ v5StepToggle: 'p-1:s-cmd' });
    assert.ok(getHtml().includes('8 passed'), 'clicking trace step row itself must toggle its output');
    await clickAttr({ v5OpenDiff: 'src/app.py', v5OpenFile: 'src/app.py', v5DiffStep: 'p-1:s-edit' });
    await new Promise(r => setTimeout(r, 15));
    assert.ok(!getHtml().includes('data-v5-file-view=') && getHtml().includes('v5-udiff-lines') && getHtml().includes('v5-diff-add') && getHtml().includes('class="v5-udiff-sig" aria-hidden="true">+</span>') && getHtml().includes('v5-tok-fn">new</span>') && getHtml().includes('v5-tok-str'));
    // Done row uses right-click context menu ONLY (no inline Mark read button or ••• menu)
    await clickAttr({ v5Atfilt: 'done' });
    assert.ok(!getHtml().includes('data-v5-toggle-read=') && !getHtml().includes('data-v5-task-menu='));
    const fakeRow = { dataset: { v5TaskRow: '103', v5TaskDone: '1', v5TaskUnread: '1' }, querySelector: () => ({ getAttribute: () => 'Done task' }) };
    for (const cb of listeners.get('contextmenu') || []) cb({ preventDefault() {}, clientX: 20, clientY: 20, target: { closest: sel => (sel.includes('[data-v5-task-row]') ? fakeRow : null) } });
    assert.ok(getHtml().includes('data-v5-ctx-act="toggle-task-read"') && getHtml().includes('Mark as read'));
    await clickAttr({ v5CtxAct: 'toggle-task-read' });
    assert.ok(st.tasks.find(t => t.id === 103).reviewed_at > 0);
    await clickAttr({ v5Atfilt: 'prompts' });
    // Clicking right-side chevron / row padding ([data-v5-task-row]) opens Task Detail + .v5-step-file-btn edit opens unified inline Diff with /diff fallback
    await clickAttr({ v5TaskRow: '101' });
    assert.ok(getHtml().includes('data-v5-task-canvas="101"') && getHtml().includes('v5-step-file-btn'));
    const fakeStepBtn = { dataset: { v5OpenFile: 'src/mod.ts', v5KeepOverlay: '1' }, classList: { contains: c => c === 'v5-step-file-btn' }, textContent: 'Edited src/mod.ts' };
    for (const cb of listeners.get('click') || []) await cb({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('[data-v5-open-file]') ? fakeStepBtn : null) } });
    await new Promise(r => setTimeout(r, 15));
    assert.ok(apiUrls.some(u => u.includes('/api/projects/hive/diff?path=src%2Fmod.ts')) && getHtml().includes('v5-diff-add') && getHtml().includes('class="v5-udiff-sig" aria-hidden="true">+</span>') && getHtml().includes('>b</code>') && getHtml().includes('data-v5-task-canvas="101"'));
    assert.ok(apiUrls.some(u => u.includes('/api/file-preview?') && u.includes('diff=1') && u.includes('project=hive')), 'edited step fallback must query /api/file-preview?path=...&diff=1&project=...');
  });

  // 4. Single-line New Tab Subagent rows + zero duplicate empty New Tab + per-language syntax highlighting & MD Preview/Source
  const dt = createDynamicTabsState('hive');
  assert.equal(dt.openEmptyTab().id, 'empty:1', 'openEmptyTab must switch to existing empty tab instead of duplicating');
  assert.equal(dt.getTabs().length, 1);
  const newTabHtml = renderRightPanelHtml({ open: true, tab: 'empty', subagents: [{ id: 's1', name: 'Worker One', status: 'working', activity: 'Long hidden subtitle' }], esc });
  assert.ok(newTabHtml.includes('Worker One') && !newTabHtml.includes('>Long hidden subtitle<') && !newTabHtml.includes('v5-rp-launch-snip'));
  const samples = [
    ['main.py', 'def greet(x): return "hi" # note 42', ['v5-tok-kw', 'v5-tok-fn', 'v5-tok-str', 'v5-tok-com']],
    ['lib.rs', 'pub fn add(a: i32) -> i32 { 42 }', ['v5-tok-kw', 'v5-tok-fn', 'v5-tok-num']],
    ['page.html', '<div class="a"><!-- c --></div>', ['v5-tok-tag', 'v5-tok-str', 'v5-tok-com']],
    ['cfg.json', '{"port": 8080}', ['v5-tok-key', 'v5-tok-num']],
    ['q.sql', 'SELECT id FROM tasks -- all', ['v5-tok-kw', 'v5-tok-com']],
  ];
  for (const [p, content, toks] of samples) {
    const fh = renderRightPanelHtml({ open: true, tab: 'file', fileState: { path: p, data: { path: p, name: p, kind: 'code', content } }, esc });
    for (const tk of toks) assert.ok(fh.includes(tk), `${p} must highlight ${tk}`);
  }
  const mdHtml = renderRightPanelHtml({ open: true, tab: 'file', fileState: { path: 'README.md', mode: 'rendered', data: { path: 'README.md', name: 'README.md', kind: 'markdown', content: '# Hi' } }, renderMd: (m, e) => `<h1>${e(m)}</h1>`, esc });
  assert.ok(mdHtml.includes('>Preview<') && mdHtml.includes('>Source<') && mdHtml.includes('data-v5-file-mode="rendered"') && mdHtml.includes('data-v5-file-mode="raw"'));

  // 5. Subagent Inspector stripping rules/system messages, condensing quota failover, sleek Retry/Dismiss header & Task Detail sub-live-card CSS flattening
  const cleanedRows = sanitizeSubagentLogRows([
    { id: 1, who: 'owner', text: 'The owner\'s Hive rules here:\n• R12 No yellow\n\n<SYSTEM_MESSAGE>internal</SYSTEM_MESSAGE>\n[System Vitals: cpu 1%]' },
    { id: 2, who: 'agent', text: '[failover] Auto-switched provider from openai to claude after quota exceeded. Upgrade to Plus for higher limits.' },
    { id: 3, who: 'agent', text: '• R34 must stay clean\nVerified layout.' },
  ]);
  assert.deepEqual(cleanedRows.map(r => r.text), ['Switched provider: openai → claude.', 'Verified layout.']);
  const runDetail = renderRightPanelHtml({ open: true, tab: 'subagent', subagents: [{ id: 's-run', task_id: 401, name: 'Live Helper', status: 'working' }], openSubId: 's-run', openSubTranscript: { loading: false, name: 'Live Helper', html: '<div>Verified layout.</div>', subagent: { id: 's-run', task_id: 401, status: 'working' } }, esc });
  assert.ok(!runDetail.includes('data-v5-sub-retry=') && runDetail.includes('data-v5-sub-dismiss="401"') && !runDetail.includes('v5-sub-reply-form') && !runDetail.includes('v5-sub-comp') && !runDetail.includes('>Send reply<'));
  const waitDetail = renderRightPanelHtml({ open: true, tab: 'subagent', subagents: [{ id: 's-wait', task_id: 402, name: 'Waiting Helper', status: 'needs', needs_kind: 'owner', human_required: true, need: 'Pick option' }], openSubId: 's-wait', openSubTranscript: { loading: false, name: 'Waiting Helper', html: '<div>Need decision</div>', subagent: { id: 's-wait', task_id: 402, status: 'needs', needs_kind: 'owner', human_required: true, need: 'Pick option' } }, esc });
  assert.ok(waitDetail.includes('data-v5-task="402"') && waitDetail.includes('>Open task</button>') && !waitDetail.includes('v5-sub-reply-form') && !waitDetail.includes('v5-sub-reply-inp'));
  const v5CssEnd = fs.readFileSync(path.join(import.meta.dirname, 'calm-rail-v5.css'), 'utf8');
  assert.ok(!v5CssEnd.includes('v5-sub-reply-form') && v5CssEnd.includes('#v5-root .sub-live-card { padding:6px 0 !important; border:0 !important;') && v5CssEnd.includes('#v5-root .sub-live-card small { display:none !important; }'));

  // 6. Not started & In progress expand follow-up groups by default (still collapsible), while Done keeps read follow-up groups collapsed
  const stFu = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 10 }],
    tasks: [
      { id: 800, agent_id: 10, project: 'hive', title: 'Queue root', status: 'open', mode: 'checklist', thread_root_id: 800, updated: now - 500 },
      { id: 801, agent_id: 10, project: 'hive', title: 'Queue child', status: 'open', mode: 'checklist', follows_up_id: 800, thread_root_id: 800, updated: now - 400 },
      { id: 810, agent_id: 10, project: 'hive', title: 'Work root', status: 'working', mode: 'checklist', thread_root_id: 810, updated: now - 300 },
      { id: 811, agent_id: 10, project: 'hive', title: 'Work child', status: 'working', mode: 'checklist', follows_up_id: 810, thread_root_id: 810, updated: now - 200 },
      { id: 820, agent_id: 10, project: 'hive', title: 'Done root', status: 'done', mode: 'checklist', thread_root_id: 820, reviewed_at: now - 10, updated: now - 100 },
      { id: 821, agent_id: 10, project: 'hive', title: 'Done child', status: 'done', mode: 'checklist', follows_up_id: 820, thread_root_id: 820, reviewed_at: now - 5, updated: now - 50 },
    ],
  };
  const hNs = renderCalmRailShellHtml({ state: stFu, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTaskFilter: 'not_started' }, projects: deriveProjects(stFu), views: [], market: [], esc });
  const hIp = renderCalmRailShellHtml({ state: stFu, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTaskFilter: 'in_progress' }, projects: deriveProjects(stFu), views: [], market: [], esc });
  const hDn = renderCalmRailShellHtml({ state: stFu, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTaskFilter: 'done' }, projects: deriveProjects(stFu), views: [], market: [], esc });
  const hNsCol = renderCalmRailShellHtml({ state: stFu, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTaskFilter: 'not_started' }, projects: deriveProjects(stFu), views: [], market: [], collapsedThreads: new Set([800]), esc });
  assert.ok(hNs.includes('Queue child') && hIp.includes('Work child') && !hDn.includes('Done child') && !hNsCol.includes('Queue child'));
  // Never collapse unrelated cousins sharing a stale/absent thread_root_id or transitive 2-hop chains into one mega-thread
  const appTasks = [
    { id: 4500, agent_id: 20, project: 'alpha', title: 'Fix landing page', status: 'done', mode: 'checklist', follows_up_id: 4400, thread_root_id: 3666, updated: now - 500, reviewed_at: now - 10 },
    { id: 4628, agent_id: 20, project: 'alpha', title: 'Sign in redesign', status: 'done', mode: 'checklist', follows_up_id: 4554, thread_root_id: 3666, updated: now - 400, reviewed_at: now - 10 },
    { id: 4753, agent_id: 20, project: 'alpha', title: 'Sign in button fix', status: 'done', mode: 'checklist', follows_up_id: 4628, thread_root_id: 3666, updated: now - 300, reviewed_at: now - 10 },
    { id: 4799, agent_id: 20, project: 'alpha', title: 'Courses cards', status: 'done', mode: 'checklist', follows_up_id: 4753, thread_root_id: 3666, updated: now - 200, reviewed_at: now - 10 },
  ];
  const appGroups = groupFollowUpThreads(appTasks);
  assert.deepEqual(appGroups.map(g => [g.parent.id, g.children.map(c => c.id)]), [[4500, []], [4628, [4753]], [4799, []]], 'cousins sharing absent thread_root_id must stay separate and chains must cap at 1-hop direct children');

  // 7. Verb before SVG icon in timeline steps, clickable sender without Open agent button, streamlined subagent trace row, 1-row file header + ••• menu, clean mobile bar
  const r689Tl = renderPromptTimelineHtml({
    timeline: { prompts: [{ id: 'p-89', at: now - 1000, who: 'handoff', sender_name: 'Design Reviewer', sender_project: 'design', tasks: [], trace_summary: { steps: 1, subagents: 1, has_trace: true } }] },
    expandedTraces: new Set(['p-89']),
    traceCache: new Map([['p-89', { loading: false, data: { thinking: [], steps: [{ id: 's1', kind: 'file', verb: 'edit', filePath: 'cloud/worker/runner.py', added: 7, removed: 2, status: 'done' }], subagents: [{ id: 'sub-89', name: 'QA Runner', status: 'working', model: 'Gemini', effort: 'high' }] } }]]),
    esc,
  });
  assert.ok(r689Tl.includes('class="v5-tl-step-verb">edit</span><svg class="v5-ft-ico"'), 'verb must render BEFORE language icon');
  assert.ok(r689Tl.includes('class="v5-tl-sender-btn"') && r689Tl.includes('>Design Reviewer<') && !r689Tl.includes('Open agent'), 'handoff sender clickable directly without redundant Open agent button');
  assert.ok(r689Tl.includes('data-v5-open-sub="sub-89"') && !r689Tl.includes('Gemini, high') && !r689Tl.includes('>Inspect<'), 'trace subagent row streamlined to direct clickable row');
  const r689FileHdr = renderRightPanelHtml({ open: true, tab: 'file', projectSlug: 'hive', fileState: { path: 'cloud/worker/runner.py', viewMode: 'diff', diff: '@@ -1 +1 @@\n-old\n+new', data: { path: 'cloud/worker/runner.py', name: 'runner.py', kind: 'code', content: 'new\n', raw_url: '/raw/runner.py' } }, esc });
  assert.ok(r689FileHdr.includes('v5-rp-fhead-compact') && r689FileHdr.includes('v5-rp-fmenu') && !r689FileHdr.includes('← Files') && !r689FileHdr.includes('v5-rp-stitle'));
  const mobBar = hNs.slice(hNs.indexOf('class="v5-mob-bar"'), hNs.indexOf('class="v5-scrim"'));
  assert.ok(!mobBar.includes('⌘K') && !mobBar.includes('icon.png') && mobBar.includes('data-v5-rp-toggle="1"') && mobBar.includes('v5-mob-ctx'));
  const railSlice = hNs.slice(hNs.indexOf('id="v5-rail"'), hNs.indexOf('</aside>'));
  assert.ok(!railSlice.includes('v5-dot'), 'left sidebar project/session rows omit status dots');

  // 8. Transient timeline error never poisons cache with empty prompts, and dropped-only/zero-active-task named projects still load historical prompts
  await withFakeDom(async ({ getHtml }) => {
    let appCalls = 0, pnpCalls = 0;
    const retryState = {
      now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
      tasks: [{ id: 901, agent_id: 90, project: 'alpha-app', title: 'AlphaApp Lead', status: 'done', mode: 'checklist', updated: now - 1000 }],
      projects: [
        { slug: 'alpha-app', name: 'AlphaApp', path: '/Users/you/alpha-app', has_folder: true, lead_agent_id: 90, lead_task_id: 901 },
        { slug: 'pnp', name: 'pnp', path: '/Users/you/pnp', has_folder: true, lead_agent_id: 0, lead_task_id: 0 },
      ],
      subagents: [],
    };
    const retryById = new Map(retryState.tasks.map(t => [t.id, t]));
    const retryShell = createCalmRailV5Controller({
      getState: () => retryState,
      byId: () => retryById,
      esc,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
      api: async url => {
        if (url === '/api/projects/alpha-app/timeline') {
          appCalls++;
          if (appCalls === 1) throw new Error('timeout');
          return { project: 'alpha-app', total_prompts: 1, has_more: false, next_before_at: 0, prompts: [{ id: 'req:40', at: now - 5000, who: 'owner', text: 'Historical AlphaApp prompt', tasks: [{ id: 901, title: 'AlphaApp Lead', status: 'done' }], replies: [], trace_summary: { steps: 0, subagents: 0, thinking: 0, has_trace: false } }] };
        }
        if (url === '/api/projects/pnp/timeline') {
          pnpCalls++;
          return { project: 'pnp', total_prompts: 1, has_more: false, next_before_at: 0, prompts: [{ id: 'req:1707', at: now - 9000, who: 'owner', text: 'Solve P vs NP', tasks: [], replies: [], trace_summary: { steps: 0, subagents: 0, thinking: 0, has_trace: false } }] };
        }
        return { ok: true, log: [], subagents: [] };
      },
    });
    retryShell.openProject('alpha-app');
    await new Promise(r => setTimeout(r, 15));
    retryShell.sync();
    await new Promise(r => setTimeout(r, 15));
    assert.ok(appCalls >= 2 && getHtml().includes('Historical AlphaApp prompt'), 'transient timeline failure must retry and display historical prompts');
    retryShell.openProject('pnp');
    await new Promise(r => setTimeout(r, 15));
    assert.ok(pnpCalls >= 1 && getHtml().includes('Solve P vs NP'), 'named project with zero active tasks must still load historical prompts');
  });
});

test('Mobile Composer UX: visualViewport app-switch recovery, upload progress indicator, and Return=newline on mobile', async () => {
  const now = 1_769_950_000_000;
  // 1. isTouchMobileDevice() + enterkeyhint="enter" + Return inserts newline on mobile while sending on desktop
  assert.equal(isTouchMobileDevice({ matchMedia: q => ({ matches: q.includes('coarse') }), innerWidth: 1280 }), true);
  assert.equal(isTouchMobileDevice({ matchMedia: () => ({ matches: false }), ontouchstart: () => {}, innerWidth: 390 }), true);
  assert.equal(isTouchMobileDevice({ matchMedia: () => ({ matches: false }), navigator: { maxTouchPoints: 0 }, innerWidth: 1280 }), false);

  const origWin = globalThis.window, origMatch = globalThis.matchMedia;
  const vvListeners = new Map(), winListeners = new Map(), docVars = new Map(), docClasses = new Set();
  let scrolledTo = null, revealed = 0, fakeDocHidden = false;
  const fakeComposer = { tagName: 'DIV', isContentEditable: true, classList: { contains: c => c === 'v5-comp-editor' }, getAttribute: () => 'true', closest: () => null, scrollIntoView() { revealed++; } };
  const fakeVv = { height: 844, offsetTop: 0, addEventListener: (t, cb) => (vvListeners.get(t) || vvListeners.set(t, []).get(t)).push(cb) };
  globalThis.window = {
    innerWidth: 390, innerHeight: 844, scrollY: 44, scrollX: 0, visualViewport: fakeVv,
    matchMedia: q => ({ matches: q.includes('coarse') }),
    scrollTo(x, y) { scrolledTo = [x, y]; this.scrollY = y; },
    addEventListener: (t, cb) => (winListeners.get(t) || winListeners.set(t, []).get(t)).push(cb),
  };
  globalThis.matchMedia = globalThis.window.matchMedia;
  try {
    await withFakeDom(async ({ listeners, docListeners, clickAttr, getHtml }) => {
      Object.assign(globalThis.document, {
        get hidden() { return fakeDocHidden; }, activeElement: fakeComposer,
        documentElement: { clientHeight: 844, style: { setProperty: (k, v) => docVars.set(k, v) }, classList: { toggle: (c, f) => (f ? docClasses.add(c) : docClasses.delete(c)) } },
      });
      const st = { now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [], projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10 }], tasks: [{ id: 101, agent_id: 10, project: 'hive', title: 'Task 1', status: 'working', mode: 'direct', updated: now }] };
      const byId = new Map(st.tasks.map(t => [t.id, t]));
      let submitted = 0;
      const ctl = createCalmRailV5Controller({
        api: async () => ({ ok: true, log: [], subagents: [] }), esc, byId: () => byId, getState: () => st,
        renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
      });
      ctl.openProject('hive');
      assert.ok(getHtml().includes('enterkeyhint="enter"') && !getHtml().includes('enterkeyhint="send"'), 'mobile composers must render enterkeyhint="enter"');

      // Mobile Enter must NOT preventDefault or submit; desktop Enter MUST submit
      let prevented = false;
      const fakeEd = { classList: { contains: c => c === 'v5-comp-editor' }, closest: () => ({ requestSubmit() { submitted++; } }), scrollIntoView() {} };
      for (const cb of listeners.get('keydown') || []) cb({ key: 'Enter', shiftKey: false, isComposing: false, target: fakeEd, preventDefault() { prevented = true; } });
      assert.equal(prevented, false, 'mobile Return must let browser insert newline');
      assert.equal(submitted, 0);
      globalThis.window.matchMedia = () => ({ matches: false }); globalThis.window.innerWidth = 1280;
      globalThis.matchMedia = globalThis.window.matchMedia;
      for (const cb of listeners.get('keydown') || []) cb({ key: 'Enter', shiftKey: false, isComposing: false, target: fakeEd, preventDefault() { prevented = true; } });
      assert.equal(prevented, true); assert.equal(submitted, 1, 'desktop Enter must still submit');
      globalThis.window.matchMedia = q => ({ matches: q.includes('coarse') }); globalThis.window.innerWidth = 390;

      // 2. syncVisualViewport() + visibilitychange / pageshow / iOS __hiveSyncViewport recovery
      fakeVv.height = 490; fakeVv.offsetTop = 24;
      const snap = syncVisualViewport({ win: globalThis.window, doc: globalThis.document, resetScroll: true, revealFocused: true });
      assert.deepEqual(snap, { height: 490, offsetTop: 24, kbInset: 330 });
      assert.equal(docVars.get('--vv-h'), '490px');
      assert.equal(docVars.get('--vv-top'), '24px');
      assert.equal(docVars.get('--kb-inset'), '330px');
      assert.ok(docClasses.has('hive-kb-open'));
      assert.deepEqual(scrolledTo, [0, 0]);
      assert.ok(revealed >= 1);

      fakeVv.height = 510; fakeVv.offsetTop = 10; fakeDocHidden = false;
      for (const cb of docListeners.get('visibilitychange') || []) cb();
      assert.equal(docVars.get('--vv-h'), '510px');
      fakeVv.height = 480; fakeVv.offsetTop = 0;
      for (const cb of winListeners.get('pageshow') || []) cb();
      assert.equal(docVars.get('--vv-h'), '480px');
      assert.equal(docVars.get('--kb-inset'), '364px');

      // 3. Attachment upload progress (0% -> 50% -> 100%) + error/Retry + non-XHR fallback
      const origXhr = globalThis.XMLHttpRequest, origCreateUrl = globalThis.URL?.createObjectURL;
      const xhrInstances = [];
      globalThis.XMLHttpRequest = class {
        constructor() { this.upload = {}; this.headers = {}; xhrInstances.push(this); }
        open(m, u) { this.method = m; this.url = u; }
        setRequestHeader(k, v) { this.headers[k] = v; }
        send() {}
      };
      if (globalThis.URL) globalThis.URL.createObjectURL = () => 'blob:mock-preview';
      try {
        const fakeFile = Object.assign(new Blob(['png'], { type: 'image/png' }), { name: 'photo.png' });
        for (const cb of listeners.get('paste') || []) cb({ preventDefault() {}, clipboardData: { files: [fakeFile], items: [] } });
        assert.ok(getHtml().includes('Uploading 0%') && getHtml().includes('blob:mock-preview') && getHtml().includes('v5-att-bar'), 'pasted image must immediately show preview + 0% upload progress');
        xhrInstances[0].upload.onprogress({ lengthComputable: true, loaded: 1024, total: 2048 });
        assert.ok(getHtml().includes('Uploading 50%'), 'progress event must update percentage to 50%');
        xhrInstances[0].status = 500; xhrInstances[0].responseText = '{"error":"Gateway timeout"}'; xhrInstances[0].onload();
        await new Promise(r => setTimeout(r, 10));
        assert.ok(getHtml().includes('data-v5-att-retry="0"') && getHtml().includes('Retry'), 'failed upload must display Retry action');
        await clickAttr({ v5AttRetry: '0' });
        assert.equal(xhrInstances.length, 2);
        xhrInstances[1].status = 200; xhrInstances[1].responseText = '{"path":"/tmp/photo.png"}'; xhrInstances[1].onload();
        await new Promise(r => setTimeout(r, 10));
        assert.ok(getHtml().includes('Image 1') && !getHtml().includes('Uploading ') && !getHtml().includes('data-v5-att-retry'), 'completed upload must replace progress with final Image 1 chip');
      } finally {
        globalThis.XMLHttpRequest = origXhr;
        if (globalThis.URL && origCreateUrl) globalThis.URL.createObjectURL = origCreateUrl;
      }
      // Fallback when XMLHttpRequest is unavailable
      const fbSeen = [];
      const fbPath = await uploadAttachmentWithProgress({ name: 'doc.txt', file: { data: 'aGk=' } }, { api: async () => ({ path: '/tmp/doc.txt' }), onProgress: p => fbSeen.push(p) });
      assert.deepEqual(fbSeen, [null]);
      assert.equal(fbPath, '/tmp/doc.txt');

      const v5Css = fs.readFileSync(path.join(import.meta.dirname, 'calm-rail-v5.css'), 'utf8');
      const swiftSrc = fs.readFileSync(path.join(import.meta.dirname, '../../automation/phone/ios/ui/App.swift'), 'utf8');
      assert.ok(v5Css.includes('var(--vv-h, 100dvh)') && v5Css.includes('var(--vv-top, 0px)') && v5Css.includes('hive-kb-open'));
      assert.ok(swiftSrc.includes('window.__hiveSyncViewport?.()') && swiftSrc.includes('didBecomeActiveNotification'));
    });
  } finally {
    globalThis.window = origWin; globalThis.matchMedia = origMatch;
  }
});

test('Web & Mobile Design Overhaul invariants', async () => {
  const now = 1_770_000_000_000;
  const v5Css = fs.readFileSync(path.join(import.meta.dirname, 'calm-rail-v5.css'), 'utf8');
  const appCss = fs.readFileSync(path.join(import.meta.dirname, 'app.css'), 'utf8');

  // 1. Decluttered resting task rows (no Took Xm on done, no chevron, hover swap without opacity:0 width reservation, 2-line mobile wrap)
  const doneT = { id: 601, agent_id: 10, project: 'hive', title: 'Implement Antigravity Web Design Overhaul across all viewports', status: 'done', mode: 'checklist', estimated_mins: 21, started_at: now - 300_000, completed_at: now - 278_000, updated: now - 3_600_000, reviewed_at: 0 };
  const stRows = { now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [], projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 10 }], tasks: [doneT] };
  const rowShell = renderCalmRailShellHtml({ state: stRows, ui: { route: 'agent', projectSlug: 'hive', agentKey: 'a:10', agentTaskFilter: 'done' }, projects: deriveProjects(stRows), views: [], market: [], esc });
  const rowHtml = rowShell.slice(rowShell.indexOf('data-v5-task-row="601"'), rowShell.indexOf('</div>', rowShell.indexOf('data-v5-task-row="601"')));
  assert.ok(!rowHtml.includes('Took ') && !rowHtml.includes('v5-chev') && rowHtml.includes('v5-row-rest-meta') && !rowHtml.includes('v5-row-hover-acts'));
  const tlRowHtml = renderPromptTimelineHtml({ timeline: { prompts: [{ id: 'p-row', at: now - 60_000, who: 'owner', text: 'Check row', tasks: [{ id: 601, title: doneT.title, status: 'done', updated: doneT.updated, unread: true }], trace_summary: { has_trace: false } }] }, allTasks: [doneT], now, esc });
  assert.ok(!tlRowHtml.includes('Took ') && !tlRowHtml.slice(tlRowHtml.indexOf('data-v5-task-row="601"')).includes('v5-chev') && !tlRowHtml.includes('v5-tl-who'));
  assert.ok(!v5Css.includes('.v5-row-hover-acts') && v5Css.includes('-webkit-line-clamp:2'));

  // 2. Single mobile detail header, touch comment pill hidden, calm metadata (<5s suppressed, no Est/Took cram), inline file links without 999px capsule, aligned title+actions with Listen icon, clean subagent & preference rows, generous timeline spacing
  assert.ok(v5Css.includes('.v5-shell:has(.v5-task-canvas) .v5-mob-bar { display:none; }'));
  assert.ok(appCss.includes('@media (hover:none), (pointer:coarse) { .ev-shot-wrap > .el-comment-btn, .outcome-frame-wrap > .el-comment-btn { display:none !important; } }'));
  assert.ok(appCss.includes('.md-rich a.hive-jump { display:inline; padding:1px 5px; border-radius:4px; border:0;'));
  assert.ok(v5Css.includes('.v5-tl-list { display:flex; flex-direction:column; gap:36px; }') && v5Css.includes('.v5-tl-step { border-bottom:0;'));
  assert.equal(formatHonestTiming({ status: 'done', estimated_mins: 21, active_ms: 800 }).activeText, '');
  assert.equal(formatHonestTiming({ status: 'done', estimated_mins: 21, active_ms: 22_000 }).activeText, 'Took 22s');
  // Continuous wall-clock elapsed time (prioritized over fragmented active_ms, no generic / ~10m estimate, no conflicting updated-ago) & strict subagent progress isolation
  const fragWork = { id: 602, agent_id: 10, project: 'hive', title: 'Widen Requirements panel', status: 'working', mode: 'checklist', estimated_mins: 10, started_at: now - 21 * 60_000, updated: now - 9 * 60_000, active_ms: 6 * 60_000, active_mins: 6, outcome: 'Queued moving unrelated panel.', progress: 'Waiting on subagents — Queued moving unrelated panel.' };
  const fragSub = { id: 'task-699', task_id: 699, name: 'Widen Planner Requirements Rail', status: 'working', activity: 'Editing plannerPageLayout.css', model: 'gemini-4-neon', started_at: now - 24 * 60_000, updated: now - 30_000, target_task_ids: [602] };
  assert.equal(formatTaskDurationCompact(fragWork, now), '21m');
  assert.equal(formatTaskDurationCompact(fragWork, now, { allTasks: [fragWork], subagents: [fragSub] }), '24m');
  assert.equal(formatTaskDurationCompact({ ...doneT, active_ms: 60_000, active_mins: 1 }, now), 'Took 22s');
  assert.equal(formatHonestTiming(fragWork, { active_subagent: fragSub }, now, { delegatedWorking: true, backingSub: fragSub }).activeText, '24m');
  const wsFrag = taskOutcomeWorkspaceHtml({
    inspected: fragWork,
    det: { outcome: fragWork.outcome, active_ms: 6 * 60_000, started_at: now - 21 * 60_000, active_subagent: fragSub },
    pTasks: [fragWork], subagents: [fragSub], hasCanvas: false, kept: false, now, ago: () => '9m ago', esc,
  });
  const wsFragMeta = wsFrag.slice(wsFrag.indexOf('task-ws-meta-l'), wsFrag.indexOf('</div>', wsFrag.indexOf('task-ws-meta-l')));
  assert.ok(wsFragMeta.includes('>24m<') && !wsFragMeta.includes('6m') && !wsFragMeta.includes('10m') && !wsFragMeta.includes('9m ago'), 'active header must show continuous wall-clock elapsed time only');
  assert.ok(wsFrag.includes('Editing plannerPageLayout.css') && !wsFrag.includes('Queued moving unrelated panel'), 'subagent detail must show own live progress and suppress unrelated Lead yield text');
  const wsDetail = taskOutcomeWorkspaceHtml({
    inspected: { ...doneT, status: 'working', completed_at: 0 },
    det: { outcome: 'Summary.', active_subagent: { id: 'sub-1', name: 'UI Auditor', status: 'working', model: 'Gemini', effort: 'high' }, recalled: [{ kind: 'rule', id: 1, title: 'Obsidian', changed_to: 'Flat rows', source: 'influence' }] },
    pTasks: [], subagents: [], hasCanvas: false, kept: false, now, ago: () => 'now', esc,
  });
  assert.ok(wsDetail.includes('class="task-ws-head"') && wsDetail.includes('<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/>') && wsDetail.includes('task-ws-acts-menu'));
  assert.ok(!wsDetail.includes('>Inspect</button>') && !wsDetail.includes('>Review</small>') && !wsDetail.slice(wsDetail.indexOf('sub-live-card'), wsDetail.indexOf('class="md-rich"')).includes('In progress'));

  // 3. Zero-shift .task-ws-skel on loading && stale + bounded/deduped prefetchTaskOutcomes
  const wsLoading = taskOutcomeWorkspaceHtml({ inspected: { id: 701, title: 'Truncated item', status: 'done', outcome: 'Half-cut 240-char preview…', outcome_complete: false, updated: now }, det: null, loading: true, pTasks: [], now, ago: () => 'now', esc });
  assert.ok(wsLoading.includes('class="task-ws-skel"') && !wsLoading.includes('Loading remaining details') && !wsLoading.includes('Half-cut 240-char preview'));
  let maxConcurrent = 0, activeCalls = 0; const fetchedIds = [];
  const fetcher = id => {
    fetchedIds.push(id); activeCalls++; maxConcurrent = Math.max(maxConcurrent, activeCalls);
    return new Promise(r => setTimeout(() => { activeCalls--; r({ id }); }, 12));
  };
  await Promise.all([
    prefetchTaskOutcomes([1, 2, 3, 4, 5, { id: 6, outcome_complete: true }, 7], fetcher, { isCached: id => id === 7 }),
    prefetchTaskOutcomes([1, 2, 8], fetcher, { isCached: id => id === 7 }),
  ]);
  assert.ok(maxConcurrent <= 3, `prefetch concurrency must stay <= 3 (got ${maxConcurrent})`);
  assert.deepEqual([...fetchedIds].sort((a, b) => a - b), [1, 2, 3, 4, 5, 8]);
  assert.deepEqual(collectPrefetchTaskIds([{ id: 1, outcome_complete: true }, { id: 2, status: 'done', reviewed_at: 0, updated: 10 }, { id: 3, status: 'working', updated: 20 }], 8).map(t => t.id), [2, 3]);
  assert.deepEqual(adjacentPrefetchIds(20, [10, 20, 30, 40], []), [10, 30, 40]);

  // 4. Mobile full-width filter bar + unread-only Done tab
  assert.ok(v5Css.includes('.v5-filter-tabs { width:100%; display:flex; justify-content:space-between;'));

  // 5. Timeline DOM patching preserves unchanged prompt nodes + viewport scroll avoids resetting scroll without keyboard
  const mkNode = (pid, html, cls = 'v5-tl-group') => {
    const n = {
      className: cls, innerHTML: html, _pid: pid, _attrs: { 'data-v5-prompt-id': pid }, parent: null, nextSibling: null,
      getAttribute: k => n._attrs[k] ?? null, querySelectorAll: () => [],
      cloneNode: () => mkNode(pid, n.innerHTML, n.className),
      remove() { if (n.parent) n.parent.children = n.parent.children.filter(c => c !== n); },
    };
    return n;
  };
  const mkParent = (children = [], cls = '') => {
    const findCls = (list, c) => { for (const x of list) { if (x.className === c) return x; const hit = x.children ? findCls(x.children, c) : null; if (hit) return hit; } return null; };
    const p = { className: cls, children, firstChild: children[0] || null, querySelector: sel => (sel === '.v5-tl-list' ? findCls(children, 'v5-tl-list') : null), querySelectorAll: sel => (sel.includes('v5-tl-group') ? children.filter(c => c.className === 'v5-tl-group') : []), closest: sel => (sel === '.v5-grp' ? p._grp : null), insertBefore(node, ref) { node.parent = p; const i = ref ? children.indexOf(ref) : -1; if (children.includes(node)) children.splice(children.indexOf(node), 1); children.splice(i >= 0 ? i : children.length, 0, node); p.firstChild = children[0] || null; children.forEach((c, idx) => { c.nextSibling = children[idx + 1] || null; }); } };
    children.forEach((c, idx) => { c.parent = p; c.nextSibling = children[idx + 1] || null; });
    return p;
  };
  const p1Old = mkNode('p1', '<div>Prompt 1</div>'), p2Old = mkNode('p2', '<div>2m ago</div>');
  const curList = mkParent([p1Old, p2Old], 'v5-tl-list'), curGrp = mkParent([curList], 'v5-grp'), curCanvas = mkParent([curGrp], 'v5-canvas'); curList._grp = curGrp;
  const p1New = mkNode('p1', '<div>Prompt 1</div>'), p2New = mkNode('p2', '<div>3m ago</div>'), p3New = mkNode('p3', '<div>Prompt 3</div>');
  const nxtList = mkParent([p1New, p2New, p3New], 'v5-tl-list'), nxtGrp = mkParent([nxtList], 'v5-grp'), nxtCanvas = mkParent([nxtGrp], 'v5-canvas'); nxtList._grp = nxtGrp;
  assert.equal(patchTimelineListInPlace(curCanvas, nxtCanvas), true);
  assert.equal(curList.children[0], p1Old, 'unchanged prompt node p1 must stay identical DOM node without flicker');
  assert.equal(curList.children[1], p2Old); assert.equal(p2Old.innerHTML, '<div>3m ago</div>');
  assert.equal(curList.children[2].getAttribute('data-v5-prompt-id'), 'p3');
  let scrollCalls = 0;
  syncVisualViewport({ win: { innerHeight: 844, scrollY: 120, scrollX: 0, visualViewport: { height: 844, offsetTop: 0 }, scrollTo() { scrollCalls++; } }, doc: { activeElement: null, documentElement: { clientHeight: 844, style: { setProperty() {} }, classList: { toggle() {} } } }, resetScroll: 'ifKeyboard' });
  assert.equal(scrollCalls, 0, 'viewport scroll without open keyboard must never reset iOS scroll momentum');
});

test('Memoized backing subagent lookup performance + Older completed tasks cursor pagination', async () => {
  // 1. O(1) WeakMap memoization handles 500 tasks cleanly and stays responsive to subagent status changes
  const projects = [{ slug: 'hive', name: 'Hive', path: '/tmp/hive', has_folder: true, lead_agent_id: 7, done_count: 35 }];
  const bigTasks = Array.from({ length: 500 }, (_, i) => ({
    id: 1000 + i, agent_id: 7, project: 'hive', title: `Task ${i}`, status: i === 0 ? 'waiting_on' : 'done',
    depends_on_ids: i === 0 ? [9001] : [], mode: 'checklist', updated: 100_000 - i * 10,
  }));
  const sub = { id: 'sub-9001', task_id: 9001, name: 'Perf Worker', status: 'working', target_task_ids: [1000] };
  const subs = [sub];
  const ctx = { allTasks: bigTasks, subagents: subs, projects };
  const t0 = Date.now();
  for (let i = 0; i < bigTasks.length; i++) {
    const hit = activeBackingSubagent(bigTasks[i], ctx);
    if (i === 0) assert.equal(hit?.name, 'Perf Worker');
    else assert.equal(hit, null);
  }
  assert.equal(waitingBlockerLabel(bigTasks[0], ctx), 'Running: Perf Worker');
  assert.ok(Date.now() - t0 < 500, '500 activeBackingSubagent lookups must stay fast via WeakMap memoization');
  sub.status = 'done';
  assert.equal(activeBackingSubagent(bigTasks[0], ctx), null, 'in-place subagent completion must invalidate cached backing map');

  // 2. createOlderDoneController + decorateOlderDoneHtml paginate /api/projects/:slug/done, dedupe by id, and hide button once exhausted
  const apiCalls = [];
  const od = createOlderDoneController({
    api: async url => {
      apiCalls.push(url);
      return {
        tasks: [
          { id: 1002, agent_id: 7, project: 'hive', title: 'Duplicate existing', status: 'done', updated: 99_980 },
          { id: 501, agent_id: 7, project: 'hive', title: 'Older Done A', status: 'done', updated: 50_000 },
          { id: 500, agent_id: 7, project: 'hive', title: 'Older Done B', status: 'done', updated: 40_000 },
        ],
        has_more: false,
        next_before_updated: 40_000,
        total_done: 5,
      };
    },
  });
  const baseState = { projects: [{ slug: 'hive', name: 'Hive', path: '/tmp/hive', has_folder: true, lead_agent_id: 7, done_count: 5 }], tasks: bigTasks.slice(0, 3) };
  const metaBefore = od.getFooterMeta('hive', baseState, 2);
  assert.deepEqual(metaBefore, { slug: 'hive', loading: false, remaining: 3 });
  const decorated = decorateOlderDoneHtml('<section class="v5-grp"><div class="v5-flat-list"><div>row</div></div></section>', metaBefore, esc);
  assert.ok(decorated.includes('data-v5-load-older-done="hive"') && decorated.includes('Show older completed tasks (3 more)'));
  await od.loadMore('hive', baseState.tasks.filter(t => t.status === 'done'));
  assert.equal(apiCalls.length, 1);
  assert.ok(apiCalls[0].startsWith('/api/projects/hive/done?limit=30&before_updated='), `unexpected pagination URL: ${apiCalls[0]}`);
  const merged = od.mergeState(baseState);
  assert.equal(merged.tasks.filter(t => t.id === 1002).length, 1, 'duplicate task ids must be deduped');
  assert.ok(merged.tasks.some(t => t.id === 501) && merged.tasks.some(t => t.id === 500), 'older done tasks must merge into state');
  assert.equal(od.getTaskById(501)?.title, 'Older Done A');
  assert.equal(od.getFooterMeta('hive', merged, 4), null, 'button must hide once server reports has_more=false');
});

test('Web right-panel diff strips git plumbing headers + hunks, Select absent, and mobile CSS hides all keyboard shortcut hints', () => {
  const sampleDiff = [
    'diff --git a/src/app.js b/src/app.js',
    'old mode 100644',
    'new mode 100755',
    'similarity index 92%',
    'index 1111111..2222222 100644',
    '--- a/src/app.js',
    '+++ b/src/app.js',
    '@@ -10,3 +10,4 @@ function boot() {',
    ' const a = 1;',
    '-const b = 2;',
    '+const b = 3;',
    '+const c = 4;',
    '@@ -40,2 +41,2 @@ function done() {',
    '-return false;',
    '+return true;',
  ].join('\n');
  const rpDiff = renderRightPanelHtml({
    open: true, tab: 'file', projectSlug: 'hive',
    fileState: { path: 'src/app.js', viewMode: 'diff', diff: sampleDiff, data: { path: 'src/app.js', name: 'app.js', kind: 'code', content: 'const a = 1;\n' } },
    esc,
  });
  assert.ok(!rpDiff.includes('diff --git') && !rpDiff.includes('index 1111111') && !rpDiff.includes('--- a/src/app.js') && !rpDiff.includes('+++ b/src/app.js') && !rpDiff.includes('old mode') && !rpDiff.includes('similarity index'), 'right-panel diff must strip git plumbing headers');
  assert.ok(!rpDiff.includes('@@ -10,3') && !rpDiff.includes('@@ -40,2'), 'right-panel diff must omit raw @@ hunk headers');
  assert.equal((rpDiff.match(/class="diff-sep"/g) || []).length, 1, '2nd+ hunk must render clean hairline .diff-sep divider');
  assert.ok(rpDiff.includes('v5-udiff-lines') && rpDiff.includes('v5-tok-kw">const</span>') && rpDiff.includes('v5-tok-kw">return</span>'), 'unified inline diff must preserve syntax highlighting on added/deleted/context lines');
  assert.ok(rpDiff.includes('class="v5-code-ln">10</span>') && rpDiff.includes('class="v5-code-ln">41</span>'), 'line numbers must still track hunk offsets accurately');

  const rpFiles = renderRightPanelHtml({ open: true, tab: 'files', projectSlug: 'hive', projectFiles: [{ path: 'src/app.js', relPath: 'src/app.js', name: 'app.js' }], esc });
  assert.ok(rpFiles.includes('id="v5-files-q"') && !rpFiles.includes('data-v5-qopen-open="1"'), 'Files pane must render single search input without duplicate ⌘P button');

  const shellHtml = renderCalmRailShellHtml({
    state: { now: Date.now(), tasks: [], approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [], projects: [] },
    ui: { route: 'home', railTab: 'projects', settingsOpen: true },
    projects: [], views: [], market: [], esc,
  });
  assert.ok(shellHtml.includes('<span class="v5-meta v5-kbd-hint">⌘,</span>'), 'Settings ⌘, hint must be wrapped in .v5-kbd-hint');
  assert.ok(shellHtml.includes('<span class="v5-kbd-hint">Esc</span><span class="v5-mob-only"'), 'Settings close button must show Close on mobile instead of Esc');

  const v5Css = fs.readFileSync(new URL('./calm-rail-v5.css', import.meta.url), 'utf8');
  const appCss = fs.readFileSync(new URL('./app.css', import.meta.url), 'utf8');
  assert.match(v5Css, /@media \(max-width:900px\), \(hover:none\) and \(pointer:coarse\)[^{]*\{[^}]*\.v5-kbd, \.v5-kbd-hint[^}]*\[data-v5-qopen-open\][^}]*display:none !important/);
  assert.match(appCss, /@media \(max-width:900px\), \(hover:none\) and \(pointer:coarse\)[^{]*\{[^}]*kbd, \.kbd, \.v5-kbd, \.v5-kbd-hint[^}]*display:none !important/);
});

test('Project lead focus stays stable across background sibling task completion without unread badge spikes and aligns Done tab unread count', () => {
  const now = 1_771_000_000_000;
  const makeBgDone = (n, baseId) => Array.from({ length: n }, (_, i) => ({
    id: baseId + i, agent_id: 20, project: 'studio-app', title: `Background task ${i + 1}`,
    status: 'done', mode: 'checklist', agent_role: 'worker', updated: now - 5000 - i * 100, reviewed_at: 0,
  }));
  const extLeadRoot = { id: 100, agent_id: 10, project: 'studio-app', title: 'Interactive lead', session_title: 'Studio Lead', status: 'idle', mode: 'external', agent_role: 'external', agent_name: 'claude:lead10', session_is_external: true, updated: now - 4000 };
  const extLeadRead = { id: 101, agent_id: 10, project: 'studio-app', title: 'Shipped header fix', status: 'done', mode: 'checklist', agent_role: 'external', agent_name: 'claude:lead10', session_is_external: true, updated: now - 3000, reviewed_at: now - 2000 };
  const bgActive = { id: 200, agent_id: 20, project: 'studio-app', title: 'Background sync worker', session_title: 'Bg Worker', status: 'working', mode: 'direct', agent_role: 'worker', updated: now - 500 };

  // Phase 1: background sibling is working alongside 15 unread done tasks while interactive external lead has 0 unread done tasks
  const stWorking = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [{ slug: 'studio-app', name: 'Studio App', path: '/tmp/studio-app', has_folder: true, lead_agent_id: 0, done_count: 16, unread_done_count: 15 }],
    tasks: [extLeadRoot, extLeadRead, bgActive, ...makeBgDone(15, 201)],
  };
  const lead1 = deriveProjectLead('studio-app', stWorking);
  const proj1 = deriveProjects(stWorking).find(p => p.slug === 'studio-app');
  assert.equal(lead1.leadAgent.key, 'x:claude:lead10', 'active interactive external session must beat working background sibling');
  assert.equal(lead1.leadAgent.unreadDone, 0);
  assert.equal(proj1.unreadDone, 0, 'sidebar unread badge must not spike to 15 from background sibling');

  // Phase 2: background sibling closes its task (status -> done, newest updated) and server transiently reports lead_agent_id: 20 + unread_done_count: 15
  const stClosed = {
    ...stWorking,
    projects: [{ slug: 'studio-app', name: 'Studio App', path: '/tmp/studio-app', has_folder: true, lead_agent_id: 20, done_count: 17, unread_done_count: 16 }],
    tasks: [extLeadRoot, extLeadRead, { ...bgActive, status: 'done', updated: now - 10, reviewed_at: 0 }, ...makeBgDone(15, 201)],
  };
  const lead2 = deriveProjectLead('studio-app', stClosed, [], { preferredAgentKey: 'x:claude:lead10' });
  const proj2 = deriveProjects(stClosed, { preferredProjectSlug: 'studio-app', preferredAgentKey: 'x:claude:lead10' }).find(p => p.slug === 'studio-app');
  assert.equal(lead2.leadAgent.key, 'x:claude:lead10', 'closing a background sibling task must not flip open project focus');
  assert.equal(lead2.leadAgent.unreadDone, 0);
  assert.equal(proj2.unreadDone, 0, 'sidebar unread badge must remain 0 after background sibling closes');

  // Done tab unread count must stay strictly aligned with displayed project Done tasks (never inflated by stale/sibling projMeta.unread_done_count)
  const shellHtml = renderCalmRailShellHtml({
    state: stClosed,
    ui: { route: 'agent', projectSlug: 'studio-app', agentKey: 'x:claude:lead10', agentTaskFilter: 'done' },
    projects: deriveProjects(stClosed, { preferredProjectSlug: 'studio-app', preferredAgentKey: 'x:claude:lead10' }),
    views: [], market: [], esc,
  });
  assert.ok(shellHtml.includes('<span>Done</span></button>') && !shellHtml.includes('v5-fbtn-unread') && !shellHtml.includes('data-v5-mark-all-read="1"'), 'Done tab must show 0 unread matching displayed project Done tasks');
  assert.ok(shellHtml.includes('Shipped header fix') && !shellHtml.includes('Background task 1'));

  // Phase 3: when interactive lead itself has 2 unread done tasks, both sidebar and Done tab accurately reflect 2
  const stLeadUnread = {
    ...stClosed,
    tasks: [
      extLeadRoot,
      { ...extLeadRead, reviewed_at: 0 },
      { id: 102, agent_id: 10, project: 'studio-app', title: 'Polished diff view', status: 'done', mode: 'checklist', agent_role: 'external', agent_name: 'claude:lead10', session_is_external: true, updated: now - 100, reviewed_at: 0 },
      { ...bgActive, status: 'done', updated: now - 10, reviewed_at: 0 },
      ...makeBgDone(15, 201),
    ],
  };
  const proj3 = deriveProjects(stLeadUnread, { preferredProjectSlug: 'studio-app', preferredAgentKey: 'x:claude:lead10' }).find(p => p.slug === 'studio-app');
  const shell3 = renderCalmRailShellHtml({
    state: stLeadUnread,
    ui: { route: 'agent', projectSlug: 'studio-app', agentKey: 'x:claude:lead10', agentTaskFilter: 'done' },
    projects: [proj3], views: [], market: [], esc,
  });
  assert.equal(proj3.unreadDone, 2);
  assert.ok(shell3.includes('<span>Done</span><span class="v5-fbtn-unread" aria-label="2 unread">2</span>'));
});

test('Web Settings dynamically renders boolean toggles from /api/settings/catalog without duplicating hardcoded cards', () => {
  const catalog = {
    settings: [
      { key: 'autonomy_mode', title: 'Autonomy Level', section: 'general', kind: 'select', current: 'standard' },
      { key: 'approval_policy:git_push', title: 'Auto-Approve Git Push', section: 'general', kind: 'toggle', current: false },
      { key: 'developer_mode', title: 'Developer Mode', section: 'advanced', kind: 'toggle', current: false },
      { key: 'anti_slop_ui_verification', title: 'UI Craft Verification', summary: 'Verify layout, contrast, and spacing before completing UI tasks.', section: 'general', kind: 'toggle', current: true },
      { key: 'index_my_life_enabled', title: 'Background Indexing', summary: 'Keep personal context fresh.', section: 'rules', kind: 'toggle', current: false },
      { key: 'custom_quality_gate', title: 'Custom Gate', summary: 'Unknown section falls back to general.', section: 'quality', kind: 'toggle', current: true },
    ],
  };
  const baseArgs = { state: { nodes: [], rules: [], autonomy_mode: 'standard', approval_policies: [] }, settingsCatalog: catalog, accountList: [], sources: [], ago: () => 'now', esc };
  const genHtml = devicesPageHtml({ ...baseArgs, settingsTab: 'general' });
  assert.ok(genHtml.includes('data-setting-key="anti_slop_ui_verification"') && genHtml.includes('UI Craft Verification') && genHtml.includes('aria-checked="true"') && genHtml.includes("toggleCatalogSetting('anti_slop_ui_verification',false,this)"), 'general tab must dynamically render anti_slop_ui_verification toggle');
  assert.ok(genHtml.includes('data-setting-key="custom_quality_gate"'), 'unknown catalog sections must fall back cleanly to general');
  assert.ok(!genHtml.includes('data-setting-key="approval_policy:git_push"') && !genHtml.includes('data-setting-key="developer_mode"') && !genHtml.includes('data-setting-key="index_my_life_enabled"'), 'dedicated and other-section keys must not duplicate in general');
  const rulesHtml = devicesPageHtml({ ...baseArgs, settingsTab: 'rules' });
  assert.ok(rulesHtml.includes('data-setting-key="index_my_life_enabled"') && rulesHtml.includes('aria-checked="false"') && rulesHtml.includes("toggleCatalogSetting('index_my_life_enabled',true,this)"));
  const indexSrc = fs.readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  assert.ok(indexSrc.includes("api('/api/settings/catalog')") && indexSrc.includes('toggleCatalogSetting') && indexSrc.includes("api('/api/settings/apply'"), 'index.html must fetch /api/settings/catalog and apply toggles via /api/settings/apply');
});

test('Open task from approval reliably opens Task Detail overlay on same project or unlisted task and collapses expanded approval state', () => {
  const now = 1_776_900_000_000;
  const st = {
    now,
    projects: [{ slug: 'studio', name: 'Studio', path: '/tmp/studio', has_folder: true }],
    approvals: [
      { id: 'apr-same', task_id: 601, project: 'studio', task_title: 'Update nav spacing', summary: 'Push branch', purpose: 'Verify staging deploy', at: now - 1000 },
      { id: 'apr-unlisted', task_id: 699, project: 'studio', task_title: 'Archived worker task', summary: 'Run migration', purpose: 'Apply schema patch', at: now - 500 },
    ],
    apps: [], always_on_agents: [], objects: [], nodes: [],
    tasks: [
      { id: 601, agent_id: 10, project: 'studio', title: 'Update nav spacing', status: 'needs', has_pending_approval: true, updated: now - 1000 },
    ],
  };
  let htmlNow = '';
  const fetched = [];
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener() {},
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  globalThis.__hiveExpandedApprovals = new Set(['apr-same', 'apr-unlisted']);
  try {
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async () => ({ ok: true, log: [], subagents: [], prompts: [] }),
      esc, byId: () => byId, getState: () => st,
      tick: async () => {}, fetchOutcome: id => fetched.push(id),
      renderSessionLogs: () => '',
      renderTaskOutcome: t => `<div class="task-ws">Outcome for ${t.id}: ${esc(t.title || '')}</div>`,
      renderApprovals: aps => aps.map(a => `<div class="banner approval${globalThis.__hiveExpandedApprovals.has(a.id) ? ' is-expanded' : ''}" data-id="${esc(a.id)}">${esc(a.summary)}</div>`).join(''),
      renderSettingsBody: () => '',
    });
    // 1. Already viewing the project -> clicking Open task opens task detail overlay AND collapses expanded approval state
    ctl.openProject('studio');
    assert.ok(htmlNow.includes('data-id="apr-same"') && htmlNow.includes('is-expanded'));
    ctl.openTask(601, { fromApproval: 'apr-same' });
    assert.ok(htmlNow.includes('id="v5-task-canvas"') && htmlNow.includes('data-v5-task-canvas="601"'), 'Open task must open Task Detail canvas even when already viewing that project');
    assert.ok(!globalThis.__hiveExpandedApprovals.has('apr-same') && !htmlNow.includes('is-expanded'), 'opening task from approval must collapse expanded approval state');
    assert.ok(htmlNow.includes('Outcome for 601: Update nav spacing') && fetched.includes(601));

    // 2. Approval referencing a task NOT present in state.tasks still opens Task Detail cleanly instead of "Task not found."
    ctl.openTask(699, { fromApproval: 'apr-unlisted' });
    assert.ok(htmlNow.includes('data-v5-task-canvas="699"') && htmlNow.includes('Outcome for 699: Archived worker task') && htmlNow.includes('Run migration'), 'unlisted approval task must still render detail & approval banner');
    assert.ok(!htmlNow.includes('Task not found.') && !globalThis.__hiveExpandedApprovals.has('apr-unlisted') && fetched.includes(699));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
    globalThis.__hiveExpandedApprovals?.clear?.();
  }
  const indexSrc = fs.readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  assert.ok(indexSrc.includes('openApprovalTask:') && indexSrc.includes('v5.openTask(id, { fromApproval: aprId })'), 'index.html must expose openApprovalTask routing to v5.openTask');
});

test('Task rows omit leading status/check icons across tabs, threads, timeline, and Home while toolbar icon buttons use comfortable sizes', () => {
  const now = 1_776_900_000_000;
  const st = {
    now,
    projects: [{ slug: 'studio', name: 'Studio', path: '/tmp/studio', has_folder: true }],
    approvals: [{ id: 'apr-home', task_id: 701, project: 'studio', summary: 'Approve deploy', at: now - 5000 }],
    apps: [], always_on_agents: [], objects: [], nodes: [],
    tasks: [
      { id: 701, agent_id: 10, project: 'studio', title: 'Pending approval task', status: 'needs', has_pending_approval: true, updated: now - 5000 },
      { id: 702, agent_id: 10, project: 'studio', title: 'Queued setup task', status: 'open', updated: now - 4000 },
      { id: 703, agent_id: 10, project: 'studio', title: 'Active build task', status: 'working', updated: now - 3000 },
      { id: 704, agent_id: 10, project: 'studio', title: 'Completed root task', status: 'done', updated: now - 2000, reviewed_at: 0 },
      { id: 705, agent_id: 10, project: 'studio', title: 'Follow-up child task', status: 'done', followup_to_task_id: 704, updated: now - 1000, reviewed_at: now - 500 },
    ],
  };
  const projects = deriveProjects(st);
  const homeHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home' }, projects, views: [], market: [], esc });
  const homeMain = homeHtml.slice(homeHtml.indexOf('id="v5-main"'));
  assert.ok(!homeMain.includes('class="v5-st') && !homeMain.includes('class="v5-dot'), 'Home Waiting and Ready to review task rows must omit leading status/dot icons');
  assert.ok(homeMain.includes('<span class="v5-trunc">Completed root task</span>'));

  for (const filter of ['not_started', 'in_progress', 'done']) {
    const html = renderCalmRailShellHtml({
      state: st,
      ui: { route: 'agent', projectSlug: 'studio', agentTaskFilter: filter },
      projects, views: [], market: [], expandedThreads: new Set(['704']), esc,
    });
    const mainSlice = html.slice(html.indexOf('id="v5-main"'));
    assert.ok(!mainSlice.includes('class="v5-st') && !mainSlice.includes('class="v5-dot'), `${filter} tab task rows must omit leading status/check icons`);
    assert.ok(mainSlice.includes('data-v5-task="') && mainSlice.includes('"><span class="v5-trunc">'), `${filter} tab rows must start directly with title`);
  }

  const tlHtml = renderPromptTimelineHtml({
    timeline: { prompts: [{ id: 'p-1', who: 'owner', text: 'Run checks', at: now - 6000, tasks: [{ id: 703, title: 'Active build task', status: 'working' }, { id: 704, title: 'Completed root task', status: 'done', unread: true }] }] },
    tasks: st.tasks, allTasks: st.tasks, projects: st.projects, now, esc,
  });
  assert.ok(tlHtml.includes('data-v5-task="703" title="Active build task"><span class="v5-trunc">Active build task</span>'), 'Prompt timeline active task row must start cleanly with title');
  assert.ok(tlHtml.includes('data-v5-task="704" title="Completed root task"><span class="v5-trunc">Completed root task</span>'), 'Prompt timeline done task row must start cleanly with title');
  assert.ok(!tlHtml.includes('class="v5-st'), 'Prompt timeline task rows must not render leading status icons');

  const stepperHtml = renderUnreadStepperHtml({ total: 3, position: 2, prevId: 701, nextId: 704, prevTip: 'Prev', nextTip: 'Next', curProjLabel: 'Studio' }, esc);
  assert.ok(stepperHtml.includes('width="16" height="16"'), 'unread stepper prev/next chevrons must render at crisp 16px size');
  const ovHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'agent', projectSlug: 'studio', overlayTaskId: 704 }, projects, views: [], market: [], unreadNav: { total: 2, position: 1, prevId: 0, nextId: 701, prevTip: 'Prev', nextTip: 'Next', curProjLabel: 'Studio' }, taskOutcomeHtml: '<div>Done</div>', esc });
  assert.ok(ovHtml.includes('data-v5-rp-toggle="1"') && ovHtml.includes('width="16" height="16"'), 'right-panel toggle & task nav header icons must render at crisp 16px size');

  const v5Css = fs.readFileSync(new URL('./calm-rail-v5.css', import.meta.url), 'utf8');
  assert.ok(v5Css.includes('.v5-ov-step-btn { width:34px; height:32px;'), 'desktop prev/next stepper buttons must be comfortable >= 32px');
  assert.ok(v5Css.includes('.v5-rp-toggle-btn { position:relative; width:34px; height:34px;'), 'desktop right-panel toggle button must be comfortable 34x34');
  assert.ok(v5Css.includes('.v5-ov-step-btn { width:38px; height:36px; }') && v5Css.includes('.v5-ov-step-btn { width:40px; height:38px; }'), 'mobile prev/next stepper buttons must be >= 36px');
  assert.ok(v5Css.includes('.v5-mob-bar .v5-rp-toggle-btn { margin-left:auto; min-width:38px; min-height:38px; width:38px; height:38px; }'), 'mobile right-panel toggle button must be 38x38');
});

test('quoteText works in Task Detail overlay and direct task route, and index.html wires selectionchange + direct Cmd+E quoting', async () => {
  const now = 1_776_900_000_000;
  const st = {
    now, projects: [{ slug: 'studio', name: 'Studio', path: '/tmp/studio', has_folder: true }],
    approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    tasks: [{ id: 801, agent_id: 10, project: 'studio', title: 'Audit metrics', status: 'done', outcome: 'Latency dropped by 40%.', updated: now - 1000, reviewed_at: 0 }],
  };
  let htmlNow = '', focusCount = 0;
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: sel => (sel.includes('#v5-session-inp') ? { focus: () => { focusCount++; } } : null),
    querySelectorAll: () => [], addEventListener() {},
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async () => ({ ok: true, log: [], subagents: [], prompts: [] }),
      esc, byId: () => byId, getState: () => st, tick: async () => {},
      renderSessionLogs: () => '', renderTaskOutcome: t => `<div class="task-ws"><p>${esc(t.outcome)}</p></div>`,
      renderApprovals: () => '', renderSettingsBody: () => '',
    });
    // 1. Task Detail overlay (ui.overlayTaskId > 0) opened from project view
    ctl.openProject('studio');
    ctl.openTask(801);
    assert.ok(htmlNow.includes('data-v5-task-canvas="801"'));
    assert.equal(ctl.quoteText('Latency dropped by 40%.'), true, 'quoteText must succeed in Task Detail overlay');
    assert.ok(htmlNow.includes('Latency dropped by 40%.') && htmlNow.includes('data-v5-q-rm="0"'), 'Task Detail overlay composer must render quoted snippet chip');
    assert.equal(ctl.pickElement({ kind: 'image', tag: 'img', label: 'Hero screenshot', chip: 'Image: Hero screenshot', selector: 'span.ev-shot-wrap', src: '/api/files/hero.png', text: 'Hero screenshot' }), true, 'pickElement (Quote image) must succeed in Task Detail overlay');
    assert.ok(htmlNow.includes('Image: Hero screenshot') && htmlNow.includes('data-v5-el-rm="0"'), 'Task Detail overlay composer must render quoted image chip');
    await new Promise(r => setTimeout(r, 10));
    assert.ok(focusCount >= 2, 'quoteText and pickElement must focus the Task Detail composer');

    // 2. Direct task route (ui.route === 'task', via #task=801)
    globalThis.location.hash = '#task=801';
    ctl.onHash();
    assert.equal(ctl.quoteText('Second detail quote'), true, 'quoteText must succeed on direct ui.route === task');
    assert.ok(htmlNow.includes('Second detail quote') && htmlNow.includes('data-v5-q-rm="1"'), 'direct task route composer must render quoted snippet chip');
    assert.equal(ctl.pickElement({ kind: 'image', tag: 'img', label: 'Lightbox shot', chip: 'Image: Lightbox shot', selector: 'img', src: '/api/files/lb.png', text: 'Lightbox shot' }), true, 'pickElement (Quote image / lightbox) must succeed on direct task route');
    assert.ok(htmlNow.includes('Image: Lightbox shot') && htmlNow.includes('data-v5-el-rm="1"'), 'direct task route composer must render quoted image chip');
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
  const indexSrc = fs.readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  for (const tok of ['#v5-task-canvas', '.v5-overlay', '.v5-outcome', '.task-ws', '.rich-md', 'getQuotableSelection', 'window.getSelection']) {
    assert.ok(indexSrc.includes(tok), `index.html selection/Cmd+E quoting must include ${tok}`);
  }
});

test('Free-text follow-up keeps open question cards visible while option clicks and plain waiting tasks still clear waiting state', async () => {
  const now = 1_776_900_000_000;
  const st = {
    now, projects: [{ slug: 'studio', name: 'Studio', path: '/tmp/studio', has_folder: true }],
    approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    tasks: [
      { id: 811, agent_id: 10, project: 'studio', title: 'Rollout plan', status: 'needs', clarify: { id: 'c-811', question: 'Pick rollout strategy', options: [{ label: 'Canary' }, { label: 'Full' }] }, updated: now - 3000 },
      { id: 812, agent_id: 10, project: 'studio', title: 'Non-blocking check', status: 'needs', clarify: { id: 'c-812', question: 'Confirm later?', non_blocking: true }, updated: now - 2000 },
      { id: 813, agent_id: 10, project: 'studio', title: 'Plain input needed', status: 'needs', need: 'Share target URL', updated: now - 1000 },
    ],
  };
  let htmlNow = '';
  const rootListeners = new Map(), clearedCalls = [], apiCalls = [];
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    const byId = new Map(st.tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async (url, body) => { apiCalls.push({ url, body }); return { ok: true, log: [], subagents: [], prompts: [] }; },
      esc, byId: () => byId, getState: () => st, tick: async () => {},
      markWaitingCleared: ({ taskIds = [] }) => {
        clearedCalls.push([...taskIds]);
        for (const id of taskIds) { const t = byId.get(id); if (t && t.status === 'needs') t.status = 'working'; }
        return clearedCalls.length;
      },
      rollbackWaitingCleared: () => {},
      renderSessionLogs: () => '',
      renderTaskOutcome: t => t.status === 'needs' && t.clarify ? `<section id="inline-decision"><strong>${esc(t.clarify.question)}</strong>${(t.clarify.options || []).map((o, i) => `<button data-option="${i}">${esc(o.label)}</button>`).join('')}</section>` : '<div class="task-ws">Working…</div>',
      renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const submitText = async text => {
      for (const fn of rootListeners.get('submit') || []) {
        await fn({ preventDefault() {}, target: { id: 'v5-session-composer', querySelector: () => ({ value: text }) } });
      }
    };

    // 1. Free-text follow-up on task with open clarify.options card must NOT clear waiting state or hide card
    ctl.openProject('studio');
    ctl.openTask(811);
    assert.ok(htmlNow.includes('Pick rollout strategy') && htmlNow.includes('Canary'));
    await submitText('Can you explain rollback speed for Canary first?');
    assert.equal(clearedCalls.length, 0, 'free-text follow-up must NOT call markWaitingCleared on task with open clarify.options card');
    assert.equal(byId.get(811).status, 'needs', 'task with open question card must stay in needs status on free-text follow-up');
    assert.ok(htmlNow.includes('id="inline-decision"') && htmlNow.includes('Pick rollout strategy'), 'question card must remain visibly rendered after free-text send');
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/811/message'));

    // 2. Free-text follow-up on non_blocking clarify card also preserves card
    ctl.openTask(812);
    await submitText('Adding a note before confirming');
    assert.equal(clearedCalls.length, 0, 'free-text follow-up must NOT clear non_blocking clarify card');
    assert.equal(byId.get(812).status, 'needs');

    // 3. Plain waiting task (no clarify card) STILL clears waiting state optimistically on free-text send
    ctl.openTask(813);
    await submitText('https://example.com');
    assert.deepEqual(clearedCalls, [[813]], 'plain waiting task without question card should still clear waiting state');
    assert.equal(byId.get(813).status, 'working');

    // 4. Actually clicking an option on 811 and sending STILL clears waiting state and posts /clarify
    ctl.openTask(811);
    for (const fn of rootListeners.get('click') || []) {
      await fn({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('[data-option]') ? { dataset: { option: '0' } } : null) } });
    }
    await submitText('');
    assert.deepEqual(clearedCalls.at(-1), [811], 'submitting picked clarify option must clear waiting state');
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/811/clarify' && c.body?.option_index === 0));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('Prompt Timeline scroll stability: overlay restore, prepend offset preservation & bottom-pin on background poll', async () => {
  const now = 1_777_000_000_000;
  const st = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [{ slug: 'hive', name: 'Hive', path: '/tmp/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1 }],
    tasks: [{ id: 1, agent_id: 10, project: 'hive', title: 'Audit scroll stability', status: 'working', updated: now - 1000 }],
  };
  await withFakeDom(async ({ clickAttr, getHtml }) => {
    let scrollEl = null, curHeight = 1400, tlVer = 0;
    const mkSc = () => ({ scrollTop: 0, clientHeight: 500, get scrollHeight() { return curHeight; }, classList: { contains: c => c === 'v5-agent-scroll' } });
    const fakeRoot = globalThis.document.getElementById('v5-root');
    const origSet = Object.getOwnPropertyDescriptor(fakeRoot, 'innerHTML').set;
    Object.defineProperty(fakeRoot, 'innerHTML', { get: () => getHtml(), set(v) { origSet.call(this, v); curHeight = 1400 + (tlVer >= 2 ? 250 : 0) + (v.includes('Earlier prompt') ? 700 : 0); scrollEl = v.includes('v5-agent-scroll') ? mkSc() : null; } });
    fakeRoot.querySelector = sel => (sel === '.v5-agent-scroll' ? scrollEl : null);
    const ctl = createCalmRailV5Controller({
      api: async url => {
        if (url.includes('/timeline?before_at=')) return { project: 'hive', has_more: false, next_before_at: 0, prompts: [{ id: 'req:0', at: now - 600_000, who: 'owner', text: 'Earlier prompt', tasks: [], trace_summary: { has_trace: false } }] };
        if (url === '/api/projects/hive/timeline') {
          tlVer++;
          return { project: 'hive', has_more: true, next_before_at: now - 120_000, prompts: [{ id: 'req:1', at: now - 120_000, who: 'owner', text: 'First', tasks: [], trace_summary: { has_trace: false } }, { id: 'req:2', at: now - 60_000, who: 'owner', text: 'Latest', tasks: [{ id: 1, title: 'Audit scroll stability', status: 'working', updated: now - 1000 }], trace_summary: { has_trace: true, steps: tlVer } }] };
        }
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => new Map(st.tasks.map(t => [t.id, t])), getState: () => st, renderSessionLogs: () => '', renderTaskOutcome: () => '<div>Detail</div>', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('hive'); await new Promise(r => setTimeout(r, 10));
    assert.equal(scrollEl.scrollTop, 1400, 'initial load snaps Prompts to bottom');
    ctl.openTaskOverlay(1); ctl.closeTaskOverlay();
    assert.equal(scrollEl.scrollTop, 1400, 'closing task overlay from bottom restores bottom instead of 0');
    scrollEl.scrollTop = 260; ctl.openTaskOverlay(1); ctl.closeTaskOverlay();
    assert.equal(scrollEl.scrollTop, 260, 'closing task overlay restores exact scrolled-up scrollTop');
    scrollEl.scrollTop = 1350; ctl.sync(); await new Promise(r => setTimeout(r, 10));
    assert.equal(scrollEl.scrollTop, 1650, 'background poll while pinned near bottom stays pinned at new bottom');
    scrollEl.scrollTop = 40; await clickAttr({ v5TlMore: '1' }); await new Promise(r => setTimeout(r, 10));
    assert.equal(scrollEl.scrollTop, 740, 'loading earlier prompts preserves scroll offset by scrollHeight delta');
  });
});
