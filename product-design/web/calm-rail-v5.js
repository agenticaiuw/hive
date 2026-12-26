// Hive unified shell (Project -> Agent Session -> Task) + Structured Multi-Field Review.
import { isNeedsError, isPanelTaskUnread, reconcileLogDelivery, MAX_ATTACHMENT } from './chat.js';

const ico = (b, sz = 0, sw = 1.6) => `<svg${sz ? ` width="${sz}" height="${sz}"` : ''} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const CHEV = ico('<polyline points="9 18 15 12 9 6"/>', 14, 1.8), CHECK = ico('<polyline points="20 6 9 17 4 12"/>', 11, 2.5);
const IC = {
  home: ico('<path d="M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5.5v-6.5h-5V21H4a1 1 0 0 1-1-1z"/>'),
  addons: ico('<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>'),
  coach: ico('<rect x="3" y="4" width="18" height="17" rx="2"/><line x1="3" y1="9" x2="21" y2="9"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="16" y1="2" x2="16" y2="6"/>'),
  gear: ico('<circle cx="12" cy="12" r="3"/><path d="M12 2v3m0 14v3M4.9 4.9l2.1 2.1m10 10 2.1 2.1M2 12h3m14 0h3M4.9 19.1 7 17m10-10 2.1-2.1"/>'),
  send: ico('<line x1="12" y1="19" x2="12" y2="5"/><polyline points="5 12 12 5 19 12"/>', 14, 1.9),
};

export const cleanLabel = s => String(s ?? '').replace(/\s*\[(?:R|M)\d+\]/g, '').replace(/\s*\([0-9a-f]{7,10}\)/g, '').replace(/\s*#\d{3,5}\b/g, '').replace(/\s*[·|¶§]\s*/g, ' — ').replace(/\s+/g, ' ').trim();
export const prettySlug = s => !s ? 'General' : String(s).replace(/[-_]+/g, ' ').replace(/\b\w/g, c => c.toUpperCase());
export const sessionTransferMeta = t => !(Number(t?.id) > 0) ? null : (() => { const ext = t.agent_role === 'external' || t.mode === 'external'; return { id: +t.id, agentId: +t.agent_id || 0, isExternal: ext, target: ext ? 'hive' : 'external', label: ext ? 'Transfer to Hive' : 'Resume in External Harness' }; })();
const parseBool = (v, fb = false) => typeof v === 'boolean' ? v : (v == null || v === '' ? fb : /^(true|yes|on|1)$/i.test(String(v).trim()));

export const hasStructuredReviewFields = c => Boolean(c && Array.isArray(c.fields) && c.fields.length > 0);
export function normalizeReviewField(raw, idx = 0) {
  const kr = String(raw?.kind || raw?.type || 'text').toLowerCase(), kind = ['choice', 'multi', 'text', 'textarea', 'toggle', 'confirm'].includes(kr) ? kr : 'text', id = String(raw?.id || `field_${idx + 1}`).trim() || `field_${idx + 1}`, label = String(raw?.label || raw?.title || id).trim();
  const options = Array.isArray(raw?.options) ? raw.options.map(o => typeof o === 'string' ? { value: o, label: o, detail: '', recommended: false } : { value: String(o?.value ?? o?.label ?? ''), label: String(o?.label ?? o?.value ?? ''), detail: String(o?.detail || ''), recommended: Boolean(o?.recommended) }).filter(o => o.label) : [];
  let def = raw?.default;
  if (kind === 'choice') { const m = def != null && def !== '' ? options.find(o => o.value === String(def) || o.label === String(def)) : null; def = m ? m.value : (options.find(o => o.recommended)?.value ?? options[0]?.value ?? String(def ?? '')); }
  else if (kind === 'multi') { const a = Array.isArray(def) ? def.map(String) : String(def || '').split(',').map(x => x.trim()).filter(Boolean); def = a.length ? a : options.filter(o => o.recommended).map(o => o.value); }
  else def = kind === 'toggle' ? parseBool(def, false) : kind === 'confirm' ? parseBool(def, true) : (def != null ? String(def) : '');
  return { id, label, kind, options, default: def, placeholder: String(raw?.placeholder || ''), hint: String(raw?.hint || ''), required: Boolean(raw?.required), multiline: kind === 'textarea' || Boolean(raw?.multiline) || (kind === 'text' && (String(def).length > 120 || String(def).includes('\n'))), mono: Boolean(raw?.mono), url: /^https?:\/\//i.test(String(raw?.url || '')) ? String(raw.url) : '', urlLabel: String(raw?.url_label || raw?.urlLabel || 'Open link') };
}
const resolveFields = (fields, vals = {}) => (fields || []).map((r, i) => { const f = normalizeReviewField(r, i), raw = vals[f.id] !== undefined ? vals[f.id] : f.default; return { f, val: (f.kind === 'toggle' || f.kind === 'confirm') ? parseBool(raw, Boolean(f.default)) : f.kind === 'multi' ? (Array.isArray(raw) ? [...raw] : []) : String(raw ?? '') }; });
export const defaultStructuredAnswers = fields => Object.fromEntries(resolveFields(fields).map(({ f }) => [f.id, Array.isArray(f.default) ? [...f.default] : f.default]));
export const isStructuredReviewModified = (fields, vals = {}) => resolveFields(fields, vals).some(({ f, val }) => f.kind === 'multi' ? JSON.stringify(val) !== JSON.stringify(f.default) : val !== f.default);
export function validateStructuredReview(fields, vals = {}) { const missing = resolveFields(fields, vals).filter(({ f, val }) => f.required && ((f.kind === 'confirm' && !val) || (f.kind === 'multi' && !val.length) || ((f.kind === 'text' || f.kind === 'textarea' || f.kind === 'choice') && !val.trim()))).map(({ f }) => ({ id: f.id, label: f.label })); return { valid: !missing.length, missing }; }
export const formatStructuredReviewSummary = (fields, vals = {}) => resolveFields(fields, vals).map(({ f, val }) => `- ${f.label}: ${f.kind === 'toggle' ? (val ? 'Yes' : 'No') : f.kind === 'confirm' ? (val ? 'Confirmed' : 'Not confirmed') : f.kind === 'multi' ? val.join(', ') : f.kind === 'choice' ? ((f.options.find(o => o.value === val || o.label === val)?.label) || val) : (val.trim() || '(blank)')}`).join('\n');
export function buildStructuredReviewPayload(fields, vals = {}) { const answers = Object.fromEntries(resolveFields(fields, vals).map(({ f, val }) => [f.id, val])); return { answers, answer: formatStructuredReviewSummary(fields, answers) }; }

const srDrafts = new Map(), srSubmitted = new Map(), srErrShown = new Set(), srBusy = new Set(), srKey = (tid, cid) => `${+tid || 0}:${cid || ''}`;
export const getStructuredDraft = (tid, clarify) => ({ ...defaultStructuredAnswers(clarify?.fields || []), ...(srDrafts.get(srKey(tid, clarify?.id)) || {}) });
export function structuredReviewHtml({ task, clarify, values = null, submitted = null, submitting = false, showValidation = false, esc }) {
  if (!hasStructuredReviewFields(clarify)) return '';
  const tid = +(task?.id || clarify?.task_id || 0), cid = String(clarify?.id || ''), key = srKey(tid, cid), cur = values || getStructuredDraft(tid, clarify), subTxt = submitted ?? srSubmitted.get(key) ?? null, busy = submitting || srBusy.has(key), showErr = showValidation || srErrShown.has(key);
  if (subTxt) return `<section id="structured-review" class="sr-card" data-task-id="${tid}" data-clarify-id="${esc(cid)}" aria-label="Submitted review"><div class="v5-pad v5-col" style="gap:8px"><div style="display:flex;align-items:center;gap:8px;font-weight:500;color:var(--good)">${CHECK}<span>Response sent</span></div><div class="v5-muted" style="white-space:pre-wrap">${esc(subTxt)}</div></div></section>`;
  const entries = resolveFields(clarify.fields, cur), { valid, missing } = validateStructuredReview(clarify.fields, cur), missIds = new Set(missing.map(m => m.id)), mod = isStructuredReviewModified(clarify.fields, cur), q = String(clarify.question || task?.need || 'Review details before proceeding').trim(), why = String(clarify.why || '').trim(), safe = v => JSON.stringify(v).replace(/"/g, '&quot;'), tip = h => h ? ` title="${esc(h)}"` : '';
  const rows = entries.map(({ f, val }) => {
    const err = showErr && missIds.has(f.id) ? '<div class="sr-error">Required before sending.</div>' : '';
    if (f.kind === 'choice' || f.kind === 'multi') { const sel = f.kind === 'multi' ? new Set(val) : null; return `<div class="sr-field" data-sr-field="${esc(f.id)}"><span class="v5-meta"${tip(f.hint)}>${esc(f.label)}</span><div class="sr-choices" role="${f.kind === 'multi' ? 'group' : 'radiogroup'}" aria-label="${esc(f.label)}">${f.options.map(o => `<button type="button" class="sr-opt" data-sr-choice="${esc(f.id)}" aria-pressed="${f.kind === 'multi' ? (sel.has(o.value) || sel.has(o.label)) : (val === o.value || val === o.label)}"${tip(o.detail || f.hint)} onclick="window.${f.kind === 'multi' ? '__hiveSrMulti' : '__hiveSrSet'}?.(${tid},${safe(cid)},${safe(f.id)},${safe(o.value)})">${esc(o.label)}</button>`).join('')}</div>${err}</div>`; }
    if (f.kind === 'toggle' || f.kind === 'confirm') { const tg = f.kind === 'toggle'; return `<div class="sr-field" data-sr-field="${esc(f.id)}"><button type="button" class="${tg ? 'sr-trow' : 'sr-crow'}" role="${tg ? 'switch' : 'checkbox'}" aria-checked="${val}"${tip(f.hint)} onclick="window.__hiveSrSet?.(${tid},${safe(cid)},${safe(f.id)},${!val})">${tg ? `<span>${esc(f.label)}</span><span class="sr-sw" aria-hidden="true"></span>` : `<span class="sr-cbox" aria-hidden="true">${CHECK}</span><span>${esc(f.label)}</span>`}</button>${err}</div>`; }
    const fid = `sr-inp-${tid}-${f.id.replace(/[^a-zA-Z0-9_-]/g, '_')}`, ph = f.placeholder || f.hint || '', ext = f.url ? `<a class="v5-link" href="${esc(f.url)}" target="_blank" rel="noopener">${esc(f.urlLabel)} ↗</a>` : '';
    const ctrl = f.multiline ? `<textarea id="${fid}" class="sr-textarea${err ? ' invalid' : ''}" placeholder="${esc(ph)}"${tip(f.hint)} oninput="window.__hiveSrInput?.(${tid},${safe(cid)},${safe(f.id)},this.value)">${esc(val)}</textarea>` : `<input id="${fid}" type="text" class="sr-input${f.mono ? ' mono' : ''}${err ? ' invalid' : ''}" value="${esc(val)}" placeholder="${esc(ph)}"${tip(f.hint)} oninput="window.__hiveSrInput?.(${tid},${safe(cid)},${safe(f.id)},this.value)">`;
    return `<div class="sr-field" data-sr-field="${esc(f.id)}"><div class="v5-flex-sb"><label class="v5-meta" for="${fid}"${tip(f.hint)}>${esc(f.label)}</label>${ext}</div>${ctrl}${err}</div>`;
  }).join('');
  const cta = clarify.submit_label || (mod ? 'Confirm & send' : 'Approve defaults'), foot = valid ? (mod ? 'Ready to send changes' : 'Defaults pre-filled') : `${missing.length} required ${missing.length === 1 ? 'field' : 'fields'} remaining`;
  return `<section id="structured-review" class="sr-card" data-task-id="${tid}" data-clarify-id="${esc(cid)}" aria-label="Structured review"><div class="sr-head v5-flex-sb"><div><h3 class="v5-h2">${esc(q)}</h3>${why && why.toLowerCase() !== q.toLowerCase() ? `<p class="v5-muted" style="margin:6px 0 0">${esc(why)}</p>` : ''}</div><span class="v5-meta">${entries.length} ${entries.length === 1 ? 'field' : 'fields'}</span></div><div class="v5-col" style="gap:0">${rows}</div><div class="sr-footer v5-flex-sb"><span class="v5-meta">${esc(foot)}</span><div class="v5-acts">${mod ? `<button type="button" class="v5-qbtn" onclick="window.__hiveSrReset?.(${tid},${safe(cid)})">Reset defaults</button>` : ''}<button type="button" class="v5-pbtn${valid ? '' : ' pending'}" data-sr-submit="1" data-primary="1" ${busy ? 'disabled' : ''} onclick="window.__hiveSrSubmit?.(${tid},${safe(cid)})">${busy ? 'Sending…' : esc(cta)}</button></div></div></section>`;
}
export function bindStructuredReviewHandlers({ api, getClarify, onSubmitted, note, rerender }) {
  if (typeof globalThis === 'undefined') return;
  const setD = (tid, cid, fn) => { const k = srKey(tid, cid), c = getClarify(tid), nxt = fn(getStructuredDraft(tid, c), c); srDrafts.set(k, nxt); return { k, c, nxt }; };
  Object.assign(globalThis, {
    __hiveSrSet: (tid, cid, fid, val) => { setD(tid, cid, cur => ({ ...cur, [fid]: val })); rerender(); },
    __hiveSrMulti: (tid, cid, fid, val) => { setD(tid, cid, cur => { const a = Array.isArray(cur[fid]) ? [...cur[fid]] : []; return { ...cur, [fid]: a.includes(val) ? a.filter(x => x !== val) : [...a, val] }; }); rerender(); },
    __hiveSrInput: (tid, cid, fid, val) => { const { c, nxt } = setD(tid, cid, cur => ({ ...cur, [fid]: val })), card = globalThis.document?.querySelector?.(`#structured-review[data-task-id="${tid}"]`); if (card && c?.fields) { const { valid, missing } = validateStructuredReview(c.fields, nxt), mod = isStructuredReviewModified(c.fields, nxt), b = card.querySelector('[data-sr-submit]'), m = card.querySelector('.sr-footer .v5-meta'); if (b) { b.textContent = c.submit_label || (mod ? 'Confirm & send' : 'Approve defaults'); b.classList.toggle('pending', !valid); } if (m) m.textContent = valid ? (mod ? 'Ready to send changes' : 'Defaults pre-filled') : `${missing.length} required ${missing.length === 1 ? 'field' : 'fields'} remaining`; } },
    __hiveSrReset: (tid, cid) => { srDrafts.delete(srKey(tid, cid)); srErrShown.delete(srKey(tid, cid)); rerender(); },
    __hiveSrSubmit: async (tid, cid) => { const c = getClarify(tid), k = srKey(tid, cid); if (!hasStructuredReviewFields(c) || srBusy.has(k)) return; const vals = getStructuredDraft(tid, c), chk = validateStructuredReview(c.fields, vals); if (!chk.valid) { srErrShown.add(k); rerender(); globalThis.document?.querySelector?.(`[data-sr-field="${chk.missing[0]?.id}"] input,[data-sr-field="${chk.missing[0]?.id}"] textarea`)?.focus?.(); return; } const payload = buildStructuredReviewPayload(c.fields, vals); srBusy.add(k); rerender(); try { await api(`/api/tasks/${+tid}/clarify`, { ...payload, choice: payload.answer }, 'POST', { idempotent: true }); srSubmitted.set(k, payload.answer); srDrafts.delete(k); srErrShown.delete(k); onSubmitted?.(+tid, payload); } catch (e) { note?.(e.message || 'Could not send response.'); } finally { srBusy.delete(k); rerender(); } },
  });
}

