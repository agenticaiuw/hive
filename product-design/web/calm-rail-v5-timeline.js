// Prompt-centric Hive v2 chronological timeline renderer, synthesizer, and lazy trace normalizer.
import { isNeedsError } from './chat.js';
import { cleanLabel, filterVisibleSessionTasks, isTaskDone, isTaskUnreadDone, isTaskInProgress, activeBackingSubagent, waitingBlockerLabel, taskStatusIconHtml, formatTaskDurationCompact, statusIconHtml, isSubWorking, isSubError, isSubOwnerWaiting, subNeedsLabel, fileTypeIconSvg } from './calm-rail-v5-model.js';
import { renderAnsiAndFileLinksHtml, summarizeStepGroup, formatThoughtSummary, parseFileLineTarget } from './trace-craft.js';

const ico = (b, sz = 13, sw = 1.8) => `<svg width="${sz}" height="${sz}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const CHEV_R = ico('<polyline points="9 18 15 12 9 6"/>'), CHEV_D = ico('<polyline points="6 9 12 15 18 9"/>');
const MAIL_IC = ico('<rect x="2" y="4" width="20" height="16" rx="2"/><polyline points="22 6 12 13 2 6"/>', 13, 1.7), CHECK_IC = ico('<polyline points="20 6 9 17 4 12"/>', 12, 2.2);
const ago = (now, at, suf = '') => { const ts = Number(at || 0); if (!ts) return ''; const m = Math.max(0, (now - ts) / 60000); return m < 1 ? 'now' : m < 60 ? `${m | 0}m${suf}` : m < 1440 ? `${m / 60 | 0}h${suf}` : `${m / 1440 | 0}d${suf}`; };
const fmtMs = ms => { const n = Number(ms || 0); return !(n > 0) ? '' : (n < 1000 ? `${Math.round(n)}ms` : `${(n / 1000).toFixed(1).replace(/\.0$/, '')}s`); };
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

function normalizeStep(raw, idx) {
  if (typeof raw === 'string') return { id: `s-${idx}`, label: raw.trim(), kind: 'tool', status: 'done', filePath: '', verb: '', added: 0, removed: 0, durationMs: 0, output: '', detail: '' };
  if (!raw || typeof raw !== 'object') return null;
  let parsed = null; if (typeof raw.text === 'string' && raw.text.trim().startsWith('{')) { try { parsed = JSON.parse(raw.text); } catch {} }
  const src = parsed && typeof parsed === 'object' ? { ...raw, ...parsed } : raw, args = src.arguments && typeof src.arguments === 'object' ? src.arguments : (src.args && typeof src.args === 'object' ? src.args : null);
  let cmd = String(src.command || args?.command || args?.CommandLine || '').trim(), output = String(src.output || '').trim();
  if (!cmd && src.who === 'command' && typeof src.text === 'string') { const lines = src.text.replace(/\r\n/g, '\n').split('\n'); cmd = lines[0].trim(); if (!output && lines.length > 1) output = lines.slice(1).join('\n').trim(); }
  const tool = String(src.tool || src.name || src.kind || '').trim(), fi = extractStepFileInfo({ ...src, arguments: args });
  const chAdd = Array.isArray(src.changes) ? src.changes.reduce((n, c) => n + Math.max(0, Number(c?.added || 0)), 0) : 0, chRem = Array.isArray(src.changes) ? src.changes.reduce((n, c) => n + Math.max(0, Number(c?.removed || 0)), 0) : 0;
  const ln = Number(src.line || args?.line || args?.StartLine || 0), openTarget = fi.filePath && ln > 0 && !/#L\d+|:\d+$/.test(fi.filePath) ? `${fi.filePath}#L${ln}` : fi.filePath;
  const label = String(src.label || (cmd ? `exec ${cmd}` : (fi.filePath ? `${fi.verb} ${fi.filePath}` : (tool && args ? `${tool} ${JSON.stringify(args)}` : (src.text || tool || 'Step'))))).trim();
  if (!label || /^(?:end_turn|__end__|ui|set_view_state)$/i.test(tool)) return null;
  return { id: String(src.id || `s-${idx}`), label, kind: cmd ? 'cmd' : (fi.filePath ? 'file' : (tool || 'tool')), status: String(src.status || (src.who === 'error' ? 'error' : (src.running ? 'working' : 'done'))).toLowerCase(), filePath: openTarget, verb: fi.verb, added: Math.max(0, Number(src.added || 0)) || chAdd, removed: Math.max(0, Number(src.removed || 0)) || chRem, durationMs: Math.max(0, Number(src.duration_ms || src.durationMs || 0)), output, detail: String(src.detail || '').trim() };
}

