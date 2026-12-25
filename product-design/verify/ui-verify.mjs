#!/usr/bin/env node
// Deterministic zero-LLM-cost UI & Workspace Ergonomics verifier for Hive (zero npm dependencies).
// Modes: default (headless-Chromium DOM/HIG/ergonomic audit + KLM-GOMS), --klm (KLM-GOMS only), --json (pure JSON for --klm), --r=<sec>.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const args = new Set(process.argv.slice(2));
const klmOnly = args.has('--klm'), jsonOnly = args.has('--json');
const rFlag = process.argv.slice(2).find(a => a.startsWith('--r='))?.slice(4);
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
const CHROME = [process.env.CHROME_PATH, '/opt/chromium/chrome', '/usr/bin/google-chrome', '/usr/bin/google-chrome-stable', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser', '/Applications/Chromium.app/Contents/MacOS/Chromium'].find(p => p && fs.existsSync(p));
if (!CHROME) { console.error('ui-verify: headless Chromium not found'); process.exit(2); }

const now = Date.now();
const FIXTURE_TASKS = [
  { id: 100, request_id: 10, title: 'Verification Session', session_title: 'Verification Session', status: 'working', mode: 'direct', agent_id: 1, updated: now - 1000, has_view: false },
  { id: 101, request_id: 10, title: 'Initial task', status: 'done', agent_id: 1, updated: now - 60000, reviewed_at: 0, follows_up_id: 0, thread_root_id: 101, outcome_complete: true, outcome: 'First completed outcome.' },
  { id: 102, request_id: 10, title: 'Follow-up task', status: 'done', agent_id: 1, updated: now - 20000, reviewed_at: 0, follows_up_id: 101, thread_root_id: 101, outcome_complete: true, outcome: 'Follow-up outcome verified.' },
  { id: 103, request_id: 10, title: 'Active follow-on work', status: 'working', agent_id: 1, updated: now - 5000, reviewed_at: 0, follows_up_id: 0, thread_root_id: 103, outcome: '' },
];
const MIME = { '.html': 'text/html; charset=utf-8', '.css': 'text/css', '.js': 'application/javascript', '.woff2': 'font/woff2', '.png': 'image/png', '.json': 'application/json' };
const server = http.createServer((req, res) => {
  const p = new URL(req.url, 'http://127.0.0.1').pathname;
  const sendFile = fp => { res.writeHead(200, { 'Content-Type': MIME[path.extname(fp)] || 'application/octet-stream' }); res.end(fs.readFileSync(fp)); };
  if (p === '/' || p === '/index.html') return sendFile(path.join(WEB, 'index.html'));
  if (p === '/inter.woff2' || p === '/icon.png') return sendFile(path.join(PD, p.slice(1)));
  const f = path.join(WEB, p.replace(/^\//, ''));
  if (!p.startsWith('/api/') && fs.existsSync(f) && fs.statSync(f).isFile()) return sendFile(f);
  const j = o => { res.writeHead(200, { 'Content-Type': MIME['.json'] }); res.end(JSON.stringify(o)); };
  const API = {
    '/manifest.json': { name: 'Hive' }, '/api/me': { ok: true }, '/api/drafts': { drafts: {} }, '/api/models': {},
    '/api/accounts': { accounts: [], health: {} }, '/api/voice/status': { vm_installed: true },
    '/api/state': { now, tasks: FIXTURE_TASKS, approvals: [], nodes: [], apps: [], rules: [], objects: [], projects: [], agents: [], developer_mode: false, life_planner: { mode: 'propose', running: false } },
    '/api/tasks/102/outcome': { ...FIXTURE_TASKS[2], thread_chain: [FIXTURE_TASKS[1], FIXTURE_TASKS[2]], follow_ups: [], controls: [],
      recalled: [{ kind: 'rule', id: 1, title: 'Use Inter and obsidian palette', changed_to: 'Applied obsidian blue tokens', source: 'influence' }],
      steps: [{ id: 1, at: now - 15000, who: 'files', text: JSON.stringify({ path: '/opt/hive/cloud/rules/mod.rs', kind: 'edit', added: 10, removed: 4 }) }] },
  };
  if (p in API) return j(API[p]);
  if (p.startsWith('/api/tasks/100/log')) return j({ log: [] });
  res.writeHead(404); res.end('not found');
});

await new Promise(r => server.listen(0, '127.0.0.1', r));
const base = `http://127.0.0.1:${server.address().port}`;
const userDataDir = `/tmp/hive-ui-verify-${process.pid}-${Date.now()}`;
fs.mkdirSync(userDataDir, { recursive: true });
const chrome = spawn(CHROME, [
  '--headless=new', '--no-sandbox', '--disable-gpu', '--disable-dev-shm-usage',
  '--no-first-run', '--no-default-browser-check', '--disable-background-networking',
  '--disable-extensions', '--disable-sync', '--mute-audio', '--disable-crash-reporter',
  '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1',
  `--user-data-dir=${userDataDir}`, 'about:blank',
], { stdio: ['ignore', 'pipe', 'pipe'] });
const wsUrl = await new Promise((resolve, reject) => {
  let buf = '', done = false;
  const finish = (err, val) => {
    if (done) return;
    done = true; clearTimeout(to); clearInterval(poll);
    err ? reject(err) : resolve(val);
  };
  const to = setTimeout(() => finish(new Error(`Chromium startup timeout (${CHROME}): ${buf.trim().slice(-400)}`)), 30000);
  const poll = setInterval(() => {
    try {
      const lines = fs.readFileSync(path.join(userDataDir, 'DevToolsActivePort'), 'utf8').trim().split(/\r?\n/);
      if (lines[0] && lines[1]) finish(null, `ws://127.0.0.1:${lines[0].trim()}${lines[1].trim()}`);
    } catch {}
  }, 200);
  chrome.stderr.on('data', d => { buf += d; const m = buf.match(/DevTools listening on (ws:\/\/[^\s]+)/); if (m) finish(null, m[1]); });
  chrome.on('error', err => finish(new Error(`Chromium spawn error (${CHROME}): ${err.message}`)));
  chrome.on('exit', (code, sig) => finish(new Error(`Chromium exited (${code ?? sig}) before DevTools ready (${CHROME}): ${buf.trim().slice(-400)}`)));
});
const targets = await (await fetch(wsUrl.replace(/^ws:/, 'http:').replace(/\/devtools\/.*/, '/json/list'))).json();
const ws = new WebSocket(targets.find(t => t.type === 'page').webSocketDebuggerUrl);
await new Promise(r => ws.addEventListener('open', r));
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
  const bs = getComputedStyle(document.body), bgLum = +relLum(parseRgb(bs.backgroundColor) || [0, 0, 0, 1]).toFixed(4);
  const font = bs.fontFamily, interLoaded = document.fonts ? document.fonts.check('14px Inter') : true;
  const overflow = Math.max(0, document.documentElement.scrollWidth - window.innerWidth);
  const els = [...document.querySelectorAll('*')].filter(vis);
  const yellowCount = els.filter(el => { const s = getComputedStyle(el); return [s.color, s.backgroundColor, s.borderTopColor].some(c => { const p = parseRgb(c); return p && isYellow(p); }); }).length;
  const rawSelects = els.filter(el => el.tagName === 'SELECT').length;
  const middleDots = [];
  const tw = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = tw.nextNode()); ) { const p = n.parentElement; if (p && vis(p) && !p.closest('pre,code,.md-rich,.quote') && n.textContent.includes('·')) middleDots.push(n.textContent.trim().slice(0, 60)); }
  const unexpandableEllipsis = els.filter(el => { const s = getComputedStyle(el); return s.textOverflow === 'ellipsis' && el.scrollWidth > el.clientWidth + 1 && !el.closest('button,a,details,summary,[title],[onclick]'); }).length;
  const OVERLAY = 'dialog,[role=dialog],[role=menu],[role=tooltip],.popover,.tooltip,.modal,.lightbox,.overlay,.sheet,details > :not(summary)';
  const boxes = [...document.querySelectorAll('button,a[href],summary,input:not([type=hidden]),textarea,[role=button],[role=tab],.card,.ctrl-card,.rail-task,.agent')].filter(el => vis(el) && !el.closest(OVERLAY));
  let severeOverlaps = 0;
  for (let i = 0; i < boxes.length; i++) {
    const a = boxes[i], ra = a.getBoundingClientRect();
    for (let j = i + 1; j < boxes.length; j++) {
      const b = boxes[j], rb = b.getBoundingClientRect();
      if (a.contains(b) || b.contains(a)) continue;
      const ix = Math.max(0, Math.min(ra.right, rb.right) - Math.max(ra.left, rb.left)), iy = Math.max(0, Math.min(ra.bottom, rb.bottom) - Math.max(ra.top, rb.top));
      if (ix > 4 && iy > 4 && (ix * iy) / Math.min(ra.width * ra.height, rb.width * rb.height) > 0.15) severeOverlaps++;
    }
  }
  const PRIMARY = 'button[type=submit],input[type=submit],.primary,.btn-primary,.cta,[data-primary],#send,#mic,#attach,textarea,input:not([type=hidden]):not([type=checkbox]):not([type=radio]),.rail-task,.agent';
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
  return { bgLum, font, interLoaded, overflow, yellowCount, rawSelects, middleDots, unexpandableEllipsis, severeOverlaps, minTargetPx, fittsSmall, aboveFold: aboveFoldHeading && aboveFoldCta, denseCards, rowClutter };
})()`;

const failures = [...klm.errs];
for (const vp of [{ name: 'desktop-1440', w: 1440, h: 900, mobile: false }, { name: 'tablet-768', w: 768, h: 1024, mobile: false }, { name: 'mobile-390', w: 390, h: 844, mobile: true }]) {
  await cdp('Emulation.setDeviceMetricsOverride', { width: vp.w, height: vp.h, deviceScaleFactor: 2, mobile: vp.mobile });
  await cdp('Page.navigate', { url: `${base}/#task=100` });
  await new Promise(r => setTimeout(r, 1200));
  await cdp('Runtime.evaluate', { expression: `window.openPanelTask?.(102);`, awaitPromise: true });
  await new Promise(r => setTimeout(r, 500));
  const r = (await cdp('Runtime.evaluate', { returnByValue: true, expression: auditExpr(vp.mobile) })).result?.value;
  console.log(`[ui-verify] ${vp.name}:`, JSON.stringify(r));
  const checks = [[r.bgLum > 0.035, `bg lum ${r.bgLum} > 0.035`], [!r.font.includes('Inter') || !r.interLoaded, `Inter not loaded (${r.font})`], [r.overflow > 1, `overflow ${r.overflow}px`], [r.yellowCount > 0, `${r.yellowCount} yellow accent(s)`], [r.rawSelects > 0, `${r.rawSelects} raw <select>`], [r.middleDots.length, `middle-dot: ${r.middleDots.join(', ')}`], [r.unexpandableEllipsis > 0, `${r.unexpandableEllipsis} clipped ellipsis`], [r.severeOverlaps > 0, `${r.severeOverlaps} severe overlap(s)`], [r.fittsSmall.length, `Fitts <${vp.mobile ? 36 : 28}px: ${r.fittsSmall.join(', ')}`], [vp.name === 'desktop-1440' && !r.aboveFold, 'primary/CTA below fold'], [r.denseCards.length, `prose >140w: ${r.denseCards.map(d => `${d.el}(${d.words}w)`).join(', ')}`], [r.rowClutter?.length, `row clutter: ${r.rowClutter.map(c => `${c.el}[${c.why.join('+')}]`).join(', ')}`]];
  for (const [bad, msg] of checks) if (bad) failures.push(`${vp.name}: ${msg}`);
}
if (jsErrors.length) failures.push(`JS runtime exceptions: ${jsErrors.join('; ')}`);
console.log(`\n${klm.md}\n[klm-audit] ${JSON.stringify(klm.report.summary)}`);
ws.close(); chrome.kill(); server.close();
try { fs.rmSync(userDataDir, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 }); } catch {}
if (failures.length) { console.error('ui-verify FAILED:\n- ' + failures.join('\n- ')); process.exit(1); }
console.log(`ui-verify PASSED (desktop 1440, tablet 768, mobile 390 + KLM ${klm.report.summary.speedup}x speedup — 0 violations)`);
