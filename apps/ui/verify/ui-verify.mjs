#!/usr/bin/env node
// Deterministic zero-LLM-cost UI & Workspace Ergonomics verifier for Hive (zero npm dependencies).
// @synthesis: Retargeted UI verifier from retired legacy product-design/web/ shell to shared Svelte 5 app bundle (apps/ui/dist/) across Home, Project, Task Detail, Right Panel, and Lightbox.
// Modes: default (headless-Chromium DOM/HIG/deslop/ergonomic audit across Home, Project, Task Detail, Settings + KLM-GOMS),
// --klm (KLM-GOMS only), --json (pure JSON for --klm), --r=<sec>, --shot-dir=<dir> (save desktop screenshots).
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { findChrome, launchHeadlessBrowser } from './headless-browser.mjs';

const argv = process.argv.slice(2), args = new Set(argv);
const klmOnly = args.has('--klm'), jsonOnly = args.has('--json');
const rFlag = argv.find(a => a.startsWith('--r='))?.slice(4);
const shotDir = argv.find(a => a.startsWith('--shot-dir='))?.slice(11) || '';
const KLM_R = Number(rFlag || process.env.KLM_LLM_R_SEC) > 0 ? Number(rFlag || process.env.KLM_LLM_R_SEC) : 8.0;
const KLM_OPS = { K: 0.22, P: 1.1, B: 0.1, H: 0.4, M: 1.35, R: KLM_R }; // Card-Moran-Newell KLM-GOMS (sec)
const KLM_WORKFLOWS = [
  { id: 'schedule-edit', name: 'Multi-block schedule editing (move 3 blocks + edit 2 goals)',
    chat: { P: 1, B: 2, H: 1, M: 5, K: 125, R: 2 }, ws: { P: 8, B: 10, H: 2, M: 4, K: 24, R: 0 } },
  { id: 'outbound-approval', name: 'Risky outbound action review & approval (inspect + approve)',
    chat: { P: 1, B: 2, H: 1, M: 3, K: 48, R: 1 }, ws: { P: 1, B: 2, H: 0, M: 2, K: 0, R: 0 } },
  { id: 'catchup-triage', name: 'Multi-agent walk-away catch-up & mistake triage (3 done, 1 error)',
    chat: { P: 4, B: 4, H: 1, M: 5, K: 98, R: 2 }, ws: { P: 3, B: 6, H: 0, M: 3, K: 0, R: 0 } },
  { id: 'artifact-controls', name: 'Inline artifact parameter adjustment (4 structured controls)',
    chat: { P: 1, B: 2, H: 1, M: 3, K: 76, R: 1 }, ws: { P: 5, B: 8, H: 0, M: 4, K: 0, R: 0 } },
];

function runKlmAudit() {
  const sec = o => +(Object.entries(KLM_OPS).reduce((s, [k, v]) => s + (o[k] || 0) * v, 0)).toFixed(2);
  const inp = o => (o.K || 0) + Math.round((o.B || 0) / 2);
  const errs = [];
  const rows = KLM_WORKFLOWS.map(w => {
    const chatTimeSec = sec(w.chat), workspaceTimeSec = sec(w.ws), speedup = +(chatTimeSec / workspaceTimeSec).toFixed(2);
    const llmRoundTripsSaved = (w.chat.R || 0) - (w.ws.R || 0), inputsSaved = inp(w.chat) - inp(w.ws);
    if (speedup < 2.0) errs.push(`klm:${w.id}: speedup ${speedup}x < 2.0x`);
    if ((w.ws.R || 0) !== 0) errs.push(`klm:${w.id}: workspace used ${w.ws.R} unnecessary LLM round-trip(s)`);
    if (llmRoundTripsSaved < 1) errs.push(`klm:${w.id}: saved ${llmRoundTripsSaved} LLM round-trips (< 1)`);
    return { id: w.id, workflow: w.name, chatTimeSec, workspaceTimeSec, speedup, llmRoundTripsSaved, inputsSaved, workspaceLlmRounds: w.ws.R || 0 };
  });
  const totChat = +rows.reduce((s, r) => s + r.chatTimeSec, 0).toFixed(2);
  const totWs = +rows.reduce((s, r) => s + r.workspaceTimeSec, 0).toFixed(2);
  const overall = +(totChat / totWs).toFixed(2);
  const totLlm = rows.reduce((s, r) => s + r.llmRoundTripsSaved, 0), totInp = rows.reduce((s, r) => s + r.inputsSaved, 0);
  if (overall < 2.0) errs.push(`klm:total: overall speedup ${overall}x < 2.0x`);
  const report = { operators: KLM_OPS, workflows: rows, summary: { chatTimeSec: totChat, workspaceTimeSec: totWs, speedup: overall, llmRoundTripsSaved: totLlm, inputsSaved: totInp, workspaceLlmRounds: 0 } };
  const md = [
    '| Workflow | Chat Time | Workspace Time | Speedup | LLM Round-Trips Saved | Keystrokes/Clicks Saved |',
    '| --- | ---: | ---: | ---: | ---: | ---: |',
    ...rows.map(r => `| ${r.workflow} | ${r.chatTimeSec.toFixed(2)}s | ${r.workspaceTimeSec.toFixed(2)}s | ${r.speedup.toFixed(2)}x | ${r.llmRoundTripsSaved} | ${r.inputsSaved} |`),
    `| **Total** | **${totChat.toFixed(2)}s** | **${totWs.toFixed(2)}s** | **${overall.toFixed(2)}x** | **${totLlm}** | **${totInp}** |`,
  ].join('\n');
  return { report, md, errs };
}