export function normalizePromptTrace(raw = {}) {
  const thinking = [], steps = [], subagents = [];
  const pushThink = (it, i) => { const text = typeof it === 'string' ? it.trim() : String(it?.text || it?.content || it?.body || '').trim(); if (text) thinking.push({ id: String(it?.id || `th-${i}`), text, at: Number(it?.at || 0), durationMs: Math.max(0, Number(it?.duration_ms ?? it?.durationMs ?? 0)), live: Boolean(it?.live) }); };
  if (Array.isArray(raw?.thinking)) raw.thinking.forEach(pushThink); else if (typeof raw?.thinking === 'string' && raw.thinking.trim()) pushThink(raw.thinking, 0);
  (Array.isArray(raw?.steps) ? raw.steps : (Array.isArray(raw?.log) ? raw.log : [])).forEach((s, i) => { if (s && ['thinking', 'thought'].includes(s.who || s.kind)) return pushThink(s, thinking.length); const norm = normalizeStep(s, i); if (norm) steps.push(norm); });
  for (const s of (Array.isArray(raw?.subagents) ? raw.subagents : [])) if (s && typeof s === 'object') subagents.push({ id: String(s.id || (Number(s.task_id) > 0 ? `task-${s.task_id}` : '')), task_id: Number(s.task_id || 0), name: cleanLabel(s.name || s.title || s.prompt || 'Subagent') || 'Subagent', status: String(s.status || 'done'), model: String(s.model || '').trim(), effort: String(s.effort || '').trim(), activity: String(s.activity || s.summary || '').trim(), updated: Number(s.updated || 0) });
  return { thinking, steps, subagents };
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
    const subCnt = Math.max(new Set(mapped.map(x => x.active_subagent_id).filter(Boolean)).size, prompts.length === groups.size - 1 ? (subagents || []).length : 0);
    const stepCnt = logs ? logs.filter(l => l && ordered.some(x => Number(l.task_id) === Number(x.id)) && ['tool-item', 'tool', 'command', 'files'].includes(l.who)).length : 0;
    prompts.push({ id: `syn:${key}`, at, text, who: 'owner', sender_name: '', sender_project: '', sender_task_id: 0, attachments: [], tasks: mapped, trace_summary: { steps: stepCnt, subagents: subCnt, thinking: 0, has_trace: stepCnt > 0 || subCnt > 0 }, _synthesized: true });
  }
  return prompts.sort((a, b) => (Number(a.at || 0) - Number(b.at || 0)));
}

export const normalizeTimelineData = (raw, fallbackTasks = [], fallbackSubs = [], fallbackLogs = [], ctx = null) =>
  (raw && Array.isArray(raw.prompts) && raw.prompts.length > 0) ? { hasMore: Boolean(raw.has_more), nextBeforeAt: Number(raw.next_before_at || 0), prompts: raw.prompts, synthesized: false } : { hasMore: false, nextBeforeAt: 0, prompts: synthesizePromptTimeline(fallbackTasks, fallbackSubs, fallbackLogs, ctx), synthesized: true };

