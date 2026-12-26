import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { renderRichOutcomeHtml, lightboxNativeZoom, clampLightboxPan, zoomLightboxAt, rendersDecisionInline, inlineDecisionCardHtml, selectedChoiceChipHtml, activeDecisionTask , reconcileLogDelivery } from './chat.js';
import { coachLogsHtml, homePageHtml, devicesPageHtml, taskOutcomeWorkspaceHtml, resolveOutcomeRevisionView, syncViewedOutcomeRev, resolveHiveTarget, createFileViewerController } from './panels.js';
import { canonicalProjectSlug, sessionGroupKey, stableSessionTitle, deriveProjectAgents, deriveProjectLead, isSecondaryProjectSubagent, groupProjectAgents, groupProjectTasks, sortSessionSubagents, sessionTransferMeta, taskRowDotClass, deriveProjects, deriveViews, renderCalmRailShellHtml, defaultStructuredAnswers, isStructuredReviewModified, validateStructuredReview, buildStructuredReviewPayload, structuredReviewHtml, bindStructuredReviewHandlers } from './calm-rail-v5.js';

const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

test('renderRichOutcomeHtml renders clickable dark-mode thumbnail galleries and normalizes hive://file links', () => {
  const md = 'Screenshots:\n- [`shot-1.png`](/api/files/9001) — before\n- [`shot-2.png`](/api/files/9002) — after\n- [`local.png`](hive://file?path=%2FUsers%2Fyou%2Fmy%20shot%20%281%29.png&open=1)\n- [`report.pdf`](/api/files/9003)\n- [Rules](hive://knowledge?tab=rules)';
  const html = renderRichOutcomeHtml(md, esc);
  assert.ok(html.includes('class="ev-gallery"') && html.includes('src="/api/files/9001"') && html.includes('src="/api/files/9002"'));
  assert.ok(html.includes("openLightbox('/api/files/9001','shot-1.png')") && html.includes("openLightbox('/api/files/9002','shot-2.png')"));
  assert.ok(!html.includes('src="/api/files/9003"') && !html.includes('src="hive://'));
  assert.ok(html.includes("openHiveTarget('hive:///Users/you/my%20shot%20(1).png')") && html.includes('title="/Users/you/my shot (1).png"') && html.includes("openHiveTarget('hive://knowledge?tab=rules')"));
  const explicitLocal = renderRichOutcomeHtml('![Preview](hive://file?path=%2FUsers%2Fyou%2Fpreview.png)', esc);
  assert.ok(!explicitLocal.includes('<img') && explicitLocal.includes("openHiveTarget('hive:///Users/you/preview.png')"));
  const rawHtmlImg = renderRichOutcomeHtml('<img src="/api/files/9010" alt="Raw shot">\n\nInline <img src="https://example.com/chart.png" alt="Chart"> and <img src="javascript:alert(1)">', esc);
  assert.ok(rawHtmlImg.includes("openLightbox('/api/files/9010','Raw shot')") && rawHtmlImg.includes("openLightbox('https://example.com/chart.png','Chart')") && !rawHtmlImg.includes('javascript:alert(1)\''));
});

test('Lightbox math helpers compute native zoom, clamp pan cleanly, and zoom centered on cursor', () => {
  const big = lightboxNativeZoom({ naturalWidth: 2880, naturalHeight: 1800, viewportWidth: 1440, viewportHeight: 900 });
  assert.ok(Math.abs(big.fitW - 1296) < 0.01 && Math.abs(big.fitH - 810) < 0.01 && big.nativeZoom > 2.2 && big.maxZoom >= 6);
  const small = lightboxNativeZoom({ naturalWidth: 320, naturalHeight: 200, viewportWidth: 1440, viewportHeight: 900 });
  assert.deepEqual([small.fitW, small.fitH, small.nativeZoom, small.maxZoom], [320, 200, 2, 6]);
  assert.deepEqual(clampLightboxPan({ zoom: 1, panX: 120, panY: -80, fitW: 1000, fitH: 600, viewportWidth: 1440, viewportHeight: 900 }), { panX: 0, panY: 0 });
  const cl = clampLightboxPan({ zoom: 2, panX: 9999, panY: -9999, fitW: 1000, fitH: 600, viewportWidth: 1200, viewportHeight: 800 });
  assert.deepEqual(cl, { panX: 400, panY: -200 });
  const zAt = zoomLightboxAt({ zoom: 1, panX: 0, panY: 0, nextZoom: 2, cursorX: 800, cursorY: 500, centerX: 700, centerY: 450, fitW: 1200, fitH: 800, viewportWidth: 1400, viewportHeight: 900, maxZoom: 6 });
  assert.deepEqual(zAt, { zoom: 2, panX: -100, panY: -50 });
  assert.deepEqual(zoomLightboxAt({ zoom: 2, panX: -100, panY: -50, nextZoom: 0.5, cursorX: 800, cursorY: 500, centerX: 700, centerY: 450, fitW: 1200, fitH: 800, viewportWidth: 1400, viewportHeight: 900, maxZoom: 6 }), { zoom: 1, panX: 0, panY: 0 });
});