export const isNamedProject = slug => { const s = String(slug || '').trim().toLowerCase(); return Boolean(s) && s !== 'general' && s !== '_general' && s !== 'scratch'; };
const isHealthyExternalProjectTask = t => Boolean(t && t.mode === 'external' && !(t.status === 'needs' && isNeedsError(t)));
export function isSecondaryProjectSubagent(t, projects = []) {
  if (!t || t.assignee === 'owner' || isHealthyExternalProjectTask(t)) return false;
  const canon = canonicalProjectSlug(t.project, projects);
  if (!isNamedProject(canon)) return false;
  const proj = (projects || []).find(p => String(p?.slug || '').toLowerCase() === canon.toLowerCase());
  if (!proj) return false;
  const leadAid = Number(proj.lead_agent_id || 0), leadTid = Number(proj.lead_task_id || 0);
  const aid = Number(t.agent_id || 0), tid = Number(t.id || 0);
  if (leadAid > 0 && aid > 0) return aid !== leadAid;
  if (leadTid > 0 && aid <= 0) return tid !== leadTid;
  return false;
}
const isExplicitSub = t => Boolean(t && (t.is_subagent === true || Number(t.parent_task_id || 0) > 0 || Number(t.effective_parent_task_id || 0) > 0 || (typeof t.handoff_from === 'string' && t.handoff_from.trim()) || t.agent_role === 'subagent' || t.mode === 'subagent'));
const isSub = (t, projects = []) => isExplicitSub(t) || isSecondaryProjectSubagent(t, projects);
const isBg = t => Boolean(t && (t.is_system_service || String(t.title || '').startsWith('Index My Life (Incremental')));
export const sessionGroupKey = t => t?.agent_role === 'external' && t?.agent_name ? `x:${t.agent_name}` : (Number(t?.agent_id) > 0 ? `a:${t.agent_id}` : `t:${t?.id || 0}`);
const taskHarness = t => {
  const n = String(t?.agent_name || '').toLowerCase();
  const hit = [['antigravity', 'Antigravity'], ['claude', 'Claude Code'], ['codex', 'Codex'], ['cursor', 'Cursor'], ['gemini', 'Gemini CLI']].find(([p]) => n.startsWith(p));
  if (t?.agent_role === 'external' || t?.mode === 'external' || (t?.agent_role !== 'worker' && n.includes(':') && hit)) return hit ? hit[1] : 'External';
  return 'Hive';
};
const taskRank = t => t.status === 'needs' ? 0 : t.status === 'working' ? 1 : t.status === 'done' ? 3 : 2;
const sortSessionTasks = list => [...(list || [])].sort((a, b) => taskRank(a) - taskRank(b) || (+(b.updated || b.at || 0) - +(a.updated || a.at || 0)) || (+b.id - +a.id));
const isSubWorking = s => /^(working|running|active|in_?progress)$/i.test(String(s?.status || '').trim());
const isSubError = s => /^(error|failed)$/i.test(String(s?.status || '').trim());
const subRank = s => isSubWorking(s) ? 0 : /^(needs|waiting_on|open|queued)$/i.test(String(s?.status || '').trim()) ? 1 : 2;
export const sortSessionSubagents = list => [...(list || [])].sort((a, b) => subRank(a) - subRank(b) || (Number(b?.updated) || 0) - (Number(a?.updated) || 0) || String(a?.id || '').localeCompare(String(b?.id || '')));

export function stableSessionTitle(tasks = []) {
  const ordered = [...(tasks || [])].filter(Boolean).sort((a, b) => {
    const ta = Number(a.at || 0), tb = Number(b.at || 0);
    if (ta > 0 && tb > 0 && ta !== tb) return ta - tb;
    return (Number(a.id) || 0) - (Number(b.id) || 0);
  });
  for (const t of ordered) { const s = cleanLabel(t.session_title || ''); if (s) return s; }
  for (const t of ordered) { const s = cleanLabel(t.title || ''); if (s) return s; }
  return 'Agent session';
}

export function canonicalProjectSlug(raw, projects = []) {
  const trimmed = String(raw || '').trim();
  if (!trimmed) return '';
  const low = trimmed.toLowerCase(), normPath = trimmed.length > 1 ? trimmed.replace(/\/+$/, '') : trimmed;
  for (const p of projects || []) {
    const slug = String(p?.slug || '').trim(); if (!slug) continue;
    if (slug.toLowerCase() === low) return slug;
    const nm = String(p?.name || p?.title || '').trim();
    if (nm && nm.toLowerCase() === low) return slug;
    const pp = String(p?.path || '').trim().replace(/\/+$/, '');
    if (pp && pp.toLowerCase() === normPath.toLowerCase()) return slug;
  }
  return trimmed;
}

export function deriveProjects(state) {
  const reg = state?.projects || [], map = new Map(), meta = new Map(reg.map(p => [String(p.slug || ''), p]));
  const ensure = (sl, p) => map.get(sl) || (map.set(sl, { slug: sl, label: p?.name || p?.title || prettySlug(sl), path: p?.path || '', leadAgentId: Number(p?.lead_agent_id || 0), leadTaskId: Number(p?.lead_task_id || 0), tasks: [], agentTaskCount: 0, waiting: 0, working: 0, done: 0, latest: 0 }), map.get(sl));
  for (const p of reg) if (String(p.slug || '')) ensure(String(p.slug), p);
  for (const t of state?.tasks || []) {
    if (!t || t.status === 'dropped' || isSub(t, reg) || (isBg(t) && t.status !== 'needs')) continue;
    const sl = canonicalProjectSlug(t.project, reg), g = ensure(sl, meta.get(sl));
    g.tasks.push(t);
    if (t.assignee !== 'owner') {
      g.agentTaskCount++;
      if (t.status === 'needs') g.waiting++; else if (t.status === 'working') g.working++; else if (t.status === 'done') g.done++;
    }
    g.latest = Math.max(g.latest, +(t.updated || t.at || 0));
  }
  return [...map.values()].filter(p => p.tasks.length || p.slug).map(p => {
    p.tasks = sortSessionTasks(p.tasks);
    p.rep = p.tasks.find(x => x.assignee !== 'owner' && (x.status === 'needs' || x.status === 'working')) || p.tasks.find(x => x.assignee !== 'owner') || p.tasks[0] || null;
    return p;
  }).sort((a, b) => (b.waiting - a.waiting) || (b.working - a.working) || (b.latest - a.latest));
}

export function deriveProjectAgents(tasks = [], projects = []) {
  const buckets = new Map();
  for (const t of tasks || []) {
    if (!t || t.status === 'dropped' || isSub(t, projects) || t.assignee === 'owner' || (isBg(t) && t.status !== 'needs')) continue;
    const k = sessionGroupKey(t);
    if (!buckets.has(k)) buckets.set(k, []);
    buckets.get(k).push(t);
  }
  const agents = [];
  for (const [key, raw] of buckets) {
    const byCreated = [...raw].sort((a, b) => {
      const ta = Number(a.at || 0), tb = Number(b.at || 0);
      if (ta > 0 && tb > 0 && ta !== tb) return ta - tb;
      return (Number(a.id) || 0) - (Number(b.id) || 0);
    });
    const sorted = sortSessionTasks(raw);
    const rep = sorted.find(x => x.status === 'needs') || sorted.find(x => x.status === 'working') || sorted[0];
    const rootTask = byCreated.find(x => x.mode !== 'checklist') || byCreated[0] || rep;
    const waiting = raw.filter(t => t.status === 'needs').length;
    const hasError = raw.some(t => t.status === 'needs' && isNeedsError(t));
    const working = raw.filter(t => t.status === 'working').length;
    const active = raw.filter(t => ['needs', 'working', 'open', 'queued', 'waiting_on', 'idle'].includes(t.status)).length;
    const done = raw.filter(t => t.status === 'done').length;
    const unreadDone = raw.filter(t => t.status === 'done' && isPanelTaskUnread(t)).length;
    const latest = Math.max(0, ...raw.map(t => +(t.updated || t.at || 0)));
    const liveTask = sorted.find(x => Boolean(x.has_custom_view ?? x.has_view)) || null;
    agents.push({
      key, id: key, title: stableSessionTitle(byCreated), harness: taskHarness(rep),
      rep, rootTask, liveTask, projectSlug: canonicalProjectSlug(rep?.project || rootTask?.project || '', projects),
      tasks: sorted, waiting, hasError, working, active, done, unreadDone, total: raw.length, latest,
    });
  }
  agents.sort((a, b) => (b.waiting - a.waiting) || (b.working - a.working) || (b.active - a.active) || (b.latest - a.latest));
  const tCounts = new Map();
  for (const a of agents) { const k = `${a.projectSlug.toLowerCase()}|${a.title.toLowerCase()}`; tCounts.set(k, (tCounts.get(k) || 0) + 1); }
  const seenTag = new Map();
  for (const a of agents) {
    const k = `${a.projectSlug.toLowerCase()}|${a.title.toLowerCase()}`;
    if ((tCounts.get(k) || 0) <= 1) continue;
    const stem = a.title.endsWith(' Workspace') ? a.title.slice(0, -' Workspace'.length) : a.title;
    const tag = a.harness.toLowerCase() === stem.toLowerCase() ? 'Worker' : a.harness;
    const tk = `${k}|${tag}`, n = (seenTag.get(tk) || 0) + 1; seenTag.set(tk, n);
    a.title = n === 1 ? `${stem} (${tag})` : `${stem} (${tag} ${n})`;
  }
  return agents;
}

export function groupProjectAgents(tasks = [], projects = []) {
  const ownerTasks = sortSessionTasks((tasks || []).filter(t => t && t.assignee === 'owner' && t.status !== 'dropped'));
  const agents = deriveProjectAgents(tasks, projects);
  return { agents, ownerTasks, agentCount: agents.length, taskCount: agents.reduce((n, a) => n + a.total, 0) };
}

export function mergeProjectSubagents(live = [], secondary = []) {
  const byId = new Map(), taskIds = new Set();
  for (const s of live || []) {
    if (!s?.id) continue;
    byId.set(String(s.id), s);
    if (Number(s.task_id) > 0) taskIds.add(Number(s.task_id));
  }
  for (const sec of secondary || []) {
    if (!sec?.id || byId.has(String(sec.id))) continue;
    if (Number(sec.task_id) > 0 && taskIds.has(Number(sec.task_id))) continue;
    byId.set(String(sec.id), sec);
    if (Number(sec.task_id) > 0) taskIds.add(Number(sec.task_id));
  }
  return sortSessionSubagents([...byId.values()]);
}

export function deriveProjectLead(slug, state, liveSubagents = []) {
  const reg = state?.projects || [], canon = canonicalProjectSlug(slug, reg);
  const projMeta = reg.find(p => String(p?.slug || '').toLowerCase() === canon.toLowerCase());
  const label = projMeta?.name || projMeta?.title || prettySlug(canon);
  const projTasks = (state?.tasks || []).filter(t => t && t.status !== 'dropped' && (!isBg(t) || t.status === 'needs') && canonicalProjectSlug(t.project, reg) === canon);
  const ownerTasks = sortSessionTasks(projTasks.filter(t => t.assignee === 'owner'));
  const topAgentRows = projTasks.filter(t => t.assignee !== 'owner' && !isExplicitSub(t));
  const candidates = deriveProjectAgents(topAgentRows, []);
  const leadAid = Number(projMeta?.lead_agent_id || 0), leadTid = Number(projMeta?.lead_task_id || 0);
  const isErrorOnly = a => a.tasks.every(t => t.status === 'needs' && isNeedsError(t));
  const ranked = [...candidates].sort((a, b) => (Number(isErrorOnly(a)) - Number(isErrorOnly(b))) || (b.waiting - a.waiting) || (b.working - a.working) || (b.active - a.active) || (b.total - a.total) || (b.latest - a.latest));
  const chosen = (leadAid > 0 && candidates.find(a => a.tasks.some(t => Number(t.agent_id) === leadAid)))
    || (leadTid > 0 && candidates.find(a => a.tasks.some(t => Number(t.id) === leadTid)))
    || ranked[0] || null;
  if (!chosen) return { slug: canon, label, leadAgent: null, secondarySubagents: sortSessionSubagents(liveSubagents), ownerTasks };
  const chosenAid = Number(chosen.rep?.agent_id || leadAid || 0), chosenTid = Number(chosen.rep?.id || leadTid || 0);
  const leadIds = new Set(chosen.tasks.filter(t => t.assignee !== 'owner').map(t => +t.id));
  const mergedLeadTasks = [...chosen.tasks.filter(t => t.assignee !== 'owner')];
  for (const a of candidates) {
    if (a.key === chosen.key) continue;
    for (const t of a.tasks) if (t.assignee !== 'owner' && isHealthyExternalProjectTask(t) && !leadIds.has(+t.id)) { leadIds.add(+t.id); mergedLeadTasks.push(t); }
  }
  const sortedLead = sortSessionTasks(mergedLeadTasks);
  const leadAgent = {
    ...chosen, projectSlug: canon, tasks: sortedLead, total: sortedLead.length,
    waiting: sortedLead.filter(t => t.status === 'needs').length,
    working: sortedLead.filter(t => t.status === 'working').length,
    active: sortedLead.filter(t => ['needs', 'working', 'open', 'queued', 'waiting_on', 'idle'].includes(t.status)).length,
    done: sortedLead.filter(t => t.status === 'done').length,
    unreadDone: sortedLead.filter(t => t.status === 'done' && isPanelTaskUnread(t)).length,
    hasError: sortedLead.some(t => t.status === 'needs' && isNeedsError(t)),
    liveTask: sortedLead.find(x => Boolean(x.has_custom_view ?? x.has_view)) || chosen.liveTask || null,
    latest: Math.max(chosen.latest, ...sortedLead.map(t => +(t.updated || t.at || 0))),
  };
  const secondary = candidates.filter(a => a.key !== chosen.key && a.tasks.some(t => !isHealthyExternalProjectTask(t))).map(a => {
    const rep = a.rep, sid = Number(rep?.agent_id) > 0 ? `agent-${rep.agent_id}` : `task-${rep.id}`;
    const st = a.hasError ? 'error' : (a.working > 0 ? 'working' : (a.waiting > 0 ? 'needs' : (rep?.status || 'done')));
    const sum = rep?.outcome || rep?.why || rep?.progress || '';
    return { id: sid, kind: 'project_subagent', name: a.title || 'Subagent', status: st, prompt: rep?.title || '', summary: sum, activity: sum, model: rep?.agent_model || '', effort: rep?.agent_effort || '', task_id: Number(rep?.id || 0), agent_id: Number(rep?.agent_id || 0), updated: a.latest, has_history: true };
  });
  for (const t of projTasks) {
    if (t.assignee === 'owner' || !isExplicitSub(t)) continue;
    const aid = Number(t.agent_id || 0), tid = Number(t.id || 0);
    if ((chosenAid > 0 && aid === chosenAid) || (aid === 0 && tid === chosenTid)) continue;
    const sid = aid > 0 ? `agent-${aid}` : `task-${tid}`;
    const isErr = t.status === 'needs' && isNeedsError(t);
    const sum = t.outcome || t.why || t.progress || '';
    secondary.push({ id: sid, kind: 'project_subagent', name: cleanLabel(t.session_title || t.title) || 'Subagent', status: isErr ? 'error' : (t.status || 'done'), prompt: t.title || '', summary: sum, activity: sum, model: t.agent_model || '', effort: t.agent_effort || '', task_id: tid, agent_id: aid, updated: Number(t.updated || t.at || 0), has_history: true });
  }
  return { slug: canon, label, leadAgent, secondarySubagents: mergeProjectSubagents(liveSubagents, secondary), ownerTasks };
}

export function groupProjectTasks(rows = []) {
  const { agents } = groupProjectAgents(rows);
  const groups = [], standalone = [];
  for (const a of agents) {
    if (a.tasks.length >= 2) groups.push({ id: a.key, title: a.title, harness: a.harness, rep: a.rep, tasks: a.tasks });
    else if (a.tasks.length === 1) standalone.push(a.tasks[0]);
  }
  return { groups, standalone, agentCount: agents.length };
}

