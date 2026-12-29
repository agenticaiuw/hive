// Prompt-centric Hive v2 chronological timeline renderer, synthesizer, and lazy trace normalizer.
import { isNeedsError, renderOwnerMessagePartsHtml } from './chat.js';
import { cleanLabel, filterVisibleSessionTasks, isTaskDone, isTaskUnreadDone, isTaskInProgress, activeBackingSubagent, waitingBlockerLabel, taskStatusIconHtml, formatTaskDurationCompact, statusIconHtml, isSubWorking, isSubError, isSubOwnerWaiting, subNeedsLabel, fileTypeIconSvg } from './calm-rail-v5-model.js';
import { renderAnsiAndFileLinksHtml, summarizeStepGroup, formatThoughtSummary, parseFileLineTarget } from './trace-craft.js';

const ico = (b, sz = 13, sw = 1.8) => `<svg width="${sz}" height="${sz}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const CHEV_R = ico('<polyline points="9 18 15 12 9 6"/>'), CHEV_D = ico('<polyline points="6 9 12 15 18 9"/>');
const MAIL_IC = ico('<rect x="2" y="4" width="20" height="16" rx="2"/><polyline points="22 6 12 13 2 6"/>', 13, 1.7), CHECK_IC = ico('<polyline points="20 6 9 17 4 12"/>', 12, 2.2), FU_IC = ico('<polyline points="9 14 4 9 9 4"/><path d="M20 20v-7a4 4 0 0 0-4-4H4"/>', 12, 1.8);
const ago = (now, at, suf = '') => { const ts = Number(at || 0); if (!ts) return ''; const m = Math.max(0, (now - ts) / 60000); return m < 1 ? 'now' : m < 60 ? `${m | 0}m${suf}` : m < 1440 ? `${m / 60 | 0}h${suf}` : `${m / 1440 | 0}d${suf}`; };
const fmtMs = ms => { const n = Number(ms || 0); return !(n > 0) ? '' : (n < 1000 ? `${Math.round(n)}ms` : `${(n / 1000).toFixed(1).replace(/\.0$/, '')}s`); };
const IMG_EXT_RE = /\.(?:png|jpe?g|webp|gif|heic|heif|svg|bmp|tiff?)(?:$|[?#])/i;
const normAttUrl = raw => String(raw || '').trim().replace(/^\/var\/lib\/hive\/files\//, '/api/files/');
export const normalizePromptMatchText = s => String(s || '').replace(/^\s*>\s*Follow up on\s+[“"][^”"]+[”"]\s*$/gim, '').replace(/^\s*Attachment:\s*.+$/gim, '').replace(/^\s*\[Image\s+\d+(?::\s*[^\]]+)?\]\s*$/gim, '').replace(/\s+/g, ' ').trim().toLowerCase();
export const isOptimisticPromptMatched = (op, serverPrompts = []) => {
  const opAt = Number(op?.at || 0), opNorm = normalizePromptMatchText(op?.text);
  return (serverPrompts || []).some(sp => {
    if (op?.client_msg_id && sp?.client_msg_id && sp.client_msg_id === op.client_msg_id) return true;
    const spAt = Number(sp?.at || 0);
    if (opAt > 0 && spAt > 0 && Math.abs(spAt - opAt) > 180_000) return false;
    const spNorm = normalizePromptMatchText(sp?.text);
    return (opNorm && spNorm) ? opNorm === spNorm : (!opNorm && !spNorm && Array.isArray(op?.attachments) && op.attachments.length > 0);
  });
};

function parsePromptContent(rawText = '', rawAtts = []) {
  const atts = [], seen = new Set();
  const pushAtt = item => {
    if (!item) return;
    const obj = typeof item === 'object', rawPath = normAttUrl(obj ? (item.path || item.url || item.preview || '') : item), rawUrl = normAttUrl(obj ? (item.preview || item.url || item.path || '') : item);
    const name = String((obj && item.name) ? item.name : (rawPath.split(/[\\/]/).pop() || rawUrl.split(/[\\/]/).pop() || 'Attachment')).trim();
    if (!rawUrl && !rawPath && (!obj || !item.name)) return;
    const key = (rawUrl || rawPath || name).toLowerCase(); if (seen.has(key)) return; seen.add(key);
    atts.push({ url: rawUrl, path: rawPath, name: name || 'Attachment', isImg: Boolean((obj && item.is_image) || /^blob:|^data:image\//i.test(rawUrl) || IMG_EXT_RE.test(rawUrl) || IMG_EXT_RE.test(rawPath) || IMG_EXT_RE.test(name)) });
  };
  if (Array.isArray(rawAtts)) rawAtts.forEach(pushAtt);
  let fuTitle = '';
  const outLines = [];
  for (const rawLine of String(rawText || '').replace(/\r\n/g, '\n').split('\n')) {
    const t = rawLine.trim(), fuM = t.match(/^>\s*Follow up on\s+[“"](.+?)[”"]\s*$/i);
    if (fuM && !outLines.some(l => l.trim())) { if (!fuTitle) fuTitle = fuM[1].trim(); continue; }
    const attM = t.match(/^Attachment:\s*(.+?)\s*$/i);
    if (attM) { pushAtt(attM[1]); continue; }
    const imgM = t.match(/^\[Image\s+\d+(?::\s*([^\]]+))?\]\s*$/i);
    if (imgM) { const inner = String(imgM[1] || '').trim(); if (/^(?:\/api\/files\/|\/var\/lib\/hive\/files\/|blob:|https?:\/\/)/i.test(inner)) pushAtt({ url: inner, path: inner, is_image: true }); continue; }
    outLines.push(rawLine.replace(/!\[([^\]]*)\]\(((?:\/api\/files\/|\/var\/lib\/hive\/files\/|blob:|data:image\/|https?:\/\/)[^)\s]+)\)/gi, (_, alt, src) => { pushAtt({ url: src, path: src, name: alt || '', is_image: true }); return ''; }));
  }
  return { body: outLines.join('\n').replace(/\n{3,}/g, '\n\n').trim(), fuTitle, atts };
}

const renderAttachmentsHtml = (atts, esc) => !atts.length ? '' : `<div class="v5-tl-atts">${atts.map(a => {
  if (a.isImg && a.url) return `<button type="button" class="v5-tl-img-btn" data-v5-tl-img="${esc(a.url)}" data-v5-tl-img-name="${esc(a.name)}" title="Preview ${esc(a.name)}"><img src="${esc(a.url)}" alt="${esc(a.name)}" loading="lazy"></button>`;
  const target = a.path || a.url;
  return target ? `<button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-open-file="${esc(target)}" title="${esc(target)}">${fileTypeIconSvg(target)}<span>${esc(a.name)}</span></button>` : `<span class="v5-qbtn v5-sub-ibtn">${fileTypeIconSvg(a.name)}<span>${esc(a.name)}</span></span>`;
}).join('')}</div>`;
function renderTimelineOwnerBodyHtml(rawText, parsed, { fuId = 0, fuTitle = '', esc }) {
  const seen = new Set(), attLines = [], normLines = [];
  for (const rawLine of String(rawText || '').replace(/\r\n/g, '\n').split('\n')) {
    const t = rawLine.trim(), attM = t.match(/^Attachment:\s*(.+?)\s*$/i);
    if (attM) { const u = normAttUrl(attM[1]); seen.add(u.toLowerCase()); normLines.push(`Attachment: ${attM[1].trim()}`); continue; }
    const imgM = t.match(/^\[Image\s+\d+(?::\s*([^\]]+))?\]\s*$/i);
    if (imgM) { const inner = String(imgM[1] || '').trim(); if (/^(?:\/api\/files\/|\/var\/lib\/hive\/files\/|blob:|https?:\/\/)/i.test(inner)) { const u = normAttUrl(inner); if (!seen.has(u.toLowerCase())) { seen.add(u.toLowerCase()); normLines.push(`Attachment: ${inner}`); } } continue; }
    normLines.push(rawLine.replace(/!\[([^\]]*)\]\(((?:\/api\/files\/|\/var\/lib\/hive\/files\/|blob:|data:image\/|https?:\/\/)[^)\s]+)\)/gi, (_, _alt, src) => {
      const u = normAttUrl(src); if (!seen.has(u.toLowerCase())) { seen.add(u.toLowerCase()); attLines.push(`Attachment: ${src}`); } return '';
    }));
  }
  for (const a of parsed.atts || []) {
    const u = String(a.url || a.path || '').trim();
    if (u && !seen.has(u.toLowerCase()) && !seen.has(normAttUrl(a.path || '').toLowerCase())) { seen.add(u.toLowerCase()); attLines.push(`Attachment: ${a.path || u}`); }
  }
  let text = normLines.join('\n').replace(/\n{3,}/g, '\n\n').trim();
  if (fuTitle && !/^\s*>\s*Follow up on\s+[“"]/im.test(text)) text = `> Follow up on “${fuTitle}”${text ? `\n\n${text}` : ''}`;
  if (attLines.length) text = [text, attLines.join('\n')].filter(Boolean).join('\n\n');
  let html = renderOwnerMessagePartsHtml(text, esc, { taskId: fuId });
  const imgAtts = (parsed.atts || []).filter(a => a.isImg && a.url), fileAtts = (parsed.atts || []).filter(a => !a.isImg), usedImg = new Set(), usedFile = new Set();
  let imgNum = 0;
  html = html.replace(/<button type="button" class="attachment attachment-img" title="([^"]*)" onclick="openLightbox\('([^']*)','([^']*)'\)">Image \d+<\/button>/g, (_, ttl, url, nm) => {
    const matched = imgAtts.find(a => !usedImg.has(a) && (a.url === url || a.url.startsWith(`${url}-`) || normAttUrl(a.path) === url || normAttUrl(a.path).startsWith(`${url}-`) || a.name === nm));
    if (matched) usedImg.add(matched);
    imgNum++;
    return `<button type="button" class="attachment attachment-img" data-v5-tl-img="${esc(url)}" data-v5-tl-img-name="${esc(matched?.name || nm)}" title="${ttl}">Image ${imgNum}</button>`;
  });
  html = html.replace(/<span class="attachment">([^<]*)<\/span>/g, (full, baseEsc) => {
    const rawBase = baseEsc.replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;/g, "'");
    const imgHit = imgAtts.find(a => !usedImg.has(a) && (a.url.endsWith(rawBase) || a.path.endsWith(rawBase) || a.name === rawBase)) || imgAtts.find(a => !usedImg.has(a) && /^(?:blob:|data:image\/)/i.test(a.url || ''));
    if (imgHit) {
      usedImg.add(imgHit);
      imgNum++;
      return `<button type="button" class="attachment attachment-img" data-v5-tl-img="${esc(imgHit.url)}" data-v5-tl-img-name="${esc(imgHit.name)}" title="${esc(imgHit.name)} (Click to view)">Image ${imgNum}</button>`;
    }
    const fHit = fileAtts.find(a => !usedFile.has(a) && (a.name === rawBase || a.path.endsWith(rawBase) || a.url.endsWith(rawBase))) || fileAtts.find(a => !usedFile.has(a));
    if (fHit) {
      usedFile.add(fHit);
      const target = fHit.path || fHit.url;
      if (target) return `<button type="button" class="attachment" data-v5-open-file="${esc(target)}" title="${esc(target)}">${esc(fHit.name || rawBase)}</button>`;
    }
    return full;
  });
  if (fuId > 0) html = html.replace(/class="v5-task-assoc-chip" data-task-assoc="(\d+)" onclick="openPanelTask\(\d+\)"/g, 'class="v5-task-assoc-chip" data-task-assoc="$1" data-v5-task="$1"');
  return html ? `<div class="v5-tl-body">${html}</div>` : '';
}
const FILE_EXT_RE = /\.(?:rs|swift|tsx?|m?js|cjs|jsx|svelte|py|md|markdown|mdx|json|css|scss|html?|sh|bash|zsh|sql|ya?ml|toml|txt|pdf|png|jpe?g|webp|svg|gif|heic|mp4|mov|webm|mp3|wav|m4a)$/i;
const isFile = s => { const c = parseFileLineTarget(s).path.split('?')[0]; return Boolean(c && c.length < 280 && !/^[a-z]+:\/\//i.test(c) && !/\s/.test(c) && (FILE_EXT_RE.test(c) || c.startsWith('/api/files/'))); };

export function extractStepFileInfo(step) {
  if (!step || typeof step !== 'object') return { filePath: '', verb: '' };
  const rawTool = String(step.tool || step.kind || '').trim().toLowerCase(), verbOf = t => (/write|create/.test(t) ? 'write' : (/edit|replace|patch|update/.test(t) ? 'edit' : (/read|view|open|cat/.test(t) ? 'read' : (t || 'file'))));
  const args = step.arguments || step.args || null, firstCh = Array.isArray(step.changes) && step.changes.length ? step.changes[0] : null;
  for (const v of [step.path, step.file, step.file_path, step.target_file, firstCh?.path, firstCh?.file, ...(args && typeof args === 'object' ? ['path', 'Path', 'file', 'file_path', 'TargetFile', 'AbsolutePath', 'target_file'].map(k => args[k]) : [])]) {
    const c = String(v || '').trim(); if (isFile(c)) return { filePath: c, verb: verbOf(rawTool || firstCh?.kind || '') };
  }
  const m = String(step.label || step.text || '').trim().match(/^(read|edit|write|patch|create|update|open|view|modified|edited|wrote)\s+([^\s'"]+)/i);
  return m && isFile(m[2]) ? { filePath: m[2].replace(/[.,;:)]+$/, ''), verb: m[1].toLowerCase() } : { filePath: '', verb: '' };
}

const countDiffLines = d => { let added = 0, removed = 0; for (const l of String(d || '').split('\n')) { if (l.startsWith('+') && !l.startsWith('+++')) added++; else if (l.startsWith('-') && !l.startsWith('---')) removed++; } return { added, removed }; };
const EDIT_VERB_RE = /^(?:edit(?:ed)?|write|wrote|patch(?:ed)?|create[d]?|update[d]?|modif(?:y|ied))$/i;
function normalizeStep(raw, idx) {
  if (typeof raw === 'string') return { id: `s-${idx}`, label: raw.trim(), kind: 'tool', status: 'done', filePath: '', verb: '', added: 0, removed: 0, diff: '', durationMs: 0, output: '', detail: '' };
  if (!raw || typeof raw !== 'object') return null;
  let parsed = null; if (typeof raw.text === 'string' && raw.text.trim().startsWith('{')) { try { parsed = JSON.parse(raw.text); } catch {} }
  const src = parsed && typeof parsed === 'object' ? { ...raw, ...parsed } : raw, args = src.arguments && typeof src.arguments === 'object' ? src.arguments : (src.args && typeof src.args === 'object' ? src.args : null);
  let cmd = String(src.command || args?.command || args?.CommandLine || '').trim(), output = String(src.output || '').trim();
  if (!cmd && src.who === 'command' && typeof src.text === 'string') { const lines = src.text.replace(/\r\n/g, '\n').split('\n'); cmd = lines[0].trim(); if (!output && lines.length > 1) output = lines.slice(1).join('\n').trim(); }
  const tool = String(src.tool || src.name || src.kind || '').trim(), fi = extractStepFileInfo({ ...src, arguments: args }), firstCh = Array.isArray(src.changes) && src.changes.length ? src.changes[0] : null;
  const rawDiff = String(src.diff || firstCh?.diff || args?.diff || args?.patch || '').trim();
  const chAdd = Array.isArray(src.changes) ? src.changes.reduce((n, c) => n + Math.max(0, Number(c?.added || 0)), 0) : 0, chRem = Array.isArray(src.changes) ? src.changes.reduce((n, c) => n + Math.max(0, Number(c?.removed || 0)), 0) : 0;
  let added = Math.max(0, Number(src.added || 0)) || chAdd, removed = Math.max(0, Number(src.removed || 0)) || chRem;
  if (!added && !removed && rawDiff) ({ added, removed } = countDiffLines(rawDiff));
  const ln = Number(src.line || args?.line || args?.StartLine || 0), openTarget = fi.filePath && ln > 0 && !/#L\d+|:\d+$/.test(fi.filePath) ? `${fi.filePath}#L${ln}` : fi.filePath;
  const label = String(src.label || (cmd ? `exec ${cmd}` : (fi.filePath ? `${fi.verb} ${fi.filePath}` : (tool && args ? `${tool} ${JSON.stringify(args)}` : (src.text || tool || 'Step'))))).trim();
  if (!label || /^(?:end_turn|__end__|ui|set_view_state)$/i.test(tool)) return null;
  return { id: String(src.id || `s-${idx}`), label, kind: cmd ? 'cmd' : (fi.filePath ? 'file' : (tool || 'tool')), status: String(src.status || (src.who === 'error' ? 'error' : (src.running ? 'working' : 'done'))).toLowerCase(), filePath: openTarget, verb: fi.verb, added, removed, diff: rawDiff, durationMs: Math.max(0, Number(src.duration_ms || src.durationMs || 0)), output, detail: String(src.detail || '').trim() };
}