test('Life Coach Workspace, Logs, and Home render full untruncated replies (>1,500 chars) and support dismiss/reopen', () => {
  const lu = 'Owner:\n\n' + 'Long multi-paragraph scheduling question. '.repeat(48) + 'END_U_WEB';
  const lc = '### 3-Tier Model\n\n- **Tier 1:** ' + 'High-leverage deadlines and clear actions. '.repeat(48) + 'END_C_WEB';
  const logsHtml = coachLogsHtml([{ at: 1000, user: '', coach: lc }, { at: 900, user: lu, coach: lc }], 2000, () => '1m ago', esc);
  assert.ok(lu.length > 1800 && lc.length > 2000 && logsHtml.includes('END_U_WEB') && logsHtml.includes('END_C_WEB') && logsHtml.includes('<h3>3-Tier Model</h3>'));
  const homeHtml = homePageHtml({ state: { approvals: [], always_on_agents: [], life_planner: { mode: 'propose', coach: { last_reply: lc, last_at: 1000, thread: [] }, plan: { items: [] } }, now: 2000 }, sessions: [], auditPlan: null, digestOpen: false, planHidAt: 0, isBgSvc: () => false, waiting: () => false, isScheduled: () => false, fmtSchedule: () => '', isReviewed: () => false, sessionTitle: t => t.title, originPill: () => '', recent: t => t.updated, metaLine: () => '', approvals: () => '', auditPlanHtml: () => '', ago: () => '1m', plural: (n, w) => `${n} ${w}`, esc });
  assert.ok(homeHtml.includes('Latest message from Life Coach') && homeHtml.includes('3-Tier Model'));
  const script = fs.readFileSync(path.join(import.meta.dirname, 'planner.html'), 'utf8').match(/<script>([\s\S]*)<\/script>/)[1];
  const els = {}, drafts = {}; const mk = id => (els[id] ??= { id, innerHTML: '', textContent: '', style: {}, value: '', querySelectorAll: () => [], dataset: {} });
  const ctx = vm.createContext({ window: { hive: { draft: k => drafts[k] || '', saveDraft: (k, v) => { drafts[k] = v; }, clearDraft: k => { delete drafts[k]; }, action() {} }, addEventListener() {} }, document: { getElementById: mk, querySelectorAll: () => [], querySelector: () => null, addEventListener() {}, body: { style: {} } }, innerWidth: 1200, innerHeight: 800, setTimeout() { return 1; }, clearTimeout() {}, setInterval() { return 1; }, structuredClone });
  vm.runInContext(script.replace('/*planner*/{}', JSON.stringify({ lp: { mode: 'propose', coach: { last_reply: lc, last_at: 5000, thread: [{ at: 5000, user: lu, coach: lc }] }, plan: { local_now: '2026-12-25T14:00:00-06:00', items: [] } } })), ctx);
  assert.ok(els['lp-reply-host'].innerHTML.includes('END_C_WEB') && els['lp-reply-host'].innerHTML.includes('<h4>3-Tier Model</h4>'));
  vm.runInContext('dismissCoachReply(5000)', ctx); assert.equal(els['lp-reply-host'].innerHTML, '');
  vm.runInContext(`updatePlanner(${JSON.stringify({ lp: { mode: 'propose', coach: { last_reply: 'Newer coach note', last_at: 6000, thread: [{ at: 6000, user: '', coach: 'Newer coach note' }] }, plan: { local_now: '2026-12-25T14:00:00-06:00', items: [] } } })})`, ctx);
  assert.ok(els['lp-reply-host'].innerHTML.includes('Newer coach note'));
});

test('taskOutcomeWorkspaceHtml preserves existing outcome when working and surfaces active deduplicated subagents', () => {
  const inspected = { id: 2684, title: 'Diagnose plateau', status: 'working', outcome: 'Summary diagnosis', progress: 'Running verification pass', updated: 5000 };
  const det = { id: 2684, outcome: 'Full root-cause diagnosis with metrics and verified fix.', updated: 5000, steps: [
    { id: 1, at: 4000, who: 'subagent', text: JSON.stringify({ id: 'call_1', call_id: 'call_1', name: 'SvelteKit Engineer', status: 'working', prompt: 'Complete Stage 2 SvelteKit SSR migration' }) },
    { id: 2, at: 4500, who: 'subagent', text: JSON.stringify({ id: 'sub-9', call_id: 'call_1', name: 'SvelteKit Engineer', status: 'working', prompt: 'Complete Stage 2 SvelteKit SSR migration', summary: 'Editing src/App.svelte' }) },
    { id: 3, at: 4600, who: 'tool-item', text: '{"tool":"mac_shell"}' },
  ] };
  const html = taskOutcomeWorkspaceHtml({ inspected, det, now: 5000, ago: () => '1m ago', stepInfo: st => ({ kind: 'tool', label: st.text, added: 0, removed: 0 }), esc });
  assert.ok(html.includes('Full root-cause diagnosis with metrics and verified fix.') && html.includes('class="live-prog"') && html.includes('Running verification pass'));
  assert.ok(html.includes('class="sub-live-card"') && html.includes('SvelteKit Engineer') && html.includes('Editing src/App.svelte') && html.includes('Activity &amp; logs</span><i class="badge">2</i>'));
  assert.ok(!html.includes('In progress — updates will appear here.'));
});

