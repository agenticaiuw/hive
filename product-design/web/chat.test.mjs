import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { renderRichOutcomeHtml, renderOwnerMessagePartsHtml, lightboxNativeZoom, clampLightboxPan, zoomLightboxAt, rendersDecisionInline, inlineDecisionCardHtml, selectedChoiceChipHtml, activeDecisionTask, reconcileLogDelivery, stripTrailingEndTurn, foldLogBlocks } from './chat.js';
import { homePageHtml, devicesPageHtml, taskOutcomeWorkspaceHtml, resolveOutcomeRevisionView, syncViewedOutcomeRev, resolveHiveTarget, createFileViewerController } from './panels.js';
import { canonicalProjectSlug, sessionGroupKey, stableSessionTitle, deriveProjectAgents, deriveProjectLead, isSecondaryProjectSubagent, groupProjectAgents, groupProjectTasks, sortSessionSubagents, isSubOwnerWaiting, subNeedsLabel, computeOwnerWaitCount, sessionTransferMeta, sessionRuntimeStatus, taskStatusIconHtml, agentStatusIconHtml, buildTaskFilterTabs, effectiveTaskFilter, deriveProjects, sidebarRowMeta, deriveFolderProjects, deriveStandaloneSessions, deriveViews, renderCalmRailShellHtml, renderRightPanelHtml, extractInteractiveDeliverables, renderInteractiveDeliverablesHtml, createCalmRailV5Controller, defaultStructuredAnswers, isStructuredReviewModified, validateStructuredReview, buildStructuredReviewPayload, structuredReviewHtml, bindStructuredReviewHandlers } from './calm-rail-v5.js';
import './calm-rail-v5-waiting.test.mjs';
import { formatPickedElementChip, formatPickedElementPrompt, sortProjectFiles, buildProjectFileTree, createRightPanelController, normalizeProjectLinks } from './calm-rail-v5-right-panel.js';

const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

test('renderRichOutcomeHtml renders clickable dark-mode thumbnail galleries and normalizes hive://file links', () => {
  const md = 'Screenshots:\n- [`shot-1.png`](/api/files/9001) — before\n- [`shot-2.png`](/api/files/9002) — after\n- [`local.png`](hive://file?path=%2FUsers%2Fyou%2Fmy%20shot%20%281%29.png&open=1)\n- [`report.pdf`](/api/files/9003)\n- [Rules](hive://knowledge?tab=rules)';
  const html = renderRichOutcomeHtml(md, esc);
  assert.ok(html.includes('class="ev-gallery"') && html.includes('src="/api/files/9001"') && html.includes('src="/api/files/9002"'));
  assert.ok(html.includes("openLightbox('/api/files/9001','shot-1.png')") && html.includes("openLightbox('/api/files/9002','shot-2.png')"));
  assert.ok(!html.includes('src="/api/files/9003"') && !html.includes('src="hive://'));
  assert.ok(html.includes("openHiveTarget('hive:///Users/you/my%20shot%20(1).png')") && html.includes('title="/Users/you/my shot (1).png"') && html.includes("openHiveTarget('hive://knowledge?tab=rules')"));
  const explicitLocal = renderRichOutcomeHtml('![Preview](hive://file?path=%2FUsers%2Fyou%2Fpreview.png)', esc);
  assert.ok(explicitLocal.includes('src="/api/file-preview?path=%2FUsers%2Fyou%2Fpreview.png&amp;raw=1"') && explicitLocal.includes("openLightbox('/api/file-preview?path=%2FUsers%2Fyou%2Fpreview.png&amp;raw=1','Preview')"));
  const explicitLocalDoc = renderRichOutcomeHtml('![Notes](hive://file?path=%2FUsers%2Fyou%2Fnotes.txt)', esc);
  assert.ok(!explicitLocalDoc.includes('<img') && explicitLocalDoc.includes("openHiveTarget('hive:///Users/you/notes.txt')"));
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

test('#2884 never-override-while-viewing and unified collapsible earlier updates (no v1/v2 pills or nested cross-task dropdowns)', () => {
  const v1 = { id: 501, rev: 1, at: 100_000, status: 'done', why: '', need: '', outcome: 'First revision findings', outcome_html: '<div>Chart v1</div>', outcome_diff: 'diff --git a/a.js b/a.js\n@@ -1 +1 @@\n-old\n+v1', is_current: false };
  const v2 = { id: 0, rev: 2, at: 400_000, status: 'done', why: '', need: '', outcome: 'Second revision findings', outcome_html: '<div>Chart v2</div>', outcome_diff: 'diff --git a/a.js b/a.js\n@@ -1 +1 @@\n-v1\n+v2', is_current: true };
  const detV1 = { id: 2884, updated: 100_000, outcome: v1.outcome, outcome_html: v1.outcome_html, outcome_diff: v1.outcome_diff, outcome_history: [{ ...v1, id: 0, is_current: true }] };
  const detV2 = { id: 2884, updated: 400_000, outcome: v2.outcome, outcome_html: v2.outcome_html, outcome_diff: v2.outcome_diff, outcome_history: [v1, v2], thread_chain: [{ id: 100, title: 'Other task should never nest', status: 'done', outcome: 'Unrelated task outcome' }], follow_ups: [{ id: 2999, title: 'Follow-up should never nest' }] };
  const viewed = new Map(), inspected = { id: 2884, title: 'Audit metrics', status: 'done', outcome: v2.outcome, updated: 400_000 }, agoFn = (n, t) => (n - t) < 60_000 ? 'now' : `${Math.floor((n - t) / 60_000)}m`;
  assert.deepEqual(syncViewedOutcomeRev(viewed, 2884, detV1, 100_000), { rev: 1, showAll: false });
  assert.deepEqual(syncViewedOutcomeRev(viewed, 2884, detV2, 400_000), { rev: 1, showAll: false });
  const pinned = resolveOutcomeRevisionView(detV2, viewed.get(2884)), latest = resolveOutcomeRevisionView(detV2, { rev: 2, showAll: false });
  assert.ok(pinned.displayed?.rev === 1 && pinned.displayed?.outcome === 'First revision findings' && pinned.hasNewer && !pinned.showAll);
  assert.ok(latest.displayed?.rev === 2 && !latest.hasNewer);
  const pinnedHtml = taskOutcomeWorkspaceHtml({ inspected, det: detV2, now: 400_000, ago: agoFn, stepInfo: s => ({ label: s.text }), esc, revView: viewed.get(2884) });
  const latestHtml = taskOutcomeWorkspaceHtml({ inspected, det: detV2, now: 400_000, ago: agoFn, stepInfo: s => ({ label: s.text }), esc, revView: { rev: 2, showAll: false } });
  const singleHtml = taskOutcomeWorkspaceHtml({ inspected: { ...inspected, updated: 100_000 }, det: detV1, now: 100_000, ago: agoFn, stepInfo: s => ({ label: s.text }), esc, revView: { rev: 1, showAll: false } });
  assert.ok(pinnedHtml.includes('First revision findings') && pinnedHtml.includes('New update available') && pinnedHtml.includes('View latest') && pinnedHtml.includes('selectOutcomeRev(2884,2)') && !pinnedHtml.includes('class="rev-bar"') && !pinnedHtml.includes('All (2)</button>') && pinnedHtml.includes('/api/tasks/2884/outcome/view?rev=501'));
  assert.ok(latestHtml.includes('Second revision findings') && !latestHtml.includes('New update available') && latestHtml.includes('src="/api/tasks/2884/outcome/view"') && latestHtml.includes('Earlier updates') && latestHtml.includes('First revision findings') && !latestHtml.includes('class="rev-bar"') && !latestHtml.includes('Other task should never nest') && !latestHtml.includes('Follow-up should never nest') && !latestHtml.includes('class="thread-stack"'));
  assert.ok(!singleHtml.includes('class="rev-bar"') && !singleHtml.includes('Earlier updates') && !singleHtml.includes('New update available'));
});

test('Unified shell Project -> Agent Session -> Task hierarchy, stable session naming, Subagents, Session Composer & Structured Multi-Field Review', async () => {
  const now = 1_766_700_000_000, state = { now, approvals: [], projects: [{ slug: 'alpha-proj', name: 'Alpha Project', path: '/tmp/alpha' }, { slug: 'beta-proj', name: 'Beta Project', path: '/tmp/beta' }], apps: [{ slug: 'code-atlas', title: 'Code Atlas', kind: 'addon', description: 'Repository dependency map' }], objects: [{ id: 11, kind: 'note', title: 'Architecture note', summary: 'Clean obsidian layout', updated: now - 5000 }], tasks: [
    { id: 401, project: 'alpha-proj', session_title: 'Alpha Sprint', title: 'Review external PR', status: 'needs', agent_role: 'external', agent_name: 'codex:a1', agent_id: 7, at: now - 9000, updated: now - 1000 },
    { id: 403, project: '/tmp/alpha', session_title: '', title: 'Fix API retry backoff', status: 'working', agent_role: 'external', agent_name: 'codex:a1', agent_id: 7, has_view: true, at: now - 5000, updated: now - 1500 },
    { id: 404, project: 'alpha-proj', title: 'Approve budget', assignee: 'owner', status: 'open', at: now - 4000, updated: now - 1200 },
    { id: 402, project: 'beta-proj', title: 'Run nightly checks', status: 'working', agent_role: 'worker', agent_id: 8, device: 'Cloud VM · hive-vm', at: now - 8000, updated: now - 2000 },
    { id: 405, project: 'beta-proj', title: 'Completed report', status: 'done', agent_role: 'worker', agent_id: 8, at: now - 7000, updated: now - 3000, reviewed_at: 0 },
    { id: 406, project: 'beta-proj', title: 'Reviewed report', status: 'done', agent_role: 'worker', agent_id: 8, at: now - 6000, updated: now - 4000, reviewed_at: now - 3500 },
  ] };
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
  assert.deepEqual([sessionTransferMeta(state.tasks[0]).label, sessionTransferMeta(state.tasks[0]).target, sessionTransferMeta(state.tasks[3])], ['Transfer to Hive', 'hive', null]);
  assert.deepEqual(sessionRuntimeStatus(state.tasks[3], [state.tasks[3], state.tasks[4]]), { label: 'Running in Cloud', location: 'Cloud', isCloud: true, isRunning: true, icon: 'cloud', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 901, status: 'working', device: 'Cloud VM · hive-vm → Evan Mac' }), { label: 'Running in Cloud + Mac', location: 'Cloud + Mac', isCloud: true, isRunning: true, icon: 'cloud', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 902, status: 'done', device: 'Cloud VM' }), { label: 'Idle in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'neutral' });
  assert.deepEqual(sessionRuntimeStatus({ id: 903, status: 'queued', nodes: '["vm"]' }), { label: 'Queued in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'neutral' });
  assert.deepEqual(sessionRuntimeStatus({ id: 904, status: 'needs' }, [], { vmConnected: true }), { label: 'Waiting in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'waiting' });
  assert.deepEqual(sessionRuntimeStatus({ id: 905, status: 'needs', needs_is_error: true, device: 'Cloud VM' }), { label: 'Needs attention in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'alert' });
  assert.deepEqual(sessionRuntimeStatus({ id: 906, status: 'working', device: 'This Mac' }), { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 907, status: 'working', agent_role: 'external', device: "Evan's MacBook" }), { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 908, status: 'done', agent_role: 'external' }), { label: 'Idle locally', location: 'Local', isCloud: false, isRunning: false, icon: 'device', tone: 'neutral' });
  const checkNoSubs = html => { const rows = html.match(/<(?:button|div)[^>]*class="[^"]*\bv5-(?:row|srow)\b[^"]*"[^>]*>[\s\S]*?<\/(?:button|div)>/g) || []; assert.ok(rows.length > 0); for (const r of rows) assert.ok(!/<(?:small|p)\b|class="[^"]*(?:subtitle|preview)/.test(r)); };
  const homeHtml = renderCalmRailShellHtml({ state, ui: { route: 'home' }, projects, views, market: [], esc });
  const pExt = renderCalmRailShellHtml({ state, ui: { route: 'project', projectSlug: 'alpha-proj' }, projects, views, market: [], esc });
  const aExt = renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: sessionGroupKey(state.tasks[0]), agentTab: 'tasks' }, projects, views, market: [], agentSubagents: subs, rightPanel: { open: true, tab: 'subagents' }, sessFollowUps: [{ id: 401, title: 'Review external PR' }], sessAttachments: [{ name: 'shot.png', preview: 'blob:1' }], esc });
  const aSub = renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: sessionGroupKey(state.tasks[0]), agentTab: 'tasks', openSubId: 's-run' }, projects, views, market: [], agentSubagents: subs, rightPanel: { open: true, tab: 'subagents' }, openSubTranscript: { loading: false, name: 'Live helper', html: '<div class="msg">Running checks</div>' }, esc });
  const aNat = renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: sessionGroupKey(state.tasks[3]), agentTab: 'tasks' }, projects, views, market: [], esc });
  const taskNeedsHtml = renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 401 }, projects, views, market: [], taskOutcomeHtml: '<section id="inline-decision"><strong>Pick one</strong></section>', sessDraft: 'Draft kept in task', sessQuotes: ['Cited snippet from outcome'], esc });
  const taskDoneHtml = renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 405 }, projects, views, market: [], taskOutcomeHtml: '<div class="task-ws">All done</div>', esc });
  const taskOwnerHtml = renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 404 }, projects, views, market: [], taskOutcomeHtml: '<div class="task-ws">Owner todo</div>', esc });
  const addonsHtml = renderCalmRailShellHtml({ state, ui: { route: 'addons', addonsTab: 'installed' }, projects, views, market: [], esc }), addonsMain = addonsHtml.slice(addonsHtml.indexOf('id="v5-main"'));
  assert.ok((homeHtml.match(/<aside\b/g) || []).length === 1 && homeHtml.includes('id="v5-rail"') && homeHtml.includes('id="v5-home-composer"') && !homeHtml.includes('Active tasks') && !homeHtml.includes('Your tasks') && !homeHtml.includes('Classic layout'));
  assert.ok(pExt.includes('1 agent, 3 tasks') && pExt.includes('data-v5-agent="x:codex:a1"') && pExt.includes('Alpha Sprint') && pExt.includes('Owner tasks') && pExt.includes('Approve budget') && !pExt.includes('·'));
  assert.ok(aExt.includes('data-v5-atab-sess="tasks"') && aExt.includes('data-v5-atab-sess="logs"') && !aExt.includes('data-v5-atab-sess="subagents"') && !aExt.includes('Live App') && !aExt.includes('class="ov-menu"') && !aExt.includes('Running subagents') && aExt.includes('id="v5-rpanel"') && aExt.includes('Subagents (2)') && aExt.includes('Live helper') && aExt.includes('Transfer to Hive') && aExt.includes('id="v5-session-composer"') && aExt.includes('Image 1') && aExt.includes('Follow up: Review external PR') && !aExt.includes('·'));
  assert.ok(aSub.includes('← Subagents') && aSub.includes('Running checks') && !aNat.includes('Resume in External') && !aExt.includes('Resume in External') && aNat.includes('Running in Cloud') && aNat.includes('data-v5-runtime="Cloud"') && !aNat.includes('·') && aExt.includes('Running locally'));
  assert.ok(taskStatusIconHtml({ status: 'working' }).includes('v5-st-spin') && taskStatusIconHtml(state.tasks[4]).includes('v5-st-unread') && taskStatusIconHtml(state.tasks[5]).includes('v5-st-read') && taskStatusIconHtml(state.tasks[0]).includes('v5-st-wait') && taskStatusIconHtml({ status: 'needs', needs_is_error: true }).includes('v5-st-err') && taskStatusIconHtml({ status: 'waiting_on' }).includes('v5-st-dep'));
  assert.ok(aNat.includes('class="v5-srow" data-v5-task="405"') && aNat.includes('data-v5-task="405" title="Completed report"><span class="v5-st v5-st-unread"') && aNat.includes('class="v5-srow is-read" data-v5-task="406"') && aNat.includes('data-v5-task="406" title="Reviewed report"><span class="v5-st v5-st-read"'));
  assert.deepEqual(buildTaskFilterTabs({ total: 5, unread: 1, active: 1, waiting: 0 }), [['all', 'All (5)'], ['unread', 'Unread (1)'], ['active', 'Active (1)']]);
  assert.deepEqual(buildTaskFilterTabs({ total: 4, unread: 0, active: 0, waiting: 0 }), []);
  assert.equal(effectiveTaskFilter('unread', buildTaskFilterTabs({ total: 4, unread: 0, active: 0, waiting: 0 })), 'all');
  assert.ok(taskNeedsHtml.includes('data-v5-agent="x:codex:a1"') && !taskNeedsHtml.includes('data-v5-sesstasks') && !taskNeedsHtml.includes('Tasks (2)') && !taskNeedsHtml.includes('id="v5-task-reply"') && taskNeedsHtml.includes('id="v5-decision-reply"') && taskNeedsHtml.includes('id="v5-session-composer"') && taskNeedsHtml.includes('Draft kept in task') && taskNeedsHtml.includes('Cited snippet from outcome'));
  assert.ok(taskDoneHtml.includes('id="v5-session-composer"') && !taskDoneHtml.includes('id="v5-task-reply"') && !taskDoneHtml.includes('id="v5-decision-reply"') && !taskDoneHtml.includes('data-v5-sesstasks'));
  assert.ok(!taskOwnerHtml.includes('id="v5-session-composer"'));
  assert.ok(addonsMain.includes('Code Atlas') && !addonsMain.includes('Alpha Project'));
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
    rightPanel: { open: true, tab: 'subagents' },
    agentSubagents: [{ id: 'task-99', name: 'Club IG Fetch', status: 'working', model: 'gemini-helium', effort: 'low', updated: 4950 }],
    esc,
  });
  assert.ok(html.includes('id="v5-rpanel"') && html.includes('Club IG Fetch') && html.includes('gemini-helium, low') && !html.includes('·'));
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
    ui: { route: 'agent', projectSlug: 'demo-app', agentTab: 'tasks', overlayTaskId: 901 },
    projects: derivedProjs,
    views: derivedViews,
    market: [],
    rightPanel: { open: true, tab: 'subagents' },
    overlayOutcomeHtml: '<div class="md-body">Verified outcome</div>',
    esc,
  });
  // Renders directly into single Lead Agent tabs (Tasks | Logs only, NO Live App, NO top Subagents), keeps owner tasks separated, and renders floating modal overlay on top of the Tasks list.
  assert.ok(html.includes('data-v5-atab-sess="tasks"') && html.includes('data-v5-atab-sess="logs"') && !html.includes('data-v5-atab-sess="subagents"') && !html.includes('Live App'));
  assert.ok(html.includes('id="v5-rpanel"') && html.includes('data-v5-rptab="subagents"') && html.includes('data-v5-rptab="files"') && html.includes('data-v5-rptab="browser"'));
  assert.ok(html.includes('Your tasks') && html.includes('Approve App Store metadata'));
  assert.ok(html.includes('v5-task-modal') && html.includes('Verified outcome') && !html.includes('data-v5-ov-pane'));
  assert.ok(html.includes('Ship core API'));

  // #3288 Inspecting child_task subagent renders transcript inside right-side Subagents inspector
  const subDeepHtml = renderCalmRailShellHtml({
    state,
    ui: { route: 'agent', projectSlug: 'demo-app', agentTab: 'tasks', openSubId: 'task-903' },
    projects: derivedProjs,
    views: derivedViews,
    market: [],
    rightPanel: { open: true, tab: 'subagents' },
    agentSubagents: [],
    openSubTranscript: { loading: false, name: 'Explicit subagent', html: '<div class="msg">Scanning files</div>' },
    esc,
  });
  assert.ok(subDeepHtml.includes('data-v5-sub-back="1"') && subDeepHtml.includes('Explicit subagent') && subDeepHtml.includes('Scanning files'), 'deep-linked child_task subagent must stay inside right-panel Subagents inspector');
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


