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
  const proj = (projects || []).find(p => String(p?.slug || '').toLowerCase() === canon.toLowerCase());
  if (!proj) return false;
  const leadAid = Number(proj.lead_agent_id || 0), leadTid = Number(proj.lead_task_id || 0);
  const aid = Number(t.agent_id || 0), tid = Number(t.id || 0);
  if (leadAid > 0 && aid > 0) return aid !== leadAid;
  if (leadTid > 0 && aid <= 0) return tid !== leadTid;
  return false;
}
const isExplicitSub = t => Boolean(t && (t.is_subagent === true || Number(t.parent_task_id || 0) > 0 || Number(t.effective_parent_task_id || 0) > 0 || (typeof t.handoff_from === 'string' && t.handoff_from.trim()) || t.agent_role === 'subagent' || t.mode === 'subagent'));
export const isSub = (t, projects = []) => isExplicitSub(t) || isSecondaryProjectSubagent(t, projects);
export const isBg = t => Boolean(t && (t.is_system_service || String(t.title || '').startsWith('Index My Life (Incremental')));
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
export const isSubOwnerWaiting = s => Boolean(s && s.status === 'needs' && (s.has_pending_approval === true || (s.needs_kind === 'owner' && !isSubError(s)) || (!s.needs_kind && !isSubError(s) && s.human_required === true)));
export function subNeedsLabel(s) {
  if (!s) return '';
  if (isSubError(s)) return 'Error';
  if (s.has_pending_approval === true || s.needs_kind === 'owner') return 'Waiting on you';
  if (s.needs_kind === 'parent') return 'Waiting on lead';
  if (s.needs_kind === 'harness') return 'Paused by check';
  if (s.status === 'needs') return s.human_required === true ? 'Waiting on you' : 'Waiting on lead';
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

export function canonicalProjectSlug(raw, projects = []) {
  const trimmed = String(raw || '').trim();
  if (isStandaloneSlug(trimmed)) return '';
  const low = trimmed.toLowerCase(), normPath = normFsPath(trimmed), normLow = normPath.toLowerCase(), list = projects || [];
  for (const p of list) {
    const slug = String(p?.slug || '').trim(); if (!slug) continue;
    if (slug.toLowerCase() === low) return slug;
    const nm = String(p?.name || p?.title || '').trim();
    if (nm && nm.toLowerCase() === low) return slug;
    for (const cand of [p?.path, p?.vm_path, p?.vmPath]) {
      const pp = normFsPath(cand);
      if (pp && pp.toLowerCase() === normLow) return slug;
    }
  }
  if (isPathLike(normPath)) {
    let bestSub = null, bestLen = 0;
    for (const p of list) {
      const slug = String(p?.slug || '').trim(); if (!slug) continue;
      for (const cand of [p?.path, p?.vm_path, p?.vmPath]) {
        const pp = normFsPath(cand).toLowerCase();
        if (pp && normLow.startsWith(`${pp}/`) && pp.length > bestLen) { bestSub = slug; bestLen = pp.length; }
      }
    }
    if (bestSub) return bestSub;
    const base = normPath.split('/').filter(Boolean).pop()?.toLowerCase() || '';
    if (base) {
      const baseSlug = base.replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '');
      const matches = [];
      for (const p of list) {
        const slug = String(p?.slug || '').trim();
        const hasFolder = Boolean(p?.has_folder || p?.hasFolder || String(p?.path || '').trim() || String(p?.vm_path || p?.vmPath || '').trim());
        if (!slug || !hasFolder) continue;
        const pBases = [p?.path, p?.vm_path, p?.vmPath].map(x => normFsPath(x).split('/').filter(Boolean).pop()?.toLowerCase()).filter(Boolean);
        if (slug.toLowerCase() === base || slug.toLowerCase() === baseSlug || pBases.includes(base)) matches.push(slug);
      }
      if (matches.length === 1) return matches[0];
    }
  }
  return trimmed;
}

// Only truly running/queued agent work counts as Active (never waiting-for-owner `needs`, `idle`, or `waiting_on`).
export const ACTIVE_AGENT_STATUSES = new Set(['working', 'open', 'queued']);