test('ask_owner / needs decision cards render inline inside scrollable Task Outcomes without clipping the viewport', () => {
  assert.equal(rendersDecisionInline({ pane: 'dashboard', hasCanvas: true, openPanelTaskId: 42 }), true);
  assert.equal(rendersDecisionInline({ pane: 'dashboard', hasCanvas: false, openPanelTaskId: 42 }), true);
  assert.equal(rendersDecisionInline({ pane: 'dashboard', hasCanvas: false, openPanelTaskId: 0 }), true);
  assert.equal(rendersDecisionInline({ pane: 'dashboard', hasCanvas: true, openPanelTaskId: 0, inFocusSummary: true }), true);
  assert.equal(rendersDecisionInline({ pane: 'dashboard', hasCanvas: true, openPanelTaskId: 0, webReplyOpen: true }), true);
  assert.equal(rendersDecisionInline({ pane: 'dashboard', hasCanvas: true, openPanelTaskId: 0 }), false);
  assert.equal(rendersDecisionInline({ pane: 'chat', hasCanvas: false, openPanelTaskId: 42 }), false);

  const longDraft = '### Draft A\n\n' + 'Full reviewable draft content that must stay readable without viewport clipping. '.repeat(25);
  const inspected = {
    id: 901, title: 'Review grant drafts', status: 'needs', workspace_decision: true, updated: 6000,
    why: 'Awaiting owner approval of drafted answers.', need: 'Review Draft A above and confirm whether to submit.',
    clarify: { task_id: 901, question: 'Review Draft A above and confirm whether to submit.', options: [
      { label: 'Submit as drafted (Recommended)', detail: 'Submit via Safari right away.', recommended: true },
      { label: 'Hold for edits', detail: 'Wait until I send edits.' },
    ] },
  };
  const html = taskOutcomeWorkspaceHtml({
    inspected, det: { id: 901, outcome: longDraft, updated: 6000, steps: [{ id: 1, at: 5000, who: 'agent', text: 'Prepared drafts' }] },
    hasCanvas: true, kept: false, now: 6000, ago: () => 'now', stepInfo: st => ({ label: st.text }), esc,
    inlineDecision: inspected, selectedOptionIndex: 0,
  });
  assert.ok(html.includes('id="inline-decision"') && html.includes('class="inline-decision"') && html.includes('Waiting on your decision'));
  assert.ok(html.includes('class="btn decision-jump"') && html.includes('✓ Choice selected'));
  assert.ok(html.includes('data-option="0" aria-pressed="true"') && html.includes('data-option="1" aria-pressed="false"'));
  assert.ok(html.indexOf('Draft A') < html.indexOf('id="inline-decision"') && html.indexOf('id="inline-decision"') < html.indexOf('Activity &amp; logs'));
  assert.ok(!html.includes('>Waiting on<') && !html.includes('Choose an option below to continue.'));
  const chip = selectedChoiceChipHtml(inspected, 0, esc);
  assert.ok(chip.includes('Selected:') && chip.includes('Submit as drafted (Recommended)') && chip.includes('data-clear-choice="1"'));
  assert.equal(selectedChoiceChipHtml(inspected, null, esc), '');
  assert.ok(inlineDecisionCardHtml({ id: 902, need: 'Reply with your preference' }, null, esc).includes('Waiting on your reply'));

  // #2883: viewing T_other MUST NEVER render T_waiting's decision card inside or over T_other, and mismatched clarify.task_id is rejected.
  const otherTask = { id: 905, title: 'Completed review', status: 'done', outcome: 'All checks passed.', updated: 6200 };
  const leakedTask = { id: 906, title: 'Other wait', status: 'needs', workspace_decision: true, need: 'Own prompt', clarify: { task_id: 901, question: 'Review Draft A?', options: [{ label: 'Submit' }] }, updated: 6100 };
  const byId = new Map([[901, inspected], [905, otherTask], [906, leakedTask]]);
  assert.equal(activeDecisionTask(inspected, otherTask, byId, new Map(), []), null);
  assert.equal(activeDecisionTask(null, otherTask, byId, new Map(), []), null);
  assert.equal(activeDecisionTask(null, leakedTask, byId, new Map(), []), null);
  assert.equal(activeDecisionTask(null, inspected, byId, new Map(), [])?.id, 901);
  const otherHtml = taskOutcomeWorkspaceHtml({
    inspected: otherTask, det: { id: 905, outcome: 'All checks passed.', updated: 6200 },
    hasCanvas: false, kept: false, now: 6200, ago: () => 'now', stepInfo: st => ({ label: st.text }), esc,
    inlineDecision: inspected, selectedOptionIndex: 0,
  });
  assert.ok(otherHtml.includes('All checks passed.') && !otherHtml.includes('id="inline-decision"') && !otherHtml.includes('Review Draft A'));
});

test('#2884 never-override-while-viewing and append-only outcome revision switcher', () => {
  const v1 = { id: 501, rev: 1, at: 100_000, status: 'done', why: '', need: '', outcome: 'First revision findings', outcome_html: '<div>Chart v1</div>', outcome_diff: 'diff --git a/a.js b/a.js\n@@ -1 +1 @@\n-old\n+v1', is_current: false };
  const v2 = { id: 0, rev: 2, at: 400_000, status: 'done', why: '', need: '', outcome: 'Second revision findings', outcome_html: '<div>Chart v2</div>', outcome_diff: 'diff --git a/a.js b/a.js\n@@ -1 +1 @@\n-v1\n+v2', is_current: true };
  const detV1 = { id: 2884, updated: 100_000, outcome: v1.outcome, outcome_html: v1.outcome_html, outcome_diff: v1.outcome_diff, outcome_history: [{ ...v1, id: 0, is_current: true }] };
  const detV2 = { id: 2884, updated: 400_000, outcome: v2.outcome, outcome_html: v2.outcome_html, outcome_diff: v2.outcome_diff, outcome_history: [v1, v2] };
  const viewed = new Map(), inspected = { id: 2884, title: 'Audit metrics', status: 'done', outcome: v2.outcome, updated: 400_000 }, agoFn = (n, t) => (n - t) < 60_000 ? 'now' : `${Math.floor((n - t) / 60_000)}m`;
  assert.deepEqual(syncViewedOutcomeRev(viewed, 2884, detV1, 100_000), { rev: 1, showAll: false });
  assert.deepEqual(syncViewedOutcomeRev(viewed, 2884, detV2, 400_000), { rev: 1, showAll: false });
  const pinned = resolveOutcomeRevisionView(detV2, viewed.get(2884)), latest = resolveOutcomeRevisionView(detV2, { rev: 2, showAll: false }), allV = resolveOutcomeRevisionView(detV2, { rev: 0, showAll: true });
  assert.ok(pinned.displayed?.rev === 1 && pinned.displayed?.outcome === 'First revision findings' && pinned.hasNewer && !pinned.showAll);
  assert.ok(latest.displayed?.rev === 2 && !latest.hasNewer && allV.showAll && !allV.hasNewer && allV.history.map(r => r.rev).join(',') === '1,2');
  const pinnedHtml = taskOutcomeWorkspaceHtml({ inspected, det: detV2, now: 400_000, ago: agoFn, stepInfo: s => ({ label: s.text }), esc, revView: viewed.get(2884) });
  const latestHtml = taskOutcomeWorkspaceHtml({ inspected, det: detV2, now: 400_000, ago: agoFn, stepInfo: s => ({ label: s.text }), esc, revView: { rev: 2, showAll: false } });
  const allHtml = taskOutcomeWorkspaceHtml({ inspected, det: detV2, now: 400_000, ago: agoFn, stepInfo: s => ({ label: s.text }), esc, revView: { rev: 0, showAll: true } });
  const singleHtml = taskOutcomeWorkspaceHtml({ inspected: { ...inspected, updated: 100_000 }, det: detV1, now: 100_000, ago: agoFn, stepInfo: s => ({ label: s.text }), esc, revView: { rev: 1, showAll: false } });
  assert.ok(pinnedHtml.includes('First revision findings') && !pinnedHtml.includes('Second revision findings') && pinnedHtml.includes('New update available') && pinnedHtml.includes('View latest') && pinnedHtml.includes('selectOutcomeRev(2884,2)') && pinnedHtml.includes('class="rev-bar"') && pinnedHtml.includes('All (2)</button>') && pinnedHtml.includes('/api/tasks/2884/outcome/view?rev=501'));
  assert.ok(latestHtml.includes('Second revision findings') && !latestHtml.includes('New update available') && latestHtml.includes('src="/api/tasks/2884/outcome/view"'));
  assert.ok(allHtml.includes('v1 — 5m ago') && allHtml.includes('Latest — now') && !allHtml.includes('·') && allHtml.indexOf('First revision findings') < allHtml.indexOf('Second revision findings') && allHtml.includes('/api/tasks/2884/outcome/view?rev=501'));
  assert.ok(!singleHtml.includes('class="rev-bar"') && !singleHtml.includes('New update available'));
});

