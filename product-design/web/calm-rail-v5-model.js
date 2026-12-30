// Pure model derivation for the Hive calm rail: labels, session/project grouping, project leads, and views.
// Re-exported from calm-rail-v5.js so existing imports keep working.
import { isNeedsError, isPanelTaskUnread } from './chat.js';

export const cleanLabel = s => String(s ?? '').replace(/\s*\[(?:R|M)\d+\]/g, '').replace(/\s*\([0-9a-f]{7,10}\)/g, '').replace(/\s*#\d{3,5}\b/g, '').replace(/\s*[·|¶§]\s*/g, ' — ').replace(/\s+/g, ' ').trim();
export const prettySlug = s => !s ? 'General' : String(s).replace(/[-_]+/g, ' ').replace(/\b\w/g, c => c.toUpperCase());

const isStandaloneSlug = s => { const low = String(s || '').trim().toLowerCase(); return !low || low === 'general' || low === '_general' || low === 'scratch'; };

export function projectDisplayLabel(slug, projMeta = null) {
  const sl = String(slug || '').trim();
  if (isStandaloneSlug(sl)) return 'General';
  for (const cand of [projMeta?.path, projMeta?.vm_path, projMeta?.vmPath]) {
    const pp = normFsPath(cand);
    if (pp) {
      const base = pp.split('/').filter(Boolean).pop();
      if (base) return base;
    }
  }
  const normSl = normFsPath(sl);
  if (isPathLike(normSl)) {
    const base = normSl.split('/').filter(Boolean).pop();
    if (base) return base;
  }
  const nm = String(projMeta?.name || projMeta?.title || projMeta?.label || '').trim();
  if (nm) {
    const normNm = normFsPath(nm);
    if (isPathLike(normNm)) {
      const base = normNm.split('/').filter(Boolean).pop();
      if (base) return base;
    }
    return nm;
  }
  return prettySlug(sl);
}

export const isNamedProject = slug => !isStandaloneSlug(slug);
const isHealthyExternalProjectTask = t => Boolean(t && t.mode === 'external' && !(t.status === 'needs' && isNeedsError(t)));
export function isSecondaryProjectSubagent(t, projects = []) {
  if (!t || t.assignee === 'owner' || isHealthyExternalProjectTask(t)) return false;
  const canon = canonicalProjectSlug(t.project, projects);
  if (!isNamedProject(canon)) return false;
  const proj = getProjectLookup(projects).metaByLowSlug.get(canon.toLowerCase());
  if (!proj) return false;
  const leadAid = Number(proj.lead_agent_id || 0), leadTid = Number(proj.lead_task_id || 0);
  const aid = Number(t.agent_id || 0), tid = Number(t.id || 0);
  if (leadAid > 0 && aid > 0) return aid !== leadAid;
  if (leadTid > 0 && aid <= 0) return tid !== leadTid;
  return false;
}
const isExplicitSub = t => Boolean(t && (t.is_subagent === true || Number(t.parent_task_id || 0) > 0 || Number(t.effective_parent_task_id || 0) > 0 || (typeof t.handoff_from === 'string' && t.handoff_from.trim()) || t.agent_role === 'subagent' || t.mode === 'subagent'));
export const isSub = (t, projects = []) => isExplicitSub(t) || isSecondaryProjectSubagent(t, projects);
export const isBg = t => Boolean(t && t.is_system_service);
export const sessionGroupKey = t => t?.agent_role === 'external' && t?.agent_name ? `x:${t.agent_name}` : (Number(t?.agent_id) > 0 ? `a:${t.agent_id}` : `t:${t?.id || 0}`);
const taskHarness = t => {
  const n = String(t?.agent_name || '').toLowerCase();
  const hit = [['antigravity', 'Antigravity'], ['claude', 'Claude Code'], ['codex', 'Codex'], ['cursor', 'Cursor'], ['gemini', 'Gemini CLI']].find(([p]) => n.startsWith(p));
  if (t?.agent_role === 'external' || t?.mode === 'external' || (t?.agent_role !== 'worker' && n.includes(':') && hit)) return hit ? hit[1] : 'External';
  return 'Hive';
};
const taskRank = t => isTaskOwnerWaiting(t) ? 0 : t.status === 'needs' ? 1 : t.status === 'working' ? 2 : t.status === 'done' ? 4 : 3;
const sortSessionTasks = list => [...(list || [])].sort((a, b) => taskRank(a) - taskRank(b) || (+(b.updated || b.at || 0) - +(a.updated || a.at || 0)) || (+b.id - +a.id));
export const isTaskOwnerWaiting = t => Boolean(t && t.status === 'needs' && t.needs_kind !== 'parent' && t.needs_kind !== 'harness');
export const taskOutcomeAt = t => Number(t?.outcome_at || 0) || (t?.status === 'done' ? Number(t?.completed_at || 0) : 0);
export const taskSubOwnerWaitingCount = t => Math.max(0, Number(t?.subagent_owner_waiting_count || 0) || 0);
export const isSubWorking = s => /^(working|running|active|in_?progress)$/i.test(String(s?.status || '').trim());
export const isSubError = s => /^(error|failed)$/i.test(String(s?.status || '').trim()) || (s?.status === 'needs' && (s?.needs_kind === 'error' || s?.needs_is_error === true));
const hasSubOwnerPrompt = s => Boolean(s?.has_pending_approval === true || s?.human_required === true || String(s?.need || '').trim() || String(s?.why || '').trim());
export const isSubOwnerWaiting = s => Boolean(s && s.status === 'needs' && !isSubError(s) && (s.has_pending_approval === true || (s.needs_kind === 'owner' && hasSubOwnerPrompt(s)) || (!s.needs_kind && s.human_required === true)));
export function subNeedsLabel(s) {
  if (!s) return '';
  if (isSubError(s)) return 'Error';
  if (s.has_pending_approval === true) return 'Waiting on you';
  if (s.needs_kind === 'owner') return hasSubOwnerPrompt(s) ? 'Waiting on you' : 'Paused';
  if (s.needs_kind === 'parent') return 'Waiting on lead';
  if (s.needs_kind === 'harness') return 'Paused by check';
  if (s.status === 'needs') return s.human_required === true ? 'Waiting on you' : ((String(s?.need || '').trim() || String(s?.why || '').trim()) ? 'Waiting on lead' : 'Paused');
  return '';
}
const subRank = s => {
  if (isSubOwnerWaiting(s)) return 0;
  if (isSubWorking(s)) return 1;
  if (isSubError(s)) return 2;
  if (/^(needs|waiting_on|open|queued)$/i.test(String(s?.status || '').trim())) return 3;
  return 4;
};
export const sortSessionSubagents = list => [...(list || [])].sort((a, b) => subRank(a) - subRank(b) || (Number(b?.updated) || 0) - (Number(a?.updated) || 0) || String(a?.id || '').localeCompare(String(b?.id || '')));
export const matchSubagentRef = (sub, ref) => {
  const r = String(ref || '');
  if (!r || !sub) return false;
  return String(sub.id) === r || (Number(sub.task_id) > 0 && (String(sub.task_id) === r || `task-${sub.task_id}` === r)) || String(sub.name || '').toLowerCase() === r.toLowerCase();
};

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

const normFsPath = s => String(s || '').trim().replace(/^folder:/i, '').replace(/\\/g, '/').replace(/\/+$/, '');
const isPathLike = s => /^(?:\/|~\/|[a-zA-Z]:\/)/.test(s) || s.includes('/');

let modelCacheEpoch = 1, modelCacheEpochScheduled = false;
const bumpModelCacheEpoch = () => {
  if (modelCacheEpochScheduled) return;
  modelCacheEpochScheduled = true;
  const bump = () => { modelCacheEpoch++; modelCacheEpochScheduled = false; };
  if (typeof queueMicrotask === 'function') queueMicrotask(bump);
  else Promise.resolve().then(bump);
};
const EMPTY_ARR_KEY = [];
const projectLookupCache = new WeakMap();
function getProjectLookup(projects) {
  const list = Array.isArray(projects) && projects.length ? projects : EMPTY_ARR_KEY;
  const hit = projectLookupCache.get(list);
  if (hit && hit.epoch === modelCacheEpoch && hit.len === list.length) return hit;
  bumpModelCacheEpoch();
  const exactMap = new Map(), metaByLowSlug = new Map(), pathEntries = [], folderEntries = [];
  for (const p of list) {
    const slug = String(p?.slug || '').trim(); if (!slug) continue;
    const ls = slug.toLowerCase();
    if (!metaByLowSlug.has(ls)) metaByLowSlug.set(ls, p);
    if (!exactMap.has(ls)) exactMap.set(ls, slug);
    const nm = String(p?.name || p?.title || '').trim().toLowerCase();
    if (nm && !exactMap.has(nm)) exactMap.set(nm, slug);
    const hasFolder = Boolean(p?.has_folder || p?.hasFolder || String(p?.path || '').trim() || String(p?.vm_path || p?.vmPath || '').trim());
    const pBases = [];
    for (const cand of [p?.path, p?.vm_path, p?.vmPath]) {
      const pp = normFsPath(cand).toLowerCase();
      if (!pp) continue;
      if (!exactMap.has(pp)) exactMap.set(pp, slug);
      pathEntries.push([pp, slug]);
      const base = pp.split('/').filter(Boolean).pop();
      if (base) pBases.push(base);
    }
    if (hasFolder) folderEntries.push({ slug, lowSlug: ls, pBases });
  }
  const entry = { epoch: modelCacheEpoch, len: list.length, exactMap, metaByLowSlug, pathEntries, folderEntries };
  projectLookupCache.set(list, entry);
  return entry;
}

export function canonicalProjectSlug(raw, projects = []) {
  const trimmed = String(raw || '').trim();
  if (isStandaloneSlug(trimmed)) return '';
  const pl = getProjectLookup(projects), low = trimmed.toLowerCase();
  const normPath = normFsPath(trimmed), normLow = normPath.toLowerCase();
  const exact = pl.exactMap.get(low) || (normLow ? pl.exactMap.get(normLow) : '');
  if (exact) return exact;
  if (isPathLike(normPath)) {
    let bestSub = null, bestLen = 0;
    for (const [pp, slug] of pl.pathEntries) {
      if (normLow.startsWith(`${pp}/`) && pp.length > bestLen) { bestSub = slug; bestLen = pp.length; }
    }
    if (bestSub) return bestSub;
    const base = normPath.split('/').filter(Boolean).pop()?.toLowerCase() || '';
    if (base) {
      const baseSlug = base.replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '');
      const matches = [];
      for (const f of pl.folderEntries) {
        if (f.lowSlug === base || f.lowSlug === baseSlug || f.pBases.includes(base)) matches.push(f.slug);
      }
      if (matches.length === 1) return matches[0];
    }
  }
  return trimmed;
}

// Only actively executing tasks (`working`) count as running/active — never `open`, `queued`, `needs`, `idle`, or `waiting_on`.
export const ACTIVE_AGENT_STATUSES = new Set(['working']);