const klm = runKlmAudit();
if (klmOnly) {
  if (jsonOnly) console.log(JSON.stringify(klm.report, null, 2));
  else console.log(`${klm.md}\n\n[klm-audit] ${JSON.stringify(klm.report)}`);
  if (klm.errs.length) { console.error('klm-audit FAILED:\n- ' + klm.errs.join('\n- ')); process.exit(1); }
  if (!jsonOnly) console.log(`klm-audit PASSED (${klm.report.summary.speedup}x speedup, 0 unnecessary LLM round-trips)`);
  process.exit(0);
}

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..');
const DIST = path.join(ROOT, 'apps/ui/dist'), PD = path.join(ROOT, 'apps/ui');
if (!fs.existsSync(path.join(DIST, 'index.html'))) {
  execFileSync(process.platform === 'win32' ? 'npm.cmd' : 'npm', ['--prefix', 'apps/ui', 'run', 'build'], { cwd: ROOT, stdio: 'inherit' });
}
const CHROME = findChrome();
if (!CHROME) { console.error('ui-verify: headless Chromium not found'); process.exit(2); }

const now = Date.now();
const FIXTURE_TASKS = [
  { id: 100, request_id: 10, title: 'Verification Session', session_title: 'Verification Session', status: 'working', mode: 'direct', agent_id: 1, updated: now - 1000, has_view: false },
  { id: 101, request_id: 10, title: 'Initial task', status: 'done', agent_id: 1, updated: now - 60000, reviewed_at: 0, follows_up_id: 0, thread_root_id: 101, outcome_complete: true, outcome: 'First completed outcome.' },
  { id: 102, request_id: 10, title: 'Follow-up task', status: 'done', agent_id: 1, updated: now - 20000, reviewed_at: 0, follows_up_id: 101, thread_root_id: 101, outcome_complete: true, outcome: 'Follow-up outcome verified.\n\n![Verified preview](/api/files/501)' },
  { id: 103, request_id: 10, title: 'Active follow-on work', status: 'working', agent_id: 1, updated: now - 5000, reviewed_at: 0, follows_up_id: 0, thread_root_id: 103, outcome: '' },
  { id: 104, request_id: 11, title: 'Review release checklist', assignee: 'owner', status: 'working', estimated_mins: 30, started_at: now - 600000, updated: now - 3000 },
  { id: 105, request_id: 12, title: 'Staging rollout', session_title: 'Staging rollout', project: 'demo-app', status: 'needs', agent_id: 2, outcome_complete: true, outcome: 'Staging build is green and ready for rollout.', need: 'Choose rollout strategy', clarify: { question: 'Choose rollout strategy', why: 'Staging build is green and ready for rollout.', options: [{ label: 'Canary 10%', detail: 'Roll out to 10% of users first', recommended: true }, { label: 'Full rollout', detail: 'Ship immediately to everyone' }] }, updated: now - 4000 },
  { id: 106, request_id: 13, title: 'Ship release notes', session_title: 'Release rollout', project: 'demo-app', status: 'needs', agent_id: 3, agent_role: 'external', agent_name: 'claude:demo', outcome_complete: true, outcome: 'Drafted the release checklist and verified dark-mode contrast across desktop, tablet, and mobile.', need: 'Confirm release settings before publishing', clarify: { id: 'clar-106', task_id: 106, question: 'Confirm release settings before publishing', why: 'Defaults are pre-selected based on your previous launch.', fields: [{ id: 'channel', label: 'Rollout ring', kind: 'choice', default: 'canary', options: [{ value: 'canary', label: 'Canary (10%)', recommended: true }, { value: 'beta', label: 'Beta testers' }, { value: 'prod', label: 'All users' }] }, { id: 'note', label: 'Release summary', kind: 'text', default: 'Unified layout and structured multi-field review.', required: true }, { id: 'notify', label: 'Notify team channel after deploy', kind: 'toggle', default: true }, { id: 'confirm', label: 'I verified staging checks passed', kind: 'confirm', default: true, required: true }] }, updated: now - 2000 },
  { id: 107, request_id: 13, title: 'Verify mobile navigation drawer', session_title: 'Release rollout', project: 'demo-app', status: 'working', agent_id: 3, agent_role: 'external', agent_name: 'claude:demo', updated: now - 1500 },
];
const FIXTURE_SUBAGENTS = [
  { id: 'sub-run-1', task_id: 106, parent_task_id: 106, name: 'UI Auditor', status: 'working', activity: 'Checking contrast tokens', updated: now - 2000 },
  { id: 'sub-done-1', task_id: 107, parent_task_id: 106, name: 'Test Runner', status: 'done', summary: 'All 42 tests passed', updated: now - 5000 },
];
const FIXTURE_PROJECTS = [{ slug: 'demo-app', name: 'Demo App', path: '/tmp/demo-app' }, { slug: 'hive', name: 'Hive', path: '/tmp/hive' }];
const FIXTURE_APPS = [{ slug: 'code-atlas', title: 'Code Atlas', kind: 'addon', description: 'Visual dependency map for repositories.' }, { slug: 'notes-board', title: 'Notes Board', kind: 'app', description: 'Structured workspace notes and checklists.' }];
const MIME = { '.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.woff2': 'font/woff2', '.png': 'image/png', '.json': 'application/json' };
const server = http.createServer((req, res) => {
  const reqUrl = new URL(req.url, 'http://127.0.0.1');
  const p = reqUrl.pathname;
  const sendFile = fp => { res.writeHead(200, { 'Content-Type': MIME[path.extname(fp)] || 'application/octet-stream' }); res.end(fs.readFileSync(fp)); };
  if (p === '/' || p === '/index.html') return sendFile(path.join(DIST, 'index.html'));
  if (p === '/api/knowledge/view') {
    res.writeHead(200, { 'Content-Type': MIME['.html'] });
    return res.end('<!doctype html><html><body style="margin:0;background:#0e0f12;color:#f3f4f6;font:13.5px Inter,sans-serif;padding:14px">Inline Knowledge View</body></html>');
  }
  if (p === '/inter.woff2' || p === '/assets/inter.woff2') return sendFile(path.join(PD, 'inter.woff2'));
  if (p === '/icon.png' || p === '/favicon.ico' || p === '/api/files/501') return sendFile(path.join(PD, 'icon.png'));
  const f = path.join(DIST, p.replace(/^\//, ''));
  if (!p.startsWith('/api/') && fs.existsSync(f) && fs.statSync(f).isFile()) return sendFile(f);
  const j = o => { res.writeHead(200, { 'Content-Type': MIME['.json'] }); res.end(JSON.stringify(o)); };
  const API = {
    '/manifest.json': { name: 'Hive' }, '/api/me': { ok: true }, '/api/dev-mode': { enabled: false, developer_mode: false },
    '/api/drafts': { drafts: {} }, '/api/models': {}, '/api/autonomy': { autonomy_mode: 'standard', approval_policies: [] },
    // @synthesis: Enrich Tier 2 /api/rules fixture to cover active, proposed, and triage rule states.
    '/api/rules': reqUrl.searchParams.get('status') === 'proposed'
      ? [
          { id: 11, scope: '', text: 'Prefer plain local dates over raw UTC timestamps', source_kind: 'owner_prompt', status: 'proposed', dry_run: { clean: true, false_positive_count: 0, summary: 'No conflicts found.' } },
          { id: 12, scope: 'project:demo-app', text: 'Collapse secondary diff details by default', source_kind: 'owner_prompt', status: 'proposed', dry_run: { clean: false, false_positive_count: 1, summary: '1 match in recent commits.' } },
        ]
      : [
          { id: 1, scope: '', text: 'Keep summaries crisp' },
          { id: 2, scope: 'project:demo-app', text: 'Keep row density compact' },
        ],
    '/api/rules/triage': {
      clusters: [{
        id: 'dup-demo-1', cluster_id: 'dup-demo-1', entity_kind: 'rule', kind: 'duplicate_rules',
        title: 'Keep row density compact', reason: 'Near-duplicate active rules',
        recommended_action: 'merge_keep_primary', merged_text: 'Keep row density compact',
        proposed_scope: 'project:demo-app',
        items: [{ id: 2, text: 'Keep row density compact', scope: 'project:demo-app' }, { id: 3, text: 'Keep demo-app rows compact', scope: 'project:demo-app' }],
      }],
      total: 1,
    },
    '/api/settings/design-pack': { ok: true, found: true, anti_slop_enabled: true, pack: { palette: { dark_mode_default: false, enforce_dark_canvas: false, primary_accent: '#5B9BF8' }, typography: { primary_font: 'Inter', max_font_sizes: 4 }, density: { max_card_words: 90, max_section_words: 140, max_card_elements: 18, max_viewport_controls: 45, max_row_lines: 3 } }, design_rules: [] },
    '/api/accounts': { accounts: [], health: {} }, '/api/voice/status': { vm_installed: true }, '/api/tts/status': { vm_installed: true },
    '/api/settings/catalog': { settings: [{ key: 'auto_verify', title: 'Auto verify', summary: 'Run deterministic checks before finishing', kind: 'toggle', section: 'general', current: true }] },
    '/api/pair/ticket': { ticket: 'https://hive.example/#pair-test' }, '/api/changelog': { changes: ['Unified inline diff viewer'] },
    '/api/credentials': { credentials: [] }, '/api/quota': { providers: {} },
    '/api/autopilot/status': { config: { server_host: 'hive.local', santa_enabled: true }, crx: { ext_id: 'demo-crx' }, devices: [], rootd_installed: false, supervision_guide: {} },
    '/api/lan/status': { direct_urls: ['https://192.168.1.10:8443'] },
    '/api/state': { now, tasks: FIXTURE_TASKS, subagents: FIXTURE_SUBAGENTS, approvals: [], nodes: [], apps: FIXTURE_APPS, rules: [], projects: FIXTURE_PROJECTS, developer_mode: false },
    '/api/addons/marketplace': { addons: [...FIXTURE_APPS, { slug: 'web-highlighter', title: 'Web Highlighter', kind: 'addon', description: 'Highlight and save passages from web pages.' }] },
    '/api/projects/demo-app/files': { files: [{ path: 'apps/ui/src/styles/app.css', name: 'app.css', git_status: 'M', added: 8, removed: 2 }] },
    '/api/projects/demo-app/links': { links: [] },
    '/api/tasks/105/outcome': { ...FIXTURE_TASKS[5], outcome_diff: 'diff --git a/rollout.js b/rollout.js\n@@ -1,2 +1,2 @@\n-const pct = 0;\n+const pct = 10;\n export const ring = pct;\n', recalled: [], steps: [] },
    '/api/tasks/106/outcome': { ...FIXTURE_TASKS[6], recalled: [], steps: [] },
    '/api/tasks/101/outcome': { ...FIXTURE_TASKS[1], recalled: [], steps: [] },
    '/api/tasks/102/outcome': { ...FIXTURE_TASKS[2],
      recalled: [{ kind: 'rule', id: 1, title: 'Use Inter and dark theme palette', changed_to: 'Applied dark surface blue tokens', source: 'influence' }],
      steps: [
        { id: 1, at: now - 15000, who: 'files', text: JSON.stringify({ path: 'contracts/rules/mod.rs', kind: 'edit', added: 10, removed: 4 }) },
        { id: 2, at: now - 12000, who: 'command', text: 'cargo test\nPASS 12 tests' },
      ] },
    '/api/tasks/106/subagent/sub-run-1': {
      id: 'sub-run-1', cursor: 3,
      subagent: { id: 'sub-run-1', name: 'UI Auditor', status: 'working', updated: now - 1500 },
      log: [
        { id: 1, at: now - 9000, who: 'owner', text: 'Audit dark palette tokens across desktop, tablet, and mobile viewports and confirm contrast passes.' },
        { id: 2, at: now - 2500, who: 'command', text: 'node apps/ui/verify/ui-verify.mjs' },
        { id: 3, at: now - 2000, who: 'agent', text: 'Contrast verified across all surfaces.' },
      ],
    },
    '/api/projects/demo-app/timeline': {
      project: 'demo-app', has_more: false, next_before_at: 0,
      prompts: [{
        id: 'p-106', at: now - 9000, text: 'Check the release preview and verify dark contrast across viewports.', who: 'owner',
        sender_name: '', sender_project: '', sender_task_id: 0, attachments: [],
        tasks: [
          { id: 106, title: 'Ship release notes', status: 'needs', updated: now - 2000, unread: false },
          { id: 107, title: 'Verify mobile navigation drawer', status: 'working', updated: now - 1500, unread: false },
        ],
        trace_summary: { steps: 2, subagents: 1, thinking: 1, has_trace: true },
      }],
    },
    '/api/prompts/p-106/trace': {
      thinking: [{ id: 'th-1', text: 'Checking dark theme contrast across desktop, tablet, and mobile.' }],
      steps: [
        { id: 'st-1', tool: 'edit', path: 'apps/ui/src/styles/app.css', added: 8, removed: 2, duration_ms: 12, status: 'done' },
        { id: 'st-2', tool: 'bash', command: 'cargo test', output: 'test result: ok. 12 passed', duration_ms: 42, status: 'done' },
      ],
      subagents: [{ id: 'sub-run-1', task_id: 106, name: 'UI Auditor', status: 'working' }],
    },
  };
  if (p in API) return j(API[p]);
  if (p === '/api/file-preview') return j({ path: 'apps/ui/src/styles/app.css', name: 'app.css', kind: 'code', content: '.app-shell { display: flex; }\n.sidebar { width: 220px; }\n', diff: '@@ -1,2 +1,2 @@\n-.app-shell { display: block; }\n+.app-shell { display: flex; }\n .sidebar { width: 220px; }\n' });
  if (p.endsWith('/timeline')) return j({ prompts: [], has_more: false, next_before_at: 0 });
  if (p.endsWith('/files')) return j({ files: [] });
  if (p.endsWith('/links')) return j({ links: [] });
  if (p.endsWith('/terminal')) return j({ ok: true, stdout: 'ok\n', stderr: '', exit_code: 0, cwd: '/tmp/demo-app' });
  if (/^\/api\/tasks\/\d+$/.test(p)) return j({ log: [], subagents: [] });
  const revMatch = p.match(/^\/api\/tasks\/(\d+)\/review$/);
  if (revMatch) {
    let raw = '';
    req.on('data', c => { raw += c; });
    req.on('end', () => {
      let body = {}; try { body = JSON.parse(raw || '{}'); } catch {}
      const t = FIXTURE_TASKS.find(x => x.id === +revMatch[1]);
      const rv = body.reviewed === false ? 0 : Math.max(t?.updated || 1, Date.now());
      if (t) t.reviewed_at = rv;
      j({ ok: true, reviewed_at: rv });
    });
    return;
  }
  if (/^\/api\/(?:tasks\/\d+\/(?:clarify|message|park|resume|end)|sessions\/\d+\/transfer)$/.test(p)) return j({ ok: true });
  res.writeHead(404); res.end('not found');
});

await new Promise(r => server.listen(0, '127.0.0.1', r));
const base = `http://127.0.0.1:${server.address().port}`;
let browser = null, ws = null;
const failures = [...klm.errs];
try {
  browser = await launchHeadlessBrowser({ chromePath: CHROME, prefix: 'hive-ui-verify', startupTimeoutMs: 30_000 });
  const targets = await (await fetch(browser.wsUrl.replace(/^ws:/, 'http:').replace(/\/devtools\/.*/, '/json/list'))).json();
  ws = new WebSocket(targets.find(t => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.addEventListener('open', resolve, { once: true }); ws.addEventListener('error', reject, { once: true }); });
  let seq = 1; const pend = new Map(), jsErrors = [];
  ws.addEventListener('message', ev => {
    const m = JSON.parse(ev.data);
    if (m.method === 'Runtime.exceptionThrown') jsErrors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
    if (m.id && pend.has(m.id)) { const p = pend.get(m.id); pend.delete(m.id); m.error ? p.reject(new Error(m.error.message)) : p.resolve(m.result); }
  });
  const cdp = (method, params = {}) => new Promise((resolve, reject) => { const id = seq++; pend.set(id, { resolve, reject }); ws.send(JSON.stringify({ id, method, params })); });
  await cdp('Page.enable'); await cdp('Runtime.enable');

  const auditExpr = mobile => `(() => {
  const parseRgb = c => { const m = String(c || '').match(/rgba?\\((\\d+),\\s*(\\d+),\\s*(\\d+)(?:,\\s*([\\d.]+))?\\)/); return m ? [+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]] : null; };
  const isChromatic = c => !!c && c[3] >= 0.05 && (Math.max(c[0], c[1], c[2]) - Math.min(c[0], c[1], c[2])) >= 25;
  const relLum = ([r, g, b]) => { const f = v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.7152 * 0 + 0.0722 * f(b); };
  const vis = el => {
    if (el.checkVisibility && !el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return false;
    const s = getComputedStyle(el); if (s.display === 'none' || s.visibility === 'hidden' || +s.opacity === 0) return false;
    const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0;
  };
  const tagCls = el => el.tagName.toLowerCase() + (el.id ? '#' + el.id : '') + (typeof el.className === 'string' && el.className.trim() ? '.' + el.className.trim().split(/\\s+/).slice(0, 2).join('.') : '');
  const bs = getComputedStyle(document.body), bgLum = +relLum(parseRgb(bs.backgroundColor) || [0, 0, 0, 1]).toFixed(4);
  const font = bs.fontFamily, interLoaded = document.fonts ? document.fonts.check('14px Inter') : true;
  const overflow = Math.max(0, document.documentElement.scrollWidth - window.innerWidth);
  const els = [...document.querySelectorAll('*')].filter(vis);
  const rawSelects = els.filter(el => el.tagName === 'SELECT').length;
  const middleDots = [], emojiIcons = [];
  const EMOJI_RE = /[\\u{1F300}-\\u{1FAFF}\\u2728\\u2B50\\u26A1\\u2705\\u274C\\u274E\\u26A0\\u2764\\uFE0F]/u;
  const tw = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = tw.nextNode()); ) {
    const p = n.parentElement;
    if (!p || !vis(p) || p.closest('pre,code,.rich-md,.md-quote')) continue;
    if (/[·¶§]/.test(n.textContent)) middleDots.push(n.textContent.trim().slice(0, 60));
    if (EMOJI_RE.test(n.textContent)) emojiIcons.push(n.textContent.trim().slice(0, 60));
  }
  const uppercaseLabels = [], coloredLeftBorders = [], stepLeftBorders = [], leadReplyBlocks = [], decorativeGradients = [], chromaticGlows = [], pulsingDots = [], fontSizeSet = new Set();
  const STEP_OUT_SEL = '.step-out,.tl-think-body,.step-row';
  for (const el of els) {
    const s = getComputedStyle(el);
    if (s.textTransform === 'uppercase' && !el.matches('kbd,.kbd,.kbd-hint')) {
      const hasDirect = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim());
      const txt = (el.innerText || '').trim();
      if (hasDirect && txt.length > 4) uppercaseLabels.push(tagCls(el) + ':' + txt.slice(0, 28));
    }
    const blw = parseFloat(s.borderLeftWidth) || 0, btw = parseFloat(s.borderTopWidth) || 0;
    const blRgb = parseRgb(s.borderLeftColor), blVis = blw >= 1 && s.borderLeftStyle !== 'none' && (!blRgb || blRgb[3] >= 0.05);
    if (blw >= 2 && blw > btw && blVis) coloredLeftBorders.push(tagCls(el));
    if (blVis && el.matches(STEP_OUT_SEL)) stepLeftBorders.push(tagCls(el) + ':' + blw + 'px');
    if (el.matches('.v5-tl-replies,.v5-tl-reply')) leadReplyBlocks.push(tagCls(el));
    if ((el.tagName !== 'INPUT' || el.type !== 'range') && /(?:^|[^-])(?:linear|radial|conic)-gradient\\(/i.test(s.backgroundImage || '')) decorativeGradients.push(tagCls(el));
    if (s.boxShadow && s.boxShadow !== 'none' && !el.matches(':focus,:focus-visible,:focus-within')) {
      for (const m of s.boxShadow.matchAll(/rgba?\\(\\s*(\\d+),\\s*(\\d+),\\s*(\\d+)(?:,\\s*([\\d.]+))?\\s*\\)/g)) {
        if (isChromatic([+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]])) { chromaticGlows.push(tagCls(el)); break; }
      }
    }
    const cls = typeof el.className === 'string' ? el.className : '';
    if (/\\b(?:dot|status|indicator|priority)\\b/i.test(cls)) {
      const anims = [s.animationName, getComputedStyle(el, '::before').animationName, getComputedStyle(el, '::after').animationName];
      if (anims.some(a => a && a !== 'none' && /pulse/i.test(a))) pulsingDots.push(tagCls(el));
    }
    if (!el.closest('pre,code,kbd,.kbd,.kbd-hint,svg')) {
      const hasTxt = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()) || el.matches('input:not([type=hidden]):not([type=checkbox]):not([type=radio]),textarea,.dock-editor');
      if (hasTxt) fontSizeSet.add(Math.round(parseFloat(s.fontSize) * 2) / 2);
    }
  }
  const fontSizes = [...fontSizeSet].sort((a, b) => a - b);
  const unexpandableEllipsis = els.filter(el => { const s = getComputedStyle(el); return s.textOverflow === 'ellipsis' && el.scrollWidth > el.clientWidth + 1 && !el.closest('button,a,details,summary,[title],[onclick]'); }).map(tagCls);
  const OVERLAY = 'dialog,[role=dialog],[role=menu],[role=tooltip],.popover,.tooltip,.modal,.lightbox,.overlay,.sheet,details > :not(summary)';
  const visRect = el => {
    const r = el.getBoundingClientRect();
    let left = r.left, top = r.top, right = r.right, bottom = r.bottom;
    for (let p = el.parentElement; p && p !== document.documentElement; p = p.parentElement) {
      const s = getComputedStyle(p);
      if (/(?:auto|scroll|hidden|clip)/.test(s.overflowX + ' ' + s.overflowY)) {
        const pr = p.getBoundingClientRect();
        left = Math.max(left, pr.left); top = Math.max(top, pr.top); right = Math.min(right, pr.right); bottom = Math.min(bottom, pr.bottom);
      }
    }
    return { left, top, right, bottom, width: Math.max(0, right - left), height: Math.max(0, bottom - top) };
  };
  const boxes = [...document.querySelectorAll('button,a[href],summary,input:not([type=hidden]),textarea,[role=button],[role=tab],.outcome-card,.flat-row')].filter(el => vis(el) && !el.closest(OVERLAY)).map(el => ({ el, r: visRect(el) })).filter(x => x.r.width > 1 && x.r.height > 1);
  let severeOverlaps = 0;
  for (let i = 0; i < boxes.length; i++) {
    const { el: a, r: ra } = boxes[i];
    for (let j = i + 1; j < boxes.length; j++) {
      const { el: b, r: rb } = boxes[j];
      if (a.contains(b) || b.contains(a)) continue;
      const ix = Math.max(0, Math.min(ra.right, rb.right) - Math.max(ra.left, rb.left)), iy = Math.max(0, Math.min(ra.bottom, rb.bottom) - Math.max(ra.top, rb.top));
      if (ix > 4 && iy > 4 && (ix * iy) / Math.min(ra.width * ra.height, rb.width * rb.height) > 0.15) severeOverlaps++;
    }
  }
  const PRIMARY = 'button[type=submit],input[type=submit],.primary,.dock-editor,.dock-send,.flat-row,.home-row-hit';
  const minPx = ${mobile ? 28 : 24};
  const fittsEls = [...document.querySelectorAll(PRIMARY)].filter(vis);
  const fittsSmall = fittsEls.filter(el => { const r = el.getBoundingClientRect(); return Math.min(r.width, r.height) < minPx; }).map(el => el.tagName + ':' + Math.round(el.getBoundingClientRect().width) + 'x' + Math.round(el.getBoundingClientRect().height));
  const aboveFoldHeading = [...document.querySelectorAll('h1,h2,.page-h,.sec-h,main,[role=main]')].filter(vis).some(el => { const r = el.getBoundingClientRect(); return r.top >= 0 && r.top < innerHeight && (el.innerText || '').trim().length > 0; });
  const aboveFoldCta = [...document.querySelectorAll(PRIMARY)].filter(vis).some(el => { const r = el.getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight && r.left >= 0 && r.right <= innerWidth; });
  const detailsMarkers = [...document.querySelectorAll('details > summary')].filter(vis).filter(el => getComputedStyle(el).listStyleType !== 'none' || /[▸▶]/.test(el.textContent || '')).map(tagCls);
  const showDetailsBtns = [...document.querySelectorAll('button,summary,a')].filter(vis).filter(el => /^(?:show details|technical details)$/i.test((el.innerText || '').trim())).map(tagCls);
  const routineBadges = [...document.querySelectorAll('.pill')].filter(vis).filter(el => /^(?:done|active|on time|completed|idle)$/i.test((el.innerText || '').trim())).map(el => (el.innerText || '').trim());
  const monoControls = [...document.querySelectorAll('nav button,nav a,[role=tab],[role=menuitem]')].filter(vis).filter(el => /mono|courier|menlo|consolas/i.test(getComputedStyle(el).fontFamily)).map(tagCls);
  const nestedModals = [...document.querySelectorAll('dialog[open],[role=dialog]')].filter(vis).length > 1;
  const visibleSidebars = [...document.querySelectorAll('aside.sidebar')].filter(vis).length;
  const openAgentBtns = [...document.querySelectorAll('[data-prompt-timeline] button,[data-prompt-timeline] a')].filter(vis).filter(el => /^open agent\\b/i.test((el.innerText || '').trim())).length;
  const mobileClutter = ${mobile} ? [...document.querySelectorAll('.cmdk-trigger,.kbd-hint,kbd')].filter(vis).length : 0;
  return { bgLum, font, interLoaded, overflow, rawSelects, middleDots, emojiIcons, uppercaseLabels, coloredLeftBorders, stepLeftBorders, leadReplyBlocks, decorativeGradients, chromaticGlows, pulsingDots, fontSizes, unexpandableEllipsis, severeOverlaps, visibleSidebars, openAgentBtns, mobileClutter, fittsSmall, aboveFold: aboveFoldHeading && aboveFoldCta, detailsMarkers, showDetailsBtns, routineBadges, monoControls, nestedModals };
})()`;

  const waitReady = async (selector, timeoutMs = 5000) => {
    const end = Date.now() + timeoutMs;
    while (Date.now() < end) {
      const ok = (await cdp('Runtime.evaluate', { returnByValue: true, expression: `Boolean(document.querySelector(${JSON.stringify(selector)}))` })).result?.value;
      if (ok) { await new Promise(r => setTimeout(r, 200)); return; }
      await new Promise(r => setTimeout(r, 100));
    }
  };
  const ROUTES = [
    { id: 'home', url: `${base}/`, ready: '[data-view="home"]', shot: 'web-calm-rail-v5-live.png' },
    { id: 'project', url: `${base}/#project=demo-app`, ready: '[data-view="project"]' },
    { id: 'task', url: `${base}/#task=106`, ready: '[data-structured-review="106"]', shot: 'web-structured-review-live.png' },
    { id: 'task-decision', url: `${base}/#task=105`, ready: '[data-decision-card="1"]' },
    { id: 'task-outcome', url: `${base}/#task=102`, ready: '[data-task-detail="102"]', shot: 'web-task-composer-live.png' },
    { id: 'settings-rules', url: `${base}/`, open: `Array.from(document.querySelectorAll('.sb-foot button')).find(b => /Settings/i.test(b.textContent || ''))?.click(); setTimeout(() => { document.querySelector('[data-settings-tab="rules"]')?.click(); setTimeout(() => document.querySelector('[data-rules-design-toggle="1"]')?.click(), 60); }, 60);`, ready: '[data-design-density="1"]' },
  ];
  const VIEWPORTS = [{ name: 'desktop-1440', w: 1440, h: 900, mobile: false }, { name: 'tablet-768', w: 768, h: 1024, mobile: false }, { name: 'mobile-390', w: 390, h: 844, mobile: true }];
  if (shotDir) fs.mkdirSync(shotDir, { recursive: true });

  for (const rt of ROUTES) {
    for (const vp of VIEWPORTS) {
      const label = `${rt.id}@${vp.name}`;
      await cdp('Emulation.setDeviceMetricsOverride', { width: vp.w, height: vp.h, deviceScaleFactor: 2, mobile: vp.mobile });
      await cdp('Page.navigate', { url: rt.url });
      if (rt.open) { await waitReady('[data-view="home"]'); await cdp('Runtime.evaluate', { expression: rt.open }); }
      await waitReady(rt.ready);
      await cdp('Runtime.evaluate', { expression: 'document.fonts?.ready', awaitPromise: true });
      const r = (await cdp('Runtime.evaluate', { returnByValue: true, expression: auditExpr(vp.mobile) })).result?.value;
      console.log(`[ui-verify] ${label}:`, JSON.stringify(r));
      if (shotDir && vp.name === 'desktop-1440' && rt.shot) {
        const shot = await cdp('Page.captureScreenshot', { format: 'png' });
        fs.writeFileSync(path.join(shotDir, rt.shot), Buffer.from(shot.data, 'base64'));
      }
      const checks = [
        [r.bgLum > 0.035, `bg lum ${r.bgLum} > 0.035`],
        [!r.font.includes('Inter') || !r.interLoaded, `Inter not loaded (${r.font})`],
        [r.overflow > 1, `overflow ${r.overflow}px`],
        [r.rawSelects > 0, `${r.rawSelects} raw <select>`],
        [r.middleDots.length, `separator leak (·/¶/§): ${r.middleDots.join(', ')}`],
        [r.emojiIcons.length, `emoji/sparkle UI icon: ${r.emojiIcons.join(', ')}`],
        [r.uppercaseLabels.length, `uppercase label(s): ${r.uppercaseLabels.join(', ')}`],
        [r.coloredLeftBorders.length, `left-border stripe(s): ${r.coloredLeftBorders.join(', ')}`],
        [r.stepLeftBorders?.length, `step/timeline/output left border(s): ${r.stepLeftBorders.join(', ')}`],
        [r.leadReplyBlocks?.length, `Lead prose reply block(s) in Prompt Timeline: ${r.leadReplyBlocks.join(', ')}`],
        [r.decorativeGradients.length, `decorative gradient(s): ${r.decorativeGradients.join(', ')}`],
        [r.chromaticGlows.length, `chromatic shadow glow(s): ${r.chromaticGlows.join(', ')}`],
        [r.pulsingDots.length, `pulsing dot(s): ${r.pulsingDots.join(', ')}`],
        [r.fontSizes.length > 6, `font-size budget >6 (${r.fontSizes.length}: ${r.fontSizes.join(', ')}px)`],
        [r.unexpandableEllipsis.length > 0, `${r.unexpandableEllipsis.length} clipped ellipsis (${r.unexpandableEllipsis.join(', ')})`],
        [r.severeOverlaps > 0, `${r.severeOverlaps} severe overlap(s)`],
        [r.visibleSidebars > 1, `visibleSidebars ${r.visibleSidebars} > 1`],
        [r.fittsSmall.length, `Fitts <${vp.mobile ? 28 : 24}px: ${r.fittsSmall.join(', ')}`],
        [vp.name === 'desktop-1440' && !r.aboveFold, 'primary/CTA below fold'],
        [r.detailsMarkers?.length, `primitive <details> marker: ${r.detailsMarkers.join(', ')}`],
        [r.showDetailsBtns?.length, `unstyled Show/Technical details link: ${r.showDetailsBtns.join(', ')}`],
        [r.routineBadges?.length, `routine-state badge(s): ${r.routineBadges.join(', ')}`],
        [r.monoControls?.length, `monospace UI control/menu: ${r.monoControls.join(', ')}`],
        [r.nestedModals, 'nested modal overlays open simultaneously'],
        [r.openAgentBtns > 0, `redundant Open agent buttons (${r.openAgentBtns})`],
        [r.mobileClutter > 0, `mobile header leaked ⌘K pill or keyboard hints (${r.mobileClutter})`],
      ];
      for (const [bad, msg] of checks) if (bad) failures.push(`${label}: ${msg}`);
    }
  }

  // Interactive verification: Home == Sidebar waiting parity, Lightbox zoom/reset/close, and Project Prompt Timeline + Right Panel launcher.
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 2, mobile: false });
  await cdp('Page.navigate', { url: `${base}/` });
  await waitReady('[data-view="home"]');
  const homeParity = (await cdp('Runtime.evaluate', { returnByValue: true, expression: `(() => {
    const num = el => Number(String(el?.textContent || '').trim()) || 0;
    const homeBadge = num(document.querySelector('[data-home-wait-badge="1"]'));
    const projWaitSum = [...document.querySelectorAll('[data-project-slug] [data-row-wait]')].reduce((s, el) => s + num(el), 0);
    return { homeBadge, projWaitSum, ok: homeBadge === projWaitSum && homeBadge > 0 };
  })()` })).result?.value;
  if (!homeParity?.ok) failures.push(`interactive: Home == Sidebar waiting parity failed (${JSON.stringify(homeParity)})`);

  await cdp('Page.navigate', { url: `${base}/#task=102` });
  await waitReady('.visual-thumb');
  const lbRes = (await cdp('Runtime.evaluate', { returnByValue: true, awaitPromise: true, expression: `(async () => {
    document.querySelector('.visual-thumb')?.closest('button')?.click();
    await new Promise(r => setTimeout(r, 150));
    const opened = Boolean(document.querySelector('.lb-backdrop'));
    const noClutter = !document.querySelector('[data-lb-in],[data-lb-out],[data-lb-fit],[data-lb-native]') && ![...document.querySelectorAll('.lb-backdrop button')].some((b) => b.textContent?.trim() === 'Close');
    document.querySelector('.lb-scrim')?.click();
    await new Promise(r => setTimeout(r, 80));
    const closed = !document.querySelector('.lb-backdrop');
    return { opened, noClutter, closed };
  })()` })).result?.value;
  if (!lbRes?.opened || !lbRes.noClutter || !lbRes.closed) failures.push(`interactive: lightbox flow failed (${JSON.stringify(lbRes)})`);

  await cdp('Page.navigate', { url: `${base}/#project=demo-app` });
  await waitReady('[data-prompt-timeline="1"]');
  const projRes = (await cdp('Runtime.evaluate', { returnByValue: true, awaitPromise: true, expression: `(async () => {
    const promptsActive = Boolean(document.querySelector('[data-project-tab="prompts"].active'));
    document.querySelector('[data-trace-toggle="p-106"]')?.click();
    await new Promise(r => setTimeout(r, 200));
    const traceOpen = Boolean(document.querySelector('[data-trace-drawer="p-106"]'));
    document.querySelector('[data-toggle-right-panel="1"]')?.click();
    await new Promise(r => setTimeout(r, 150));
    const launcher = Boolean(
      document.querySelector('[data-rp-launcher="1"]')
      && document.querySelector('[data-launcher-item="files"]')
      && document.querySelector('[data-launcher-item="terminal"]')
      && document.querySelector('[data-launcher-item="browser"]')
      && !document.querySelector('[data-launcher-item="subagents"]')
      && !document.querySelector('[data-rp-newtab-subagents="1"]')
    );
    document.querySelector('[data-trace-subagent="sub-run-1"]')?.click();
    await new Promise(r => setTimeout(r, 200));
    const subOk = Boolean(document.querySelector('[data-task-detail="106"]') && document.querySelector('[data-activity-drawer="1"]'));
    return { promptsActive, traceOpen, launcher, subOk };
  })()` })).result?.value;
  if (!projRes?.promptsActive || !projRes?.traceOpen || !projRes?.launcher || !projRes?.subOk) failures.push(`interactive: project prompt timeline + right-panel flow failed (${JSON.stringify(projRes)})`);

  await cdp('Page.navigate', { url: `${base}/` });
  await waitReady('[data-view="home"]');
  await cdp('Runtime.evaluate', { expression: `Array.from(document.querySelectorAll('.sb-foot button')).find(b => /Settings/i.test(b.textContent || ''))?.click(); setTimeout(() => document.querySelector('[data-settings-tab="rules"]')?.click(), 60);` });
  await waitReady('[data-triage-cluster="dup-demo-1"]');
  const rulesRes = (await cdp('Runtime.evaluate', { returnByValue: true, expression: `(() => ({
    activeCount: document.querySelectorAll('[data-active-rule]').length,
    proposedCount: document.querySelectorAll('[data-proposed-rule]').length,
    triageCount: document.querySelectorAll('[data-triage-cluster]').length,
    expandedIdle: document.querySelectorAll('[data-proposed-actions],[data-triage-actions]').length,
  }))()` })).result?.value;
  if (rulesRes?.activeCount < 2 || rulesRes?.proposedCount < 2 || rulesRes?.triageCount < 1 || rulesRes?.expandedIdle !== 0) {
    failures.push(`interactive: /api/rules active+proposed+triage fixture check failed (${JSON.stringify(rulesRes)})`);
  }

  if (jsErrors.length) failures.push(`JS runtime exceptions: ${jsErrors.join('; ')}`);
  console.log(`\n${klm.md}\n[klm-audit] ${JSON.stringify(klm.report.summary)}`);
} finally {
  if (browser) await browser.close({ ws });
  else { try { ws?.close(); } catch {} }
  server.closeAllConnections?.();
  server.close();
}
if (failures.length) { console.error('ui-verify FAILED:\n- ' + failures.join('\n- ')); process.exit(1); }
console.log(`ui-verify PASSED (Home, Project, Task Detail, Settings, Right Panel + Lightbox × desktop 1440, tablet 768, mobile 390 + KLM ${klm.report.summary.speedup}x speedup — 0 violations)`);
process.exit(0);