test('Unified shell Project -> Agent Session -> Task hierarchy, stable session naming, Subagents, Session Composer & Structured Multi-Field Review', async () => {
  const now = 1_766_700_000_000, state = { now, approvals: [], projects: [{ slug: 'alpha-proj', name: 'Alpha Project', path: '/tmp/alpha' }, { slug: 'beta-proj', name: 'Beta Project', path: '/tmp/beta' }], apps: [{ slug: 'media-studio', title: 'Media Studio', kind: 'addon', description: 'Local media editor' }], objects: [{ id: 11, kind: 'note', title: 'Architecture note', summary: 'Clean obsidian layout', updated: now - 5000 }], tasks: [
    { id: 401, project: 'alpha-proj', session_title: 'Alpha Sprint', title: 'Review external PR', status: 'needs', agent_role: 'external', agent_name: 'codex:a1', agent_id: 7, at: now - 9000, updated: now - 1000 },
    { id: 403, project: '/tmp/alpha', session_title: '', title: 'Fix API retry backoff', status: 'working', agent_role: 'external', agent_name: 'codex:a1', agent_id: 7, has_view: true, at: now - 5000, updated: now - 1500 },
    { id: 404, project: 'alpha-proj', title: 'Approve budget', assignee: 'owner', status: 'open', at: now - 4000, updated: now - 1200 },
    { id: 402, project: 'beta-proj', title: 'Run nightly checks', status: 'working', agent_role: 'worker', agent_id: 8, at: now - 8000, updated: now - 2000 },
    { id: 405, project: 'beta-proj', title: 'Completed report', status: 'done', agent_role: 'worker', agent_id: 8, at: now - 7000, updated: now - 3000, reviewed_at: 0 },
    { id: 406, project: 'beta-proj', title: 'Reviewed report', status: 'done', agent_role: 'worker', agent_id: 8, at: now - 6000, updated: now - 4000, reviewed_at: now - 3500 },
  ], life_planner: { mode: 'propose', plan: { items: [{ kind: 'calendar', title: 'Design critique', start: '2026-12-26T15:00:00Z' }] } } };
  assert.equal(canonicalProjectSlug('/tmp/alpha', state.projects), 'alpha-proj');
  assert.equal(canonicalProjectSlug('Alpha Project', state.projects), 'alpha-proj');
  const projects = deriveProjects(state), views = deriveViews(state);
  const alphaProj = projects.find(p => p.slug === 'alpha-proj'), betaProj = projects.find(p => p.slug === 'beta-proj');
  const { agents: alphaAgents, ownerTasks: alphaOwners } = groupProjectAgents(alphaProj.tasks, state.projects);
  assert.deepEqual([alphaAgents.length, alphaOwners.length, alphaAgents[0].title, alphaAgents[0].tasks.map(t => t.id)], [1, 1, 'Alpha Sprint', [401, 403]]);
  assert.equal(stableSessionTitle([{ id: 10, at: 1000, title: 'Original Session', status: 'done' }, { id: 11, at: 2000, title: 'Later Task', status: 'needs' }]), 'Original Session');
  assert.equal(deriveProjectAgents(betaProj.tasks, state.projects).length, 1);
  assert.equal(deriveProjectAgents([{ id: 501, project: 'beta-proj', title: 'Solo agent', status: 'working', agent_id: 99, updated: now }], state.projects).length, 1);
  const subs = sortSessionSubagents([{ id: 's-done', name: 'Done helper', status: 'done', updated: now }, { id: 's-run', name: 'Live helper', status: 'working', updated: now - 5000 }]);
  assert.deepEqual(subs.map(s => s.id), ['s-run', 's-done']);
  const grp = groupProjectTasks(alphaProj.tasks);
  assert.deepEqual([grp.groups.length, grp.agentCount, grp.groups[0].title, grp.groups[0].tasks.map(t => t.id)], [1, 1, 'Alpha Sprint', [401, 403]]);
  assert.deepEqual([sessionTransferMeta(state.tasks[0]).label, sessionTransferMeta(state.tasks[0]).target, sessionTransferMeta(state.tasks[3]).label, sessionTransferMeta(state.tasks[3]).target], ['Transfer to Hive', 'hive', 'Resume in External Harness', 'external']);
  const checkNoSubs = html => { const rows = html.match(/<(?:button|div)[^>]*class="[^"]*\bv5-(?:row|srow)\b[^"]*"[^>]*>[\s\S]*?<\/(?:button|div)>/g) || []; assert.ok(rows.length > 0); for (const r of rows) assert.ok(!/<(?:small|p)\b|class="[^"]*(?:subtitle|preview)/.test(r)); };
  const homeHtml = renderCalmRailShellHtml({ state, ui: { route: 'home', doneSched: new Set() }, projects, views, market: [], esc });
  const pExt = renderCalmRailShellHtml({ state, ui: { route: 'project', projectSlug: 'alpha-proj' }, projects, views, market: [], esc });
  const aExt = renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: sessionGroupKey(state.tasks[0]), agentTab: 'tasks' }, projects, views, market: [], agentSubagents: subs, sessFollowUps: [{ id: 401, title: 'Review external PR' }], sessAttachments: [{ name: 'shot.png', preview: 'blob:1' }], esc });
  const aSub = renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: sessionGroupKey(state.tasks[0]), agentTab: 'subagents', openSubId: 's-run' }, projects, views, market: [], agentSubagents: subs, openSubTranscript: { loading: false, name: 'Live helper', html: '<div class="msg">Running checks</div>' }, esc });
  const aNat = renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: sessionGroupKey(state.tasks[3]), agentTab: 'tasks' }, projects, views, market: [], esc });
  const taskNeedsHtml = renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 401 }, projects, views, market: [], taskOutcomeHtml: '<section id="inline-decision"><strong>Pick one</strong></section>', sessDraft: 'Draft kept in task', sessQuotes: ['Cited snippet from outcome'], esc });
  const taskDoneHtml = renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 405 }, projects, views, market: [], taskOutcomeHtml: '<div class="task-ws">All done</div>', esc });
  const taskOwnerHtml = renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 404 }, projects, views, market: [], taskOutcomeHtml: '<div class="task-ws">Owner todo</div>', esc });
  const addonsHtml = renderCalmRailShellHtml({ state, ui: { route: 'addons', addonsTab: 'installed' }, projects, views, market: [], esc }), addonsMain = addonsHtml.slice(addonsHtml.indexOf('id="v5-main"'));
  assert.ok((homeHtml.match(/<aside\b/g) || []).length === 1 && homeHtml.includes('id="v5-rail"') && homeHtml.includes('Active tasks') && !homeHtml.includes('Classic layout'));
  assert.ok(pExt.includes('1 agent, 3 tasks') && pExt.includes('data-v5-agent="x:codex:a1"') && pExt.includes('Alpha Sprint') && pExt.includes('Owner tasks') && pExt.includes('Approve budget') && !pExt.includes('·'));
  assert.ok(aExt.includes('data-v5-atab-sess="tasks"') && aExt.includes('Subagents (2)') && aExt.includes('Live App') && aExt.includes('Logs') && aExt.includes('Transfer to Hive') && aExt.includes('Rename session') && aExt.includes('Running subagents') && aExt.includes('Live helper') && aExt.includes('id="v5-session-composer"') && aExt.includes('Image 1') && aExt.includes('Follow up: Review external PR') && !aExt.includes('·'));
  assert.ok(aSub.includes('‹ Subagents') && aSub.includes('Running checks') && aNat.includes('Resume in External Harness'));
  assert.deepEqual([taskRowDotClass(state.tasks[4]), taskRowDotClass(state.tasks[5]), taskRowDotClass(state.tasks[0]), taskRowDotClass({ status: 'needs', needs_is_error: true })], ['v5-dot good', 'v5-dot', 'v5-dot cobalt', 'v5-dot alert']);
  assert.ok(aNat.includes('class="v5-srow" data-v5-task="405"') && aNat.includes('data-v5-task="405" title="Completed report"><span class="v5-dot good">') && aNat.includes('class="v5-srow is-read" data-v5-task="406"') && aNat.includes('data-v5-task="406" title="Reviewed report"><span class="v5-dot">'));
  assert.ok(taskNeedsHtml.includes('data-v5-agent="x:codex:a1"') && !taskNeedsHtml.includes('data-v5-sesstasks') && !taskNeedsHtml.includes('Tasks (2)') && !taskNeedsHtml.includes('id="v5-task-reply"') && taskNeedsHtml.includes('id="v5-decision-reply"') && taskNeedsHtml.includes('id="v5-session-composer"') && taskNeedsHtml.includes('Draft kept in task') && taskNeedsHtml.includes('Cited snippet from outcome'));
  assert.ok(taskDoneHtml.includes('id="v5-session-composer"') && !taskDoneHtml.includes('id="v5-task-reply"') && !taskDoneHtml.includes('id="v5-decision-reply"') && !taskDoneHtml.includes('data-v5-sesstasks'));
  assert.ok(!taskOwnerHtml.includes('id="v5-session-composer"'));
  assert.ok(addonsMain.includes('Media Studio') && !addonsMain.includes('Alpha Project'));
  checkNoSubs(homeHtml); checkNoSubs(pExt); checkNoSubs(aExt); checkNoSubs(addonsHtml);
  const devHtml = devicesPageHtml({ state: { ...state, nodes: [], rules: [] }, settingsTab: 'general', accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(!devHtml.includes('toggleCalmRailV5') && !devHtml.includes('Classic layout') && !devHtml.includes('Interface Layout'));
  const fields = [{ id: 'ring', label: 'Rollout ring', kind: 'choice', default: 'canary', options: [{ value: 'canary', label: 'Canary', recommended: true }, { value: 'prod', label: 'Production' }] }, { id: 'note', label: 'Release note', kind: 'text', default: 'Ready to ship', required: true }, { id: 'notify', label: 'Notify team', kind: 'toggle', default: 'false' }, { id: 'ack', label: 'Checks verified', kind: 'confirm', default: 'true', required: true }], defs = defaultStructuredAnswers(fields), clarify = { id: 'c-2874', task_id: 2874, question: 'Confirm release details', fields }, task = { id: 2874, title: 'Ship v5', status: 'needs', outcome: 'Prepared release candidate.', clarify, updated: 9000 };
  assert.deepEqual([defs, isStructuredReviewModified(fields, defs), isStructuredReviewModified(fields, { ...defs, ring: 'prod' }), validateStructuredReview(fields, defs).valid, validateStructuredReview(fields, { ...defs, note: ' ', ack: false }).missing.map(m => m.id)], [{ ring: 'canary', note: 'Ready to ship', notify: false, ack: true }, false, true, true, ['note', 'ack']]);
  const wsHtml = taskOutcomeWorkspaceHtml({ inspected: task, det: { id: 2874, outcome: 'Prepared release candidate.', updated: 9000 }, now: 9000, ago: () => 'now', stepInfo: s => ({ label: s.text }), esc });
  assert.ok(wsHtml.includes('id="structured-review"') && wsHtml.includes('Approve defaults') && !wsHtml.includes('id="inline-decision"') && wsHtml.indexOf('Prepared release candidate.') < wsHtml.indexOf('id="structured-review"'));
  assert.ok(structuredReviewHtml({ task, clarify, values: { ...defs, ring: 'prod', notify: true }, esc }).includes('Confirm &amp; send') && !taskOutcomeWorkspaceHtml({ inspected: { id: 2875, title: 'Other', status: 'needs', outcome: 'Other.', clarify, updated: 9000 }, det: { id: 2875, outcome: 'Other.', updated: 9000 }, now: 9000, ago: () => 'now', stepInfo: s => ({ label: s.text }), esc }).includes('id="structured-review"'));
  const calls = []; let sent = null;
  bindStructuredReviewHandlers({ api: async (url, body, method) => { calls.push({ url, body, method }); return { ok: true }; }, getClarify: tid => +tid === 2874 ? clarify : null, onSubmitted: (_t, p) => { sent = p; }, note: () => {}, rerender: () => {} });
  globalThis.__hiveSrSet(2874, 'c-2874', 'ring', 'prod'); globalThis.__hiveSrSet(2874, 'c-2874', 'notify', true); await globalThis.__hiveSrSubmit(2874, 'c-2874');
  assert.deepEqual([calls.length, calls[0].url, calls[0].method, calls[0].body.answers, sent], [1, '/api/tasks/2874/clarify', 'POST', { ring: 'prod', note: 'Ready to ship', notify: true, ack: true }, buildStructuredReviewPayload(fields, { ring: 'prod', note: 'Ready to ship', notify: true, ack: true })]);
  assert.ok(calls[0].body.answer.includes('- Rollout ring: Production') && calls[0].body.answer.includes('- Notify team: Yes'));
});