export function deriveProjects(state, opts = {}) {
  const reg = state?.projects || [], map = new Map(), meta = new Map(reg.map(p => [String(p?.slug || '').trim().toLowerCase(), p]));
  const isArchived = p => String(p?.status || '').toLowerCase() === 'archived';
  const hasFolderOf = p => Boolean(p?.has_folder || p?.hasFolder || String(p?.path || '').trim() || String(p?.vm_path || p?.vmPath || '').trim());
  const nodesOf = p => Array.isArray(p?.default_nodes) ? p.default_nodes : (Array.isArray(p?.defaultNodes) ? p.defaultNodes : (typeof p?.default_nodes === 'string' && p.default_nodes.trim() ? p.default_nodes : []));
  const ensure = (sl, p) => { const k = String(sl || '').toLowerCase(); return map.get(k) || (map.set(k, { slug: p?.slug || sl, label: projectDisplayLabel(sl, p), path: p?.path || '', vmPath: p?.vm_path || p?.vmPath || '', hasFolder: hasFolderOf(p), defaultNodes: nodesOf(p), leadAgentId: Number(p?.lead_agent_id || 0), leadTaskId: Number(p?.lead_task_id || 0), tasks: [], agentTaskCount: 0, waiting: 0, ownWaiting: 0, subWaitFromTasks: 0, subOwnerWaiting: 0, working: 0, active: 0, done: 0, unreadDone: 0, latest: 0, lastOutcomeAt: Number(p?.last_outcome_at || 0), createdAt: Number(p?.created_at || 0) }), map.get(k)); };
  const namedReg = reg.filter(p => { const s = String(p?.slug || '').trim(); return s && !isPathLike(normFsPath(s)); });
  const pathToCanon = new Map(), aliasToCanon = new Map();
  const sortedReg = [...reg].filter(p => !isArchived(p) && String(p?.slug || '').trim()).sort((a, b) => (Number(b?.lead_agent_id > 0) - Number(a?.lead_agent_id > 0)) || (String(a.slug).length - String(b.slug).length));
  for (const p of sortedReg) {
    const rawSlug = String(p.slug).trim(), sl = canonicalProjectSlug(rawSlug, namedReg) || rawSlug;
    const pKeys = [p?.path, p?.vm_path, p?.vmPath].map(x => normFsPath(x).toLowerCase()).filter(Boolean);
    const existing = pKeys.map(k => pathToCanon.get(k)).find(Boolean);
    const canon = existing || sl;
    aliasToCanon.set(rawSlug.toLowerCase(), canon);
    aliasToCanon.set(sl.toLowerCase(), canon);
    for (const k of pKeys) if (!pathToCanon.has(k)) pathToCanon.set(k, canon);
  }
  const resolveProjectKey = raw => {
    const sl = canonicalProjectSlug(raw, reg);
    return aliasToCanon.get(String(sl || '').toLowerCase()) || sl;
  };
  for (const p of reg) {
    if (isArchived(p)) continue;
    const rawSlug = String(p?.slug || '').trim();
    if (!rawSlug) continue;
    const sl = resolveProjectKey(rawSlug);
    if (!sl) continue;
    const g = ensure(sl, meta.get(sl.toLowerCase()) || p);
    if (!g.path && p?.path) g.path = p.path;
    if (!g.vmPath && (p?.vm_path || p?.vmPath)) g.vmPath = p.vm_path || p.vmPath;
    if (hasFolderOf(p)) g.hasFolder = true;
    g.lastOutcomeAt = Math.max(g.lastOutcomeAt, Number(p?.last_outcome_at || 0));
    const pCreated = Number(p?.created_at || 0);
    if (pCreated > 0 && (!g.createdAt || pCreated < g.createdAt)) g.createdAt = pCreated;
    g.label = projectDisplayLabel(sl, { ...(meta.get(sl.toLowerCase()) || p), path: g.path, vm_path: g.vmPath });
  }
  const rawProjTasksByKey = new Map(), allTasksById = new Map();
  for (const t of state?.tasks || []) {
    if (!t) continue;
    if (Number(t.id) > 0) allTasksById.set(Number(t.id), t);
    if (t.status === 'dropped' || t.assignee === 'owner' || (isBg(t) && t.status !== 'needs')) continue;
    const sl = resolveProjectKey(t.project), lk = String(sl || '').toLowerCase();
    if (isNamedProject(sl)) {
      let arr = rawProjTasksByKey.get(lk);
      if (!arr) { arr = []; rawProjTasksByKey.set(lk, arr); }
      arr.push(t);
    }
    if (isSub(t, reg)) continue;
    const g = ensure(sl, meta.get(lk));
    g.tasks.push(t);
    g.agentTaskCount++;
    if (isTaskOwnerWaiting(t)) g.ownWaiting++;
    else if (t.status === 'working') { g.active++; g.working++; }
    else if (t.status === 'done') { g.done++; if (isPanelTaskUnread(t)) g.unreadDone++; }
    g.subWaitFromTasks += taskSubOwnerWaitingCount(t);
    const outAt = taskOutcomeAt(t);
    if (outAt > g.lastOutcomeAt) g.lastOutcomeAt = outAt;
    const tAt = Number(t.at || 0);
    if (tAt > 0 && (!g.createdAt || tAt < g.createdAt)) g.createdAt = tAt;
    g.latest = Math.max(g.latest, +(t.updated || t.at || 0));
  }
  const approvalsByProjKey = new Map();
  for (const a of state?.approvals || []) {
    if (!a) continue;
    const tid = Number(a.task_id || 0), linked = tid > 0 ? allTasksById.get(tid) : null;
    const rawP = a.project || linked?.project || '';
    const sl = resolveProjectKey(rawP);
    if (!isNamedProject(sl)) continue;
    const lk = sl.toLowerCase();
    let arr = approvalsByProjKey.get(lk);
    if (!arr) { arr = []; approvalsByProjKey.set(lk, arr); }
    arr.push(a);
  }
  const prefSlugLow = canonicalProjectSlug(opts?.preferredProjectSlug || '', reg).toLowerCase();
  const prefAgentKey = String(opts?.preferredAgentKey || '').trim();
  return [...map.values()].filter(p => (p.tasks.length || p.slug) && !isArchived(meta.get(String(p.slug || '').toLowerCase()))).map(g => {
    const key = String(g.slug || '').toLowerCase(), p = meta.get(key);
    const ctx = { allTasks: state?.tasks || [], projects: reg };
    const rawList = isNamedProject(g.slug) ? (rawProjTasksByKey.get(key) || []) : [];
    const leadInfo = rawList.length ? deriveProjectLead(g.slug, state, [], { projTasks: rawList, preferredAgentKey: prefAgentKey && (!prefSlugLow || prefSlugLow === key) ? prefAgentKey : '' }) : null;
    if (leadInfo?.leadAgent) {
      const lead = leadInfo.leadAgent, leadTaskIds = new Set(lead.tasks.map(x => Number(x.id)));
      const visLead = filterVisibleSessionTasks(lead.tasks, ctx);
      const visLeadDone = visLead.filter(isTaskDone).length, visLeadUnread = visLead.filter(isTaskUnreadDone).length;
      const otherTop = rawList.filter(t => t && t.assignee !== 'owner' && !isExplicitSub(t) && !leadTaskIds.has(Number(t.id)));
      const otherDone = filterVisibleSessionTasks(otherTop, ctx).filter(isTaskDone).length;
      const serverDone = Number(p?.done_count || 0) || 0, serverUnread = Number(p?.unread_done_count || 0) || 0;
      const leadAidMeta = Number(p?.lead_agent_id || 0), chosenAid = Number(lead.rep?.agent_id || 0);
      const leadMatchesServer = leadAidMeta <= 0 || chosenAid <= 0 || leadAidMeta === chosenAid;
      const hasUnloadedDone = leadMatchesServer && otherDone === 0 && serverDone > visLeadDone;
      g.tasks = sortSessionTasks(lead.tasks);
      g.done = hasUnloadedDone ? serverDone : visLeadDone;
      g.unreadDone = hasUnloadedDone ? Math.max(visLeadUnread, serverUnread) : visLeadUnread;
      g.working = lead.working; g.active = lead.active;
      g.waitingTasks = g.tasks.filter(isTaskOwnerWaiting);
      g.ownWaiting = g.waitingTasks.length;
      g.subOwnerWaiting = Math.max(lead.subOwnerWaiting, Math.max(0, Number(p?.subagent_owner_waiting_count || 0) || 0));
      g.waitingSubagentIds = lead.waitingSubagentIds || [];
      g.hasError = Boolean(lead.hasError);
      g.rep = lead.rep;
      if (chosenAid > 0) g.leadAgentId = chosenAid;
      if (Number(lead.rep?.id || 0) > 0) g.leadTaskId = Number(lead.rep.id);
    } else {
      g.done = Math.max(g.done, Number(p?.done_count || 0) || 0);
      g.unreadDone = Math.max(g.unreadDone, Number(p?.unread_done_count || 0) || 0);
      g.tasks = sortSessionTasks(g.tasks);
      g.waitingTasks = g.tasks.filter(isTaskOwnerWaiting);
      g.ownWaiting = g.waitingTasks.length;
      g.subOwnerWaiting = Math.max(g.subWaitFromTasks, Math.max(0, Number(p?.subagent_owner_waiting_count || 0) || 0));
      g.waitingSubagentIds = [];
      g.hasError = g.waitingTasks.some(isNeedsError);
      const visAgentTasks = filterVisibleSessionTasks(g.tasks, ctx);
      g.working = visAgentTasks.filter(x => isTaskInProgress(x, ctx)).length;
      g.active = g.working;
      g.rep = g.tasks.find(x => isTaskOwnerWaiting(x) || isTaskInProgress(x, ctx)) || g.tasks[0] || null;
    }
    const waitTaskIds = new Set(g.waitingTasks.map(x => Number(x.id)));
    const waitSubIdSet = new Set((g.waitingSubagentIds || []).map(x => String(x).replace(/^task-/, '')));
    const projAps = approvalsByProjKey.get(key) || [];
    g.extraApprovals = projAps.filter(a => {
      const tid = Number(a.task_id || 0);
      if (tid > 0 && (waitTaskIds.has(tid) || waitSubIdSet.has(String(tid)))) return false;
      return true;
    });
    g.approvalWaiting = g.extraApprovals.length;
    const serverWaiting = typeof p?.waiting_count === 'number' && Number.isFinite(p.waiting_count) ? Math.max(0, Number(p.waiting_count)) : null;
    g.waiting = serverWaiting !== null ? serverWaiting : (g.ownWaiting + g.subOwnerWaiting + g.approvalWaiting);
    g.lastOutcomeAt = Math.max(g.lastOutcomeAt, Number(p?.last_outcome_at || 0));
    const pCreated = Number(p?.created_at || 0);
    if (pCreated > 0 && (!g.createdAt || pCreated < g.createdAt)) g.createdAt = pCreated;
    return g;
  }).sort((a, b) => (b.lastOutcomeAt - a.lastOutcomeAt) || (b.createdAt - a.createdAt) || a.label.localeCompare(b.label));
}

export function sidebarRowMeta({ waiting = 0, unreadDone = 0, hasError = false } = {}) {
  if (waiting > 0) return { text: `${waiting} waiting`, dotCls: hasError ? ' alert' : ' cobalt', metaCls: ' v5-accent' };
  if (unreadDone > 0) return { text: String(unreadDone), dotCls: ' good', metaCls: ' v5-good' };
  return { text: '', dotCls: '', metaCls: '' };
}

export function deriveFolderProjects(state, opts = {}) {
  return deriveProjects(state, opts).filter(p => p.hasFolder === true);
}

export function deriveStandaloneSessions(state) {
  const reg = state?.projects || [];
  const folderSlugs = new Set(deriveFolderProjects(state).map(p => String(p.slug || '').toLowerCase()));
  const standaloneTasks = (state?.tasks || []).filter(t => {
    if (!t || t.status === 'dropped' || isSub(t, reg) || t.assignee === 'owner' || (isBg(t) && t.status !== 'needs')) return false;
    const sl = canonicalProjectSlug(t.project, reg);
    return !isNamedProject(sl) || !folderSlugs.has(sl.toLowerCase());
  });
  const sessions = deriveProjectAgents(standaloneTasks, reg, state?.tasks || []);
  const aps = state?.approvals || [];
  if (aps.length) {
    for (const s of sessions) {
      const taskIds = new Set(s.tasks.map(t => Number(t.id)));
      const waitIds = new Set((s.waitingTasks || []).map(t => Number(t.id)));
      const waitSubs = new Set((s.waitingSubagentIds || []).map(x => String(x).replace(/^task-/, '')));
      s.extraApprovals = aps.filter(a => {
        const tid = Number(a?.task_id || 0);
        return tid > 0 && taskIds.has(tid) && !waitIds.has(tid) && !waitSubs.has(String(tid));
      });
      s.approvalWaiting = s.extraApprovals.length;
      s.waiting = s.ownWaiting + s.subOwnerWaiting + s.approvalWaiting;
    }
  }
  return sessions;
}

