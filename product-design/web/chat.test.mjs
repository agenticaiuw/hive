import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { renderRichOutcomeHtml, rendersDecisionInline, inlineDecisionCardHtml, selectedChoiceChipHtml, activeDecisionTask } from './chat.js';
import { coachLogsHtml, homePageHtml, taskOutcomeWorkspaceHtml, resolveOutcomeRevisionView, syncViewedOutcomeRev } from './panels.js';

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