test('reconcileLogDelivery clears queued owner receipts on cached rows and deriveProjectAgents disambiguates collisions + renders subagent model/effort', () => {
  const rows = [
    { id: 10, who: 'owner', at: 1000, text: 'First', delivery: 'queued' },
    { id: 11, who: 'model input', at: 1100, text: 'First' },
    { id: 12, who: 'owner', at: 2000, text: 'Second', delivery: 'queued' },
  ];
  assert.equal(reconcileLogDelivery(rows, { queued_from_at: 2000, delivered_through_id: 11, settled_delivery: '' }), true);
  assert.equal(rows[0].delivery, undefined);
  assert.equal(rows[2].delivery, 'queued');
  assert.equal(reconcileLogDelivery(rows, { queued_from_at: 0, delivered_through_id: 13, settled_delivery: '' }), true);
  assert.equal(rows[2].delivery, undefined);
  const extRows = [{ id: 20, who: 'owner', at: 5000, text: 'Hi', delivery: 'queued' }];
  assert.equal(reconcileLogDelivery(extRows, { queued_from_at: 0, delivered_through_id: 0, settled_delivery: 'read' }), true);
  assert.equal(extRows[0].delivery, 'read');

  const agents = deriveProjectAgents([
    { id: 1, project: 'glyph-studio', title: 'Task A', session_title: 'Glyph Studio Workspace', status: 'working', agent_id: 597, agent_role: 'external', agent_name: 'antigravity:s1', updated: 200 },
    { id: 2, project: 'glyph-studio', title: 'Task B', session_title: 'Glyph Studio Workspace', status: 'done', agent_id: 566, agent_role: 'worker', agent_name: 'antigravity:s1', updated: 100 },
  ], [{ slug: 'glyph-studio', title: 'Glyph Studio' }]);
  assert.deepEqual(agents.map(a => a.title), ['Glyph Studio (Antigravity)', 'Glyph Studio (Hive)']);

  const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const st = {
    now: 5000, projects: [{ slug: 'campus-hub', title: 'campus-hub' }], approvals: [], apps: [], always_on_agents: [],
    tasks: [{ id: 10, project: 'campus-hub', title: 'Campus Enrichment', session_title: 'CampusHub Workspace', status: 'working', agent_id: 550, agent_role: 'worker', agent_name: 'CampusHub', updated: 4900 }],
  };
  const html = renderCalmRailShellHtml({
    state: st, ui: { route: 'agent', agentKey: sessionGroupKey(st.tasks[0]), agentTab: 'tasks' },
    projects: deriveProjects(st), views: [], market: [],
    agentSubagents: [{ id: 'task-99', name: 'Club IG Fetch', status: 'working', model: 'gemini-helium', effort: 'low', updated: 4950 }],
    esc,
  });
  assert.ok(html.includes('Club IG Fetch') && html.includes('gemini-helium, low') && !html.includes('·'));
});