export function deriveProjects(state) {
  const reg = state?.projects || [], map = new Map(), meta = new Map(reg.map(p => [String(p?.slug || '').trim().toLowerCase(), p]));
  const isArchived = p => String(p?.status || '').toLowerCase() === 'archived';
  const hasFolderOf = p => Boolean(p?.has_folder || p?.hasFolder || String(p?.path || '').trim() || String(p?.vm_path || p?.vmPath || '').trim());
  const nodesOf = p => Array.isArray(p?.default_nodes) ? p.default_nodes : (Array.isArray(p?.defaultNodes) ? p.defaultNodes : (typeof p?.default_nodes === 'string' && p.default_nodes.trim() ? p.default_nodes : []));
  const ensure = (sl, p) => map.get(sl) || (map.set(sl, { slug: sl, label: projectDisplayLabel(sl, p), path: p?.path || '', vmPath: p?.vm_path || p?.vmPath || '', hasFolder: hasFolderOf(p), defaultNodes: nodesOf(p), leadAgentId: Number(p?.lead_agent_id || 0), leadTaskId: Number(p?.lead_task_id || 0), tasks: [], agentTaskCount: 0, waiting: 0, ownWaiting: 0, subWaitFromTasks: 0, subOwnerWaiting: 0, working: 0, active: 0, done: 0, unreadDone: 0, latest: 0, lastOutcomeAt: Number(p?.last_outcome_at || 0), createdAt: Number(p?.created_at || 0) }), map.get(sl));
  const namedReg = reg.filter(p => { const s = String(p?.slug || '').trim(); return s && !isPathLike(normFsPath(s)); });
  for (const p of reg) {
    if (isArchived(p)) continue;
    const rawSlug = String(p?.slug || '').trim();
    if (!rawSlug) continue;
    const sl = canonicalProjectSlug(rawSlug, namedReg);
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
  for (const t of state?.tasks || []) {
    if (!t || t.status === 'dropped' || isSub(t, reg) || (isBg(t) && t.status !== 'needs')) continue;
    const sl = canonicalProjectSlug(t.project, reg), g = ensure(sl, meta.get(sl.toLowerCase()));
    g.tasks.push(t);
    if (t.assignee !== 'owner') {
      g.agentTaskCount++;
      if (isTaskOwnerWaiting(t)) g.ownWaiting++;
      else if (ACTIVE_AGENT_STATUSES.has(t.status)) { g.active++; if (t.status === 'working') g.working++; }
      else if (t.status === 'done') { g.done++; if (isPanelTaskUnread(t)) g.unreadDone++; }
      g.subWaitFromTasks += taskSubOwnerWaitingCount(t);
    }
    const outAt = taskOutcomeAt(t);
    if (outAt > g.lastOutcomeAt) g.lastOutcomeAt = outAt;
    const tAt = Number(t.at || 0);
    if (tAt > 0 && (!g.createdAt || tAt < g.createdAt)) g.createdAt = tAt;
    g.latest = Math.max(g.latest, +(t.updated || t.at || 0));
  }
  return [...map.values()].filter(p => (p.tasks.length || p.slug) && !isArchived(meta.get(String(p.slug || '').toLowerCase()))).map(g => {
    const p = meta.get(String(g.slug || '').toLowerCase());
    g.done = Math.max(g.done, Number(p?.done_count || 0) || 0);
    g.unreadDone = Math.max(g.unreadDone, Number(p?.unread_done_count || 0) || 0);
    g.lastOutcomeAt = Math.max(g.lastOutcomeAt, Number(p?.last_outcome_at || 0));
    const pCreated = Number(p?.created_at || 0);
    if (pCreated > 0 && (!g.createdAt || pCreated < g.createdAt)) g.createdAt = pCreated;
    g.subOwnerWaiting = Math.max(g.subWaitFromTasks, Math.max(0, Number(p?.subagent_owner_waiting_count || 0) || 0));
    g.waiting = g.ownWaiting + g.subOwnerWaiting;
    g.tasks = sortSessionTasks(g.tasks);
    g.rep = g.tasks.find(x => x.assignee !== 'owner' && (isTaskOwnerWaiting(x) || x.status === 'working')) || g.tasks.find(x => x.assignee !== 'owner') || g.tasks[0] || null;
    return g;
  }).sort((a, b) => (b.lastOutcomeAt - a.lastOutcomeAt) || (b.createdAt - a.createdAt) || a.label.localeCompare(b.label));
}

export function sidebarRowMeta({ waiting = 0, unreadDone = 0, hasError = false } = {}) {
  if (waiting > 0) return { text: `${waiting} waiting`, dotCls: hasError ? ' alert' : ' cobalt', metaCls: ' v5-accent' };
  if (unreadDone > 0) return { text: String(unreadDone), dotCls: ' good', metaCls: ' v5-good' };
  return { text: '', dotCls: '', metaCls: '' };
}

export function deriveFolderProjects(state) {
  return deriveProjects(state).filter(p => p.hasFolder === true);
}

export function deriveStandaloneSessions(state) {
  const reg = state?.projects || [];
  const folderSlugs = new Set(deriveFolderProjects(state).map(p => String(p.slug || '').toLowerCase()));
  const standaloneTasks = (state?.tasks || []).filter(t => {
    if (!t || t.status === 'dropped' || isSub(t, reg) || t.assignee === 'owner' || (isBg(t) && t.status !== 'needs')) return false;
    const sl = canonicalProjectSlug(t.project, reg);
    return !isNamedProject(sl) || !folderSlugs.has(sl.toLowerCase());
  });
  return deriveProjectAgents(standaloneTasks, reg);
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
    const rep = sorted.find(x => isTaskOwnerWaiting(x)) || sorted.find(x => x.status === 'needs') || sorted.find(x => x.status === 'working') || sorted[0];
    const rootTask = byCreated.find(x => x.mode !== 'checklist') || byCreated[0] || rep;
    const ownWaiting = raw.filter(isTaskOwnerWaiting).length;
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
    const working = raw.filter(t => t.status === 'working').length;
    const active = raw.filter(t => ACTIVE_AGENT_STATUSES.has(t.status)).length;
    const done = raw.filter(t => t.status === 'done').length;
    const unreadDone = raw.filter(t => t.status === 'done' && isPanelTaskUnread(t)).length;
    const latest = Math.max(0, ...raw.map(t => +(t.updated || t.at || 0)));
    const lastOutcomeAt = Math.max(0, ...raw.map(taskOutcomeAt));
    const createdTimes = raw.map(t => Number(t.at || 0)).filter(n => n > 0);
    const createdAt = createdTimes.length ? Math.min(...createdTimes) : 0;
    agents.push({
      key, id: key, title: stableSessionTitle(byCreated), harness: taskHarness(rep),
      rep, rootTask, projectSlug: canonicalProjectSlug(rep?.project || rootTask?.project || '', projects),
      tasks: sorted, waiting, ownWaiting, subOwnerWaiting, waitingSubagentIds, hasError, working, active, done, unreadDone, total: raw.length, latest, lastOutcomeAt, createdAt,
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
  const label = projectDisplayLabel(canon, projMeta);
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
    });
  }
  const mergedSubs = mergeProjectSubagents(liveSubagents, secondary);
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
  const leadAgent = {
    ...chosen, projectSlug: canon, tasks: sortedLead, total: sortedLead.length,
    waiting: leadOwnWaiting + leadSubOwnerWaiting,
    ownWaiting: leadOwnWaiting,
    subOwnerWaiting: leadSubOwnerWaiting,
    waitingSubagentIds: leadWaitSubIds,
    working: sortedLead.filter(t => t.status === 'working').length,
    active: sortedLead.filter(t => ACTIVE_AGENT_STATUSES.has(t.status)).length,
    done: sortedLead.filter(t => t.status === 'done').length,
    unreadDone: sortedLead.filter(t => t.status === 'done' && isPanelTaskUnread(t)).length,
    hasError: sortedLead.some(t => isTaskOwnerWaiting(t) && isNeedsError(t)),
    latest: Math.max(chosen.latest, ...sortedLead.map(t => +(t.updated || t.at || 0))),
  };
  return { slug: canon, label, leadAgent, secondarySubagents: mergedSubs, ownerTasks };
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

export function computeOwnerWaitCount(state) {
  const tasks = state?.tasks || [], aps = state?.approvals || [], regProjs = state?.projects || [];
  const waitT = tasks.filter(t => t && isTaskOwnerWaiting(t) && !isBg(t) && !isSub(t, regProjs) && t.assignee !== 'owner');
  const allAgents = deriveProjectAgents(tasks, regProjs);
  const subWait = allAgents.reduce((n, a) => n + (Number(a.subOwnerWaiting) || 0), 0);
  return waitT.length + aps.length + subWait;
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
  const hasWaiting = all.some(t => t.status === 'needs');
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
export const taskStatusIconHtml = t => statusIconHtml(t?.status === 'working' ? 'running' : t?.status === 'needs' ? (isNeedsError(t) ? 'error' : 'waiting') : isTaskDone(t) ? (isTaskUnreadDone(t) ? 'unreadDone' : 'readDone') : t?.status === 'waiting_on' ? 'dependency' : 'idle');
export const agentStatusIconHtml = a => statusIconHtml(a?.hasError ? 'error' : (a?.waiting || 0) > 0 ? 'waiting' : (a?.working || 0) > 0 ? 'running' : (a?.unreadDone || 0) > 0 ? 'unreadDone' : (a?.done || 0) > 0 ? 'readDone' : 'idle');
export const TASK_FILTER_IDS = ['not_started', 'in_progress', 'unread', 'done'];
export const TASK_FILTER_SCOPE_KEY = 'hive.v5.taskFilterByScope';
const isSessionRootAnchor = t => Boolean(t && t.mode !== 'checklist' && (t.is_session_root === true || t.mode === 'direct' || t.mode === 'worker'));
const isActiveSessionTask = t => Boolean(t && (t.status === 'working' || t.status === 'needs'));
export function filterVisibleSessionTasks(tasks = []) {
  const list = (tasks || []).filter(Boolean);
  if (!list.some(t => t.mode === 'checklist')) return list;
  const hasActiveChecklist = list.some(t => t.mode === 'checklist' && isActiveSessionTask(t));
  return list.filter(t => !isSessionRootAnchor(t) || (!hasActiveChecklist && isActiveSessionTask(t)));
}
const hasCompletedDeliverable = t => Number(t?.completed_at || 0) > 0 && Boolean(String(t?.outcome || '').trim());
export const isTaskDone = t => Boolean(t && (t.status === 'done' || (t.status === 'idle' && hasCompletedDeliverable(t))));
export const isTaskUnreadDone = t => isTaskDone(t) && (t.status === 'done' ? isPanelTaskUnread(t) : !(Number(t?.reviewed_at) > 0 && Number(t?.reviewed_at) >= Number(t?.updated)));
export const isTaskNotStarted = t => {
  if (!t || t.status === 'dropped' || isTaskDone(t)) return false;
  if (t.status === 'waiting_on') return true;
  if (t.status !== 'open' && t.status !== 'queued') return false;
  return (Array.isArray(t.blocked_by) && t.blocked_by.length > 0)
    || (Array.isArray(t.depends_on_ids) && t.depends_on_ids.length > 0)
    || Number(t.depends_on) > 0;
};
export const isTaskInProgress = t => Boolean(t && t.status !== 'dropped' && !isTaskDone(t) && !isTaskNotStarted(t));
export function matchesTaskFilter(t, filter) {
  if (!t) return false;
  if (filter === 'not_started') return isTaskNotStarted(t);
  if (filter === 'in_progress') return isTaskInProgress(t);
  if (filter === 'done') return isTaskDone(t);
  return isTaskUnreadDone(t);
}
export function countTaskFilterBuckets(tasks = []) {
  let notStarted = 0, inProgress = 0, unread = 0, done = 0;
  for (const t of tasks || []) {
    if (!t || t.status === 'dropped') continue;
    if (isTaskDone(t)) { done++; if (isTaskUnreadDone(t)) unread++; }
    else if (isTaskNotStarted(t)) notStarted++;
    else inProgress++;
  }
  return { notStarted, inProgress, unread, done };
}
const agentVisibleTasks = a => filterVisibleSessionTasks(a?.tasks || []);
export const countAgentFilterBuckets = (agents = []) => ({
  notStarted: agents.filter(a => agentVisibleTasks(a).some(isTaskNotStarted)).length,
  inProgress: agents.filter(a => agentVisibleTasks(a).some(isTaskInProgress)).length,
  unread: agents.filter(a => (a?.tasks?.length ? agentVisibleTasks(a).some(isTaskUnreadDone) : a.unreadDone > 0)).length,
  done: agents.filter(a => (a?.tasks?.length ? agentVisibleTasks(a).some(isTaskDone) : a.done > 0)).length,
});
export const matchesAgentFilter = (a, filter) => {
  if (!a) return false;
  const vt = agentVisibleTasks(a);
  if (filter === 'not_started') return vt.some(isTaskNotStarted);
  if (filter === 'in_progress') return vt.some(isTaskInProgress);
  if (filter === 'done') return a.tasks?.length ? vt.some(isTaskDone) : a.done > 0;
  return a.tasks?.length ? vt.some(isTaskUnreadDone) : a.unreadDone > 0;
};
export function buildTaskFilterTabs({ notStarted = 0, inProgress = 0, unread = 0, done = 0 } = {}) {
  if (!(notStarted + inProgress + unread + done > 0)) return [];
  return [
    ['not_started', `Not started (${notStarted})`],
    ['in_progress', `In progress (${inProgress})`],
    ['unread', `Unread (${unread})`],
    ['done', `Done (${done})`],
  ];
}
export const effectiveTaskFilter = (current, _tabs = []) => TASK_FILTER_IDS.includes(current) ? current : 'unread';
export const taskFilterEmptyText = filter => ({
  not_started: 'No dependent tasks waiting to start.',
  in_progress: 'No tasks in progress.',
  unread: 'No unread tasks.',
  done: 'No completed tasks yet.',
}[filter] || 'No unread tasks.');
export function loadSavedTaskFilter(scopeKey, fallbackMap = null) {
  try {
    const ls = globalThis.localStorage;
    if (ls?.getItem) {
      const raw = ls.getItem(TASK_FILTER_SCOPE_KEY);
      if (raw) {
        const map = JSON.parse(raw), val = map && scopeKey ? map[scopeKey] : '';
        if (TASK_FILTER_IDS.includes(val)) return val;
      }
      return 'unread';
    }
  } catch {}
  const mem = scopeKey && fallbackMap ? fallbackMap.get(scopeKey) : '';
  return TASK_FILTER_IDS.includes(mem) ? mem : 'unread';
}
export function saveTaskFilter(scopeKey, filter, fallbackMap = null) {
  if (!scopeKey || !TASK_FILTER_IDS.includes(filter)) return;
  if (fallbackMap) fallbackMap.set(scopeKey, filter);
  try {
    const ls = globalThis.localStorage;
    if (!ls?.setItem) return;
    const raw = ls.getItem?.(TASK_FILTER_SCOPE_KEY);
    const map = raw ? (JSON.parse(raw) || {}) : {};
    map[scopeKey] = filter;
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
export function buildUnreadTaskQueue(tasks = [], projects = [], { preferredProjectSlug = '', preferredAgentKey = '' } = {}) {
  const prefP = canonicalProjectSlug(preferredProjectSlug, projects), prefA = String(preferredAgentKey || '').trim();
  const unread = (tasks || []).filter(t => isUnreadQueueTask(t, projects));
  const pri = unread.filter(t => (prefA && sessionGroupKey(t) === prefA) || (isNamedProject(prefP) && canonicalProjectSlug(t.project, projects) === prefP));
  const priIds = new Set(pri.map(t => Number(t.id)));
  return [...pri.sort(byUnreadRecency), ...unread.filter(t => !priIds.has(Number(t.id))).sort(byUnreadRecency)].map(t => Number(t.id)).filter(n => n > 0);
}
export function createUnreadReviewSession() {
  let active = false, queue = [], currentTaskId = 0, originSlug = '';
  const findStep = (from, delta, byId) => {
    for (let i = from === -1 ? (delta > 0 ? 0 : -1) : from + delta; i >= 0 && i < queue.length; i += delta) if (byId.get(queue[i]) && byId.get(queue[i]).status !== 'dropped') return i;
    return -1;
  };
  const merge = (tasks = [], projects = []) => {
    if (!active) return;
    const seen = new Set(queue);
    for (const t of (tasks || []).filter(x => isUnreadQueueTask(x, projects) && !seen.has(Number(x.id))).sort(byUnreadRecency)) if (Number(t.id) > 0) { seen.add(Number(t.id)); queue.push(Number(t.id)); }
  };
  const pName = (t, projs) => { if (!t) return ''; const sl = canonicalProjectSlug(t.project, projs); return projectDisplayLabel(sl, (projs || []).find(p => String(p?.slug || '').toLowerCase() === sl.toLowerCase())); };
  const snapshot = (tasks = [], projects = []) => {
    if (!active) return { total: 0, position: 0, queue: [], prevId: 0, nextId: 0, prevTip: 'No unread tasks', nextTip: 'No unread tasks', curProjLabel: '' };
    const byId = new Map((tasks || []).filter(Boolean).map(t => [Number(t.id), t]));
    const idx = queue.indexOf(currentTaskId), pI = findStep(idx, -1, byId), nI = findStep(idx, 1, byId), curT = byId.get(currentTaskId);
    const tip = (prev, i) => {
      const t = i >= 0 ? byId.get(queue[i]) : null;
      if (!t) return queue.length ? (prev ? 'At first unread task' : 'At last unread task') : 'No unread tasks';
      const p = pName(t, projects), ttl = cleanLabel(t.title || t.session_title || '');
      return `${prev ? 'Previous' : 'Next'} unread${p ? ` in ${p}` : ''} (${prev ? '← or ⌥←' : '→ or ⌥→'})${ttl ? ` — ${ttl}` : ''}`;
    };
    const showP = Boolean(queue.length && curT && (!isNamedProject(originSlug) || canonicalProjectSlug(curT.project, projects) !== originSlug));
    return { total: queue.length, position: idx >= 0 ? idx + 1 : 0, queue: [...queue], prevId: pI >= 0 ? queue[pI] : 0, nextId: nI >= 0 ? queue[nI] : 0, prevTip: tip(true, pI), nextTip: tip(false, nI), curProjLabel: showP ? pName(curT, projects) : '' };
  };
  return {
    isActive: () => active, snapshot, reset() { active = false; queue = []; currentTaskId = 0; originSlug = ''; },
    open(tid, tasks = [], projs = [], opts = {}) { active = true; currentTaskId = Number(tid) || 0; originSlug = canonicalProjectSlug(opts.preferredProjectSlug, projs); queue = buildUnreadTaskQueue(tasks, projs, { preferredProjectSlug: originSlug, preferredAgentKey: opts.preferredAgentKey }); return snapshot(tasks, projs); },
    focus(tid, tasks = [], projs = []) { if (!active) return this.open(tid, tasks, projs); currentTaskId = Number(tid) || 0; merge(tasks, projs); return snapshot(tasks, projs); },
    sync(tasks = [], projs = [], tid = currentTaskId) { if (!active) return null; if (Number(tid) > 0) currentTaskId = Number(tid); merge(tasks, projs); return snapshot(tasks, projs); },
    step(delta, tasks = [], projs = []) { if (!active || !delta) return 0; merge(tasks, projs); const next = findStep(queue.indexOf(currentTaskId), delta > 0 ? 1 : -1, new Map((tasks || []).filter(Boolean).map(t => [Number(t.id), t]))); return next >= 0 ? queue[next] : 0; },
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
  if (!e || e.isComposing || e.shiftKey || (e.key !== '\\' && e.code !== 'Backslash')) return false;
  if ((e.metaKey || e.ctrlKey) && !e.altKey) return true;
  return Boolean(e.altKey && !e.metaKey && !e.ctrlKey && !isEditableKeyTarget(e.target));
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
  if (t.assignee === 'owner') return { kind: 'overlay', taskId: t.id };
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
const stepChev = pts => `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="${pts}"/></svg>`;
export function renderUnreadStepperHtml(nav, esc) {
  const n = nav || { total: 0, position: 0, prevId: 0, nextId: 0, prevTip: 'No unread tasks', nextTip: 'No unread tasks', curProjLabel: '' };
  const btn = (attr, id, tip, pts) => `<button type="button" class="v5-ov-step-btn" ${attr}="1"${id > 0 ? '' : ' disabled'} aria-label="${esc(tip)}" title="${esc(tip)}">${stepChev(pts)}</button>`;
  return `<div class="v5-ov-unread-nav" role="group" aria-label="Unread task navigation">${n.curProjLabel ? `<span class="v5-ov-unread-proj" title="${esc(n.curProjLabel)}">${esc(n.curProjLabel)}</span>` : ''}${n.total > 0 ? `<span class="v5-ov-unread-pos" aria-live="polite">${n.position} / ${n.total}</span>` : ''}<div class="v5-ov-stepper">${btn('data-v5-unread-prev', n.prevId, n.prevTip, '15 18 9 12 15 6')}${btn('data-v5-unread-next', n.nextId, n.nextTip, '9 18 15 12 9 6')}</div></div>`;
}