test('#3358 Logs view auto-scrolls to latest messages on open and after async fetch, without fighting manual scroll-up', async () => {
  const listeners = new Map();
  const makeScrollEl = (cls, id = '') => ({
    id, scrollTop: 0, scrollHeight: 2400, clientHeight: 500, isConnected: true,
    classList: { contains: c => c === cls },
    innerHTML: '',
  });
  let agentScroll = makeScrollEl('v5-agent-scroll'), mainEl = makeScrollEl('v5-main', 'v5-main');
  let htmlNow = '';
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; },
    set innerHTML(v) {
      htmlNow = v;
      agentScroll = makeScrollEl('v5-agent-scroll');
      mainEl = makeScrollEl('v5-main', 'v5-main');
    },
    contains: () => false,
    querySelector: sel => {
      if (sel === '.v5-agent-scroll') return htmlNow.includes('v5-agent-scroll') ? agentScroll : null;
      if (sel === '#v5-main') return mainEl;
      if (sel === '.v5-shell') return htmlNow.includes('v5-shell') ? {} : null;
      return null;
    },
    querySelectorAll: () => [],
    addEventListener(type, fn) { (listeners.get(type) || listeners.set(type, []).get(type)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location, origRaf = globalThis.requestAnimationFrame;
  globalThis.document = {
    body: { classList: { add() {}, remove() {} }, append() {} },
    activeElement: null,
    getElementById: id => (id === 'v5-root' ? fakeRoot : null),
    addEventListener() {},
    querySelector: () => null,
  };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  globalThis.requestAnimationFrame = fn => fn();
  try {
    let resolveLogs;
    const tasks = [{ id: 10, agent_id: 1, project: 'demo', title: 'Audit logs', session_title: 'Demo', status: 'working', mode: 'direct', updated: 5000 }];
    const byId = new Map(tasks.map(t => [t.id, t]));
    const st = { now: 5000, projects: [{ slug: 'demo', title: 'Demo', lead_agent_id: 1, lead_task_id: 10 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], facts: [] };
    const ctl = createCalmRailV5Controller({
      api: url => url.includes('session=1') ? new Promise(res => { resolveLogs = res; }) : Promise.resolve({}),
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: rows => rows.map(r => `<div class="msg">${esc(r.text)}</div>`).join(''),
      renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openAgent('a:1', 10, 'logs');
    assert.equal(agentScroll.scrollTop, 2400, 'opening Logs tab must jump straight to bottom immediately');
    resolveLogs({ log: [{ id: 1, who: 'owner', text: 'Oldest' }, { id: 2, who: 'agent', text: 'Latest reply' }], subagents: [] });
    await new Promise(r => setTimeout(r, 0));
    assert.ok(htmlNow.includes('Latest reply') && agentScroll.scrollTop === 2400, 'completing async log load must stay pinned at latest message');
    // User scrolls up manually -> subsequent background refresh must respect their scroll position
    agentScroll.scrollTop = 320;
    for (const fn of listeners.get('scroll') || []) fn({ target: agentScroll });
    ctl.render(false);
    assert.equal(agentScroll.scrollTop, 320, 'manual scroll-up in Logs must not be yanked back to bottom');
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc; globalThis.requestAnimationFrame = origRaf;
  }
});


test('#3359 Task detail overlay patches in place without replacing .v5-task-ov-body or resetting scroll/details', () => {
  // Verify patch-in-place preserves the scroll container node and open <details> when ticks fire while reading
  const makeNode = (html = '') => {
    const dets = [{ open: false }];
    return {
      innerHTML: html, outerHTML: html, className: '', scrollTop: 0, scrollHeight: 1600, clientHeight: 400, isConnected: true, dataset: {},
      classList: { contains: () => false },
      querySelector: sel => (sel === '.v5-task-ov-inner' ? innerNode : null),
      querySelectorAll: sel => (sel === 'details' ? dets : []),
      remove() {}, appendChild() {}, cloneNode() { return makeNode(this.innerHTML); },
    };
  };
  let rootHtml = '', replaceCount = 0;
  const ovBody = makeNode('<div class="v5-task-ov-inner">v1</div>');
  const innerNode = makeNode('v1');
  const ovHead = makeNode('Title');
  const ovSlot = makeNode('<div id="v5-task-overlay"></div>');
  const rail = makeNode('rail'), subBar = makeNode('sub'), agScroll = makeNode('scroll'), bgCanvas = makeNode('canvas'), ovComp = makeNode('comp');
  agScroll.querySelector = sel => (sel === '.v5-canvas' ? bgCanvas : null);
  const shell = makeNode('shell');
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return rootHtml; },
    set innerHTML(v) { rootHtml = v; replaceCount += 1; },
    contains: () => false,
    querySelector: sel => ({
      '.v5-shell': rootHtml ? shell : null,
      '#v5-overlay-slot': rootHtml ? ovSlot : null,
      '#v5-rail': rootHtml ? rail : null,
      '.v5-sub-bar': rootHtml ? subBar : null,
      '.v5-agent-scroll': rootHtml ? agScroll : null,
      '.v5-agent-scroll .v5-canvas': rootHtml ? bgCanvas : null,
      '.v5-task-ov-body': rootHtml.includes('v5-task-ov-body') || ovSlot.innerHTML.includes('v5-task-ov-body') ? ovBody : null,
      '.v5-task-ov-head': ovHead,
      '.v5-task-ov-inner': innerNode,
      '.v5-task-modal .v5-composer-dock': ovComp,
    }[sel] || null),
    querySelectorAll: () => [],
    addEventListener() {}, appendChild() {},
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = {
    body: { classList: { add() {}, remove() {} }, append() {} },
    activeElement: null,
    getElementById: id => (id === 'v5-root' ? fakeRoot : null),
    addEventListener() {},
    querySelector: () => null,
    createElement: tag => {
      if (tag !== 'template') return makeNode();
      let tplHtml = '';
      return {
        get innerHTML() { return tplHtml; },
        set innerHTML(v) { tplHtml = v; },
        content: {
          querySelector: sel => {
            if (sel === '.v5-shell') return makeNode('shell');
            if (sel === '#v5-rail') return makeNode('rail-v2');
            if (sel === '.v5-sub-bar') return makeNode('sub');
            if (sel === '.v5-agent-scroll') { const n = makeNode('scroll'); n.querySelector = s2 => (s2 === '.v5-canvas' ? makeNode('canvas-v2') : null); return n; }
            if (sel === '#v5-overlay-slot') return makeNode(tplHtml.includes('v5-task-ov-body') ? '<div class="v5-task-ov-body"></div>' : '');
            if (sel === '.v5-task-ov-head') return makeNode('Title');
            if (sel === '.v5-task-ov-body') { const n = makeNode('ov-body'); n.querySelector = s2 => (s2 === '.v5-task-ov-inner' ? makeNode(tplHtml.includes('UPDATED_OUTCOME') ? 'UPDATED_OUTCOME' : 'INITIAL_OUTCOME') : null); return n; }
            if (sel === '.v5-task-ov-inner') return makeNode(tplHtml.includes('UPDATED_OUTCOME') ? 'UPDATED_OUTCOME' : 'INITIAL_OUTCOME');
            if (sel === '.v5-task-modal .v5-composer-dock') return makeNode('comp');
            return null;
          },
        },
      };
    },
  };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    let outcomeText = 'INITIAL_OUTCOME';
    const tasks = [{ id: 101, agent_id: 1, project: 'demo', title: 'Read report', session_title: 'Demo', status: 'done', mode: 'direct', updated: 5000 }];
    const byId = new Map(tasks.map(t => [t.id, t]));
    const st = { now: 5000, projects: [{ slug: 'demo', title: 'Demo', lead_agent_id: 1, lead_task_id: 101 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], facts: [] };
    const ctl = createCalmRailV5Controller({
      api: async () => ({ log: [], subagents: [] }),
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => outcomeText, renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openAgent('a:1', 101, 'tasks');
    ctl.openTaskOverlay(101);
    const initialReplaces = replaceCount;
    ovBody.scrollTop = 580;
    innerNode.querySelectorAll('details')[0].open = true;
    // Background state poll updates timestamp & rail -> must NOT replace root.innerHTML or reset scrollTop or close <details>
    st.now = 99000;
    outcomeText = 'UPDATED_OUTCOME';
    ctl.render(false);
    assert.equal(replaceCount, initialReplaces, 'background render must patch in place without replacing root.innerHTML');
    assert.equal(ovBody.scrollTop, 580, 'scrollTop on .v5-task-ov-body must remain preserved across live updates');
    assert.equal(innerNode.querySelectorAll('details')[0].open, true, 'expanded <details> inside task overlay must stay open');
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});


test('#3361 Task composer auto-associates sent messages with active task, renders clickable task chip in Logs, and removes Follow up Cmd+R button', async () => {
  // 1. taskOutcomeWorkspaceHtml must NOT include Follow up / ⌘R button (keeps Listen ⌘L + unread toggle)
  const ws = taskOutcomeWorkspaceHtml({
    inspected: { id: 3220, title: 'Merge split session agents', status: 'done', outcome: 'Merged cleanly.', updated: 9000 },
    det: { id: 3220, outcome: 'Merged cleanly.', updated: 9000 },
    now: 9000, ago: () => 'now', stepInfo: s => ({ label: s.text }), esc,
  });
  assert.ok(!ws.includes('followUpPanelTask') && !ws.includes('⌘R') && !ws.includes('Ctrl+R') && !ws.includes('Follow up'), 'Follow up ⌘R button must be removed from Task Outcomes');
  assert.ok(ws.includes('Listen') && (ws.includes('⌘L') || ws.includes('Ctrl+L')), 'Listen shortcut button must remain intact');

  // 2. Task-associated owner message renders clickable ↩ task chip in Logs linking back to task
  const logHtml = renderOwnerMessagePartsHtml('> Follow up on “Merge split session agents”\n\nCheck this button please', esc, { taskId: 3220 });
  assert.ok(logHtml.includes('v5-task-assoc-chip') && logHtml.includes('openPanelTask(3220)') && logHtml.includes('↩') && logHtml.includes('Merge split session agents'), 'Owner message in Logs must display clickable task association chip');

  // 3. Task overlay composer has task-scoped placeholder and auto-sends follows_up_task_id + "> Follow up on “...”"
  const calls = [], listeners = new Map();
  let htmlNow = '';
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (listeners.get(t) || listeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    const tasks = [{ id: 3220, agent_id: 50, project: 'hive', title: 'Merge split session agents', session_title: 'Hive', status: 'done', mode: 'direct', updated: 5000 }];
    const byId = new Map(tasks.map(t => [t.id, t]));
    const st = { now: 5000, projects: [{ slug: 'hive', title: 'Hive', lead_agent_id: 50, lead_task_id: 3220 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], facts: [] };
    const ctl = createCalmRailV5Controller({
      api: async (url, body) => { calls.push({ url, body }); return { ok: true, log: [], subagents: [] }; },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '<div>Outcome</div>', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openAgent('a:50', 3220, 'tasks');
    ctl.openTaskOverlay(3220);
    assert.ok(htmlNow.includes('Reply about this task…') && htmlNow.includes('data-v5-assoc-task="3220"'), 'Task overlay composer must show task-scoped placeholder');
    const inp = { value: 'Can we clean up the top bar?' };
    for (const fn of listeners.get('submit') || []) {
      await fn({ preventDefault() {}, target: { id: 'v5-session-composer', querySelector: () => inp } });
    }
    const msgCall = calls.find(c => c.url === '/api/tasks/3220/message');
    assert.ok(msgCall, 'Message sent from task overlay must target that task');
    assert.equal(msgCall.body.follows_up_task_id, 3220);
    assert.ok(msgCall.body.text.startsWith('> Follow up on “Merge split session agents”\n\nCan we clean up the top bar?'), `Unexpected payload: ${msgCall.body.text}`);
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});


test('#3383 Persistent offscreen file picker survives background renders, supports Home/Session photo attachments & HEIC', async () => {
  const pickerListeners = new Map(), rootListeners = new Map(), appended = [], calls = [];
  const picker = {
    id: 'v5-file-picker', type: 'file', multiple: true, isConnected: true, style: {}, value: '', files: [],
    setAttribute() {},
    addEventListener(t, fn) { (pickerListeners.get(t) || pickerListeners.set(t, []).get(t)).push(fn); },
  };
  let htmlNow = '';
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location, origFR = globalThis.FileReader;
  globalThis.document = {
    body: { classList: { add() {}, remove() {} }, append(el) { appended.push(el); } },
    activeElement: null,
    getElementById: id => (id === 'v5-root' ? fakeRoot : null),
    createElement: tag => (tag === 'input' ? picker : { innerHTML: '', content: { querySelector: () => null } }),
    addEventListener() {}, querySelector: () => null,
  };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  globalThis.FileReader = class { readAsDataURL() { this.result = 'data:image/heic;base64,QUJD'; this.onload(); } };
  try {
    const tasks = [{ id: 10, agent_id: 1, project: 'demo', title: 'Mobile upload', session_title: 'Demo', status: 'working', mode: 'direct', updated: 5000 }];
    const byId = new Map(tasks.map(t => [t.id, t]));
    const st = { now: 5000, projects: [{ slug: 'demo', title: 'Demo', lead_agent_id: 1, lead_task_id: 10 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], facts: [] };
    const ctl = createCalmRailV5Controller({
      api: async (url, body) => { calls.push({ url, body }); return url.startsWith('/api/files') ? { path: '/var/lib/hive/files/999-IMG_001.HEIC' } : { id: 99, ok: true, log: [], subagents: [] }; },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    assert.ok(appended.includes(picker) && picker.style.opacity === '0' && !picker.hidden, 'persistent file picker must live on document.body outside #v5-root without hidden/display:none');
    // Home composer must expose native <label for="v5-file-picker"> attach button
    ctl.render(true);
    assert.ok(htmlNow.includes('for="v5-file-picker"') && htmlNow.includes('data-v5-attach="home"'), 'Home composer must expose mobile-safe attach label');
    // Tap attach on Home -> background render fires while picker is open -> user finishes picking an iPhone HEIC photo -> chip appears & submits cleanly!
    for (const fn of rootListeners.get('pointerdown') || []) fn({ target: { closest: () => ({ dataset: { v5Attach: 'home' } }) } });
    ctl.render(true); // simulates 4s tick while iOS PHPicker is open
    picker.files = [{ name: 'IMG_001.HEIC', type: '', size: 42000 }];
    for (const fn of pickerListeners.get('change') || []) fn({ target: picker });
    assert.ok(htmlNow.includes('Image 1') && htmlNow.includes('data-v5-att-target="home"'), 'HEIC photo with empty MIME type must render Image 1 chip after background render');
    for (const fn of rootListeners.get('submit') || []) {
      await fn({ preventDefault() {}, target: { id: 'v5-home-composer', querySelector: () => ({ value: '' }) } });
    }
    assert.ok(calls.some(c => c.url.startsWith('/api/files?name=IMG_001.HEIC')), 'photo-only submit must upload via /api/files');
    const sessCall = calls.find(c => c.url === '/api/sessions');
    assert.ok(sessCall && sessCall.body.prompt.includes('Attachment: /var/lib/hive/files/999-IMG_001.HEIC'), 'uploaded photo path must be attached to new session prompt');
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc; globalThis.FileReader = origFR;
  }
});

test('#3421/#3422 Always-On agents open consistent full pages and waiting/idle items never inflate Active counts', () => {
  const tasks = [
    { id: 1, agent_id: 10, project: '', title: 'Idle General Session', status: 'idle', mode: 'direct', updated: 5000 },
    { id: 2, agent_id: 11, project: '', title: 'Waiting General Session', status: 'needs', mode: 'direct', updated: 5100 },
    { id: 3, agent_id: 11, project: '', title: 'Owner Draft Task', status: 'needs', assignee: 'owner', mode: 'checklist', updated: 5200 },
    { id: 4, agent_id: 12, project: 'alpha', title: 'Running Alpha Work', status: 'working', mode: 'direct', updated: 5300 },
    { id: 5, agent_id: 12, project: 'alpha', title: 'Queued Alpha Follow-up', status: 'waiting_on', mode: 'checklist', updated: 5250 },
  ];
  const st = {
    now: 6000,
    projects: [{ slug: 'alpha', title: 'Alpha', lead_agent_id: 12, lead_task_id: 4 }],
    tasks, approvals: [], apps: [], objects: [], facts: [],
    always_on_agents: [
      { id: 'consolidation_manager', name: 'Consolidation Manager', status: 'watching', status_label: 'Watching', last_run_at: 5500, pending_events: 3, open_decisions: 1, summary: '2 dupes merged', history: [{ at: 5500, summary_text: '2 dupes merged', llm_error: '' }] },
      { id: 'continuous_indexer', name: 'Index My Life (Continuous)', enabled: true, status: 'watching', status_label: 'Watching', active_task_id: 99, last_run_at: 5800, open_gaps: 1, gaps: [{ id: 1, scope: 'email', summary: 'Sync recent inbox', updated: 5700 }], recent_runs: [{ id: 99, title: 'Index My Life — Incremental sync', status: 'done', updated: 5800 }] },
      { id: 'orchestrator', name: 'Orchestrator', status: 'watching', status_label: 'Watching', last_run_at: 5990, summary: 'Routing ambient requests' },
    ],
  };
  const projects = deriveProjects(st);
  const gen = projects.find(p => p.slug === '');
  const alpha = projects.find(p => p.slug === 'alpha');
  assert.equal(gen.active, 0, 'General with only idle + waiting + owner tasks must have 0 active');
  assert.equal(gen.waiting, 1, 'General waiting count includes non-owner needs task only');
  assert.equal(alpha.active, 1, 'Alpha active count excludes waiting_on tasks');
  const genAgents = deriveProjectAgents(gen.tasks, st.projects);
  assert.equal(genAgents.filter(a => a.active > 0).length, 0, 'Waiting/idle sessions must not appear active');
  assert.equal(genAgents.filter(a => a.waiting > 0).length, 1);

  // Sidebar & Home show Waiting on you only (never Active tasks or Your tasks) and never show "active" for waiting-only General
  const homeHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home' }, projects, views: [], market: [], esc });
  assert.ok(homeHtml.includes('1 waiting') && !homeHtml.includes('2 active'), 'General sidebar badge must say 1 waiting, not 2 active');
  assert.ok(homeHtml.includes('Waiting on you') && homeHtml.includes('id="v5-home-composer"') && !homeHtml.includes('Active tasks') && !homeHtml.includes('Your tasks'), 'Home must show Waiting on you and composer without Active tasks or Your tasks');
  assert.ok(homeHtml.includes('data-v5-route="home"') && /data-v5-route="home"[^>]*>[\s\S]*?<span>Home<\/span><span class="v5-meta">1<\/span>/.test(homeHtml), 'Home sidebar badge must count waiting non-owner items only (1)');

  // Always-On list makes all 3 monitors consistently clickable with data-v5-alwayson
  const aoHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'alwayson' }, projects, views: [], market: [], esc });
  assert.ok(aoHtml.includes('data-v5-alwayson="consolidation_manager"') && aoHtml.includes('data-v5-alwayson="continuous_indexer"') && aoHtml.includes('data-v5-alwayson="orchestrator"'), 'All 3 Always-On agents must use unified clickable full-page triggers');

  // Full-page Always-On detail renders consistently for all 3 monitors
  for (const [id, marker] of [['consolidation_manager', 'data-v5-run-consolidation'], ['continuous_indexer', 'data-v5-run-index-sync'], ['orchestrator', 'data-v5-orch-refresh']]) {
    const det = renderCalmRailShellHtml({ state: st, ui: { route: 'alwayson_agent', alwaysOnId: id }, projects, views: [], market: [], orchestratorLogsHtml: '<div>Orch log</div>', esc });
    assert.ok(det.includes('data-v5-route="alwayson"') && det.includes(marker), `Always-On full page for ${id} must render consistent breadcrumb and controls`);
  }
});

test('#3473/#3474/#3475/#3476 Web UI Redesign: Live App removed, unified right panel, sidebar New Session + Projects|Sessions + Knowledge, right-click context menu & Cloud/Local badges', async () => {
  const now = 1_766_800_000_000;
  const st = {
    now, approvals: [], apps: [], always_on_agents: [], nodes: [],
    projects: [
      { slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, default_nodes: ['vm'], lead_agent_id: 10, lead_task_id: 101 },
      { slug: 'local-tool', name: 'Local Tool', path: '/Users/you/local-tool', has_folder: true, default_nodes: ['mac'] },
      { slug: 'scratch', name: 'Scratch', path: '', has_folder: false },
    ],
    tasks: [
      { id: 101, agent_id: 10, project: 'hive', title: 'Ship web UI', session_title: 'Hive', status: 'working', has_view: true, has_custom_view: true, device: 'Cloud VM', updated: now - 1000 },
      { id: 201, agent_id: 20, project: '', title: 'Quick brainstorm', session_title: 'Brainstorm', status: 'needs', device: 'This Mac', updated: now - 500 },
      { id: 202, agent_id: 21, project: 'scratch', title: 'Scratch notes', session_title: 'Scratchpad', status: 'idle', device: 'Cloud VM', updated: now - 2000 },
    ],
    objects: [
      { id: 1, kind: 'life_goal', title: 'Ship v2', updated: now - 500 },
      { id: 2, kind: 'note', title: 'Architecture', updated: now - 400 },
    ],
  };

  // 1. Model: hasFolder, defaultNodes, deriveFolderProjects, deriveStandaloneSessions
  const allProjs = deriveProjects(st);
  const fProjs = deriveFolderProjects(st);
  const sSess = deriveStandaloneSessions(st);
  assert.deepEqual(fProjs.map(p => p.slug), ['hive', 'local-tool']);
  assert.deepEqual(sSess.map(s => s.title), ['Brainstorm', 'Scratchpad']);
  assert.deepEqual(allProjs.find(p => p.slug === 'hive').defaultNodes, ['vm']);
  assert.equal(allProjs.find(p => p.slug === 'scratch').hasFolder, false);

  // 2. Idle project runtime status uses default_nodes (Cloud vs Mac)
  assert.deepEqual(sessionRuntimeStatus(null, [], { defaultNodes: ['vm'] }), { label: 'Idle in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'neutral' });
  assert.deepEqual(sessionRuntimeStatus(null, [], { defaultNodes: ['mac'] }), { label: 'Idle on Mac', location: 'Mac', isCloud: false, isRunning: false, icon: 'device', tone: 'neutral' });

  // 3. Left sidebar nav order: Home -> Add-ons (NO New Session button), Projects | Sessions toggle, NO Views in rail, Knowledge in footer, Cloud/Local icons
  const views = deriveViews(st);
  const projRailHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'agent', projectSlug: 'hive', agentTab: 'tasks', railTab: 'projects' }, projects: allProjs, views, market: [], esc });
  const railSlice = projRailHtml.slice(projRailHtml.indexOf('id="v5-rail"'), projRailHtml.indexOf('</aside>'));
  assert.ok(railSlice.indexOf('data-v5-route="home"') < railSlice.indexOf('data-v5-route="addons"') && !railSlice.includes('data-v5-route="new_session"') && !railSlice.includes('New Session'));
  assert.ok(railSlice.includes('Projects (2)') && railSlice.includes('Sessions (2)') && railSlice.includes('data-v5-proj="hive"') && railSlice.includes('data-v5-proj="local-tool"'));
  assert.ok(railSlice.includes('>hive<') && railSlice.includes('>local-tool<'), 'folder-backed projects must display exact folder basename only');
  assert.ok(railSlice.includes('data-v5-loc="cloud"') && railSlice.includes('data-v5-loc="local"'));
  assert.ok(!railSlice.includes('<span>Views</span>') && !railSlice.includes('data-v5-view="goals"') && railSlice.includes('data-v5-route="view"') && railSlice.includes('Knowledge'));

  // Sessions tab in rail lists standalone sessions with Cloud/Local icons
  const sessRailHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home', railTab: 'sessions' }, projects: allProjs, views, market: [], esc });
  const sRailSlice = sessRailHtml.slice(sessRailHtml.indexOf('id="v5-rail"'), sessRailHtml.indexOf('</aside>'));
  assert.ok(sRailSlice.includes('data-v5-session="a:20"') && sRailSlice.includes('Brainstorm') && sRailSlice.includes('Scratchpad'));

  // 3b. #3538 Sidebar shows completed task counts (unread done in green, read done muted, never noisy N active)
  const stDone = {
    ...st,
    tasks: [
      ...st.tasks,
      { id: 102, agent_id: 10, project: 'hive', title: 'Unread finished task', status: 'done', updated: now - 400, reviewed_at: 0 },
      { id: 103, agent_id: 10, project: 'hive', title: 'Read finished task', status: 'done', updated: now - 800, reviewed_at: now - 700 },
      { id: 104, agent_id: 11, project: 'local-tool', title: 'Read local task', status: 'done', updated: now - 800, reviewed_at: now - 700 },
    ],
  };
  const doneRailHtml = renderCalmRailShellHtml({ state: stDone, ui: { route: 'home', railTab: 'projects' }, projects: deriveProjects(stDone), views, market: [], esc });
  const doneRail = doneRailHtml.slice(doneRailHtml.indexOf('id="v5-rail"'), doneRailHtml.indexOf('</aside>'));
  assert.ok(doneRail.includes('v5-meta v5-good">1 done</span>') && doneRail.includes('v5-meta">1</span>') && !doneRail.includes(' active</span>'));

  // 4. Top bar has ONLY Tasks | Logs + Panel toggle + Cloud/Local badge, NO Live App, NO top Subagents, NO top ov-menu, NO Open Folder
  const subBarSlice = projRailHtml.slice(projRailHtml.indexOf('class="v5-sub-bar"'), projRailHtml.indexOf('class="v5-agent-wrap"'));
  assert.ok(subBarSlice.includes('data-v5-atab-sess="tasks"') && subBarSlice.includes('data-v5-atab-sess="logs"') && subBarSlice.includes('data-v5-rpanel-toggle="1"') && subBarSlice.includes('data-v5-runtime="Cloud"'));
  assert.ok(!subBarSlice.includes('Live App') && !subBarSlice.includes('Subagents') && !subBarSlice.includes('ov-menu') && !projRailHtml.includes('Open Folder'));
  const idxSrc = fs.readFileSync(path.join(import.meta.dirname, 'index.html'), 'utf8');
  const v5Src = fs.readFileSync(path.join(import.meta.dirname, 'calm-rail-v5.js'), 'utf8');
  assert.ok(!idxSrc.includes('Open Folder') && !v5Src.includes('Open Folder') && !v5Src.includes('Live App'));

  // 5. Knowledge view route renders tabs switching across all derived views
  const viewHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'view', viewId: 'goals' }, projects: allProjs, views, market: [], esc });
  assert.ok(viewHtml.includes('v5-view-tabs') && viewHtml.includes('data-v5-view="goals"') && viewHtml.includes('data-v5-view="notes"'));

  // 6. Right-click context menu (both project and standalone session with Assign folder -> Project)
  const ctxHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home', ctxMenu: { x: 100, y: 120, kind: 'session', taskId: 201, rootTaskId: 201, title: 'Brainstorm', status: 'needs', pinned: false, hasFolder: false } }, projects: allProjs, views, market: [], esc });
  assert.ok(ctxHtml.includes('id="v5-ctx-menu"') && ctxHtml.includes('data-v5-ctx-close="backdrop"') && ctxHtml.includes('Resume session') && ctxHtml.includes('Pin to Home') && ctxHtml.includes('Rename session') && !ctxHtml.includes('Stage in Life Coach') && ctxHtml.includes('Assign folder → Project…') && ctxHtml.includes('Run Local on Mac') && ctxHtml.includes('Hand off to Cloud VM') && ctxHtml.includes('Retire session') && !ctxHtml.includes('Open Folder'));

  // 7. Right-side panel Files tab (Markdown viewer + project files sorting .md first) & Browser tab (Interactive, Machine Code, saved/discovered links, Pick element)
  assert.deepEqual(sortProjectFiles([{ path: '/a/z.js', rel_path: 'z.js' }, { path: '/a/README.md', rel_path: 'README.md' }, { path: '/a/AUDIT.md', rel_path: 'AUDIT.md' }]).map(f => f.name), ['AUDIT.md', 'README.md', 'z.js']);
  const normLinks = normalizeProjectLinks({ saved: [{ id: '1', url: 'https://docs.example.com', title: 'Docs' }], discovered: [{ url: 'https://staging.example.com', title: 'Staging' }, { url: 'https://docs.example.com', title: 'Dup' }] });
  assert.deepEqual([normLinks.saved.length, normLinks.discovered.length], [1, 1]);
  const filesPanelHtml = renderRightPanelHtml({
    open: true, tab: 'files', projectSlug: 'hive', renderMd: renderRichOutcomeHtml, esc,
    fileState: { path: '/Users/you/hive/README.md', mode: 'rendered', data: { path: '/Users/you/hive/README.md', name: 'README.md', kind: 'markdown', size: 2048, source: 'mac', content: '# Hive\n\nSee `AUDIT.md`.', raw_url: '/api/file-preview?path=%2FUsers%2Fyou%2Fhive%2FREADME.md&raw=1' } },
  });
  assert.ok(filesPanelHtml.includes('data-v5-file-mode="rendered"') && filesPanelHtml.includes('data-v5-file-mode="raw"') && filesPanelHtml.includes('Copy path') && filesPanelHtml.includes('Download') && filesPanelHtml.includes('Project files') && filesPanelHtml.includes('<h1>Hive</h1>') && filesPanelHtml.includes('hive-file-link'));

  const brInteractiveHtml = renderRightPanelHtml({
    open: true, tab: 'browser', projectSlug: 'hive', esc,
    browserState: { url: 'http://localhost:3000', mode: 'interactive', pickMode: true, history: ['http://localhost:3000'], historyIdx: 0, links: normLinks },
  });
  assert.ok(brInteractiveHtml.includes('id="v5-browser-frame"') && brInteractiveHtml.includes('/api/browser/proxy?url=http%3A%2F%2Flocalhost%3A3000') && brInteractiveHtml.includes('data-v5-browser-pick="1"') && brInteractiveHtml.includes('aria-pressed="true"') && brInteractiveHtml.includes('Docs') && brInteractiveHtml.includes('Staging') && brInteractiveHtml.includes('Pin'));

  const brMachineHtml = renderRightPanelHtml({
    open: true, tab: 'browser', projectSlug: 'hive', esc,
    browserState: { url: 'http://localhost:3000', mode: 'machine', history: ['http://localhost:3000'], historyIdx: 0, links: normLinks, machine: { png_base64: 'QUJD', layout_text: 'Box[0,0,800,600] Hero' } },
  });
  assert.ok(brMachineHtml.includes('data:image/png;base64,QUJD') && brMachineHtml.includes('Box[0,0,800,600] Hero') && !brMachineHtml.includes('id="v5-browser-frame"'));

  // 8. Picked element formatting and serialization
  const chip = formatPickedElementChip({ tag: 'BUTTON', id: 'submit-btn', className: 'primary wide extra' });
  assert.equal(chip, '<button#submit-btn.primary.wide>');
  const elPrompt = formatPickedElementPrompt({ chip, selector: 'button#submit-btn', url: 'http://localhost:3000', text: 'Save changes' });
  assert.ok(elPrompt.includes('<button#submit-btn.primary.wide>') && elPrompt.includes('button#submit-btn') && elPrompt.includes('http://localhost:3000') && elPrompt.includes('Save changes'));
});

test('#3478 Auto-link mentioned file paths in inline code and prose while skipping URLs, emails, versions, and domains', () => {
  const md = [
    'Checked `ARCHITECTURE_OVERVIEW.md`, `./verify_all.sh`, and `cloud/server/hive/gates.rs:440`.',
    'Also read SYSTEM_DESIGN.md, AUDIT.md, README.md, verify_all.sh, and Exp 20/AUDIT/README.md.',
    'Do not link https://example.com/README.md, dev@example.md, v1.2.3, example.com, hive.dev, my.app, or api.io.',
  ].join('\n');
  const html = renderRichOutcomeHtml(md, esc, { project: 'physics-lab' });
  assert.ok(html.includes('hive://file?path=ARCHITECTURE_OVERVIEW.md&amp;project=physics-lab') && html.includes('<code>ARCHITECTURE_OVERVIEW.md</code></a>'));
  assert.ok(html.includes('hive://file?path=verify_all.sh&amp;project=physics-lab') && html.includes('<code>./verify_all.sh</code></a>'));
  assert.ok(html.includes('hive://file?path=cloud%2Fserver%2Fhive%2Fgates.rs&amp;project=physics-lab#L440') && html.includes('<code>cloud/server/hive/gates.rs:440</code></a>'));
  assert.ok(html.includes('hive://file?path=SYSTEM_DESIGN.md&amp;project=physics-lab'));
  assert.ok(html.includes('hive://file?path=AUDIT.md&amp;project=physics-lab') && html.includes('hive://file?path=README.md&amp;project=physics-lab'));
  assert.ok(html.includes('hive://file?path=Exp%2020%2FAUDIT%2FREADME.md&amp;project=physics-lab'));
  assert.ok(!html.includes('path=https') && !html.includes('path=dev') && !html.includes('path=example.md') && !html.includes('path=example.com') && !html.includes('path=hive.dev') && !html.includes('path=my.app') && !html.includes('path=api.io') && !html.includes('path=v1.2.3'));

  // resolveHiveTarget preserves project query param for openFileViewer
  const calls = [];
  resolveHiveTarget('hive://file?path=Exp%2020%2FAUDIT%2FREADME.md&project=physics-lab#L12', {
    openFileViewer: (p, opts) => calls.push({ p, opts }),
  });
  assert.deepEqual(calls, [{ p: 'Exp 20/AUDIT/README.md#L12', opts: { project: 'physics-lab' } }]);
});

test('#3462/#3475/#3476 Interactive controller: New Session folder-to-project, sidebar context menu actions, and Machine Browser element picker -> composer chip', async () => {
  const rootListeners = new Map(), winListeners = new Map(), apiCalls = [];
  let htmlNow = '';
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; }, set innerHTML(v) { htmlNow = v; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origWin = globalThis.window, origHist = globalThis.history, origLoc = globalThis.location, origPrompt = globalThis.prompt;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.window = { addEventListener(t, fn) { (winListeners.get(t) || winListeners.set(t, []).get(t)).push(fn); } };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  globalThis.prompt = () => '/Users/you/promoted-app';
  try {
    const tasks = [
      { id: 101, agent_id: 10, project: 'hive', title: 'Build UI', session_title: 'Hive', status: 'working', mode: 'direct', updated: 5000 },
      { id: 201, agent_id: 20, project: '', title: 'Quick chat', session_title: 'Quick chat', status: 'idle', mode: 'direct', updated: 4900 },
    ];
    const byId = new Map(tasks.map(t => [t.id, t]));
    const st = { now: 5000, projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 101 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], facts: [] };
    const ctl = createCalmRailV5Controller({
      api: async (url, body, method) => { apiCalls.push({ url, body, method }); return { ok: true, id: 301, slug: 'new-app', log: [], subagents: [] }; },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });

    // 1. Right-click standalone session opens context menu and triggers assign-folder
    for (const fn of rootListeners.get('contextmenu') || []) {
      fn({ preventDefault() {}, clientX: 60, clientY: 80, target: { closest: () => ({ dataset: { v5Session: 'a:20', v5SessionTask: '201' } }) } });
    }
    assert.ok(htmlNow.includes('id="v5-ctx-menu"') && htmlNow.includes('Assign folder → Project…'));
    for (const fn of rootListeners.get('click') || []) {
      await fn({ target: { closest: sel => sel.includes('data-v5-ctx-act') ? { dataset: { v5CtxAct: 'assign-folder' } } : null } });
    }
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/201/assign-folder' && c.body.folder === '/Users/you/promoted-app'));

    // 3. Machine Browser element picker message adds chip to composer and serializes on submit
    ctl.openProject('hive');
    for (const fn of winListeners.get('message') || []) {
      fn({ data: { type: 'hive-element-picked', tag: 'button', id: 'buy', className: 'cta', selector: 'button#buy.cta', url: 'http://localhost:3000', text: 'Buy now' } });
    }
    assert.ok(htmlNow.includes('v5-el-chip') && htmlNow.includes('&lt;button#buy.cta&gt;'));
    for (const fn of rootListeners.get('submit') || []) {
      await fn({ preventDefault() {}, target: { id: 'v5-session-composer', querySelector: () => ({ value: 'Change button color' }) } });
    }
    const msgCall = apiCalls.find(c => c.url === '/api/tasks/101/message');
    assert.ok(msgCall && msgCall.body.text.includes('<button#buy.cta>') && msgCall.body.text.includes('button#buy.cta') && msgCall.body.text.includes('Change button color'));
  } finally {
    globalThis.document = origDoc; globalThis.window = origWin; globalThis.history = origHist; globalThis.location = origLoc; globalThis.prompt = origPrompt;
  }
});

test('#3597 Exact server done_count/unread_done_count in sidebar, 60-row task pagination (Show N more), and no-op 4s poll DOM skip', async () => {
  const now = 1_766_900_000_000;
  // 1. deriveProjects / deriveFolderProjects honor server done_count and unread_done_count when higher than capped task rows
  const tasks = [];
  for (let i = 1; i <= 145; i++) {
    const working = i <= 5;
    const unread = !working && i === 6;
    tasks.push({
      id: 1000 + i, agent_id: 10, project: 'hive', title: `Hive task ${i}`, session_title: 'Hive',
      status: working ? 'working' : 'done', mode: i === 1 ? 'direct' : 'checklist',
      updated: now - i * 60_000 - 10_000, reviewed_at: working || unread ? 0 : (now - i * 30_000),
    });
  }
  tasks.push(
    { id: 2001, agent_id: 20, project: 'capped-read', title: 'Recent read task', session_title: 'Capped', status: 'done', updated: now - 2000, reviewed_at: now - 1000 },
    { id: 3001, agent_id: 30, project: 'local-higher', title: 'Local done 1', session_title: 'Local', status: 'done', updated: now - 3000, reviewed_at: 0 },
    { id: 3002, agent_id: 30, project: 'local-higher', title: 'Local done 2', session_title: 'Local', status: 'done', updated: now - 4000, reviewed_at: now - 2000 },
  );
  const st = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], facts: [],
    projects: [
      { slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 10, lead_task_id: 1001, done_count: 412, unread_done_count: 7 },
      { slug: 'capped-read', name: 'Capped Read', path: '/Users/you/capped', has_folder: true, lead_agent_id: 20, lead_task_id: 2001, done_count: 383, unread_done_count: 0 },
      { slug: 'local-higher', name: 'Local Higher', path: '/Users/you/local', has_folder: true, lead_agent_id: 30, lead_task_id: 3001, done_count: 1, unread_done_count: 0 },
    ],
    tasks,
  };
  const allProjs = deriveProjects(st), folderProjs = deriveFolderProjects(st);
  const pHive = folderProjs.find(p => p.slug === 'hive');
  const pCapped = folderProjs.find(p => p.slug === 'capped-read');
  const pLocal = folderProjs.find(p => p.slug === 'local-higher');
  assert.deepEqual([pHive.done, pHive.unreadDone], [412, 7]);
  assert.deepEqual([pCapped.done, pCapped.unreadDone], [383, 0]);
  assert.deepEqual([pLocal.done, pLocal.unreadDone], [2, 1]);
  assert.deepEqual(sidebarRowMeta(pHive), { text: '7 done', dotCls: ' good', metaCls: ' v5-good' });
  assert.deepEqual(sidebarRowMeta(pCapped), { text: '383', dotCls: '', metaCls: '' });
  const railHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home', railTab: 'projects' }, projects: allProjs, views: [], market: [], esc });
  const railSlice = railHtml.slice(railHtml.indexOf('id="v5-rail"'), railHtml.indexOf('</aside>'));
  assert.ok(railSlice.includes('v5-meta v5-good">7 done</span>') && railSlice.includes('hive (7 unread completed, 412 done, 5 running)'));
  assert.ok(railSlice.includes('v5-meta">383</span>') && railSlice.includes('capped (383 done)'));

  // 2. Task list windowing (60 rows + Show N more), filter/route reset, and no-op DOM skip on identical 4s polls
  const rootListeners = new Map();
  let htmlNow = '', replaceCount = 0;
  const fakeRoot = {
    id: 'v5-root', hidden: false,
    get innerHTML() { return htmlNow; },
    set innerHTML(v) { htmlNow = v; replaceCount += 1; },
    contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener(t, fn) { (rootListeners.get(t) || rootListeners.set(t, []).get(t)).push(fn); },
  };
  const origDoc = globalThis.document, origHist = globalThis.history, origLoc = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? fakeRoot : null), addEventListener() {}, querySelector: () => null };
  globalThis.history = { replaceState() {} };
  globalThis.location = { hash: '' };
  try {
    const byId = new Map(tasks.map(t => [t.id, t]));
    const ctl = createCalmRailV5Controller({
      api: async () => ({ ok: true, log: [], subagents: [] }),
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '<div>Outcome</div>', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const countRows = () => (htmlNow.match(/data-v5-task="\d+"/g) || []).length;
    const clickAttr = async dataset => {
      for (const fn of rootListeners.get('click') || []) {
        await fn({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('data-v5-') ? { dataset } : null) } });
      }
    };

    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 0));
    assert.equal(countRows(), 60, 'initial project Tasks canvas must cap rendered task rows at 60');
    assert.ok(htmlNow.includes('data-v5-more-tasks="1"') && htmlNow.includes('Show 85 more'), 'must show Show 85 more button for 145 tasks');

    // 4s state poll with no visual delta must skip root.innerHTML write completely (both sync() and async session poll)
    const writesAfterOpen = replaceCount;
    st.now = now + 4000;
    ctl.sync();
    await new Promise(r => setTimeout(r, 0));
    ctl.render(false);
    assert.equal(replaceCount, writesAfterOpen, '4s state poll with identical shell HTML must skip root.innerHTML write');

    // Clicking Show 85 more reveals 120 rows and updates button to Show 25 more
    await clickAttr({ v5MoreTasks: '1' });
    assert.equal(countRows(), 120);
    assert.ok(htmlNow.includes('data-v5-more-tasks="1"') && htmlNow.includes('Show 25 more'));

    // Clicking Show 25 more reveals all 145 rows and hides pagination button
    await clickAttr({ v5MoreTasks: '1' });
    assert.equal(countRows(), 145);
    assert.ok(!htmlNow.includes('data-v5-more-tasks="1"'));

    // Zero-count Waiting and redundant Done pills are omitted; switching task filter resets limit back to 60
    assert.ok(!htmlNow.includes('data-v5-atfilt="done"') && !htmlNow.includes('data-v5-atfilt="waiting"'), 'filter bar must omit Done and 0-count Waiting tabs');
    await clickAttr({ v5Atfilt: 'active' });
    assert.equal(countRows(), 5);
    await clickAttr({ v5Atfilt: 'all' });
    assert.equal(countRows(), 60);
    assert.ok(htmlNow.includes('Show 85 more'));

    // Navigating to another project and back resets limit to 60
    ctl.openProject('capped-read');
    await new Promise(r => setTimeout(r, 0));
    assert.equal(countRows(), 1);
    assert.ok(!htmlNow.includes('data-v5-more-tasks="1"'));
    ctl.openProject('hive');
    await new Promise(r => setTimeout(r, 0));
    assert.equal(countRows(), 60);
    assert.ok(htmlNow.includes('Show 85 more'));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('#3609 Interactive deliverables: auto-link /app/<slug> & /api/tasks/:id/view, surface deliverable bar in task view, and load internal apps directly in right-panel iframe', () => {
  const outcome = 'Built minimal explainer in `explainer/index.html`, live in Workspace and published at `/app/quantum-gr-explainer` or /api/tasks/3526/view.';
  const mdHtml = renderRichOutcomeHtml(outcome, esc, { project: 'quantum-gr', baseDir: '/Users/you/quantum-gr' });
  assert.ok(mdHtml.includes('href="hive://app/quantum-gr-explainer"'), 'backticked /app/<slug> must auto-link to hive://app/<slug>');
  assert.ok(mdHtml.includes('href="hive://task-view/3526"'), 'bare /api/tasks/:id/view must auto-link to hive://task-view/:id');
  assert.ok(mdHtml.includes('hive://file?path=explainer%2Findex.html'), 'explainer/index.html must auto-link to file viewer');

  const task = { id: 3526, title: 'Build minimal Quantum-GR explainer dashboard', status: 'done', project: 'quantum-gr', agent_id: 628, has_view: true, outcome };
  const items = extractInteractiveDeliverables(task, outcome);
  assert.deepEqual(items.map(i => i.kind), ['app', 'task_view', 'html_file']);
  assert.equal(items[0].target, '/app/quantum-gr-explainer');
  assert.equal(items[1].target, '/api/tasks/3526/view');
  assert.equal(items[2].target, 'explainer/index.html');

  const shell = renderCalmRailShellHtml({
    state: { tasks: [task], projects: [{ slug: 'quantum-gr', name: 'Quantum GR', path: '/tmp/q', has_folder: true, lead_agent_id: 628, lead_task_id: 3526 }], approvals: [], apps: [], now: 10000 },
    ui: { route: 'task', taskId: 3526 },
    taskOutcomeHtml: '<div class="task-ws"><h2 class="task-ws-title">Build minimal Quantum-GR explainer dashboard</h2><div class="md-rich">ok</div></div>',
    esc,
  });
  assert.ok(shell.includes('v5-deliv-bar') && shell.includes('data-v5-browser-open-url="/app/quantum-gr-explainer"') && shell.includes('data-v5-browser-open-url="/api/tasks/3526/view"') && shell.includes('data-v5-open-file="explainer/index.html"'));

  const internalPanel = renderRightPanelHtml({ open: true, tab: 'browser', browserState: { url: '/app/quantum-gr-explainer', mode: 'interactive' }, esc });
  assert.ok(internalPanel.includes('src="/app/quantum-gr-explainer"') && !internalPanel.includes('/api/browser/proxy?url=%2Fapp%2F'), 'internal /app/ URLs must load directly without /api/browser/proxy');

  const externalPanel = renderRightPanelHtml({ open: true, tab: 'browser', browserState: { url: 'https://example.com', mode: 'interactive' }, esc });
  assert.ok(externalPanel.includes('src="/api/browser/proxy?url=https%3A%2F%2Fexample.com"'), 'external URLs must continue using /api/browser/proxy');

  let openedUrl = '';
  resolveHiveTarget('hive://app/quantum-gr-explainer', { openBrowserUrl: u => { openedUrl = u; } });
  assert.equal(openedUrl, '/app/quantum-gr-explainer');
  resolveHiveTarget('hive://task-view/3526', { openBrowserUrl: u => { openedUrl = u; } });
  assert.equal(openedUrl, '/api/tasks/3526/view');
});

test('#3741/#3711 Sidebar vs header isCloud parity on external Mac checklist sessions + unified project naming', () => {
  const now = 1_767_000_000_000;
  // 1. Explicit execution_target takes precedence, session_is_external is recognized, and checklist working task of an external Mac session never falls through to vmConnected/Cloud
  assert.deepEqual(sessionRuntimeStatus({ id: 1, status: 'working', execution_target: 'mac' }, [], { vmConnected: true }), { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 2, status: 'working', execution_target: 'windows' }, [], { vmConnected: true }), { label: 'Running on Windows', location: 'Windows', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 3, status: 'working', execution_target: 'vm' }, [{ id: 4, mode: 'external', status: 'done' }], { vmConnected: true }), { label: 'Running in Cloud', location: 'Cloud', isCloud: true, isRunning: true, icon: 'cloud', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 5, status: 'working', mode: 'checklist', session_is_external: true, device: 'MacBook Pro' }, [], { vmConnected: true }), { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  const ckWorking = { id: 10, agent_id: 42, project: '/Users/you/hive', title: 'Checklist subtask', session_title: 'Divergent Agent Title', status: 'working', mode: 'checklist', device: '', updated: now - 500 };
  const extRoot = { id: 9, agent_id: 42, project: 'hive', title: 'External root', session_title: 'Divergent Agent Title', status: 'done', mode: 'external', agent_role: 'external', agent_name: 'claude:42', device: "Owner's MacBook", updated: now - 2000 };
  const rtMixed = sessionRuntimeStatus(ckWorking, [ckWorking, extRoot], { vmConnected: true });
  assert.deepEqual(rtMixed, { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });

  // 2. Folder-backed project canonicalization & sidebar/header runtime + naming parity
  const projects = [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', vm_path: '/opt/hive', has_folder: true, lead_agent_id: 42, lead_task_id: 9 }];
  assert.equal(canonicalProjectSlug('/Users/you/hive', projects), 'hive');
  assert.equal(canonicalProjectSlug('/opt/hive/', projects), 'hive');
  assert.equal(canonicalProjectSlug('/Users/you/hive/product-design/web', projects), 'hive');
  assert.equal(canonicalProjectSlug('folder:/Users/you/hive', projects), 'hive');
  assert.equal(canonicalProjectSlug('~/hive', projects), 'hive');

  const st = {
    now, projects: [...projects, { slug: '/Users/you/hive', path: '/Users/you/hive' }],
    tasks: [ckWorking, extRoot, { id: 11, agent_id: 99, project: '', title: 'Solo chat', session_title: 'Solo Brainstorm', status: 'idle', mode: 'direct', updated: now - 3000 }],
    nodes: [{ kind: 'vm', seen: now - 1000 }], approvals: [], apps: [], always_on_agents: [], objects: [],
  };
  const derived = deriveProjects(st);
  assert.equal(derived.filter(p => p.hasFolder).length, 1, 'duplicate raw folder-path project must fold into canonical slug');
  const html = renderCalmRailShellHtml({ state: st, ui: { route: 'agent', projectSlug: 'hive', agentTab: 'tasks', railTab: 'projects' }, projects: derived, views: [], market: [], esc });
  const railSlice = html.slice(html.indexOf('id="v5-rail"'), html.indexOf('</aside>'));
  const mainSlice = html.slice(html.indexOf('id="v5-main"'));
  assert.ok(railSlice.includes('data-v5-proj="hive"') && railSlice.includes('data-v5-loc="local"') && !railSlice.includes('data-v5-loc="cloud"'), 'sidebar project icon must match local Mac lead and never show Cloud');
  assert.ok(mainSlice.includes('data-v5-runtime="Mac"') && mainSlice.includes('Running on Mac'), 'header runtime pill must match sidebar');
  assert.ok(mainSlice.includes('<span class="v5-crumb-cur" title="hive">hive</span>') && !mainSlice.includes('<h1 class="v5-h1">') && !mainSlice.includes('v5-sess-meta') && !mainSlice.includes('Divergent Agent Title'), 'folder-backed named project must show exact folder basename in breadcrumb without repeating H1 title or subtitle header');
  assert.ok(mainSlice.includes('data-v5-add-proj-owner="1"') && mainSlice.includes('Agent tasks'), 'named project lead page must keep Agent tasks header and + Your task control');
  const emptyProjSt = { ...st, projects: [{ slug: 'emptyproj', name: 'Empty Project', path: '/Users/you/emptyproj', has_folder: true }], tasks: [] };
  const emptyProjHtml = renderCalmRailShellHtml({ state: emptyProjSt, ui: { route: 'agent', projectSlug: 'emptyproj', agentTab: 'tasks', railTab: 'projects' }, projects: deriveProjects(emptyProjSt), views: [], market: [], esc });
  const emptyMainSlice = emptyProjHtml.slice(emptyProjHtml.indexOf('id="v5-main"'));
  assert.ok(emptyMainSlice.includes('<span class="v5-crumb-cur" title="emptyproj">emptyproj</span>') && !emptyMainSlice.includes('<h1 class="v5-h1">') && !emptyMainSlice.includes('Lead agent') && emptyMainSlice.includes('Agent tasks') && emptyMainSlice.includes('data-v5-add-proj-owner="1"'), 'empty named project lead page must omit redundant H1 title and Lead agent subtitle while keeping breadcrumb and + Your task');
  const soloHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'agent', agentKey: 'a:99', agentTab: 'tasks' }, projects: derived, views: [], market: [], esc });
  assert.ok(soloHtml.includes('<h1 class="v5-h1">Solo Brainstorm</h1>'), 'standalone sessions must keep agent.title as header H1');
});

