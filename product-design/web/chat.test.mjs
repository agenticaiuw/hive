import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { renderRichOutcomeHtml, renderDiffOutcomeHtml, renderOwnerMessagePartsHtml, parseAgentMessage, renderAgentMessageHtml, lightboxNativeZoom, clampLightboxPan, zoomLightboxAt, decisionHtml, inlineDecisionCardHtml, activeDecisionTask, reconcileLogDelivery, stripTrailingEndTurn, foldLogBlocks } from './chat.js';
import { devicesPageHtml, autopilotInlineHtml, taskOutcomeWorkspaceHtml, resolveOutcomeRevisionView, deduplicateOutcomeHistory, syncViewedOutcomeRev, resolveHiveTarget, createFileViewerController, approvalsHtml } from './panels.js';
import { canonicalProjectSlug, sessionGroupKey, stableSessionTitle, deriveProjectAgents, deriveProjectLead, isSecondaryProjectSubagent, groupProjectAgents, groupProjectTasks, sortSessionSubagents, isSubOwnerWaiting, subNeedsLabel, deriveCanonicalWaiting, sessionTransferMeta, sessionRuntimeStatus, taskStatusIconHtml, agentStatusIconHtml, buildTaskFilterTabs, effectiveTaskFilter, deriveProjects, sidebarRowMeta, deriveFolderProjects, deriveStandaloneSessions, deriveViews, renderCalmRailShellHtml, renderRightPanelHtml, createCalmRailV5Controller, defaultStructuredAnswers, isStructuredReviewModified, validateStructuredReview, buildStructuredReviewPayload, structuredReviewHtml, bindStructuredReviewHandlers } from './calm-rail-v5.js';
import './calm-rail-v5-waiting.test.mjs';
import './calm-rail-v5-shell.test.mjs';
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
  assert.ok(html.includes('Full root-cause diagnosis with metrics and verified fix.') && !html.includes('class="live-prog"'), 'must preserve outcome when working and NEVER render bordered progress callout box over outcome');
  assert.ok(html.includes('class="sub-live-card"') && html.includes('SvelteKit Engineer') && html.includes('Editing src/App.svelte') && html.includes('Activity &amp; logs</span><i class="badge">2</i>'));
  assert.ok(!html.includes('In progress — updates will appear here.'));
  const htmlNoOut = taskOutcomeWorkspaceHtml({ inspected: { ...inspected, outcome: '' }, det: { id: 2684, outcome: '', updated: 5000, steps: [] }, now: 5000, ago: () => '1m ago', stepInfo: st => ({ kind: 'tool', label: st.text, added: 0, removed: 0 }), esc });
  assert.ok(htmlNoOut.includes('class="live-prog"') && htmlNoOut.includes('Running verification pass'), 'live progress renders when no outcome body text is present yet');
});