export function deriveProjectAgents(tasks = [], projects = [], allTasks = null) {
  const buckets = new Map(), ctx = { allTasks: Array.isArray(allTasks) ? allTasks : (tasks || []), projects: projects || [] };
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
    const rep = sorted.find(x => isTaskOwnerWaiting(x)) || sorted.find(x => x.status === 'needs') || sorted.find(x => x.status === 'working') || sorted[0];
    const rootTask = byCreated.find(x => x.mode !== 'checklist') || byCreated[0] || rep;
    const waitingTasks = sorted.filter(isTaskOwnerWaiting);
    const ownWaiting = waitingTasks.length;
    const subOwnerWaiting = raw.reduce((n, t) => n + taskSubOwnerWaitingCount(t), 0);
    const waiting = ownWaiting + subOwnerWaiting;
    const waitingSubagentIds = [];
    for (const t of sorted) {
      if (Array.isArray(t?.waiting_subagent_ids)) {
        for (const sid of t.waiting_subagent_ids) {
          const s = String(sid || '').trim();
          if (s && !waitingSubagentIds.includes(s)) waitingSubagentIds.push(s);
        }
      }
    }
    const hasError = raw.some(t => isTaskOwnerWaiting(t) && isNeedsError(t));
    const visRaw = filterVisibleSessionTasks(raw, ctx);
    const working = visRaw.filter(t => isTaskInProgress(t, ctx)).length;
    const active = working;
    const done = raw.filter(t => t.status === 'done').length;
    const unreadDone = raw.filter(t => t.status === 'done' && isPanelTaskUnread(t)).length;
    const latest = Math.max(0, ...raw.map(t => +(t.updated || t.at || 0)));
    const lastOutcomeAt = Math.max(0, ...raw.map(taskOutcomeAt));
    const createdTimes = raw.map(t => Number(t.at || 0)).filter(n => n > 0);
    const createdAt = createdTimes.length ? Math.min(...createdTimes) : 0;
    agents.push({
      key, id: key, title: stableSessionTitle(byCreated), harness: taskHarness(rep),
      rep, rootTask, projectSlug: canonicalProjectSlug(rep?.project || rootTask?.project || '', projects),
      tasks: sorted, waitingTasks, extraApprovals: [], approvalWaiting: 0, waiting, ownWaiting, subOwnerWaiting, waitingSubagentIds, hasError, working, active, done, unreadDone, total: raw.length, latest, lastOutcomeAt, createdAt,
    });
  }
  agents.sort((a, b) => (b.lastOutcomeAt - a.lastOutcomeAt) || (b.createdAt - a.createdAt) || a.title.localeCompare(b.title));
  const isGenericTitle = s => { const low = String(s || '').trim().toLowerCase(); return !low || low === 'agent session'; };
  const tCounts = new Map();
  for (const a of agents) {
    if (isGenericTitle(a.title)) continue;
    const k = `${a.projectSlug.toLowerCase()}|${a.title.toLowerCase()}`;
    tCounts.set(k, (tCounts.get(k) || 0) + 1);
  }
  const seenTag = new Map();
  for (const a of agents) {
    if (isGenericTitle(a.title)) continue;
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
  const agents = deriveProjectAgents(tasks, projects);
  return { agents, agentCount: agents.length, taskCount: agents.reduce((n, a) => n + a.total, 0) };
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

export function deriveProjectLead(slug, state, liveSubagents = [], opts = {}) {
  const reg = state?.projects || [], canon = canonicalProjectSlug(slug, reg);
  const projMeta = reg.find(p => String(p?.slug || '').toLowerCase() === canon.toLowerCase());
  const label = projectDisplayLabel(canon, projMeta);
  const projTasks = Array.isArray(opts?.projTasks) ? opts.projTasks : (state?.tasks || []).filter(t => t && t.status !== 'dropped' && (!isBg(t) || t.status === 'needs') && canonicalProjectSlug(t.project, reg) === canon);
  const topAgentRows = projTasks.filter(t => t.assignee !== 'owner' && !isExplicitSub(t));
  const candidates = deriveProjectAgents(topAgentRows, []);
  const leadAid = Number(projMeta?.lead_agent_id || 0), leadTid = Number(projMeta?.lead_task_id || 0);
  const isErrorOnly = a => a.tasks.every(t => t.status === 'needs' && isNeedsError(t));
  const isBgCandidate = a => Boolean(a && a.tasks.length && a.tasks.every(t => isBg(t) || Boolean(t.every) || t.mode === 'cron' || t.mode === 'monitor' || t.is_background === true));
  const isHealthyExtCandidate = a => Boolean(a && a.tasks.some(t => isExtTask(t) && !(t.status === 'needs' && isNeedsError(t))));
  const isLiveCandidate = a => Boolean(a && (a.waiting > 0 || a.working > 0 || a.active > 0 || a.tasks.some(t => t && !isTaskDone(t) && t.status !== 'dropped')));
  const isActiveInteractiveLead = a => !isErrorOnly(a) && !isBgCandidate(a) && isHealthyExtCandidate(a) && isLiveCandidate(a);
  const ranked = [...candidates].sort((a, b) => (Number(isErrorOnly(a)) - Number(isErrorOnly(b))) || (Number(isBgCandidate(a)) - Number(isBgCandidate(b))) || (Number(isActiveInteractiveLead(b)) - Number(isActiveInteractiveLead(a))) || (b.waiting - a.waiting) || (b.working - a.working) || (b.active - a.active) || (b.total - a.total) || (b.latest - a.latest));
  const stored = (leadAid > 0 && candidates.find(a => a.tasks.some(t => Number(t.agent_id) === leadAid)))
    || (leadTid > 0 && candidates.find(a => a.tasks.some(t => Number(t.id) === leadTid)))
    || null;
  const prefKey = String(opts?.preferredAgentKey || '').trim();
  const preferred = prefKey ? (candidates.find(a => a.key === prefKey && !isErrorOnly(a) && !isBgCandidate(a)) || null) : null;
  const topRanked = ranked[0] || null;
  const storedUsable = Boolean(stored && !isErrorOnly(stored) && !isBgCandidate(stored) && (isLiveCandidate(stored) || !isActiveInteractiveLead(topRanked)));
  const chosen = (preferred && (isLiveCandidate(preferred) || !storedUsable)) ? preferred : (storedUsable ? stored : (topRanked || stored));
  if (!chosen) return { slug: canon, label, leadAgent: null, secondarySubagents: sortSessionSubagents(liveSubagents) };
  const chosenAid = Number(chosen.rep?.agent_id || leadAid || 0), chosenTid = Number(chosen.rep?.id || leadTid || 0);
  const leadIds = new Set(chosen.tasks.filter(t => t.assignee !== 'owner').map(t => +t.id));
  const mergedLeadTasks = [...chosen.tasks.filter(t => t.assignee !== 'owner')];
  for (const a of candidates) {
    if (a.key === chosen.key) continue;
    for (const t of a.tasks) if (t.assignee !== 'owner' && isHealthyExternalProjectTask(t) && !leadIds.has(+t.id)) { leadIds.add(+t.id); mergedLeadTasks.push(t); }
  }
  const sortedLead = sortSessionTasks(mergedLeadTasks);
  const secondary = candidates.filter(a => a.key !== chosen.key && a.tasks.some(t => !isHealthyExternalProjectTask(t))).map(a => {
    const rep = a.rep, sid = Number(rep?.agent_id) > 0 ? `agent-${rep.agent_id}` : `task-${rep.id}`;
    const st = a.hasError ? 'error' : (a.working > 0 ? 'working' : ((a.waiting > 0 || rep?.status === 'needs') ? 'needs' : (rep?.status || 'done')));
    const sum = rep?.outcome || rep?.why || rep?.progress || '';
    return {
      id: sid, kind: 'project_subagent', name: a.title || 'Subagent', status: st,
      prompt: rep?.title || '', summary: sum, activity: sum,
      model: rep?.agent_model || '', effort: rep?.agent_effort || '',
      task_id: Number(rep?.id || 0), agent_id: Number(rep?.agent_id || 0),
      updated: a.latest, has_history: true,
      needs_kind: rep?.needs_kind || (a.hasError ? 'error' : ''),
      needs_is_error: Boolean(rep?.needs_is_error),
      why: rep?.why || '',
      need: rep?.need || '',
      human_required: Boolean(rep?.human_required),
    };
  });
  for (const t of projTasks) {
    if (t.assignee === 'owner' || !isExplicitSub(t)) continue;
    const aid = Number(t.agent_id || 0), tid = Number(t.id || 0);
    if ((chosenAid > 0 && aid === chosenAid) || (aid === 0 && tid === chosenTid)) continue;
    const sid = aid > 0 ? `agent-${aid}` : `task-${tid}`;
    const isErr = t.status === 'needs' && (isNeedsError(t) || t.needs_kind === 'error');
    const sum = t.outcome || t.why || t.progress || '';
    secondary.push({
      id: sid, kind: 'project_subagent', name: cleanLabel(t.session_title || t.title) || 'Subagent',
      status: isErr ? 'error' : (t.status || 'done'),
      prompt: t.title || '', summary: sum, activity: sum,
      model: t.agent_model || '', effort: t.agent_effort || '',
      task_id: tid, agent_id: aid,
      updated: Number(t.updated || t.at || 0), has_history: true,
      needs_kind: t.needs_kind || (isErr ? 'error' : ''),
      needs_is_error: Boolean(t.needs_is_error),
      why: t.why || '',
      need: t.need || '',
      human_required: Boolean(t.human_required),
      ...(Array.isArray(t.target_task_ids) ? { target_task_ids: t.target_task_ids } : {}),
      ...(Number(t.target_task_id) > 0 ? { target_task_id: Number(t.target_task_id) } : {}),
    });
  }
  const mergedSubs = mergeProjectSubagents(liveSubagents, secondary);
  const leadCtx = { allTasks: state?.tasks || [], subagents: mergedSubs, projects: reg };
  const visLead = filterVisibleSessionTasks(sortedLead, leadCtx);
  const leadOwnWaiting = sortedLead.filter(isTaskOwnerWaiting).length;
  const leadSubWaitFromTasks = sortedLead.reduce((n, t) => n + taskSubOwnerWaitingCount(t), 0);
  const liveSubOwnerWaiting = mergedSubs.filter(isSubOwnerWaiting).length;
  const leadSubOwnerWaiting = Math.max(leadSubWaitFromTasks, liveSubOwnerWaiting);
  const leadWaitSubIds = [];
  for (const t of sortedLead) {
    if (Array.isArray(t?.waiting_subagent_ids)) {
      for (const sid of t.waiting_subagent_ids) {
        const s = String(sid || '').trim();
        if (s && !leadWaitSubIds.includes(s)) leadWaitSubIds.push(s);
      }
    }
  }
  for (const s of mergedSubs) {
    if (isSubOwnerWaiting(s) && s?.id && !leadWaitSubIds.includes(String(s.id))) leadWaitSubIds.push(String(s.id));
  }
  const leadWorking = visLead.filter(t => isTaskInProgress(t, leadCtx)).length;
  const leadAgent = {
    ...chosen, projectSlug: canon, tasks: sortedLead, total: sortedLead.length,
    waiting: leadOwnWaiting + leadSubOwnerWaiting,
    ownWaiting: leadOwnWaiting,
    subOwnerWaiting: leadSubOwnerWaiting,
    waitingSubagentIds: leadWaitSubIds,
    working: leadWorking,
    active: leadWorking,
    done: visLead.filter(isTaskDone).length,
    unreadDone: visLead.filter(isTaskUnreadDone).length,
    hasError: sortedLead.some(t => isTaskOwnerWaiting(t) && isNeedsError(t)),
    latest: Math.max(chosen.latest, ...sortedLead.map(t => +(t.updated || t.at || 0))),
  };
  return { slug: canon, label, leadAgent, secondarySubagents: mergedSubs };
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
  const objs = state?.objects || [], byK = new Map();
  for (const o of objs) { const k = String(o?.kind || ''); if (k) (byK.get(k) || (byK.set(k, []), byK.get(k))).push(o); }
  const out = V_GROUPS.map(([id, label, kinds]) => ({ id, label, kinds, items: kinds.flatMap(k => byK.get(k) || []) })).filter(v => v.items.length > 0);
  for (const k of new Set([...byK.keys(), ...(state?.object_kinds || []).map(x => String(x?.kind || x || ''))])) if (k && !V_SKIP.has(k) && (byK.get(k) || []).length) out.push({ id: `kind:${k}`, label: prettySlug(k), kinds: [k], items: byK.get(k) });
  return out.length ? out : [{ id: 'notes', label: 'Knowledge Base', kinds: ['note'], items: [] }];
}

export const isExtTask = t => {
  if (!t) return false;
  if (t.agent_role === 'worker' || t.agent_role === 'subagent' || t.agent_role === 'orchestrator') return false;
  if (Number(t.agent_id) > 0 && t.session_is_external === false) return false;
  return Boolean(t.session_is_external === true || t.agent_role === 'external' || t.mode === 'external');
};
const normExecTarget = t => {
  const et = String(t?.execution_target || '').trim().toLowerCase();
  return (et === 'mac' || et === 'windows' || et === 'vm') ? et : '';
};
export const sessionTransferMeta = t => {
  if (!isExtTask(t) || !(Number(t?.id) > 0)) return null;
  return { id: +t.id, agentId: +t.agent_id || 0, isExternal: true, target: 'hive', label: 'Transfer to Hive' };
};

export function deriveCanonicalWaiting(state, { folderProjects = null, standaloneSessions = null } = {}) {
  const fProjects = folderProjects ?? deriveFolderProjects(state);
  const sSessions = standaloneSessions ?? deriveStandaloneSessions(state);
  const items = [], seenTaskIds = new Set(), seenAprIds = new Set();
  const pushFromGroup = (g, isProj) => {
    const extraAps = Array.isArray(g.extraApprovals) ? g.extraApprovals : [];
    for (const a of extraAps) {
      const aid = String(a?.id || '');
      if (aid && seenAprIds.has(aid)) continue;
      if (aid) seenAprIds.add(aid);
      items.push({ id: aid || `apr-${items.length}`, tid: Number(a?.task_id || 0), title: a?.summary || a?.task_title || a?.target_app || 'Approval needed', alert: false, meta: 'Approval' });
    }
    const waitTasks = Array.isArray(g.waitingTasks) ? g.waitingTasks : (g.tasks || []).filter(isTaskOwnerWaiting);
    for (const t of waitTasks) {
      const tid = Number(t?.id || 0);
      if (tid > 0 && seenTaskIds.has(tid)) continue;
      if (tid > 0) seenTaskIds.add(tid);
      items.push({ id: tid, tid, title: t.title || t.session_title, alert: isNeedsError(t), meta: isNeedsError(t) ? 'Attention' : 'Waiting' });
    }
    const subCnt = Math.max(0, Number(g.subOwnerWaiting || 0));
    if (subCnt > 0) {
      const rep = g.rep || null, key = isProj ? (rep ? sessionGroupKey(rep) : `p:${g.slug}`) : g.key;
      items.push({
        id: rep?.id || key,
        tid: 0,
        title: (isProj ? (rep?.session_title || g.label) : (g.title || rep?.session_title || rep?.title)) || 'Session',
        alert: false,
        meta: `${subCnt} ${subCnt === 1 ? 'subagent waiting' : 'subagents waiting'}`,
        subAgentKey: key,
        subTaskId: Number(rep?.id || g.leadTaskId || 0),
        subId: String(g.waitingSubagentIds?.[0] || ''),
      });
    }
  };
  let folderTotal = 0, sessionTotal = 0;
  for (const p of fProjects) { folderTotal += Math.max(0, Number(p?.waiting || 0)); pushFromGroup(p, true); }
  for (const s of sSessions) { sessionTotal += Math.max(0, Number(s?.waiting || 0)); pushFromGroup(s, false); }
  return { total: folderTotal + sessionTotal, folderTotal, sessionTotal, items };
}
const parseTaskNodes = raw => {
  if (Array.isArray(raw)) return raw.map(x => String(x || '').trim().toLowerCase()).filter(Boolean);
  if (typeof raw === 'string' && raw.trim()) {
    try { const p = JSON.parse(raw); if (Array.isArray(p)) return p.map(x => String(x || '').trim().toLowerCase()).filter(Boolean); } catch {}
    return raw.split(/[\s,]+/).map(x => x.trim().toLowerCase()).filter(Boolean);
  }
  return [];
};
export function sessionRuntimeStatus(rep, tasks = [], opts = {}) {
  const list = [...(tasks || [])].filter(Boolean);
  const all = rep ? (list.some(t => Number(t.id) === Number(rep.id)) ? list : [rep, ...list]) : list;
  const rawDev = String(all.map(t => String(t?.device || '').trim()).find(Boolean) || '').trim();
  const low = rawDev.toLowerCase();
  const isActive = t => Boolean(t && (t.status === 'working' || t.status === 'needs' || t.status === 'open' || t.status === 'queued' || t.status === 'waiting_on'));
  const activeList = [rep, ...all].filter((t, i, a) => isActive(t) && a.indexOf(t) === i);
  const explicitTarget = activeList.map(normExecTarget).find(Boolean) || normExecTarget(rep) || all.map(normExecTarget).find(Boolean) || '';
  const activeTargetsVm = activeList.some(t => normExecTarget(t) === 'vm');
  const isExt = !activeTargetsVm && Boolean(isExtTask(rep) || all.some(isExtTask));
  const taskNodes = [...new Set(all.flatMap(t => parseTaskNodes(t?.nodes)))];
  const projNodes = parseTaskNodes(opts?.defaultNodes ?? opts?.project?.default_nodes ?? opts?.project?.defaultNodes);
  const vmConnected = Boolean(opts?.vmConnected), activeSubsCount = Number(opts?.activeSubsCount || 0);
  let location = '', isCloud = false, icon = 'device';
  const locFromNodes = ns => {
    if (ns.includes('vm')) { isCloud = true; icon = 'cloud'; location = ns.includes('mac') ? 'Cloud + Mac' : (ns.includes('windows') ? 'Cloud + Windows' : 'Cloud'); return true; }
    if (ns.includes('mac')) { location = 'Mac'; return true; }
    if (ns.includes('windows')) { location = 'Windows'; return true; }
    return false;
  };
  if (explicitTarget === 'mac') {
    isCloud = false; icon = 'device'; location = 'Mac';
  } else if (explicitTarget === 'windows') {
    isCloud = false; icon = 'device'; location = 'Windows';
  } else if (explicitTarget === 'vm') {
    isCloud = true; icon = 'cloud'; location = 'Cloud';
  } else if (isExt) {
    isCloud = false; icon = 'device';
    location = (low.includes('mac') || low.includes('imac')) ? 'Mac' : (low.includes('win') || low.includes('this pc')) ? 'Windows' : (low.includes('phone') || low.includes('iphone') || low.includes('android') || low.includes('mobile')) ? 'Mobile' : 'Local';
  } else if (low.includes('cloud') || low === 'vm' || low.startsWith('vm ')) {
    isCloud = true; icon = 'cloud';
    const hasArrow = rawDev.includes('→') || rawDev.includes('->');
    location = (hasArrow && (low.includes('mac') || low.includes('imac'))) ? 'Cloud + Mac' : (hasArrow && (low.includes('win') || low.includes('this pc'))) ? 'Cloud + Windows' : 'Cloud';
  } else if (low.includes('this mac') || low === 'mac' || low.includes('macbook') || low.includes('imac')) location = 'Mac';
  else if (low.includes('this pc') || low.includes('windows')) location = 'Windows';
  else if (low.includes('local') || rawDev) location = 'Local';
  else if (!locFromNodes(taskNodes) && !locFromNodes(projNodes) && vmConnected) { isCloud = true; icon = 'cloud'; location = 'Cloud'; }
  const hasWorking = all.some(t => t.status === 'working') || activeSubsCount > 0;
  const hasError = all.some(t => t.status === 'needs' && isNeedsError(t));
  const hasWaiting = all.some(t => isTaskOwnerWaiting(t));
  const hasQueued = all.some(t => t.status === 'open' || t.status === 'queued' || t.status === 'waiting_on');
  const [verb, tone] = hasWorking ? ['Running', 'running'] : hasError ? ['Needs attention', 'alert'] : hasWaiting ? ['Waiting', 'waiting'] : hasQueued ? ['Queued', 'neutral'] : ['Idle', 'neutral'];
  const label = !location ? verb : (location === 'Local' ? `${verb} locally` : (isCloud ? `${verb} in ${location}` : `${verb} on ${location}`));
  return { label, location, isCloud, isRunning: hasWorking, icon, tone };
}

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
export const resolveReviewFields = (fields, vals = {}) => (fields || []).map((r, i) => { const f = normalizeReviewField(r, i), raw = vals[f.id] !== undefined ? vals[f.id] : f.default; return { f, val: (f.kind === 'toggle' || f.kind === 'confirm') ? parseBool(raw, Boolean(f.default)) : f.kind === 'multi' ? (Array.isArray(raw) ? [...raw] : []) : String(raw ?? '') }; });
export const defaultStructuredAnswers = fields => Object.fromEntries(resolveReviewFields(fields).map(({ f }) => [f.id, Array.isArray(f.default) ? [...f.default] : f.default]));
export const isStructuredReviewModified = (fields, vals = {}) => resolveReviewFields(fields, vals).some(({ f, val }) => f.kind === 'multi' ? JSON.stringify(val) !== JSON.stringify(f.default) : val !== f.default);
export function validateStructuredReview(fields, vals = {}) { const missing = resolveReviewFields(fields, vals).filter(({ f, val }) => f.required && ((f.kind === 'confirm' && !val) || (f.kind === 'multi' && !val.length) || ((f.kind === 'text' || f.kind === 'textarea' || f.kind === 'choice') && !val.trim()))).map(({ f }) => ({ id: f.id, label: f.label })); return { valid: !missing.length, missing }; }
export const formatStructuredReviewSummary = (fields, vals = {}) => resolveReviewFields(fields, vals).map(({ f, val }) => `- ${f.label}: ${f.kind === 'toggle' ? (val ? 'Yes' : 'No') : f.kind === 'confirm' ? (val ? 'Confirmed' : 'Not confirmed') : f.kind === 'multi' ? val.join(', ') : f.kind === 'choice' ? ((f.options.find(o => o.value === val || o.label === val)?.label) || val) : (val.trim() || '(blank)')}`).join('\n');
export function buildStructuredReviewPayload(fields, vals = {}) { const answers = Object.fromEntries(resolveReviewFields(fields, vals).map(({ f, val }) => [f.id, val])); return { answers, answer: formatStructuredReviewSummary(fields, answers) }; }

const chkSvg = (s, w) => `<svg width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${w}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="20 6 9 17 4 12"/></svg>`;
const ST_ICONS = {
  running: '<span class="v5-st" role="img" aria-label="Running"><span class="spin v5-st-spin" aria-hidden="true"></span></span>',
  unreadDone: `<span class="v5-st v5-st-unread" role="img" aria-label="Completed, unread">${chkSvg(9, 3.2)}</span>`,
  readDone: `<span class="v5-st v5-st-read" role="img" aria-label="Completed">${chkSvg(11, 2.3)}</span>`,
  waiting: '<span class="v5-st v5-st-wait" role="img" aria-label="Waiting on you"><svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="12" r="10"/><rect x="11" y="6.8" width="2" height="6.4" rx="1" fill="#0e0f12"/><circle cx="12" cy="16.4" r="1.2" fill="#0e0f12"/></svg></span>',
  error: '<span class="v5-st v5-st-err" role="img" aria-label="Needs attention"><svg width="12.5" height="12.5" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M12 2.5L1.8 20.5h20.4L12 2.5z"/><rect x="11" y="9" width="2" height="5.5" rx="1" fill="#0e0f12"/><circle cx="12" cy="17.2" r="1.2" fill="#0e0f12"/></svg></span>',
  dependency: '<span class="v5-st v5-st-dep" role="img" aria-label="Waiting"><svg width="11.5" height="11.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><polyline points="12 7 12 12 15.5 14"/></svg></span>',
  idle: '<span class="v5-st" aria-hidden="true"><span class="v5-st-idle"></span></span>',
};
export const statusIconHtml = kind => ST_ICONS[kind] || ST_ICONS.idle;
export function parseTaskDependsOnIds(t) {
  if (!t) return [];
  const out = [];
  const push = v => { const n = Number(v); if (n > 0 && !out.includes(n)) out.push(n); };
  if (Array.isArray(t.depends_on_ids)) for (const x of t.depends_on_ids) push(x);
  if (Array.isArray(t.blocked_by)) for (const x of t.blocked_by) push(x);
  push(t.depends_on);
  return out;
}
const normalizeTaskCtx = ctx => {
  if (!ctx) return { allTasks: [], subagents: [], projects: [] };
  if (Array.isArray(ctx)) return { allTasks: ctx, subagents: [], projects: [] };
  return { allTasks: ctx.allTasks || ctx.tasks || [], subagents: ctx.subagents || [], projects: ctx.projects || [] };
};
export function parseSubagentTargetTaskIds(s) {
  if (!s) return [];
  const out = [], push = v => { const n = Number(v); if (n > 0 && !out.includes(n)) out.push(n); };
  if (Array.isArray(s.target_task_ids)) s.target_task_ids.forEach(push);
  else if (typeof s.target_task_ids === 'string' && s.target_task_ids.trim()) { try { const p = JSON.parse(s.target_task_ids); if (Array.isArray(p)) p.forEach(push); } catch { s.target_task_ids.split(/[\s,]+/).forEach(push); } }
  push(s.target_task_id);
  return out;
}
const toBacking = (x, isTask) => isTask
  ? { id: Number(x?.id || 0), subId: Number(x?.agent_id) > 0 ? `agent-${x.agent_id}` : `task-${x.id}`, name: cleanLabel(x?.session_title || x?.title || ''), status: String(x?.status || 'working'), activity: String(x?.progress || x?.outcome || '').trim(), model: String(x?.agent_model || '').trim(), effort: String(x?.agent_effort || '').trim(), started_at: Number(x?.started_at || 0), at: Number(x?.at || 0), updated: Number(x?.updated || x?.at || 0) }
  : { id: Number(x?.task_id || 0), subId: String(x?.id || (Number(x?.task_id) > 0 ? `task-${x.task_id}` : '')), name: cleanLabel(x?.name || x?.prompt || ''), status: String(x?.status || 'working'), activity: String(x?.activity || x?.summary || '').trim(), model: String(x?.model || '').trim(), effort: String(x?.effort || '').trim(), started_at: Number(x?.started_at || 0), at: Number(x?.at || 0), updated: Number(x?.updated || 0) };
const subKeyOf = (x, isTask) => { const tid = Number(isTask ? x?.id : x?.task_id) || 0; return tid > 0 ? `t:${tid}` : `s:${String(x?.id || '').trim()}`; };
const backingCacheByTasks = new WeakMap();
function getBackingCache(allTasks, subagents, projects) {
  const tList = Array.isArray(allTasks) && allTasks.length ? allTasks : EMPTY_ARR_KEY;
  const sList = Array.isArray(subagents) && subagents.length ? subagents : EMPTY_ARR_KEY;
  const pList = Array.isArray(projects) && projects.length ? projects : EMPTY_ARR_KEY;
  let bySubs = backingCacheByTasks.get(tList);
  if (!bySubs) { bySubs = new WeakMap(); backingCacheByTasks.set(tList, bySubs); }
  const hit = bySubs.get(sList);
  if (hit && hit.epoch === modelCacheEpoch && hit.pList === pList && hit.tLen === tList.length && hit.sLen === sList.length && hit.pLen === pList.length && hit.workingSnap.every(([o, st]) => o.status === st)) {
    return hit;
  }
  bumpModelCacheEpoch();
  const byId = new Map(), waitingByDep = new Map(), workingSubTasks = [], workingSnap = [];
  const isSubTask = x => Boolean(x && (isSub(x, pList) || Number(x.parent_task_id || 0) > 0 || x.agent_role === 'subagent' || x.mode === 'subagent'));
  const canBack = (x, selfId) => Boolean(x && Number(x.id) !== selfId && !isTaskDone(x) && x.status !== 'dropped' && x.status !== 'needs');
  for (const x of tList) {
    const id = Number(x?.id || 0);
    if (id > 0) byId.set(id, x);
    if (x?.status === 'waiting_on' && !isTaskDone(x)) {
      for (const did of parseTaskDependsOnIds(x)) {
        let arr = waitingByDep.get(did);
        if (!arr) { arr = []; waitingByDep.set(did, arr); }
        arr.push(x);
      }
    }
    if (x?.status === 'working' && isSubTask(x)) { workingSubTasks.push(x); workingSnap.push([x, x.status]); }
  }
  for (const arr of waitingByDep.values()) if (arr.length > 1) arr.sort((a, b) => (Number(a.id) || 0) - (Number(b.id) || 0));
  const pickPrimary = (sub, isTask) => {
    const selfId = Number(isTask ? sub?.id : sub?.task_id) || 0;
    for (const id of parseSubagentTargetTaskIds(sub)) if (!tList.length || canBack(byId.get(id), selfId)) return id;
    if (selfId > 0) {
      const w = waitingByDep.get(selfId);
      if (w) for (const x of w) if (canBack(x, selfId)) return Number(x.id);
    }
    return 0;
  };
  const claimedSubs = new Set(), claimedTasks = new Set(), map = new Map(), unclaimedBySelfId = new Map();
  const register = (item, isTask) => {
    const sk = subKeyOf(item, isTask);
    if (claimedSubs.has(sk)) return;
    const pid = pickPrimary(item, isTask);
    if (pid > 0) {
      if (claimedTasks.has(pid)) return;
      claimedSubs.add(sk); claimedTasks.add(pid);
      map.set(pid, toBacking(item, isTask));
    } else {
      const selfId = Number(isTask ? item?.id : item?.task_id) || 0;
      if (selfId > 0 && !unclaimedBySelfId.has(selfId)) unclaimedBySelfId.set(selfId, toBacking(item, isTask));
    }
  };
  for (const s of sList) {
    if (!s) continue;
    workingSnap.push([s, s.status]);
    if (isSubWorking(s)) register(s, false);
  }
  for (const d of workingSubTasks) register(d, true);
  const entry = { epoch: modelCacheEpoch, pList, tLen: tList.length, sLen: sList.length, pLen: pList.length, byId, map, unclaimedBySelfId, workingSnap, sessionInProg: new Map() };
  bySubs.set(sList, entry);
  return entry;
}
export function activeBackingSubagent(t, ctx = null) {
  if (!t || isTaskDone(t) || t.status === 'dropped' || t.status === 'needs') return null;
  const tid = Number(t.id || 0), { allTasks, subagents, projects } = normalizeTaskCtx(ctx);
  const cache = getBackingCache(allTasks, subagents, projects);
  const hit = tid > 0 ? cache.map.get(tid) : null;
  if (hit) return hit;
  if (t.status === 'waiting_on' && cache.unclaimedBySelfId.size) {
    for (const did of parseTaskDependsOnIds(t)) {
      if (did !== tid && cache.unclaimedBySelfId.has(did)) return cache.unclaimedBySelfId.get(did);
    }
  }
  return null;
}
export const isSubagentBackedWorking = (t, ctx = null) => Boolean(activeBackingSubagent(t, ctx));
export function waitingBlockerLabel(t, ctx = null) {
  if (!t) return '';
  const sub = activeBackingSubagent(t, ctx);
  if (sub) {
    const nm = sub.name.length > 26 ? `${sub.name.slice(0, 25)}…` : sub.name;
    return nm ? `Running: ${nm}` : 'Subagent working';
  }
  if (t.status !== 'waiting_on') return '';
  const { allTasks, subagents, projects } = normalizeTaskCtx(ctx);
  const depIds = parseTaskDependsOnIds(t);
  const depTitles = Array.isArray(t.depends_on_titles) ? t.depends_on_titles : [];
  const byId = getBackingCache(allTasks, subagents, projects).byId;
  for (let i = 0; i < depIds.length; i++) {
    const did = depIds[i], dep = byId.get(did);
    if (dep && dep.status === 'done') continue;
    const rawTitle = cleanLabel(dep?.title || depTitles[i] || '');
    if (rawTitle) {
      const shortT = rawTitle.length > 28 ? `${rawTitle.slice(0, 27)}…` : rawTitle;
      return `Waiting on ${shortT}`;
    }
    return 'Waiting on prerequisite';
  }
  const prog = String(t.progress || '').replace(/^\[(?:blocked|queued|waiting)\]\s*/i, '').trim();
  if (/^waiting on\s+/i.test(prog)) {
    const resolvedProg = prog.replace(/(^|[^A-Za-z0-9_/])(?:task\s+)?#(\d+)\b/gi, (_, pre, idStr) => {
      const dep = byId.get(Number(idStr));
      const dt = cleanLabel(dep?.title || '');
      return `${pre}${dt || 'prerequisite'}`;
    });
    const cleaned = cleanLabel(resolvedProg.replace(/\s*\(overlapping[^)]*\)\s*$/i, '').replace(/\s*\(shared resource:[^)]*\)\s*$/i, ''));
    if (cleaned) return cleaned.length > 36 ? `${cleaned.slice(0, 35)}…` : cleaned;
  }
  return 'Waiting';
}
export const taskStatusIconHtml = (t, ctx = null) => statusIconHtml(isTaskInProgress(t, ctx) ? 'running' : t?.status === 'needs' ? (isNeedsError(t) ? 'error' : 'waiting') : isTaskDone(t) ? (isTaskUnreadDone(t) ? 'unreadDone' : 'readDone') : t?.status === 'waiting_on' ? 'dependency' : 'idle');
const fmtCompactMins = m => { const n = Math.max(0, Math.round(Number(m) || 0)); if (n < 60) return `${n}m`; const h = Math.floor(n / 60), rm = n % 60; return rm > 0 ? `${h}h ${rm}m` : `${h}h`; };
const fmtCompactSecs = s => { const n = Math.max(0, Math.round(Number(s) || 0)); if (n < 60) return `${n}s`; return fmtCompactMins(Math.floor(n / 60)); };
export function effectiveTaskStartMs(t, ctx = null, backingSub = null, det = null) {
  const cands = [];
  const push = v => { const n = Number(v || 0); if (n > 0) cands.push(n); };
  push(t?.started_at);
  push(det?.started_at);
  const sub = backingSub || (t ? activeBackingSubagent(t, ctx) : null);
  if (sub) {
    push(sub.started_at || sub.at);
    const { allTasks } = normalizeTaskCtx(ctx);
    if (sub.id > 0 && allTasks.length) {
      const subT = allTasks.find(x => Number(x?.id) === Number(sub.id));
      if (subT) push(subT.started_at || subT.at);
    }
  }
  if (det?.active_subagent) push(det.active_subagent.started_at || det.active_subagent.at);
  return cands.length ? Math.min(...cands) : 0;
}
export function formatTaskDurationCompact(t, now = Date.now(), ctx = null) {
  if (!t) return '';
  const estMins = Math.max(0, Math.round(Number(t.estimated_mins || 0)));
  const backing = activeBackingSubagent(t, ctx);
  const isWork = isTaskInProgress(t, ctx) || Boolean(backing);
  const done = isTaskDone(t);
  const effStart = effectiveTaskStartMs(t, ctx, backing);
  const cAt = Number(t.completed_at || 0), uAt = Number(t.updated || 0);
  const fallbackActSecs = Number(t.active_mins) > 0
    ? Math.round(Number(t.active_mins) * 60)
    : (Number(t.active_ms) > 0 ? Math.round(Number(t.active_ms) / 1000) : 0);
  let elapsedSecs = fallbackActSecs;
  if (done) {
    const end = cAt >= effStart ? cAt : (uAt >= effStart ? uAt : 0);
    elapsedSecs = (effStart > 0 && end >= effStart) ? Math.round((end - effStart) / 1000) : fallbackActSecs;
  } else if (isWork) {
    elapsedSecs = effStart > 0 ? Math.max(0, Math.round((now - effStart) / 1000)) : fallbackActSecs;
  }
  if (isWork) return elapsedSecs > 0 ? fmtCompactSecs(elapsedSecs) : '';
  if (done) return elapsedSecs > 0 ? `Took ${fmtCompactSecs(elapsedSecs)}` : '';
  return estMins > 0 ? `~${fmtCompactMins(estMins)}` : '';
}
export const agentStatusIconHtml = a => statusIconHtml(a?.hasError ? 'error' : (a?.waiting || 0) > 0 ? 'waiting' : (a?.working || 0) > 0 ? 'running' : (a?.unreadDone || 0) > 0 ? 'unreadDone' : (a?.done || 0) > 0 ? 'readDone' : 'idle');
export const TASK_FILTER_IDS = ['prompts', 'not_started', 'in_progress', 'done'];
export const TASK_FILTER_SCOPE_KEY = 'hive.v5.taskFilterByScope';
const isSessionRootAnchor = t => Boolean(t && t.mode !== 'checklist' && (t.is_session_root === true || t.mode === 'direct' || t.mode === 'worker'));
const isActiveSessionTask = (t, ctx = null) => Boolean(t && (t.status === 'working' || t.status === 'needs' || isSubagentBackedWorking(t, ctx)));
export function filterVisibleSessionTasks(tasks = [], ctx = null) {
  const list = (tasks || []).filter(Boolean);
  if (!list.some(t => t.mode === 'checklist')) return list;
  const hasActiveChecklist = list.some(t => t.mode === 'checklist' && isActiveSessionTask(t, ctx));
  return list.filter(t => !isSessionRootAnchor(t) || (!hasActiveChecklist && isActiveSessionTask(t, ctx)));
}
const hasCompletedDeliverable = t => Number(t?.completed_at || 0) > 0 && Boolean(String(t?.outcome || '').trim());
export const isTaskDone = t => Boolean(t && (t.status === 'done' || (t.status === 'idle' && hasCompletedDeliverable(t))));
export const isTaskUnreadDone = t => isTaskDone(t) && (t.status === 'done' ? isPanelTaskUnread(t) : !(Number(t?.reviewed_at) > 0 && Number(t?.reviewed_at) >= Number(t?.updated)));
const isSubTaskItem = (x, p = []) => Boolean(x && (isSub(x, p) || +x.parent_task_id > 0 || x.agent_role === 'subagent' || x.mode === 'subagent'));
function sessionInProgressIdSet(t, ctx = null) {
  const { allTasks, subagents, projects } = normalizeTaskCtx(ctx);
  if (!t || !allTasks.length || t.assignee === 'owner' || isSubTaskItem(t, projects)) return null;
  const cache = getBackingCache(allTasks, subagents, projects);
  const cp = canonicalProjectSlug(t.project, projects), tk = sessionGroupKey(t);
  const scopeKey = isNamedProject(cp) ? `p:${cp}` : `s:${tk}`;
  let rec = cache.sessionInProg.get(scopeKey);
  if (!rec) {
    const raw = allTasks.filter(x => x && x.status !== 'dropped' && x.assignee !== 'owner' && !isSubTaskItem(x, projects) && (isNamedProject(cp) ? canonicalProjectSlug(x.project, projects) === cp : (!isNamedProject(canonicalProjectSlug(x.project, projects)) && sessionGroupKey(x) === tk)));
    const sIds = new Set(raw.map(x => +x.id).filter(Boolean));
    const subKeys = new Set((subagents || []).filter(isSubWorking).map(s => subKeyOf(s, false)));
    for (const d of allTasks) if (d?.status === 'working' && isSubTaskItem(d, projects) && (isNamedProject(cp) ? canonicalProjectSlug(d.project, projects) === cp : (sIds.has(+d.parent_task_id || +d.effective_parent_task_id) || sessionGroupKey(d) === tk))) subKeys.add(subKeyOf(d, true));
    const cap = Math.max(1, subKeys.size), cand = filterVisibleSessionTasks(raw, ctx).filter(x => !isTaskDone(x) && x.status !== 'dropped' && x.status !== 'needs' && (x.status === 'working' || isSubagentBackedWorking(x, ctx)));
    let capSet = null;
    if (cand.length > cap) {
      cand.sort((a, b) => (+isSubagentBackedWorking(b, ctx) - +isSubagentBackedWorking(a, ctx)) || (+(b.status === 'working') - +(a.status === 'working')) || (Math.max(+b.updated || 0, +b.started_at || 0, +b.at || 0) - Math.max(+a.updated || 0, +a.started_at || 0, +a.at || 0)) || ((+b.id || 0) - (+a.id || 0)));
      capSet = new Set(cand.slice(0, cap).map(x => +x.id));
    }
    rec = { sIds, capSet };
    cache.sessionInProg.set(scopeKey, rec);
  }
  return rec.sIds.has(+t.id) ? rec.capSet : null;
}
export const isTaskInProgress = (t, ctx = null) => Boolean(t && !isTaskDone(t) && t.status !== 'dropped' && t.status !== 'needs' && ((sessionInProgressIdSet(t, ctx)?.has(Number(t.id))) ?? (t.status === 'working' || isSubagentBackedWorking(t, ctx))));
export const isTaskNotStarted = (t, ctx = null) => Boolean(t && t.status !== 'dropped' && !isTaskDone(t) && !isTaskInProgress(t, ctx));
export function matchesTaskFilter(t, filter, ctx = null) {
  if (!t || t.status === 'dropped') return false;
  const f = effectiveTaskFilter(filter);
  if (f === 'prompts') return true;
  if (f === 'not_started') return isTaskNotStarted(t, ctx);
  if (f === 'in_progress') return isTaskInProgress(t, ctx);
  return isTaskDone(t);
}
export function countTaskFilterBuckets(tasks = [], ctx = null) {
  const norm = normalizeTaskCtx(ctx), effCtx = norm.allTasks.length ? ctx : { ...norm, allTasks: (tasks || []).filter(Boolean) };
  let notStarted = 0, inProgress = 0, unread = 0, done = 0;
  for (const t of tasks || []) {
    if (!t || t.status === 'dropped') continue;
    if (isTaskDone(t)) { done++; if (isTaskUnreadDone(t)) unread++; }
    else if (isTaskInProgress(t, effCtx)) inProgress++;
    else notStarted++;
  }
  return { notStarted, inProgress, unread, done };
}
export function sortDoneTasks(tasks = []) {
  return [...(tasks || [])].sort((a, b) => {
    const au = isTaskUnreadDone(a) ? 0 : 1, bu = isTaskUnreadDone(b) ? 0 : 1;
    if (au !== bu) return au - bu;
    return (+(b?.updated || b?.at || 0) - +(a?.updated || a?.at || 0)) || ((Number(b?.id) || 0) - (Number(a?.id) || 0));
  });
}
const threadStatusRank = (t, ctx) => {
  if (!t) return 5;
  if (t.status === 'needs') return isNeedsError(t) ? 0 : 1;
  if (isTaskInProgress(t, ctx)) return 2;
  if (isTaskUnreadDone(t)) return 3;
  if (!isTaskDone(t)) return 4;
  return 5;
};
const threadStatusKind = (t, ctx) => {
  if (!t) return 'idle';
  if (t.status === 'needs') return isNeedsError(t) ? 'error' : 'waiting';
  if (isTaskInProgress(t, ctx)) return 'running';
  if (isTaskUnreadDone(t)) return 'unreadDone';
  if (!isTaskDone(t)) return t.status === 'waiting_on' ? 'dependency' : 'idle';
  return 'readDone';
};
export function groupFollowUpThreads(tasks = [], { allTasks = [], subagents = [], projects = [], expandedSet = null, collapsedSet = null, defaultExpandAll = false } = {}) {
  const list = (tasks || []).filter(Boolean);
  if (!list.length) return [];
  const ctx = { allTasks: allTasks.length ? allTasks : list, subagents, projects };
  const byId = new Map(list.map(t => [Number(t.id), t]));
  // Strict direct 1-hop grouping: attach `t` to visible root `r` only when `t.follows_up_id == r.id`,
  // `r` is present in `list`, and `r` is not itself attached as a child.
  const attachedParent = new Map(), hasChildren = new Set();
  for (const t of [...list].sort((a, b) => (Number(a.id) || 0) - (Number(b.id) || 0))) {
    const tid = Number(t.id) || 0, pid = Number(t.follows_up_id || 0);
    if (tid > 0 && pid > 0 && pid !== tid && byId.has(pid) && !attachedParent.has(pid) && !hasChildren.has(tid)) {
      attachedParent.set(tid, pid);
      hasChildren.add(pid);
    }
  }
  const groups = new Map(), order = [];
  for (const t of list) {
    const tid = Number(t.id) || 0, rk = attachedParent.get(tid) ?? tid;
    if (!groups.has(rk)) { groups.set(rk, []); order.push(rk); }
    groups.get(rk).push(t);
  }
  return order.map(rootKey => {
    const raw = groups.get(rootKey);
    if (raw.length === 1) {
      const only = raw[0];
      return { rootKey: Number(only.id) || rootKey, parent: only, children: [], rolledStatusKind: threadStatusKind(only, ctx), rolledTask: only, defaultExpanded: false, expanded: false };
    }
    const byIdAsc = [...raw].sort((a, b) => (Number(a.id) || 0) - (Number(b.id) || 0));
    const parent = byId.get(rootKey) || byIdAsc[0];
    const children = byIdAsc.filter(x => Number(x.id) !== Number(parent.id));
    let rolledTask = parent, bestRank = threadStatusRank(parent, ctx);
    for (const c of children) {
      const r = threadStatusRank(c, ctx);
      if (r < bestRank) { bestRank = r; rolledTask = c; }
    }
    const defaultExpanded = Boolean(defaultExpandAll) || children.some(c => c.status === 'needs' || isTaskInProgress(c, ctx) || isTaskUnreadDone(c));
    const expanded = expandedSet?.has?.(rootKey) ? true : (collapsedSet?.has?.(rootKey) ? false : defaultExpanded);
    return { rootKey, parent, children, rolledStatusKind: threadStatusKind(rolledTask, ctx), rolledTask, defaultExpanded, expanded };
  });
}
const agentCtx = (a, ctx = null) => { const n = normalizeTaskCtx(ctx); return n.allTasks.length ? ctx : { ...n, allTasks: a?.tasks || [] }; };
export const countAgentFilterBuckets = (agents = [], ctx = null) => ({ notStarted: agents.filter(a => { const c = agentCtx(a, ctx); return filterVisibleSessionTasks(a?.tasks || [], c).some(t => isTaskNotStarted(t, c)); }).length, inProgress: agents.filter(a => { const c = agentCtx(a, ctx); return filterVisibleSessionTasks(a?.tasks || [], c).some(t => isTaskInProgress(t, c)); }).length, unread: agents.filter(a => (a?.tasks?.length ? filterVisibleSessionTasks(a.tasks, agentCtx(a, ctx)).some(isTaskUnreadDone) : a.unreadDone > 0)).length, done: agents.filter(a => (a?.tasks?.length ? filterVisibleSessionTasks(a.tasks, agentCtx(a, ctx)).some(isTaskDone) : a.done > 0)).length });
export const matchesAgentFilter = (a, filter, ctx = null) => { if (!a) return false; const c = agentCtx(a, ctx), f = effectiveTaskFilter(filter), vt = filterVisibleSessionTasks(a?.tasks || [], c); return f === 'prompts' ? true : f === 'not_started' ? vt.some(t => isTaskNotStarted(t, c)) : f === 'in_progress' ? vt.some(t => isTaskInProgress(t, c)) : (a.tasks?.length ? vt.some(isTaskDone) : a.done > 0); };
export function buildTaskFilterTabs({ notStarted = 0, inProgress = 0, unread = 0, done = 0, prompts = 0 } = {}) {
  if (!(prompts + notStarted + inProgress + unread + done > 0)) return [];
  return [
    ['prompts', 'Prompts'],
    ['not_started', `Not started ${notStarted}`],
    ['in_progress', `In progress ${inProgress}`],
    ['done', unread > 0 ? `Done ${unread}` : 'Done'],
  ];
}
export const effectiveTaskFilter = (current, _tabs = []) => current === 'unread' ? 'done' : (TASK_FILTER_IDS.includes(current) ? current : 'prompts');
export const taskFilterEmptyText = filter => ({
  prompts: 'No prompts in this session yet.',
  not_started: 'No dependent tasks waiting to start.',
  in_progress: 'No tasks in progress.',
  done: 'No completed tasks yet.',
}[effectiveTaskFilter(filter)] || 'No prompts in this session yet.');
export function loadSavedTaskFilter(scopeKey, fallbackMap = null) {
  try {
    const ls = globalThis.localStorage;
    if (ls?.getItem) {
      const raw = ls.getItem(TASK_FILTER_SCOPE_KEY);
      if (raw) {
        const map = JSON.parse(raw), val = map && scopeKey ? map[scopeKey] : '';
        if (val === 'unread') return 'done';
        if (TASK_FILTER_IDS.includes(val)) return val;
      }
      return 'prompts';
    }
  } catch {}
  const mem = scopeKey && fallbackMap ? fallbackMap.get(scopeKey) : '';
  if (mem === 'unread') return 'done';
  return TASK_FILTER_IDS.includes(mem) ? mem : 'prompts';
}
export function saveTaskFilter(scopeKey, filter, fallbackMap = null) {
  const norm = effectiveTaskFilter(filter);
  if (!scopeKey || !TASK_FILTER_IDS.includes(norm)) return;
  if (fallbackMap) fallbackMap.set(scopeKey, norm);
  try {
    const ls = globalThis.localStorage;
    if (!ls?.setItem) return;
    const raw = ls.getItem?.(TASK_FILTER_SCOPE_KEY);
    const map = raw ? (JSON.parse(raw) || {}) : {};
    map[scopeKey] = norm;
    ls.setItem(TASK_FILTER_SCOPE_KEY, JSON.stringify(map));
  } catch {}
}