test('renderRichOutcomeHtml routes file://, bare absolute paths, viewable /api/files docs, and baseDir relative links through openHiveTarget', () => {
  const md = [
    '- [RECOMMENDER_DESIGN.md](file:///var/lib/hive/work/1891/enrichment/recommender-and-ontology/RECOMMENDER_DESIGN.md)',
    '- [foo.md](/var/lib/hive/work/1891/foo.md#L12-L20)',
    '- [local.sql](/Users/you/queries/local.sql)',
    '- [notes.md](/api/files/9004-notes.md)',
    '- [`report.pdf`](/api/files/9003)',
  ].join('\n');
  const html = renderRichOutcomeHtml(md, esc);
  assert.ok(html.includes("openHiveTarget('file:///var/lib/hive/work/1891/enrichment/recommender-and-ontology/RECOMMENDER_DESIGN.md')"));
  assert.ok(html.includes('title="/var/lib/hive/work/1891/enrichment/recommender-and-ontology/RECOMMENDER_DESIGN.md"'));
  assert.ok(html.includes("openHiveTarget('/var/lib/hive/work/1891/foo.md#L12-L20')"));
  assert.ok(html.includes("openHiveTarget('/Users/you/queries/local.sql')"));
  assert.ok(html.includes("openHiveTarget('/api/files/9004-notes.md')"));
  assert.ok(html.includes("openHiveTarget('/api/files/9003')"));

  const relMd = 'See [0016_recommender_core.sql](0016_recommender_core.sql), [schema](../db/schema.sql#L5), [Docs](https://example.com), and [Top](#top).';
  const relHtml = renderRichOutcomeHtml(relMd, esc, { baseDir: '/var/lib/hive/work/1891/enrichment/recommender-and-ontology' });
  assert.ok(relHtml.includes("openHiveTarget('/var/lib/hive/work/1891/enrichment/recommender-and-ontology/0016_recommender_core.sql')"));
  assert.ok(relHtml.includes("openHiveTarget('/var/lib/hive/work/1891/enrichment/db/schema.sql#L5')"));
  assert.ok(relHtml.includes('href="https://example.com" target="_blank"') && !relHtml.includes("openHiveTarget('https://example.com')"));
  assert.ok(!relHtml.includes("openHiveTarget('#top')"));
});

test('resolveHiveTarget invokes openFileViewer for file://, hive:///, hive://file?path=, bare paths, and /api/files', () => {
  const opened = [];
  const deps = {
    go() {}, openOrchestrator() {}, openLifePlanner() {}, toggleLearn() {},
    openSingleKbDialog() {}, setSettingsTab() {}, setVaultExpanded() {}, setKbTab() {},
    openFileViewer: p => opened.push(p),
  };
  resolveHiveTarget('file:///var/lib/hive/work/1891/enrichment/recommender-and-ontology/RECOMMENDER_DESIGN.md', deps);
  resolveHiveTarget('hive:///Users/you/my%20doc.md#L10', deps);
  resolveHiveTarget('hive://file?path=%2FUsers%2Fyou%2Fnotes.md&open=1', deps);
  resolveHiveTarget('/var/lib/hive/work/1891/foo.md', deps);
  resolveHiveTarget('/opt/project/README.md', deps);
  resolveHiveTarget('/api/files/9003', deps);
  assert.deepEqual(opened, [
    '/var/lib/hive/work/1891/enrichment/recommender-and-ontology/RECOMMENDER_DESIGN.md',
    '/Users/you/my doc.md#L10',
    '/Users/you/notes.md',
    '/var/lib/hive/work/1891/foo.md',
    '/opt/project/README.md',
    '/api/files/9003',
  ]);
});