test('ask_owner / needs decision cards render crisp compact options inline without repeating outcome text', () => {
  const longDraft = '### Draft A\n\n' + 'Full reviewable draft content that must stay readable without viewport clipping. '.repeat(25);
  const inspected = {
    id: 901, title: 'Review grant drafts', status: 'needs', workspace_decision: true, updated: 6000,
    why: 'Full reviewable draft content that must stay readable without viewport clipping.', need: 'Review Draft A above and confirm whether to submit.',
    clarify: { task_id: 901, question: 'Review Draft A above and confirm whether to submit.', options: [
      { label: 'Submit as drafted (Recommended)', detail: 'Submit via Safari right away. Extra verbose second sentence that should be clipped to one compact micro-hint.', recommended: true },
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
  assert.ok(html.includes('class="dec-opt-head"') && html.includes('class="dec-rec">Recommended</span>') && !html.includes('(Recommended)'), 'option cards keep single-line head with crisp inline Recommended tag');
  assert.ok(!html.includes('class="dec-why"'), 'decision card must omit redundant why subtitle already covered by outcome above');
  assert.ok(html.includes('<small class="dec-hint">Submit via Safari right away.</small>'), 'option visible micro-hint must stay compact and single-sentence');
  assert.ok(html.indexOf('Draft A') < html.indexOf('id="inline-decision"') && html.indexOf('id="inline-decision"') < html.indexOf('Activity &amp; logs'));
  assert.ok(!html.includes('>Waiting on<') && !html.includes('Choose an option below to continue.'));
  assert.ok(inlineDecisionCardHtml({ id: 902, need: 'Reply with your preference' }, null, esc).includes('Waiting on your reply'));

  // Viewing T_other MUST NEVER render T_waiting's decision card inside or over T_other, and mismatched clarify.task_id is rejected.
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

test('Never-override-while-viewing and unified collapsible earlier updates (no v1/v2 pills or nested cross-task dropdowns)', () => {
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
  const { agents: alphaAgents } = groupProjectAgents(alphaProj.tasks, state.projects);
  assert.deepEqual([alphaAgents.length, alphaAgents[0].title, alphaAgents[0].tasks.map(t => t.id)], [1, 'Alpha Sprint', [401, 403]]);
  assert.equal(stableSessionTitle([{ id: 10, at: 1000, title: 'Original Session', status: 'done' }, { id: 11, at: 2000, title: 'Later Task', status: 'needs' }]), 'Original Session');
  assert.equal(deriveProjectAgents(betaProj.tasks, state.projects).length, 1);
  assert.equal(deriveProjectAgents([{ id: 501, project: 'beta-proj', title: 'Solo agent', status: 'working', agent_id: 99, updated: now }], state.projects).length, 1);
  const subs = sortSessionSubagents([{ id: 's-done', name: 'Done helper', status: 'done', updated: now }, { id: 's-run', name: 'Live helper', status: 'working', updated: now - 5000 }]);
  assert.deepEqual(subs.map(s => s.id), ['s-run', 's-done']);
  const grp = groupProjectTasks(alphaProj.tasks);
  assert.deepEqual([grp.groups.length, grp.agentCount, grp.groups[0].title, grp.groups[0].tasks.map(t => t.id)], [1, 1, 'Alpha Sprint', [401, 403]]);
  assert.deepEqual([sessionTransferMeta(state.tasks[0]).label, sessionTransferMeta(state.tasks[0]).target, sessionTransferMeta(state.tasks[3])], ['Transfer to Hive', 'hive', null]);
  assert.deepEqual(sessionRuntimeStatus(state.tasks[3], [state.tasks[3], state.tasks[4]]), { label: 'Running in Cloud', location: 'Cloud', isCloud: true, isRunning: true, icon: 'cloud', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 901, status: 'working', device: 'Cloud VM · hive-vm → Dev Mac' }), { label: 'Running in Cloud + Mac', location: 'Cloud + Mac', isCloud: true, isRunning: true, icon: 'cloud', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 902, status: 'done', device: 'Cloud VM' }), { label: 'Idle in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'neutral' });
  assert.deepEqual(sessionRuntimeStatus({ id: 903, status: 'queued', nodes: '["vm"]' }), { label: 'Queued in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'neutral' });
  assert.deepEqual(sessionRuntimeStatus({ id: 904, status: 'needs' }, [], { vmConnected: true }), { label: 'Waiting in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'waiting' });
  assert.deepEqual(sessionRuntimeStatus({ id: 905, status: 'needs', needs_is_error: true, device: 'Cloud VM' }), { label: 'Needs attention in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'alert' });
  assert.deepEqual(sessionRuntimeStatus({ id: 906, status: 'working', device: 'This Mac' }), { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 907, status: 'working', agent_role: 'external', device: "Owner's MacBook" }), { label: 'Running on Mac', location: 'Mac', isCloud: false, isRunning: true, icon: 'device', tone: 'running' });
  assert.deepEqual(sessionRuntimeStatus({ id: 908, status: 'done', agent_role: 'external' }), { label: 'Idle locally', location: 'Local', isCloud: false, isRunning: false, icon: 'device', tone: 'neutral' });
  const checkNoSubs = html => { const rows = html.match(/<(?:button|div)[^>]*class="[^"]*\bv5-(?:row|srow|flat-row)\b[^"]*"[^>]*>[\s\S]*?<\/(?:button|div)>/g) || []; assert.ok(rows.length > 0); for (const r of rows) assert.ok(!/<(?:small|p)\b|class="[^"]*(?:subtitle|preview)/.test(r)); };
  const homeHtml = renderCalmRailShellHtml({ state, ui: { route: 'home' }, projects, views, market: [], esc });
  const pExt = renderCalmRailShellHtml({ state, ui: { route: 'project', projectSlug: 'alpha-proj', projFilter: 'in_progress' }, projects, views, market: [], esc });
  const aExt = renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: sessionGroupKey(state.tasks[0]), agentTab: 'tasks' }, projects, views, market: [], agentSubagents: subs, rightPanel: { open: true, tab: 'subagents' }, sessFollowUps: [{ id: 401, title: 'Review external PR' }], sessAttachments: [{ name: 'shot.png', preview: 'blob:1' }], esc });
  const aSub = renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: sessionGroupKey(state.tasks[0]), agentTab: 'tasks', openSubId: 's-run' }, projects, views, market: [], agentSubagents: subs, rightPanel: { open: true, tab: 'subagents' }, openSubTranscript: { loading: false, name: 'Live helper', html: '<div class="msg">Running checks</div>' }, esc });
  const aNat = renderCalmRailShellHtml({ state, ui: { route: 'agent', agentKey: sessionGroupKey(state.tasks[3]), agentTab: 'tasks', agentTaskFilter: 'done' }, projects, views, market: [], esc });
  const taskNeedsHtml = renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 401 }, projects, views, market: [], taskOutcomeHtml: '<section id="inline-decision"><strong>Pick one</strong></section>', sessDraft: 'Draft kept in task', sessQuotes: ['Cited snippet from outcome'], esc });
  const taskDoneHtml = renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 405 }, projects, views, market: [], taskOutcomeHtml: '<div class="task-ws">All done</div>', esc });
  const taskOwnerHtml = renderCalmRailShellHtml({ state, ui: { route: 'task', taskId: 404 }, projects, views, market: [], taskOutcomeHtml: '<div class="task-ws">Owner todo</div>', esc });
  const addonsHtml = renderCalmRailShellHtml({ state, ui: { route: 'addons', addonsTab: 'installed' }, projects, views, market: [], esc }), addonsMain = addonsHtml.slice(addonsHtml.indexOf('id="v5-main"'));
  assert.ok((homeHtml.match(/<aside\b/g) || []).length === 1 && homeHtml.includes('id="v5-rail"') && homeHtml.includes('id="v5-home-composer"') && !homeHtml.includes('Active tasks') && !homeHtml.includes('Your tasks') && !homeHtml.includes('Classic layout'));
  assert.ok(pExt.includes('1 agent, 2 tasks') && pExt.includes('data-v5-agent="x:codex:a1"') && pExt.includes('Alpha Sprint') && !pExt.includes('Owner tasks') && !pExt.includes('Your tasks') && !pExt.includes('Approve budget') && !pExt.includes('·') && !pExt.includes('v5-lead-start-composer'));
  assert.ok(!aExt.includes('data-v5-atab-sess="logs"') && !aExt.includes('data-v5-atab-sess="subagents"') && !aExt.includes('Live App') && !aExt.includes('class="ov-menu"') && !aExt.includes('Running subagents') && aExt.includes('id="v5-rpanel"') && aExt.includes('Subagents (1)') && aExt.includes('Live helper') && aExt.includes('data-v5-runtime-menu="1"') && aExt.includes('id="v5-session-composer"') && aExt.includes('Image 1') && aExt.includes('Follow up: Review external PR') && !aExt.includes('·'));
  assert.ok(aSub.includes('← Subagents') && aSub.includes('Running checks') && !aSub.includes('v5-sub-reply-form') && !aNat.includes('Resume in External') && !aExt.includes('Resume in External') && aNat.includes('title="Running in Cloud"') && aNat.includes('data-v5-runtime="Cloud"') && !aNat.includes('v5-rt-badge') && !aNat.includes('·') && aExt.includes('title="Running locally"'));
  assert.ok(taskStatusIconHtml({ status: 'working' }).includes('v5-st-spin') && taskStatusIconHtml(state.tasks[4]).includes('v5-st-unread') && taskStatusIconHtml(state.tasks[5]).includes('v5-st-read') && taskStatusIconHtml(state.tasks[0]).includes('v5-st-wait') && taskStatusIconHtml({ status: 'needs', needs_is_error: true }).includes('v5-st-err') && taskStatusIconHtml({ status: 'waiting_on' }).includes('v5-st-dep'));
  assert.ok(aNat.includes('data-v5-task-row="405"') && aNat.includes('data-v5-task="405" title="Completed report"><span class="v5-trunc">Completed report</span>') && aNat.includes('class="v5-srow is-read" data-v5-task-row="406"') && aNat.includes('data-v5-task="406" title="Reviewed report"><span class="v5-trunc">Reviewed report</span>') && !aNat.includes('class="v5-st'));
  assert.deepEqual(buildTaskFilterTabs({ notStarted: 2, inProgress: 3, unread: 1, done: 5 }), [['prompts', 'Prompts'], ['not_started', 'Not started 2'], ['in_progress', 'In progress 3'], ['done', 'Done 1']]);
  assert.deepEqual(buildTaskFilterTabs({ notStarted: 0, inProgress: 0, unread: 0, done: 4 }), [['prompts', 'Prompts'], ['not_started', 'Not started 0'], ['in_progress', 'In progress 0'], ['done', 'Done']]);
  assert.deepEqual(buildTaskFilterTabs({ notStarted: 0, inProgress: 0, unread: 0, done: 0 }), []);
  assert.equal(effectiveTaskFilter('all', buildTaskFilterTabs({ done: 4 })), 'prompts');
  assert.equal(effectiveTaskFilter('waiting', buildTaskFilterTabs({ done: 4 })), 'prompts');
  assert.equal(effectiveTaskFilter('unread', buildTaskFilterTabs({ done: 4 })), 'done');
  assert.equal(effectiveTaskFilter('in_progress', buildTaskFilterTabs({ done: 4 })), 'in_progress');
  assert.ok(taskNeedsHtml.includes('id="v5-task-canvas"') && !taskNeedsHtml.includes('data-v5-sesstasks') && !taskNeedsHtml.includes('Tasks (2)') && !taskNeedsHtml.includes('id="v5-task-reply"') && !taskNeedsHtml.includes('id="v5-decision-reply"') && taskNeedsHtml.includes('id="v5-session-composer"') && taskNeedsHtml.includes('Draft kept in task') && taskNeedsHtml.includes('Cited snippet from outcome'));
  assert.ok(taskDoneHtml.includes('id="v5-session-composer"') && !taskDoneHtml.includes('id="v5-task-reply"') && !taskDoneHtml.includes('id="v5-decision-reply"') && !taskDoneHtml.includes('data-v5-sesstasks'));
  assert.ok(!taskOwnerHtml.includes('id="v5-session-composer"'));
  assert.ok(addonsMain.includes('Code Atlas') && !addonsMain.includes('Alpha Project'));
  checkNoSubs(homeHtml); checkNoSubs(pExt); checkNoSubs(aExt); checkNoSubs(addonsHtml);
  const devHtml = devicesPageHtml({ state: { ...state, nodes: [], rules: [] }, settingsTab: 'general', accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(!devHtml.includes('toggleCalmRailV5') && !devHtml.includes('Classic layout') && !devHtml.includes('Interface Layout'));
  const fields = [{ id: 'ring', label: 'Rollout ring', kind: 'choice', default: 'canary', options: [{ value: 'canary', label: 'Canary', recommended: true }, { value: 'prod', label: 'Production' }] }, { id: 'note', label: 'Release note', kind: 'text', default: 'Ready to ship', required: true }, { id: 'notify', label: 'Notify team', kind: 'toggle', default: 'false' }, { id: 'ack', label: 'Checks verified', kind: 'confirm', default: 'true', required: true }], defs = defaultStructuredAnswers(fields), clarify = { id: 'c-2874', task_id: 2874, question: 'Confirm release details', fields }, task = { id: 2874, title: 'Ship v5', status: 'needs', outcome: 'Prepared release candidate.', clarify, updated: 9000 };
  assert.deepEqual([defs, isStructuredReviewModified(fields, defs), isStructuredReviewModified(fields, { ...defs, ring: 'prod' }), validateStructuredReview(fields, defs).valid, validateStructuredReview(fields, { ...defs, note: ' ', ack: false }).missing.map(m => m.id)], [{ ring: 'canary', note: 'Ready to ship', notify: false, ack: true }, false, true, true, ['note', 'ack']]);
  const wsHtml = taskOutcomeWorkspaceHtml({ inspected: task, det: { id: 2874, outcome: 'Prepared release candidate.', updated: 9000 }, now: 9000, ago: () => 'now', stepInfo: s => ({ label: s.text }), esc });
  assert.ok(wsHtml.includes('id="structured-review"') && !wsHtml.includes('Approve defaults') && !wsHtml.includes('data-sr-submit') && !wsHtml.includes('id="inline-decision"') && wsHtml.indexOf('Prepared release candidate.') < wsHtml.indexOf('id="structured-review"'));
  assert.ok(structuredReviewHtml({ task, clarify, values: { ...defs, ring: 'prod', notify: true }, esc }).includes('Reset defaults') && !taskOutcomeWorkspaceHtml({ inspected: { id: 2875, title: 'Other', status: 'needs', outcome: 'Other.', clarify, updated: 9000 }, det: { id: 2875, outcome: 'Other.', updated: 9000 }, now: 9000, ago: () => 'now', stepInfo: s => ({ label: s.text }), esc }).includes('id="structured-review"'));
  const calls = []; let sent = null;
  bindStructuredReviewHandlers({ api: async (url, body, method) => { calls.push({ url, body, method }); return { ok: true }; }, getClarify: tid => +tid === 2874 ? clarify : null, onSubmitted: (_t, p) => { sent = p; }, note: () => {}, rerender: () => {} });
  globalThis.__hiveSrSet(2874, 'c-2874', 'ring', 'prod'); globalThis.__hiveSrSet(2874, 'c-2874', 'notify', true); await globalThis.__hiveSrSubmit(2874, 'c-2874');
  assert.deepEqual([calls.length, calls[0].url, calls[0].method, calls[0].body.answers, sent.answers], [1, '/api/tasks/2874/clarify', 'POST', { ring: 'prod', note: 'Ready to ship', notify: true, ack: true }, { ring: 'prod', note: 'Ready to ship', notify: true, ack: true }]);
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
    now: 5000, projects: [{ slug: 'demo-hub', title: 'demo-hub' }], approvals: [], apps: [], always_on_agents: [],
    tasks: [{ id: 10, project: 'demo-hub', title: 'Directory Enrichment', session_title: 'DemoHub Workspace', status: 'working', agent_id: 550, agent_role: 'worker', agent_name: 'DemoHub', updated: 4900 }],
  };
  const html = renderCalmRailShellHtml({
    state: st, ui: { route: 'agent', agentKey: sessionGroupKey(st.tasks[0]), agentTab: 'tasks' },
    projects: deriveProjects(st), views: [], market: [],
    rightPanel: { open: true, tab: 'subagents' },
    agentSubagents: [{ id: 'task-99', name: 'Social Feed Fetch', status: 'working', model: 'gemini-helium', effort: 'low', updated: 4950 }],
    esc,
  });
  assert.ok(html.includes('id="v5-rpanel"') && html.includes('Social Feed Fetch') && html.includes('gemini-helium, low') && !html.includes('·'));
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
    go() {}, openOrchestrator() {}, toggleLearn() {},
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
  assert.equal(lead.ownerTasks, undefined, 'legacy ownerTasks must be removed from deriveProjectLead');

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
  // Full-canvas Task Detail renders directly inside #v5-main without dimmed modal backdrop.
  assert.ok(html.includes('id="v5-task-canvas"') && html.includes('Verified outcome') && !html.includes('v5-task-backdrop') && !html.includes('data-v5-ov-pane'));
  assert.ok(html.includes('id="v5-rpanel"') && html.includes('data-v5-rptab="subagents"') && html.includes('data-v5-rp-add="1"'));
  assert.ok(!html.includes('Your tasks') && !html.includes('Owner tasks') && !html.includes('Approve App Store metadata'));
  assert.ok(html.includes('data-v5-close-task-overlay="btn"') && html.includes('>demo-app<') && !html.includes('v5-crumb-cur'), 'Task Detail top nav bar must keep back link only without repeating task title');

  // Inspecting child_task subagent renders transcript inside right-side Subagents inspector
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


test('Standalone Logs tab/button is completely removed from project/session view', () => {
  const tasks = [{ id: 10, agent_id: 1, project: 'demo', title: 'Audit session', session_title: 'Demo', status: 'working', mode: 'direct', updated: 5000 }];
  const st = { now: 5000, projects: [{ slug: 'demo', title: 'Demo', path: '/Users/you/demo', has_folder: true, lead_agent_id: 1, lead_task_id: 10 }], tasks, approvals: [], apps: [], always_on_agents: [], objects: [], facts: [] };
  const html = renderCalmRailShellHtml({ state: st, ui: { route: 'agent', projectSlug: 'demo', agentKey: 'a:1', agentTab: 'logs' }, projects: deriveProjects(st), views: [], market: [], esc });
  assert.ok(!html.includes('data-v5-atab-sess="logs"') && !html.includes('>Logs<') && !html.includes('data-v5-load-older-logs') && html.includes('data-v5-atfilt="in_progress"'), 'standalone Logs view and button must stay removed');
});


test('Task detail overlay patches in place without replacing .v5-task-ov-body or resetting scroll/details', () => {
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


test('Task composer auto-associates sent messages with active task, renders clickable task chip in Logs, and removes Follow up Cmd+R button', async () => {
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
    assert.ok(htmlNow.includes('Follow up on this task…') && htmlNow.includes('data-v5-assoc-task="3220"'), 'Task Detail composer must show task-scoped placeholder');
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


test('Persistent offscreen file picker survives background renders, supports Home/Session photo attachments & HEIC', async () => {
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

test('Waiting/idle items never inflate Active counts, Settings sub-views render inline (zero nested modals, Autopilot/MDM preserved), and row subtitles stay clean', () => {
  const tasks = [
    { id: 1, agent_id: 10, project: '', title: 'Idle General Session', status: 'idle', mode: 'direct', updated: 5000 },
    { id: 2, agent_id: 11, project: '', title: 'Waiting General Session', status: 'needs', mode: 'direct', updated: 5100 },
    { id: 3, agent_id: 11, project: '', title: 'Legacy Owner Task', status: 'needs', assignee: 'owner', mode: 'checklist', updated: 5200 },
    { id: 4, agent_id: 12, project: 'alpha', title: 'Running Alpha Work', status: 'working', mode: 'direct', updated: 5300 },
    { id: 5, agent_id: 12, project: 'alpha', title: 'Queued Alpha Follow-up', status: 'waiting_on', mode: 'checklist', updated: 5250 },
  ];
  const st = {
    now: 6000,
    projects: [{ slug: 'alpha', title: 'Alpha', lead_agent_id: 12, lead_task_id: 4 }],
    tasks, approvals: [], apps: [], objects: [], facts: [],
  };
  const projects = deriveProjects(st);
  const gen = projects.find(p => p.slug === '');
  const alpha = projects.find(p => p.slug === 'alpha');
  assert.equal(gen.active, 0, 'General with only idle + waiting tasks must have 0 active');
  assert.equal(gen.waiting, 1, 'General waiting count includes non-owner needs task and ignores legacy owner rows');
  assert.equal(alpha.active, 1, 'Alpha active count excludes waiting_on tasks');
  const genAgents = deriveProjectAgents(gen.tasks, st.projects);
  assert.equal(genAgents.filter(a => a.active > 0).length, 0, 'Waiting/idle sessions must not appear active');
  assert.equal(genAgents.filter(a => a.waiting > 0).length, 1);

  const homeHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home', railTab: 'sessions' }, projects, views: [], market: [], esc });
  assert.ok(homeHtml.includes('1 waiting') && !homeHtml.includes('2 active'), 'Standalone waiting session sidebar badge must say 1 waiting');
  assert.ok(homeHtml.includes('Waiting on you') && homeHtml.includes('Waiting General Session') && homeHtml.includes('id="v5-home-composer"') && !homeHtml.includes('Active tasks') && !homeHtml.includes('Your tasks'));
  assert.ok(/data-v5-route="home"[^>]*>[\s\S]*?<span>Home<\/span><span class="v5-meta">1<\/span>/.test(homeHtml), 'Home sidebar badge equals canonical sidebar waiting sum (1)');

  // Inline Settings sub-views: zero nested <dialog>, Autopilot/MDM preserved inline, clean iPhone row without contradictory subtitle
  const origWin = globalThis.window;
  globalThis.window = { __hiveIOSApp: { version: '1.2', build: '42', updateAvailable: false } };
  try {
    const devGen = devicesPageHtml({ state: { nodes: [] }, settingsTab: 'general', accountList: [], sources: [], ago: () => 'now', esc });
    assert.ok(devGen.includes('Hive iPhone App') && devGen.includes('v1.2 (build 42)') && !devGen.includes('<small>Up to date</small>'), 'iOS device row shows clean version subtitle without redundant Up to date subtitle');
  } finally { globalThis.window = origWin; }
  const devDevices = devicesPageHtml({ state: { nodes: [] }, settingsTab: 'devices', pairTicket: 'https://hive.example/#t1', accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(devDevices.includes("openSettingsSubView('pair_qr'") && !devDevices.includes('showPairQrDialog'));
  const qrInline = devicesPageHtml({ state: { nodes: [] }, settingsTab: 'devices', pairTicket: 'https://hive.example/#t1', settingsSubView: { kind: 'pair_qr', title: 'Pair iPhone' }, accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(qrInline.includes('class="settings-sub-bar"') && qrInline.includes('id="hive-pair-qr-box"') && !qrInline.includes('<dialog'), 'Pair QR renders inline inside Settings pane with zero nested dialog');
  const kbInline = devicesPageHtml({ state: { nodes: [] }, settingsTab: 'rules', settingsSubView: { kind: 'kb', title: 'Agent Rules', tab: 'rules' }, accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(kbInline.includes('class="settings-sub-bar"') && kbInline.includes('/api/knowledge/view?tab=rules&chrome=single') && !kbInline.includes('<dialog'), 'Knowledge Rules sub-view renders inline with zero nested dialog');
  const apInline = devicesPageHtml({ state: { nodes: [] }, settingsTab: 'advanced', settingsSubView: { kind: 'autopilot', title: 'Autopilot & Device Management' }, autopilotState: { status: { config: { server_host: 'hive.example.com' }, devices: [{ id: 1 }, { id: 2 }], crx: { ext_id: 'abc' }, rootd_installed: true } }, accountList: [], sources: [], ago: () => 'now', esc });
  assert.ok(apInline.includes('class="settings-sub-bar"') && apInline.includes('Devices:</strong> 2') && apInline.includes('saveAutopilotConfig') && apInline.includes('Download Mac Profile') && !apInline.includes('<dialog'), 'Autopilot / MDM renders 100% intact inline inside Settings Advanced tab');
  assert.ok(autopilotInlineHtml({ autopilotState: { status: { config: {}, devices: [] } }, esc }).includes('Download Mac Profile'), 'autopilotInlineHtml preserves MDM enrollment controls');
});

test('Web UI Redesign: Live App removed, unified right panel, sidebar New Session + Projects|Sessions + Knowledge, right-click context menu & Cloud/Local badges', async () => {
  const now = 1_766_800_000_000;
  const st = {
    now, approvals: [], apps: [], always_on_agents: [], nodes: [],
    projects: [
      { slug: 'hive', name: 'Hive', path: '/Users/you/hive', has_folder: true, default_nodes: ['vm'], lead_agent_id: 10, lead_task_id: 101 },
      { slug: 'local-tool', name: 'Local Tool', path: '/Users/you/local-tool', has_folder: true, default_nodes: ['mac'] },
      { slug: 'scratch-proj', name: 'Scratch', path: '', has_folder: false },
    ],
    tasks: [
      { id: 101, agent_id: 10, project: 'hive', title: 'Ship web UI', session_title: 'Hive', status: 'working', has_view: true, has_custom_view: true, device: 'Cloud VM', updated: now - 1000 },
      { id: 201, agent_id: 20, project: '', title: 'Quick brainstorm', session_title: 'Brainstorm', status: 'needs', device: 'This Mac', updated: now - 500 },
      { id: 202, agent_id: 21, project: 'scratch-proj', title: 'Scratch notes', session_title: 'Scratchpad', status: 'idle', device: 'Cloud VM', updated: now - 2000 },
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
  assert.equal(allProjs.find(p => p.slug === 'scratch-proj').hasFolder, false);

  // 2. Idle project runtime status uses default_nodes (Cloud vs Mac)
  assert.deepEqual(sessionRuntimeStatus(null, [], { defaultNodes: ['vm'] }), { label: 'Idle in Cloud', location: 'Cloud', isCloud: true, isRunning: false, icon: 'cloud', tone: 'neutral' });
  assert.deepEqual(sessionRuntimeStatus(null, [], { defaultNodes: ['mac'] }), { label: 'Idle on Mac', location: 'Mac', isCloud: false, isRunning: false, icon: 'device', tone: 'neutral' });

  // 3. Left sidebar nav order: ONLY Home -> Add-ons, Projects | Sessions toggle (without parens counts), Knowledge + Settings in footer (ZERO Chat/Work/Objects/Always-On or per-row loc icons)
  const views = deriveViews(st);
  const projRailHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'agent', projectSlug: 'hive', agentTab: 'tasks', railTab: 'projects' }, projects: allProjs, views, market: [], esc });
  const railSlice = projRailHtml.slice(projRailHtml.indexOf('id="v5-rail"'), projRailHtml.indexOf('</aside>'));
  assert.ok(railSlice.indexOf('data-v5-route="home"') < railSlice.indexOf('data-v5-route="addons"') && !railSlice.includes('data-v5-route="chat"') && !railSlice.includes('data-v5-route="work"') && !railSlice.includes('data-v5-route="objects"') && !railSlice.includes('data-v5-route="new_session"') && !railSlice.includes('New Session'));
  assert.ok(railSlice.includes('>Projects</button>') && railSlice.includes('>Sessions</button>') && !railSlice.includes('Projects (') && !railSlice.includes('Sessions (') && railSlice.includes('data-v5-proj="hive"') && railSlice.includes('data-v5-proj="local-tool"'));
  assert.ok(railSlice.includes('>hive<') && railSlice.includes('>local-tool<'), 'folder-backed projects must display exact folder basename only');
  assert.ok(railSlice.includes('v5-rail-loc') && railSlice.includes('title="hive (Cloud, 1 running)"') && railSlice.includes('title="local-tool (Mac)"'));
  assert.ok(!railSlice.includes('<span>Views</span>') && !railSlice.includes('data-v5-view="goals"') && !railSlice.includes('Knowledge') && railSlice.includes('Settings') && !railSlice.includes('Always-On'));

  // Sessions tab in rail lists standalone sessions with Cloud/Local icons
  const sessRailHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home', railTab: 'sessions' }, projects: allProjs, views, market: [], esc });
  const sRailSlice = sessRailHtml.slice(sessRailHtml.indexOf('id="v5-rail"'), sessRailHtml.indexOf('</aside>'));
  assert.ok(sRailSlice.includes('data-v5-session="a:20"') && sRailSlice.includes('Brainstorm') && sRailSlice.includes('Scratchpad'));

  // 3b. Sidebar shows completed task counts (unread done in green, read done muted, never noisy N active)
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
  const localBtn = doneRail.match(/data-v5-proj="local-tool"[\s\S]*?<\/button>/)?.[0] || '';
  assert.ok(doneRail.includes('v5-meta v5-good">1</span>') && !doneRail.includes('1 done') && localBtn && !localBtn.includes('v5-meta') && !doneRail.includes(' active</span>'));

  // 4. v2 minimal 48px header has title + clickable muted runtime subtitle + icon-only Panel toggle (NO standalone Logs tab, NO header segmented pills, NO Live App, NO ov-menu)
  const subBarSlice = projRailHtml.slice(projRailHtml.indexOf('class="v5-sub-bar"'), projRailHtml.indexOf('class="v5-agent-wrap"'));
  assert.ok(subBarSlice.includes('data-v5-atfilt="prompts"') && !subBarSlice.includes('v5-hdr-title') && subBarSlice.includes('data-v5-runtime-menu="1"') && subBarSlice.includes('data-v5-runtime="Cloud"') && subBarSlice.includes('data-v5-rp-toggle="1"') && !subBarSlice.includes('v5-rt-badge') && !subBarSlice.includes('data-v5-atab-sess='));
  assert.ok(!projRailHtml.includes('data-v5-atab-sess="logs"') && !subBarSlice.includes('Live App') && !subBarSlice.includes('Subagents') && !subBarSlice.includes('ov-menu') && !projRailHtml.includes('Open Folder'));
  const idxSrc = fs.readFileSync(path.join(import.meta.dirname, 'index.html'), 'utf8');
  const v5Src = fs.readFileSync(path.join(import.meta.dirname, 'calm-rail-v5.js'), 'utf8');
  assert.ok(!idxSrc.includes('Open Folder') && !v5Src.includes('Open Folder') && !v5Src.includes('Live App'));

  // 5. Knowledge view route renders tabs switching across all derived views
  const viewHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'view', viewId: 'goals' }, projects: allProjs, views, market: [], esc });
  assert.ok(viewHtml.includes('v5-view-tabs') && viewHtml.includes('data-v5-view="goals"') && viewHtml.includes('data-v5-view="notes"'));

  // 6. Right-click context menu (both project and standalone session with Assign folder -> Project)
  const ctxHtml = renderCalmRailShellHtml({ state: st, ui: { route: 'home', ctxMenu: { x: 100, y: 120, kind: 'session', taskId: 201, rootTaskId: 201, title: 'Brainstorm', status: 'needs', pinned: false, hasFolder: false } }, projects: allProjs, views, market: [], esc });
  assert.ok(ctxHtml.includes('id="v5-ctx-menu"') && ctxHtml.includes('data-v5-ctx-close="backdrop"') && ctxHtml.includes('Resume session') && ctxHtml.includes('Pin to Home') && ctxHtml.includes('Rename session') && !ctxHtml.includes('Stage in Life Coach') && ctxHtml.includes('Assign folder → Project…') && ctxHtml.includes('Run Local on Mac') && ctxHtml.includes('Hand off to Cloud VM') && ctxHtml.includes('Retire session') && !ctxHtml.includes('Open Folder'));

  // 7. Right-side panel Files tab (Markdown viewer + project files sorting .md first) & Browser tab (saved/discovered links, Pick element, no Machine Code)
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
    browserState: { url: 'http://localhost:3000', pickMode: true, history: ['http://localhost:3000'], historyIdx: 0, links: normLinks },
  });
  assert.ok(brInteractiveHtml.includes('id="v5-browser-frame"') && brInteractiveHtml.includes('/api/browser/proxy?url=http%3A%2F%2Flocalhost%3A3000') && brInteractiveHtml.includes('data-v5-browser-pick="1"') && brInteractiveHtml.includes('aria-pressed="true"') && brInteractiveHtml.includes('Docs') && brInteractiveHtml.includes('Staging') && brInteractiveHtml.includes('Pin') && brInteractiveHtml.includes('title="Browser"') && !brInteractiveHtml.includes('Machine Code') && !brInteractiveHtml.includes('data-v5-browser-mode'));

  // 8. Picked element formatting and serialization
  const chip = formatPickedElementChip({ tag: 'BUTTON', id: 'submit-btn', className: 'primary wide extra' });
  assert.equal(chip, '<button#submit-btn.primary.wide>');
  const elPrompt = formatPickedElementPrompt({ chip, selector: 'button#submit-btn', url: 'http://localhost:3000', text: 'Save changes' });
  assert.ok(elPrompt.includes('<button#submit-btn.primary.wide>') && elPrompt.includes('button#submit-btn') && elPrompt.includes('http://localhost:3000') && elPrompt.includes('Save changes'));
});

test('Auto-link mentioned file paths in inline code and prose while skipping URLs, emails, versions, and domains', () => {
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

test('Interactive controller: New Session folder-to-project, sidebar context menu actions, and Machine Browser element picker -> composer chip', async () => {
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

test('Life Coach is completely removed from Web UI sources and obsolete HTML views do not exist', () => {
  const webDir = import.meta.dirname;
  assert.ok(!fs.existsSync(path.join(webDir, 'planner.html')));
  assert.ok(!fs.existsSync(path.join(webDir, 'life-os.html')));
  for (const file of ['calm-rail-v5.js', 'panels.js', 'index.html', 'chat.js', 'knowledge.html']) {
    const src = fs.readFileSync(path.join(webDir, file), 'utf8');
    assert.ok(!/Life Coach|Stage in Life Coach|\/api\/life\/|life_planner|coach_sources/i.test(src), `${file} must not contain Life Coach references`);
  }
});

test('Approval cards stay minimal with Expand toggle, inline detail preview, ZERO Show details, and ZERO primitive <details> triangles', () => {
  const html = approvalsHtml([{
    id: 'apr-4019', task_id: 4019, tool: 'publish_approval', action: 'publish_action',
    summary: 'Publish release note', target_app: 'Discord', target_url: 'https://discord.com/channels/1',
    detail: JSON.stringify({ format: 'outbound_preview', html: '<div style="border:1px solid #333;padding:12px"><audio controls src="/api/files/sample.wav"></audio><img src="/api/files/compare.png" alt="compare"></div>', raw_detail: 'raw-tech-payload' }),
  }], { openApprovalComments: new Set(), cleanApprovalSummary: s => s, canAlwaysAllow: () => true, esc });
  assert.ok(html.includes('Approve &amp; send') && html.includes('Comment') && html.includes('Decline'));
  assert.ok(html.includes('ap-expand-btn') && html.includes('>Expand</button>'), 'HTML approval card must restore clean Expand toggle');
  for (const banned of ['Edit</button>', 'Expand preview', 'Compact preview', 'Show details', 'Technical details', '<details', 'Lets the agent send/publish this exact content.', 'sample.wav</button>', 'compare.png</button>', 'border:1px solid var(--line);border-radius:10px', '>Approval</small>', 'Always allow this action', 'Discord — discord.com', 'discord.com</div>', 'raw-tech-payload']) {
    assert.ok(!html.includes(banned), `approval HTML must not contain ${banned}`);
  }
  assert.ok(html.includes('body&gt;div:only-child') && html.includes('border:0!important'));
  assert.ok(html.includes('min-height:44px;max-height:320px'), 'HTML preview iframe must auto-fit without forced 160px empty gap');

  const plainHtml = approvalsHtml([{
    id: 'apr-plain', task_id: 4198, tool: 'run_command', action: 'run',
    summary: 'Run deployment script', detail: 'systemctl restart hive-server',
  }], { openApprovalComments: new Set(), cleanApprovalSummary: s => s, canAlwaysAllow: () => false, esc });
  assert.ok(plainHtml.includes('systemctl restart hive-server') && plainHtml.includes('ap-detail-pre'), 'plain detail must render directly inside ap-preview-wrap');
  assert.ok(!plainHtml.includes('Show details') && !plainHtml.includes('<details'), 'plain approval must never render Show details disclosure');

  const ctxHtml = approvalsHtml([
    {
      id: 'apr-ctx-1', task_id: 301, tool: 'run_command', action: 'git_push',
      project: 'studio-app', folder: '/tmp/workspaces/studio-app', task_title: 'Ship OAuth callback fix', agent_name: 'claude:lead',
      summary: 'Push release branch to origin', purpose: 'Deploy hotfix to staging before verification',
      detail: 'git push origin main',
    },
    {
      id: 'apr-ctx-2', task_id: 302, tool: 'run_command', action: 'run',
      folder: '/tmp/workspaces/docs-site/', agent_name: 'codex:worker',
      summary: 'Publish docs build', purpose: 'Publish docs build',
      detail: 'npm run deploy',
    },
  ], { openApprovalComments: new Set(), cleanApprovalSummary: s => s, canAlwaysAllow: () => false, esc });
  assert.ok(ctxHtml.includes('<div class="ap-ctx"><span class="ap-ctx-proj">studio-app</span><span class="ap-ctx-sep" aria-hidden="true">/</span><span class="ap-ctx-task">Ship OAuth callback fix</span></div>'), 'approval card must render project + requesting task title at top');
  assert.ok(ctxHtml.includes('<div class="ap-purpose">Deploy hotfix to staging before verification</div>'), 'approval card must render distinct purpose below headline');
  assert.ok(ctxHtml.includes("onclick=\"openApprovalTask(301,'apr-ctx-1')\""), 'Open task button must invoke openApprovalTask with task_id and approval id');
  assert.ok(ctxHtml.includes('<div class="ap-ctx"><span class="ap-ctx-proj">docs-site</span><span class="ap-ctx-sep" aria-hidden="true">/</span><span class="ap-ctx-task">codex:worker</span></div>'), 'approval card must fall back to folder basename and agent_name');
  assert.equal((ctxHtml.match(/class="ap-purpose"/g) || []).length, 1, 'purpose duplicating headline must be omitted');
  assert.ok(!ctxHtml.includes('·'), 'approval cards must never use middle dot separators');

  const webDir = path.dirname(new URL(import.meta.url).pathname);
  assert.ok(!fs.existsSync(path.join(webDir, 'catchup.html')), 'legacy catchup.html must be deleted');
  for (const file of ['app.css', 'calm-rail-v5.css', 'knowledge.html', 'mcp-tasks.html']) {
    const src = fs.readFileSync(path.join(webDir, file), 'utf8');
    assert.ok(src.includes('::-webkit-details-marker'), `${file} must strip native WebKit disclosure triangles`);
    assert.ok(!/[▸▶]/.test(src), `${file} must not contain hardcoded primitive triangle markers`);
  }
});

test('parseAgentMessage and renderAgentMessageHtml stay clean and attribute child subagents without echoing project slug', () => {
  const resolveTask = id => (id === 140
    ? { id: 140, session_title: 'Worker Session A', title: 'Fallback', project: 'other-proj' }
    : id === 234
      ? { id: 234, session_title: 'demo-font', title: 'Render Visual Mockups for Nav', project: 'demo-font', parent_task_id: 100 }
      : null);
  const f = parseAgentMessage({ who: 'worker #140', text: '[handoff:fact from worker #140]: Live bug report\n\n1. Ghost status' }, { resolveTask, currentProject: 'hive' });
  assert.deepEqual(f, { sourceTaskId: 140, senderLabel: 'Worker Session A', isSubagent: false, kindLabel: 'Fact', body: 'Live bug report\n\n1. Ghost status' });
  const sub = parseAgentMessage({ who: 'worker #234', text: '[handoff:artifact from worker #234]: Rendered mockup' }, { resolveTask, currentProject: 'demo-font' });
  assert.deepEqual(sub, { sourceTaskId: 234, senderLabel: 'Render Visual Mockups for Nav', isSubagent: true, kindLabel: 'Artifact', body: 'Rendered mockup' });
  const subCard = renderAgentMessageHtml(sub, { esc });
  assert.ok(subCard.includes('From subagent') && subCard.includes('Render Visual Mockups for Nav') && !subCard.includes('demo-font') && !subCard.includes('Message from agent'));
  const subExplicit = parseAgentMessage({ who: 'worker #234', text: '[handoff:artifact from subagent #234 (Render Visual Mockups)]: Rendered mockup' });
  assert.deepEqual(subExplicit, { sourceTaskId: 234, senderLabel: 'Render Visual Mockups', isSubagent: true, kindLabel: 'Artifact', body: 'Rendered mockup' });
  const a = parseAgentMessage({ who: 'agent', text: '[handoff:artifact from worker #123]: Saved /tmp/report.md' });
  assert.deepEqual(a, { sourceTaskId: 123, senderLabel: 'Worker #123', isSubagent: false, kindLabel: 'Artifact', body: 'Saved /tmp/report.md' });
  const lr = parseAgentMessage({ who: 'worker #123', text: '[handoff:lock_release from worker #123]: Released build lock' });
  assert.equal(lr.kindLabel, 'Lock release');
  const q = parseAgentMessage({ who: 'agent', text: 'Handoff [question] from #77: Ready to merge?' });
  assert.deepEqual(q, { sourceTaskId: 77, senderLabel: 'Worker #77', isSubagent: false, kindLabel: 'Question', body: 'Ready to merge?' });
  const mh = parseAgentMessage({ who: 'agent', text: 'Message from handoff: Picked up task' });
  assert.deepEqual(mh, { sourceTaskId: 0, senderLabel: 'Agent', isSubagent: false, kindLabel: 'Handoff', body: 'Picked up task' });
  const hf = parseAgentMessage({ who: 'handoff', text: 'Subagent #88 (Audit) finished: All checks green' });
  assert.deepEqual(hf, { sourceTaskId: 88, senderLabel: 'Audit', isSubagent: true, kindLabel: 'Handoff', body: 'Subagent #88 (Audit) finished: All checks green' });
  const dep = parseAgentMessage({ who: 'hive-dependency', text: 'Prerequisites completed — task #151 is now unblocked and ready.' });
  assert.deepEqual(dep, { sourceTaskId: 0, senderLabel: 'Hive dependency', isSubagent: false, kindLabel: 'Dependency', body: 'Prerequisites completed — task #151 is now unblocked and ready.' });
  const dep2 = parseAgentMessage({ who: 'hive-dependency', text: 'Dependency #199 (API) completed! Unblocked.' });
  assert.equal(dep2.sourceTaskId, 199);
  assert.equal(dep2.senderLabel, 'Worker #199');
  assert.equal(parseAgentMessage({ who: 'agent', text: 'Regular assistant reply.' }), null);
  assert.equal(parseAgentMessage({ who: 'owner', text: '[handoff:fact from worker #140]: Ignored' }), null);

  const folded = foldLogBlocks([
    { id: 1, who: 'worker #140', text: '[handoff:fact from worker #140]: Live bug report' },
    { id: 2, who: 'handoff', text: 'Subagent #88 finished' },
    { id: 3, who: 'hive-dependency', text: 'Prerequisites completed — ready.' },
  ], { hidden: new Set(), steps: new Set() });
  assert.equal(folded.length, 3, 'agent-to-agent messages must never be collapsed/hidden by foldLogBlocks');

  const card = renderAgentMessageHtml(f, { time: '02:51', renderBody: b => renderRichOutcomeHtml(b, esc), esc });
  assert.ok(card.includes('class="v5-amsg"') && card.includes('Message from agent') && card.includes('class="v5-amsg-nav"') && card.includes('onclick="openAgentView(140)"') && card.includes('>Worker Session A</span>') && card.includes('<time class="v5-amsg-time">02:51</time>'));
  for (const banned of ['View agent', 'v5-amsg-open', '<svg', 'v5-amsg-ic', '>Fact</span>', '[handoff:fact', '·']) {
    assert.ok(!card.includes(banned), `agent message card must not contain ${banned}`);
  }
  const qCard = renderAgentMessageHtml(q, { esc });
  assert.ok(qCard.includes('>Question</span>'), 'Question kind indicator should still appear when attention is needed');
  const customFnCard = renderAgentMessageHtml(f, { openFn: 'openChat', esc });
  assert.ok(customFnCard.includes('onclick="openChat(140)"') && !customFnCard.includes('View agent'));
  const depCard = renderAgentMessageHtml(dep, { time: '02:54', esc });
  assert.ok(depCard.includes('<span class="v5-amsg-sender">Hive dependency</span>') && !depCard.includes('onclick=') && !depCard.includes('v5-amsg-kind'));
  const xss = renderAgentMessageHtml({ sourceTaskId: 140, senderLabel: '<img src=x onerror=alert(1)>', kindLabel: '<b>Fact</b>', body: '<script>alert(1)</script>' }, { openFn: 'x);alert(1)//', esc });
  assert.ok(!xss.includes('<img src=x') && !xss.includes('<b>Fact</b>') && !xss.includes('<script>alert(1)') && xss.includes('onclick="openAgentView(140)"'));
});

test('createImageLightboxController navigates multi-image galleries and taskOutcomeWorkspaceHtml resolves depends_on_titles', async () => {
  const { createImageLightboxController } = await import('./chat.js');
  const { taskOutcomeWorkspaceHtml } = await import('./panels.js');
  const mkEl = () => {
    const ls = {};
    return {
      open: false, hidden: false, src: '', alt: '', textContent: '', style: {}, naturalWidth: 0, naturalHeight: 0, offsetWidth: 0, offsetHeight: 0, complete: false,
      classList: { toggle() {}, remove() {} },
      addEventListener(t, fn) { (ls[t] ||= []).push(fn); },
      dispatch(t, e = {}) { for (const fn of ls[t] || []) fn({ preventDefault() {}, stopPropagation() {}, target: { closest: () => null }, ...e }); },
      showModal() { this.open = true; },
      close() { this.open = false; this.dispatch('close'); },
    };
  };
  const oldDoc = globalThis.document;
  const docLs = {};
  globalThis.document = {
    addEventListener(t, fn) { (docLs[t] ||= []).push(fn); },
    dispatch(t, e = {}) { for (const fn of docLs[t] || []) fn({ preventDefault() {}, stopPropagation() {}, ...e }); },
  };
  try {
    const dlg = mkEl(), stage = mkEl(), img = mkEl(), prevBtn = mkEl(), nextBtn = mkEl(), countEl = mkEl();
    const lb = createImageLightboxController({ dlg, stage, img, prevBtn, nextBtn, countEl });
    lb.open('/a.png', 'First', [{ src: '/a.png', title: 'First' }, { src: '/b.png', title: 'Second' }, { src: '/c.png', title: 'Third' }], 0);
    assert.equal(dlg.open, true);
    assert.equal(prevBtn.hidden, false);
    assert.equal(nextBtn.hidden, false);
    assert.equal(countEl.textContent, '1 / 3');
    globalThis.document.dispatch('keydown', { key: 'ArrowRight' });
    assert.equal(img.src, '/b.png');
    assert.equal(countEl.textContent, '2 / 3');
    globalThis.document.dispatch('keydown', { key: 'ArrowLeft' });
    globalThis.document.dispatch('keydown', { key: 'ArrowLeft' });
    assert.equal(img.src, '/c.png');
    assert.equal(countEl.textContent, '3 / 3');
    prevBtn.dispatch('click');
    assert.equal(img.src, '/b.png');
    assert.equal(countEl.textContent, '2 / 3');
    // Single image hides arrows & counter
    lb.open('/only.png', 'Only', [{ src: '/only.png', title: 'Only' }], 0);
    assert.equal(prevBtn.hidden, true);
    assert.equal(nextBtn.hidden, true);
    assert.equal(countEl.hidden, true);
  } finally {
    globalThis.document = oldDoc;
  }

  const wsHtml = taskOutcomeWorkspaceHtml({
    inspected: { id: 3001, title: 'Deploy API', status: 'needs', depends_on_ids: [2999], depends_on_titles: ['Set up staging database'], updated: 100 },
    det: null, pTasks: [{ id: 2999, status: 'dropped', title: '' }], now: 200, ago: () => 'now', esc,
  });
  assert.ok(wsHtml.includes('Set up staging database'), 'dropped-prerequisite link must show real prerequisite title from depends_on_titles');
  assert.ok(wsHtml.includes('class="task-ws-dep-link is-dropped"') && !wsHtml.includes('dep-chip'), 'dropped prerequisite must render compact clickable link with dropped indicator and no pill chip');

  // Web iframe autoplay/fullscreen permissions, eager right-panel media preload, and hive-kit/mcp-tasks media readiness
  const panelsSrc = fs.readFileSync(new URL('./panels.js', import.meta.url), 'utf8');
  assert.ok(panelsSrc.includes('allow="autoplay; fullscreen" allowfullscreen'), 'outcome-frame iframe in panels.js must allow autoplay & fullscreen');
  const rpSrc = fs.readFileSync(new URL('./calm-rail-v5-right-panel.js', import.meta.url), 'utf8');
  assert.ok(rpSrc.includes('v5-rp-video" controls playsinline preload="metadata"') && rpSrc.includes('v5-rp-audio" controls preload="metadata"'), 'right-panel video/audio preview must use preload="metadata"');
  const kitSrc = fs.readFileSync(new URL('./hive-kit.html', import.meta.url), 'utf8');
  assert.ok(kitSrc.includes('primeMedia') && kitSrc.includes("preload', 'auto'"), 'hive-kit.html must upgrade deferred media preload before first play');
});

test('Universal Task Outcome selection and commenting across HTML widgets, images, diffs, and arbitrary elements', async () => {
  const { renderRichOutcomeHtml, renderDiffOutcomeHtml, createImageLightboxController } = await import('./chat.js');
  const { taskOutcomeWorkspaceHtml } = await import('./panels.js');
  const { formatPickedElementChip, formatPickedElementPrompt } = await import('./calm-rail-v5-right-panel.js');

  // 1. Images keep click-to-lightbox .ev-shot while exposing hover-only Quote affordance (never "Comment")
  const richHtml = renderRichOutcomeHtml('![System diagram](/api/files/123-diagram.png)\n\nProse line.', esc);
  assert.ok(richHtml.includes('class="ev-shot-wrap" data-outcome-el="image" data-outcome-src="/api/files/123-diagram.png" data-outcome-label="System diagram"'));
  assert.ok(richHtml.includes('<button type="button" class="ev-shot"') && richHtml.includes('onclick="openLightbox(\'/api/files/123-diagram.png\',\'System diagram\')"'));
  assert.ok(richHtml.includes('data-comment-el="1"') && richHtml.includes('commentOutcomeElement(this)') && richHtml.includes('title="Quote image" aria-label="Quote image">Quote</button>') && !richHtml.includes('>Comment</button>'));

  // 2. Task Outcome Changes renders clickable file rows opening in right sidebar (zero inline diff-body expansion) + clean Quote affordance
  const diffHtml = renderDiffOutcomeHtml('diff --git a/app.js b/app.js\nindex 111..222 100644\n--- a/app.js\n+++ b/app.js\n@@ -1,3 +1,3 @@ fn a()\n ctx1\n-old1\n+new1\n@@ -20,3 +20,3 @@ fn b()\n ctx2\n-old2\n+new2', esc);
  assert.ok(diffHtml.startsWith('<details class="diff-wrap"><summary class="diff-sum-bar">') && !diffHtml.includes('<details class="diff-wrap" open'), 'Changes disclosure must default to collapsed');
  assert.ok(diffHtml.includes('class="diff-file-card diff-file-row"') && diffHtml.includes('data-outcome-el="diff" data-outcome-label="app.js"') && !diffHtml.includes('class="diff-body"') && diffHtml.includes('data-v5-open-diff="app.js"') && diffHtml.includes('data-v5-diff-key=') && diffHtml.includes('Changes') && diffHtml.includes('1 file') && diffHtml.includes('diff-comment-btn') && diffHtml.includes('commentOutcomeElement(this)') && diffHtml.includes('title="Quote diff" aria-label="Quote diff">Quote</button>') && !diffHtml.includes('>Comment</button>'));
  assert.ok(!diffHtml.includes('diff --git') && !diffHtml.includes('index 111') && !diffHtml.includes('--- a/app.js') && !diffHtml.includes('+++ b/app.js') && !diffHtml.includes('@@ -1,3') && !diffHtml.includes('@@ -20,3'), 'must strip raw git plumbing & hunk headers');
  const fileIdDup = deduplicateOutcomeHistory([{ id: 601, rev: 1, at: 100, status: 'done', outcome: 'Rendered [shot](/api/files/18874/shot.png) and verified fix at abc1234 [R12].', is_current: false }, { id: 0, rev: 2, at: 200, status: 'done', outcome: 'Rendered [shot](/api/files/18877/shot.png) and verified fix at def5678 [R13].', is_current: true }]);
  assert.ok(fileIdDup.length === 1 && fileIdDup[0].rev === 1 && fileIdDup[0].outcome.includes('18877'));
  const nearDupHist = [{ id: 701, rev: 1, at: 100, status: 'done', outcome: 'Initial draft summary of completely separate billing migration', outcome_html: '<div>billing</div>', is_current: false }, { id: 702, rev: 2, at: 200, status: 'done', outcome: 'Fixed header alignment and spacing across sidebar prompt rows', is_current: false }, { id: 0, rev: 3, at: 300, status: 'done', outcome: 'Fixed the header alignment and spacing cleanly across all sidebar prompt rows', is_current: true }];
  const nearDedup = deduplicateOutcomeHistory(nearDupHist), resolvedNear = resolveOutcomeRevisionView({ outcome_history: nearDupHist });
  assert.deepEqual([nearDedup.map(r => r.rev), nearDedup.map(r => r.id), resolvedNear.history.length], [[1, 2], [701, 0], 2]);
  assert.equal(deduplicateOutcomeHistory([{ id: 801, rev: 1, status: 'done', outcome: 'Same summary', outcome_diff: 'diff --git a/x.js b/x.js\n@@ -1 +1 @@\n-a\n+b' }, { id: 0, rev: 2, status: 'done', outcome: 'Same summary', outcome_diff: 'diff --git a/x.js b/x.js\n@@ -1 +1 @@\n-b\n+c', is_current: true }]).length, 2);
  const multiHtml = renderDiffOutcomeHtml('diff --git a/a.swift b/a.swift\n@@ -1 +1,2 @@\n-oldA\n+newA1\n+newA2\ndiff --git a/b.py b/b.py\n@@ -1,2 +1 @@\n-oldB1\n-oldB2\n+newB\ndiff --git a/c.ts b/c.ts\n@@ -1 +1 @@\n-oldC\n+newC\ndiff --git a/d.rs b/d.rs\n@@ -1 +1 @@\n-oldD\n+newD', esc);
  assert.ok(multiHtml.startsWith('<details class="diff-wrap"><summary class="diff-sum-bar">') && !multiHtml.includes('class="diff-body"') && multiHtml.includes('4 files') && multiHtml.includes('+5') && multiHtml.includes('-5') && !multiHtml.includes('is-single') && multiHtml.includes('data-v5-open-diff="a.swift"') && multiHtml.includes('data-v5-open-diff="d.rs"') && multiHtml.includes('data-outcome-label="b.py"') && multiHtml.includes('data-outcome-label="c.ts"') && multiHtml.includes('data-outcome-label="d.rs"'));

  // 3. Task Outcome wraps outcome_html iframe with widget comment affordance, omits retired Select button, and wraps Listen shortcut in .v5-kbd-hint
  const wsHtml = taskOutcomeWorkspaceHtml({
    inspected: { id: 4614, title: 'Audit widget', status: 'done', outcome: 'Done', updated: 100 },
    det: { id: 4614, outcome: 'Done', outcome_html: '<section>Widget text</section>', updated: 100 },
    pTasks: [], now: 200, ago: () => 'now', esc,
  });
  assert.ok(!wsHtml.includes('data-outcome-select-toggle') && !wsHtml.includes('toggleOutcomeSelect(') && !wsHtml.includes('>Select<') && !wsHtml.includes('Select element'), 'Select button must be absent from Task Detail');
  assert.ok(wsHtml.includes('<span class="v5-kbd-hint">⌘L</span>') || wsHtml.includes('<span class="v5-kbd-hint">Ctrl+L</span>'), 'Listen shortcut must be wrapped in .v5-kbd-hint');
  assert.ok(wsHtml.includes('class="outcome-frame-wrap" data-outcome-el="widget"') && wsHtml.includes('class="outcome-frame"') && wsHtml.includes('title="Quote widget" aria-label="Quote widget">Quote</button>') && !wsHtml.includes('>Comment</button>'));

  // 4. Lightbox Comment button invokes onComment with active image item and closes dialog
  const mkEl = () => { const ls = {}; return { open: false, hidden: false, src: '', alt: '', textContent: '', style: {}, naturalWidth: 0, naturalHeight: 0, offsetWidth: 0, offsetHeight: 0, complete: false, classList: { toggle() {}, remove() {} }, addEventListener(t, fn) { (ls[t] ||= []).push(fn); }, dispatch(t, e = {}) { for (const fn of ls[t] || []) fn({ preventDefault() {}, stopPropagation() {}, target: { closest: () => null }, ...e }); }, showModal() { this.open = true; }, close() { this.open = false; this.dispatch('close'); } }; };
  const oldDoc = globalThis.document; globalThis.document = { addEventListener() {} };
  try {
    const dlg = mkEl(), stage = mkEl(), img = mkEl(), commentBtn = mkEl(); let commented = null;
    const lb = createImageLightboxController({ dlg, stage, img, commentBtn, onComment: item => { commented = item; } });
    lb.open('/api/files/123-diagram.png', 'System diagram', [{ src: '/api/files/123-diagram.png', title: 'System diagram' }], 0);
    assert.equal(dlg.open, true); commentBtn.dispatch('click'); assert.equal(dlg.open, false);
    assert.deepEqual(commented, { src: '/api/files/123-diagram.png', title: 'System diagram' });
  } finally { globalThis.document = oldDoc; }

  // 5. Image and structured element formatting into composer chips & prompts
  assert.equal(formatPickedElementChip({ kind: 'image', label: 'Hero screenshot' }), 'Image: Hero screenshot');
  assert.equal(formatPickedElementChip({ kind: 'widget', label: 'Rules matrix' }), 'Widget: Rules matrix');
  assert.equal(formatPickedElementPrompt({ kind: 'image', label: 'Hero screenshot', src: '/api/files/hero.png' }), '> Selected image: `Hero screenshot` (/api/files/hero.png)');

  // 6. hive-kit.html + index.html bridge text selection, ⌘E, and element picking out of .outcome-frame iframes
  const kitSrc = fs.readFileSync(new URL('./hive-kit.html', import.meta.url), 'utf8');
  assert.ok(kitSrc.includes("send('selection',") && kitSrc.includes("send('quote',") && kitSrc.includes('hive:clearSelection') && kitSrc.includes('user-select:text'));
  const idxSrc = fs.readFileSync(new URL('./index.html', import.meta.url), 'utf8');
  assert.ok(idxSrc.includes("document.querySelectorAll('iframe.outcome-frame')") && idxSrc.includes("type === 'selection'") && idxSrc.includes('id="lb-comment" aria-label="Quote image" title="Quote image">Quote</button>') && idxSrc.includes('toggleOutcomeSelect') && idxSrc.includes('#v5-root .task-ws'));
  const appCss = fs.readFileSync(new URL('./app.css', import.meta.url), 'utf8');
  assert.match(appCss, /\.md-rich \.ev-shot\s*\{[^}]*padding:0;[^}]*border:0;[^}]*background:transparent;/, '.ev-shot wrapper must be borderless with zero card padding');
  assert.match(appCss, /\.md-rich \.ev-shot img\s*\{[^}]*border-radius:10px;[^}]*border:1px solid var\(--line\);/, '.ev-shot img must carry the single clean hairline border');
  assert.match(appCss, /\.el-comment-btn[^{]*\{[^}]*top:8px;\s*right:8px;/, 'Quote pill must sit cleanly inside top-right corner of image');
});

test('renderRichOutcomeHtml renders single-asterisk *italic* safely alongside **bold**', () => {
  const html = renderRichOutcomeHtml('Use **bold** and *italic* or *two words*, skip foo*bar*baz and 2 * 3 * 4 and lone *star.', esc);
  assert.ok(html.includes('<strong>bold</strong>'), 'double-asterisk bold must render as <strong>');
  assert.ok(html.includes('<em>italic</em>') && html.includes('<em>two words</em>'), 'single-asterisk italic must render as <em>');
  assert.ok(html.includes('foo*bar*baz') && html.includes('2 * 3 * 4') && html.includes('lone *star.'), 'mid-word, spaced, and unmatched asterisks must not become <em>');
  const detHtml = renderRichOutcomeHtml('Lead.\n\n<details><summary>Details: Summary table &amp; &quot;full&quot; &#39;inventory&#39; &lt;tier&gt;</summary>\n- Row 1\n</details>', esc);
  assert.ok(detHtml.includes(`<summary>Details: Summary table &amp; &quot;full&quot; 'inventory' &lt;tier&gt;</summary>`) && !detHtml.includes('&amp;amp;'), `must never double-escape HTML entities in <summary>: ${detHtml}`);
});

test('Needs-attention error recovery suppresses duplicate Context/Waiting-on text above it and task diffs open in Right Side Panel', async () => {
  const { clarifyNeedsHtml } = await import('./chat.js');
  const errTask = {
    id: 3650, agent_id: 10, project: 'hive', title: 'Sync release branch', status: 'needs', needs_is_error: true, updated: 500,
    why: 'Quota limit reached on current provider',
    need: 'Switch provider or retry once quota resets',
  };
  const wsHtml = taskOutcomeWorkspaceHtml({
    inspected: errTask, det: { id: 3650, updated: 500, why: errTask.why, need: errTask.need, outcome: '' },
    pTasks: [errTask], now: 1000, ago: () => '1m', esc,
  });
  assert.ok(!wsHtml.includes('>Context<') && !wsHtml.includes('>Waiting on<'), 'taskOutcomeWorkspaceHtml must NOT repeat Context (why) or Waiting on (need) above error recovery');
  assert.ok(!wsHtml.includes('owner-reply-box'), 'legacy .owner-reply-box must be purged');
  const recHtml = clarifyNeedsHtml(errTask, `${errTask.why} — ${errTask.need}`, esc, [{ id: 'codex', label: 'Codex', default: true }], false);
  const fullHtml = renderCalmRailShellHtml({
    state: { now: 1000, tasks: [errTask], projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 10, lead_task_id: 3650 }], approvals: [], apps: [], objects: [], nodes: [] },
    ui: { route: 'task', taskId: 3650 }, projects: deriveProjects({ tasks: [errTask], projects: [{ slug: 'hive', name: 'Hive', has_folder: true, lead_agent_id: 10, lead_task_id: 3650 }] }),
    views: [], market: [], taskOutcomeHtml: wsHtml, taskErrorRecoveryHtml: recHtml, esc,
  });
  assert.ok(fullHtml.includes('aria-label="Recovery actions"') && fullHtml.includes('Switch to Codex'));
  assert.equal((fullHtml.match(/Quota limit reached on current provider/g) || []).length, 1, 'error why text appears exactly once');
  assert.equal((fullHtml.match(/Switch provider or retry once quota resets/g) || []).length, 1, 'error need text appears exactly once');

  const diffCardHtml = renderDiffOutcomeHtml('diff --git a/src/ui.js b/src/ui.js\n@@ -1 +1 @@\n-old()\n+new()\n', esc);
  assert.ok(diffCardHtml.includes('data-v5-open-diff="src/ui.js"') && diffCardHtml.includes('data-v5-open-file="src/ui.js"'), 'task diff file header button opens directly in Right Side Panel inline-diff view');
});

test('Activity & logs coalesces duplicate running+done tool steps and omits repeated subagent names', async () => {
  const { taskOutcomeWorkspaceHtml, coalesceOutcomeSteps } = await import('./panels.js');
  const { stepInfo } = await import('./chat.js');
  const subName = 'Diagnose 30 staging items & /preview prediction quality';
  const steps = [
    { id: 1, at: 100, who: 'tool-item', text: JSON.stringify({ id: 'c1', type: 'mcpToolCall', tool: 'inspect', arguments: { topic: 'vitals' }, status: 'inProgress', output: '' }) },
    { id: 2, at: 101, who: 'tool-item', text: JSON.stringify({ id: 'c1', type: 'mcpToolCall', tool: 'inspect', arguments: { topic: 'vitals' }, status: 'completed', output: 'ok' }) },
    { id: 3, at: 102, who: 'tool-item', text: JSON.stringify({ id: 'c2', type: 'mcpToolCall', tool: 'spawn_subagent', arguments: { title: subName }, status: 'inProgress', output: '' }) },
    { id: 4, at: 103, who: 'tool-item', text: JSON.stringify({ id: 'c2', type: 'mcpToolCall', tool: 'spawn_subagent', arguments: { title: subName }, status: 'completed', output: 'launched' }) },
    { id: 5, at: 104, who: 'tool-item', source: 'subagent', subagent_name: subName, text: JSON.stringify({ id: 'r1', tool: 'read_file', arguments: { path: 'a.ts' }, status: 'completed', output: 'a' }) },
    { id: 6, at: 105, who: 'tool-item', source: 'subagent', subagent_name: subName, text: JSON.stringify({ id: 'r2', tool: 'read_file', arguments: { path: 'b.ts' }, status: 'completed', output: 'b' }) },
  ];
  assert.equal(coalesceOutcomeSteps(steps, stepInfo).length, 4, '2 running+done pairs coalesce into 2 rows + 2 distinct reads = 4');
  const html = taskOutcomeWorkspaceHtml({
    inspected: { id: 4820, title: 'Audit staging chars', status: 'working', updated: 200 },
    det: { id: 4820, updated: 200, steps, active_subagent: { id: 'task-99', name: subName, status: 'working' } },
    pTasks: [], now: 300, ago: () => 'now', stepInfo, esc,
  });
  assert.equal((html.match(/<span>inspect<\/span>/g) || []).length, 1, 'inspect step appears once');
  assert.equal((html.match(/Launched subagent:/g) || []).length, 1, 'Launched subagent appears once');
  assert.ok(!html.includes(`class="v5-meta" style="margin-left:6px;flex:none">${esc(subName)}`), 'repeated single/primary subagent label is omitted on consecutive Read rows');

  const multiHtml = taskOutcomeWorkspaceHtml({
    inspected: { id: 4821, title: 'Multi subagent task', status: 'done', updated: 200 },
    det: { id: 4821, updated: 200, steps: [
      { id: 10, at: 10, who: 'tool-item', source: 'subagent', subagent_name: 'Alpha Worker', text: JSON.stringify({ id: 'a1', tool: 'read_file', arguments: { path: '1.ts' }, status: 'completed' }) },
      { id: 11, at: 11, who: 'tool-item', source: 'subagent', subagent_name: 'Alpha Worker', text: JSON.stringify({ id: 'a2', tool: 'read_file', arguments: { path: '2.ts' }, status: 'completed' }) },
      { id: 12, at: 12, who: 'tool-item', source: 'subagent', subagent_name: 'Beta Worker', text: JSON.stringify({ id: 'b1', tool: 'read_file', arguments: { path: '3.ts' }, status: 'completed' }) },
    ] },
    pTasks: [], now: 300, ago: () => 'now', stepInfo, esc,
  });
  assert.equal((multiHtml.match(/Alpha Worker/g) || []).length, 1, 'Alpha Worker shown only on first row of contiguous run');
  assert.equal((multiHtml.match(/Beta Worker/g) || []).length, 1, 'Beta Worker shown when speaker changes');
});

test('Settings Rules & Vault review badge, framed hive-kit direct actions, and glass-box Proposed/Triage UI', async () => {
  const base = { settingsTab: 'rules', accountList: [], sources: [], ago: () => 'now', esc };
  const noRev = devicesPageHtml({ ...base, state: { nodes: [], rules: [{ id: 1, text: 'Keep calm' }], rules_review_counts: { proposed: 0, triage: 0 } } });
  assert.ok(noRev.includes('Agent Rules (1)') && !noRev.includes('to review') && !noRev.includes('<dialog') && !noRev.includes('Standing instructions'));
  const withRev = devicesPageHtml({ ...base, state: { nodes: [], rules: [{ id: 1, text: 'Keep calm' }], rules_review_counts: { proposed: 2, triage: 1 } } });
  assert.ok(withRev.includes('3 to review') && withRev.includes('var(--accent,#5b9bf8)') && withRev.includes("openSettingsSubView('kb','Agent Rules','rules','proposed')") && !withRev.includes('<dialog') && !/#(?:eab308|eab354|facc15|fbbf24|fde047|f59e0b|ffd700)/i.test(withRev));
  const triOnly = devicesPageHtml({ ...base, state: { nodes: [], rules: [], rules_review_counts: { proposed: 0, triage: 2 } } });
  assert.ok(triOnly.includes('2 to review') && triOnly.includes("openSettingsSubView('kb','Agent Rules','rules','triage')"));
  const kbSub = devicesPageHtml({ ...base, state: { nodes: [] }, settingsSubView: { kind: 'kb', title: 'Agent Rules', tab: 'rules', focus: 'proposed' } });
  assert.ok(kbSub.includes('/api/knowledge/view?tab=rules&chrome=single&focus=proposed') && !kbSub.includes('<dialog'));

  const kitSrc = fs.readFileSync(new URL('./hive-kit.html', import.meta.url), 'utf8');
  const sdkCode = kitSrc.match(/<script id="hive-sdk">([\s\S]*?)<\/script>/)[1].replace('/*hive*/{}', '{"home":"/api/knowledge"}');
  const runSdk = ({ native = false } = {}) => {
    const calls = { fetch: [], post: [], native: [] };
    const win = { webkit: native ? { messageHandlers: { hive: { postMessage: m => calls.native.push(m) } } } : undefined };
    const ctx = {
      window: win, parent: { postMessage: m => calls.post.push(m) }, location: { href: 'http://127.0.0.1/api/knowledge/view' },
      localStorage: { getItem: () => '{}', setItem() {} },
      document: { readyState: 'complete', addEventListener() {}, querySelectorAll: () => [], documentElement: {}, body: null },
      MutationObserver: class { observe() {} }, addEventListener() {}, removeEventListener() {}, setTimeout, clearTimeout,
      fetch: (url, opts) => { calls.fetch.push({ url, body: JSON.parse(opts.body) }); return Promise.resolve({ ok: true, json: async () => ({ ok: true }) }); },
    };
    vm.runInNewContext(sdkCode, ctx);
    return { hive: win.hive, calls };
  };
  const webFramed = runSdk({ native: false });
  await webFramed.hive.action({ kind: 'dry_run_rule', id: 9, direct: true });
  assert.equal(webFramed.calls.fetch.length, 1);
  assert.equal(webFramed.calls.fetch[0].url, '/api/knowledge/action');
  assert.equal(webFramed.calls.post.length, 0, 'framed direct action must fetch directly instead of postMessage');
  await webFramed.hive.action({ kind: 'point', selector: '#x' });
  assert.equal(webFramed.calls.post.length, 1, 'non-direct framed actions still bridge via parent.postMessage');
  const macNative = runSdk({ native: true });
  await macNative.hive.action({ kind: 'dry_run_rule', id: 9, direct: true });
  assert.equal(macNative.calls.native.length, 1, 'Mac WKWebView native bridge must be preserved');
  assert.equal(macNative.calls.fetch.length, 0);

  const kbSrc = fs.readFileSync(new URL('./knowledge.html', import.meta.url), 'utf8');
  assert.ok(!/<select\b/i.test(kbSrc), 'knowledge.html must have zero native <select>');
  assert.ok(!/[▸▶]/.test(kbSrc), 'knowledge.html must have zero primitive triangle markers');
  assert.ok(!/#(?:eab308|eab354|facc15|fbbf24|fde047|f59e0b|ffd700|d97706|ca8a04)\b/i.test(kbSrc), 'knowledge.html must have zero yellow hexes');
  assert.ok(!/>(?:Confirm|OK|Proceed|Submit)<\/button>/i.test(kbSrc), 'knowledge.html must use Verb+Target button labels, never bare Confirm/OK');
  for (const tok of [
    'data-rf="proposed"', 'data-rf="triage"', '/api/knowledge/slice?tab=triage', 'data-draft="kb:prop:',
    'Global (all projects)', 'File path filter', '<details class="kb-sub"', 'Diff literal ban', 'Command ban', 'Shell check',
    'Copy rules.json snippet', '0 false positives across', 'Run dry-run', 'dry_run_rule', 'Activate rule', 'Activate despite matches',
    'Save draft', 'edit_rule_proposal', 'Dismiss proposal', 'dismiss_rule_proposal', 'confirm_rule_proposal',
    'resolve_triage_cluster', 'Merge &amp; archive duplicates', 'Keep all as-is', 'Narrow scope', 'Archive cluster',
  ]) assert.ok(kbSrc.includes(tok), `knowledge.html missing required glass-box element: ${tok}`);
  // Verify knowledge.html JS parses cleanly and renders Proposed + Triage states accurately
  const kbJs = kbSrc.match(/<script>([\s\S]*?)<\/script>/)[1]
    .replace('/*kb*/{}', JSON.stringify({
      projects: [{ slug: 'hive', title: 'Hive', path: '/repo/hive' }],
      rules: [], summary: { proposed_rules: 2, triage_clusters: 1 }, _deferred: { triage: true },
      proposed_rules: [
        { id: 11, text: 'Ban native select', scope: '', dry_run: { clean: true, commits_scanned: 10, files_scanned: 4, false_positive_count: 0 } },
        { id: 12, text: 'Check lint', scope: 'folder:/repo/hive', check_cmd: 'npm test', dry_run: { clean: false, false_positive_count: 2, commits_scanned: 8, files_scanned: 3, matches: [{ commit: 'abc1234', file: 'web/a.html' }] } },
      ],
    }))
    .replace("rawTab='/*kb_tab*/'", "rawTab='rules'").replace("singleMode=/*kb_single*/0", "singleMode=1").replace("open='/*kb_open*/'", "open='proposed'");
  const els = {}, mkNode = () => ({ innerHTML: '', classList: { toggle() {} }, addEventListener() {}, style: {}, querySelectorAll: () => [] });
  els.kb = mkNode(); els['kb-master'] = mkNode(); els['kb-detail'] = mkNode(); els['kb-note'] = mkNode(); els['kb-q'] = mkNode(); els['kb-bar'] = mkNode(); els['kb-tabs'] = mkNode();
  const sliced = [];
  vm.runInNewContext(kbJs, {
    document: { getElementById: id => els[id] || null, activeElement: null, querySelectorAll: () => [] },
    window: { hive: { draft: () => '' } }, navigator: { platform: 'MacIntel' }, location: { search: '' },
    addEventListener() {}, fetch: u => { sliced.push(u); return Promise.resolve({ ok: true, json: async () => ({ triage_clusters: [] }) }); }, setTimeout, clearTimeout,
  });
  assert.ok(els['kb-master'].innerHTML.includes('Proposed (2)') && els['kb-master'].innerHTML.includes('Triage (1)') && els['kb-master'].innerHTML.includes('class="on" data-rf="proposed"'));
  assert.ok(els['kb-detail'].innerHTML.includes('0 false positives across 10 commits &amp; 4 files') && els['kb-detail'].innerHTML.includes('data-draft="kb:prop:11:text"') && !els['kb-detail'].innerHTML.includes('<details class="kb-sub" open'));
  assert.equal(sliced.length, 0, 'triage slice must stay lazy until Triage tab is selected');
});

test('Clarification dedupe and zero default disclosure triangles across Mac, iOS, Web, and Svelte 5', async () => {
  const { dedupeClarificationText } = await import('./chat.js');
  const dup = 'Clarification selected:\n- Scope: Production\n- Mode: Fast\n\nScope: Production\nMode: Fast';
  assert.equal(dedupeClarificationText(dup), 'Clarification selected:\n- Scope: Production\n- Mode: Fast');
  assert.equal(dedupeClarificationText('Clarification selected:\n- Scope: Production\nNote: run tests'), 'Clarification selected:\n- Scope: Production\nNote: run tests');
  const repoRoot = new URL('../..', import.meta.url);
  for (const rel of ['product-design/web/app.css', 'product-design/web/calm-rail-v5.css', 'product-design/web/hive-kit.html', 'product-design/app/src/styles/tokens.css']) {
    const src = fs.readFileSync(new URL(rel, repoRoot), 'utf8');
    assert.ok(src.includes('::-webkit-details-marker') && src.includes('list-style:none') || src.includes('list-style: none'), `${rel} must strip default browser disclosure triangles`);
  }
  for (const dir of ['automation/desktop/mac', 'automation/phone/ios/ui']) {
    const full = new URL(dir, repoRoot);
    for (const f of fs.readdirSync(full).filter(x => x.endsWith('.swift'))) {
      const src = fs.readFileSync(new URL(`${dir}/${f}`, repoRoot), 'utf8');
      assert.ok(!src.includes('DisclosureGroup'), `${dir}/${f} must not use SwiftUI DisclosureGroup`);
      assert.ok(!/[▸▾▶▼►◄]/.test(src), `${dir}/${f} must not contain raw Unicode disclosure triangles`);
    }
  }
});

test('Subagent edit steps extract and render +added/-removed badges and click-to-diff across all edit formats', async () => {
  const { stepInfo, foldLogBlocks, lookupDiffSlice } = await import('./chat.js');
  const { stepGroupHtml } = await import('./panels.js');
  const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const rows = [
    { id: 1, who: 'tool-item', text: JSON.stringify({ id: 'c1', tool: 'edit_file', status: 'inProgress', arguments: { Path: 'output/build_demo.py', Target: 'ctx\nold1\nold2', Replacement: 'ctx\nnew1\nnew2\nnew3' } }) },
    { id: 2, who: 'tool-item', text: JSON.stringify({ id: 'c1', tool: 'edit_file', status: 'completed', arguments: { Path: 'output/build_demo.py' } }) },
    { id: 3, who: 'tool', text: JSON.stringify({ tool: 'edit_file', arguments: { Path: 'output/build_demo.py', Edits: [{ Target: 'a', Replacement: 'b\nc' }, { Target: 'x\ny', Replacement: 'z' }] } }) },
    { id: 4, who: 'tool-item', text: JSON.stringify({ tool: 'write_file', arguments: { Path: 'output/new_script.py', Content: 'l1\nl2\nl3\nl4\n' } }) },
    { id: 5, who: 'files', text: JSON.stringify({ path: 'output/build_demo.py', diff: '@@ -1 +1,2 @@\n-old\n+n1\n+n2\n' }) },
    { id: 6, who: 'tool', text: JSON.stringify({ tool: 'apply_patch', arguments: { input: '*** Begin Patch\n*** Update File: output/build_demo.py\n@@\n-o1\n+n1\n+n2\n*** End Patch' } }) },
    { id: 7, who: 'files', text: JSON.stringify({ path: 'output/build_demo.py', added: 0, removed: 0, output: 'Made 1 replacement in output/build_demo.py (+14/-3 lines).' }) },
  ];
  const sEdits = stepInfo(rows[2]), sWrite = stepInfo(rows[3]), sDiff = stepInfo(rows[4]), sPatch = stepInfo(rows[5]), sOut = stepInfo(rows[6]);
  assert.deepEqual([sEdits.added, sEdits.removed], [3, 3]);
  assert.deepEqual([sWrite.added, sWrite.removed], [4, 0]);
  assert.deepEqual([sDiff.added, sDiff.removed], [2, 1]);
  assert.deepEqual([sPatch.added, sPatch.removed, sPatch.filePath], [2, 1, 'output/build_demo.py']);
  assert.deepEqual([sOut.added, sOut.removed], [14, 3]);
  const folded = foldLogBlocks(rows, { steps: new Set(['tool', 'tool-item', 'files']), rawSub: true });
  assert.equal(folded.length, 1);
  assert.deepEqual([folded[0].steps[0].added, folded[0].steps[0].removed], [3, 2], 'coalescing running->done must preserve +3 -2 and inline diff');
  assert.ok(folded[0].steps[0].diff.includes('+new3') && folded[0].summaryLabel.includes('+28 -10'));
  const html = stepGroupHtml(folded[0], { isOpen: true, esc });
  assert.ok(html.includes('Edited output/build_demo.py') && html.includes('step-add v5-diff-stat-add">+3</span>') && html.includes('step-del v5-diff-stat-del">-2</span>'));
  assert.ok(html.includes('data-v5-open-diff="output/build_demo.py"') && html.includes('data-v5-diff-key="ds:'));
  const dk = html.match(/data-v5-diff-key="(ds:\d+)"/)?.[1] || '';
  assert.ok(lookupDiffSlice(dk).includes('+new3'), 'registered diff slice must open inline diff on click');
});

test('Clickable rule citations auto-link in prose, route hive://rule/<id>, and focus exact rule in knowledge.html', () => {
  const html = renderRichOutcomeHtml('Applied R42, (R42 / R99), and [R42] while skipping https://example.com/R42, https://example.com/?q=R42, foo/R42.png, R42-foo, and `R42`.', esc);
  assert.equal((html.match(/href="hive:\/\/rule\/42"/g) || []).length, 3, 'standalone R42, parenthesized R42, and [R42] must all link to hive://rule/42');
  assert.ok(html.includes(`<a href="hive://rule/42" class="hive-jump" onclick="event.preventDefault();openHiveTarget('hive://rule/42')">R42</a>`));
  assert.ok(html.includes(`<a href="hive://rule/99" class="hive-jump" onclick="event.preventDefault();openHiveTarget('hive://rule/99')">R99</a>`));
  assert.ok(html.includes('https://example.com/R42') && html.includes('https://example.com/?q=R42') && html.includes('R42-foo') && html.includes('<code>R42</code>'));
  assert.ok(html.includes('hive://file?path=foo%2FR42.png') && !html.includes('hive://file?path=foo%2F<a'));

  const subCalls = [], dlgCalls = [];
  resolveHiveTarget('hive://rule/42', { openSettingsSubView: (...a) => subCalls.push(a), go() {} });
  resolveHiveTarget('hive://rules/99', { openSingleKbDialog: (...a) => dlgCalls.push(a), go() {} });
  assert.deepEqual(subCalls, [['kb', 'Agent Rules', 'rules', 'r:42']]);
  assert.deepEqual(dlgCalls, [['rules', 'Agent Rules', 'r:99']]);

  const kbSrc = fs.readFileSync(new URL('./knowledge.html', import.meta.url), 'utf8');
  const runKb = focus => {
    const kbJs = kbSrc.match(/<script>([\s\S]*?)<\/script>/)[1]
      .replace('/*kb*/{}', JSON.stringify({
        projects: [], summary: { proposed_rules: 1 }, _deferred: { triage: true },
        rules: [{ id: 42, text: 'Keep layout calm', scope: '' }],
        proposed_rules: [{ id: 77, text: 'Proposed check', scope: '' }],
      }))
      .replace("rawTab='/*kb_tab*/'", "rawTab='rules'").replace("singleMode=/*kb_single*/0", "singleMode=1").replace("open='/*kb_open*/'", `open='${focus}'`);
    const els = {}, mkNode = () => ({ innerHTML: '', classList: { toggle() {} }, addEventListener() {}, style: {}, querySelectorAll: () => [] });
    els.kb = mkNode(); els['kb-master'] = mkNode(); els['kb-detail'] = mkNode(); els['kb-note'] = mkNode(); els['kb-q'] = mkNode(); els['kb-bar'] = mkNode(); els['kb-tabs'] = mkNode();
    vm.runInNewContext(kbJs, {
      document: { getElementById: id => els[id] || null, activeElement: null, querySelectorAll: () => [] },
      window: { hive: { draft: () => '' } }, navigator: { platform: 'MacIntel' }, location: { search: '' },
      addEventListener() {}, fetch: () => Promise.resolve({ ok: true, json: async () => ({}) }), setTimeout, clearTimeout,
    });
    return els;
  };
  const activeEls = runKb('r:42');
  assert.ok(activeEls['kb-detail'].innerHTML.includes('Edit Rule R42') && activeEls['kb-detail'].innerHTML.includes('data-saverule="42"') && activeEls['kb-detail'].innerHTML.includes('Keep layout calm'));
  const propEls = runKb('r:77');
  assert.ok(propEls['kb-master'].innerHTML.includes('class="on" data-rf="proposed"') && propEls['kb-detail'].innerHTML.includes('data-pconf="77"'));
  const missEls = runKb('r:999');
  assert.ok(missEls['kb-note'].innerHTML.includes('Rule R999'));
});

test('Subagent step coalescer merges truncated running+completed command twins and settles stale running pills', async () => {
  const { foldLogBlocks } = await import('./chat.js');
  const { stepLabelsMatch } = await import('./trace-craft.js');
  const shortRun = '$ ffprobe -v error -show_entries format=duration,size,bit_rat...';
  const fullDone = '$ ffprobe -v error -show_entries format=duration,size,bit_rate -show_entries stream=codec';
  assert.equal(stepLabelsMatch(shortRun, fullDone), true);
  assert.equal(stepLabelsMatch('$ ls -la /tmp...', '$ ls -la /tmp/a'), false, 'short <24 char prefix must not false-merge');
  const rows = [
    { id: 1, who: 'session input', text: 'System prompt' },
    { id: 2, who: 'session input', text: 'System prompt' },
    { id: 3, who: 'tool-item', text: JSON.stringify({ id: 'c1', tool: 'run_command', status: 'inProgress', arguments: { command: 'ffprobe -v error -show_entries format=duration,size,bit_rat...' } }) },
    { id: 4, who: 'command', text: `${fullDone}\ncodec=h264` },
    { id: 5, who: 'tool-item', text: JSON.stringify({ id: 'c2', tool: 'run_command', status: 'inProgress', arguments: { command: 'ls -la /var/work/project/output/work /var/work/project...' } }) },
    { id: 6, who: 'command', text: '$ ls -la /var/work/project/output/work /var/work/project/output/final\nclip.mp4' },
    { id: 7, who: 'tool-item', text: JSON.stringify({ id: 'c3', tool: 'run_command', status: 'inProgress', arguments: { command: 'ffprobe -v error -select_streams v:0 -read_intervals 38.6%3...' } }) },
    { id: 8, who: 'tool-item', text: JSON.stringify({ id: 'c4', tool: 'read_file', status: 'completed', arguments: { path: 'output/report.json' } }) },
    { id: 9, who: 'tool-item', text: JSON.stringify({ id: 'c5', tool: 'read_file', status: 'inProgress', arguments: { path: 'output/a.json' } }) },
    { id: 10, who: 'tool-item', text: JSON.stringify({ id: 'c6', tool: 'read_file', status: 'inProgress', arguments: { path: 'output/b.json' } }) },
  ];
  const active = foldLogBlocks(rows, { steps: new Set(['tool-item', 'command']), rawSub: true, isWorking: true });
  assert.equal(active.filter(b => b.who === 'session input').length, 1, 'consecutive duplicate session input must collapse');
  const st = active.find(b => b.steps).steps;
  assert.equal(st.length, 6, 'both running+completed command twins must merge into 1 step each');
  assert.equal(st[0].label, fullDone);
  assert.equal(st[0].badge, '');
  assert.equal(st[1].badge, '');
  assert.equal(st[2].badge, '', 'historical running step followed by another tool must lose stale running pill');
  assert.deepEqual([st[4].badge, st[5].badge], ['running', 'running'], 'trailing parallel batch stays running while active');
  const settled = foldLogBlocks(rows, { steps: new Set(['tool-item', 'command']), rawSub: true, isWorking: false });
  assert.equal(settled.find(b => b.steps).steps.filter(x => x.badge === 'running').length, 0, 'inactive subagent must have 0 running badges');
});

test('Linked task URLs (hive://task/<id> & hive://tasks/<id>) resolve cleanly and switch Task Detail overlay across same & different projects', async () => {
  const mdHtml = renderRichOutcomeHtml('See [Alpha](hive://task/123) and [Beta](hive://tasks/456?log=9).', esc);
  assert.ok(mdHtml.includes(`href="hive://task/123"`) && mdHtml.includes(`openHiveTarget('hive://task/123')`));
  assert.ok(mdHtml.includes(`href="hive://tasks/456?log=9"`) && mdHtml.includes(`openHiveTarget('hive://tasks/456?log=9')`));

  const calls = [], browserUrls = [];
  const deps = { go: (...a) => calls.push(a), openBrowserUrl: u => browserUrls.push(u) };
  resolveHiveTarget('hive://task/123', deps);
  resolveHiveTarget('hive://tasks/456/', deps);
  resolveHiveTarget('HIVE://TASKS/789?foo=1&log=4#sec', deps);
  resolveHiveTarget('hive://task/0', deps);
  resolveHiveTarget('hive://task-view/99', deps);
  assert.deepEqual(calls, [['chat', 123, 'dashboard'], ['chat', 456, 'dashboard'], ['chat', 789, 'chat']]);
  assert.deepEqual(browserUrls, ['/api/tasks/99/view']);

  const { createCalmRailV5Controller } = await import('./calm-rail-v5.js');
  const now = 1_777_100_000_000;
  const projects = [
    { slug: 'alpha', name: 'Alpha', path: '/tmp/alpha', has_folder: true, lead_agent_id: 10, lead_task_id: 101 },
    { slug: 'beta', name: 'Beta', path: '/tmp/beta', has_folder: true, lead_agent_id: 20, lead_task_id: 201 },
  ];
  const tasks = [
    { id: 101, agent_id: 10, project: 'alpha', title: 'Alpha One', status: 'done', updated: now - 2000, reviewed_at: 0 },
    { id: 102, agent_id: 10, project: 'alpha', title: 'Alpha Two', status: 'done', updated: now - 1000, reviewed_at: 0 },
    { id: 201, agent_id: 20, project: 'beta', title: 'Beta One', status: 'done', updated: now - 1500, reviewed_at: 0 },
    { id: 202, agent_id: 20, project: 'beta', title: 'Beta Two', status: 'done', updated: now - 500, reviewed_at: 0 },
    { id: 301, agent_id: 30, project: '', title: 'Solo Task', status: 'done', updated: now - 300, reviewed_at: 0 },
  ];
  const st = { now, projects, tasks, approvals: [], apps: [], always_on_agents: [], objects: [], nodes: [] };
  const byId = new Map(tasks.map(t => [t.id, t])), fetched = [], rl = new Map();
  let html = '';
  const root = { id: 'v5-root', hidden: false, get innerHTML() { return html; }, set innerHTML(v) { html = v; }, contains: () => false, querySelector: () => null, querySelectorAll: () => [], addEventListener: (t, f) => (rl.get(t) || rl.set(t, []).get(t)).push(f) };
  const od = globalThis.document, oh = globalThis.history, ol = globalThis.location;
  globalThis.document = { body: { classList: { add() {}, remove() {} }, append() {} }, activeElement: null, getElementById: id => (id === 'v5-root' ? root : null), querySelector: () => null, addEventListener() {} };
  globalThis.history = { replaceState() {} }; globalThis.location = { hash: '' };
  try {
    const ctl = createCalmRailV5Controller({
      api: async () => ({ ok: true, log: [], subagents: [], prompts: [] }), esc, byId: () => byId, getState: () => st,
      fetchOutcome: id => fetched.push(id), markTaskRead: id => { const x = byId.get(id); if (x) x.reviewed_at = now; },
      renderSessionLogs: () => '', renderTaskOutcome: t => `<div>Outcome ${t?.id}</div>`, renderApprovals: () => '', renderSettingsBody: () => '',
    });
    ctl.openProject('alpha'); ctl.openTask(101);
    assert.equal(ctl.getTaskId(), 101); assert.equal(ctl.getActiveProject(), 'alpha');
    // Switch to same-project task while already inside Task Detail overlay
    resolveHiveTarget('hive://task/102', { go: (v, id) => { if (v === 'chat' && id) ctl.openTask(id); } });
    assert.equal(ctl.getTaskId(), 102); assert.equal(ctl.getActiveProject(), 'alpha');
    assert.ok(html.includes('data-v5-task-canvas="102"') && html.includes('Outcome 102'));
    // Switch to cross-project task via plural hive://tasks/201 -> updates overlay, project context, back label, and unread stepper
    resolveHiveTarget('hive://tasks/201', { go: (v, id) => { if (v === 'chat' && id) ctl.openTask(id); } });
    assert.equal(ctl.getTaskId(), 201); assert.equal(ctl.getActiveProject(), 'beta');
    assert.ok(html.includes('data-v5-task-canvas="201"') && html.includes('Outcome 201') && html.includes('Back to beta'));
    // Delegated click on bare <a href="hive://tasks/301"> inside root switches to standalone session task
    let prevented = false;
    for (const f of rl.get('click') || []) await f({ defaultPrevented: false, preventDefault() { prevented = true; }, stopPropagation() {}, target: { closest: sel => (sel === 'a[href]' ? { getAttribute: () => 'hive://tasks/301' } : null) } });
    assert.equal(prevented, true); assert.equal(ctl.getTaskId(), 301); assert.equal(ctl.getActiveProject(), '');
    assert.ok(html.includes('data-v5-task-canvas="301"') && fetched.includes(102) && fetched.includes(201) && fetched.includes(301));
  } finally { globalThis.document = od; globalThis.history = oh; globalThis.location = ol; }
});