const V_GROUPS = [['goals', 'Goals', ['life_goal']], ['publishing', 'Publishing', ['content_pipeline', 'x_publishing_queue']], ['notes', 'Notes', ['note']], ['knowledge', 'Knowledge', ['knowledge_node']], ['signals', 'Life Signals', ['life_signal']], ['opportunities', 'Opportunities', ['opportunity', 'nudge']], ['relationships', 'Relationships', ['relationships', 'contact']], ['playbooks', 'Playbooks & Facts', ['playbook', 'fact', 'feedback', 'code_audit', 'launch_readiness', 'life_timeline', 'research_result']]], V_SKIP = new Set(V_GROUPS.flatMap(g => g[2]).concat(['clarification_trajectory', 'hive_config', 'approval_allow', 'calendar_sync', 'life_pulse', 'intent_audit']));
export function deriveViews(state) {
  const objs = (state?.objects || []).concat((state?.notes || []).filter(n => !(state?.objects || []).some(o => o.id === n.id))), byK = new Map();
  for (const o of objs) { const k = String(o?.kind || ''); if (k) (byK.get(k) || (byK.set(k, []), byK.get(k))).push(o); }
  const out = V_GROUPS.map(([id, label, kinds]) => ({ id, label, kinds, items: kinds.flatMap(k => byK.get(k) || []) })).filter(v => v.items.length > 0);
  for (const k of new Set([...byK.keys(), ...(state?.object_kinds || []).map(x => String(x?.kind || x || ''))])) if (k && !V_SKIP.has(k) && (byK.get(k) || []).length) out.push({ id: `kind:${k}`, label: prettySlug(k), kinds: [k], items: byK.get(k) });
  return out.length ? out : [{ id: 'notes', label: 'Knowledge Base', kinds: ['note'], items: [] }];
}

const fmtClock = iso => { const m = String(iso || '').match(/T(\d{2}):(\d{2})/); return !m ? 'Soon' : `${+m[1] % 12 || 12}:${m[2]}${+m[1] >= 12 ? 'p' : 'a'}`; };
const fmtDay = now => { try { return new Date(now || Date.now()).toLocaleDateString(undefined, { weekday: 'long', month: 'short', day: 'numeric' }); } catch { return 'Today'; } };
const agoS = (now, at) => !at ? '' : (() => { const m = Math.max(0, (now - at) / 60000); return m < 1 ? 'now' : m < 60 ? `${m | 0}m` : m < 1440 ? `${m / 60 | 0}h` : `${m / 1440 | 0}d`; })();
const v5Tabs = (items, cur, attr, esc) => `<div class="v5-tabs" role="tablist">${items.map(([id, lbl]) => `<button type="button" class="v5-tbtn${cur === id ? ' on' : ''}" ${attr}="${esc(id)}">${esc(lbl)}</button>`).join('')}</div>`;
const v5Row = (title, right, attrs, esc, cls = 'v5-srow', lead = '', tip = '') => `<button type="button" class="${cls}" ${attrs} title="${esc(tip || title)}">${lead}<span class="v5-trunc">${esc(cleanLabel(title))}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${right}<span class="v5-chev">${CHEV}</span></span></button>`;

export function taskRowDotClass(t) {
  if (t?.status === 'needs') return isNeedsError(t) ? 'v5-dot alert' : 'v5-dot cobalt';
  if (t?.status === 'done' && isPanelTaskUnread(t)) return 'v5-dot good';
  return 'v5-dot';
}