test('#3710/#3672 One-click Mark all read + Transfer to Cloud live progress indicator and state transition', async () => {
  const rootListeners = new Map(), apiCalls = [];
  let htmlNow = '', resolveTransfer = null;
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
    const now = 1_767_100_000_000;
    const tasks = [
      { id: 501, agent_id: 50, project: 'hive', title: 'Active external task', session_title: 'Hive', status: 'working', mode: 'external', agent_role: 'external', agent_name: 'claude:50', device: 'This Mac', updated: now - 500, reviewed_at: 0 },
      { id: 502, agent_id: 50, project: 'hive', title: 'Unread done 1', session_title: 'Hive', status: 'done', mode: 'checklist', agent_role: 'external', agent_name: 'claude:50', updated: now - 1000, reviewed_at: 0 },
      { id: 503, agent_id: 50, project: 'hive', title: 'Unread done 2', session_title: 'Hive', status: 'done', mode: 'checklist', agent_role: 'external', agent_name: 'claude:50', updated: now - 2000, reviewed_at: 0 },
    ];
    const byId = new Map(tasks.map(t => [t.id, t]));
    const st = { now, projects: [{ slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, lead_agent_id: 50, lead_task_id: 501, done_count: 2, unread_done_count: 2 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
    const ctl = createCalmRailV5Controller({
      api: async (url, body, method) => {
        apiCalls.push({ url, body, method });
        if (url.includes('/transfer')) return new Promise(res => { resolveTransfer = res; });
        return { ok: true, log: [], subagents: [] };
      },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const clickAttr = async dataset => {
      for (const fn of rootListeners.get('click') || []) {
        await fn({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('data-v5-') ? { dataset } : null) } });
      }
    };

    ctl.openProject('hive');
    assert.ok(htmlNow.includes('data-v5-mark-all-read="1"') && htmlNow.includes('Mark all read'));
    assert.ok(htmlNow.includes('data-v5-atfilt="unread"') && htmlNow.includes('Unread (2)'), 'project view with unread done tasks must expose Unread (N) filter tab');
    assert.ok(!htmlNow.includes('data-v5-atfilt="done"') && !htmlNow.includes('Waiting (0)'), 'filter bar must omit Done and 0-count Waiting tabs');
    assert.ok(htmlNow.includes('data-v5-task="502" title="Unread done 1"><span class="v5-st v5-st-unread"'));
    // #3855 Task overlay composer draft must stay strictly isolated from main project page composer
    for (const fn of rootListeners.get('input') || []) fn({ target: { id: 'v5-session-inp', value: 'Main project draft' } });
    await clickAttr({ v5Task: '502' });
    assert.ok(!htmlNow.slice(htmlNow.indexOf('id="v5-task-overlay"')).includes('Main project draft'), 'opening task overlay must NOT copy project page draft into task textbox');
    for (const fn of rootListeners.get('input') || []) fn({ target: { id: 'v5-session-inp', value: 'Task 502 reply draft' } });
    await clickAttr({ v5CloseTaskOverlay: 'btn' });
    assert.ok(htmlNow.includes('value="Main project draft"') && !htmlNow.includes('value="Task 502 reply draft"'), 'closing task overlay must preserve project page draft without leaking task draft');
    await clickAttr({ v5Task: '502' });
    assert.ok(htmlNow.slice(htmlNow.indexOf('id="v5-task-overlay"')).includes('value="Task 502 reply draft"'), 'reopening task overlay must restore its own per-task draft');
    for (const fn of rootListeners.get('submit') || []) {
      await fn({ preventDefault() {}, target: { id: 'v5-session-composer', querySelector: () => ({ value: 'Task 502 reply draft' }) } });
    }
    await clickAttr({ v5CloseTaskOverlay: 'btn' });
    assert.ok(htmlNow.includes('value="Main project draft"'), 'sending from task overlay must NOT clear the main project page draft');
    await clickAttr({ v5Atfilt: 'unread' });
    assert.ok(htmlNow.includes('data-v5-task="502"') && htmlNow.includes('data-v5-task="503"') && !htmlNow.includes('data-v5-task="501"'), 'Unread filter must isolate only unread done tasks');
    await clickAttr({ v5Atfilt: 'all' });
    await clickAttr({ v5MarkAllRead: '1', v5MarProj: 'hive', v5MarAgent: '50' });
    const marCall = apiCalls.find(c => c.url === '/api/tasks/mark-all-read');
    assert.ok(marCall && marCall.body.project === 'hive' && marCall.body.agent_id === 50);
    assert.ok(tasks[1].reviewed_at >= tasks[1].updated && tasks[2].reviewed_at >= tasks[2].updated && st.projects[0].unread_done_count === 0);
    assert.ok(!htmlNow.includes('data-v5-mark-all-read="1"') && !htmlNow.includes('data-v5-atfilt="unread"'), 'Mark all read button and Unread filter must disappear once all done tasks are read');

    // Transfer to Cloud shows in-flight spinner + disabled button, blocks double-clicks, and transitions to Cloud on completion
    const txPromise = clickAttr({ v5Transfer: '501', v5Target: 'hive' });
    await new Promise(r => setTimeout(r, 0));
    assert.ok(htmlNow.includes('Transferring to Cloud…') && htmlNow.includes('class="spin"') && htmlNow.includes('disabled aria-busy="true"') && htmlNow.includes('v5-tx-banner'));
    await clickAttr({ v5Transfer: '501', v5Target: 'hive' });
    assert.equal(apiCalls.filter(c => c.url.includes('/transfer')).length, 1, 'in-flight transfer must ignore duplicate clicks');
    resolveTransfer({ ok: true, agent_id: 50, task_id: 501, message: 'Moved to Cloud VM.' });
    await txPromise;
    assert.ok(!htmlNow.includes('Transferring to Cloud…') && htmlNow.includes('data-v5-runtime="Cloud"') && htmlNow.includes('Running in Cloud') && !htmlNow.includes('data-v5-transfer='));
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('#3675 Right-panel Files collapsible folder tree: buildProjectFileTree, smart-expand, filter auto-expand, and controller toggle', async () => {
  const files = [
    { path: '/repo/README.md', rel_path: 'README.md', size: 512 },
    { path: '/repo/src/app.js', rel_path: 'src/app.js', size: 1200 },
    { path: '/repo/src/nested/util.js', rel_path: 'src/nested/util.js', size: 300 },
    { path: '/repo/src/README.md', rel_path: 'src/README.md', size: 200 },
    { path: '/repo/docs/guide.md', rel_path: 'docs/guide.md', size: 800 },
  ];
  const tree = buildProjectFileTree(files);
  assert.equal(tree.fileCount, 5);
  assert.deepEqual(tree.dirs.map(d => [d.name, d.fileCount]), [['docs', 1], ['src', 3]]);
  assert.deepEqual(tree.files.map(f => f.name), ['README.md']);
  assert.deepEqual(tree.dirs[1].files.map(f => f.name), ['README.md', 'app.js']);
  assert.deepEqual(tree.dirs[1].dirs.map(d => [d.path, d.fileCount]), [['src/nested', 1]]);

  // Smart-expanded when <= 12 files
  const smallHtml = renderRightPanelHtml({ open: true, tab: 'files', projectSlug: 'repo', projectFiles: files, esc });
  assert.ok(smallHtml.includes('data-v5-dir-toggle="src"') && smallHtml.includes('aria-expanded="true"') && smallHtml.includes('data-v5-open-file="/repo/src/nested/util.js"'));

  // Default collapsed when > 12 files, auto-expanded when fileFilter is non-empty
  const manyFiles = Array.from({ length: 15 }, (_, i) => ({ path: `/repo/pkg/file-${i}.js`, rel_path: `pkg/file-${i}.js`, size: 100 }));
  const collapsedHtml = renderRightPanelHtml({ open: true, tab: 'files', projectSlug: 'repo', projectFiles: manyFiles, esc });
  assert.ok(collapsedHtml.includes('data-v5-dir-toggle="pkg"') && collapsedHtml.includes('aria-expanded="false"') && !collapsedHtml.includes('file-0.js'));
  const filteredHtml = renderRightPanelHtml({ open: true, tab: 'files', projectSlug: 'repo', projectFiles: manyFiles, fileFilter: 'file-3', esc });
  assert.ok(filteredHtml.includes('data-v5-dir-toggle="pkg"') && filteredHtml.includes('aria-expanded="true"') && filteredHtml.includes('data-v5-open-file="/repo/pkg/file-3.js"'));

  // Right-panel controller toggles & persists folder collapse/expand state
  let renders = 0;
  const rp = createRightPanelController({
    api: async () => ({ files: manyFiles }),
    getProjectSlug: () => 'repo',
    onRender: () => { renders += 1; },
  });
  rp.setOpen(true, 'files');
  await new Promise(r => setTimeout(r, 0));
  assert.equal(rp.getRenderProps().expandedDirs.get('pkg'), undefined);
  await rp.handleClick({ target: { closest: () => ({ dataset: { v5DirToggle: 'pkg' } }) } });
  assert.equal(rp.getRenderProps().expandedDirs.get('pkg'), true);
  const expandedHtml = renderRightPanelHtml({ ...rp.getRenderProps(), esc });
  assert.ok(expandedHtml.includes('aria-expanded="true"') && expandedHtml.includes('file-0.js'));
  await rp.handleClick({ target: { closest: () => ({ dataset: { v5DirToggle: 'pkg' } }) } });
  assert.equal(rp.getRenderProps().expandedDirs.get('pkg'), false);
  assert.ok(renders >= 3);
});

test('#3670 Logs view strips trailing/standalone end_turn JSON, raw JSON blobs, internal UI chrome, and duplicate bubbles', () => {
  assert.equal(stripTrailingEndTurn('Summary text\n```json\n{"done":true,"outcome":"ok"}\n```'), 'Summary text');
  assert.equal(stripTrailingEndTurn('{"done":true,"outcome":"ok"}'), '');
  assert.equal(stripTrailingEndTurn('{"tool":"end_turn","arguments":{"done":true}}'), '');
  assert.equal(stripTrailingEndTurn('{"ok":true}'), '{"ok":true}');

  const STEPS = new Set(['tool-item', 'tool', 'gate', 'command', 'subagent', 'files', 'progress']);
  const rows = [
    { id: 1, who: 'owner', text: 'Run checks' },
    { id: 2, who: 'agent', text: 'Running checks now.\n{"done":false,"need":""}' },
    { id: 3, who: 'ui', text: '<div class="v5-shell">chrome</div>' },
    { id: 4, who: 'agent', text: '{"status":"ok","step":2}' },
    { id: 5, who: 'tool-item', text: '{"id":"t1","tool":"end_turn","arguments":{"done":true}}' },
    { id: 6, who: 'tool-item', text: '{"id":"t2","tool":"run_command","arguments":{"command":"npm test"}}' },
    { id: 7, who: 'done', text: 'Running checks now.' },
    { id: 8, who: 'agent', text: '<!doctype html><html><body>raw</body></html>' },
    { id: 9, who: 'agent', text: '<!-- hidden comment only -->' },
    { id: 10, who: 'agent', text: 'All tests passed!\n```json\n{"done":true}\n```' },
  ];
  const folded = foldLogBlocks(rows, { steps: STEPS, repTaskId: 77 });
  assert.deepEqual(folded.map(b => b.steps ? ['steps', b.steps.map(s => s.label)] : [b.who, b.text]), [
    ['owner', 'Run checks'],
    ['agent', 'Running checks now.'],
    ['steps', ['$ npm test']],
    ['agent', 'All tests passed!'],
  ]);
  const indexSrc = fs.readFileSync(path.join(import.meta.dirname, 'index.html'), 'utf8');
  assert.ok(indexSrc.includes('message(b, null, Boolean(repTask?.id))'), 'V5 session Logs must pass inSession=true so legacy !chat task-tag buttons never render');
});

test('#3717/#3718 Life Coach completely removed from Web while keeping Owner tasks, Knowledge Base, Always-On, Add-ons, and Voice (Parakeet + Kokoro TTS) intact', () => {
  const webDir = import.meta.dirname;
  assert.ok(!fs.existsSync(path.join(webDir, 'planner.html')) && !fs.existsSync(path.join(webDir, 'life-os.html')));
  const devHtml = devicesPageHtml({ state: { nodes: [], rules: [] }, settingsTab: 'voice', voiceStatus: { vm_installed: true, settings: { run_on: 'auto', auto_paste: true } }, ttsStatus: { vm_installed: true }, accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(!devHtml.includes('Life Coach') && devHtml.includes('Parakeet dictation') && devHtml.includes('Kokoro TTS') && devHtml.includes('tab=transcripts'));
  const ownerState = { now: Date.now(), tasks: [{ id: 1, assignee: 'owner', status: 'open', project: 'hive', title: 'Buy coffee' }, { id: 2, assignee: 'owner', status: 'needs', project: 'hive', title: 'Review doc' }], approvals: [], apps: [], always_on_agents: [{ id: 'orchestrator', name: 'Orchestrator', status: 'watching' }], projects: [{ slug: 'hive', name: 'Hive', has_folder: true }], objects: [] };
  const homeHtml = renderCalmRailShellHtml({ state: ownerState, ui: { route: 'home' }, projects: deriveProjects(ownerState), views: [], market: [], esc });
  assert.ok(!homeHtml.includes('Life Coach') && !homeHtml.includes('Your day') && !homeHtml.includes('Active tasks') && !homeHtml.includes('Your tasks') && !homeHtml.includes('Buy coffee') && !homeHtml.includes('Waiting on you') && !homeHtml.includes('data-v5-more-act') && !homeHtml.includes('data-v5-add-day') && !homeHtml.includes('data-v5-more-day') && homeHtml.includes('id="v5-home-composer"') && homeHtml.includes('Always-On') && homeHtml.includes('Knowledge') && homeHtml.includes('Add-ons'));
  assert.ok(/data-v5-route="home"[^>]*>[\s\S]*?<span>Home<\/span><\/button>/.test(homeHtml), 'Home sidebar badge must be omitted when only owner tasks exist');
  const projHtml = renderCalmRailShellHtml({ state: ownerState, ui: { route: 'agent', projectSlug: 'hive' }, projects: deriveProjects(ownerState), views: [], market: [], esc });
  assert.ok(projHtml.includes('Your tasks') && projHtml.includes('Buy coffee'), 'Project view must still render Your tasks');
});

test('#3795 Empty project right-click context menu renders actionable items, archives via API, and deriveProjects excludes archived projects', async () => {
  const now = 1_767_200_000_000;
  const st = {
    now, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    projects: [
      { slug: 'empty-proj', name: 'Empty Project', path: '/Users/you/empty-proj', has_folder: true },
      { slug: 'no-path-proj', name: 'No Path Project', has_folder: true },
      { slug: 'old-proj', name: 'Old Project', path: '/Users/you/old-proj', has_folder: true, status: 'archived' },
    ],
    tasks: [
      { id: 701, agent_id: 70, project: 'old-proj', title: 'Archived task', status: 'done', updated: now - 5000 },
    ],
  };

  // 1. deriveProjects excludes archived projects even if historical tasks remain
  const derived = deriveProjects(st);
  assert.ok(derived.some(p => p.slug === 'empty-proj') && derived.some(p => p.slug === 'no-path-proj'));
  assert.ok(!derived.some(p => p.slug === 'old-proj'), 'deriveProjects must exclude projects with status: archived');

  // 2. Controller right-click on 0-task project renders Open project, Copy folder path, Archive project… (never dead label) and archive-project posts to /api/projects/<encoded>/archive
  const rootListeners = new Map(), apiCalls = [];
  let htmlNow = '';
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
      api: async (url, body, method) => { apiCalls.push({ url, body, method }); return { ok: true, log: [], subagents: [] }; },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });

    // Right-click 0-task project with path
    for (const fn of rootListeners.get('contextmenu') || []) {
      fn({ preventDefault() {}, clientX: 40, clientY: 90, target: { closest: () => ({ dataset: { v5Proj: 'empty-proj' } }) } });
    }
    assert.ok(htmlNow.includes('data-v5-ctx-act="open-project"') && htmlNow.includes('Open project'));
    assert.ok(htmlNow.includes('data-v5-ctx-act="copy-path"') && htmlNow.includes('Copy folder path'));
    assert.ok(htmlNow.includes('data-v5-ctx-act="archive-project"') && htmlNow.includes('Archive project…'));
    assert.ok(!htmlNow.includes('No active session yet'));

    // Click open-project navigates into project, then right-click + click archive-project posts archive API and returns Home
    for (const fn of rootListeners.get('click') || []) {
      await fn({ target: { closest: sel => sel.includes('data-v5-ctx-act') ? { dataset: { v5CtxAct: 'open-project' } } : null } });
    }
    assert.ok(htmlNow.includes('No agent tasks in empty-proj yet.'));

    for (const fn of rootListeners.get('contextmenu') || []) {
      fn({ preventDefault() {}, clientX: 40, clientY: 90, target: { closest: () => ({ dataset: { v5Proj: 'empty-proj' } }) } });
    }
    for (const fn of rootListeners.get('click') || []) {
      await fn({ target: { closest: sel => sel.includes('data-v5-ctx-act') ? { dataset: { v5CtxAct: 'archive-project' } } : null } });
    }
    assert.ok(apiCalls.some(c => c.url === '/api/projects/empty-proj/archive' && c.body?.slug === 'empty-proj'), 'archive-project must call POST /api/projects/<encoded>/archive with { slug }');
    assert.ok(htmlNow.includes('id="v5-home-composer"') && !htmlNow.includes('Active tasks'), 'archiving currently viewed project must navigate back to Home');

    // Right-click 0-task project without path omits Copy folder path but keeps Open project and Archive project…
    for (const fn of rootListeners.get('contextmenu') || []) {
      fn({ preventDefault() {}, clientX: 40, clientY: 90, target: { closest: () => ({ dataset: { v5Proj: 'no-path-proj' } }) } });
    }
    assert.ok(htmlNow.includes('data-v5-ctx-act="open-project"') && htmlNow.includes('data-v5-ctx-act="archive-project"'));
    assert.ok(!htmlNow.includes('data-v5-ctx-act="copy-path"') && !htmlNow.includes('No active session yet'));
    ctl.render(true);
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});

test('#3878/#3874 Empty project composer (named + general) and Home Ready to review section (cap, disclosure, 1-click Mark all read, auto-hide when empty)', async () => {
  const now = 1_767_400_000_000;
  const projects = [
    { slug: 'empty-app', name: 'Empty App', path: '/Users/you/empty-app', has_folder: true, unread_done_count: 0 },
    { slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, done_count: 8, unread_done_count: 7 },
  ];
  // 1. Empty named project (route === 'agent' && !agent && namedSlug) AND general/empty project (route === 'project') both render working start composer
  const emptySt = { now, projects, tasks: [], approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
  const derivedEmpty = deriveProjects(emptySt);
  const emptyNamedHtml = renderCalmRailShellHtml({ state: emptySt, ui: { route: 'agent', projectSlug: 'empty-app' }, projects: derivedEmpty, views: [], market: [], esc });
  assert.ok(emptyNamedHtml.includes('id="v5-lead-start-composer"') && emptyNamedHtml.includes('id="v5-lead-start-inp"') && emptyNamedHtml.includes('data-v5-proj-slug="empty-app"') && emptyNamedHtml.includes('Message empty-app lead agent…'), 'empty named project must render start composer');
  const generalProjHtml = renderCalmRailShellHtml({ state: emptySt, ui: { route: 'project', projectSlug: '' }, projects: derivedEmpty, views: [], market: [], esc });
  assert.ok(generalProjHtml.includes('id="v5-lead-start-composer"') && generalProjHtml.includes('id="v5-lead-start-inp"') && generalProjHtml.includes('data-v5-proj-slug=""') && generalProjHtml.includes('Start a new session in General…'), 'general/empty route === project must render start composer');

  // 2. Home Ready to review auto-hides completely when no unread completed agent tasks exist (zero 0-count chrome)
  const emptyHomeHtml = renderCalmRailShellHtml({ state: emptySt, ui: { route: 'home' }, projects: derivedEmpty, views: [], market: [], esc });
  assert.ok(!emptyHomeHtml.includes('Ready to review') && !emptyHomeHtml.includes('data-v5-mark-all-read="all"') && !emptyHomeHtml.includes('Active tasks') && !emptyHomeHtml.includes('Your tasks'));

  // 3. Home Ready to review shows unread done agent tasks below Waiting on you, caps at 6 with Show all N, excludes read/owner/bg/subagent, and Mark all read clears all in 1 click
  const reviewTasks = Array.from({ length: 7 }, (_, i) => ({
    id: 8741 + i, agent_id: 10, project: i === 0 ? '' : 'hive', title: `Completed result ${i + 1}`,
    status: 'done', updated: now - (i + 1) * 60_000, reviewed_at: 0,
  }));
  const st = {
    now, projects: projects.map(p => ({ ...p })), approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [],
    tasks: [
      { id: 8700, agent_id: 10, project: 'hive', title: 'Approve rollout', status: 'needs', updated: now - 30_000 },
      ...reviewTasks,
      { id: 8790, agent_id: 10, project: 'hive', title: 'Already read task', status: 'done', updated: now - 20_000, reviewed_at: now - 10_000 },
      { id: 8791, agent_id: 10, project: 'hive', title: 'Owner completed', assignee: 'owner', status: 'done', updated: now - 15_000, reviewed_at: 0 },
      { id: 8792, agent_id: 10, project: 'hive', title: 'Index My Life (Incremental Sync)', status: 'done', updated: now - 10_000, reviewed_at: 0 },
      { id: 8793, agent_id: 11, project: 'hive', parent_task_id: 8700, is_subagent: true, title: 'Subagent done', status: 'done', updated: now - 5_000, reviewed_at: 0 },
    ],
  };
  const homeHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home' }, projects: deriveProjects(st), views: [], market: [], esc });
  assert.ok(homeHtml.includes('Waiting on you') && homeHtml.includes('Ready to review') && homeHtml.indexOf('Waiting on you') < homeHtml.indexOf('Ready to review'), 'Ready to review must appear directly below Waiting on you');
  assert.ok(homeHtml.includes('v5-st-unread') && homeHtml.includes('Completed result 1') && homeHtml.includes('General, 1m') && homeHtml.includes('hive, 2m') && !homeHtml.includes('·'), 'Ready to review rows must show green unread icon, clean title, and project + relative time without middle dot');
  assert.ok(!homeHtml.includes('Completed result 7') && homeHtml.includes('data-v5-more-review="1"') && homeHtml.includes('Show all 7'), 'Ready to review must cap at 6 visible rows with Show all 7 progressive disclosure');
  assert.ok(!homeHtml.includes('Already read task') && !homeHtml.includes('Owner completed') && !homeHtml.includes('Index My Life (Incremental Sync)') && !homeHtml.includes('Subagent done'));
  assert.ok(!homeHtml.includes('Active tasks') && !homeHtml.includes('Your tasks'));

  // 4. Controller interactions: Show all 7 toggle, 1-click Mark all read on Home, and submitting from both empty named project and General project
  const rootListeners = new Map(), apiCalls = [];
  let htmlNow = '';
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
      api: async (url, body, method) => { apiCalls.push({ url, body, method }); return { ok: true, id: 9901, log: [], subagents: [] }; },
      esc, byId: () => byId, getState: () => st,
      renderSessionLogs: () => '', renderTaskOutcome: () => '', renderApprovals: () => '', renderSettingsBody: () => '',
    });
    const clickAttr = async dataset => {
      for (const fn of rootListeners.get('click') || []) {
        await fn({ preventDefault() {}, stopPropagation() {}, target: { closest: sel => (sel.includes('data-v5-') ? { dataset } : null) } });
      }
    };
    await clickAttr({ v5MoreReview: '1' });
    assert.ok(htmlNow.includes('Completed result 7') && htmlNow.includes('Show fewer'), 'Show all 7 must expand remaining Ready to review rows');
    await clickAttr({ v5MarkAllRead: 'all' });
    assert.ok(apiCalls.some(c => c.url === '/api/tasks/mark-all-read' && Object.keys(c.body || {}).length === 0), 'Home Mark all read must post {} to /api/tasks/mark-all-read');
    assert.ok(st.projects.every(p => p.unread_done_count === 0) && !htmlNow.includes('Ready to review'), 'Home Mark all read must immediately clear all unread done counts and auto-hide Ready to review');

    // Empty named project composer submit sends project slug
    ctl.openProject('empty-app');
    assert.ok(htmlNow.includes('id="v5-lead-start-composer"') && htmlNow.includes('data-v5-proj-slug="empty-app"'));
    for (const fn of rootListeners.get('submit') || []) {
      await fn({ preventDefault() {}, target: { id: 'v5-lead-start-composer', dataset: { v5ProjSlug: 'empty-app' }, querySelector: () => ({ value: 'Kick off empty-app' }) } });
    }
    assert.ok(apiCalls.some(c => c.url === '/api/sessions' && c.body?.project === 'empty-app' && c.body?.prompt === 'Kick off empty-app'));

    // General project (route === 'project') composer submit works with empty slug
    ctl.openProject('');
    assert.ok(htmlNow.includes('id="v5-lead-start-composer"') && htmlNow.includes('data-v5-proj-slug=""'));
    for (const fn of rootListeners.get('submit') || []) {
      await fn({ preventDefault() {}, target: { id: 'v5-lead-start-composer', dataset: { v5ProjSlug: '' }, querySelector: () => ({ value: 'Start general session' }) } });
    }
    const genCall = apiCalls.find(c => c.url === '/api/sessions' && c.body?.prompt === 'Start general session');
    assert.ok(genCall && !genCall.body.project, 'General project composer must start a session without requiring a named project slug');
  } finally {
    globalThis.document = origDoc; globalThis.history = origHist; globalThis.location = origLoc;
  }
});