/**
 * Optimistic waiting/approval guard: prevents stale in-flight /api/state polls from
 * flickering a task's "Waiting" badge or decided approval back after the owner replies.
 */
export function createOptimisticWaitingGuard(graceMs = 15000) {
  const clearedTasks = new Map(), decidedApprovals = new Map();
  let seq = 0;
  const clearTaskFields = t => {
    if (!t) return;
    t.status = 'working'; t.why = ''; t.need = ''; t.needs_kind = ''; t.needs_is_error = false;
    t.human_required = false; t.clarify = null; t.workspace_decision = false; t.has_pending_approval = false;
  };
  return {
    gen: () => seq,
    markCleared({ taskIds = [], approvalId = '', tasks = [], approvals = null, now = Date.now() } = {}) {
      const wall = Number(now) || Date.now(), g = ++seq, ids = new Set(taskIds.map(Number).filter(n => n > 0));
      const agentIds = new Set();
      for (const t of tasks || []) {
        if (ids.has(Number(t?.id)) && Number(t?.agent_id) > 0) agentIds.add(Number(t.agent_id));
      }
      if (approvalId && Array.isArray(approvals)) {
        const ap = approvals.find(a => a && String(a.id) === String(approvalId));
        if (ap) {
          if (Number(ap.task_id) > 0) ids.add(Number(ap.task_id));
          if (Number(ap.agent_id) > 0) agentIds.add(Number(ap.agent_id));
        }
        decidedApprovals.set(String(approvalId), { at: wall, gen: g });
        for (let i = approvals.length - 1; i >= 0; i--) if (String(approvals[i]?.id) === String(approvalId)) approvals.splice(i, 1);
      } else if (approvalId) {
        decidedApprovals.set(String(approvalId), { at: wall, gen: g });
      }
      for (const t of tasks || []) {
        const tid = Number(t?.id), aid = Number(t?.agent_id) || 0;
        const matchDirect = ids.has(tid);
        const matchAprSibling = Boolean(approvalId) && aid > 0 && agentIds.has(aid) && t.status === 'needs' && !isNeedsError(t) && (Boolean(t.has_pending_approval) || String(t.progress || '').toLowerCase().includes('waiting for approval'));
        if (matchDirect || matchAprSibling) {
          clearedTasks.set(tid, { baseUpdated: Number(t.updated) || 0, at: wall, gen: g });
          if (t.status === 'needs') clearTaskFields(t);
        }
      }
      for (const tid of ids) if (!clearedTasks.has(tid)) clearedTasks.set(tid, { baseUpdated: 0, at: wall, gen: g });
      return g;
    },
    rollback(gen) {
      if (!gen) return;
      for (const [tid, rec] of clearedTasks) if (rec.gen === gen) clearedTasks.delete(tid);
      for (const [aid, rec] of decidedApprovals) if (rec.gen === gen) decidedApprovals.delete(aid);
    },
    reconcile(tasks, approvals, requestGen = seq, now = Date.now()) {
      if (!clearedTasks.size && !decidedApprovals.size) return;
      const wall = Number(now) || Date.now();
      for (const [tid, rec] of clearedTasks) if (wall - rec.at > graceMs) clearedTasks.delete(tid);
      for (const [aid, rec] of decidedApprovals) if (wall - rec.at > graceMs) decidedApprovals.delete(aid);
      if (Array.isArray(approvals) && decidedApprovals.size) {
        const liveAprIds = new Set(approvals.map(a => String(a?.id || '')));
        for (const [aid, rec] of decidedApprovals) {
          if (!liveAprIds.has(aid)) decidedApprovals.delete(aid);
          else if (requestGen < rec.gen || (wall - rec.at) <= graceMs) {
            for (let i = approvals.length - 1; i >= 0; i--) if (String(approvals[i]?.id) === aid) approvals.splice(i, 1);
          }
        }
      }
      for (const t of tasks || []) {
        const tid = Number(t?.id), rec = clearedTasks.get(tid);
        if (!rec) continue;
        if (t.status !== 'needs') { clearedTasks.delete(tid); continue; }
        const srvUpd = Number(t.updated) || 0;
        if (requestGen >= rec.gen && rec.baseUpdated > 0 && srvUpd > rec.baseUpdated) {
          clearedTasks.delete(tid);
          continue;
        }
        clearTaskFields(t);
      }
    },
  };
}