const canonSubId = (id, tid = 0) => Number(tid || 0) > 0 ? `task:${Number(tid)}` : (String(id || '').trim().match(/^(?:task[-:])?(\d+)$/i) ? `task:${Number(RegExp.$1)}` : String(id || '').trim());
const normSubSt = st => { const s = String(st || '').trim().toLowerCase(); return (!s || /^(working|running|active|in_?progress)$/.test(s)) ? 'working' : (/^(done|completed|complete)$/.test(s) ? 'done' : (/^(error|failed)$/.test(s) ? 'error' : (/^(needs|paused)$/.test(s) ? 'needs' : s))); };
const isGenSubName = nm => { const c = cleanLabel(nm).toLowerCase(); return !c || c === 'subagent' || c === 'worker' || c === 'agent'; };
const hashTaskIds = txt => [...String(txt || '').matchAll(/(?:^|[^A-Za-z0-9/&])#(\d+)\b/g)].map(m => Number(m[1])).filter(n => n > 0);
const numArr = v => Array.isArray(v) ? v.map(Number).filter(n => n > 0) : (typeof v === 'number' && v > 0 ? [v] : (typeof v === 'string' && v.trim() ? (() => { try { const p = JSON.parse(v); return Array.isArray(p) ? p.map(Number).filter(n => n > 0) : []; } catch { return v.split(/\D+/).map(Number).filter(n => n > 0); } })() : []));
export function dedupeTraceSubagents(list = []) {
  const out = [], isSyn = id => !id || /^(?:sub-|s-|toolu_|call_|ext-)/i.test(String(id));
  for (const r of (Array.isArray(list) ? list : [])) {
    if (!r || typeof r !== 'object') continue;
    const tid = Number(r.task_id || 0), id = String(r.id || (tid > 0 ? `task-${tid}` : '')).trim(), name = cleanLabel(r.name || r.title || r.prompt || 'Subagent') || 'Subagent';
    const e = { id, task_id: tid, name, status: String(r.status || 'done'), model: String(r.model || '').trim(), effort: String(r.effort || '').trim(), activity: String(r.activity || r.summary || '').trim(), updated: Number(r.updated || 0), ...(r.needs_kind ? { needs_kind: String(r.needs_kind) } : {}), ...(r.why ? { why: String(r.why) } : {}), ...(r.need ? { need: String(r.need) } : {}), ...(r.needs_is_error !== undefined ? { needs_is_error: Boolean(r.needs_is_error) } : {}), ...(r.human_required !== undefined ? { human_required: Boolean(r.human_required) } : {}), ...(r.has_pending_approval !== undefined ? { has_pending_approval: Boolean(r.has_pending_approval) } : {}) };
    const ec = canonSubId(e.id, e.task_id), en = cleanLabel(e.name).toLowerCase(), es = normSubSt(e.status);
    const hit = out.findIndex(x => (ec && canonSubId(x.id, x.task_id) === ec) || (e.id && x.id === e.id) || (e.task_id > 0 && x.task_id === e.task_id) || (!isGenSubName(e.name) && !isGenSubName(x.name) && cleanLabel(x.name).toLowerCase() === en && (normSubSt(x.status) === es || x.task_id === 0 || e.task_id === 0)));
    if (hit < 0) { out.push(e); continue; }
    const x = out[hit], pId = (e.task_id > 0 && x.task_id === 0) || (!isSyn(e.id) && isSyn(x.id)), pSt = e.updated > x.updated || (e.updated === x.updated && normSubSt(x.status) === 'working' && es !== 'working') || (!x.status && e.status);
    out[hit] = { ...x, id: (pId && e.id) ? e.id : (x.id || e.id), task_id: e.task_id > 0 ? e.task_id : x.task_id, name: (isGenSubName(x.name) && !isGenSubName(e.name)) || (!isGenSubName(e.name) && e.updated >= x.updated && e.name.length > x.name.length) ? e.name : x.name, status: pSt ? e.status : x.status, updated: Math.max(x.updated, e.updated), model: x.model || e.model, effort: x.effort || e.effort, activity: (e.activity && (!x.activity || (pSt && e.activity.length >= x.activity.length))) ? e.activity : x.activity, ...(e.needs_kind || x.needs_kind ? { needs_kind: (pSt && e.needs_kind) || x.needs_kind || e.needs_kind } : {}), ...(e.why || x.why ? { why: (pSt && e.why) || x.why || e.why } : {}), ...(e.need || x.need ? { need: (pSt && e.need) || x.need || e.need } : {}), ...(e.needs_is_error || x.needs_is_error ? { needs_is_error: true } : {}), ...(e.has_pending_approval || x.has_pending_approval ? { has_pending_approval: true } : {}), ...(e.human_required !== undefined || x.human_required !== undefined ? { human_required: Boolean(pSt ? (e.human_required ?? x.human_required) : (x.human_required ?? e.human_required)) } : {}) };
  }
  return out;
}

export function normalizePromptTrace(raw = {}) {
  const thinking = [], steps = [];
  const pushThink = (it, i) => { const text = typeof it === 'string' ? it.trim() : String(it?.text || it?.content || it?.body || '').trim(); if (text) thinking.push({ id: String(it?.id || `th-${i}`), text, at: Number(it?.at || 0), durationMs: Math.max(0, Number(it?.duration_ms ?? it?.durationMs ?? 0)), live: Boolean(it?.live) }); };
  if (Array.isArray(raw?.thinking)) raw.thinking.forEach(pushThink); else if (typeof raw?.thinking === 'string' && raw.thinking.trim()) pushThink(raw.thinking, 0);
  (Array.isArray(raw?.steps) ? raw.steps : (Array.isArray(raw?.log) ? raw.log : [])).forEach((s, i) => { if (s && ['thinking', 'thought'].includes(s.who || s.kind)) return pushThink(s, thinking.length); const norm = normalizeStep(s, i); if (norm) steps.push(norm); });
  return { thinking, steps, subagents: dedupeTraceSubagents(raw?.subagents) };
}

export function synthesizePromptTimeline(tasks = [], subagents = [], logs = [], ctx = null) {
  const rawList = (tasks || []).filter(t => t && t.status !== 'dropped' && t.assignee !== 'owner'), visible = filterVisibleSessionTasks(rawList, ctx), list = visible.length ? visible : rawList;
  if (!list.length) return [];
  const ownerLogs = (logs || []).filter(l => l && String(l.who || '').startsWith('owner') && String(l.text || '').trim()), groups = new Map();
  for (const t of list) { const r = Number(t.request_id || 0), q = String(t.quote || '').trim(), key = r > 0 ? `req:${r}` : (q ? `q:${q.slice(0, 120)}` : (Number(t.thread_root_id || 0) > 0 ? `th:${t.thread_root_id}` : `t:${t.id}`)); (groups.get(key) || (groups.set(key, []), groups.get(key))).push(t); }
  const prompts = [];
  for (const [key, gTasks] of groups) {
    const ordered = [...gTasks].sort((a, b) => (Number(a.at || a.updated || 0) - Number(b.at || b.updated || 0)) || (Number(a.id || 0) - Number(b.id || 0))), first = ordered[0];
    const at = Math.min(...ordered.map(x => Number(x.at || x.updated || 0)).filter(n => n > 0)) || Number(first.updated || 0);
    const text = ordered.map(x => String(x.quote || '').trim()).find(Boolean) || String(ownerLogs.find(l => ordered.some(x => Number(l.task_id) === Number(x.id)))?.text || '').trim() || cleanLabel(first.title || first.session_title || 'Prompt');
    const mapped = ordered.map(t => { const b = activeBackingSubagent(t, ctx); return { id: Number(t.id), title: t.title || t.session_title || 'Task', status: t.status || 'open', updated: Number(t.updated || t.at || 0), unread: isTaskUnreadDone(t), active_subagent_id: b?.subId || '', active_subagent_name: b?.name || '' }; });
    const stepCnt = logs ? logs.filter(l => l && ordered.some(x => Number(l.task_id) === Number(x.id)) && ['tool-item', 'tool', 'command', 'files'].includes(l.who)).length : 0;
    prompts.push({ id: `syn:${key}`, at, text, who: 'owner', sender_name: '', sender_project: '', sender_task_id: 0, attachments: [], tasks: mapped, trace_summary: { steps: stepCnt, subagents: 0, thinking: 0, has_trace: stepCnt > 0 }, _synthesized: true });
  }
  prompts.sort((a, b) => (Number(a.at || 0) - Number(b.at || 0)));
  const tidToPi = new Map(), subsByPi = prompts.map(() => []);
  prompts.forEach((p, pi) => { for (const mt of p.tasks) if (mt.id > 0 && !tidToPi.has(mt.id)) tidToPi.set(mt.id, pi); });
  for (const s of (subagents || [])) {
    if (!s || typeof s !== 'object') continue;
    const direct = [Number(s.backing_task_id || 0), ...numArr(s.target_task_ids), ...numArr(s.target_tasks), Number(s.target_task_id || 0), Number(s.parent_task_id || 0), Number(s.task_id || 0)].find(n => n > 0 && tidToPi.has(n));
    let pi = direct ? tidToPi.get(direct) : -1;
    if (pi < 0) { const ref = [s.prompt, s.name, s.title, s.summary, s.activity].flatMap(hashTaskIds).find(n => tidToPi.has(n)); if (ref) pi = tidToPi.get(ref); }
    if (pi < 0) { const sat = Number(s.at || s.updated || 0); if (sat > 0) { pi = 0; for (let i = prompts.length - 1; i >= 0; i--) if (Number(prompts[i].at || 0) <= sat) { pi = i; break; } } else pi = prompts.length - 1; }
    if (pi >= 0) subsByPi[pi].push(s);
  }
  prompts.forEach((p, pi) => { const n = Math.max(new Set(p.tasks.map(x => x.active_subagent_id).filter(Boolean)).size, dedupeTraceSubagents(subsByPi[pi]).length); p.trace_summary.subagents = n; p.trace_summary.has_trace = p.trace_summary.steps > 0 || n > 0; });
  return prompts;
}

export const normalizeTimelineData = (raw, fallbackTasks = [], fallbackSubs = [], fallbackLogs = [], ctx = null, optimisticPrompts = []) => {
  const hasServer = Boolean(raw && Array.isArray(raw.prompts) && raw.prompts.length > 0);
  const base = hasServer ? raw.prompts : synthesizePromptTimeline(fallbackTasks, fallbackSubs, fallbackLogs, ctx);
  const opts = Array.isArray(optimisticPrompts) ? optimisticPrompts.filter(Boolean) : [];
  if (!opts.length) return { hasMore: hasServer && Boolean(raw.has_more), nextBeforeAt: hasServer ? Number(raw.next_before_at || 0) : 0, prompts: base, synthesized: !hasServer };
  const merged = [...base, ...opts.filter(op => !(hasServer && isOptimisticPromptMatched(op, base)))].sort((a, b) => Number(a.at || 0) - Number(b.at || 0));
  return { hasMore: hasServer && Boolean(raw.has_more), nextBeforeAt: hasServer ? Number(raw.next_before_at || 0) : 0, prompts: merged, synthesized: !hasServer };
};

export function renderPromptTimelineHtml({ timeline = null, tasks = [], allTasks = [], subagents = [], projects = [], fallbackLogs = [], optimisticPrompts = [], projectSlug = '', expandedTraces = null, expandedSteps = null, expandedReplies = null, traceCache = null, loading = false, loadingOlder = false, now = Date.now(), renderMd = null, esc }) {
  const pool = allTasks.length ? allTasks : tasks, ctx = { allTasks: pool, subagents, projects }, data = normalizeTimelineData(timeline, tasks, subagents, fallbackLogs, ctx, optimisticPrompts);
  if (loading && !data.prompts.length) return '<div class="v5-flat-empty"><span class="v5-muted">Loading prompts…</span></div>';
  if (!data.prompts.length) return '<div class="v5-flat-empty"><span class="v5-muted">No prompts in this session yet.</span></div>';
  const byId = new Map(pool.filter(Boolean).map(t => [Number(t.id), t])), claimedTimelineSubs = new Set(), findTaskByTitle = title => { const target = cleanLabel(title).toLowerCase(); return target ? (pool.find(t => t && t.status !== 'dropped' && cleanLabel(t.title || t.session_title || '').toLowerCase() === target) || null) : null; };
  const loadMoreHtml = data.hasMore ? `<div class="v5-load-older-wrap"><button type="button" class="v5-qbtn" data-v5-tl-more="1"${loadingOlder ? ' disabled' : ''}>${loadingOlder ? 'Loading earlier prompts…' : 'Load earlier prompts'}</button></div>` : '';
  const groupsHtml = data.prompts.map(p => {
    const pid = String(p.id || ''), isCross = Boolean((p.who && p.who !== 'owner') || p.sender_name || p.sender_project || Number(p.sender_task_id || 0) > 0), senderAttrs = `data-v5-tl-sender-proj="${esc(p.sender_project || '')}" data-v5-tl-sender-task="${Number(p.sender_task_id || 0)}"`;
    const senderLabel = cleanLabel(p.sender_name || '') || (p.sender_project ? `${cleanLabel(p.sender_project)} Lead` : 'Lead Agent');
    const timeHtml = p._optimistic ? '<span class="v5-tl-sending">Sending…</span>' : `<span class="v5-meta">${esc(ago(now, p.at, isCross ? '' : ' ago'))}</span>`;
    const headHtml = isCross ? `<div class="v5-tl-head"><span class="v5-tl-sender-wrap">${MAIL_IC}<span>Message from</span><button type="button" class="v5-tl-sender-btn" ${senderAttrs}>${esc(senderLabel)}</button></span>${timeHtml}</div>` : `<div class="v5-tl-head"><span class="v5-tl-who">You</span>${timeHtml}</div>`;
    const parsed = parsePromptContent(p.text || '', p.attachments || []);
    let fuId = Number(p.followup_task_id || 0), fuTitle = cleanLabel(p.followup_task_title || parsed.fuTitle || '');
    if (!fuId && fuTitle) fuId = Number(findTaskByTitle(fuTitle)?.id || 0);
    if (fuId > 0 && !fuTitle) fuTitle = cleanLabel(byId.get(fuId)?.title || byId.get(fuId)?.session_title || 'Previous task');
    const fuHtml = isCross ? (fuId > 0 ? `<button type="button" class="v5-tl-fu-btn" data-v5-task="${fuId}" title="${esc(`Open ${fuTitle}`)}">${FU_IC}<span>Follow up on ${esc(fuTitle)}</span><span class="v5-chev">${CHEV_R}</span></button>` : (fuTitle ? `<div class="v5-tl-fu-btn is-static">${FU_IC}<span>Follow up on ${esc(fuTitle)}</span></div>` : '')) : '';
    const bodyHtml = isCross ? (parsed.body ? `<div class="v5-tl-body">${esc(parsed.body)}</div>` : '') : renderTimelineOwnerBodyHtml(p.text || '', parsed, { fuId, fuTitle, esc });
    const attsHtml = isCross ? renderAttachmentsHtml(parsed.atts, esc) : '';
    const pTasks = Array.isArray(p.tasks) ? p.tasks : [];
    const tasksHtml = pTasks.length ? `<div class="v5-tl-tasks">${pTasks.map(pt => {
      const live = byId.get(Number(pt.id)) || pt, merged = { ...pt, ...live, active_subagent_id: pt.active_subagent_id || '', active_subagent_name: pt.active_subagent_name || '' }, isDone = isTaskDone(merged), isUnread = isDone ? (live.reviewed_at !== undefined ? isTaskUnreadDone(live) : Boolean(pt.unread)) : false, isRead = isDone && !isUnread;
      const ptSubKey = String(pt.active_subagent_id || '').trim(), canClaimSub = Boolean(ptSubKey && !isDone && !claimedTimelineSubs.has(ptSubKey) && (!(subagents || []).length || subagents.some(s => String(s?.id || '') === ptSubKey && isSubWorking(s)))); if (canClaimSub) claimedTimelineSubs.add(ptSubKey);
      const hasSubWork = canClaimSub || isTaskInProgress(merged, ctx), lead = hasSubWork ? statusIconHtml('running') : (isDone ? statusIconHtml(isUnread ? 'unreadDone' : 'readDone') : taskStatusIconHtml(merged, ctx));
      const rightMeta = merged.status === 'needs' ? `<span class="v5-exc${isNeedsError(merged) ? ' alert' : ''}">${isNeedsError(merged) ? 'Attention' : 'Waiting'}</span>` : (hasSubWork ? `<span class="v5-tl-run-lbl">${esc(pt.active_subagent_name ? `Running: ${cleanLabel(pt.active_subagent_name)}` : 'Running')}</span>` : (merged.status === 'waiting_on' ? `<span class="v5-meta">${esc(waitingBlockerLabel(merged, ctx))}</span>` : ((merged.status === 'open' || merged.status === 'queued') ? (formatTaskDurationCompact(merged, now, ctx) ? `<span class="v5-meta v5-dur" data-v5-duration="1">${esc(formatTaskDurationCompact(merged, now, ctx))}</span>` : '<span class="v5-meta">Queued</span>') : `<span class="v5-meta">${esc(ago(now, merged.updated || pt.updated))}</span>`)));
      const readBtn = isDone ? `<button type="button" class="v5-row-read-btn" data-v5-toggle-read="${merged.id}" data-v5-task-unread="${isUnread ? '1' : '0'}" title="${isUnread ? 'Mark as read' : 'Mark as unread'}" aria-label="${isUnread ? 'Mark task as read' : 'Mark task as unread'}">${isUnread ? 'Mark read' : 'Mark unread'}</button>` : '';
      const moreBtn = isDone ? `<button type="button" class="v5-row-more-btn" data-v5-task-menu="${merged.id}" data-v5-task-unread="${isUnread ? '1' : '0'}" title="More actions" aria-label="Task actions">•••</button>` : '';
      return `<div class="v5-srow v5-tl-trow${isRead ? ' is-read' : ''}" data-v5-task-row="${merged.id}" data-v5-task-done="${isDone ? '1' : '0'}" data-v5-task-unread="${isUnread ? '1' : '0'}"><button type="button" class="v5-srow-hit${isRead ? ' is-read' : ''}" data-v5-task="${merged.id}" title="${esc(merged.title || 'Task')}">${lead}<span class="v5-trunc">${esc(cleanLabel(merged.title || 'Task'))}</span></button><span class="v5-row-end"><span class="v5-row-rest-meta">${rightMeta}</span>${isDone ? `<span class="v5-row-hover-acts">${readBtn}${moreBtn}</span>` : ''}</span></div>`;
    }).join('')}</div>` : '';
    const ts = p.trace_summary || {}, stepsN = Number(ts.steps || 0), subsN = Number(ts.subagents || 0), thinkN = Number(ts.thinking || 0), thinkDurMs = Math.max(0, Number(ts.thinking_duration_ms || 0));
    const anyRun = pTasks.some(pt => Boolean(pt.active_subagent_id) || isTaskInProgress(byId.get(Number(pt.id)) || pt, ctx));
    let traceHtml = '';
    if (Boolean(ts.has_trace || stepsN > 0 || subsN > 0 || thinkN > 0 || thinkDurMs > 0 || anyRun)) {
      const isOpen = Boolean(expandedTraces?.has?.(pid)), parts = [];
      if (stepsN > 0) parts.push(`${stepsN} ${stepsN === 1 ? 'step' : 'steps'}`);
      if (subsN > 0) parts.push(`${subsN} ${subsN === 1 ? 'subagent' : 'subagents'}${anyRun ? ' running' : ''}`);
      if (thinkDurMs > 0) parts.push(formatThoughtSummary(thinkDurMs));
      else if (thinkN > 0 && !parts.length) parts.push(`${thinkN} thinking`);
      const lbl = `${anyRun ? 'Live trace' : 'Trace'}${parts.length ? ` (${parts.join(', ')})` : ''}`;
      let bodyHtml = '';
      if (isOpen) {
        const rec = traceCache?.get?.(pid);
        if (!rec || rec.loading) bodyHtml = '<div class="v5-tl-trace-body"><span class="v5-meta">Loading trace…</span></div>';
        else {
          const td = rec.data || { thinking: [], steps: [], subagents: [] }, stepSummary = td.steps.length ? summarizeStepGroup(td.steps) : '';
          const thinkHtml = td.thinking.map((th, i) => `<details class="v5-tl-think v5-thought-block" data-v5-think-item="${esc(`${pid}:${th.id || i}`)}"><summary class="v5-tl-think-btn v5-thought-summary">${CHEV_R}<span>${esc(formatThoughtSummary(th.durationMs || (td.thinking.length === 1 ? thinkDurMs : 0), th.live))}</span></summary><div class="v5-tl-think-body v5-thought-body">${esc(th.text)}</div></details>`).join('');
          const stepsHtml = td.steps.length ? `<div class="v5-tl-steps">${stepSummary ? `<div class="v5-tl-steps-hd"><span class="v5-meta">${esc(stepSummary)}</span></div>` : ''}${td.steps.map(st => {
            const isRun = /^(working|running|in_?progress)$/.test(st.status), sk = `${pid}:${st.id}`, hasExtra = Boolean(st.output || st.detail), sOpen = Boolean(expandedSteps?.has?.(sk));
            const icon = isRun ? statusIconHtml('running') : (st.status === 'error' ? statusIconHtml('error') : `<span class="v5-tl-step-ok">${CHECK_IC}</span>`), stat = `${st.added > 0 ? `<span class="v5-diff-stat-add">+${st.added}</span>` : ''}${st.removed > 0 ? `<span class="v5-diff-stat-del">-${st.removed}</span>` : ''}`;
            const right = `${stat}${isRun ? '<span class="v5-tl-run-lbl">running</span>' : (st.durationMs > 0 ? `<span class="v5-meta">${esc(fmtMs(st.durationMs))}</span>` : '')}`, cleanDisp = st.filePath ? parseFileLineTarget(st.filePath).path : '', isEditStep = Boolean(st.filePath && (EDIT_VERB_RE.test(st.verb || '') || st.diff));
            const diffAttrs = isEditStep ? ` data-v5-open-diff="${esc(st.filePath)}"${st.diff ? ` data-v5-diff-step="${esc(sk)}"` : ''}` : '';
            const mainCell = st.filePath ? `<button type="button" class="v5-tl-step-file" data-v5-open-file="${esc(st.filePath)}"${diffAttrs} title="${esc(isEditStep ? `View diff for ${st.filePath}` : `Open ${st.filePath}`)}"><span class="v5-tl-step-verb">${esc(st.verb || 'file')}</span>${fileTypeIconSvg(cleanDisp || st.filePath)}<code class="v5-tl-step-cmd">${esc(st.filePath)}</code></button>` : `<code class="v5-tl-step-cmd" title="${esc(st.label)}">${esc(st.label)}</code>`;
            return `<div class="v5-tl-step"><div class="v5-tl-step-row">${icon}${mainCell}<span class="v5-acts" style="flex:none;flex-wrap:nowrap">${hasExtra ? `<button type="button" class="v5-ghost-link" data-v5-step-toggle="${esc(sk)}" aria-expanded="${sOpen}">${sOpen ? 'Hide' : 'Output'}</button>` : ''}${right}</span></div>${hasExtra && sOpen ? `<pre class="v5-tl-step-out">${renderAnsiAndFileLinksHtml(st.output || st.detail, esc, { project: projectSlug })}</pre>` : ''}</div>`;
          }).join('')}</div>` : '';
          const subsHtml = td.subagents.length ? `<div class="v5-tl-subs">${td.subagents.map(s => { const isW = isSubWorking(s), isE = isSubError(s), isO = isSubOwnerWaiting(s), lead = statusIconHtml(isW ? 'running' : (isE ? 'error' : (isO ? 'waiting' : 'readDone'))), stTxt = isW ? 'Running' : (subNeedsLabel(s) || 'Done'), sid = s.id || (s.task_id > 0 ? `task-${s.task_id}` : ''); return sid ? `<button type="button" class="v5-tl-sub-row v5-tl-sub-hit" data-v5-open-sub="${esc(sid)}" title="${esc(s.name)}">${lead}<span class="v5-tl-sub-name">${esc(s.name)}</span><span class="v5-meta">${esc(stTxt)}</span><span class="v5-chev">${CHEV_R}</span></button>` : `<div class="v5-tl-sub-row">${lead}<span class="v5-tl-sub-name" title="${esc(s.name)}">${esc(s.name)}</span><span class="v5-meta">${esc(stTxt)}</span></div>`; }).join('')}</div>` : '';
          bodyHtml = `<div class="v5-tl-trace-body">${thinkHtml}${stepsHtml}${subsHtml}${(!thinkHtml && !stepsHtml && !subsHtml) ? '<span class="v5-meta">No trace entries recorded yet.</span>' : ''}</div>`;
        }
      }
      traceHtml = `<div class="v5-tl-trace"><button type="button" class="v5-tl-trace-btn${isOpen ? ' is-open' : ''}" data-v5-trace-toggle="${esc(pid)}" aria-expanded="${isOpen}">${isOpen ? CHEV_D : CHEV_R}<span>${esc(lbl)}</span></button>${bodyHtml}</div>`;
    }
    const replies = Array.isArray(p.replies) ? p.replies.filter(r => r && (String(r.text || '').trim() || (Array.isArray(r.attachments) && r.attachments.length))) : [];
    const repliesHtml = replies.length ? `<div class="v5-tl-replies">${replies.map((r, ri) => {
      const rid = String(r.id || `${pid}:r${ri}`), rp = parsePromptContent(r.text || '', r.attachments || []), isLong = Boolean(rp.body && (rp.body.length > 220 || rp.body.split('\n').length > 3)), isExp = Boolean(expandedReplies?.has?.(rid));
      const rBody = rp.body ? `<div class="v5-tl-reply-body${renderMd ? ' md-rich' : ''}${isLong && !isExp ? ' is-clamped' : ''}">${renderMd ? renderMd(rp.body, esc, { project: projectSlug }) : esc(rp.body)}</div>` : '';
      return `<div class="v5-tl-reply" data-v5-reply-id="${esc(rid)}"><div class="v5-tl-reply-head"><span class="v5-tl-reply-who">Lead</span><span class="v5-meta">${esc(ago(now, r.at, ' ago'))}</span></div>${rBody}${isLong ? `<button type="button" class="v5-ghost-link v5-tl-reply-more" data-v5-reply-toggle="${esc(rid)}" aria-expanded="${isExp}">${isExp ? 'Show less' : 'Show more'}</button>` : ''}${renderAttachmentsHtml(rp.atts, esc)}</div>`;
    }).join('')}</div>` : '';
    return `<article class="v5-tl-group${isCross ? ' is-cross' : ''}${p._optimistic ? ' is-optimistic' : ''}" data-v5-prompt-id="${esc(pid)}">${headHtml}${fuHtml}${bodyHtml}${attsHtml}${tasksHtml}${traceHtml}${repliesHtml}</article>`;
  }).join('');
  return `<div class="v5-tl-list">${loadMoreHtml}${groupsHtml}</div>`;
}
