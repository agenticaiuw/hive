//! Bidirectional 1:1 subagent-to-checklist parity, dropped/replaced prerequisite reconciliation,
//! upward self-healing promotion, read-time `/api/state` projection, and Vitals drift detection.
use super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const STOP: &[&str] = &["the","and","for","with","that","this","from","into","your","have","will","task","tasks","work","step","run","build","make","check","update","fix","add"];
pub(crate) type DroppedWakeEntry = (i64, i64, i64, String, Vec<String>);
pub(crate) type DroppedWakeMap = HashMap<(i64, i64), Vec<(i64, String, Vec<String>)>>;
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

    pub(crate) fn is_dropped_prereq_needs_row(row: &Value) -> bool {
        let (wl, nl) = (s(&row["why"]).trim().to_ascii_lowercase(), s(&row["need"]).trim().to_ascii_lowercase());
        nl.contains("prerequisite was dropped without completing") || (wl.starts_with("prerequisite ") && wl.contains("was dropped"))
    }
    pub(crate) fn superseded_by_task_id(outcome: &str, progress: &str) -> Option<i64> {
        let digits_of = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<i64>().ok().filter(|&n| n > 0);
        for raw in [outcome, progress] {
            let t = raw.trim();
            if let Some(n) = t.strip_prefix("Superseded by task #").and_then(digits_of) { return Some(n); }
            if t.starts_with("Superseded by ") {
                if let Some(n) = t.split_once("hive://task/").and_then(|(_, tail)| digits_of(tail)) { return Some(n); }
            }
        }
        None
    }
    fn resolve_replacement_target(&self, tid: i64, start_id: i64) -> Option<i64> {
        let (mut cur, mut seen) = (start_id, HashSet::new());
        for _ in 0..4 {
            if cur <= 0 || cur == tid || !seen.insert(cur) { return None; }
            let r = self.db.get("select status, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress from tasks where id=?", args!(cur))?;
            if s(&r["status"]) != "dropped" { return (!self.has_dep_cycle(tid, &[cur])).then_some(cur); }
            cur = Self::superseded_by_task_id(&s(&r["outcome"]), &s(&r["progress"]))?;
        }
        None
    }
    pub(crate) fn update_footprint_auto_deps(&self, tid: i64, repl: &HashMap<i64, i64>, dropped: &HashSet<i64>, ts: i64) {
        let Some(fp) = self.db.get("select id, data_json from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{tid}"))) else { return };
        let Ok(mut v) = serde_json::from_str::<Value>(&s(&fp["data_json"])) else { return };
        let Some(arr) = v["auto_deps"].as_array_mut() else { return };
        let mut next = Vec::with_capacity(arr.len());
        for d in arr.iter().filter_map(Value::as_i64) {
            if let Some(&r) = repl.get(&d) { if !next.iter().any(|y: &Value| y.as_i64() == Some(r)) { next.push(json!(r)); } }
            else if !dropped.contains(&d) && !next.iter().any(|y: &Value| y.as_i64() == Some(d)) { next.push(json!(d)); }
        }
        if *arr != next { *arr = next; self.db.run("update objects set data_json=?, updated=? where id=?", args!(v.to_string(), ts, fp["id"].clone())); }
    }
    fn is_direct_subagent_row(r: &Value) -> bool {
        (r["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&r["mode"]) == "subagent" || s(&r["agent_role"]) == "subagent") && s(&r["mode"]) != "checklist"
    }
    pub(crate) fn rewire_replaced_dependents(&self, old_id: i64, new_id: i64, ts: i64) -> usize {
        if old_id <= 0 || new_id <= 0 || old_id == new_id { return 0; }
        let rows = self.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, t.status, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as agent_role, coalesce(t.why,'') as why, coalesce(t.need,'') as need, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.id!=?1 and t.id!=?2 and t.status not in ('done','dropped') and (t.depends_on=?1 or instr(coalesce(t.depends_on_json,''),?3)>0)", args!(old_id, new_id, old_id.to_string()));
        let mut changed = 0usize;
        for r in rows {
            let (tid, deps) = (r["id"].as_i64().unwrap_or(0), self.task_deps(&r));
            if tid <= 0 || !deps.contains(&old_id) { continue; }
            let (aid, proj, st_now, eff_new) = (r["agent_id"].as_i64().unwrap_or(0), s(&r["project"]), s(&r["status"]), self.resolve_replacement_target(tid, new_id));
            let mut next_deps = Vec::with_capacity(deps.len());
            for &d in &deps {
                if let Some(m) = (if d == old_id { eff_new } else { Some(d) }).filter(|&m| m > 0 && m != tid) {
                    if !next_deps.contains(&m) { next_deps.push(m); }
                }
            }
            let (dp, dj, rem, is_sub) = (next_deps.first().copied().unwrap_or(0), if next_deps.is_empty() { String::new() } else { json!(next_deps).to_string() }, self.unresolved_deps(&next_deps), Self::is_direct_subagent_row(&r));
            if st_now == "needs" && Self::is_dropped_prereq_needs_row(&r) {
                let nst = if rem.is_empty() { if is_sub { "queued" } else { "open" } } else { "waiting_on" };
                let prog = if rem.is_empty() { "Unblocked after replaced prerequisite".into() } else { self.dep_wait_label(&rem, &proj).unwrap_or_else(|| "Waiting on prerequisite task(s)".into()) };
                self.db.run("update tasks set depends_on=?, depends_on_json=?, status=?, needs_is_error=0, needs_kind='', why=null, need=null, progress=?, updated=? where id=?", args!(dp, dj, nst, prog, ts, tid));
                ops::resolve_open_clarifications(self, tid, aid, "dropped_prereq_reconciled");
            } else if st_now == "waiting_on" && rem.is_empty() {
                self.db.run("update tasks set depends_on=?, depends_on_json=?, status=?, progress='Unblocked after replaced prerequisite', updated=? where id=?", args!(dp, dj, if is_sub { "queued" } else { "open" }, ts, tid));
            } else {
                let prog = self.dep_wait_label(&rem, &proj).unwrap_or_default();
                self.db.run("update tasks set depends_on=?, depends_on_json=?, progress=case when ?!='' and status='waiting_on' then ? else progress end, updated=? where id=?", args!(dp, dj, prog.clone(), prog, ts, tid));
            }
            let (repl_m, drop_s) = match eff_new { Some(m) => (HashMap::from([(old_id, m)]), HashSet::new()), None => (HashMap::new(), HashSet::from([old_id])) };
            self.update_footprint_auto_deps(tid, &repl_m, &drop_s, ts);
            changed += 1;
        }
        if changed > 0 { self.bump(); }
        changed
    }
    fn resolve_dropped_prereq_lead_target(&self, tid: i64, aid: i64, parent_tid: i64, proj: &str, is_sub: bool) -> Option<(i64, i64)> {
        if parent_tid > 0 {
            let paid = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=? and status!='dropped'", args!(parent_tid)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
            if paid > 0 && !self.is_retired_project_agent(paid, proj, false) { return Some((paid, parent_tid)); }
        }
        if aid > 0 {
            if self.is_retired_project_agent(aid, proj, is_sub) { return None; }
            let root = self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(aid)).and_then(|r| r["tid"].as_i64()).filter(|&n| n > 0).unwrap_or(tid);
            return Some((aid, root));
        }
        (!proj.trim().is_empty()).then(|| super::project_lead::resolve_project_lead(self, proj)).flatten().and_then(|(laid, ltid)| {
            (laid > 0 && !self.is_retired_project_agent(laid, proj, false)).then(|| {
                let root = self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(laid)).and_then(|r| r["tid"].as_i64()).filter(|&n| n > 0).unwrap_or(ltid);
                (root > 0).then_some((laid, root))
            }).flatten()
        })
    }
    pub(crate) fn reconcile_dropped_deps(self: &Arc<Self>, t: &Value, deps: &[i64], dropped: &[(i64, String, String, String, String)]) -> (Vec<i64>, String, Option<DroppedWakeEntry>) {
        let (tid, aid, proj, st_now, title, parent_tid, is_sub, ts) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), s(&t["project"]), s(&t["status"]), s(&t["title"]), t["parent_task_id"].as_i64().unwrap_or(0), Self::is_direct_subagent_row(t), now());
        let (mut replacements, mut non_superseded) = (HashMap::<i64, i64>::new(), Vec::new());
        for item in dropped {
            if let Some(new_id) = Self::superseded_by_task_id(&item.2, &item.3).and_then(|id| self.resolve_replacement_target(tid, id)) { replacements.insert(item.0, new_id); }
            else { non_superseded.push(item); }
        }
        let dep_titles: Vec<String> = non_superseded.iter().map(|(_, dt, ..)| if dt.trim().is_empty() { "prerequisite task".into() } else { short(dt.trim(), 72) }).collect();
        let cascade = !non_superseded.is_empty() && non_superseded.iter().any(|(_, _, out, prog, asgn)| {
            asgn.eq_ignore_ascii_case("owner") || { let low = format!("{out} {prog}").to_ascii_lowercase(); low.contains("archived") || low.contains("archive") || low.contains("canceled by owner") || low.contains("cancelled by owner") }
        });
        if cascade {
            let note = format!("Dropped because prerequisite ({}) was dropped/archived without completing.", dep_titles.join(", "));
            self.db.run("update tasks set status='dropped', outcome='', progress=?, needs_is_error=0, needs_kind='', why=null, need=null, updated=? where id=? and status not in ('done','dropped')", args!(short(&note, 240), ts, tid));
            ops::resolve_open_clarifications(self, tid, aid, "dropped_prereq_cascaded");
            self.log(aid, tid, 0, "scheduler_notice", &json!({"kind":"scheduler_notice","internal":true,"event":"dropped_prereq_cascaded","task_id":tid,"title":short(title.trim(), 80),"dropped":dep_titles}).to_string());
            self.bump();
            return (deps.to_vec(), "dropped".into(), None);
        }
        let dropped_set: HashSet<i64> = non_superseded.iter().map(|(id, ..)| *id).collect();
        let mut next_deps = Vec::with_capacity(deps.len());
        for &d in deps {
            let mapped = replacements.get(&d).copied().or_else(|| (!dropped_set.contains(&d)).then_some(d));
            if let Some(m) = mapped.filter(|&m| m > 0 && m != tid) { if !next_deps.contains(&m) { next_deps.push(m); } }
        }
        let (dp, dj, rem) = (next_deps.first().copied().unwrap_or(0), if next_deps.is_empty() { String::new() } else { json!(next_deps).to_string() }, self.unresolved_deps(&next_deps));
        let next_st = if rem.is_empty() { if matches!(st_now.as_str(), "waiting_on" | "needs") { if is_sub { "queued" } else { "open" } } else { st_now.as_str() } } else if st_now == "needs" { "waiting_on" } else { st_now.as_str() };
        let next_prog = if rem.is_empty() {
            if !dep_titles.is_empty() { format!("Unblocked after dropped prerequisite ({})", short(&dep_titles.join(", "), 140)) }
            else if !replacements.is_empty() { "Unblocked after replaced prerequisite".into() }
            else { "Unblocked after dropped prerequisite".into() }
        } else { self.dep_wait_label(&rem, &proj).unwrap_or_else(|| "Waiting on prerequisite task(s)".into()) };
        if st_now == "needs" {
            self.db.run("update tasks set depends_on=?, depends_on_json=?, status=?, needs_is_error=0, needs_kind='', why=null, need=null, progress=?, updated=? where id=?", args!(dp, dj, next_st, next_prog, ts, tid));
            ops::resolve_open_clarifications(self, tid, aid, "dropped_prereq_reconciled");
        } else {
            self.db.run("update tasks set depends_on=?, depends_on_json=?, status=?, progress=case when ?!='' then ? else progress end, updated=? where id=?", args!(dp, dj, next_st, next_prog.clone(), next_prog, ts, tid));
        }
        self.update_footprint_auto_deps(tid, &replacements, &dropped_set, ts);
        let mut wake = None;
        if !non_superseded.is_empty() || st_now == "needs" {
            let ev = if rem.is_empty() { "dropped_prereq_unblocked" } else { "dropped_prereq_pruned" };
            self.log(aid, tid, 0, "scheduler_notice", &json!({"kind":"scheduler_notice","internal":true,"event":ev,"task_id":tid,"title":short(title.trim(), 80),"dropped":dep_titles,"next_status":next_st}).to_string());
            if rem.is_empty() && s(&t["assignee"]) != "owner" {
                if let Some((laid, ltid)) = self.resolve_dropped_prereq_lead_target(tid, aid, parent_tid, &proj, is_sub) {
                    wake = Some((laid, ltid, tid, short(title.trim(), 64), dep_titles));
                }
            }
        }
        self.bump();
        (next_deps, next_st.to_string(), wake)
    }
    pub(crate) fn dispatch_dropped_prereq_wakes(self: &Arc<Self>, wakes: DroppedWakeMap, woken_agents: &mut HashSet<i64>) {
        let cutoff = now() - 60_000;
        for ((laid, ltid), items) in wakes {
            if laid <= 0 || ltid <= 0 || items.is_empty() || self.is_external_agent(laid) { continue; }
            let Some(lr) = self.db.get("select status, coalesce(project,'') as project from tasks where id=?", args!(ltid)) else { continue };
            if s(&lr["status"]) == "dropped" || self.is_retired_project_agent(laid, &s(&lr["project"]), false) { continue; }
            if self.db.get("select 1 from log where task_id=? and who='scheduler' and at>=? limit 1", args!(ltid, cutoff)).is_some() { continue; }
            let mut dep_names = Vec::new();
            for (_, _, dts) in &items { for d in dts { if !d.is_empty() && !dep_names.contains(d) { dep_names.push(d.clone()); } } }
            let list_s: Vec<String> = items.iter().take(4).map(|(id, tl, _)| format!("#{id} ({tl})")).collect();
            let more = if items.len() > 4 { format!(" (+{} more)", items.len() - 4) } else { String::new() };
            let ds = if dep_names.is_empty() { "dropped prerequisite".into() } else { dep_names.join(", ") };
            let _ = self.message_task(ltid, 0, &format!("Unblocked {}{more} after dropped prerequisite(s) ({ds}) — decide whether to run, delegate, or drop without involving the owner.", list_s.join(", ")), "scheduler");
            woken_agents.insert(laid);
        }
    }
    pub(crate) fn reconcile_dependents_of_dropped(self: &Arc<Self>, dropped_ids: &[i64]) {
        let dropped_set: HashSet<i64> = dropped_ids.iter().copied().filter(|&id| id > 0).collect();
        if dropped_set.is_empty() { return; }
        let rows = self.db.all("select t.id, t.agent_id, t.title, coalesce(t.project,'') as project, coalesce(t.progress,'') as progress, t.status, coalesce(t.mode,'worker') as mode, coalesce(t.assignee,'agent') as assignee, coalesce(t.why,'') as why, coalesce(t.need,'') as need, coalesce(a.role,'') as agent_role, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.status in ('open','queued','waiting_on','needs') and (coalesce(t.depends_on,0)>0 or length(trim(coalesce(t.depends_on_json,'')))>2) order by t.id", &[]);
        let mut wakes: DroppedWakeMap = HashMap::new();
        for t in rows {
            if s(&t["status"]) == "needs" && !Self::is_dropped_prereq_needs_row(&t) { continue; }
            let deps = self.task_deps(&t);
            if !deps.iter().any(|d| dropped_set.contains(d)) { continue; }
            let dropped_deps: Vec<_> = deps.iter().filter_map(|&dep| {
                let dr = self.db.get("select status, coalesce(title,'') as title, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress, coalesce(assignee,'agent') as assignee from tasks where id=?", args!(dep))?;
                (s(&dr["status"]) == "dropped").then(|| (dep, s(&dr["title"]), s(&dr["outcome"]), s(&dr["progress"]), s(&dr["assignee"])))
            }).collect();
            if !dropped_deps.is_empty() {
                let (_, _, wake) = self.reconcile_dropped_deps(&t, &deps, &dropped_deps);
                if let Some((laid, ltid, ctid, cttl, dts)) = wake { wakes.entry((laid, ltid)).or_default().push((ctid, cttl, dts)); }
            }
        }
        if !wakes.is_empty() { self.dispatch_dropped_prereq_wakes(wakes, &mut HashSet::new()); }
    }
}
