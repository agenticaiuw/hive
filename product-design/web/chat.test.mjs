import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { renderRichOutcomeHtml } from './chat.js';
import { coachLogsHtml, homePageHtml, taskOutcomeWorkspaceHtml } from './panels.js';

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