export function renderCalmRailShellHtml({
  state, ui, projects, views, market,
  taskOutcomeHtml = '', settingsBodyHtml = '', approvalBannerHtml = '',
  agentLogsHtml = '', agentSubagents = [], openSubTranscript = null,
  sessFollowUps = [], sessQuotes = [], sessAttachments = [], sessDraft = '',
  taskErrorRecoveryHtml = '', coachLogsHtml = '',
  overlayOutcomeHtml = null, overlayApprovalHtml = '', overlayErrorRecoveryHtml = '',
  overlayFollowUps = null, overlayQuotes = null, overlayAttachments = null, overlayDraft = null, esc,
}) {
  const now = state?.now || Date.now(), tasks = state?.tasks || [], aps = state?.approvals || [], apps = state?.apps || [], alwaysOn = state?.always_on_agents || [], regProjs = state?.projects || [];
  const waitT = tasks.filter(t => t && t.status === 'needs' && !isBg(t) && !isSub(t, regProjs) && t.assignee !== 'owner');
  const workT = tasks.filter(t => t && t.status === 'working' && !isBg(t) && !isSub(t, regProjs) && t.assignee !== 'owner');
  const waitCnt = waitT.length + aps.length, primP = projects.slice(0, 6), quietP = projects.slice(6);
  const lpMode = state?.life_planner?.mode || 'propose', allAgents = deriveProjectAgents(tasks, regProjs);
  const reqProjSlug = canonicalProjectSlug(ui.projectSlug, regProjs);
  const hasOverlay = Number(ui.overlayTaskId || 0) > 0;
  let leadInfo = null;
  const resolvedAgent = ui.route === 'agent'
    ? (allAgents.find(a => a.key === ui.agentKey)
      || (ui.agentRepId ? allAgents.find(a => a.tasks.some(x => +x.id === +ui.agentRepId)) : null)
      || (isNamedProject(reqProjSlug) ? (leadInfo = deriveProjectLead(reqProjSlug, state, agentSubagents), leadInfo.leadAgent) : null))
    : (ui.route === 'task' && ui.taskId ? (() => { const curT = tasks.find(x => +x.id === +ui.taskId); return curT ? allAgents.find(a => a.key === sessionGroupKey(curT)) || null : null; })() : null);
  const activeProjSlug = resolvedAgent ? resolvedAgent.projectSlug : reqProjSlug;
  const pBtn = p => `<button type="button" class="v5-rbtn${(ui.route === 'project' || ui.route === 'agent' || ui.route === 'task') && activeProjSlug === p.slug ? ' on' : ''}" data-v5-proj="${esc(p.slug)}" title="${esc(p.label)}"><span class="v5-dot${p.waiting || p.working ? ' cobalt' : ''}"></span><span class="v5-trunc">${esc(p.label)}</span><span class="v5-meta${p.waiting ? ' v5-accent' : ''}">${p.waiting || (p.working ? `${p.working} active` : (p.agentTaskCount ?? p.tasks.filter(x => x.assignee !== 'owner').length))}</span></button>`;
  const rail = `<aside id="v5-rail" class="v5-rail" aria-label="Workspace navigation"><div class="v5-flex-sb" style="padding:2px 6px"><button type="button" class="v5-brand" data-v5-route="home"><img src="icon.png" alt=""><span>Hive</span></button><button type="button" class="v5-qbtn" data-v5-cmd="1" title="Search Hive">⌘K</button></div><nav class="v5-col" aria-label="Primary views"><button type="button" class="v5-rbtn${ui.route === 'home' ? ' on' : ''}" data-v5-route="home">${IC.home}<span>Home</span>${waitCnt ? `<span class="v5-meta">${waitCnt}</span>` : ''}</button><button type="button" class="v5-rbtn${ui.route === 'addons' ? ' on' : ''}" data-v5-route="addons">${IC.addons}<span>Add-ons</span>${apps.length ? `<span class="v5-meta">${apps.length}</span>` : ''}</button></nav><div class="v5-rail-groups"><div class="v5-col"><div class="v5-rgrp-hd v5-flex-sb"><span>Projects</span><span>${projects.length}</span></div>${primP.map(pBtn).join('')}${quietP.length ? `<button type="button" class="v5-rbtn" data-v5-quiet="1"><span class="v5-meta" style="margin:0">${ui.showQuiet ? 'Hide quieter projects' : `Show ${quietP.length} more`}</span></button>${ui.showQuiet ? quietP.map(pBtn).join('') : ''}` : ''}</div><div class="v5-col"><div class="v5-rgrp-hd v5-flex-sb"><span>Views</span><span>${views.length}</span></div>${views.map(v => `<button type="button" class="v5-rbtn${ui.route === 'view' && ui.viewId === v.id ? ' on' : ''}" data-v5-view="${esc(v.id)}" title="${esc(v.label)}"><span class="v5-dot"></span><span class="v5-trunc">${esc(v.label)}</span><span class="v5-meta">${v.items.length}</span></button>`).join('')}</div></div><div class="v5-foot v5-col">${lpMode !== 'off' ? `<button type="button" class="v5-rbtn${ui.route === 'coach' ? ' on' : ''}" data-v5-route="coach">${IC.coach}<span>Life Coach</span></button>` : ''}${alwaysOn.length ? `<button type="button" class="v5-rbtn${ui.route === 'alwayson' ? ' on' : ''}" data-v5-route="alwayson"><span class="v5-dot"></span><span>Always-On</span><span class="v5-meta">${alwaysOn.length} watching</span></button>` : ''}<button type="button" class="v5-rbtn" data-v5-settings="1">${IC.gear}<span>Settings</span><span class="v5-meta">⌘,</span></button></div></aside>`;

  const taskRowHtml = t => v5Row(
    t.title || t.session_title || 'Task',
    t.status === 'needs'
      ? `<span class="v5-exc${isNeedsError(t) ? ' alert' : ''}">${isNeedsError(t) ? 'Attention' : 'Waiting'}</span>`
      : (t.status === 'working' ? '<span class="v5-meta">Running</span>' : (t.status === 'waiting_on' ? '<span class="v5-meta">Up next</span>' : `<span class="v5-meta">${esc(agoS(now, t.updated))}</span>`)),
    `data-v5-task="${t.id}"`, esc, `v5-srow${t.status === 'done' && !isPanelTaskUnread(t) ? ' is-read' : ''}`,
    `<span class="${taskRowDotClass(t)}"></span>`
  );
  const ownerRowHtml = (ot, isHome = false) => {
    const cls = `${isHome ? 'v5-row v5-owner-home' : 'v5-srow v5-owner-row'}${ot.status === 'done' ? ' done' : ''}`;
    if (Number(ui.editingOwnerId || 0) === +ot.id) {
      return `<div class="${cls}"><form id="v5-edit-owner-form" class="v5-owner-edit-form" data-v5-edit-owner-id="${ot.id}"><input id="v5-edit-owner-inp" class="v5-in" type="text" value="${esc(ot.title || '')}" aria-label="Edit task title"><button type="submit" class="v5-qbtn">Save</button><button type="button" class="v5-qbtn" data-v5-owner-edit-cancel="1">Cancel</button></form></div>`;
    }
    const meta = ot.estimated_mins ? `<span class="v5-meta">${ot.estimated_mins}m</span>` : '';
    return `<div class="${cls}"><button type="button" class="v5-chk-btn" data-v5-owner-done="${ot.id}" aria-label="Mark complete" title="Mark complete"><span class="v5-chk">${CHECK}</span></button><button type="button" class="v5-owner-main" data-v5-task="${ot.id}" title="${esc(ot.title || 'Task')}"><span class="v5-trunc">${esc(cleanLabel(ot.title || 'Task'))}</span>${meta}</button><button type="button" class="v5-owner-edit-btn" data-v5-owner-edit="${ot.id}" aria-label="Edit task" title="Edit task">Edit</button><span class="v5-chev">${CHEV}</span></div>`;
  };
  const renderSessComposer = ({ active = true, fus = sessFollowUps, qs = sessQuotes, atts = sessAttachments, draft = sessDraft } = {}) => {
    let imgIdx = 0;
    const attChips = (atts || []).map((item, idx) => {
      if (item.preview) {
        imgIdx += 1;
        return `<span class="attachment attachment-img"><button type="button" class="att-open" data-v5-att-preview="${idx}" title="${esc(item.name || 'Image')} (Click to view)">Image ${imgIdx}</button><button type="button" class="att-x" data-v5-att-rm="${idx}" aria-label="Remove image">×</button></span>`;
      }
      return `<span class="attachment"><span>${esc(item.name || 'File')}</span><button type="button" class="att-x" data-v5-att-rm="${idx}" aria-label="Remove file">×</button></span>`;
    }).join('');
    const fuChips = (fus || []).map(fu => `<span class="v5-fu-chip" title="${esc(fu.title)}"><span>Follow up: ${esc(cleanLabel(fu.title))}</span><button type="button" data-v5-fu-rm="${fu.id}" aria-label="Remove follow-up">×</button></span>`).join('');
    const qChips = (qs || []).map((q, idx) => {
      const flat = String(q || '').replace(/\s+/g, ' ').trim();
      const short = flat.length > 34 ? `${flat.slice(0, 18)}…${flat.slice(-13)}` : flat;
      return `<span class="v5-fu-chip v5-q-chip" title="${esc(q)}"><span>“${esc(short)}”</span><button type="button" data-v5-q-rm="${idx}" aria-label="Remove quote">×</button></span>`;
    }).join('');
    const chipsRow = (fuChips || qChips || attChips) ? `<div class="v5-comp-chips">${fuChips}${qChips}${attChips}</div>` : '';
    const fId = active ? 'id="v5-session-composer"' : 'data-v5-bg-comp="1"', fiId = active ? 'id="v5-session-files"' : '', inId = active ? 'id="v5-session-inp"' : '';
    return `<div class="v5-composer-dock"${active ? '' : ' aria-hidden="true"'}><div class="v5-composer-dock-in"><form ${fId} class="v5-sess-comp">${chipsRow}<input ${fiId} type="file" multiple hidden><div class="v5-comp-row"><button type="button" class="v5-att-btn" data-v5-attach="1" aria-label="Attach pictures or files" title="Attach pictures or files">＋</button><input ${inId} type="text" value="${esc(draft)}" placeholder="Message this agent…" aria-label="Message this agent" autocomplete="off"><button type="submit" class="v5-send" data-primary="1" aria-label="Send message">${IC.send}</button></div></form></div></div>`;
  };
  const renderTaskDetailBody = (t, pane, { hasLive, aprHtml, outHtml, errRecHtml }) => {
    if (!t) return '<div class="v5-card v5-pad"><span class="v5-muted">Task not found.</span></div>';
    if (pane === 'live' && hasLive) return `<iframe class="v5-frame" sandbox="allow-scripts allow-forms allow-downloads allow-modals allow-popups" src="/api/tasks/${t.id}/view?composer=1" title="${esc(t.title)}"></iframe>`;
    const hasPendingApr = Boolean(aprHtml || t.has_pending_approval);
    const hasStructured = Boolean(hasStructuredReviewFields(t.clarify) || outHtml.includes('id="structured-review"'));
    let rendered = outHtml;
    if (t.status === 'needs' && !hasStructured && !hasPendingApr) {
      if (isNeedsError(t)) {
        if (!rendered.includes('switchTaskProvider') && !rendered.includes('data-v5-task-resume')) {
          const rec = errRecHtml || `<div class="v5-acts" style="margin-top:10px"><button type="button" class="v5-pbtn" data-primary="1" data-v5-task-resume="${t.id}">Resume task</button></div>`;
          rendered += `<section class="v5-card v5-pad" style="margin-top:12px" aria-label="Recovery actions">${rec}</section>`;
        }
      } else {
        const decForm = `<form id="v5-decision-reply" class="v5-dec-form"><input id="v5-decision-inp" type="text" placeholder="Add a note or reply directly…" aria-label="Reply to decision" autocomplete="off"><button type="submit" class="v5-pbtn" data-primary="1">Send reply</button></form>`;
        rendered = rendered.includes('id="inline-decision"')
          ? rendered.replace(/(<section\s+id="inline-decision"[\s\S]*?)(<\/section>)/, `$1${decForm}$2`)
          : rendered + decForm;
      }
    }
    return `${aprHtml}${rendered}`;
  };

  let main = '';
  if (ui.route === 'home') {
    const feed = [...aps.map(a => ({ id: a.id, tid: +a.task_id || 0, title: a.summary || a.task_title || a.target_app || 'Approval needed', wait: true, alert: false, meta: 'Approval' })), ...waitT.map(t => ({ id: t.id, tid: t.id, title: t.title || t.session_title, wait: true, alert: isNeedsError(t), meta: isNeedsError(t) ? 'Attention' : 'Waiting' })), ...workT.map(t => ({ id: t.id, tid: t.id, title: t.title || t.session_title, wait: false, alert: false, meta: prettySlug(canonicalProjectSlug(t.project, regProjs)) }))];
    const sched = (state?.life_planner?.plan?.items || []).filter(i => i.kind === 'calendar' && i.status !== 'dismissed'), owners = tasks.filter(t => t && t.assignee === 'owner' && !['done', 'dropped'].includes(t.status)), dTab = ui.homeDayTab === 'owner' || (!sched.length && owners.length) ? 'owner' : 'schedule', dList = dTab === 'schedule' ? sched : owners;
    const actRows = (ui.homeAllAct ? feed : feed.slice(0, 8)).map(it => v5Row(it.title, it.wait ? `<span class="v5-exc${it.alert ? ' alert' : ''}">${esc(it.meta)}</span>` : `<span class="v5-meta">${esc(it.meta)}</span>`, it.tid ? `data-v5-task="${it.tid}"` : `data-v5-apr="${esc(it.id)}"`, esc, 'v5-row', `<span class="v5-dot${it.alert ? ' alert' : (it.wait ? ' cobalt' : '')}"></span>`)).join('');
    const dayRows = (ui.homeAllDay ? dList : dList.slice(0, 8)).map((x, i) => dTab === 'schedule' ? v5Row(x.title, '', `data-v5-sched="${i}"`, esc, `v5-row${ui.doneSched?.has(i) ? ' done' : ''}`, `<span class="v5-meta" style="width:46px">${esc(fmtClock(x.start))}</span><span class="v5-chk">${CHECK}</span>`) : ownerRowHtml(x, true)).join('');
    main = `<div class="v5-canvas-wide"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">${esc(fmtDay(now))}</h1><span class="v5-muted">${waitCnt} waiting on you, ${workT.length} running</span></div><form id="v5-home-composer" class="v5-comp"><input id="v5-compose-inp" type="text" placeholder="Ask or delegate anything…" aria-label="Ask or delegate anything" autocomplete="off"><button type="submit" class="v5-send" aria-label="Send request">${IC.send}</button></form>${approvalBannerHtml ? `<div style="margin-bottom:20px">${approvalBannerHtml}</div>` : ''}<div class="v5-cols"><section><div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Active tasks</h2><span class="v5-meta">${feed.length}</span></div><div class="v5-col" style="gap:0">${actRows || '<div class="v5-muted" style="padding:10px 0">All clear — nothing waiting on you.</div>'}</div>${feed.length > 8 ? `<button type="button" class="v5-link" data-v5-more-act="1" style="margin-top:8px">${ui.homeAllAct ? 'Show fewer' : `Show ${feed.length - 8} more`}</button>` : ''}</section><section><div class="v5-flex-sb" style="margin-bottom:10px">${v5Tabs([['schedule', `Your day (${sched.length})`], ['owner', `Your tasks (${owners.length})`]], dTab, 'data-v5-daytab', esc)}<button type="button" class="v5-link" data-v5-add-day="1">+ Add</button></div>${ui.addingDay ? '<form id="v5-add-day-form" class="v5-acts" style="margin-bottom:12px;width:100%"><input id="v5-add-day-inp" class="v5-in" style="flex:1" type="text" placeholder="Add a personal task…" aria-label="Add personal task"><button type="submit" class="v5-pbtn">Add task</button></form>' : ''}<div class="v5-col" style="gap:0">${dayRows || '<div class="v5-muted" style="padding:10px 0">No items scheduled yet.</div>'}</div>${dList.length > 8 ? `<button type="button" class="v5-link" data-v5-more-day="1" style="margin-top:8px">${ui.homeAllDay ? 'Show fewer' : `Show ${dList.length - 8} more`}</button>` : ''}</section></div></div>`;
  } else if (ui.route === 'project') {
    const p = projects.find(x => x.slug === activeProjSlug) || projects[0] || { slug: '', label: 'General', tasks: [], rep: null };
    const { agents, ownerTasks } = groupProjectAgents(p.tasks, regProjs);
    const actA = agents.filter(a => a.active > 0), waitA = agents.filter(a => a.waiting > 0), doneA = agents.filter(a => a.active === 0 && a.done > 0);
    const q = (ui.projQuery || '').trim().toLowerCase(), flt = ui.projFilter || 'active';
    const matchQ = a => !q || `${a.title} ${a.harness} ${a.tasks.map(t => `${t.title || ''} ${t.session_title || ''} ${t.outcome || ''} ${t.id}`).join(' ')}`.toLowerCase().includes(q);
    const shownAgents = (flt === 'waiting' ? waitA : flt === 'done' ? doneA : flt === 'all' ? agents : actA).filter(matchQ).slice(0, 80);
    const shownOwners = ownerTasks.filter(t => (flt === 'waiting' ? t.status === 'needs' : flt === 'done' ? t.status === 'done' : flt === 'all' ? true : t.status !== 'done') && (!q || `${t.title || ''} ${t.outcome || ''} ${t.id}`.toLowerCase().includes(q)));
    const shownTaskCount = shownAgents.reduce((n, a) => n + a.total, 0) + shownOwners.length;
    const summary = (shownAgents.length || shownOwners.length) ? `${shownAgents.length} ${shownAgents.length === 1 ? 'agent' : 'agents'}, ${shownTaskCount} ${shownTaskCount === 1 ? 'task' : 'tasks'}` : 'No agents';
    const agentMeta = a => {
      if (a.waiting > 0) return `<span class="v5-exc${a.hasError ? ' alert' : ''}">${esc(a.hasError ? 'Attention' : (a.waiting > 1 ? `${a.waiting} waiting` : 'Waiting'))}</span>`;
      if (a.working > 0) return `<span class="v5-meta">Running, ${a.total} ${a.total === 1 ? 'task' : 'tasks'}</span>`;
      const ag = agoS(now, a.latest);
      return `<span class="v5-meta">${a.total} ${a.total === 1 ? 'task' : 'tasks'}${ag ? `, ${esc(ag)}` : ''}</span>`;
    };
    const agentRow = a => v5Row(a.title, agentMeta(a), `data-v5-agent="${esc(a.key)}" data-v5-agent-task="${a.rep.id}"`, esc, 'v5-srow', `<span class="v5-dot${a.waiting > 0 ? (a.hasError ? ' alert' : ' cobalt') : (a.working === 0 && a.unreadDone > 0 ? ' good' : '')}"></span>`);
    const agentsSec = shownAgents.length
      ? `<section class="v5-grp"><div class="v5-card">${shownAgents.map(agentRow).join('')}</div></section>`
      : (!shownOwners.length ? '<div class="v5-card v5-pad"><span class="v5-muted">No agents in this filter.</span></div>' : '');
    const ownerSec = shownOwners.length
      ? `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Owner tasks</h2><span class="v5-meta">${shownOwners.length}</span></div><div class="v5-card">${shownOwners.map(ot => ownerRowHtml(ot, false)).join('')}</div></section>`
      : '';
    main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur" title="${esc(p.label)}">${esc(p.label)}</span></div><div class="v5-acts">${v5Tabs([['active', `Active (${actA.length})`], ['waiting', `Waiting (${waitA.length})`], ['done', `Completed (${doneA.length})`], ['all', `All (${agents.length})`]], flt, 'data-v5-pfilt', esc)}</div></div><div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><div><h1 class="v5-h1">${esc(p.label)}</h1><div class="v5-meta" style="margin-top:4px">${esc(summary)}</div></div><input id="v5-proj-q" class="v5-in" type="search" value="${esc(ui.projQuery || '')}" placeholder="Filter ${esc(p.label)}…" aria-label="Filter project agents"></div>${agentsSec}${ownerSec}</div>`;
  } else if (ui.route === 'agent') {
    const namedSlug = isNamedProject(resolvedAgent?.projectSlug || reqProjSlug) ? (resolvedAgent?.projectSlug || reqProjSlug) : '';
    if (namedSlug && !leadInfo) leadInfo = deriveProjectLead(namedSlug, state, agentSubagents);
    const agent = (namedSlug && leadInfo?.leadAgent) ? leadInfo.leadAgent : resolvedAgent;
    const projSlug = agent?.projectSlug || namedSlug || '', projLabel = projects.find(p => p.slug === projSlug)?.label || leadInfo?.label || prettySlug(projSlug);
    const openOwners = (leadInfo?.ownerTasks || []).filter(ot => ot.status !== 'done');
    const renderOwnersBlock = () => {
      if (!openOwners.length && !ui.addingProjOwner) return '';
      const addForm = ui.addingProjOwner ? '<form id="v5-add-proj-owner-form" class="v5-acts" style="margin-bottom:10px;width:100%"><input id="v5-add-proj-owner-inp" class="v5-in" style="flex:1" type="text" placeholder="Add a personal task…" aria-label="Add personal task"><button type="submit" class="v5-pbtn">Add task</button></form>' : '';
      return `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Your tasks</h2><div class="v5-acts"><span class="v5-meta">${openOwners.length}</span><button type="button" class="v5-link" data-v5-add-proj-owner="1">${ui.addingProjOwner ? 'Cancel' : '+ Add'}</button></div></div>${addForm}${openOwners.length ? `<div class="v5-card">${openOwners.map(ot => ownerRowHtml(ot, false)).join('')}</div>` : ''}</section>`;
    };
    if (!agent && namedSlug) {
      const startComp = `<div class="v5-composer-dock"><div class="v5-composer-dock-in"><form id="v5-lead-start-composer" class="v5-sess-comp"><div class="v5-comp-row"><input id="v5-lead-start-inp" type="text" placeholder="Message ${esc(projLabel)} lead agent…" aria-label="Start lead agent" autocomplete="off"><button type="submit" class="v5-send" data-primary="1" aria-label="Send message">${IC.send}</button></div></form></div></div>`;
      main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur" title="${esc(projLabel)}">${esc(projLabel)}</span></div></div><div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px"><div class="v5-flex-sb" style="margin-bottom:18px"><div><h1 class="v5-h1">${esc(projLabel)}</h1><div class="v5-meta" style="margin-top:4px">Lead agent</div></div>${!openOwners.length && !ui.addingProjOwner ? '<button type="button" class="v5-link" data-v5-add-proj-owner="1">+ Your task</button>' : ''}</div><section class="v5-grp"><div class="v5-card v5-pad"><span class="v5-muted">No agent tasks in ${esc(projLabel)} yet.</span></div></section>${renderOwnersBlock()}</div></div>${startComp}</div>`;
    } else if (!agent) {
      main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur">Agent session</span></div></div><div class="v5-canvas"><div class="v5-card v5-pad"><span class="v5-muted">Agent session not found.</span></div></div>`;
    } else {
      const agentTasks = agent.tasks.filter(t => t.assignee !== 'owner');
      const tx = sessionTransferMeta(agent.rep), sortedSubs = namedSlug && leadInfo ? leadInfo.secondarySubagents : sortSessionSubagents(agentSubagents), runningSubs = sortedSubs.filter(isSubWorking);
      const tabItems = [['tasks', 'Tasks']];
      if (sortedSubs.length > 0 || (ui.agentTab === 'subagents' && Boolean(ui.openSubId))) tabItems.push(['subagents', sortedSubs.length ? `Subagents (${sortedSubs.length})` : 'Subagents']);
      if (agent.liveTask) tabItems.push(['live', 'Live App']);
      tabItems.push(['logs', 'Logs']);
      const aTab = tabItems.some(([id]) => id === ui.agentTab) ? ui.agentTab : 'tasks';
      const repSt = agent.rep?.status || '';
      const pauseItem = (repSt === 'working' || repSt === 'open') ? `<button type="button" data-v5-sess-pause="${agent.rep.id}">Pause session</button>` : (repSt === 'idle' ? `<button type="button" data-v5-sess-resume="${agent.rep.id}">Resume session</button>` : '');
      const ovMenu = `<details class="ov-menu"><summary aria-label="Session actions">•••</summary><div class="ov-pop">${pauseItem}<button type="button" data-v5-sess-rename="${agent.rootTask.id}">Rename session…</button><button type="button" class="danger" data-v5-sess-retire="${agent.rep.id}">Retire session…</button></div></details>`;
      const subTip = s => [s.name || 'Subagent', s.activity || s.summary || s.prompt || ''].filter(Boolean).join(' — ');
      const subRow = s => {
        const meta = [s.model, s.effort].map(x => String(x || '').trim()).filter(Boolean).join(', ');
        const metaHtml = meta ? `<span class="v5-meta">${esc(meta)}</span>` : '';
        const isWait = !isSubError(s) && s?.status === 'needs';
        const stHtml = isSubWorking(s) ? '<span class="v5-meta">Running</span>' : (isSubError(s) ? '<span class="v5-exc alert">Error</span>' : (isWait ? '<span class="v5-exc">Waiting</span>' : `<span class="v5-meta">${esc(agoS(now, s.updated) || 'Done')}</span>`));
        return v5Row(
          s.name || 'Subagent',
          `${metaHtml}${stHtml}`,
          `data-v5-sub-id="${esc(s.id)}"`, esc, 'v5-srow',
          isSubWorking(s) ? '<i class="spin" aria-hidden="true"></i>' : `<span class="v5-dot${isSubError(s) ? ' alert' : (isWait ? ' cobalt' : '')}"></span>`,
          subTip(s)
        );
      };
      let body = '';
      if (aTab === 'tasks') {
        const metaTxt = agent.active > 0 && agent.done > 0 ? `${agent.harness}, ${agent.active} active, ${agent.done} completed` : `${agent.harness}, ${agentTasks.length} ${agentTasks.length === 1 ? 'task' : 'tasks'}`;
        const runSubSec = runningSubs.length ? `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Running subagents</h2><span class="v5-meta">${runningSubs.length}</span></div><div class="v5-card">${runningSubs.map(subRow).join('')}</div></section>` : '';
        const atf = ui.agentTaskFilter || 'all';
        const showFilter = agentTasks.length > 8;
        const filtTasks = !showFilter || atf === 'all' ? agentTasks : (atf === 'waiting' ? agentTasks.filter(t => t.status === 'needs') : atf === 'done' ? agentTasks.filter(t => t.status === 'done') : agentTasks.filter(t => t.status !== 'done'));
        const filterCtrl = showFilter ? v5Tabs([['active', `Active (${agent.active})`], ['waiting', `Waiting (${agent.waiting})`], ['done', `Completed (${agent.done})`], ['all', `All (${agentTasks.length})`]], atf, 'data-v5-atfilt', esc) : `<span class="v5-meta">${agentTasks.length}</span>`;
        const addOwnerLink = namedSlug && !openOwners.length && !ui.addingProjOwner ? '<button type="button" class="v5-link" data-v5-add-proj-owner="1">+ Your task</button>' : '';
        const quietSubsSec = !runningSubs.length && sortedSubs.length > 0 ? `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Subagents</h2><span class="v5-meta">${sortedSubs.length}</span></div><div class="v5-card">${sortedSubs.slice(0, 5).map(subRow).join('')}</div>${sortedSubs.length > 5 ? `<button type="button" class="v5-link" data-v5-atab-sess="subagents" style="margin-top:6px">Show all ${sortedSubs.length} subagents</button>` : ''}</section>` : '';
        body = `<div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:18px"><div><h1 class="v5-h1">${esc(agent.title)}</h1><div class="v5-meta" style="margin-top:4px">${esc(metaTxt)}</div></div>${addOwnerLink}</div>${approvalBannerHtml ? `<div style="margin-bottom:16px">${approvalBannerHtml}</div>` : ''}${runSubSec}<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Agent tasks</h2>${filterCtrl}</div><div class="v5-card">${filtTasks.length ? filtTasks.map(taskRowHtml).join('') : '<div class="v5-pad"><span class="v5-muted">No tasks in this filter.</span></div>'}</div></section>${renderOwnersBlock()}${quietSubsSec}`;
      } else if (aTab === 'subagents') {
        if (ui.openSubId) {
          const curSub = sortedSubs.find(s => String(s.id) === String(ui.openSubId));
          const sName = openSubTranscript?.name || curSub?.name || 'Subagent';
          const sSt = curSub ? (isSubWorking(curSub) ? 'Running' : (isSubError(curSub) ? 'Error' : (agoS(now, curSub.updated) || 'Done'))) : '';
          const sBody = openSubTranscript?.loading ? '<span class="v5-muted">Loading subagent transcript…</span>' : (openSubTranscript?.html || '<span class="v5-muted">No recorded messages for this subagent yet.</span>');
          body = `<div class="v5-sub-head"><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-sub-back="1">‹ Subagents</button><h2 class="v5-h2">${esc(cleanLabel(sName))}</h2>${sSt ? `<span class="v5-meta">${esc(sSt)}</span>` : ''}</div><button type="button" class="v5-qbtn" data-v5-sub-refresh="1">Refresh</button></div><div class="v5-card v5-pad v5-logs-wrap">${sBody}</div>`;
        } else {
          body = `<div class="v5-flex-sb" style="margin-bottom:14px"><h2 class="v5-h2">Subagents</h2><span class="v5-meta">${sortedSubs.length}</span></div><div class="v5-card">${sortedSubs.map(subRow).join('')}</div>`;
        }
      } else if (aTab === 'live' && agent.liveTask) {
        body = `<iframe class="v5-frame" sandbox="allow-scripts allow-forms allow-downloads allow-modals allow-popups" src="/api/tasks/${agent.liveTask.id}/view?composer=1" title="${esc(agent.liveTask.title || agent.title)}"></iframe>`;
      } else {
        body = `<div class="v5-card v5-pad v5-logs-wrap">${agentLogsHtml || '<span class="v5-muted">No log rows loaded yet.</span>'}</div>`;
      }
      const crumb = namedSlug
        ? `<button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur" title="${esc(projLabel)}">${esc(projLabel)}</span>`
        : `<button type="button" data-v5-route="home">Home</button><span>/</span><button type="button" data-v5-proj="${esc(projSlug)}" title="${esc(projLabel)}">${esc(projLabel)}</button><span>/</span><span class="v5-crumb-cur" title="${esc(agent.title)}">${esc(agent.title)}</span>`;
      const composer = renderSessComposer({ active: !hasOverlay });
      main = `<div class="v5-sub-bar"><div class="v5-crumb">${crumb}</div><div class="v5-acts">${v5Tabs(tabItems, aTab, 'data-v5-atab-sess', esc)}${tx ? `<button type="button" class="v5-qbtn" data-v5-transfer="${tx.id}" data-v5-target="${tx.target}">${esc(tx.label)}</button>` : ''}${ovMenu}</div></div><div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px">${body}</div></div>${composer}</div>`;
    }
  } else if (ui.route === 'task') {
    const t = tasks.find(x => +x.id === +ui.taskId), hasLive = Boolean(t?.has_custom_view ?? t?.has_view), pane = (ui.taskPane === 'live' && hasLive) ? 'live' : 'detail';
    const agent = resolvedAgent, sKey = t ? sessionGroupKey(t) : '';
    const agentTitle = agent?.title || cleanLabel(t?.session_title || t?.title || 'Agent session');
    const agentRepId = agent?.rep?.id || t?.id || 0;
    const projSlug = agent?.projectSlug || canonicalProjectSlug(t?.project, regProjs), projLabel = projects.find(p => p.slug === projSlug)?.label || prettySlug(projSlug);
    const body = renderTaskDetailBody(t, pane, { hasLive, aprHtml: approvalBannerHtml, outHtml: taskOutcomeHtml, errRecHtml: taskErrorRecoveryHtml });
    const agentCrumb = t && t.assignee !== 'owner' ? `<button type="button" data-v5-agent="${esc(sKey)}" data-v5-agent-task="${agentRepId}" title="${esc(agentTitle)}">${esc(agentTitle)}</button><span>/</span>` : '';
    const composer = agent ? renderSessComposer({ active: !hasOverlay }) : '';
    const content = composer
      ? `<div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px">${body}</div></div>${composer}</div>`
      : `<div class="v5-canvas">${body}</div>`;
    main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><button type="button" data-v5-proj="${esc(projSlug)}" title="${esc(projLabel)}">${esc(projLabel)}</button><span>/</span>${agentCrumb}<span class="v5-crumb-cur" title="${esc(t?.title || '')}">${esc(cleanLabel(t?.title || 'Task'))}</span></div><div class="v5-acts">${hasLive ? v5Tabs([['detail', 'Detail'], ['live', 'Live App']], pane, 'data-v5-tpane', esc) : ''}</div></div>${content}`;
  } else if (ui.route === 'coach') {
    const cTab = ui.coachTab === 'logs' ? 'logs' : 'schedule';
    main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur">Life Coach</span></div><div class="v5-acts">${v5Tabs([['schedule', 'Schedule'], ['logs', 'Logs']], cTab, 'data-v5-ctab', esc)}</div></div>${cTab === 'logs' ? `<div class="v5-canvas">${coachLogsHtml || '<div class="v5-card v5-pad"><span class="v5-muted">No Life Coach messages yet.</span></div>'}<form id="v5-coach-reply" class="v5-comp" style="margin:20px 0 0"><input id="v5-coach-inp" type="text" placeholder="Message Life Coach…" aria-label="Message Life Coach" autocomplete="off"><button type="submit" class="v5-send" aria-label="Send message">${IC.send}</button></form></div>` : `<div style="flex:1;min-height:0;padding:16px 24px"><iframe id="life-frame" class="v5-frame" style="height:100%" src="/api/life/view?tab=plan&section=coach&composer=host" title="Life Coach"></iframe></div>`}`;
  } else if (ui.route === 'addons') {
    const tab = ui.addonsTab === 'marketplace' ? 'marketplace' : 'installed', list = tab === 'installed' ? apps : (market || []), have = new Set(apps.map(a => a.slug));
    main = `<div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">Add-ons</h1>${v5Tabs([['installed', `Installed (${apps.length})`], ['marketplace', `Marketplace (${(market || []).length})`]], tab, 'data-v5-atab', esc)}</div><div class="v5-card">${list.length ? list.map(a => { const exp = ui.expKey === `a:${a.slug}`, inst = have.has(a.slug); return `<div class="v5-srow" data-v5-exp="a:${esc(a.slug)}" role="button" tabindex="0" title="${esc(a.title || a.slug)}"><span class="v5-trunc">${esc(cleanLabel(a.title || a.slug))}</span><span class="v5-acts" style="flex:none">${tab === 'marketplace' && !inst ? `<button type="button" class="v5-qbtn" data-v5-install="${esc(a.slug)}">Install</button>` : `<span class="v5-meta">${inst && tab === 'marketplace' ? 'Installed' : (a.kind === 'addon' ? 'Add-on' : 'Interface')}</span>`}<span class="v5-chev">${CHEV}</span></span></div>${exp ? `<div class="v5-exp"><div>${esc(a.description || 'Hive workspace interface.')}</div><div class="v5-acts" style="margin-top:10px">${inst ? `<a class="v5-qbtn" href="/app/${esc(a.slug)}" target="_blank" rel="noopener">Open add-on ↗</a>` : ''}<span class="v5-meta">${esc(a.slug)}</span></div></div>` : ''}`; }).join('') : `<div class="v5-pad"><span class="v5-muted">${tab === 'marketplace' && !market ? 'Loading marketplace…' : 'No add-ons yet.'}</span></div>`}</div></div>`;
  } else if (ui.route === 'view') {
    const v = views.find(x => x.id === ui.viewId) || views[0], q = (ui.viewQuery || '').trim().toLowerCase(), lens = ui.viewLens === 'table' ? 'table' : 'list', items = (v?.items || []).filter(o => !q || `${o.title || ''} ${o.summary || ''} ${o.scope || ''}`.toLowerCase().includes(q)), list = !items.length ? '<div class="v5-card v5-pad"><span class="v5-muted">No items in this view yet.</span></div>' : lens === 'table' ? `<div class="v5-card"><table class="v5-tbl"><thead><tr><th>Title</th><th>Kind</th><th>Updated</th></tr></thead><tbody>${items.slice(0, 60).map(o => `<tr data-v5-exp="o:${o.id}"><td>${esc(cleanLabel(o.title || o.kind))}</td><td style="color:var(--muted)">${esc(prettySlug(o.kind))}</td><td class="v5-meta">${esc(agoS(now, o.updated))}</td></tr>`).join('')}</tbody></table></div>` : `<div class="v5-card">${items.slice(0, 60).map(o => v5Row(o.title || o.kind, `<span class="v5-meta">${esc(o.scope || agoS(now, o.updated))}</span>`, `data-v5-exp="o:${o.id}"`, esc) + (ui.expKey === `o:${o.id}` ? `<div class="v5-exp">${esc(o.data?.text || o.summary || JSON.stringify(o.data || {}, null, 2))}</div>` : '')).join('')}</div>`;
    main = `<div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><div class="v5-acts"><h1 class="v5-h1">${esc(v?.label || 'Views')}</h1><span class="v5-meta">${items.length}</span></div><div class="v5-acts"><input id="v5-view-q" class="v5-in" type="search" value="${esc(ui.viewQuery || '')}" placeholder="Filter ${esc((v?.label || '').toLowerCase())}…" aria-label="Filter view">${v5Tabs([['list', 'List'], ['table', 'Table']], lens, 'data-v5-vlens', esc)}<button type="button" class="v5-qbtn" data-v5-add-obj="1">+ New</button></div></div>${ui.addingObj ? `<form id="v5-add-obj-form" class="v5-acts" style="margin-bottom:14px;width:100%"><input id="v5-add-obj-inp" class="v5-in" style="flex:1" type="text" placeholder="Add to ${esc(v?.label || 'Views')}…" aria-label="New view item"><button type="submit" class="v5-pbtn">Create item</button></form>` : ''}${list}</div>`;
  } else if (ui.route === 'alwayson') {
    const pts = Array.from({ length: 7 }, (_, i) => { const d = 6 - i, s = now - (d + 1) * 864e5, e = now - d * 864e5; return { lbl: new Date(e).toLocaleDateString(undefined, { month: 'short', day: 'numeric' }), val: tasks.filter(t => t.updated >= s && t.updated < e).length }; }), maxV = Math.max(5, ...pts.map(p => p.val)), cs = pts.map((p, i) => ({ ...p, x: 40 + (i / 6) * 520, y: 140 - (p.val / maxV) * 120 }));
    main = `<div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">Always-On</h1><span class="v5-muted">${alwaysOn.length} active monitors</span></div><div class="v5-grid3" style="margin-bottom:22px">${alwaysOn.map(a => `<div class="v5-card v5-pad"><div class="v5-flex-sb" style="margin-bottom:8px"><span class="v5-h2">${esc(a.name || a.id)}</span><span class="v5-meta">${esc(a.status_label || a.status || 'Watching')}</span></div><div class="v5-muted">${esc(cleanLabel(a.summary || 'Monitoring workspace state'))}</div></div>`).join('')}</div><div class="v5-card v5-pad"><div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Tasks updated (7 days)</h2><span class="v5-meta">${pts.reduce((a, p) => a + p.val, 0)} total</span></div><svg viewBox="0 0 600 166" style="width:100%;height:166px;display:block" role="img" aria-label="7 day tasks chart"><line x1="40" y1="20" x2="560" y2="20" stroke="#23262f"/><line x1="40" y1="140" x2="560" y2="140" stroke="#353a47"/><polyline points="${cs.map(c => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(' ')}" fill="none" stroke="#5b9bf8" stroke-width="1.6"/>${cs.map(c => `<rect x="${(c.x - 3.5).toFixed(1)}" y="${(c.y - 3.5).toFixed(1)}" width="7" height="7" fill="#5b9bf8"/><text x="${c.x.toFixed(1)}" y="158" text-anchor="middle" fill="#6b7280" font-size="12" font-family="Inter,sans-serif">${esc(c.lbl)}</text>`).join('')}</svg></div></div>`;
  }
  let taskOverlayHtml = '';
  if (hasOverlay) {
    const ovT = tasks.find(x => +x.id === +ui.overlayTaskId);
    const ovHasLive = Boolean(ovT?.has_custom_view ?? ovT?.has_view);
    const ovPane = (ui.overlayTaskPane === 'live' && ovHasLive) ? 'live' : 'detail';
    const ovTitle = cleanLabel(ovT?.title || ovT?.session_title || 'Task');
    const ovSlug = canonicalProjectSlug(ovT?.project, regProjs);
    const ovAgent = ovT && ovT.assignee !== 'owner'
      ? (allAgents.find(a => a.key === sessionGroupKey(ovT)) || (isNamedProject(ovSlug) ? deriveProjectLead(ovSlug, state).leadAgent : null))
      : null;
    const ovBody = ovPane === 'live' && ovHasLive
      ? `<iframe class="v5-ov-frame" sandbox="allow-scripts allow-forms allow-downloads allow-modals allow-popups" src="/api/tasks/${ovT.id}/view?composer=1" title="${esc(ovT.title)}"></iframe>`
      : `<div class="v5-task-ov-inner">${renderTaskDetailBody(ovT, 'detail', { hasLive: ovHasLive, aprHtml: overlayApprovalHtml || '', outHtml: overlayOutcomeHtml ?? taskOutcomeHtml, errRecHtml: overlayErrorRecoveryHtml || taskErrorRecoveryHtml })}</div>`;
    const ovComp = ovT && ovT.assignee !== 'owner' && ovAgent
      ? renderSessComposer({ active: true, fus: overlayFollowUps ?? sessFollowUps, qs: overlayQuotes ?? sessQuotes, atts: overlayAttachments ?? sessAttachments, draft: overlayDraft ?? sessDraft })
      : '';
    const ovOwnerAct = ovT && ovT.assignee === 'owner' && ovT.status !== 'done'
      ? `<button type="button" class="v5-qbtn" data-v5-owner-done="${ovT.id}">Mark complete</button>`
      : '';
    taskOverlayHtml = `<div id="v5-task-overlay" class="v5-backdrop v5-task-backdrop" data-v5-close-task-overlay="backdrop" role="dialog" aria-modal="true" aria-label="${esc(ovTitle)}"><div class="v5-modal v5-task-modal"><header class="v5-task-ov-head"><div class="v5-task-ov-title">${ovT ? `<span class="${taskRowDotClass(ovT)}"></span>` : ''}<span class="v5-trunc" title="${esc(ovTitle)}">${esc(ovTitle)}</span></div><div class="v5-acts" style="flex:none">${ovHasLive ? v5Tabs([['detail', 'Task'], ['live', 'Live App']], ovPane, 'data-v5-ov-pane', esc) : ''}${ovOwnerAct}<button type="button" class="v5-qbtn v5-ov-close" data-v5-close-task-overlay="btn" aria-label="Close task overlay" title="Close (Esc)"><span aria-hidden="true">×</span><kbd class="v5-kbd">Esc</kbd></button></div></header><div class="v5-task-ov-body${ovPane === 'live' && ovHasLive ? ' is-live' : ''}">${ovBody}</div>${ovComp}</div></div>`;
  }
  const modal = ui.settingsOpen ? `<div class="v5-backdrop" data-v5-close-modal="backdrop" role="dialog" aria-modal="true" aria-label="Settings"><div class="v5-modal"><div class="v5-modal-head v5-flex-sb"><span class="v5-h2">Settings</span><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-close-modal="btn">Esc</button></div></div><div class="v5-modal-body">${settingsBodyHtml}</div></div></div>` : '';
  const toast = ui.toast ? `<div class="v5-toast" role="status"><div class="v5-flex-sb"><span class="v5-h2">${esc(ui.toast.title)}</span><button type="button" class="v5-qbtn" data-v5-toast-close="1">Dismiss</button></div>${ui.toast.detail ? `<div class="v5-muted">${esc(ui.toast.detail)}</div>` : ''}${ui.toast.cmd ? `<div class="v5-cmd">${esc(ui.toast.cmd)}</div>` : ''}<div class="v5-acts">${ui.toast.cmd ? '<button type="button" class="v5-pbtn" data-v5-copy-toast="1">Copy command</button>' : ''}${ui.toast.taskId ? `<button type="button" class="v5-qbtn" data-v5-agent-task="${ui.toast.taskId}">Open session</button>` : ''}</div></div>` : '';
  return `<div class="v5-shell${ui.drawerOpen ? ' drawer-open' : ''}"><div class="v5-mob-bar"><button type="button" class="v5-qbtn" style="min-height:36px" data-v5-drawer="1" aria-label="Open navigation">Menu</button><button type="button" class="v5-brand" data-v5-route="home"><img src="icon.png" alt=""><span>Hive</span></button><button type="button" class="v5-qbtn" style="min-height:36px" data-v5-cmd="1" aria-label="Search">⌘K</button></div><div class="v5-scrim" data-v5-drawer="0"></div>${rail}<div id="v5-main" class="v5-main">${main}</div></div><div id="v5-overlay-slot">${taskOverlayHtml}</div>${modal}${toast}`;
}

