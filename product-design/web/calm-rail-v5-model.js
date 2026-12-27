// Pure model derivation for the Hive calm rail: labels, session/project grouping, project leads, and views.
// Re-exported from calm-rail-v5.js so existing imports keep working.
import { isNeedsError, isPanelTaskUnread } from './chat.js';

export const cleanLabel = s => String(s ?? '').replace(/\s*\[(?:R|M)\d+\]/g, '').replace(/\s*\([0-9a-f]{7,10}\)/g, '').replace(/\s*#\d{3,5}\b/g, '').replace(/\s*[·|¶§]\s*/g, ' — ').replace(/\s+/g, ' ').trim();
export const prettySlug = s => !s ? 'General' : String(s).replace(/[-_]+/g, ' ').replace(/\b\w/g, c => c.toUpperCase());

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
export const isSub = (t, projects = []) => isExplicitSub(t) || isSecondaryProjectSubagent(t, projects);
export const isBg = t => Boolean(t && (t.is_system_service || String(t.title || '').startsWith('Index My Life (Incremental')));
export const sessionGroupKey = t => t?.agent_role === 'external' && t?.agent_name ? `x:${t.agent_name}` : (Number(t?.agent_id) > 0 ? `a:${t.agent_id}` : `t:${t?.id || 0}`);
const taskHarness = t => {
  const n = String(t?.agent_name || '').toLowerCase();
  const hit = [['antigravity', 'Antigravity'], ['claude', 'Claude Code'], ['codex', 'Codex'], ['cursor', 'Cursor'], ['gemini', 'Gemini CLI']].find(([p]) => n.startsWith(p));
  if (t?.agent_role === 'external' || t?.mode === 'external' || (t?.agent_role !== 'worker' && n.includes(':') && hit)) return hit ? hit[1] : 'External';
  return 'Hive';
};
const taskRank = t => t.status === 'needs' ? 0 : t.status === 'working' ? 1 : t.status === 'done' ? 3 : 2;
const sortSessionTasks = list => [...(list || [])].sort((a, b) => taskRank(a) - taskRank(b) || (+(b.updated || b.at || 0) - +(a.updated || a.at || 0)) || (+b.id - +a.id));
export const isSubWorking = s => /^(working|running|active|in_?progress)$/i.test(String(s?.status || '').trim());
export const isSubError = s => /^(error|failed)$/i.test(String(s?.status || '').trim());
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

// Only truly running/queued agent work counts as Active (never waiting-for-owner `needs`, `idle`, or `waiting_on`).
export const ACTIVE_AGENT_STATUSES = new Set(['working', 'open', 'queued']);

export function deriveProjects(state) {
  const reg = state?.projects || [], map = new Map(), meta = new Map(reg.map(p => [String(p.slug || ''), p]));
  const ensure = (sl, p) => map.get(sl) || (map.set(sl, { slug: sl, label: p?.name || p?.title || prettySlug(sl), path: p?.path || '', leadAgentId: Number(p?.lead_agent_id || 0), leadTaskId: Number(p?.lead_task_id || 0), tasks: [], agentTaskCount: 0, waiting: 0, working: 0, active: 0, done: 0, latest: 0 }), map.get(sl));
  for (const p of reg) if (String(p.slug || '')) ensure(String(p.slug), p);
  for (const t of state?.tasks || []) {
    if (!t || t.status === 'dropped' || isSub(t, reg) || (isBg(t) && t.status !== 'needs')) continue;
    const sl = canonicalProjectSlug(t.project, reg), g = ensure(sl, meta.get(sl));
    g.tasks.push(t);
    if (t.assignee !== 'owner') {
      g.agentTaskCount++;
      if (t.status === 'needs') g.waiting++;
      else if (ACTIVE_AGENT_STATUSES.has(t.status)) { g.active++; if (t.status === 'working') g.working++; }
      else if (t.status === 'done') g.done++;
    }
    g.latest = Math.max(g.latest, +(t.updated || t.at || 0));
  }
  return [...map.values()].filter(p => p.tasks.length || p.slug).map(p => {
    p.tasks = sortSessionTasks(p.tasks);
    p.rep = p.tasks.find(x => x.assignee !== 'owner' && (x.status === 'needs' || x.status === 'working')) || p.tasks.find(x => x.assignee !== 'owner') || p.tasks[0] || null;
    return p;
  }).sort((a, b) => (b.waiting - a.waiting) || (b.active - a.active) || (b.latest - a.latest));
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
    const active = raw.filter(t => ACTIVE_AGENT_STATUSES.has(t.status)).length;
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
    active: sortedLead.filter(t => ACTIVE_AGENT_STATUSES.has(t.status)).length,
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
