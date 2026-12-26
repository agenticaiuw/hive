// Hive unified shell + Structured Multi-Field Review.
import { isNeedsError, renderRichOutcomeHtml } from './chat.js';

const ico = (b, sz = 0, sw = 1.6) => `<svg${sz ? ` width="${sz}" height="${sz}"` : ''} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const CHEV = ico('<polyline points="9 18 15 12 9 6"/>', 14, 1.8), CHECK = ico('<polyline points="20 6 9 17 4 12"/>', 11, 2.5);
const IC = {
  home: ico('<path d="M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5.5v-6.5h-5V21H4a1 1 0 0 1-1-1z"/>'),
  addons: ico('<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>'),
  coach: ico('<rect x="3" y="4" width="18" height="17" rx="2"/><line x1="3" y1="9" x2="21" y2="9"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="16" y1="2" x2="16" y2="6"/>'),
  gear: ico('<circle cx="12" cy="12" r="3"/><path d="M12 2v3m0 14v3M4.9 4.9l2.1 2.1m10 10 2.1 2.1M2 12h3m14 0h3M4.9 19.1 7 17m10-10 2.1-2.1"/>'),
  send: ico('<line x1="12" y1="19" x2="12" y2="5"/><polyline points="5 12 12 5 19 12"/>', 14, 1.9),
  list: ico('<line x1="8" y1="6" x2="21" y2="6"/><line x1="8" y1="12" x2="21" y2="12"/><line x1="8" y1="18" x2="21" y2="18"/><line x1="3" y1="6" x2="3.01" y2="6"/><line x1="3" y1="12" x2="3.01" y2="12"/><line x1="3" y1="18" x2="3.01" y2="18"/>', 13, 1.8),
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

const isSub = t => Boolean(t && (t.parent_task_id > 0 || (typeof t.handoff_from === 'string' && t.handoff_from.trim()) || t.agent_role === 'subagent' || t.mode === 'subagent'));
const isBg = t => Boolean(t && (t.is_system_service || String(t.title || '').startsWith('Index My Life (Incremental')));
const sessionGroupKey = t => t?.agent_role === 'external' && t?.agent_name ? `x:${t.agent_name}` : (Number(t?.agent_id) > 0 ? `a:${t.agent_id}` : `t:${t?.id || 0}`);
const taskHarness = t => {
  const n = String(t?.agent_name || '').toLowerCase();
  const hit = [['antigravity', 'Antigravity'], ['claude', 'Claude Code'], ['codex', 'Codex'], ['cursor', 'Cursor'], ['gemini', 'Gemini CLI']].find(([p]) => n.startsWith(p));
  if (t?.agent_role === 'external' || t?.mode === 'external' || (t?.agent_role !== 'worker' && n.includes(':') && hit)) return hit ? hit[1] : 'External';
  return 'Hive';
};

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
  const ensure = (sl, p) => map.get(sl) || (map.set(sl, { slug: sl, label: p?.name || p?.title || prettySlug(sl), path: p?.path || '', tasks: [], waiting: 0, working: 0, done: 0, latest: 0 }), map.get(sl));
  for (const p of reg) if (String(p.slug || '')) ensure(String(p.slug), p);
  for (const t of state?.tasks || []) {
    if (!t || t.status === 'dropped' || isSub(t) || (isBg(t) && t.status !== 'needs')) continue;
    const sl = canonicalProjectSlug(t.project, reg), g = ensure(sl, meta.get(sl));
    g.tasks.push(t);
    if (t.status === 'needs') g.waiting++; else if (t.status === 'working') g.working++; else if (t.status === 'done') g.done++;
    g.latest = Math.max(g.latest, +(t.updated || t.at || 0));
  }
  return [...map.values()].filter(p => p.tasks.length || p.slug).map(p => {
    p.tasks.sort((a, b) => (Number(b.status === 'needs') - Number(a.status === 'needs')) || (Number(b.status === 'working') - Number(a.status === 'working')) || (+b.updated - +a.updated));
    p.rep = p.tasks.find(x => x.status === 'needs' || x.status === 'working') || p.tasks[0] || null;
    return p;
  }).sort((a, b) => (b.waiting - a.waiting) || (b.working - a.working) || (b.latest - a.latest));
}

export function groupProjectTasks(rows = []) {
  const order = [], buckets = new Map();
  for (const t of rows) {
    const k = sessionGroupKey(t);
    if (!buckets.has(k)) { buckets.set(k, []); order.push(k); }
    buckets.get(k).push(t);
  }
  const groups = [], standalone = [];
  for (const k of order) {
    const list = buckets.get(k) || [];
    if (list.length >= 2) {
      const rep = list.find(x => x.status === 'needs') || list.find(x => x.status === 'working') || list[0];
      groups.push({ id: k, title: cleanLabel(rep.session_title || rep.title) || 'Agent session', harness: taskHarness(rep), rep, tasks: list });
    } else if (list.length === 1) standalone.push(list[0]);
  }
  return { groups, standalone, agentCount: order.length };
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
const v5Row = (title, right, attrs, esc, cls = 'v5-srow', lead = '') => `<button type="button" class="${cls}" ${attrs} title="${esc(title)}">${lead}<span class="v5-trunc">${esc(cleanLabel(title))}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${right}<span class="v5-chev">${CHEV}</span></span></button>`;

export function renderCalmRailShellHtml({ state, ui, projects, views, market, taskOutcomeHtml = '', settingsBodyHtml = '', approvalBannerHtml = '', taskLogHtml = '', coachLogsHtml = '', esc }) {
  const now = state?.now || Date.now(), tasks = state?.tasks || [], aps = state?.approvals || [], apps = state?.apps || [], alwaysOn = state?.always_on_agents || [], regProjs = state?.projects || [];
  const waitT = tasks.filter(t => t && t.status === 'needs' && !isBg(t) && !isSub(t) && t.assignee !== 'owner');
  const workT = tasks.filter(t => t && t.status === 'working' && !isBg(t) && !isSub(t) && t.assignee !== 'owner');
  const waitCnt = waitT.length + aps.length, primP = projects.slice(0, 6), quietP = projects.slice(6);
  const lpMode = state?.life_planner?.mode || 'propose', activeProjSlug = canonicalProjectSlug(ui.projectSlug, regProjs);
  const pBtn = p => `<button type="button" class="v5-rbtn${(ui.route === 'project' || ui.route === 'task') && activeProjSlug === p.slug ? ' on' : ''}" data-v5-proj="${esc(p.slug)}" title="${esc(p.label)}"><span class="v5-dot${p.waiting || p.working ? ' cobalt' : ''}"></span><span class="v5-trunc">${esc(p.label)}</span><span class="v5-meta${p.waiting ? ' v5-accent' : ''}">${p.waiting || (p.working ? `${p.working} active` : p.tasks.length)}</span></button>`;
  const rail = `<aside id="v5-rail" class="v5-rail" aria-label="Workspace navigation"><div class="v5-flex-sb" style="padding:2px 6px"><button type="button" class="v5-brand" data-v5-route="home"><img src="icon.png" alt=""><span>Hive</span></button><button type="button" class="v5-qbtn" data-v5-cmd="1" title="Search Hive">⌘K</button></div><nav class="v5-col" aria-label="Primary views"><button type="button" class="v5-rbtn${ui.route === 'home' ? ' on' : ''}" data-v5-route="home">${IC.home}<span>Home</span>${waitCnt ? `<span class="v5-meta">${waitCnt}</span>` : ''}</button><button type="button" class="v5-rbtn${ui.route === 'addons' ? ' on' : ''}" data-v5-route="addons">${IC.addons}<span>Add-ons</span>${apps.length ? `<span class="v5-meta">${apps.length}</span>` : ''}</button></nav><div class="v5-rail-groups"><div class="v5-col"><div class="v5-rgrp-hd v5-flex-sb"><span>Projects</span><span>${projects.length}</span></div>${primP.map(pBtn).join('')}${quietP.length ? `<button type="button" class="v5-rbtn" data-v5-quiet="1"><span class="v5-meta" style="margin:0">${ui.showQuiet ? 'Hide quieter projects' : `Show ${quietP.length} more`}</span></button>${ui.showQuiet ? quietP.map(pBtn).join('') : ''}` : ''}</div><div class="v5-col"><div class="v5-rgrp-hd v5-flex-sb"><span>Views</span><span>${views.length}</span></div>${views.map(v => `<button type="button" class="v5-rbtn${ui.route === 'view' && ui.viewId === v.id ? ' on' : ''}" data-v5-view="${esc(v.id)}" title="${esc(v.label)}"><span class="v5-dot"></span><span class="v5-trunc">${esc(v.label)}</span><span class="v5-meta">${v.items.length}</span></button>`).join('')}</div></div><div class="v5-foot v5-col">${lpMode !== 'off' ? `<button type="button" class="v5-rbtn${ui.route === 'coach' ? ' on' : ''}" data-v5-route="coach">${IC.coach}<span>Life Coach</span></button>` : ''}${alwaysOn.length ? `<button type="button" class="v5-rbtn${ui.route === 'alwayson' ? ' on' : ''}" data-v5-route="alwayson"><span class="v5-dot"></span><span>Always-On</span><span class="v5-meta">${alwaysOn.length} watching</span></button>` : ''}<button type="button" class="v5-rbtn" data-v5-settings="1">${IC.gear}<span>Settings</span><span class="v5-meta">⌘,</span></button></div></aside>`;

  let main = '';
  if (ui.route === 'home') {
    const feed = [...aps.map(a => ({ id: a.id, tid: +a.task_id || 0, title: a.summary || a.task_title || a.target_app || 'Approval needed', wait: true, alert: false, meta: 'Approval' })), ...waitT.map(t => ({ id: t.id, tid: t.id, title: t.title || t.session_title, wait: true, alert: isNeedsError(t), meta: isNeedsError(t) ? 'Attention' : 'Waiting' })), ...workT.map(t => ({ id: t.id, tid: t.id, title: t.title || t.session_title, wait: false, alert: false, meta: prettySlug(canonicalProjectSlug(t.project, regProjs)) }))];
    const sched = (state?.life_planner?.plan?.items || []).filter(i => i.kind === 'calendar' && i.status !== 'dismissed'), owners = tasks.filter(t => t && t.assignee === 'owner' && !['done', 'dropped'].includes(t.status)), dTab = ui.homeDayTab === 'owner' || (!sched.length && owners.length) ? 'owner' : 'schedule', dList = dTab === 'schedule' ? sched : owners;
    const actRows = (ui.homeAllAct ? feed : feed.slice(0, 8)).map(it => v5Row(it.title, it.wait ? `<span class="v5-exc${it.alert ? ' alert' : ''}">${esc(it.meta)}</span>` : `<span class="v5-meta">${esc(it.meta)}</span>`, it.tid ? `data-v5-task="${it.tid}"` : `data-v5-apr="${esc(it.id)}"`, esc, 'v5-row', `<span class="v5-dot${it.alert ? ' alert' : (it.wait ? ' cobalt' : '')}"></span>`)).join('');
    const dayRows = (ui.homeAllDay ? dList : dList.slice(0, 8)).map((x, i) => dTab === 'schedule' ? v5Row(x.title, '', `data-v5-sched="${i}"`, esc, `v5-row${ui.doneSched?.has(i) ? ' done' : ''}`, `<span class="v5-meta" style="width:46px">${esc(fmtClock(x.start))}</span><span class="v5-chk">${CHECK}</span>`) : v5Row(x.title, x.estimated_mins ? `<span class="v5-meta">${x.estimated_mins}m</span>` : '', `data-v5-owner-done="${x.id}"`, esc, 'v5-row', `<span class="v5-chk">${CHECK}</span>`)).join('');
    main = `<div class="v5-canvas-wide"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">${esc(fmtDay(now))}</h1><span class="v5-muted">${waitCnt} waiting on you, ${workT.length} running</span></div><form id="v5-home-composer" class="v5-comp"><input id="v5-compose-inp" type="text" placeholder="Ask or delegate anything…" aria-label="Ask or delegate anything" autocomplete="off"><button type="submit" class="v5-send" aria-label="Send request">${IC.send}</button></form>${approvalBannerHtml ? `<div style="margin-bottom:20px">${approvalBannerHtml}</div>` : ''}<div class="v5-cols"><section><div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Active tasks</h2><span class="v5-meta">${feed.length}</span></div><div class="v5-col" style="gap:0">${actRows || '<div class="v5-muted" style="padding:10px 0">All clear — nothing waiting on you.</div>'}</div>${feed.length > 8 ? `<button type="button" class="v5-link" data-v5-more-act="1" style="margin-top:8px">${ui.homeAllAct ? 'Show fewer' : `Show ${feed.length - 8} more`}</button>` : ''}</section><section><div class="v5-flex-sb" style="margin-bottom:10px">${v5Tabs([['schedule', `Your day (${sched.length})`], ['owner', `Owner tasks (${owners.length})`]], dTab, 'data-v5-daytab', esc)}<button type="button" class="v5-link" data-v5-add-day="1">+ Add</button></div>${ui.addingDay ? '<form id="v5-add-day-form" class="v5-acts" style="margin-bottom:12px;width:100%"><input id="v5-add-day-inp" class="v5-in" style="flex:1" type="text" placeholder="Add a personal task…" aria-label="Add personal task"><button type="submit" class="v5-pbtn">Add task</button></form>' : ''}<div class="v5-col" style="gap:0">${dayRows || '<div class="v5-muted" style="padding:10px 0">No items scheduled yet.</div>'}</div>${dList.length > 8 ? `<button type="button" class="v5-link" data-v5-more-day="1" style="margin-top:8px">${ui.homeAllDay ? 'Show fewer' : `Show ${dList.length - 8} more`}</button>` : ''}</section></div></div>`;
  } else if (ui.route === 'project') {
    const p = projects.find(x => x.slug === activeProjSlug) || projects[0] || { slug: '', label: 'General', tasks: [], rep: null };
    const wait = p.tasks.filter(t => t.status === 'needs'), act = p.tasks.filter(t => ['needs', 'working', 'open', 'queued', 'waiting_on', 'idle'].includes(t.status)), done = p.tasks.filter(t => t.status === 'done');
    const q = (ui.projQuery || '').trim().toLowerCase(), flt = ui.projFilter || 'active';
    const rows = (flt === 'waiting' ? wait : flt === 'done' ? done : flt === 'all' ? p.tasks : act).filter(t => !q || `${t.title} ${t.session_title || ''} ${t.outcome || ''} ${t.id}`.toLowerCase().includes(q));
    const grouped = groupProjectTasks(rows.slice(0, 80)), txTop = grouped.groups.length === 0 ? sessionTransferMeta(p.rep) : null;
    const summary = rows.length ? `${grouped.agentCount} ${grouped.agentCount === 1 ? 'agent' : 'agents'}, ${rows.length} ${rows.length === 1 ? 'task' : 'tasks'}` : 'No tasks';
    const rowHtml = t => v5Row(t.title || t.session_title, t.status === 'needs' ? `<span class="v5-exc${isNeedsError(t) ? ' alert' : ''}">Waiting on you</span>` : (t.status === 'working' ? '<span class="v5-meta">Running</span>' : (t.status === 'waiting_on' ? '<span class="v5-meta">Up next</span>' : `<span class="v5-meta">${esc(agoS(now, t.updated))}</span>`)), `data-v5-task="${t.id}"`, esc, 'v5-srow', `<span class="v5-dot${t.status === 'needs' ? ' cobalt' : ''}"></span>`);
    const bodyHtml = !rows.length ? '<div class="v5-card v5-pad"><span class="v5-muted">No tasks in this filter.</span></div>' : [
      ...grouped.groups.map(g => {
        const tx = sessionTransferMeta(g.rep);
        return `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><div class="v5-acts" style="min-width:0;flex:1"><h2 class="v5-h2 v5-trunc" title="${esc(g.title)}">Agent — ${esc(g.title)}</h2><span class="v5-meta">${esc(g.harness)}, ${g.tasks.length} tasks</span></div>${tx ? `<button type="button" class="v5-qbtn" data-v5-transfer="${tx.id}" data-v5-target="${tx.target}">${esc(tx.label)}</button>` : ''}</div><div class="v5-card">${g.tasks.map(rowHtml).join('')}</div></section>`;
      }),
      ...(grouped.standalone.length ? [`<section class="v5-grp">${grouped.groups.length ? `<div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Other tasks</h2><span class="v5-meta">${grouped.standalone.length}</span></div>` : ''}<div class="v5-card">${grouped.standalone.map(rowHtml).join('')}</div></section>`] : []),
    ].join('');
    main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur" title="${esc(p.label)}">${esc(p.label)}</span></div><div class="v5-acts">${v5Tabs([['active', `Active (${act.length})`], ['waiting', `Waiting (${wait.length})`], ['done', `Completed (${done.length})`], ['all', `All (${p.tasks.length})`]], flt, 'data-v5-pfilt', esc)}${txTop ? `<button type="button" class="v5-qbtn" data-v5-transfer="${txTop.id}" data-v5-target="${txTop.target}">${esc(txTop.label)}</button>` : ''}</div></div><div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><div><h1 class="v5-h1">${esc(p.label)}</h1><div class="v5-meta" style="margin-top:4px">${esc(summary)}</div></div><input id="v5-proj-q" class="v5-in" type="search" value="${esc(ui.projQuery || '')}" placeholder="Filter ${esc(p.label)}…" aria-label="Filter project tasks"></div>${bodyHtml}</div>`;
  } else if (ui.route === 'task') {
    const t = tasks.find(x => +x.id === +ui.taskId), tx = sessionTransferMeta(t), pane = ui.taskPane || 'detail', hasLive = Boolean(t?.has_custom_view ?? t?.has_view);
    const projSlug = canonicalProjectSlug(t?.project, regProjs), projLabel = projects.find(p => p.slug === projSlug)?.label || prettySlug(projSlug);
    const sKey = t ? sessionGroupKey(t) : '', sessTasks = t ? tasks.filter(x => x && x.status !== 'dropped' && !isSub(x) && sessionGroupKey(x) === sKey).sort((a, b) => (Number(b.status === 'needs') - Number(a.status === 'needs')) || (Number(b.status === 'working') - Number(a.status === 'working')) || (+b.updated - +a.updated)) : [];
    const sessPanel = (ui.showSessTasks && sessTasks.length > 1) ? `<div class="v5-sess-strip"><div class="v5-canvas" style="padding-top:12px;padding-bottom:12px"><div class="v5-flex-sb" style="margin-bottom:8px"><span class="v5-meta">Agent — ${esc(cleanLabel(t?.session_title || t?.title || 'Session'))}</span><span class="v5-meta">${sessTasks.length} tasks in this session</span></div><div class="v5-card">${sessTasks.map(st => v5Row(st.title || st.session_title, st.status === 'needs' ? `<span class="v5-exc${isNeedsError(st) ? ' alert' : ''}">Waiting</span>` : (st.status === 'working' ? '<span class="v5-meta">Running</span>' : (st.status === 'waiting_on' ? '<span class="v5-meta">Up next</span>' : `<span class="v5-meta">${esc(agoS(now, st.updated))}</span>`)), `data-v5-task="${st.id}"`, esc, `v5-srow${+st.id === +ui.taskId ? ' on' : ''}`, `<span class="v5-dot${st.status === 'needs' ? ' cobalt' : ''}"></span>`)).join('')}</div></div></div>` : '';
    const body = !t ? '<div class="v5-card v5-pad"><span class="v5-muted">Task not found.</span></div>' : pane === 'live' && hasLive ? `<iframe class="v5-frame" sandbox="allow-scripts allow-forms allow-downloads allow-modals allow-popups" src="/api/tasks/${t.id}/view?composer=1" title="${esc(t.title)}"></iframe>` : pane === 'logs' ? `<div class="v5-card v5-pad">${taskLogHtml || '<span class="v5-muted">No log rows loaded yet.</span>'}</div>` : `${approvalBannerHtml}${taskOutcomeHtml}<form id="v5-task-reply" class="v5-comp" style="margin:20px 0 0"><input id="v5-reply-inp" type="text" placeholder="Steer or reply to this task…" aria-label="Reply to task" autocomplete="off"><button type="submit" class="v5-send" aria-label="Send reply">${IC.send}</button></form>`;
    main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><button type="button" data-v5-proj="${esc(projSlug)}">${esc(projLabel)}</button><span>/</span><span class="v5-crumb-cur" title="${esc(t?.title || '')}">${esc(cleanLabel(t?.title || 'Task'))}</span></div><div class="v5-acts">${sessTasks.length > 1 ? `<button type="button" class="v5-qbtn${ui.showSessTasks ? ' on' : ''}" data-v5-sesstasks="1" aria-pressed="${Boolean(ui.showSessTasks)}">${IC.list}<span>Tasks (${sessTasks.length})</span></button>` : ''}${v5Tabs([['detail', 'Detail'], ...(hasLive ? [['live', 'Workspace']] : []), ['logs', 'Logs']], pane, 'data-v5-tpane', esc)}${tx ? `<button type="button" class="v5-qbtn" data-v5-transfer="${tx.id}" data-v5-target="${tx.target}">${esc(tx.label)}</button>` : ''}</div></div>${sessPanel}<div class="v5-canvas">${body}</div>`;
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
  const modal = ui.settingsOpen ? `<div class="v5-backdrop" data-v5-close-modal="1" role="dialog" aria-modal="true" aria-label="Settings"><div class="v5-modal" onclick="event.stopPropagation()"><div class="v5-modal-head v5-flex-sb"><span class="v5-h2">Settings</span><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-close-modal="1">Esc</button></div></div><div class="v5-modal-body">${settingsBodyHtml}</div></div></div>` : '';
  const toast = ui.toast ? `<div class="v5-toast" role="status"><div class="v5-flex-sb"><span class="v5-h2">${esc(ui.toast.title)}</span><button type="button" class="v5-qbtn" data-v5-toast-close="1">Dismiss</button></div>${ui.toast.detail ? `<div class="v5-muted">${esc(ui.toast.detail)}</div>` : ''}${ui.toast.cmd ? `<div class="v5-cmd">${esc(ui.toast.cmd)}</div>` : ''}<div class="v5-acts">${ui.toast.cmd ? '<button type="button" class="v5-pbtn" data-v5-copy-toast="1">Copy command</button>' : ''}${ui.toast.taskId ? `<button type="button" class="v5-qbtn" data-v5-task="${ui.toast.taskId}">Open session</button>` : ''}</div></div>` : '';
  return `<div class="v5-shell${ui.drawerOpen ? ' drawer-open' : ''}"><div class="v5-mob-bar"><button type="button" class="v5-qbtn" style="min-height:36px" data-v5-drawer="1" aria-label="Open navigation">Menu</button><button type="button" class="v5-brand" data-v5-route="home"><img src="icon.png" alt=""><span>Hive</span></button><button type="button" class="v5-qbtn" style="min-height:36px" data-v5-cmd="1" aria-label="Search">⌘K</button></div><div class="v5-scrim" data-v5-drawer="0"></div>${rail}<div id="v5-main" class="v5-main">${main}</div></div>${modal}${toast}`;
}

export function createCalmRailV5Controller(deps) {
  let market = null, taskLogs = new Map(), root = null;
  const ui = { route: 'home', projectSlug: '', projFilter: 'active', projQuery: '', taskId: 0, taskPane: 'detail', showSessTasks: false, coachTab: 'schedule', viewId: 'notes', viewLens: 'list', viewQuery: '', addonsTab: 'installed', expKey: '', openAprId: '', homeDayTab: 'schedule', homeAllAct: false, homeAllDay: false, addingDay: false, addingObj: false, showQuiet: false, settingsOpen: false, drawerOpen: false, doneSched: new Set(), toast: null };
  const ensureRoot = () => { if (typeof document === 'undefined') return null; root ||= document.getElementById('v5-root'); if (!root) { root = document.createElement('div'); root.id = 'v5-root'; document.body.append(root); bindRoot(); } return root; };
  const applyBody = () => { if (typeof document === 'undefined') return; document.body.classList.add('v5-on'); const r = ensureRoot(); if (r) r.hidden = false; };
  const setHash = h => { try { history.replaceState(null, '', h); } catch {} };
  const parseHash = () => {
    const h = String(globalThis.location?.hash || ''), tm = h.match(/(?:^#|&)task[=/](\d+)/), pm = h.match(/^#project\/([^?&/]+)/), vm = h.match(/^#view\/([^?&/]+)/);
    if (tm) { ui.route = 'task'; ui.taskId = +tm[1]; ui.taskPane = 'detail'; ui.showSessTasks = false; }
    else if (pm) { ui.route = 'project'; ui.projectSlug = decodeURIComponent(pm[1]) === 'general' ? '' : decodeURIComponent(pm[1]); }
    else if (vm) { ui.route = 'view'; ui.viewId = decodeURIComponent(vm[1]); }
    else if (h === '#addons') ui.route = 'addons';
    else if (h === '#alwayson') ui.route = 'alwayson';
    else if (h === '#coach') ui.route = 'coach';
  };
  const loadTask = id => { deps.fetchOutcome?.(id); if (ui.taskPane === 'logs' && !taskLogs.has(id)) deps.api(`/api/tasks/${id}?session=1&after=0`).then(r => { taskLogs.set(id, r?.log || []); render(); }).catch(() => {}); };
  const loadMarket = () => { if (!market) deps.api('/api/addons/marketplace').then(r => { market = r?.addons || []; render(); }).catch(() => { market = []; }); };
  const openTask = id => { const t = deps.byId().get(+id); ui.route = 'task'; ui.taskId = +id; ui.taskPane = 'detail'; ui.showSessTasks = false; ui.drawerOpen = false; if (t) ui.projectSlug = canonicalProjectSlug(t.project, deps.getState()?.projects || []); setHash(`#task=${id}`); loadTask(+id); render(true); };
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
      const opt = e.target.closest('#inline-decision [data-option]'); if (opt && ui.taskId) { e.stopPropagation(); return globalThis.answerClarify?.(ui.taskId, +opt.dataset.option); }
      const b = e.target.closest('[data-v5-route],[data-v5-proj],[data-v5-view],[data-v5-task],[data-v5-apr],[data-v5-pfilt],[data-v5-tpane],[data-v5-sesstasks],[data-v5-ctab],[data-v5-atab],[data-v5-vlens],[data-v5-daytab],[data-v5-exp],[data-v5-install],[data-v5-transfer],[data-v5-sched],[data-v5-owner-done],[data-v5-drawer],[data-v5-cmd],[data-v5-settings],[data-v5-close-modal],[data-v5-quiet],[data-v5-more-act],[data-v5-more-day],[data-v5-add-day],[data-v5-add-obj],[data-v5-toast-close],[data-v5-copy-toast]'); if (!b) return;
      const d = b.dataset;
      if (d.v5Install) { e.stopPropagation(); b.disabled = true; b.textContent = 'Installing…'; try { await deps.api('/api/addons/install', { slug: d.v5Install }); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Install failed', detail: err.message }; } return render(true); }
      if (d.v5Route) { ui.route = d.v5Route; ui.drawerOpen = false; setHash(ui.route === 'home' ? '#' : `#${ui.route}`); if (ui.route === 'addons') loadMarket(); }
      else if (d.v5Proj !== undefined) { ui.route = 'project'; ui.projectSlug = d.v5Proj; ui.projQuery = ''; ui.drawerOpen = false; setHash(`#project/${encodeURIComponent(ui.projectSlug || 'general')}`); }
      else if (d.v5View) { ui.route = 'view'; ui.viewId = d.v5View; ui.viewQuery = ''; ui.expKey = ''; ui.drawerOpen = false; setHash(`#view/${encodeURIComponent(ui.viewId)}`); }
      else if (d.v5Task) return openTask(d.v5Task);
      else if (d.v5Apr) ui.openAprId = ui.openAprId === d.v5Apr ? '' : d.v5Apr;
      else if (d.v5Pfilt) ui.projFilter = d.v5Pfilt;
      else if (d.v5Tpane) { ui.taskPane = d.v5Tpane; loadTask(ui.taskId); }
      else if (d.v5Sesstasks) ui.showSessTasks = !ui.showSessTasks;
      else if (d.v5Ctab) ui.coachTab = d.v5Ctab;
      else if (d.v5Atab) { ui.addonsTab = d.v5Atab; if (ui.addonsTab === 'marketplace') loadMarket(); }
      else if (d.v5Vlens) ui.viewLens = d.v5Vlens;
      else if (d.v5Daytab) ui.homeDayTab = d.v5Daytab;
      else if (d.v5Exp) { if (e.target.closest('a')) return; ui.expKey = ui.expKey === d.v5Exp ? '' : d.v5Exp; }
      else if (d.v5Transfer) return doTransfer(d.v5Transfer, d.v5Target, b);
      else if (d.v5Sched !== undefined) { const i = +d.v5Sched; ui.doneSched.has(i) ? ui.doneSched.delete(i) : ui.doneSched.add(i); }
      else if (d.v5OwnerDone) { try { await deps.api(`/api/tasks/${d.v5OwnerDone}/complete`, {}); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Could not complete', detail: err.message }; } }
      else if (d.v5Drawer !== undefined) ui.drawerOpen = d.v5Drawer === '1' ? !ui.drawerOpen : false;
      else if (d.v5Cmd) return deps.openSearch?.();
      else if (d.v5Settings) { ui.settingsOpen = true; ui.drawerOpen = false; deps.ensureSettingsData?.(); }
      else if (d.v5CloseModal) ui.settingsOpen = false;
      else if (d.v5Quiet) ui.showQuiet = !ui.showQuiet;
      else if (d.v5MoreAct) ui.homeAllAct = !ui.homeAllAct;
      else if (d.v5MoreDay) ui.homeAllDay = !ui.homeAllDay;
      else if (d.v5AddDay) { ui.addingDay = !ui.addingDay; render(true); return root.querySelector('#v5-add-day-inp')?.focus(); }
      else if (d.v5AddObj) { ui.addingObj = !ui.addingObj; render(true); return root.querySelector('#v5-add-obj-inp')?.focus(); }
      else if (d.v5ToastClose) ui.toast = null;
      else if (d.v5CopyToast) { navigator.clipboard?.writeText(ui.toast?.cmd || '').then(() => { b.textContent = 'Copied'; setTimeout(() => { if (b.isConnected) b.textContent = 'Copy command'; }, 1400); }); return; }
      render(true);
    });
    root.addEventListener('input', e => { if (e.target.id === 'v5-proj-q') { ui.projQuery = e.target.value; render(true); } else if (e.target.id === 'v5-view-q') { ui.viewQuery = e.target.value; render(true); } });
    root.addEventListener('submit', async e => {
      e.preventDefault(); const fid = e.target.id, inp = e.target.querySelector('input'), val = inp?.value.trim(); if (!val) return; inp.value = '';
      try {
        if (fid === 'v5-home-composer') { const s = await deps.api('/api/sessions', { prompt: val, node: 'dashboard' }); await deps.tick?.(); if (s?.id) return openTask(s.id); }
        else if (fid === 'v5-add-day-form') { ui.addingDay = false; await deps.api('/api/tasks', { title: val, assignee: 'owner', estimated_mins: 30 }); await deps.tick?.(); }
        else if (fid === 'v5-add-obj-form') { ui.addingObj = false; const v = deriveViews(deps.getState()).find(x => x.id === ui.viewId); await deps.api('/api/objects', { kind: v?.kinds?.[0] || 'note', title: val, data: { text: val } }); await deps.tick?.(); }
        else if (fid === 'v5-coach-reply') { await deps.api('/api/life/action', { kind: 'coach_turn', instruction: val }, 'POST', { idempotent: true }); await deps.tick?.(); }
        else if (fid === 'v5-task-reply' && ui.taskId) { const t = deps.byId().get(ui.taskId); await deps.api(t?.status === 'needs' ? `/api/tasks/${ui.taskId}/clarify` : `/api/tasks/${ui.taskId}/message`, t?.status === 'needs' ? { choice: val, answer: val } : { text: val }); await deps.tick?.(); }
      } catch (err) { ui.toast = { title: 'Action failed', detail: err.message }; }
      render(true);
    });
  }
  function render(force = false) {
    applyBody(); if (!root) return;
    const ae = document.activeElement, fid = root.contains(ae) && ['INPUT', 'TEXTAREA'].includes(ae?.tagName) ? ae.id : '';
    if (!force && fid && (fid.startsWith('sr-inp-') || fid === 'v5-compose-inp' || fid === 'v5-reply-inp' || fid === 'v5-coach-inp')) return;
    const ss = fid ? ae.selectionStart : 0, se = fid ? ae.selectionEnd : 0, top = root.querySelector('#v5-main')?.scrollTop || 0, st = deps.getState(), projects = deriveProjects(st), views = deriveViews(st);
    let taskOutcomeHtml = '', approvalBannerHtml = '', taskLogHtml = '', coachLogs = '';
    if (ui.route === 'home' && ui.openAprId) { const a = (st.approvals || []).find(x => x.id === ui.openAprId); if (a) approvalBannerHtml = deps.renderApprovals([a]); else ui.openAprId = ''; }
    if (ui.route === 'task' && ui.taskId) {
      const t = (st.tasks || []).find(x => +x.id === +ui.taskId);
      if (t) {
        const aps = (st.approvals || []).filter(a => +a.task_id === t.id || (t.agent_id > 0 && +a.agent_id === +t.agent_id));
        approvalBannerHtml = aps.length ? deps.renderApprovals(aps) : '';
        taskOutcomeHtml = deps.renderTaskOutcome(t);
        if (ui.taskPane === 'logs') taskLogHtml = (taskLogs.get(t.id) || []).slice(-60).map(r => `<div class="msg"><div class="who">${deps.esc(r.who)}</div>${renderRichOutcomeHtml(r.text || '', deps.esc)}</div>`).join('');
      }
    }
    if (ui.route === 'coach' && ui.coachTab === 'logs') coachLogs = deps.renderCoachLogs?.() || '';
    root.innerHTML = renderCalmRailShellHtml({ state: st, ui, projects, views, market, taskOutcomeHtml, settingsBodyHtml: ui.settingsOpen ? deps.renderSettingsBody() : '', approvalBannerHtml, taskLogHtml, coachLogsHtml: coachLogs, esc: deps.esc });
    const m = root.querySelector('#v5-main'); if (m && !force) m.scrollTop = top;
    if (fid) { const nxt = root.querySelector(`#${CSS.escape(fid)}`); if (nxt) { nxt.focus(); try { nxt.setSelectionRange(ss, se); } catch {} } }
  }
  if (typeof document !== 'undefined') document.addEventListener('keydown', e => {
    if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key === ',') { e.preventDefault(); ui.settingsOpen = !ui.settingsOpen; if (ui.settingsOpen) deps.ensureSettingsData?.(); render(true); }
    else if (e.key === 'Escape' && (ui.settingsOpen || ui.drawerOpen)) { e.preventDefault(); ui.settingsOpen = false; ui.drawerOpen = false; render(true); }
  });
  parseHash(); applyBody();
  return {
    isActive: () => true,
    render,
    openTask,
    openSettings: () => { ui.settingsOpen = true; ui.drawerOpen = false; deps.ensureSettingsData?.(); render(true); },
    openRoute: r => { ui.route = r; ui.drawerOpen = false; setHash(r === 'home' ? '#' : `#${r}`); if (r === 'addons') loadMarket(); render(true); },
    openView: id => { ui.route = 'view'; ui.viewId = id; ui.drawerOpen = false; setHash(`#view/${encodeURIComponent(id)}`); render(true); },
    sync: () => render(false),
    onHash: () => { parseHash(); if (ui.route === 'task' && ui.taskId) loadTask(ui.taskId); render(true); },
  };
}