export function createCalmRailV5Controller(deps) {
  let market = null, root = null, markedVisitTaskId = 0, lastShellKey = '', lastOverlayKey = '';
  const sessionLogs = new Map(), sessionSubs = new Map(), sessionLoading = new Set(), subTranscripts = new Map();
  const sessDrafts = new Map(), sessFiles = new Map(), sessFollowUps = new Map(), sessQuotes = new Map();
  const ui = { route: 'home', projectSlug: '', projFilter: 'active', projQuery: '', agentKey: '', agentRepId: 0, agentTab: 'tasks', agentTaskFilter: 'all', openSubId: '', taskId: 0, taskPane: 'detail', overlayTaskId: 0, overlayTaskPane: 'detail', coachTab: 'schedule', viewId: 'notes', viewLens: 'list', viewQuery: '', addonsTab: 'installed', expKey: '', openAprId: '', homeDayTab: 'schedule', homeAllAct: false, homeAllDay: false, addingDay: false, addingProjOwner: false, editingOwnerId: 0, addingObj: false, showQuiet: false, settingsOpen: false, drawerOpen: false, doneSched: new Set(), toast: null };

  const ensureRoot = () => { if (typeof document === 'undefined') return null; root ||= document.getElementById('v5-root'); if (!root) { root = document.createElement('div'); root.id = 'v5-root'; document.body.append(root); bindRoot(); } return root; };
  const applyBody = () => { if (typeof document === 'undefined') return; document.body.classList.add('v5-on'); const r = ensureRoot(); if (r) r.hidden = false; };
  const setHash = h => { try { history.replaceState(null, '', h); } catch {} };
  const activeTaskId = () => Number(ui.overlayTaskId || (ui.route === 'task' ? ui.taskId : 0) || 0);
  const findAgent = (key = ui.agentKey, repId = ui.agentRepId) => {
    const st = deps.getState?.() || {}, list = deriveProjectAgents(st.tasks || [], st.projects || []);
    if (ui.overlayTaskId && !key && !repId) {
      const ovT = (st.tasks || []).find(x => +x.id === +ui.overlayTaskId);
      if (ovT && ovT.assignee !== 'owner') {
        const hit = list.find(a => a.key === sessionGroupKey(ovT)) || list.find(a => a.tasks.some(x => +x.id === +ui.overlayTaskId));
        if (hit) return hit;
        const sl = canonicalProjectSlug(ovT.project, st.projects || []);
        if (isNamedProject(sl)) { const la = deriveProjectLead(sl, st).leadAgent; if (la) return la; }
      }
    }
    return (key && list.find(a => a.key === key))
      || (repId ? list.find(a => a.tasks.some(x => +x.id === +repId)) : null)
      || (ui.route === 'agent' && isNamedProject(ui.projectSlug) ? deriveProjectLead(ui.projectSlug, st).leadAgent : null)
      || (ui.route === 'task' && ui.taskId ? list.find(a => a.tasks.some(x => +x.id === +ui.taskId)) : null)
      || null;
  };
  const leaveTaskId = (id, nextId = 0) => {
    const num = +id || 0;
    if (num && num !== +nextId) {
      deps.markTaskReadOnLeave?.(num);
      if (markedVisitTaskId === num) markedVisitTaskId = 0;
    }
  };
  const leaveCurrentTask = (nextTaskId = 0) => {
    if (ui.overlayTaskId) { leaveTaskId(ui.overlayTaskId, nextTaskId); ui.overlayTaskId = 0; ui.overlayTaskPane = 'detail'; }
    if (ui.route === 'task' && ui.taskId) leaveTaskId(ui.taskId, nextTaskId);
  };
  const markVisitReadIfNeeded = id => {
    const num = +id || 0;
    if (!num || markedVisitTaskId === num || !deps.byId?.().has(num)) return;
    markedVisitTaskId = num;
    deps.markTaskRead?.(num);
  };
  const buildHash = () => {
    if (ui.overlayTaskId > 0) return `#task=${ui.overlayTaskId}${ui.overlayTaskPane === 'live' ? '?tab=live' : ''}`;
    const p = new URLSearchParams();
    let base = '#';
    if (ui.route === 'task' && ui.taskId) {
      base = `#task=${ui.taskId}`;
      if (ui.taskPane === 'live') p.set('tab', 'live');
    } else if (ui.route === 'agent') {
      base = isNamedProject(ui.projectSlug) ? `#project/${encodeURIComponent(ui.projectSlug)}` : `#agent/${encodeURIComponent(ui.agentKey || '')}`;
      if (ui.agentTab && ui.agentTab !== 'tasks') p.set('tab', ui.agentTab);
      if (ui.agentTab === 'subagents' && ui.openSubId) p.set('sub', ui.openSubId);
    } else if (ui.route === 'project') {
      base = `#project/${encodeURIComponent(ui.projectSlug || 'general')}`;
    } else if (ui.route === 'view') {
      base = `#view/${encodeURIComponent(ui.viewId || 'notes')}`;
    } else if (ui.route !== 'home') {
      base = `#${ui.route}`;
    }
    const qs = p.toString();
    return qs ? `${base}?${qs}` : base;
  };
  const getMergedSubs = a => {
    if (!a) return [];
    const live = sessionSubs.get(a.key) || [];
    return isNamedProject(a.projectSlug) ? deriveProjectLead(a.projectSlug, deps.getState?.() || {}, live).secondarySubagents : sortSessionSubagents(live);
  };

  const loadSessionData = (key, repId, force = false) => {
    const id = Number(repId) || Number(findAgent(key)?.rep?.id || 0);
    if (!id || !key) return;
    if (sessionLoading.has(key)) return;
    const prevRows = sessionLogs.get(key) || [];
    if (!force && prevRows.length > 0 && sessionSubs.has(key)) return;
    const after = prevRows.length ? (Number(prevRows.at(-1)?.id) || 0) : 0;
    sessionLoading.add(key);
    deps.api(`/api/tasks/${id}?session=1&after=${after}`).then(r => {
      if (Array.isArray(r?.log)) {
        const cur = sessionLogs.get(key) || [];
        const seen = new Set(cur.map(x => x.id));
        const merged = after > 0 ? [...cur, ...r.log.filter(x => !seen.has(x.id))] : r.log;
        if (r?.delivery_state) reconcileLogDelivery(merged, r.delivery_state);
        sessionLogs.set(key, merged);
      } else if (!sessionLogs.has(key)) {
        sessionLogs.set(key, []);
      } else if (r?.delivery_state) {
        reconcileLogDelivery(sessionLogs.get(key), r.delivery_state);
      }
      if (Array.isArray(r?.subagents)) sessionSubs.set(key, sortSessionSubagents(r.subagents));
      else if (!sessionSubs.has(key)) sessionSubs.set(key, []);
      render(false);
    }).catch(() => {}).finally(() => { sessionLoading.delete(key); });
  };

  const loadSubTranscript = (key, repId, subId, subObj = null) => {
    const id = Number(repId) || Number(findAgent(key)?.rep?.id || 0);
    if (!id || !subId) return;
    const ck = `${key}:${subId}`, prev = subTranscripts.get(ck);
    subTranscripts.set(ck, { loading: !prev?.rows?.length, name: subObj?.name || prev?.name || 'Subagent', rows: prev?.rows || [], subagent: subObj || prev?.subagent || null });
    render(true);
    deps.api(`/api/tasks/${id}/subagent/${encodeURIComponent(subId)}`).then(r => {
      const sub = r?.subagent || subObj || prev?.subagent || {};
      const rows = Array.isArray(r?.log) ? r.log : [];
      subTranscripts.set(ck, { loading: false, name: sub.name || prev?.name || 'Subagent', rows, subagent: sub });
      render(true);
    }).catch(e => {
      subTranscripts.set(ck, { loading: false, name: subObj?.name || 'Subagent', rows: [{ id: 1, who: 'agent', text: e.message || 'Could not load subagent transcript.' }], subagent: subObj });
      render(true);
    });
  };

  const parseHash = () => {
    const h = String(globalThis.location?.hash || ''), [baseHash, qs = ''] = h.split('?'), params = new URLSearchParams(qs);
    const tm = baseHash.match(/(?:^#|&)task[=/](\d+)/), am = baseHash.match(/^#agent\/([^?&/]+)/), sm = baseHash.match(/(?:^#|&)session[=/](\d+)/), pm = baseHash.match(/^#project\/([^?&/]+)/), vm = baseHash.match(/^#view\/([^?&/]+)/);
    const ovTid = Number(params.get('task') || 0);
    ui.overlayTaskId = !tm && ovTid > 0 ? ovTid : 0;
    ui.overlayTaskPane = params.get('pane') === 'live' ? 'live' : 'detail';
    if (tm) { ui.route = 'task'; ui.taskId = +tm[1]; ui.taskPane = params.get('tab') === 'live' ? 'live' : 'detail'; }
    else if (am) {
      ui.route = 'agent'; ui.agentKey = decodeURIComponent(am[1]); ui.agentRepId = 0; ui.projectSlug = '';
      const tab = params.get('tab'); ui.agentTab = ['tasks', 'subagents', 'live', 'logs'].includes(tab) ? tab : 'tasks';
      ui.openSubId = params.get('sub') || '';
    }
    else if (sm) {
      ui.route = 'agent'; ui.agentRepId = +sm[1]; ui.projectSlug = '';
      const t = deps.byId?.().get(+sm[1]); ui.agentKey = t ? sessionGroupKey(t) : '';
      const tab = params.get('tab'); ui.agentTab = ['tasks', 'subagents', 'live', 'logs'].includes(tab) ? tab : 'tasks';
      ui.openSubId = '';
    }
    else if (pm) {
      const raw = decodeURIComponent(pm[1]), slug = raw === 'general' ? '' : canonicalProjectSlug(raw, deps.getState?.()?.projects || []);
      ui.projectSlug = slug;
      if (isNamedProject(slug)) {
        const lead = deriveProjectLead(slug, deps.getState?.() || {});
        ui.route = 'agent'; ui.agentKey = lead.leadAgent?.key || ''; ui.agentRepId = lead.leadAgent?.rep?.id || 0;
        const tab = params.get('tab'); ui.agentTab = ['tasks', 'subagents', 'live', 'logs'].includes(tab) ? tab : 'tasks';
        ui.openSubId = params.get('sub') || '';
      } else {
        ui.route = 'project';
      }
    }
    else if (vm) { ui.route = 'view'; ui.viewId = decodeURIComponent(vm[1]); }
    else if (baseHash === '#addons') ui.route = 'addons';
    else if (baseHash === '#alwayson') ui.route = 'alwayson';
    else if (baseHash === '#coach') ui.route = 'coach';
    else if (!baseHash || baseHash === '#') ui.route = 'home';
  };

  const loadTask = id => {
    deps.fetchOutcome?.(id);
    const t = deps.byId?.().get(+id);
    if (t && t.assignee !== 'owner') loadSessionData(sessionGroupKey(t), t.id, false);
  };
  const loadMarket = () => { if (!market) deps.api('/api/addons/marketplace').then(r => { market = r?.addons || []; render(); }).catch(() => { market = []; }); };

  const openProject = rawSlug => {
    leaveCurrentTask();
    const st = deps.getState?.() || {}, canon = canonicalProjectSlug(rawSlug, st.projects || []);
    ui.projectSlug = canon; ui.projQuery = ''; ui.drawerOpen = false; ui.addingProjOwner = false; ui.editingOwnerId = 0;
    if (isNamedProject(canon)) {
      const lead = deriveProjectLead(canon, st);
      ui.route = 'agent'; ui.agentKey = lead.leadAgent?.key || ''; ui.agentRepId = Number(lead.leadAgent?.rep?.id || 0);
      ui.agentTab = 'tasks'; ui.agentTaskFilter = 'all'; ui.openSubId = '';
      setHash(buildHash());
      if (lead.leadAgent) loadSessionData(lead.leadAgent.key, lead.leadAgent.rep.id, true);
    } else {
      ui.route = 'project';
      setHash(buildHash());
    }
    render(true);
  };

  const openAgent = (key, repId = 0, tab = 'tasks', subId = '') => {
    const a = findAgent(key, repId);
    const k = a?.key || key;
    if (!k) return;
    leaveCurrentTask();
    ui.route = 'agent'; ui.agentKey = k; ui.agentRepId = Number(a?.rep?.id || repId || 0);
    ui.agentTab = ['tasks', 'subagents', 'live', 'logs'].includes(tab) ? tab : 'tasks';
    ui.agentTaskFilter = 'all'; ui.openSubId = subId || ''; ui.drawerOpen = false; ui.addingProjOwner = false; ui.editingOwnerId = 0;
    if (a) ui.projectSlug = a.projectSlug;
    setHash(buildHash());
    loadSessionData(k, ui.agentRepId, true);
    if (ui.openSubId) {
      const s = getMergedSubs(a).find(x => String(x.id) === String(ui.openSubId));
      loadSubTranscript(k, ui.agentRepId, ui.openSubId, s);
    }
    render(true);
  };

  const openAgentForTask = (id, tab = 'tasks') => {
    const t = deps.byId?.().get(+id);
    if (!t) { leaveCurrentTask(); ui.route = 'agent'; ui.agentRepId = +id; ui.agentKey = ''; ui.projectSlug = ''; ui.agentTab = tab; ui.openSubId = ''; setHash(`#session=${+id}`); loadSessionData(`t:${+id}`, +id, true); return render(true); }
    if (t.assignee === 'owner') return openTaskOverlay(t.id);
    const canon = canonicalProjectSlug(t.project, deps.getState?.()?.projects || []);
    if (isNamedProject(canon)) {
      const lead = deriveProjectLead(canon, deps.getState?.() || {});
      if (lead.leadAgent) return openAgent(lead.leadAgent.key, lead.leadAgent.rep.id, tab);
    }
    return openAgent(sessionGroupKey(t), t.id, tab);
  };

  const openTaskOverlay = id => {
    const num = +id || 0;
    if (!num) return;
    if (ui.overlayTaskId && +ui.overlayTaskId !== num) leaveTaskId(ui.overlayTaskId, num);
    ui.overlayTaskId = num; ui.overlayTaskPane = 'detail'; ui.drawerOpen = false;
    if (markedVisitTaskId === num) markedVisitTaskId = 0;
    setHash(buildHash());
    markVisitReadIfNeeded(num);
    loadTask(num);
    render(true, { overlayOnly: true });
  };

  const closeTaskOverlay = () => {
    if (!ui.overlayTaskId) return;
    const prevId = ui.overlayTaskId;
    leaveTaskId(prevId, 0);
    ui.overlayTaskId = 0; ui.overlayTaskPane = 'detail';
    setHash(buildHash());
    render(true, { overlayOnly: true });
  };

  const openTask = id => {
    const num = +id || 0;
    if (!num) return;
    if (ui.route === 'task') {
      leaveTaskId(ui.taskId, num);
      const t = deps.byId().get(num);
      ui.taskId = num; ui.taskPane = 'detail'; ui.drawerOpen = false;
      if (t) {
        ui.projectSlug = canonicalProjectSlug(t.project, deps.getState()?.projects || []);
        if (t.assignee !== 'owner') { ui.agentKey = sessionGroupKey(t); ui.agentRepId = num; }
      }
      if (markedVisitTaskId === num) markedVisitTaskId = 0;
      setHash(buildHash());
      markVisitReadIfNeeded(num);
      loadTask(num);
      render(true);
      return;
    }
    openTaskOverlay(num);
  };

  const openSubagent = (idOrIdx, agentKey = ui.agentKey, repId = ui.agentRepId) => {
    const a = findAgent(agentKey, repId) || (activeTaskId() ? findAgent('', activeTaskId()) : null);
    const k = a?.key || agentKey, rid = Number(a?.rep?.id || repId || activeTaskId() || 0);
    if (!k) return;
    const subs = getMergedSubs(a);
    const s = typeof idOrIdx === 'number' ? subs[idOrIdx] : subs.find(x => String(x.id) === String(idOrIdx) || String(x.name || '').toLowerCase() === String(idOrIdx || '').toLowerCase());
    const sid = s?.id || (typeof idOrIdx === 'string' ? idOrIdx : '');
    if (!sid) return openAgent(k, rid, 'subagents');
    openAgent(k, rid, 'subagents', sid);
  };

  const followUpTask = id => {
    const t = deps.byId?.().get(+id);
    if (!t) return;
    const k = sessionGroupKey(t), list = sessFollowUps.get(k) || [];
    const exists = list.some(x => x.id === +t.id);
    if (exists) sessFollowUps.set(k, list.filter(x => x.id !== +t.id));
    else { list.push({ id: +t.id, title: cleanLabel(t.title || `Task #${t.id}`) }); sessFollowUps.set(k, list); }
    if (ui.overlayTaskId && +ui.overlayTaskId === +t.id) render(true, { overlayOnly: true });
    else if (ui.route === 'task' && +ui.taskId === +t.id) render(true);
    else openAgent(k, t.id, 'tasks');
    if (!exists) setTimeout(() => root?.querySelector('#v5-session-inp')?.focus?.(), 0);
  };

  const quoteText = snippet => {
    const clean = String(snippet || '').trim();
    if (!clean || (ui.route !== 'task' && ui.route !== 'agent' && !ui.overlayTaskId)) return false;
    const a = findAgent(); if (!a) return false;
    const list = sessQuotes.get(a.key) || [];
    list.push(clean);
    sessQuotes.set(a.key, list);
    render(true, ui.overlayTaskId ? { overlayOnly: true } : {});
    setTimeout(() => root?.querySelector('#v5-session-inp')?.focus?.(), 0);
    return true;
  };

  const addSessionFiles = (key, fileList) => {
    if (!key || !fileList?.length) return;
    const arr = sessFiles.get(key) || [];
    for (const file of fileList) {
      if (file.size > MAX_ATTACHMENT) { ui.toast = { title: 'File too large', detail: `${file.name}: attachments must be 25 MB or smaller.` }; continue; }
      const preview = file.type?.startsWith('image/') && typeof URL?.createObjectURL === 'function' ? URL.createObjectURL(file) : null;
      arr.push({ file, name: file.name || 'Attachment', preview, path: '' });
    }
    sessFiles.set(key, arr);
    render(true, ui.overlayTaskId ? { overlayOnly: true } : {});
  };

  const uploadSessionFiles = async batch => {
    const lines = [];
    for (const item of batch) {
      if (!item.path) {
        const data = await new Promise((resolve, reject) => {
          const r = new FileReader();
          r.onload = () => resolve(String(r.result || '').split(',')[1] || '');
          r.onerror = () => reject(new Error(`Could not read ${item.name}`));
          r.readAsDataURL(item.file);
        });
        const res = await deps.api(`/api/files?name=${encodeURIComponent(item.name)}`, { data });
        if (!res?.path) throw new Error(`Could not upload ${item.name}`);
        item.path = res.path;
      }
      lines.push(`Attachment: ${item.path}`);
    }
    return lines.join('\n');
  };

  const doTransfer = async (id, target, btn) => {
    if (btn) { btn.disabled = true; btn.textContent = 'Transferring…'; }
    try {
      const t = deps.byId().get(+id), r = await deps.api(`/api/sessions/${id}/transfer`, { target, task_id: +id, agent_id: Number(t?.agent_id || 0) }), cmd = r?.command || r?.resume_command || r?.cmd || '';
      ui.toast = { title: target === 'hive' ? 'Transferred to Hive' : 'Ready to resume externally', detail: r?.message || r?.summary || (cmd ? 'Run this command to continue:' : 'Session transfer completed.'), cmd, taskId: Number(r?.task_id || r?.session_id || 0) };
      deps.tick?.();
    } catch (e) { ui.toast = { title: 'Transfer unavailable', detail: e.message || 'Could not transfer session.' }; }
    render(true);
  };

  function bindRoot() {
    root.addEventListener('click', async e => {
      const curTid = activeTaskId();
      const opt = e.target.closest('#inline-decision [data-option]'); if (opt && curTid) { e.stopPropagation(); return globalThis.answerClarify?.(curTid, +opt.dataset.option); }
      const subCard = e.target.closest('.sub-live-card');
      if (subCard && curTid) {
        e.stopPropagation();
        const nm = subCard.querySelector('strong')?.textContent?.trim() || '';
        const t = deps.byId?.().get(curTid);
        if (t) {
          const k = sessionGroupKey(t), a = findAgent(k, t.id), subs = getMergedSubs(a);
          const hit = subs.find(s => String(s.name || '').trim().toLowerCase() === nm.toLowerCase()) || subs.find(isSubWorking) || subs[0];
          return openSubagent(hit ? hit.id : nm, k, t.id);
        }
      }
      const b = e.target.closest('[data-v5-close-task-overlay],[data-v5-ov-pane],[data-v5-route],[data-v5-proj],[data-v5-view],[data-v5-agent],[data-v5-agent-task],[data-v5-task],[data-v5-apr],[data-v5-pfilt],[data-v5-tpane],[data-v5-atab-sess],[data-v5-atfilt],[data-v5-sub-id],[data-v5-sub-back],[data-v5-sub-refresh],[data-v5-sess-pause],[data-v5-sess-resume],[data-v5-sess-rename],[data-v5-sess-retire],[data-v5-attach],[data-v5-att-preview],[data-v5-att-rm],[data-v5-fu-rm],[data-v5-q-rm],[data-v5-task-resume],[data-v5-ctab],[data-v5-atab],[data-v5-vlens],[data-v5-daytab],[data-v5-exp],[data-v5-install],[data-v5-transfer],[data-v5-sched],[data-v5-owner-done],[data-v5-owner-edit],[data-v5-owner-edit-cancel],[data-v5-add-proj-owner],[data-v5-drawer],[data-v5-cmd],[data-v5-settings],[data-v5-close-modal],[data-v5-quiet],[data-v5-more-act],[data-v5-more-day],[data-v5-add-day],[data-v5-add-obj],[data-v5-toast-close],[data-v5-copy-toast]'); if (!b) return;
      const d = b.dataset;
      if (d.v5CloseTaskOverlay) { if (d.v5CloseTaskOverlay === 'backdrop' && e.target !== b) return; e.preventDefault(); e.stopPropagation(); return closeTaskOverlay(); }
      if (d.v5OvPane) { e.stopPropagation(); ui.overlayTaskPane = d.v5OvPane; setHash(buildHash()); loadTask(ui.overlayTaskId); return render(true, { overlayOnly: true }); }
      if (d.v5Install) { e.stopPropagation(); b.disabled = true; b.textContent = 'Installing…'; try { await deps.api('/api/addons/install', { slug: d.v5Install }); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Install failed', detail: err.message }; } return render(true); }
      if (d.v5Route) { leaveCurrentTask(); ui.route = d.v5Route; ui.drawerOpen = false; ui.editingOwnerId = 0; setHash(buildHash()); if (ui.route === 'addons') loadMarket(); }
      else if (d.v5Proj !== undefined) return openProject(d.v5Proj);
      else if (d.v5View) { leaveCurrentTask(); ui.route = 'view'; ui.viewId = d.v5View; ui.viewQuery = ''; ui.expKey = ''; ui.drawerOpen = false; setHash(buildHash()); }
      else if (d.v5Agent) return openAgent(d.v5Agent, +d.v5AgentTask || 0);
      else if (d.v5AgentTask) return openAgentForTask(+d.v5AgentTask);
      else if (d.v5Task) return openTask(d.v5Task);
      else if (d.v5Apr) ui.openAprId = ui.openAprId === d.v5Apr ? '' : d.v5Apr;
      else if (d.v5Pfilt) ui.projFilter = d.v5Pfilt;
      else if (d.v5Tpane) { ui.taskPane = d.v5Tpane; setHash(buildHash()); loadTask(ui.taskId); }
      else if (d.v5AtabSess) {
        ui.agentTab = d.v5AtabSess; ui.openSubId = '';
        const a = findAgent(); if (a) { setHash(buildHash()); if (ui.agentTab === 'logs' || ui.agentTab === 'subagents') loadSessionData(a.key, a.rep.id, true); }
      }
      else if (d.v5Atfilt) ui.agentTaskFilter = d.v5Atfilt;
      else if (d.v5SubId) { return openSubagent(d.v5SubId); }
      else if (d.v5SubBack) { ui.openSubId = ''; setHash(buildHash()); }
      else if (d.v5SubRefresh) {
        const a = findAgent();
        if (a && ui.openSubId) {
          const s = getMergedSubs(a).find(x => String(x.id) === String(ui.openSubId));
          return loadSubTranscript(a.key, a.rep.id, ui.openSubId, s);
        }
      }
      else if (d.v5SessPause) { b.closest('details')?.removeAttribute('open'); await deps.pauseTask?.(+d.v5SessPause); return render(true); }
      else if (d.v5SessResume) { b.closest('details')?.removeAttribute('open'); await deps.resumeTask?.(+d.v5SessResume); return render(true); }
      else if (d.v5SessRename) { b.closest('details')?.removeAttribute('open'); const a = findAgent(); await deps.renameSession?.(+d.v5SessRename, a?.title || ''); return render(true); }
      else if (d.v5SessRetire) { b.closest('details')?.removeAttribute('open'); await deps.retireTask?.(+d.v5SessRetire); return render(true); }
      else if (d.v5TaskResume) { await deps.resumeTask?.(+d.v5TaskResume); return render(true, ui.overlayTaskId ? { overlayOnly: true } : {}); }
      else if (d.v5Attach) { root.querySelector('#v5-session-files')?.click(); return; }
      else if (d.v5AttPreview !== undefined) {
        const a = findAgent(), item = a ? (sessFiles.get(a.key) || [])[+d.v5AttPreview] : null;
        if (item?.preview) deps.openLightbox?.(item.preview, item.name || 'Image');
        return;
      }
      else if (d.v5AttRm !== undefined) {
        const a = findAgent();
        if (a) {
          const arr = sessFiles.get(a.key) || [], idx = +d.v5AttRm, rem = arr[idx];
          if (rem?.preview) URL.revokeObjectURL?.(rem.preview);
          arr.splice(idx, 1); sessFiles.set(a.key, arr);
        }
        if (ui.overlayTaskId) return render(true, { overlayOnly: true });
      }
      else if (d.v5FuRm !== undefined) {
        const a = findAgent();
        if (a) sessFollowUps.set(a.key, (sessFollowUps.get(a.key) || []).filter(x => x.id !== +d.v5FuRm));
        if (ui.overlayTaskId) return render(true, { overlayOnly: true });
      }
      else if (d.v5QRm !== undefined) {
        const a = findAgent();
        if (a) { const arr = [...(sessQuotes.get(a.key) || [])]; arr.splice(+d.v5QRm, 1); sessQuotes.set(a.key, arr); }
        if (ui.overlayTaskId) return render(true, { overlayOnly: true });
      }
      else if (d.v5Ctab) ui.coachTab = d.v5Ctab;
      else if (d.v5Atab) { ui.addonsTab = d.v5Atab; if (ui.addonsTab === 'marketplace') loadMarket(); }
      else if (d.v5Vlens) ui.viewLens = d.v5Vlens;
      else if (d.v5Daytab) ui.homeDayTab = d.v5Daytab;
      else if (d.v5Exp) { if (e.target.closest('a')) return; ui.expKey = ui.expKey === d.v5Exp ? '' : d.v5Exp; }
      else if (d.v5Transfer) return doTransfer(d.v5Transfer, d.v5Target, b);
      else if (d.v5Sched !== undefined) { const i = +d.v5Sched; ui.doneSched.has(i) ? ui.doneSched.delete(i) : ui.doneSched.add(i); }
      else if (d.v5OwnerDone) {
        e.stopPropagation();
        const oid = +d.v5OwnerDone;
        try {
          await deps.api(`/api/tasks/${oid}/complete`, {});
          if (ui.overlayTaskId === oid) closeTaskOverlay();
          await deps.tick?.();
        } catch (err) { ui.toast = { title: 'Could not complete', detail: err.message }; }
      }
      else if (d.v5OwnerEdit) { e.stopPropagation(); ui.editingOwnerId = +d.v5OwnerEdit; render(true); return root.querySelector('#v5-edit-owner-inp')?.focus(); }
      else if (d.v5OwnerEditCancel) { e.stopPropagation(); ui.editingOwnerId = 0; }
      else if (d.v5AddProjOwner) { ui.addingProjOwner = !ui.addingProjOwner; render(true); return root.querySelector('#v5-add-proj-owner-inp')?.focus(); }
      else if (d.v5Drawer !== undefined) ui.drawerOpen = d.v5Drawer === '1' ? !ui.drawerOpen : false;
      else if (d.v5Cmd) return deps.openSearch?.();
      else if (d.v5Settings) { ui.settingsOpen = true; ui.drawerOpen = false; deps.ensureSettingsData?.(); }
      else if (d.v5CloseModal) { if (d.v5CloseModal === 'backdrop' && e.target !== b) return; ui.settingsOpen = false; }
      else if (d.v5Quiet) ui.showQuiet = !ui.showQuiet;
      else if (d.v5MoreAct) ui.homeAllAct = !ui.homeAllAct;
      else if (d.v5MoreDay) ui.homeAllDay = !ui.homeAllDay;
      else if (d.v5AddDay) { ui.addingDay = !ui.addingDay; render(true); return root.querySelector('#v5-add-day-inp')?.focus(); }
      else if (d.v5AddObj) { ui.addingObj = !ui.addingObj; render(true); return root.querySelector('#v5-add-obj-inp')?.focus(); }
      else if (d.v5ToastClose) ui.toast = null;
      else if (d.v5CopyToast) { navigator.clipboard?.writeText(ui.toast?.cmd || '').then(() => { b.textContent = 'Copied'; setTimeout(() => { if (b.isConnected) b.textContent = 'Copy command'; }, 1400); }); return; }
      render(true);
    });
    root.addEventListener('change', e => {
      if (e.target.id === 'v5-session-files') {
        const a = findAgent();
        if (a && e.target.files?.length) addSessionFiles(a.key, [...e.target.files]);
        e.target.value = '';
      }
    });
    root.addEventListener('paste', e => {
      if (ui.route !== 'agent' && ui.route !== 'task' && !ui.overlayTaskId) return;
      const a = findAgent(); if (!a) return;
      const cd = e.clipboardData;
      const files = cd?.files?.length ? [...cd.files] : [...(cd?.items || [])].filter(i => i.kind === 'file').map(i => i.getAsFile?.()).filter(Boolean);
      if (files.length) { e.preventDefault(); addSessionFiles(a.key, files); }
    });
    root.addEventListener('dragover', e => { if ((ui.route === 'agent' || ui.route === 'task' || ui.overlayTaskId) && Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } });
    root.addEventListener('drop', e => {
      if ((ui.route !== 'agent' && ui.route !== 'task' && !ui.overlayTaskId) || !e.dataTransfer?.files?.length) return;
      const a = findAgent(); if (!a) return;
      e.preventDefault(); addSessionFiles(a.key, [...e.dataTransfer.files]);
    });
    root.addEventListener('input', e => {
      if (e.target.id === 'v5-proj-q') { ui.projQuery = e.target.value; render(true); }
      else if (e.target.id === 'v5-view-q') { ui.viewQuery = e.target.value; render(true); }
      else if (e.target.id === 'v5-session-inp') { const a = findAgent(); if (a) sessDrafts.set(a.key, e.target.value); }
    });
    root.addEventListener('submit', async e => {
      e.preventDefault(); const fid = e.target.id, inp = e.target.querySelector('input[type=text],input:not([type=file])'), val = inp?.value.trim() || '';
      try {
        if (fid === 'v5-home-composer') {
          if (!val) return;
          inp.value = '';
          const s = await deps.api('/api/sessions', { prompt: val, node: 'dashboard' });
          await deps.tick?.();
          if (s?.id) return openAgentForTask(s.id);
        }
        else if (fid === 'v5-lead-start-composer') {
          if (!val || !ui.projectSlug) return;
          inp.value = '';
          const s = await deps.api('/api/sessions', { prompt: val, project: ui.projectSlug, node: 'dashboard' });
          await deps.tick?.();
          if (s?.id) return openProject(ui.projectSlug);
        }
        else if (fid === 'v5-session-composer') {
          const a = findAgent(); if (!a) return;
          const batch = [...(sessFiles.get(a.key) || [])], fus = [...(sessFollowUps.get(a.key) || [])], qs = [...(sessQuotes.get(a.key) || [])];
          if (!val && !batch.length && !qs.length) return;
          if (inp) inp.value = '';
          sessDrafts.set(a.key, '');
          sessFiles.set(a.key, []);
          sessFollowUps.set(a.key, []);
          sessQuotes.set(a.key, []);
          render(true, ui.overlayTaskId ? { overlayOnly: true } : {});
          try {
            const attText = batch.length ? await uploadSessionFiles(batch) : '';
            const fuPrefix = fus.map(x => `> Follow up on “${x.title}”`).join('\n');
            const qPrefix = qs.map(q => String(q).split('\n').map(l => l ? `> ${l}` : '>').join('\n')).join('\n\n');
            const body = [fuPrefix, qPrefix, val, attText].filter(Boolean).join('\n\n');
            const targetId = activeTaskId() || a.rep.id;
            const payload = { text: body, ...(fus[0]?.id ? { follows_up_task_id: fus[0].id } : {}) };
            await deps.api(`/api/tasks/${targetId}/message`, payload);
            for (const item of batch) if (item.preview) URL.revokeObjectURL?.(item.preview);
            await deps.tick?.();
            loadSessionData(a.key, a.rep.id, true);
          } catch (err) {
            sessDrafts.set(a.key, val);
            sessFiles.set(a.key, batch);
            sessFollowUps.set(a.key, fus);
            sessQuotes.set(a.key, qs);
            ui.toast = { title: 'Could not send message', detail: err.message };
          }
        }
        else if (fid === 'v5-decision-reply' && activeTaskId()) {
          if (!val) return;
          inp.value = '';
          await deps.api(`/api/tasks/${activeTaskId()}/clarify`, { choice: val, answer: val, note: val });
          await deps.tick?.();
        }
        else if (fid === 'v5-add-day-form') { if (!val) return; inp.value = ''; ui.addingDay = false; await deps.api('/api/tasks', { title: val, assignee: 'owner', estimated_mins: 30 }); await deps.tick?.(); }
        else if (fid === 'v5-add-proj-owner-form') { if (!val) return; inp.value = ''; ui.addingProjOwner = false; await deps.api('/api/tasks', { title: val, assignee: 'owner', project: ui.projectSlug || '', estimated_mins: 30 }); await deps.tick?.(); }
        else if (fid === 'v5-edit-owner-form') { const oid = +e.target.dataset.v5EditOwnerId || ui.editingOwnerId; if (!val || !oid) return; ui.editingOwnerId = 0; await deps.api(`/api/tasks/${oid}/config`, { title: val, resume: false }); await deps.tick?.(); }
        else if (fid === 'v5-add-obj-form') { if (!val) return; inp.value = ''; ui.addingObj = false; const v = deriveViews(deps.getState()).find(x => x.id === ui.viewId); await deps.api('/api/objects', { kind: v?.kinds?.[0] || 'note', title: val, data: { text: val } }); await deps.tick?.(); }
        else if (fid === 'v5-coach-reply') { if (!val) return; inp.value = ''; await deps.api('/api/life/action', { kind: 'coach_turn', instruction: val }, 'POST', { idempotent: true }); await deps.tick?.(); }
      } catch (err) { ui.toast = { title: 'Action failed', detail: err.message }; }
      render(true);
    });
  }

  function render(force = false, opts = {}) {
    applyBody(); if (!root) return;
    const ae = document.activeElement, fid = root.contains(ae) && ['INPUT', 'TEXTAREA'].includes(ae?.tagName) ? ae.id : '';
    const shellKey = ui.route === 'task' ? `task:${ui.taskId}:${ui.taskPane}` : ui.route === 'agent' ? `agent:${ui.agentKey}:${ui.projectSlug}:${ui.agentTab}:${ui.openSubId}` : `${ui.route}:${ui.projectSlug}:${ui.viewId}`;
    const overlayKey = `${ui.overlayTaskId}:${ui.overlayTaskPane}`;
    const sameShell = shellKey === lastShellKey && Boolean(root.querySelector('.v5-shell'));
    const sameOverlay = overlayKey === lastOverlayKey;
    const keepComposerLive = !force && sameShell && fid === 'v5-session-inp' && Boolean(root.querySelector('.v5-composer-dock'));
    if (!force && !keepComposerLive && ((fid && (fid.startsWith('sr-inp-') || fid === 'v5-compose-inp' || fid === 'v5-session-inp' || fid === 'v5-decision-inp' || fid === 'v5-coach-inp' || fid === 'v5-edit-owner-inp' || fid === 'v5-add-proj-owner-inp' || fid === 'v5-lead-start-inp')) || root.querySelector('.ov-menu[open]'))) return;
    const ss = fid ? ae.selectionStart : 0, se = fid ? ae.selectionEnd : 0;
    const bgScrollEl = root.querySelector('.v5-agent-scroll') || root.querySelector('#v5-main');
    const bgTop = bgScrollEl?.scrollTop || 0;
    const ovScrollEl = root.querySelector('.v5-task-ov-body');
    const ovTop = ovScrollEl?.scrollTop || 0;
    const st = deps.getState(), projects = deriveProjects(st), views = deriveViews(st);
    let taskOutcomeHtml = '', approvalBannerHtml = '', agentLogsHtml = '', agentSubagents = [], openSubTranscript = null, sessFollowUpsList = [], sessQuotesList = [], sessAttList = [], sessDraftStr = '', taskErrorRecoveryHtml = '', coachLogs = '';
    let overlayOutcomeHtml = null, overlayApprovalHtml = '', overlayErrorRecoveryHtml = '', ovFu = null, ovQ = null, ovAtt = null, ovDraft = null;
    if (ui.route === 'home' && ui.openAprId) { const a = (st.approvals || []).find(x => x.id === ui.openAprId); if (a) approvalBannerHtml = deps.renderApprovals([a]); else ui.openAprId = ''; }
    if (ui.route === 'agent') {
      const a = findAgent();
      if (a) {
        if (!ui.agentKey) ui.agentKey = a.key;
        const tIds = new Set(a.tasks.map(x => +x.id)), aIds = new Set(a.tasks.map(x => +x.agent_id).filter(n => n > 0));
        const aps = (st.approvals || []).filter(ap => tIds.has(+ap.task_id) || aIds.has(+ap.agent_id));
        approvalBannerHtml = aps.length ? deps.renderApprovals(aps) : '';
        agentSubagents = sessionSubs.get(a.key) || [];
        if (ui.agentTab === 'logs') agentLogsHtml = deps.renderSessionLogs ? deps.renderSessionLogs(sessionLogs.get(a.key) || [], a.rep) : '';
        if (ui.agentTab === 'subagents' && ui.openSubId) {
          const rec = subTranscripts.get(`${a.key}:${ui.openSubId}`);
          if (rec) openSubTranscript = { loading: rec.loading, name: rec.name, html: deps.renderSubagentLogs ? deps.renderSubagentLogs(rec.rows, rec.name, rec.subagent) : '' };
        }
        sessFollowUpsList = sessFollowUps.get(a.key) || [];
        sessQuotesList = sessQuotes.get(a.key) || [];
        sessAttList = sessFiles.get(a.key) || [];
        sessDraftStr = sessDrafts.get(a.key) || '';
      }
    }
    if (ui.route === 'task' && ui.taskId) {
      const t = (st.tasks || []).find(x => +x.id === +ui.taskId);
      if (t) {
        const aps = (st.approvals || []).filter(a => +a.task_id === t.id || (t.agent_id > 0 && +a.agent_id === +t.agent_id));
        approvalBannerHtml = aps.length ? deps.renderApprovals(aps) : '';
        const subs = t.assignee !== 'owner' ? (sessionSubs.get(sessionGroupKey(t)) || []) : [];
        taskOutcomeHtml = deps.renderTaskOutcome(t, subs);
        if (t.status === 'needs' && isNeedsError(t) && deps.renderErrorRecovery) taskErrorRecoveryHtml = deps.renderErrorRecovery(t);
        const a = findAgent();
        if (a) {
          sessFollowUpsList = sessFollowUps.get(a.key) || [];
          sessQuotesList = sessQuotes.get(a.key) || [];
          sessAttList = sessFiles.get(a.key) || [];
          sessDraftStr = sessDrafts.get(a.key) || '';
        }
      }
    }
    if (ui.overlayTaskId > 0) {
      const t = (st.tasks || []).find(x => +x.id === +ui.overlayTaskId);
      if (t) {
        const aps = (st.approvals || []).filter(a => +a.task_id === t.id || (t.agent_id > 0 && +a.agent_id === +t.agent_id));
        overlayApprovalHtml = aps.length ? deps.renderApprovals(aps) : '';
        const subs = t.assignee !== 'owner' ? (sessionSubs.get(sessionGroupKey(t)) || []) : [];
        overlayOutcomeHtml = deps.renderTaskOutcome(t, subs);
        if (t.status === 'needs' && isNeedsError(t) && deps.renderErrorRecovery) overlayErrorRecoveryHtml = deps.renderErrorRecovery(t);
        const a = findAgent();
        if (a) { ovFu = sessFollowUps.get(a.key) || []; ovQ = sessQuotes.get(a.key) || []; ovAtt = sessFiles.get(a.key) || []; ovDraft = sessDrafts.get(a.key) || ''; }
      } else {
        overlayOutcomeHtml = '';
      }
    }
    if (ui.route === 'coach' && ui.coachTab === 'logs') coachLogs = deps.renderCoachLogs?.() || '';
    const nextHtml = renderCalmRailShellHtml({
      state: st, ui, projects, views, market,
      taskOutcomeHtml, settingsBodyHtml: ui.settingsOpen ? deps.renderSettingsBody() : '',
      approvalBannerHtml, agentLogsHtml, agentSubagents, openSubTranscript,
      sessFollowUps: sessFollowUpsList, sessQuotes: sessQuotesList, sessAttachments: sessAttList, sessDraft: sessDraftStr,
      taskErrorRecoveryHtml, coachLogsHtml: coachLogs,
      overlayOutcomeHtml, overlayApprovalHtml, overlayErrorRecoveryHtml,
      overlayFollowUps: ovFu, overlayQuotes: ovQ, overlayAttachments: ovAtt, overlayDraft: ovDraft, esc: deps.esc,
    });
    const ovSlot = root.querySelector('#v5-overlay-slot');
    if (opts.overlayOnly && sameShell && ovSlot) {
      const tpl = document.createElement('template');
      tpl.innerHTML = nextHtml;
      const nxtSlot = tpl.content.querySelector('#v5-overlay-slot');
      if (nxtSlot) ovSlot.innerHTML = nxtSlot.innerHTML;
      const bgDock = root.querySelector('.v5-shell .v5-composer-dock'), nxtBgDock = tpl.content.querySelector('.v5-shell .v5-composer-dock');
      if (bgDock && nxtBgDock) bgDock.outerHTML = nxtBgDock.outerHTML;
      for (const row of root.querySelectorAll('.v5-shell [data-v5-task]')) {
        const nxtRow = tpl.content.querySelector(`.v5-shell [data-v5-task="${row.dataset.v5Task}"]`);
        if (nxtRow && row.className !== nxtRow.className) row.className = nxtRow.className;
        const dCur = row.querySelector('.v5-dot'), dNxt = nxtRow?.querySelector('.v5-dot');
        if (dCur && dNxt && dCur.className !== dNxt.className) dCur.className = dNxt.className;
      }
      lastOverlayKey = overlayKey;
      const nxtOv = root.querySelector('.v5-task-ov-body');
      if (nxtOv && sameOverlay) nxtOv.scrollTop = ovTop;
      return;
    }
    if (keepComposerLive) {
      const tpl = document.createElement('template');
      tpl.innerHTML = nextHtml;
      const sels = ui.overlayTaskId > 0 ? ['#v5-rail', '.v5-sub-bar', '.v5-agent-scroll', '.v5-task-ov-body'] : ['#v5-rail', '.v5-sub-bar', '.v5-agent-scroll'];
      for (const sel of sels) {
        const curEl = root.querySelector(sel), nxtEl = tpl.content.querySelector(sel);
        if (curEl && nxtEl) curEl.innerHTML = nxtEl.innerHTML;
      }
      const nextBg = root.querySelector('.v5-agent-scroll') || root.querySelector('#v5-main');
      if (nextBg) nextBg.scrollTop = bgTop;
      const nextOv = root.querySelector('.v5-task-ov-body');
      if (nextOv && sameOverlay) nextOv.scrollTop = ovTop;
      return;
    }
    root.innerHTML = nextHtml;
    lastShellKey = shellKey; lastOverlayKey = overlayKey;
    const nextBg = root.querySelector('.v5-agent-scroll') || root.querySelector('#v5-main');
    if (nextBg && sameShell) nextBg.scrollTop = bgTop;
    const nextOv = root.querySelector('.v5-task-ov-body');
    if (nextOv && sameOverlay) nextOv.scrollTop = ovTop;
    if (fid && (sameShell || sameOverlay)) { const nxt = root.querySelector(`#${CSS.escape(fid)}`); if (nxt) { nxt.focus(); try { nxt.setSelectionRange(ss, se); } catch {} } }
  }

  if (typeof document !== 'undefined') document.addEventListener('keydown', e => {
    if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key === ',') { e.preventDefault(); ui.settingsOpen = !ui.settingsOpen; if (ui.settingsOpen) deps.ensureSettingsData?.(); render(true); }
    else if (e.key === 'Escape') {
      if (document.querySelector('dialog[open]')) return;
      if (ui.settingsOpen) { e.preventDefault(); ui.settingsOpen = false; render(true); }
      else if (ui.overlayTaskId) { e.preventDefault(); closeTaskOverlay(); }
      else if (ui.editingOwnerId) { e.preventDefault(); ui.editingOwnerId = 0; render(true); }
      else if (ui.drawerOpen) { e.preventDefault(); ui.drawerOpen = false; render(true); }
    }
  });
  parseHash(); applyBody();
  return {
    isActive: () => true,
    render,
    openTask,
    openTaskOverlay,
    closeTaskOverlay,
    openProject,
    openAgent,
    openAgentForTask,
    openSubagent,
    followUpTask,
    quoteText,
    getTaskId: () => activeTaskId(),
    getFollowUpsFor: t => (t ? (sessFollowUps.get(sessionGroupKey(t)) || []) : []),
    openSettings: () => { ui.settingsOpen = true; ui.drawerOpen = false; deps.ensureSettingsData?.(); render(true); },
    openRoute: r => { leaveCurrentTask(); ui.route = r; ui.drawerOpen = false; setHash(buildHash()); if (r === 'addons') loadMarket(); render(true); },
    openView: id => { leaveCurrentTask(); ui.route = 'view'; ui.viewId = id; ui.drawerOpen = false; setHash(buildHash()); render(true); },
    sync: () => {
      if (ui.route === 'agent') {
        const a = findAgent();
        if (a) {
          if (!ui.agentKey) { ui.agentKey = a.key; ui.agentRepId = a.rep.id; }
          loadSessionData(a.key, a.rep.id, true);
          if (ui.agentTab === 'subagents' && ui.openSubId) {
            const curS = getMergedSubs(a).find(s => String(s.id) === String(ui.openSubId));
            if (curS && isSubWorking(curS)) loadSubTranscript(a.key, a.rep.id, ui.openSubId, curS);
          }
        }
      } else if (ui.route === 'task' && ui.taskId) {
        markVisitReadIfNeeded(ui.taskId);
        const t = deps.byId?.().get(ui.taskId);
        if (t && t.assignee !== 'owner' && !sessionSubs.has(sessionGroupKey(t))) loadSessionData(sessionGroupKey(t), t.id, false);
      }
      if (ui.overlayTaskId > 0) {
        markVisitReadIfNeeded(ui.overlayTaskId);
        const t = deps.byId?.().get(ui.overlayTaskId);
        if (t && t.assignee !== 'owner' && !sessionSubs.has(sessionGroupKey(t))) loadSessionData(sessionGroupKey(t), t.id, false);
      }
      render(false);
    },
    onHash: () => {
      const prevTask = activeTaskId();
      parseHash();
      const nextTask = activeTaskId();
      if (prevTask && nextTask !== prevTask) leaveTaskId(prevTask, nextTask);
      if (nextTask) { markVisitReadIfNeeded(nextTask); loadTask(nextTask); }
      if (ui.route === 'agent') {
        const a = findAgent();
        if (a) {
          loadSessionData(a.key, a.rep.id, true);
          if (ui.openSubId) loadSubTranscript(a.key, a.rep.id, ui.openSubId, getMergedSubs(a).find(s => String(s.id) === String(ui.openSubId)));
        } else if (ui.agentRepId) {
          loadSessionData(`t:${ui.agentRepId}`, ui.agentRepId, true);
        }
      }
      render(true);
    },
  };
}