test('createFileViewerController renders markdown/code/pdf/html/image/errors and closes cleanly on Escape', async () => {
  const makeEl = () => {
    const listeners = new Map();
    return {
      open: false, hidden: false, textContent: '', innerHTML: '', href: '', download: '', scrollTop: 0, dataset: {}, isConnected: true,
      showModal() { this.open = true; },
      close() { if (this.open) { this.open = false; this.dispatch('close', { target: this }); } },
      addEventListener(type, fn) { (listeners.get(type) || listeners.set(type, []).get(type)).push(fn); },
      dispatch(type, ev) { for (const fn of listeners.get(type) || []) fn(ev); },
    };
  };
  const docListeners = [];
  const origDoc = globalThis.document;
  globalThis.document = {
    addEventListener(type, fn) { if (type === 'keydown') docListeners.push(fn); },
    getElementById() { return null; },
  };
  try {
    const dlg = makeEl(), titleEl = makeEl(), metaEl = makeEl(), bodyEl = makeEl(), modeEl = makeEl(), copyBtn = makeEl(), dlLink = makeEl(), closeBtn = makeEl();
    const lightboxCalls = [];
    const responses = new Map([
      ['/api/file-preview?path=%2Fvar%2Flib%2Fhive%2Fwork%2Fdoc.md', { ok: true, path: '/var/lib/hive/work/doc.md', name: 'doc.md', ext: 'md', size: 120, source: 'server', kind: 'markdown', language: 'markdown', content: '# Title\n\nSee [next](next.sql).', truncated: false, raw_url: '/api/file-preview?path=%2Fvar%2Flib%2Fhive%2Fwork%2Fdoc.md&raw=1' }],
      ['/api/file-preview?path=%2Fvar%2Flib%2Fhive%2Fwork%2Fnext.sql', { ok: true, path: '/var/lib/hive/work/next.sql', name: 'next.sql', ext: 'sql', size: 42, source: 'server', kind: 'code', language: 'sql', content: 'SELECT * FROM items;', truncated: false, raw_url: '/api/file-preview?path=%2Fvar%2Flib%2Fhive%2Fwork%2Fnext.sql&raw=1' }],
      ['/api/file-preview?path=%2Fapi%2Ffiles%2F9001', { ok: true, path: '/api/files/9001', name: 'shot.png', ext: 'png', size: 2048, source: 'files', kind: 'image', language: '', content: null, truncated: false, raw_url: '/api/file-preview?path=%2Fapi%2Ffiles%2F9001&raw=1' }],
      ['/api/file-preview?path=%2Ftmp%2Fpage.html', { ok: true, path: '/tmp/page.html', name: 'page.html', ext: 'html', size: 80, source: 'server', kind: 'html', language: 'html', content: '<h1>Hi</h1>', truncated: false, raw_url: '/api/file-preview?path=%2Ftmp%2Fpage.html&raw=1' }],
    ]);
    const ctl = createFileViewerController({
      dlg, titleEl, metaEl, bodyEl, modeEl, copyBtn, dlLink, closeBtn,
      api: async url => {
        if (!responses.has(url)) throw new Error('File not found on Hive server or connected devices.');
        return responses.get(url);
      },
      renderMd: renderRichOutcomeHtml,
      openLightbox: (src, name) => lightboxCalls.push({ src, name }),
      esc,
    });

    await ctl.open('/var/lib/hive/work/doc.md');
    assert.equal(dlg.open, true);
    assert.equal(titleEl.textContent, 'doc.md');
    assert.equal(modeEl.hidden, false);
    assert.ok(bodyEl.innerHTML.includes('<h1>Title</h1>') && bodyEl.innerHTML.includes("openHiveTarget('/var/lib/hive/work/next.sql')"));
    assert.equal(dlLink.hidden, false);

    // Toggle to Raw mode
    modeEl.dispatch('click', { target: { closest: () => ({ dataset: { fvMode: 'raw' } }) } });
    assert.ok(bodyEl.innerHTML.includes('<pre class="fv-code"><code># Title'));

    // Code file
    await ctl.open('/var/lib/hive/work/next.sql');
    assert.equal(modeEl.hidden, true);
    assert.ok(bodyEl.innerHTML.includes('SELECT * FROM items;'));

    // Sandboxed HTML iframe
    await ctl.open('/tmp/page.html');
    assert.ok(bodyEl.innerHTML.includes('<iframe') && bodyEl.innerHTML.includes('sandbox="allow-scripts allow-popups"'));

    // Image closes viewer and delegates to openLightbox
    await ctl.open('/api/files/9001');
    assert.equal(dlg.open, false);
    assert.deepEqual(lightboxCalls, [{ src: '/api/file-preview?path=%2Fapi%2Ffiles%2F9001&raw=1', name: 'shot.png' }]);

    // 404 error state
    await ctl.open('/tmp/missing.md');
    assert.equal(dlg.open, true);
    assert.ok(bodyEl.innerHTML.includes('File not found') && bodyEl.innerHTML.includes('/tmp/missing.md') && bodyEl.innerHTML.includes('Copy path'));

    // Escape closes viewer and stops immediate propagation
    let prevented = false, stopped = false;
    docListeners.at(-1)({ key: 'Escape', preventDefault() { prevented = true; }, stopImmediatePropagation() { stopped = true; } });
    assert.deepEqual([dlg.open, prevented, stopped], [false, true, true]);
  } finally {
    globalThis.document = origDoc;
  }
});

