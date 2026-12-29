#!/usr/bin/env node
// Deterministic zero-LLM-cost UI & Workspace Ergonomics verifier for Hive (zero npm dependencies).
// Modes: default (headless-Chromium DOM/HIG/deslop/ergonomic audit across Home, Project, Agent, Task Detail, Settings + KLM-GOMS),
// --klm (KLM-GOMS only), --json (pure JSON for --klm), --r=<sec>, --shot-dir=<dir> (save desktop screenshots).
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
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

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const WEB = path.join(ROOT, 'product-design/web'), PD = path.join(ROOT, 'product-design');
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
const FIXTURE_PROJECTS = [{ slug: 'demo-app', name: 'Demo App', path: '/tmp/demo-app' }, { slug: 'hive', name: 'Hive', path: '/tmp/hive' }], FIXTURE_APPS = [{ slug: 'code-atlas', title: 'Code Atlas', kind: 'addon', description: 'Visual dependency map for repositories.' }, { slug: 'notes-board', title: 'Notes Board', kind: 'app', description: 'Structured workspace notes and checklists.' }], FIXTURE_OBJECTS = [{ id: 1, kind: 'note', title: 'Launch checklist', summary: 'Verify desktop and mobile layouts.', updated: now - 9000 }, { id: 2, kind: 'life_goal', title: 'Ship Calm Rail v5', summary: 'Keep interface focused and readable.', updated: now - 12000 }];
const MIME = { '.html': 'text/html; charset=utf-8', '.css': 'text/css', '.js': 'application/javascript', '.woff2': 'font/woff2', '.png': 'image/png', '.json': 'application/json' };
const server = http.createServer((req, res) => {
  const p = new URL(req.url, 'http://127.0.0.1').pathname;
  const sendFile = fp => { res.writeHead(200, { 'Content-Type': MIME[path.extname(fp)] || 'application/octet-stream' }); res.end(fs.readFileSync(fp)); };
  if (p === '/' || p === '/index.html') return sendFile(path.join(WEB, 'index.html'));
  if (p === '/api/knowledge/view') {
    res.writeHead(200, { 'Content-Type': MIME['.html'] });
    return res.end('<!doctype html><html><body style="margin:0;background:#0e0f12;color:#f3f4f6;font:13.5px Inter,sans-serif;padding:14px">Inline Knowledge View</body></html>');
  }
  if (p === '/inter.woff2' || p === '/icon.png') return sendFile(path.join(PD, p.slice(1)));
  if (p === '/api/files/501') return sendFile(path.join(PD, 'icon.png'));
  const f = path.join(WEB, p.replace(/^\//, ''));
  if (!p.startsWith('/api/') && fs.existsSync(f) && fs.statSync(f).isFile()) return sendFile(f);
  const j = o => { res.writeHead(200, { 'Content-Type': MIME['.json'] }); res.end(JSON.stringify(o)); };
  const API = {
    '/manifest.json': { name: 'Hive' }, '/api/me': { ok: true }, '/api/drafts': { drafts: {} }, '/api/models': {},
    '/api/accounts': { accounts: [], health: {} }, '/api/voice/status': { vm_installed: true }, '/api/tts/status': { vm_installed: true },
    '/api/settings/catalog': { settings: [{ key: 'auto_verify', title: 'Auto verify', summary: 'Run deterministic checks before finishing', kind: 'toggle', section: 'general', current: true }] },
    '/api/pair/ticket': { ticket: 'https://hive.example/#pair-test' }, '/api/changelog': { changes: ['Unified inline diff viewer'] },
    '/api/credentials': { credentials: [] }, '/api/quota': { providers: {} },
    '/api/autopilot/status': { config: { server_host: 'hive.local', santa_enabled: true }, crx: { ext_id: 'demo-crx' }, devices: [], rootd_installed: false, supervision_guide: {} },
    '/api/lan/status': { direct_urls: ['https://192.168.1.10:8443'] },
    '/api/state': { now, tasks: FIXTURE_TASKS, approvals: [], nodes: [], apps: FIXTURE_APPS, rules: [], objects: FIXTURE_OBJECTS, projects: FIXTURE_PROJECTS, agents: [], developer_mode: false },
    '/api/addons/marketplace': { addons: [...FIXTURE_APPS, { slug: 'web-highlighter', title: 'Web Highlighter', kind: 'addon', description: 'Highlight and save passages from web pages.' }] },
    '/api/tasks/105/outcome': { ...FIXTURE_TASKS[5], outcome_diff: 'diff --git a/rollout.js b/rollout.js\n@@ -1,2 +1,2 @@\n-const pct = 0;\n+const pct = 10;\n export const ring = pct;\n', thread_chain: [], follow_ups: [], controls: [], recalled: [], steps: [] },
    '/api/tasks/106/outcome': { ...FIXTURE_TASKS[6], thread_chain: [], follow_ups: [], controls: [], recalled: [], steps: [] },
    '/api/tasks/101/outcome': { ...FIXTURE_TASKS[1], thread_chain: [], follow_ups: [], controls: [], recalled: [], steps: [] },
    '/api/tasks/102/outcome': { ...FIXTURE_TASKS[2], thread_chain: [FIXTURE_TASKS[1], FIXTURE_TASKS[2]], follow_ups: [], controls: [],
      recalled: [{ kind: 'rule', id: 1, title: 'Use Inter and obsidian palette', changed_to: 'Applied obsidian blue tokens', source: 'influence' }],
      steps: [
        { id: 1, at: now - 15000, who: 'files', text: JSON.stringify({ path: '/opt/hive/cloud/rules/mod.rs', kind: 'edit', added: 10, removed: 4 }) },
        { id: 2, at: now - 12000, who: 'command', text: 'cargo test\nPASS 12 tests' },
      ] },
    '/api/tasks/106': {
      log: [
        { id: 1, at: now - 9000, task_id: 106, who: 'owner', text: 'Check the release preview.\n\nAttachment: /files/501-preview.png' },
        { id: 2, at: now - 6000, task_id: 106, who: 'agent', text: 'Verified dark contrast across all routes.' },
      ],
      subagents: [
        { id: 'sub-run-1', name: 'UI Auditor', status: 'working', activity: 'Checking contrast tokens', updated: now - 2000 },
        { id: 'sub-done-1', name: 'Test Runner', status: 'done', summary: 'All 42 tests passed', updated: now - 5000 },
      ],
    },
    '/api/tasks/106/subagent/sub-run-1': {
      subagent: { id: 'sub-run-1', name: 'UI Auditor', status: 'working', updated: now - 1500 },
      log: [
        { id: 1, at: now - 9000, who: 'owner', text: 'You are a worker subagent.\n### STRICT FILE OWNERSHIP\n- product-design/web/*\n### REQUIRED DELIVERABLES\nAudit dark palette tokens across desktop, tablet, and mobile viewports and confirm contrast passes.' },
        { id: 2, at: now - 2500, who: 'command', text: 'node product-design/verify/ui-verify.mjs' },
        { id: 3, at: now - 2000, who: 'agent', text: 'Contrast verified across all surfaces.' },
      ],
    },
    '/api/projects/demo-app/timeline': {
      project: 'demo-app', has_more: false, next_before_at: 0,
      prompts: [{
        id: 'p-106', at: now - 9000, text: 'Check the release preview and verify dark contrast across viewports.', who: 'owner',
        sender_name: '', sender_project: '', sender_task_id: 0, attachments: [],
        tasks: [
          { id: 106, title: 'Ship release notes', status: 'needs', updated: now - 2000, unread: false, active_subagent_id: '', active_subagent_name: '' },
          { id: 107, title: 'Verify mobile navigation drawer', status: 'working', updated: now - 1500, unread: false, active_subagent_id: 'sub-run-1', active_subagent_name: 'UI Auditor' },
        ],
        replies: [{ id: 'legacy-r1', at: now - 5000, text: 'Legacy lead prose that must never render' }],
        trace_summary: { steps: 2, subagents: 1, thinking: 1, has_trace: true },
      }],
    },
    '/api/prompts/p-106/trace': {
      thinking: [{ id: 'th-1', text: 'Checking dark obsidian contrast across desktop, tablet, and mobile.' }],
      steps: [
        { id: 'st-1', tool: 'edit', path: 'product-design/web/calm-rail-v5.css', added: 8, removed: 2, duration_ms: 12, status: 'done' },
        { id: 'st-2', tool: 'bash', command: 'cargo test', output: 'test result: ok. 12 passed', duration_ms: 42, status: 'done' },
      ],
      subagents: [{ id: 'sub-run-1', name: 'UI Auditor', status: 'working', model: 'Gemini', effort: 'high' }],
    },
  };
  if (p in API) return j(API[p]);
  if (p === '/api/file-preview') return j({ path: 'product-design/web/calm-rail-v5.css', name: 'calm-rail-v5.css', kind: 'code', content: '.v5-shell { display: flex; }\n.v5-rail { width: 232px; }\n', diff: '@@ -1,2 +1,2 @@\n-.v5-shell { display: block; }\n+.v5-shell { display: flex; }\n .v5-rail { width: 232px; }\n' });
  if (p.endsWith('/timeline')) return j({ prompts: [], has_more: false, next_before_at: 0 });
  if (p.endsWith('/terminal')) return j({ ok: true, stdout: 'ok\n', stderr: '', exit_code: 0, cwd: '/tmp/demo-app' });
  if (p.startsWith('/api/tasks/100/log') || p === '/api/tasks/100' || /^\/api\/tasks\/\d+$/.test(p)) return j({ log: [], subagents: [] });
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
  if (/^\/api\/(?:tasks\/\d+\/(?:clarify|message)|sessions\/\d+\/transfer)$/.test(p)) return j({ ok: true, command: 'claude --resume demo' });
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
  const relLum = ([r, g, b]) => { const f = v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
  const isYellow = ([r, g, b, a]) => {
    if (a < 0.05) return false;
    const rn = r / 255, gn = g / 255, bn = b / 255, mx = Math.max(rn, gn, bn), mn = Math.min(rn, gn, bn), d = mx - mn;
    if (d < 0.05) return false;
    const l = (mx + mn) / 2, s = d / (1 - Math.abs(2 * l - 1));
    let h = mx === rn ? ((gn - bn) / d) % 6 : mx === gn ? (bn - rn) / d + 2 : (rn - gn) / d + 4;
    h = (h * 60 + 360) % 360; return h >= 34 && h <= 60 && s >= 0.45 && l >= 0.35 && l <= 0.78;
  };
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
  const yellowCount = els.filter(el => { const s = getComputedStyle(el); return [s.color, s.backgroundColor, s.borderTopColor, s.borderLeftColor].some(c => { const p = parseRgb(c); return p && isYellow(p); }); }).length;
  const rawSelects = els.filter(el => el.tagName === 'SELECT').length;
  const middleDots = [], emojiIcons = [];
  const EMOJI_RE = /[\\u{1F300}-\\u{1FAFF}\\u2728\\u2B50\\u26A1\\u2705\\u274C\\u274E\\u26A0\\u2764\\uFE0F]/u;
  const tw = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = tw.nextNode()); ) {
    const p = n.parentElement;
    if (!p || !vis(p) || p.closest('pre,code,.md-rich,.quote')) continue;
    if (/[·¶§]/.test(n.textContent)) middleDots.push(n.textContent.trim().slice(0, 60));
    if (EMOJI_RE.test(n.textContent)) emojiIcons.push(n.textContent.trim().slice(0, 60));
  }
  const uppercaseLabels = [], coloredLeftBorders = [], stepLeftBorders = [], leadReplyBlocks = [], decorativeGradients = [], chromaticGlows = [], pulsingDots = [], fontSizeSet = new Set();
  const STEP_OUT_SEL = '.step-box,.step-detail,.step-row,.v5-tl-step,.v5-tl-step-out,.v5-tl-think,.v5-tl-think-body,.v5-thought-block,.v5-thought-body,.task-drawer-body pre,[class*="v5-tl-"]:not(.v5-tl-img-btn),[class*="v5-step-"]';
  for (const el of els) {
    const s = getComputedStyle(el);
    if (s.textTransform === 'uppercase' && !el.matches('kbd,.kbd,.cu-kbd,.kb-kbd,.lp-kbd')) {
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
    const isDot = el.classList.contains('fx-pulse') || /\\b(?:dot|fx-dot|cu-dot|status|indicator|priority)\\b/i.test(cls);
    if (isDot) {
      const anims = [s.animationName, getComputedStyle(el, '::before').animationName, getComputedStyle(el, '::after').animationName];
      if (el.classList.contains('fx-pulse') || anims.some(a => a && a !== 'none' && /pulse/i.test(a))) pulsingDots.push(tagCls(el));
    }
    if (!el.closest('pre,code,kbd,.kbd,.cu-kbd,.kb-kbd,.lp-kbd,svg')) {
      const hasTxt = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()) || el.matches('input:not([type=hidden]):not([type=checkbox]):not([type=radio]),textarea');
      if (hasTxt) fontSizeSet.add(Math.round(parseFloat(s.fontSize) * 2) / 2);
    }
  }
  const fontSizes = [...fontSizeSet].sort((a, b) => a - b);
  const weightShifts = [];
  for (const nav of document.querySelectorAll('#nav,#panes,.tabs,.rail-tabs,.settings-nav,.cu-nav,.kb-seg,.lo-seg,.lp-nav,.pop-menu,.v5-tabs,.sr-choices,.v5-rail nav,.v5-rail-groups')) {
    if (!vis(nav)) continue;
    const kids = [...nav.querySelectorAll('button,a,summary')].filter(vis);
    const on = kids.filter(k => k.classList.contains('on') || k.getAttribute('aria-pressed') === 'true');
    const off = kids.filter(k => !on.includes(k));
    if (on.length && off.length) {
      const aw = Math.round(parseFloat(getComputedStyle(on[0]).fontWeight)), iw = Math.round(parseFloat(getComputedStyle(off[0]).fontWeight));
      if (Math.abs(aw - iw) > 1) weightShifts.push(tagCls(nav) + ':' + iw + '->' + aw);
    }
  }
  const unexpandableEllipsis = els.filter(el => { const s = getComputedStyle(el); return s.textOverflow === 'ellipsis' && el.scrollWidth > el.clientWidth + 1 && !el.closest('button,a,details,summary,[title],[onclick]'); }).length;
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
  const boxes = [...document.querySelectorAll('button,a[href],summary,input:not([type=hidden]),textarea,[role=button],[role=tab],.card,.ctrl-card,.rail-task,.agent')].filter(el => vis(el) && !el.closest(OVERLAY)).map(el => ({ el, r: visRect(el) })).filter(x => x.r.width > 1 && x.r.height > 1);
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
  const PRIMARY = 'button[type=submit],input[type=submit],.primary,.btn-primary,.cta,[data-primary],#send,#mic,#attach,textarea,input:not([type=hidden]):not([type=checkbox]):not([type=radio]),.rail-task,.agent,.cu-opt.rec';
  const minPx = ${mobile ? 36 : 28}, fittsSel = ${mobile} ? PRIMARY : PRIMARY + ',nav#nav .tab,.task-ws-head .btn,#queue-btn,summary.tab,.back-arrow';
  const fittsEls = [...document.querySelectorAll(fittsSel)].filter(vis);
  const fittsSmall = fittsEls.filter(el => { const r = el.getBoundingClientRect(); return Math.min(r.width, r.height) < minPx; }).map(el => el.tagName + (el.id ? '#' + el.id : '') + ':' + Math.round(el.getBoundingClientRect().width) + 'x' + Math.round(el.getBoundingClientRect().height));
  const minTargetPx = fittsEls.length ? Math.round(Math.min(...fittsEls.map(el => { const r = el.getBoundingClientRect(); return Math.min(r.width, r.height); }))) : 0;
  const aboveFoldHeading = [...document.querySelectorAll('h1,h2,.task-ws-title,main,[role=main]')].filter(vis).some(el => { const r = el.getBoundingClientRect(); return r.top >= 0 && r.top < innerHeight && (el.innerText || '').trim().length > 0; });
  const aboveFoldCta = [...document.querySelectorAll(PRIMARY)].filter(vis).some(el => { const r = el.getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight && r.left >= 0 && r.right <= innerWidth; });
  const denseCards = [...document.querySelectorAll('header,.top,.task-ws-head,.card,.ctrl-card,.rail-task,.agent,.popover,.tooltip,[role=tooltip],.banner,.notice,.queued-strip,.reply-banner,.approval-card,.session,.lp-goal,.lp-rem,.lp-opp')].filter(vis).map(el => {
    let txt = ''; const w = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    for (let n; (n = w.nextNode()); ) if (n.parentElement && vis(n.parentElement)) txt += ' ' + n.textContent;
    return { el: el.className || el.tagName, words: txt.trim().split(/\\s+/).filter(Boolean).length };
  }).filter(x => x.words > 140);
  const rowClutter = [...document.querySelectorAll('.lp-goal,.lp-rem,.rail-task,.agent,.session')].filter(vis).map(row => {
    const bl = [...row.querySelectorAll('div,p,small,span')].filter(e => vis(e) && [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()));
    const ls = new Set(bl.map(e => Math.round(e.getBoundingClientRect().top / 6))).size;
    let red = 0, grn = 0; for (const e of bl) { const c = parseRgb(getComputedStyle(e).color); if (c) { if (c[0] > 175 && c[0] - c[1] > 55 && c[0] - c[2] > 45) red = 1; if (c[1] > 155 && c[1] - c[0] > 45 && c[1] - c[2] > 25) grn = 1; } }
    const why = [...(ls > 3 ? [ls + ' lines'] : []), ...(red && grn ? ['red+green'] : [])];
    return why.length ? { el: (row.className || row.tagName).slice(0, 32), why } : null;
  }).filter(Boolean);
  const detailsMarkers = [...document.querySelectorAll('details > summary')].filter(vis).filter(el => getComputedStyle(el).listStyleType !== 'none' || /[▸▶]/.test(el.textContent || '')).map(tagCls);
  const showDetailsBtns = [...document.querySelectorAll('button,summary,a')].filter(vis).filter(el => /^(?:show details|technical details)$/i.test((el.innerText || '').trim())).map(tagCls);
  const routineBadges = [...document.querySelectorAll('.tag,.badge,.pill,.v5-pill')].filter(vis).filter(el => /^(?:done|active|on time|completed|working|idle)$/i.test((el.innerText || '').trim())).map(el => (el.innerText || '').trim());
  const svgChartViolations = [...document.querySelectorAll('svg.chart,[data-chart] svg,svg[data-chart]')].filter(vis).filter(svg => svg.querySelector('linearGradient,radialGradient') || [...svg.querySelectorAll('path')].some(p => /[CSQ]/i.test(p.getAttribute('d') || ''))).map(tagCls);
  const monoControls = [...document.querySelectorAll('nav button,nav a,[role=tab],[role=menuitem],.v5-tab,.v5-dd-item')].filter(vis).filter(el => /mono|courier|menlo|consolas/i.test(getComputedStyle(el).fontFamily)).map(tagCls);
  const nestedModals = [...document.querySelectorAll('dialog[open],[role=dialog],.modal,.v5-modal')].filter(vis).length > 1;
  const visibleSidebars = [...document.querySelectorAll('aside,#v5-rail,#sub-rail')].filter(vis).length, listRowSubtitles = [...document.querySelectorAll('.v5-row,.v5-srow')].filter(vis).reduce((n, r) => n + r.querySelectorAll('small,p,.sub,.subtitle,.preview').length, 0);
  const sidebarProjDots = [...document.querySelectorAll('#v5-rail [data-v5-proj] .v5-proj-dot')].filter(vis).length;
  const openAgentBtns = [...document.querySelectorAll('.v5-tl button,.v5-tl a,.v5-tl-card button')].filter(vis).filter(el => /^open agent\\b/i.test((el.innerText || '').trim())).length;
  const subReplyForms = [...document.querySelectorAll('#v5-rpanel #v5-sub-reply-form,#v5-rpanel .v5-sub-reply-form,#v5-rpanel [aria-label*="Reply to subagent" i],#v5-rpanel [placeholder*="Reply to subagent" i]')].filter(vis).length;
  const mobileClutter = ${mobile} ? [...document.querySelectorAll('[data-v5-cmd="1"],.v5-sub-bar .v5-hdr-sub,.v5-kbd,.v5-kbd-hint,.v5-fn-hint,.v5-fn-kbd,kbd,.kbd,.cu-kbd,.kb-kbd,[data-v5-qopen-open],[data-outcome-select-toggle]')].filter(vis).length : [...document.querySelectorAll('[data-outcome-select-toggle]')].filter(vis).length;
  const readToggleViolations = [...document.querySelectorAll('[data-v5-toggle-read]')].filter(vis).filter(el => !/mark (?:read|unread)/i.test((el.getAttribute('aria-label') || '') + ' ' + (el.getAttribute('title') || '') + ' ' + (el.innerText || ''))).length;
  return { bgLum, font, interLoaded, overflow, yellowCount, rawSelects, middleDots, emojiIcons, uppercaseLabels, coloredLeftBorders, stepLeftBorders, leadReplyBlocks, decorativeGradients, chromaticGlows, pulsingDots, fontSizes, weightShifts, unexpandableEllipsis, severeOverlaps, visibleSidebars, listRowSubtitles, sidebarProjDots, openAgentBtns, subReplyForms, mobileClutter, readToggleViolations, minTargetPx, fittsSmall, aboveFold: aboveFoldHeading && aboveFoldCta, denseCards, rowClutter, detailsMarkers, showDetailsBtns, routineBadges, svgChartViolations, monoControls, nestedModals };
})()`;

  const waitReady = async (selector, timeoutMs = 4000) => {
    const end = Date.now() + timeoutMs;
    while (Date.now() < end) {
      const ok = (await cdp('Runtime.evaluate', { returnByValue: true, expression: `Boolean(document.querySelector(${JSON.stringify(selector)}))` })).result?.value;
      if (ok) { await new Promise(r => setTimeout(r, 200)); return; }
      await new Promise(r => setTimeout(r, 100));
    }
  };
  const ROUTES = [
    { id: 'home', url: `${base}/`, ready: '#v5-home-composer', shot: 'web-calm-rail-v5-live.png' },
    { id: 'project', url: `${base}/#project/demo-app`, ready: '#v5-proj-q' },
    { id: 'agent', url: `${base}/#agent/${encodeURIComponent('x:claude:demo')}`, ready: '#v5-session-composer' },
    { id: 'task', url: `${base}/#task=106`, ready: '#structured-review', shot: 'web-structured-review-live.png' },
    { id: 'task-decision', url: `${base}/#task=105`, ready: '#inline-decision' },
    { id: 'task-outcome', url: `${base}/#task=102`, ready: '.task-ws', shot: 'web-task-composer-live.png' },
  ];
  const VIEWPORTS = [{ name: 'desktop-1440', w: 1440, h: 900, mobile: false }, { name: 'tablet-768', w: 768, h: 1024, mobile: false }, { name: 'mobile-390', w: 390, h: 844, mobile: true }];
  if (shotDir) fs.mkdirSync(shotDir, { recursive: true });

  for (const rt of ROUTES) {
    for (const vp of VIEWPORTS) {
      const label = `${rt.id}@${vp.name}`;
      await cdp('Emulation.setDeviceMetricsOverride', { width: vp.w, height: vp.h, deviceScaleFactor: 2, mobile: vp.mobile });
      await cdp('Page.navigate', { url: rt.url });
      await waitReady(rt.ready);
      if (rt.after) await rt.after();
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
        [r.yellowCount > 0, `${r.yellowCount} yellow accent(s)`],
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
        [r.weightShifts.length, `font-weight shift on active tab/nav: ${r.weightShifts.join(', ')}`],
        [r.unexpandableEllipsis > 0, `${r.unexpandableEllipsis} clipped ellipsis`],
        [r.severeOverlaps > 0, `${r.severeOverlaps} severe overlap(s)`],
        [r.visibleSidebars > 1, `visibleSidebars ${r.visibleSidebars} > 1`],
        [r.listRowSubtitles > 0, `listRowSubtitles ${r.listRowSubtitles} > 0`],
        [r.fittsSmall.length, `Fitts <${vp.mobile ? 36 : 28}px: ${r.fittsSmall.join(', ')}`],
        [vp.name === 'desktop-1440' && !r.aboveFold, 'primary/CTA below fold'],
        [r.denseCards.length, `prose >140w: ${r.denseCards.map(d => `${d.el}(${d.words}w)`).join(', ')}`],
        [r.rowClutter?.length, `row clutter: ${r.rowClutter.map(c => `${c.el}[${c.why.join('+')}]`).join(', ')}`],
        [r.detailsMarkers?.length, `primitive <details> marker: ${r.detailsMarkers.join(', ')}`],
        [r.showDetailsBtns?.length, `unstyled Show/Technical details link: ${r.showDetailsBtns.join(', ')}`],
        [r.routineBadges?.length, `routine-state badge(s): ${r.routineBadges.join(', ')}`],
        [r.svgChartViolations?.length, `chart curved path/gradient fill: ${r.svgChartViolations.join(', ')}`],
        [r.monoControls?.length, `monospace UI control/menu: ${r.monoControls.join(', ')}`],
        [r.nestedModals, 'nested modal overlays open simultaneously'],
        [r.sidebarProjDots > 0, `sidebar project status dots (${r.sidebarProjDots})`],
        [r.openAgentBtns > 0, `redundant Open agent buttons (${r.openAgentBtns})`],
        [r.subReplyForms > 0, `direct Reply to subagent composer (${r.subReplyForms})`],
        [r.mobileClutter > 0, `mobile header leaked ⌘K pill or secondary Cloud row (${r.mobileClutter})`],
        [r.readToggleViolations > 0, `read toggle missing Mark read/unread label (${r.readToggleViolations})`],
      ];
      for (const [bad, msg] of checks) if (bad) failures.push(`${label}: ${msg}`);
    }
  }
  // Interactive verification: unread badge clears on task read, isolated task composer + quoting/follow-up, image lightbox, and agent subagent/logs flow.
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 2, mobile: false });
  await cdp('Page.navigate', { url: `${base}/#agent/${encodeURIComponent('a:1')}` });
  await waitReady('[data-v5-task="101"]');
  const readFlow = (await cdp('Runtime.evaluate', { returnByValue: true, awaitPromise: true, expression: `(async () => {
    const beforeRow = document.querySelector('[data-v5-task="101"]');
    const beforeHasLeftIcon = Boolean(beforeRow?.querySelector('.v5-st, .v5-dot'));
    const beforeRead = Boolean(beforeRow?.classList.contains('is-read'));
    beforeRow?.click();
    await new Promise(r => setTimeout(r, 250));
    const inp = document.querySelector('#v5-session-inp');
    const hasTaskComposer = Boolean(inp);
    if (inp) { inp.value = 'Draft while viewing task 101'; inp.dispatchEvent(new Event('input', { bubbles: true })); }
    window.followUpPanelTask?.(101);
    await new Promise(r => setTimeout(r, 100));
    const stayedOnTask = location.hash === '#task=101';
    const hasFuChip = Boolean(document.querySelector('.v5-fu-chip'));
    const mdNode = document.querySelector('#v5-root .md-rich p, #v5-root .md-rich');
    let selQuoteShown = false, hasQuoteChip = false;
    if (mdNode) {
      const range = document.createRange(); range.selectNodeContents(mdNode);
      const sel = window.getSelection(); sel.removeAllRanges(); sel.addRange(range);
      document.dispatchEvent(new Event('selectionchange'));
      await new Promise(r => setTimeout(r, 80));
      const qb = document.querySelector('#sel-reply');
      selQuoteShown = Boolean(qb && getComputedStyle(qb).display !== 'none');
      qb?.click();
      await new Promise(r => setTimeout(r, 100));
      hasQuoteChip = Boolean(document.querySelector('.v5-q-chip'));
    }
    document.querySelector('[data-v5-close-task-overlay="btn"]')?.click();
    await new Promise(r => setTimeout(r, 250));
    const keptDraft = document.querySelector('#v5-session-inp')?.value || '';
    const keptQuoteChip = Boolean(document.querySelector('.v5-q-chip'));
    document.querySelector('[data-v5-atfilt="done"]')?.click();
    await new Promise(r => setTimeout(r, 150));
    const afterRow = document.querySelector('[data-v5-task="101"]');
    const afterHasLeftIcon = Boolean(afterRow?.querySelector('.v5-st, .v5-dot'));
    const afterRead = Boolean(afterRow?.classList.contains('is-read'));
    return { beforeHasLeftIcon, beforeRead, hasTaskComposer, stayedOnTask, hasFuChip, selQuoteShown, hasQuoteChip, afterHasLeftIcon, afterRead, keptDraft, keptQuoteChip };
  })()` })).result?.value;
  if (readFlow?.beforeHasLeftIcon || readFlow?.afterHasLeftIcon) failures.push(`interactive: task rows must not render leading left status/check mark icons (${JSON.stringify(readFlow)})`);
  if (readFlow?.beforeRead) failures.push(`interactive: unread done task 101 must start unread (${JSON.stringify(readFlow)})`);
  if (!readFlow?.hasTaskComposer || !readFlow?.stayedOnTask || !readFlow?.hasFuChip) failures.push(`interactive: task detail must keep #v5-session-composer and follow-up in place (${JSON.stringify(readFlow)})`);
  if (!readFlow?.selQuoteShown || !readFlow?.hasQuoteChip || readFlow?.keptQuoteChip) failures.push(`interactive: selecting task text must show Quote button and keep quote chip isolated to task overlay (${JSON.stringify(readFlow)})`);
  if (!readFlow?.afterRead) failures.push(`interactive: reading task 101 must mark it read (${JSON.stringify(readFlow)})`);
  if (readFlow?.keptDraft !== '') failures.push(`interactive: task overlay draft must not bleed into main project/session composer (${JSON.stringify(readFlow)})`);

  if (shotDir) {
    const shotAfter = await cdp('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(path.join(shotDir, 'web-agent-read-dot-live.png'), Buffer.from(shotAfter.data, 'base64'));
  }
  await cdp('Page.navigate', { url: `${base}/#task=102` });
  await waitReady('.ev-shot');
  const lbRes = (await cdp('Runtime.evaluate', { returnByValue: true, awaitPromise: true, expression: `(async () => {
    const noReply = !document.querySelector('#v5-task-reply'), noSessBtn = !document.querySelector('[data-v5-sesstasks]'), hasComposer = Boolean(document.querySelector('#v5-session-composer'));
    // Expand Activity & logs and any step details to deterministically verify zero left borders on .step-box / .step-detail / pre outputs.
    for (const d of document.querySelectorAll('details.task-drawer')) { d.open = true; }
    for (const d of document.querySelectorAll('details.task-drawer details')) { d.open = true; }
    await new Promise(r => setTimeout(r, 80));
    const stepBorderViolations = [...document.querySelectorAll('.step-box,.step-detail,.step-row,.task-drawer-body pre')].filter(el => {
      const s = getComputedStyle(el); return s.display !== 'none' && s.borderLeftStyle !== 'none' && (parseFloat(s.borderLeftWidth) || 0) >= 1;
    }).map(el => el.className || el.tagName);
    document.querySelector('.ev-shot')?.click();
    await new Promise(r => setTimeout(r, 150));
    const opened = window.__hiveLightboxState?.();
    document.querySelector('#lb-in')?.click();
    await new Promise(r => setTimeout(r, 80));
    const zoomed = window.__hiveLightboxState?.();
    const pctText = document.querySelector('#lb-pct')?.textContent || '';
    document.querySelector('#lb-native')?.click();
    await new Promise(r => setTimeout(r, 80));
    const nativeSt = window.__hiveLightboxState?.();
    document.querySelector('#lb-pct')?.click();
    await new Promise(r => setTimeout(r, 80));
    const resetSt = window.__hiveLightboxState?.();
    document.querySelector('#lb-stage')?.click();
    await new Promise(r => setTimeout(r, 80));
    const closed = window.__hiveLightboxState?.();
    return { noReply, noSessBtn, hasComposer, stepBorderViolations, opened, zoomed, pctText, nativeSt, resetSt, closed };
  })()` })).result?.value;
  if (!lbRes?.noReply || !lbRes?.hasComposer) failures.push(`interactive: #task=102 must show #v5-session-composer without legacy #v5-task-reply (${JSON.stringify(lbRes)})`);
  if (lbRes?.stepBorderViolations?.length) failures.push(`interactive: #task=102 expanded Activity & logs step output has forbidden left border (${lbRes.stepBorderViolations.join(', ')})`);
  if (!lbRes?.noSessBtn) failures.push('interactive: #task=102 must not render data-v5-sesstasks');
  if (!lbRes?.opened?.open) failures.push('interactive: clicking .ev-shot did not open #img-lightbox');
  if (!(lbRes?.zoomed?.zoom > 1.2) || !lbRes?.pctText?.includes('%')) failures.push(`interactive: lightbox zoom-in failed (${JSON.stringify(lbRes?.zoomed)}, ${lbRes?.pctText})`);
  if (!(lbRes?.nativeSt?.zoom >= 2)) failures.push(`interactive: lightbox 1:1 native zoom failed (${JSON.stringify(lbRes?.nativeSt)})`);
  if (!(lbRes?.resetSt?.zoom === 1)) failures.push(`interactive: lightbox reset to Fit failed (${JSON.stringify(lbRes?.resetSt)})`);
  if (lbRes?.closed?.open) failures.push('interactive: clicking lightbox backdrop did not close #img-lightbox');

  // @synthesis: extend clutter & compact-header DOM invariants alongside existing prompt-timeline checks.
  await cdp('Page.navigate', { url: `${base}/#agent/${encodeURIComponent('x:claude:demo')}` });
  await waitReady('[data-v5-rpanel-toggle]');
  const agRes = (await cdp('Runtime.evaluate', { returnByValue: true, awaitPromise: true, expression: `(async () => {
    const noLegacyTopSub = !document.querySelector('[data-v5-atab-sess="subagents"]') && !document.querySelector('[data-v5-atab-sess="live"]');
    const noStandaloneLogs = !document.querySelector('[data-v5-atab-sess="logs"]');
    const noViewUnread = !document.querySelector('[data-v5-view-unread]') && ![...document.querySelectorAll('button,a')].some(el => /^view unread$/i.test((el.innerText || '').trim()));
    const noLeadReplies = !document.querySelector('.v5-tl-replies,.v5-tl-reply') && !(document.querySelector('.v5-tl-list')?.innerText || '').includes('Legacy lead prose');
    const hasPromptsDefault = Boolean(document.querySelector('[data-v5-atfilt="prompts"].on'));
    document.querySelector('[data-v5-trace-toggle="p-106"]')?.click();
    await new Promise(r => setTimeout(r, 200));
    document.querySelector('[data-v5-step-toggle="p-106:st-2"]')?.click();
    await new Promise(r => setTimeout(r, 80));
    const stepOutEl = document.querySelector('.v5-tl-step-out');
    const stepOutNoLeftBorder = Boolean(stepOutEl && (parseFloat(getComputedStyle(stepOutEl).borderLeftWidth) || 0) === 0);
    const stepFile = document.querySelector('.v5-tl-step-file');
    const stepVerb = stepFile?.querySelector('.v5-tl-step-verb'), stepIco = stepFile?.querySelector('.v5-ft-ico');
    const traceExpanded = Boolean(document.querySelector('.v5-tl-think-body') && stepVerb && stepIco && (stepVerb.compareDocumentPosition(stepIco) & 4) && stepOutNoLeftBorder);
    document.querySelector('[data-v5-rpanel-toggle]')?.click();
    await new Promise(r => setTimeout(r, 200));
    const tabCount = document.querySelectorAll('#v5-rpanel [data-v5-rp-tab-id]').length;
    const launcherSubtitles = document.querySelectorAll('#v5-rpanel .v5-rp-launch-row small,#v5-rpanel .v5-rp-launch-row .sub,#v5-rpanel .v5-rp-launch-sub small,#v5-rpanel .v5-rp-launch-sub .sub').length;
    const dupNewTabHeading = [...document.querySelectorAll('#v5-rpanel .v5-rp-body h1,#v5-rpanel .v5-rp-body h2,#v5-rpanel .v5-rp-body h3,#v5-rpanel .v5-rp-body .v5-rp-stitle')].some(el => /^new tab$/i.test((el.innerText || '').trim()));
    const hasEmptyLauncher = Boolean(document.querySelector('#v5-rpanel [data-v5-rptab="empty"]') && document.querySelector('#v5-rpanel [data-v5-launcher-act="terminal"]') && document.querySelector('#v5-rpanel [data-v5-launcher-sub="sub-run-1"]'));
    document.querySelector('#v5-rpanel [data-v5-launcher-sub="sub-run-1"]')?.click();
    await new Promise(r => setTimeout(r, 250));
    const subText = document.querySelector('#v5-rpanel')?.innerText || '';
    const subNoReplyForm = !document.querySelector('#v5-rpanel #v5-sub-reply-form, #v5-rpanel .v5-sub-reply-form');
    const hasSubLiveBar = Boolean(document.querySelector('#v5-rpanel .v5-sub-live-bar'));
    const collapsedSubPrompt = Boolean(document.querySelector('#v5-rpanel details.v5-sub-prompt:not([open])'));
    stepFile?.click();
    await new Promise(r => setTimeout(r, 250));
    const fhead = document.querySelector('#v5-rpanel .v5-rp-fhead-compact');
    const compactFileHead = Boolean(fhead && document.querySelector('#v5-rpanel .v5-rp-fmenu') && fhead.getBoundingClientRect().height <= 54);
    const unifiedInlineDiff = Boolean(document.querySelector('#v5-rpanel .v5-udiff-lines') && document.querySelector('#v5-rpanel .v5-diff-add') && document.querySelector('#v5-rpanel .v5-diff-del') && document.querySelector('#v5-rpanel .v5-ft-ico'));
    return { noLegacyTopSub, noStandaloneLogs, noViewUnread, noLeadReplies, hasPromptsDefault, traceExpanded, singleEmptyTab: tabCount === 1 && hasEmptyLauncher && launcherSubtitles === 0 && !dupNewTabHeading, hasSubTranscript: subText.includes('Contrast verified') && subNoReplyForm && hasSubLiveBar && collapsedSubPrompt, compactFileHead, unifiedInlineDiff };
  })()` })).result?.value;
  if (!agRes?.noLegacyTopSub || !agRes?.noStandaloneLogs || !agRes?.noViewUnread || !agRes?.noLeadReplies || !agRes?.hasPromptsDefault || !agRes?.traceExpanded || !agRes?.singleEmptyTab || !agRes?.hasSubTranscript || !agRes?.compactFileHead || !agRes?.unifiedInlineDiff) failures.push(`interactive: agent prompt timeline + right-panel launcher failed (${JSON.stringify(agRes)})`);

  // Verify Home == Sidebar canonical waiting parity, inline Settings sub-views (zero nested modals, Autopilot preserved, clean iOS row), and compact decision options.
  await cdp('Page.navigate', { url: `${base}/` });
  await waitReady('#v5-home-composer');
  const antiClutterRes = (await cdp('Runtime.evaluate', { returnByValue: true, awaitPromise: true, expression: `(async () => {
    const parseNum = el => { const m = String(el?.textContent || '').match(/\\d+/); return m ? Number(m[0]) : 0; };
    const homeBadge = parseNum(document.querySelector('#v5-rail [data-v5-route="home"] .v5-meta'));
    const projWaitSum = [...document.querySelectorAll('#v5-rail [data-v5-proj] .v5-meta.v5-accent')].reduce((s, el) => s + parseNum(el), 0);
    const homeEqualsSidebar = homeBadge === projWaitSum && homeBadge > 0;
    window.__hiveSetIOSApp?.({ version: '1.2', build: '42', updateAvailable: false });
    document.querySelector('[data-v5-settings]')?.click();
    await new Promise(r => setTimeout(r, 200));
    const visModals = () => [...document.querySelectorAll('dialog[open],[role=dialog],.v5-modal')].filter(el => { const s = getComputedStyle(el), r = el.getBoundingClientRect(); return s.display !== 'none' && r.width > 0 && r.height > 0; }).length;
    const iosSmall = [...document.querySelectorAll('.settings-pane .row small')].map(el => (el.textContent || '').trim()).join(' | ');
    const iosClean = !/up to date/i.test(iosSmall);
    const modalsGeneral = visModals();
    window.setSettingsTab?.('rules');
    await new Promise(r => setTimeout(r, 120));
    window.openSettingsSubView?.('kb', 'Agent Rules', 'rules');
    await new Promise(r => setTimeout(r, 150));
    const kbInline = Boolean(document.querySelector('.settings-pane .settings-sub-bar') && document.querySelector('.settings-pane iframe.kb-inline-frame'));
    const modalsKb = visModals();
    window.openSettingsSubView?.('autopilot', 'Autopilot & Device Management');
    await new Promise(r => setTimeout(r, 200));
    const autopilotInline = Boolean(document.querySelector('.settings-pane #ap-body') && document.querySelector('.settings-pane #ap-save'));
    const modalsAutopilot = visModals();
    document.querySelector('[data-v5-close-modal="btn"]')?.click();
    return { homeEqualsSidebar, homeBadge, projWaitSum, iosClean, kbInline, autopilotInline, modalsGeneral, modalsKb, modalsAutopilot };
  })()` })).result?.value;
  if (!antiClutterRes?.homeEqualsSidebar || !antiClutterRes?.iosClean || !antiClutterRes?.kbInline || !antiClutterRes?.autopilotInline || antiClutterRes.modalsGeneral !== 1 || antiClutterRes.modalsKb !== 1 || antiClutterRes.modalsAutopilot !== 1) {
    failures.push(`interactive: canonical waiting + inline Settings anti-clutter failed (${JSON.stringify(antiClutterRes)})`);
  }

  await cdp('Page.navigate', { url: `${base}/#task=105` });
  await waitReady('#inline-decision');
  const decRes = (await cdp('Runtime.evaluate', { returnByValue: true, awaitPromise: true, expression: `(() => {
    const opts = [...document.querySelectorAll('#inline-decision .decision-options button')];
    const allCompact = opts.length === 2 && opts.every(b => b.getBoundingClientRect().height <= 84 && (b.innerText || '').trim().split(/\\s+/).length <= 24);
    const noDupWhy = !document.querySelector('#inline-decision .dec-why');
    return { optCount: opts.length, allCompact, noDupWhy };
  })()` })).result?.value;
  if (!decRes?.allCompact || !decRes?.noDupWhy) failures.push(`interactive: compact decision card check failed (${JSON.stringify(decRes)})`);

  if (jsErrors.length) failures.push(`JS runtime exceptions: ${jsErrors.join('; ')}`);
  console.log(`\n${klm.md}\n[klm-audit] ${JSON.stringify(klm.report.summary)}`);
} finally {
  if (browser) await browser.close({ ws });
  else { try { ws?.close(); } catch {} }
  server.closeAllConnections?.();
  server.close();
}
if (failures.length) { console.error('ui-verify FAILED:\n- ' + failures.join('\n- ')); process.exit(1); }
console.log(`ui-verify PASSED (Home, Project, Agent, Task Detail, Settings + Lightbox × desktop 1440, tablet 768, mobile 390 + KLM ${klm.report.summary.speedup}x speedup — 0 violations)`);
process.exit(0);
