//! Bidirectional 1:1 subagent-to-checklist parity: spawn binding/validation, pipeline peers,
//! upward self-healing promotion, read-time `/api/state` projection, and Vitals drift detection.
use super::Hive;
use crate::args;
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const STOP: &[&str] = &["the","and","for","with","that","this","from","into","your","have","will","task","tasks","work","step","run","build","make","check","update","fix","add"];
fn toks(raw: &str) -> HashSet<String> { raw.to_ascii_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3 && !STOP.contains(w)).map(String::from).collect() }
fn done_row(r: &Value) -> bool { r["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&r["outcome"]).trim().is_empty() }

impl Hive {
    pub(crate) fn resolve_spawn_subagent_targets(&self, agent: i64, task: i64, explicit: &[i64], deps: &[i64]) -> Result<(Vec<i64>, bool), String> {
        if !explicit.is_empty() { return Ok((explicit.to_vec(), false)); }
        if agent <= 0 || self.is_subagent_task(agent, task) { return Ok((Vec::new(), false)); }
        let (mut open_u, mut work_u, mut act) = (Vec::<(i64, String)>::new(), Vec::<i64>::new(), Vec::<(i64, bool)>::new());
        for r in self.db.all("select id, title, status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=?1 and id!=?2 and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','queued','idle','working') and coalesce(progress,'')!='Paused by owner.' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by id asc", args!(agent, task)) {
            let cid = r["id"].as_i64().unwrap_or(0);
            if cid <= 0 || deps.contains(&cid) { continue; }
            let (st, clear, bound) = (s(&r["status"]), self.unresolved_deps(&self.task_deps(&r)).is_empty(), self.has_active_or_pending_subagent_for_target(cid));
            if st == "working" || clear { act.push((cid, st == "working" || bound)); }
            if st == "working" && !bound { work_u.push(cid); }
            else if matches!(st.as_str(), "open" | "queued" | "idle") && clear && !bound { open_u.push((cid, s(&r["title"]))); }
        }
        if open_u.len() >= 2 {
            let list = open_u.iter().take(6).map(|(id, tl)| format!("#{id} ({})", short(tl.trim(), 56))).collect::<Vec<_>>().join(", ");
            let more = if open_u.len() > 6 { format!(" (+{} more)", open_u.len() - 6) } else { String::new() };
            return Err(format!("spawn_subagent requires explicit `target_tasks: [<task_id>]` when {} unbound open checklist tasks exist ({list}{more}). Pass `target_tasks: [<id>]` so each subagent binds 1:1 to its checklist task and moves it atomically to `In progress`.", open_u.len()));
        }
        if act.len() == 1 { return Ok((vec![act[0].0], act[0].1)); }
        if open_u.len() == 1 && work_u.is_empty() { return Ok((vec![open_u[0].0], false)); }
        Ok((Vec::new(), false))
    }
    pub(crate) fn has_sibling_pipeline_subagent(&self, target_tid: i64, caller_sub_tid: i64) -> bool {
        if target_tid <= 0 || caller_sub_tid <= 0 { return false; }
        let (tp, cp) = (target_tid.to_string(), caller_sub_tid.to_string());
        self.db.all("select t.id, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(r.context,'') as ctx from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.id!=?2 and t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and (cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1 or instr(coalesce(json_extract(r.context,'$.target_tasks'),''),?3)>0 or t.depends_on=?2 or instr(coalesce(t.depends_on_json,''),?4)>0)", args!(target_tid, caller_sub_tid, tp, cp)).into_iter().any(|r| {
            let ctx: Value = serde_json::from_str(&s(&r["ctx"])).unwrap_or(Value::Null);
            let (bt, tts) = (ctx["backing_task_id"].as_i64().unwrap_or(0), Self::parse_depends_on(&ctx["target_tasks"]));
            bt == target_tid || tts.contains(&target_tid) || (bt == 0 && tts.is_empty() && self.task_deps(&r).contains(&caller_sub_tid))
        })
    }
    pub(crate) fn pick_best_checklist_for_subagent(sub_title: &str, sub_quote: &str, sub_req_id: i64, cands: &[Value]) -> Option<i64> {
        let st = toks(&format!("{sub_title} {sub_quote}"));
        cands.iter().filter_map(|c| {
            let cid = c["id"].as_i64().filter(|&id| id > 0)?;
            let ov = st.intersection(&toks(&format!("{} {}", s(&c["title"]), s(&c["quote"])))).count();
            Some(((ov, u8::from(sub_req_id > 0 && c["request_id"].as_i64() == Some(sub_req_id)), c["updated"].as_i64().unwrap_or(0).max(c["at"].as_i64().unwrap_or(0)), cid), cid))
        }).max_by_key(|(k, _)| *k).map(|(_, cid)| cid)
    }
    pub(crate) fn inherit_target_on_unblocked_subagents(&self, sub_tid: i64, unblocked: &[i64]) {
        let Some(ttid) = self.assigned_target_tasks(sub_tid).into_iter().next().filter(|&t| self.db.get("select status from tasks where id=?", args!(t)).is_some_and(|r| !matches!(s(&r["status"]).as_str(), "done" | "dropped"))) else { return };
        for &u in unblocked { if u > 0 && u != sub_tid && u != ttid && self.raw_assigned_target_tasks(u).is_empty() && self.db.get("select 1 from tasks where id=? and coalesce(mode,'worker')!='checklist'", args!(u)).is_some() { self.bind_subagent_target_task(u, ttid); } }
    }
    pub(crate) fn bind_subagent_target_task(&self, sub_tid: i64, target_tid: i64) -> bool {
        let Some(row) = (sub_tid > 0 && target_tid > 0 && sub_tid != target_tid).then(|| self.db.get("select t.request_id, coalesce(r.context,'') as ctx from tasks t join requests r on r.id=t.request_id where t.id=?", args!(sub_tid))).flatten() else { return false };
        let rid = row["request_id"].as_i64().unwrap_or(0); if rid <= 0 { return false; }
        let mut ctx: Value = serde_json::from_str(&s(&row["ctx"])).ok().filter(Value::is_object).unwrap_or_else(|| json!({}));
        ctx["backing_task_id"] = json!(target_tid); ctx["target_tasks"] = json!([target_tid]);
        self.db.run("update requests set context=? where id=?", args!(ctx.to_string(), rid)); true
    }
    pub(crate) fn working_db_subagents_with_parent(&self) -> Vec<(i64, i64, i64, Value)> {
        self.db.all("select t.id, coalesce(t.request_id,0) as request_id, coalesce(t.agent_id,0) as sub_aid, coalesce(t.title,'') as title, coalesce(t.quote,'') as quote, coalesce(r.context,'') as ctx, coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) as parent_tid, trim(coalesce(json_extract(r.context,'$.handoff_from'),'')) as handoff_from from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working') order by t.id asc", &[]).into_iter().filter_map(|r| {
            let (sid, said, pid, hf) = (r["id"].as_i64().unwrap_or(0), r["sub_aid"].as_i64().unwrap_or(0), r["parent_tid"].as_i64().unwrap_or(0), s(&r["handoff_from"]));
            let ctx: Value = serde_json::from_str(&s(&r["ctx"])).unwrap_or(Value::Null);
            let tgt = ctx["backing_task_id"].as_i64().filter(|&n| n > 0 && n != sid).or_else(|| Self::parse_depends_on(&ctx["target_tasks"]).into_iter().find(|&n| n > 0 && n != sid)).unwrap_or(0);
            if sid <= 0 || (pid <= 0 && hf.is_empty() && tgt <= 0) { return None; }
            let aid_of = |tid: i64| (tid > 0).then(|| self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(tid)).and_then(|x| x["aid"].as_i64())).flatten().unwrap_or(0);
            let paid = [aid_of(pid), if !hf.is_empty() { self.db.get("select id from agents where name=?", args!(hf)).and_then(|x| x["id"].as_i64()).unwrap_or(0) } else { 0 }, aid_of(tgt)].into_iter().find(|&a| a > 0).unwrap_or(0);
            (paid > 0 && (said <= 0 || paid != said)).then_some((sid, paid, tgt, r))
        }).collect()
    }
    fn ready_open_checklists(&self, aid: i64, ts: i64, req_unbound: bool) -> Vec<Value> {
        self.db.all("select id, request_id, title, quote, status, coalesce(at,0) as at, coalesce(updated,0) as updated, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','queued','idle') and coalesce(progress,'')!='Paused by owner.' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by id desc", args!(aid)).into_iter().filter(|c| { let cid = c["id"].as_i64().unwrap_or(0); cid > 0 && self.unresolved_deps(&self.task_deps(c)).is_empty() && (!req_unbound || !self.has_active_checklist_subagent(cid, ts)) }).collect()
    }
    pub(crate) fn promote_active_subagent_checklists(&self, ts: i64) -> bool {
        let active = self.working_db_subagents_with_parent();
        if active.is_empty() { return false; }
        let (w_ids, mut chg, mut by_p) = (active.iter().map(|(s, _, _, _)| *s).collect::<HashSet<i64>>(), false, HashMap::<i64, Vec<_>>::new());
        for (sid, paid, tgt, r) in active {
            if let Some(tr) = (tgt > 0).then(|| self.db.get("select status, coalesce(mode,'worker') as mode, coalesce(assignee,'agent') as assignee, coalesce(progress,'') as progress, coalesce(completed_at,0) as completed_at, coalesce(outcome,'') as outcome, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tgt))).flatten() {
                let st = s(&tr["status"]);
                if s(&tr["mode"]) == "checklist" && s(&tr["assignee"]) != "owner" && s(&tr["progress"]) != "Paused by owner." && !done_row(&tr) && matches!(st.as_str(), "open" | "queued" | "idle" | "waiting_on") && (st != "waiting_on" || self.unresolved_deps(&self.task_deps(&tr)).iter().all(|d| *d == sid || w_ids.contains(d))) {
                    self.db.run("update tasks set status='working', started_at=case when coalesce(started_at,0)=0 then ?1 else started_at end, phase_changed_at=?1, updated=?1 where id=?2 and status in ('open','queued','idle','waiting_on')", args!(ts, tgt)); chg = true;
                }
            }
            by_p.entry(paid).or_default().push((sid, tgt, r));
        }
        for (paid, subs) in by_p {
            let (act_n, mut w_cnt) = (subs.len(), self.db.get("select count(*) as n from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='working' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='')", args!(paid)).and_then(|r| r["n"].as_i64()).unwrap_or(0).max(0) as usize);
            if w_cnt >= act_n { continue; }
            let mut cands = self.ready_open_checklists(paid, ts, true);
            for (sid, tid, sr) in subs {
                if tid > 0 || w_cnt >= act_n || cands.is_empty() || (sr["parent_tid"].as_i64().unwrap_or(0) > 0 && self.db.get("select coalesce(mode,'worker') as m from tasks where id=?", args!(sr["parent_tid"].as_i64().unwrap_or(0))).is_some_and(|x| s(&x["m"]) == "checklist")) { continue; }
                let Some(ck) = Self::pick_best_checklist_for_subagent(&s(&sr["title"]), &s(&sr["quote"]), sr["request_id"].as_i64().unwrap_or(0), &cands) else { break };
                self.bind_subagent_target_task(sid, ck);
                self.db.run("update tasks set status='working', started_at=case when coalesce(started_at,0)=0 then ?1 else started_at end, phase_changed_at=?1, updated=?1 where id=?2 and status in ('open','queued','idle')", args!(ts, ck));
                cands.retain(|c| c["id"].as_i64() != Some(ck)); w_cnt += 1; chg = true;
            }
        }
        chg
    }
    pub(crate) fn project_state_subagent_parity(&self, tasks: &mut [Value]) {
        let active = self.working_db_subagents_with_parent();
        let is_ck = |t: &Value| s(&t["mode"]) == "checklist" && s(&t["assignee"]) != "owner" && t["is_subagent"] != true && t["is_session_root"] != true;
        let idx: HashMap<i64, usize> = tasks.iter().enumerate().filter_map(|(i, t)| is_ck(t).then(|| t["id"].as_i64().filter(|&n| n > 0).map(|id| (id, i))).flatten()).collect();
        if active.is_empty() || idx.is_empty() { return; }
        let can_up = |t: &Value| matches!(s(&t["status"]).as_str(), "open" | "queued" | "idle") && s(&t["progress"]) != "Paused by owner." && !done_row(t) && t["blocked_by"].as_array().is_none_or(Vec::is_empty);
        let mut by_p: HashMap<i64, Vec<(i64, Value)>> = HashMap::new();
        for (_, paid, tgt, r) in active {
            if let Some(&i) = (tgt > 0).then(|| idx.get(&tgt)).flatten() { if can_up(&tasks[i]) { tasks[i]["status"] = json!("working"); } }
            by_p.entry(paid).or_default().push((tgt, r));
        }
        for (paid, subs) in by_p {
            let (act_n, mut vis_w) = (subs.len(), tasks.iter().filter(|t| t["agent_id"].as_i64() == Some(paid) && is_ck(t) && s(&t["status"]) == "working").count());
            if vis_w >= act_n { continue; }
            let mut cands: Vec<Value> = tasks.iter().filter(|t| t["agent_id"].as_i64() == Some(paid) && is_ck(t) && can_up(t)).cloned().collect();
            for (_, sr) in subs.into_iter().filter(|(tid, _)| *tid == 0) {
                if vis_w >= act_n || cands.is_empty() { break; }
                let Some(ck) = Self::pick_best_checklist_for_subagent(&s(&sr["title"]), &s(&sr["quote"]), sr["request_id"].as_i64().unwrap_or(0), &cands) else { break };
                if let Some(&i) = idx.get(&ck) { tasks[i]["status"] = json!("working"); vis_w += 1; }
                cands.retain(|c| c["id"].as_i64() != Some(ck));
            }
        }
    }
    pub(crate) fn vitals_subagent_parity_counts(&self) -> (i64, i64, i64) {
        let (mut drift, mut excess, mut missing, mut w_map, mut act_by_p) = (HashSet::<i64>::new(), 0i64, 0i64, HashMap::<i64, i64>::new(), HashMap::<i64, i64>::new());
        for r in self.db.all("select agent_id, count(*) as n from tasks where status='working' and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and agent_id>0 and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') group by agent_id", &[]) {
            let (aid, w) = (r["agent_id"].as_i64().unwrap_or(0), r["n"].as_i64().unwrap_or(0));
            if aid <= 0 { continue; }
            w_map.insert(aid, w);
            let cap = self.checklist_working_cap(aid) as i64;
            if w > self.active_subagents_for_agent(aid).max(0) && w > cap { drift.insert(aid); excess += w - cap; }
        }
        for (_, paid, _, _) in self.working_db_subagents_with_parent() { *act_by_p.entry(paid).or_insert(0) += 1; }
        for (aid, act_n) in act_by_p {
            let w = w_map.get(&aid).copied().unwrap_or(0);
            if w < act_n { let def = (act_n - w).min(self.ready_open_checklists(aid, 0, false).len() as i64); if def > 0 { drift.insert(aid); missing += def; } }
        }
        (drift.len() as i64, excess, missing)
    }
}