test('Web single Project Lead, zero subagents on Agents lists, owner/agent task split, and floating Task detail overlay', () => {
  const projects = [{ slug: 'demo-app', title: 'Demo App', path: '/Users/you/demo-app', lead_agent_id: 50, lead_task_id: 901 }];
  const tasks = [
    { id: 901, agent_id: 50, project: 'demo-app', title: 'Ship core API', session_title: 'Demo App', status: 'working', mode: 'direct', has_view: true, updated: 5000 },
    { id: 902, agent_id: 51, project: 'demo-app', title: 'Failed launch_agent worker', status: 'needs', needs_is_error: true, mode: 'direct', updated: 6000 },
    { id: 903, agent_id: 52, project: 'demo-app', parent_task_id: 901, is_subagent: true, title: 'Explicit subagent', status: 'working', mode: 'direct', updated: 7000 },
    { id: 904, agent_id: 50, project: 'demo-app', assignee: 'owner', title: 'Approve App Store metadata', status: 'open', mode: 'checklist', updated: 8000 },
    { id: 905, agent_id: 53, project: 'demo-app', title: 'External breakdown', status: 'done', mode: 'external', updated: 9000 },
  ];
  const state = { now: 10000, projects, tasks, approvals: [], apps: [], always_on_agents: [], objects: [], facts: [] };

  assert.equal(isSecondaryProjectSubagent(tasks[1], projects), true);
  assert.equal(isSecondaryProjectSubagent(tasks[0], projects), false);
  assert.equal(isSecondaryProjectSubagent(tasks[4], projects), false);

  const agents = deriveProjectAgents(tasks.slice(0, 4), projects);
  assert.equal(agents.length, 1);
  assert.equal(agents[0].rep.id, 901);
  assert.deepEqual(agents[0].tasks.map(t => t.id), [901]);

  const lead = deriveProjectLead('demo-app', state, []);
  assert.equal(lead.leadAgent.rep.id, 901);
  assert.deepEqual(lead.leadAgent.tasks.map(t => t.id), [901, 905]);
  assert.ok(lead.secondarySubagents.some(s => s.task_id === 902 || s.taskId === 902) && !lead.secondarySubagents.some(s => s.task_id === 905));
  assert.deepEqual(lead.ownerTasks.map(t => t.id), [904]);

  const derivedProjs = deriveProjects(state);
  const derivedViews = deriveViews(state);
  const html = renderCalmRailShellHtml({
    state,
    ui: { route: 'agent', projectSlug: 'demo-app', agentTab: 'tasks', overlayTaskId: 901, overlayShowLiveApp: false },
    projects: derivedProjs,
    views: derivedViews,
    market: [],
    overlayOutcomeHtml: '<div class="md-body">Verified outcome</div>',
    esc,
  });
  // Renders directly into single Lead Agent tabs, keeps owner tasks separated, and renders floating modal overlay on top of the Tasks list.
  assert.ok(html.includes('Tasks') && html.includes('Subagents') && html.includes('Logs'));
  assert.ok(html.includes('Your tasks') && html.includes('Approve App Store metadata'));
  assert.ok(html.includes('v5-task-modal') && html.includes('Verified outcome') && html.includes('Live App'));
  assert.ok(html.includes('Ship core API'));

  // #3288 Inspecting child_task subagent (even via deep link before live subagents finish loading) stays in Subagents inspector
  const subDeepHtml = renderCalmRailShellHtml({
    state,
    ui: { route: 'agent', projectSlug: 'demo-app', agentTab: 'subagents', openSubId: 'task-903' },
    projects: derivedProjs,
    views: derivedViews,
    market: [],
    agentSubagents: [],
    openSubTranscript: { loading: false, name: 'Explicit subagent', html: '<div class="msg">Scanning files</div>' },
    esc,
  });
  assert.ok(subDeepHtml.includes('data-v5-sub-back="1"') && subDeepHtml.includes('Explicit subagent') && subDeepHtml.includes('Scanning files'), 'deep-linked child_task subagent must stay inside Subagents inspector');
});

test('renderRichOutcomeHtml renders inline & display LaTeX math to native MathML without corrupting code or currency', () => {
  const md = [
    '- Overshoots by **$10^{122}\\times$**, with ($T^{\\text{vac}}_{\\mu\\nu}k^\\mu k^\\nu = 0$) and $M_P^2/L_H^2 \\sim H_0^2 M_P^2$.',
    '- Non-local ($R\\Box^{-2}R$), zero bare $\\Lambda$, evolving $w(z)\\neq -1$, $w=0$, and $\\dot{G}/G$ bounds.',
    '- Budget is $15 to $30 (or $5-$10) while inline code `$x^2$` stays literal, and $x^2$ after $5 still renders.',
    '',
    '$$',
    '\\frac{1}{2} R_{\\mu\\nu} + \\Lambda g_{\\mu\\nu} = \\sqrt{x}',
    '$$',
  ].join('\n');
  const html = renderRichOutcomeHtml(md, esc);
  assert.ok(html.includes('<math ') && html.includes('<msup><mn>10</mn><mrow><mn>122</mn></mrow></msup><mo>×</mo>'), '10^{122}\\times must render MathML superscript + times');
  assert.ok(html.includes('<msubsup><mi>T</mi><mrow><mi>μ</mi><mi>ν</mi></mrow><mrow><mtext>vac</mtext></mrow></msubsup>'), 'tensor with both super- and subscript must emit <msubsup> with sub first');
  assert.ok(html.includes('<msubsup><mi>M</mi><mi>P</mi><mn>2</mn></msubsup>') && html.includes('<mo>∼</mo>'), 'M_P^2 and \\sim must render cleanly');
  assert.ok(html.includes('<msup><mi mathvariant="normal">□</mi><mrow><mo>−</mo><mn>2</mn></mrow></msup>'), '\\Box^{-2} must render box with negative exponent');
  assert.ok(html.includes('<mi mathvariant="normal">Λ</mi>') && html.includes('<mo>≠</mo>') && html.includes('<mover accent="true"><mrow><mi>G</mi></mrow><mo>˙</mo></mover>'), '\\Lambda, \\neq, and \\dot{G} must render cleanly');
  assert.ok(html.includes('class="md-math-block"') && html.includes('<mfrac>') && html.includes('<msqrt>'), 'display $$...$$ block must render fraction and square root');
  assert.ok(html.includes('$15 to $30 (or $5-$10)') && html.includes('<code>$x^2$</code>'), 'currency amounts and inline code must never be parsed as math');
  assert.ok(html.includes('<msup><mi>x</mi><mn>2</mn></msup>'), 'math after currency on same line must still render');
});