export function renderPromptTimelineHtml({ timeline = null, tasks = [], allTasks = [], subagents = [], projects = [], fallbackLogs = [], projectSlug = '', expandedTraces = null, expandedSteps = null, traceCache = null, loading = false, loadingOlder = false, now = Date.now(), esc }) {
  const ctx = { allTasks: allTasks.length ? allTasks : tasks, subagents, projects }, data = normalizeTimelineData(timeline, tasks, subagents, fallbackLogs, ctx);
  if (loading && !data.prompts.length) return '<div class="v5-flat-empty"><span class="v5-muted">Loading prompts…</span></div>';
  if (!data.prompts.length) return '<div class="v5-flat-empty"><span class="v5-muted">No prompts in this session yet.</span></div>';
  const byId = new Map((allTasks.length ? allTasks : tasks).filter(Boolean).map(t => [Number(t.id), t]));
  const loadMoreHtml = data.hasMore ? `<div class="v5-load-older-wrap"><button type="button" class="v5-qbtn" data-v5-tl-more="1"${loadingOlder ? ' disabled' : ''}>${loadingOlder ? 'Loading earlier prompts…' : 'Load earlier prompts'}</button></div>` : '';
  const groupsHtml = data.prompts.map(p => {
    const pid = String(p.id || ''), isCross = Boolean((p.who && p.who !== 'owner') || p.sender_name || p.sender_project || Number(p.sender_task_id || 0) > 0), senderAttrs = `data-v5-tl-sender-proj="${esc(p.sender_project || '')}" data-v5-tl-sender-task="${Number(p.sender_task_id || 0)}"`;
    const headHtml = isCross ? `<div class="v5-tl-head is-cross"><span class="v5-tl-sender-wrap">${MAIL_IC}<span>Message from</span><button type="button" class="v5-tl-sender-btn" ${senderAttrs}>${esc(cleanLabel(p.sender_name || p.sender_project || 'Agent'))}</button></span><span class="v5-acts" style="flex:none"><span class="v5-meta">${esc(ago(now, p.at))}</span><button type="button" class="v5-qbtn v5-sub-ibtn" ${senderAttrs}>Open agent ${CHEV_R}</button></span></div>` : `<div class="v5-tl-head"><span class="v5-tl-who">You</span><span class="v5-meta">${esc(ago(now, p.at, ' ago'))}</span></div>`;
    const attsHtml = Array.isArray(p.attachments) && p.attachments.length ? `<div class="v5-tl-atts">${p.attachments.map(a => { const ap = typeof a === 'string' ? a : String(a?.path || a?.url || ''), nm = typeof a === 'string' ? (ap.split(/[\\/]/).pop() || ap) : (a?.name || ap.split(/[\\/]/).pop() || 'Attachment'); return ap ? `<button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-open-file="${esc(ap)}" title="${esc(ap)}">${fileTypeIconSvg(ap)}<span>${esc(nm)}</span></button>` : ''; }).join('')}</div>` : '';
    const pTasks = Array.isArray(p.tasks) ? p.tasks : [];
    const tasksHtml = pTasks.length ? `<div class="v5-tl-tasks">${pTasks.map(pt => {
      const live = byId.get(Number(pt.id)) || pt, merged = { ...pt, ...live, active_subagent_id: pt.active_subagent_id || '', active_subagent_name: pt.active_subagent_name || '' };
      const isDone = isTaskDone(merged), isUnread = isDone ? (live.reviewed_at !== undefined ? isTaskUnreadDone(live) : Boolean(pt.unread)) : false, isRead = isDone && !isUnread;
      const hasSubWork = Boolean(pt.active_subagent_id) || isTaskInProgress(merged, ctx), lead = hasSubWork ? statusIconHtml('running') : (isDone ? statusIconHtml(isUnread ? 'unreadDone' : 'readDone') : taskStatusIconHtml(merged, ctx));
      const dur = formatTaskDurationCompact(merged, now, ctx), durHtml = dur ? `<span class="v5-meta v5-dur" data-v5-duration="1">${esc(dur)}</span>` : '';
      const rightMeta = merged.status === 'needs' ? `${durHtml}<span class="v5-exc${isNeedsError(merged) ? ' alert' : ''}">${isNeedsError(merged) ? 'Attention' : 'Waiting'}</span>` : (hasSubWork ? `${durHtml}<span class="v5-tl-run-lbl">${esc(pt.active_subagent_name ? `Running: ${cleanLabel(pt.active_subagent_name)}` : 'Running')}</span>` : (merged.status === 'waiting_on' ? `${durHtml}<span class="v5-meta">${esc(waitingBlockerLabel(merged, ctx))}</span>` : ((merged.status === 'open' || merged.status === 'queued') ? `${durHtml}<span class="v5-meta">Queued</span>` : `${durHtml}<span class="v5-meta">${esc(ago(now, merged.updated || pt.updated))}</span>`)));
      const moreBtn = isDone ? `<button type="button" class="v5-row-more-btn" data-v5-task-menu="${merged.id}" data-v5-task-unread="${isUnread ? '1' : '0'}" title="More actions" aria-label="Task actions">•••</button>` : '';
      return `<div class="v5-srow v5-tl-trow${isRead ? ' is-read' : ''}" data-v5-task-row="${merged.id}" data-v5-task-done="${isDone ? '1' : '0'}" data-v5-task-unread="${isUnread ? '1' : '0'}"><button type="button" class="v5-srow-hit${isRead ? ' is-read' : ''}" data-v5-task="${merged.id}" title="${esc(merged.title || 'Task')}">${lead}<span class="v5-trunc">${esc(cleanLabel(merged.title || 'Task'))}</span></button><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${moreBtn}${rightMeta}<span class="v5-chev">${CHEV_R}</span></span></div>`;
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
            const right = `${stat}${isRun ? '<span class="v5-tl-run-lbl">running</span>' : (st.durationMs > 0 ? `<span class="v5-meta">${esc(fmtMs(st.durationMs))}</span>` : '')}`, cleanDisp = st.filePath ? parseFileLineTarget(st.filePath).path : '';
            const mainCell = st.filePath ? `<button type="button" class="v5-tl-step-file" data-v5-open-file="${esc(st.filePath)}" title="${esc(`Open ${st.filePath}`)}">${fileTypeIconSvg(cleanDisp || st.filePath)}<span class="v5-tl-step-verb">${esc(st.verb || 'file')}</span><code class="v5-tl-step-cmd">${esc(st.filePath)}</code></button>` : `<code class="v5-tl-step-cmd" title="${esc(st.label)}">${esc(st.label)}</code>`;
            return `<div class="v5-tl-step"><div class="v5-tl-step-row">${icon}${mainCell}<span class="v5-acts" style="flex:none;flex-wrap:nowrap">${hasExtra ? `<button type="button" class="v5-ghost-link" data-v5-step-toggle="${esc(sk)}" aria-expanded="${sOpen}">${sOpen ? 'Hide' : 'Output'}</button>` : ''}${right}</span></div>${hasExtra && sOpen ? `<pre class="v5-tl-step-out">${renderAnsiAndFileLinksHtml(st.output || st.detail, esc, { project: projectSlug })}</pre>` : ''}</div>`;
          }).join('')}</div>` : '';
          const subsHtml = td.subagents.length ? `<div class="v5-tl-subs">${td.subagents.map(s => { const isW = isSubWorking(s), isE = isSubError(s), isO = isSubOwnerWaiting(s), lead = statusIconHtml(isW ? 'running' : (isE ? 'error' : (isO ? 'waiting' : 'readDone'))), meta = [s.model, s.effort].filter(Boolean).join(', ') || (isW ? 'Running' : (subNeedsLabel(s) || 'Done')), sid = s.id || (s.task_id > 0 ? `task-${s.task_id}` : ''); return `<div class="v5-tl-sub-row">${lead}<div class="v5-tl-sub-info"><span class="v5-tl-sub-name" title="${esc(s.name)}">${esc(s.name)}</span><span class="v5-meta">${esc(meta)}</span></div>${sid ? `<button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-open-sub="${esc(sid)}">Inspect</button>` : ''}</div>`; }).join('')}</div>` : '';
          bodyHtml = `<div class="v5-tl-trace-body">${thinkHtml}${stepsHtml}${subsHtml}${(!thinkHtml && !stepsHtml && !subsHtml) ? '<span class="v5-meta">No trace entries recorded yet.</span>' : ''}</div>`;
        }
      }
      traceHtml = `<div class="v5-tl-trace"><button type="button" class="v5-tl-trace-btn${isOpen ? ' is-open' : ''}" data-v5-trace-toggle="${esc(pid)}" aria-expanded="${isOpen}">${isOpen ? CHEV_D : CHEV_R}<span>${esc(lbl)}</span></button>${bodyHtml}</div>`;
    }
    return `<article class="v5-tl-group${isCross ? ' is-cross' : ''}" data-v5-prompt-id="${esc(pid)}">${headHtml}<div class="v5-tl-body">${esc(p.text || '')}</div>${attsHtml}${tasksHtml}${traceHtml}</article>`;
  }).join('');
  return `<div class="v5-tl-list">${loadMoreHtml}${groupsHtml}</div>`;
}