export const isUnreadQueueTask = (t, projects = []) => Boolean(t && t.status !== 'dropped' && t.assignee !== 'owner' && !isSub(t, projects) && (!isBg(t) || t.status === 'needs') && (isPanelTaskUnread(t) || isTaskUnreadDone(t)));
const byUnreadRecency = (a, b) => (+(b?.updated || b?.at || 0) - +(a?.updated || a?.at || 0)) || ((Number(b?.id) || 0) - (Number(a?.id) || 0));
function resolveUnreadScope(tasks = [], projects = [], { taskId = 0, preferredProjectSlug = '', preferredAgentKey = '' } = {}) {
  const numId = Number(taskId) || 0;
  if (numId > 0) {
    const cur = (tasks || []).find(t => Number(t?.id) === numId);
    if (cur) {
      const sl = canonicalProjectSlug(cur.project, projects);
      if (isNamedProject(sl)) return { kind: 'project', slug: sl, agentKey: '' };
      const ak = String(sessionGroupKey(cur) || '').trim();
      return ak ? { kind: 'session', slug: '', agentKey: ak } : { kind: 'none', slug: '', agentKey: '' };
    }
  }
  const prefP = canonicalProjectSlug(preferredProjectSlug, projects);
  if (isNamedProject(prefP)) return { kind: 'project', slug: prefP, agentKey: '' };
  const prefA = String(preferredAgentKey || '').trim();
  if (prefA) return { kind: 'session', slug: '', agentKey: prefA };
  return { kind: 'none', slug: '', agentKey: '' };
}
const matchesUnreadScope = (t, scope, projects = []) => {
  if (!t || !scope || scope.kind === 'none') return false;
  const sl = canonicalProjectSlug(t.project, projects);
  if (scope.kind === 'project') return isNamedProject(sl) && sl.toLowerCase() === scope.slug.toLowerCase();
  if (scope.kind === 'session') return !isNamedProject(sl) && sessionGroupKey(t) === scope.agentKey;
  return false;
};
export function buildUnreadTaskQueue(tasks = [], projects = [], { taskId = 0, preferredProjectSlug = '', preferredAgentKey = '' } = {}) {
  const scope = resolveUnreadScope(tasks, projects, { taskId, preferredProjectSlug, preferredAgentKey });
  const unread = (tasks || []).filter(t => isUnreadQueueTask(t, projects));
  if (scope.kind !== 'none') return unread.filter(t => matchesUnreadScope(t, scope, projects)).sort(byUnreadRecency).map(t => Number(t.id)).filter(n => n > 0);
  if (Number(taskId) > 0) return [];
  return unread.sort(byUnreadRecency).map(t => Number(t.id)).filter(n => n > 0);
}
export function createUnreadReviewSession() {
  let active = false, queue = [], currentTaskId = 0, scope = { kind: 'none', slug: '', agentKey: '' };
  const ensureScope = (tasks = [], projects = []) => {
    if (scope.kind === 'none' && currentTaskId > 0) scope = resolveUnreadScope(tasks, projects, { taskId: currentTaskId });
    return scope;
  };
  const findStep = (from, delta, byId, sc, projects) => {
    if (!sc || sc.kind === 'none') return -1;
    for (let i = from === -1 ? (delta > 0 ? 0 : -1) : from + delta; i >= 0 && i < queue.length; i += delta) {
      const t = byId.get(queue[i]);
      if (t && t.status !== 'dropped' && matchesUnreadScope(t, sc, projects)) return i;
    }
    return -1;
  };
  const merge = (tasks = [], projects = []) => {
    if (!active) return;
    const sc = ensureScope(tasks, projects);
    if (sc.kind === 'none') return;
    const seen = new Set(queue);
    for (const t of (tasks || []).filter(x => isUnreadQueueTask(x, projects) && matchesUnreadScope(x, sc, projects) && !seen.has(Number(x.id))).sort(byUnreadRecency)) {
      if (Number(t.id) > 0) { seen.add(Number(t.id)); queue.push(Number(t.id)); }
    }
  };
  const pName = (t, projs) => { if (!t) return ''; const sl = canonicalProjectSlug(t.project, projs); return isNamedProject(sl) ? projectDisplayLabel(sl, (projs || []).find(p => String(p?.slug || '').toLowerCase() === sl.toLowerCase())) : ''; };
  const snapshot = (tasks = [], projects = []) => {
    if (!active) return { total: 0, position: 0, queue: [], prevId: 0, nextId: 0, prevTip: 'No unread tasks', nextTip: 'No unread tasks' };
    const sc = ensureScope(tasks, projects);
    const byId = new Map((tasks || []).filter(Boolean).map(t => [Number(t.id), t]));
    const idx = queue.indexOf(currentTaskId), pI = findStep(idx, -1, byId, sc, projects), nI = findStep(idx, 1, byId, sc, projects);
    const tip = (prev, i) => {
      const t = i >= 0 ? byId.get(queue[i]) : null;
      if (!t) return queue.length ? (prev ? 'At first unread task' : 'At last unread task') : 'No unread tasks';
      const p = pName(t, projects), ttl = cleanLabel(t.title || t.session_title || '');
      return `${prev ? 'Previous' : 'Next'} unread${p ? ` in ${p}` : ''} (${prev ? '← or ⌥←' : '→ or ⌥→'})${ttl ? ` — ${ttl}` : ''}`;
    };
    return { total: queue.length, position: idx >= 0 ? idx + 1 : 0, queue: [...queue], prevId: pI >= 0 ? queue[pI] : 0, nextId: nI >= 0 ? queue[nI] : 0, prevTip: tip(true, pI), nextTip: tip(false, nI) };
  };
  return {
    isActive: () => active, snapshot, reset() { active = false; queue = []; currentTaskId = 0; scope = { kind: 'none', slug: '', agentKey: '' }; },
    open(tid, tasks = [], projs = [], opts = {}) {
      active = true; currentTaskId = Number(tid) || 0;
      scope = resolveUnreadScope(tasks, projs, { taskId: currentTaskId, preferredProjectSlug: opts.preferredProjectSlug, preferredAgentKey: opts.preferredAgentKey });
      queue = scope.kind === 'none' ? [] : buildUnreadTaskQueue(tasks, projs, { taskId: currentTaskId, preferredProjectSlug: scope.slug, preferredAgentKey: scope.agentKey });
      return snapshot(tasks, projs);
    },
    focus(tid, tasks = [], projs = []) { if (!active) return this.open(tid, tasks, projs); currentTaskId = Number(tid) || 0; merge(tasks, projs); return snapshot(tasks, projs); },
    sync(tasks = [], projs = [], tid = currentTaskId) { if (!active) return null; if (Number(tid) > 0) currentTaskId = Number(tid); merge(tasks, projs); return snapshot(tasks, projs); },
    step(delta, tasks = [], projs = []) { if (!active || !delta) return 0; merge(tasks, projs); const sc = ensureScope(tasks, projs); const next = findStep(queue.indexOf(currentTaskId), delta > 0 ? 1 : -1, new Map((tasks || []).filter(Boolean).map(t => [Number(t.id), t])), sc, projs); return next >= 0 ? queue[next] : 0; },
  };
}
export const isEditableKeyTarget = el => Boolean(el && (['INPUT', 'TEXTAREA', 'SELECT'].includes(String(el.tagName || '').toUpperCase()) || el.isContentEditable || el.getAttribute?.('contenteditable') === 'true' || el.getAttribute?.('contenteditable') === '' || el.closest?.('.v5-comp-editor,[contenteditable="true"],[contenteditable=""]')));
export const unreadShortcutDelta = e => (!e || e.isComposing || e.metaKey || e.ctrlKey || e.shiftKey || (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') || isEditableKeyTarget(e.target)) ? 0 : (e.key === 'ArrowLeft' ? -1 : 1);
export const filterShortcutIndex = e => {
  if (!e || e.isComposing || e.shiftKey || isEditableKeyTarget(e.target)) return -1;
  const mod = Boolean((e.metaKey || e.ctrlKey) && !e.altKey) || Boolean(e.altKey && !e.metaKey && !e.ctrlKey);
  if (!mod) return -1;
  const n = ['1', '2', '3', '4'].indexOf(String(e.key || ''));
  return n >= 0 ? n : -1;
};

const FT_SVG = body => `<svg class="v5-ft-ico" width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">${body}</svg>`;
const FT_MAP = {
  py: '<path fill="#3776AB" d="M7.9 1.3c-1.8 0-3 .8-3 2.1v1.4h3.1v.5H3.8c-1.2 0-2.2 1-2.2 2.7s.8 2.7 2.2 2.7h1.1V9.3c0-1.1.9-2 2.1-2h3c1.1 0 1.9-.9 1.9-2V3.4c0-1.3-1.2-2.1-4-2.1Zm-1.5 1.1a.55.55 0 1 1 0 1.1.55.55 0 0 1 0-1.1Z"/><path fill="#E88B25" d="M12.2 5.3h-1.1v1.4c0 1.1-.9 2-2.1 2H6c-1.1 0-1.9.9-1.9 2v1.9c0 1.3 1.2 2.1 3.9 2.1 1.8 0 3-.8 3-2.1v-1.4H7.9v-.5h4.3c1.2 0 2.2-1 2.2-2.7s-.8-2.7-2.2-2.7Zm-2.7 7.1a.55.55 0 1 1 0 1.1.55.55 0 0 1 0-1.1Z"/>',
  swift: '<path fill="#F05138" d="M13.8 11.4c-.5-.8-.2-2 .3-2.9.8-1.6.4-3.7-1.1-5.1 1.1 1.8.8 4.1-.7 5.3C10 7.1 7.2 4.8 4.7 2.9c1.2 1.8 2.9 3.8 4.6 5.3-1.8-.9-3.9-2.4-5.7-4.1 1 1.9 2.8 3.9 5 5.1-2.2.7-4.6.4-6.9-1.3 2.7 3.3 7.8 4.1 10.8 1.9.9.6 1.6 1.2 2.1 2 .5-1.1.1-2.1-.8-2.4Z"/>',
  rs: '<g stroke="#DE6B35" stroke-width="1.4" stroke-linecap="round"><circle cx="8" cy="8" r="4.1"/><path d="M8 1.4v1.7M8 12.9v1.7M1.4 8h1.7M12.9 8h1.7M3.3 3.3l1.2 1.2M11.5 11.5l1.2 1.2M12.7 3.3l-1.2 1.2M4.5 11.5l-1.2 1.2"/></g><circle cx="8" cy="8" r="1.9" fill="#DE6B35"/>',
  ts: '<rect x="1.5" y="1.5" width="13" height="13" rx="2.4" fill="#3178C6"/><path stroke="#ffffff" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round" d="M3.7 7.1h3.6M5.5 7.1v5M12.4 7.5c-.5-.4-1.1-.5-1.7-.4-.7.1-1.1.5-1 1.1.1.5.5.7 1.3.9.9.2 1.4.5 1.4 1.3 0 .8-.7 1.4-1.8 1.4-.7 0-1.3-.2-1.8-.6"/>',
  js: '<rect x="1.5" y="1.5" width="13" height="13" rx="2.4" fill="#D97706"/><path stroke="#0e0f12" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" d="M6.8 6.8v3.9c0 .9-.5 1.4-1.3 1.4-.6 0-1-.3-1.2-.7M12.4 7.4c-.5-.4-1.1-.5-1.7-.4-.7.1-1.1.5-1 1.1.1.5.5.7 1.3.9.9.2 1.4.5 1.4 1.3 0 .8-.7 1.4-1.8 1.4-.7 0-1.3-.2-1.8-.6"/>',
  html: '<path fill="#E34F26" d="M2.4 2.1h11.2l-1 10.6L8 14.2l-4.6-1.5-1-10.6Z"/><path stroke="#ffffff" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" d="M10.7 4.9H5.4l.3 2.7h4.8l-.4 3.4-2.1.7-2.1-.7-.1-1.2"/>',
  css: '<path fill="#264DE4" d="M2.4 2.1h11.2l-1 10.6L8 14.2l-4.6-1.5-1-10.6Z"/><path stroke="#ffffff" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" d="M5.2 4.9h5.6l-.3 2.7H6.1m4.4 0-.4 3.4-2.1.7-2.1-.7-.1-1.2"/>',
  svelte: '<path fill="#FF3E00" d="M12.2 4.1a3.2 3.2 0 0 0-4.3-.9L4.7 5.3a2.9 2.9 0 0 0-.8 4c.3.5.7.9 1.2 1.1-.5.7-.6 1.7-.1 2.5a3.2 3.2 0 0 0 4.3.9l3.2-2.1a2.9 2.9 0 0 0 .8-4c-.3-.5-.7-.9-1.2-1.1.5-.7.6-1.7.1-2.5Z"/><path stroke="#ffffff" stroke-width="1.25" stroke-linecap="round" d="M9.8 5.2 6.4 7.4a1.2 1.2 0 0 0-.3 1.7c.4.6 1.1.8 1.8.4l1.9-1.2c.6-.4 1.3-.2 1.7.4a1.2 1.2 0 0 1-.3 1.7l-3.4 2.2"/>',
  go: '<path stroke="#00ADD8" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" d="M1.8 6.4h2.5M1.4 8.6h2.2M2.1 10.8h2M8.7 6.5a2.1 2.1 0 1 0 0 3.2h-1.8m4.8-3.2a2.1 2.1 0 1 0 0 3.4 2.1 2.1 0 0 0 0-3.4Z"/>',
  rb: '<path fill="#CC342D" d="M5.1 2.4h5.8l3.2 3.4L8 13.7 1.9 5.8l3.2-3.4Z"/><path stroke="#ffffff" stroke-opacity=".55" stroke-width="1.1" stroke-linejoin="round" d="M2 5.8h12M5.1 2.4l1.4 3.4L8 13.7l1.5-7.9 1.4-3.4"/>',
  java: '<path stroke="#E76F00" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" d="M4.1 8.1h6.4v2.6a3.2 3.2 0 0 1-6.4 0V8.1Zm6.4.6h1.3a1.3 1.3 0 0 1 0 2.6h-1.3M3.5 14h7.8M6.1 2.2c-.8 1 .8 1.8 0 2.8m2.6-2.4c-.8 1 .8 1.8 0 2.8"/>',
  c: '<path fill="#00599C" d="M8 1.6 13.6 4.8v6.4L8 14.4 2.4 11.2V4.8L8 1.6Z"/><path stroke="#ffffff" stroke-width="1.5" stroke-linecap="round" d="M10.4 6.2a2.7 2.7 0 1 0 0 3.6"/>',
  cpp: '<path fill="#00599C" d="M8 1.6 13.6 4.8v6.4L8 14.4 2.4 11.2V4.8L8 1.6Z"/><path stroke="#ffffff" stroke-width="1.4" stroke-linecap="round" d="M8.8 6.3a2.4 2.4 0 1 0 0 3.4M10.4 8h2M11.4 7v2M12.9 8h1.5"/>',
  sh: '<rect x="1.6" y="2.3" width="12.8" height="11.4" rx="2.2" stroke="#4ADE80" stroke-width="1.35"/><path stroke="#4ADE80" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round" d="m4.5 6.1 2.3 2-2.3 2M8.2 10.2h3.4"/>',
  md: '<rect x="1.6" y="2.8" width="12.8" height="10.4" rx="2" stroke="#60A5FA" stroke-width="1.35"/><path stroke="#60A5FA" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" d="M4.1 10.4V5.7l1.9 2.5 1.9-2.5v4.7M11.1 5.7v4.5M9.7 8.8l1.4 1.5 1.4-1.5"/>',
  json: '<path stroke="#8FC79A" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" d="M5.6 3.2c-1 0-1.4.6-1.4 1.5v1.8c0 .8-.4 1.3-1.2 1.5.8.2 1.2.7 1.2 1.5v1.8c0 .9.4 1.5 1.4 1.5M10.4 3.2c1 0 1.4.6 1.4 1.5v1.8c0 .8.4 1.3 1.2 1.5-.8.2-1.2.7-1.2 1.5v1.8c0 .9-.4 1.5-1.4 1.5"/>',
  sql: '<g stroke="#A78BFA" stroke-width="1.4" stroke-linecap="round"><ellipse cx="8" cy="4.4" rx="4.8" ry="1.8"/><path d="M3.2 4.4v7.2c0 1 2.1 1.8 4.8 1.8s4.8-.8 4.8-1.8V4.4M3.2 8c0 1 2.1 1.8 4.8 1.8s4.8-.8 4.8-1.8"/></g>',
  docker: '<path fill="#2496ED" d="M4.4 5.1h1.7v1.6H4.4zm2.2 0h1.7v1.6H6.6zm2.2 0h1.7v1.6H8.8zm-4.4 2.1h1.7v1.6H4.4zm2.2 0h1.7v1.6H6.6zm2.2 0h1.7v1.6H8.8zm2.2 0h1.7v1.6H11zM14 8.3c-.4-.3-1.1-.4-1.5-.2-.1-.5-.4-.9-.8-1.2-.2.5-.3 1.1-.1 1.6H2.1c-.1 2.7 1.6 4.7 4.7 4.7 3.6 0 6.1-1.7 7.1-4.3.4 0 .8-.2 1-.6-.3-.1-.6-.1-.9 0Z"/>',
  cfg: '<g stroke="#94A3B8" stroke-width="1.4" stroke-linecap="round"><path d="M3 4.8h10M3 8h10M3 11.2h10"/><circle cx="5.5" cy="4.8" r="1.2" fill="#0e0f12"/><circle cx="10.5" cy="8" r="1.2" fill="#0e0f12"/><circle cx="6.8" cy="11.2" r="1.2" fill="#0e0f12"/></g>',
  img: '<g stroke="#C084FC" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2.8" width="12" height="10.4" rx="2"/><circle cx="5.6" cy="6.2" r="1"/><path d="m2.6 11.4 3.4-3.3 2.5 2.4 1.9-1.8 3 2.7"/></g>',
  media: '<rect x="2" y="2.8" width="12" height="10.4" rx="2" stroke="#60A5FA" stroke-width="1.4"/><polygon points="6.6 5.6 11 8 6.6 10.4" fill="#60A5FA"/>',
  pdf: '<g stroke="#F08A6C" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 2H4.2a1.4 1.4 0 0 0-1.4 1.4v9.2A1.4 1.4 0 0 0 4.2 14h7.6a1.4 1.4 0 0 0 1.4-1.4V5.7L9.5 2z"/><polyline points="9.2 2 9.2 5.8 13.2 5.8"/><line x1="5.4" y1="9.4" x2="10.6" y2="9.4"/><line x1="5.4" y1="11.5" x2="8.8" y2="11.5"/></g>',
  def: '<g stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 2H4.2a1.4 1.4 0 0 0-1.4 1.4v9.2A1.4 1.4 0 0 0 4.2 14h7.6a1.4 1.4 0 0 0 1.4-1.4V5.7L9.5 2z"/><polyline points="9.2 2 9.2 5.8 13.2 5.8"/></g>',
};
const FT_EXT = { rs: 'rs', swift: 'swift', ts: 'ts', tsx: 'ts', js: 'js', mjs: 'js', cjs: 'js', jsx: 'js', svelte: 'svelte', py: 'py', pyw: 'py', pyi: 'py', go: 'go', rb: 'rb', java: 'java', kt: 'java', c: 'c', h: 'c', cpp: 'cpp', cc: 'cpp', cxx: 'cpp', hpp: 'cpp', md: 'md', markdown: 'md', mdx: 'md', json: 'json', jsonc: 'json', jsonl: 'json', css: 'css', scss: 'css', sass: 'css', less: 'css', html: 'html', htm: 'html', sh: 'sh', bash: 'sh', zsh: 'sh', fish: 'sh', sql: 'sql', sqlite: 'sql', db: 'sql', dockerfile: 'docker', yaml: 'cfg', yml: 'cfg', toml: 'cfg', ini: 'cfg', conf: 'cfg', service: 'cfg', plist: 'cfg', env: 'cfg', png: 'img', jpg: 'img', jpeg: 'img', webp: 'img', svg: 'img', gif: 'img', heic: 'img', mp4: 'media', mov: 'media', webm: 'media', m4v: 'media', mp3: 'media', wav: 'media', m4a: 'media', ogg: 'media', flac: 'media', pdf: 'pdf' };
export function fileTypeIconSvg(rawPath) { const base = (String(rawPath || '').split('#')[0].split('?')[0].trim().toLowerCase().split(/[\\/]/).pop() || ''), ext = base.includes('.') ? base.split('.').pop() : '', key = (base === 'dockerfile' || base.startsWith('dockerfile.')) ? 'docker' : ((base === '.env' || base.startsWith('.env.')) ? 'cfg' : (FT_EXT[ext] || 'def')); return FT_SVG(FT_MAP[key] || FT_MAP.def); }
export const isReviewUnreadShortcut = e => {
  if (!e || e.isComposing || !e.shiftKey || String(e.key || '').toLowerCase() !== 'u') return false;
  if ((e.metaKey || e.ctrlKey) && !e.altKey) return true;
  return Boolean(e.altKey && !e.metaKey && !e.ctrlKey && !isEditableKeyTarget(e.target));
};
export const isFocusComposerShortcut = e => {
  if (!e || e.isComposing || !e.shiftKey || String(e.key || '').toLowerCase() !== 'r') return false;
  if ((e.metaKey || e.ctrlKey) && !e.altKey) return true;
  return Boolean(e.altKey && !e.metaKey && !e.ctrlKey && !isEditableKeyTarget(e.target));
};
export const isToggleRightPanelShortcut = e => {
  if (!e || e.isComposing || e.shiftKey) return false;
  const k = String(e.key || '').toLowerCase(), code = String(e.code || '');
  if (e.key === '\\' || code === 'Backslash') {
    if ((e.metaKey || e.ctrlKey) && !e.altKey) return true;
    return Boolean(e.altKey && !e.metaKey && !e.ctrlKey && !isEditableKeyTarget(e.target));
  }
  if ((e.metaKey || e.ctrlKey) && e.altKey) {
    return code === 'KeyB' || k === 'b' || e.key === '∫' || code === 'KeyS' || k === 's' || e.key === 'ß';
  }
  return false;
};
export function resolveAgentNavTarget(id, state, { byId = null, sessionSubs = null, tab = 'tasks' } = {}) {
  const numId = +id || 0;
  if (!numId) return null;
  const st = state || {}, projs = st.projects || [], allTasks = st.tasks || [];
  const t = byId?.get?.(numId) || allTasks.find(x => +x.id === numId) || null;
  let liveParentKey = '', liveSub = null;
  if (sessionSubs) {
    for (const [sk, list] of sessionSubs.entries()) {
      const hit = (list || []).find(s => Number(s?.task_id) === numId);
      if (hit) { liveParentKey = sk; liveSub = hit; break; }
    }
  }
  if (!t) return liveSub && liveParentKey ? { kind: 'live_sub', key: liveParentKey, subId: liveSub.id } : { kind: 'unknown', taskId: numId, tab };
  if (isSub(t, projs) || Number(t.parent_task_id || 0) > 0 || Boolean(liveSub)) {
    const subId = liveSub?.id || `task-${t.id}`, parentId = Number(t.parent_task_id || t.effective_parent_task_id || 0);
    const parentT = parentId > 0 ? (byId?.get?.(parentId) || allTasks.find(x => +x.id === parentId)) : null;
    if (parentT) {
      const pSlug = canonicalProjectSlug(parentT.project, projs);
      if (isNamedProject(pSlug)) { const lead = deriveProjectLead(pSlug, st); if (lead.leadAgent) return { kind: 'agent', key: lead.leadAgent.key, repId: lead.leadAgent.rep.id, tab: 'tasks', subId }; }
      return { kind: 'agent', key: sessionGroupKey(parentT), repId: parentT.id, tab: 'tasks', subId };
    }
    if (liveParentKey) return { kind: 'live_sub', key: liveParentKey, subId };
    const canonSub = canonicalProjectSlug(t.project, projs);
    if (isNamedProject(canonSub)) { const lead = deriveProjectLead(canonSub, st); if (lead.leadAgent) return { kind: 'agent', key: lead.leadAgent.key, repId: lead.leadAgent.rep.id, tab: 'tasks', subId }; }
    return { kind: 'agent', key: sessionGroupKey(t), repId: t.id, tab, subId: liveSub ? subId : '' };
  }
  const canon = canonicalProjectSlug(t.project, projs);
  if (isNamedProject(canon)) { const lead = deriveProjectLead(canon, st); if (lead.leadAgent) return { kind: 'agent', key: lead.leadAgent.key, repId: lead.leadAgent.rep.id, tab, subId: '' }; }
  return { kind: 'agent', key: sessionGroupKey(t), repId: t.id, tab, subId: '' };
}
export const firstUnreadTaskId = (tasks = [], projects = [], opts = {}) => buildUnreadTaskQueue(tasks, projects, opts)[0] || 0;
const stepChev = pts => `<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="${pts}"/></svg>`;
export function renderUnreadStepperHtml(nav, esc) {
  const n = nav || { total: 0, position: 0, prevId: 0, nextId: 0, prevTip: 'No unread tasks', nextTip: 'No unread tasks' };
  const btn = (attr, id, tip, pts) => `<button type="button" class="v5-ov-step-btn" ${attr}="1"${id > 0 ? '' : ' disabled'} aria-label="${esc(tip)}" title="${esc(tip)}">${stepChev(pts)}</button>`;
  return `<div class="v5-ov-unread-nav" role="group" aria-label="Unread task navigation">${n.total > 0 ? `<span class="v5-ov-unread-pos" aria-live="polite">${n.position} / ${n.total}</span>` : ''}<div class="v5-ov-stepper">${btn('data-v5-unread-prev', n.prevId, n.prevTip, '15 18 9 12 15 6')}${btn('data-v5-unread-next', n.nextId, n.nextTip, '9 18 15 12 9 6')}</div></div>`;
}
