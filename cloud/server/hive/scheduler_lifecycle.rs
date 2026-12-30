//! Scheduler task lifecycle: subagent cascade, node handoff, pause/resume/drop, finish and end_task.
use super::{list, Hive};
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

fn has_new_refs(old: &str, new: &str) -> bool {
    let refs = |text: &str| -> HashSet<String> {
        text.split_whitespace().flat_map(|t| {
            let c = t.trim_matches(|ch: char| "()[]<>\"'`,;:.!?".contains(ch));
            ["https://", "http://", "hive://", "/api/files/"].into_iter().filter_map(move |p| {
                let s = c[c.find(p)?..].trim_end_matches(|ch: char| ")]>\"'`,;:.!?".contains(ch));
                (s.len() > p.len()).then(|| s.to_ascii_lowercase())
            })
        }).collect()
    };
    let nr = refs(new);
    !nr.is_empty() && { let or = refs(old); nr.iter().any(|r| !or.contains(r)) }
}

fn token_overlap_pct(a: &str, b: &str) -> usize {
    const STOP: &[&str] = &["the","and","for","with","that","this","from","your","you","are","was","were","has","have","had","not","but","can","will","still","please","need","needs","before","after","about","into","then","than","when","what","which","where","who","how","all","any","our","now","just","only","also","more","some","task","tasks"];
    let norm = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    let (na, nb) = (norm(a), norm(b));
    if na.is_empty() || nb.is_empty() { return 0; }
    if na == nb { return 100; }
    let toks = |t: &str| -> HashSet<String> { t.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3 && !STOP.contains(w)).map(String::from).collect() };
    let (ta, tb) = (toks(&na), toks(&nb));
    let u = ta.union(&tb).count();
    if u == 0 { 0 } else { ta.intersection(&tb).count() * 100 / u }
}

fn is_same_substantive_needs(old: &Value, nw: &str, nn: &str, no: &str, nh: &str, nd: &str) -> bool {
    let (ost, ow, on, oo, oh, od) = (s(&old["status"]), s(&old["why"]), s(&old["need"]), s(&old["outcome"]), s(&old["outcome_html"]), s(&old["outcome_diff"]));
    if (!matches!(ost.as_str(), "needs" | "waiting_on") && old["reviewed_at"].as_i64().unwrap_or(0) <= 0) || (ow.trim().is_empty() && on.trim().is_empty() && oo.trim().is_empty()) { return false; }
    if (!nh.trim().is_empty() && nh.trim() != oh.trim()) || (!nd.trim().is_empty() && nd.trim() != od.trim()) { return false; }
    let (old_all, new_all, old_wn, new_wn) = (format!("{} {} {}", ow.trim(), on.trim(), oo.trim()), format!("{} {} {}", nw.trim(), nn.trim(), no.trim()), format!("{} {}", ow.trim(), on.trim()), format!("{} {}", nw.trim(), nn.trim()));
    if has_new_refs(&old_all, &new_all) || token_overlap_pct(if !old_wn.trim().is_empty() && !new_wn.trim().is_empty() { &old_wn } else { &old_all }, if !old_wn.trim().is_empty() && !new_wn.trim().is_empty() { &new_wn } else { &new_all }) < 60 { return false; }
    no.trim().is_empty() || if oo.trim().is_empty() { token_overlap_pct(&old_wn, no) >= 60 && no.trim().len() <= old_wn.trim().len() + 60 } else { token_overlap_pct(&oo, no) >= 60 && no.trim().len() <= oo.trim().len().saturating_mul(2) + 80 }
}

fn is_same_substantive_done(old: &Value, no: &str, nh: &str, nd: &str) -> bool {
    let (upd, rev, oo) = (old["updated"].as_i64().unwrap_or(0), old["reviewed_at"].as_i64().unwrap_or(0), s(&old["outcome"]));
    s(&old["status"]) == "done" && upd > 0 && rev >= upd && !oo.trim().is_empty() && (nh.trim().is_empty() || nh.trim() == s(&old["outcome_html"]).trim()) && (nd.trim().is_empty() || nd.trim() == s(&old["outcome_diff"]).trim()) && !has_new_refs(&oo, no) && token_overlap_pct(&oo, no) >= 65
}

fn norm_title_tokens(raw: &str) -> HashSet<String> {
    const STOP: &[&str] = &["the","and","for","with","that","this","from","your","you","are","was","were","has","have","had","not","but","can","will","still","please","need","needs","before","after","about","into","then","than","when","what","which","where","who","how","all","any","our","now","just","only","also","more","some","task","tasks"];
    raw.to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOP.contains(w))
        .map(String::from)
        .collect()
}

pub(crate) fn titles_near_duplicate(a: &str, b: &str) -> bool {
    let (ta, tb) = (norm_title_tokens(a), norm_title_tokens(b));
    if ta.len() < 3 || tb.len() < 3 { return false; }
    let inter = ta.intersection(&tb).count();
    let union = ta.len() + tb.len() - inter;
    let min_len = ta.len().min(tb.len());
    if union == 0 || min_len == 0 { return false; }
    let jaccard = inter as f64 / union as f64;
    let overlap = inter as f64 / min_len as f64;
    (jaccard >= 0.62 && overlap >= 0.72) || overlap >= 0.88
}

impl Hive {
    /// Coalesces an incoming task into an existing active near-duplicate task in the same project
    /// (and same session/agent when set) instead of creating duplicate overlapping rows.
    pub(crate) fn coalesce_near_duplicate_active_task(&self, project: &str, agent_id: i64, assignee: &str, title: &str, quote: &str) -> Option<i64> {
        let canon_proj = super::project_lead::canonical_project_slug(self, project);
        if canon_proj.is_empty() && agent_id <= 0 { return None; }
        let rows = if agent_id > 0 {
            self.db.all(
                "select id, title, quote, coalesce(project,'') as project from tasks where status in ('open','working','needs','waiting_on') and agent_id=?1 and coalesce(assignee,'agent')=?2 and coalesce(quote,'')!='Imported session' order by id desc limit 40",
                args!(agent_id, assignee),
            )
        } else {
            self.db.all(
                "select id, title, quote, coalesce(project,'') as project from tasks where status in ('open','working','needs','waiting_on') and coalesce(assignee,'agent')=?1 and coalesce(quote,'')!='Imported session' and trim(coalesce(project,''))!='' order by id desc limit 80",
                args!(assignee),
            )
        };
        let matched = rows.into_iter().find(|r| {
            let r_proj = super::project_lead::canonical_project_slug(self, &s(&r["project"]));
            let same_proj = if canon_proj.is_empty() { r_proj.is_empty() } else { r_proj.eq_ignore_ascii_case(&canon_proj) };
            same_proj && titles_near_duplicate(&s(&r["title"]), title)
        })?;
        let existing_id = matched["id"].as_i64().filter(|&id| id > 0)?;
        let qt = quote.trim();
        if !qt.is_empty() && qt != "Imported session" {
            let dup_in_quote = s(&matched["quote"]).trim().eq_ignore_ascii_case(qt);
            let dup_in_log = self.db.get("select 1 from log where task_id=? and who='owner' and (trim(text)=? or instr(text,?)>0) limit 1", args!(existing_id, qt, qt)).is_some();
            if !dup_in_quote && !dup_in_log {
                self.log(agent_id, existing_id, 0, "owner", qt);
                self.bump();
            }
        }
        Some(existing_id)
    }

    /// Finds all non-done, non-dropped child subagent tasks belonging to `(tid, aid)` (including depth-2 children
    /// and optionally project-scoped subagents in the same named project).
    pub(crate) fn non_done_child_subagents(&self, tid: i64, aid: i64, include_project_subagents: bool) -> Vec<Value> {
        let mut session_tids: std::collections::HashSet<i64> = std::collections::HashSet::new();
        if tid > 0 { session_tids.insert(tid); }
        if aid > 0 {
            for r in self.db.all("select id from tasks where agent_id=? and status!='dropped'", args!(aid)) {
                if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { session_tids.insert(id); }
            }
        }
        let session_name = (aid > 0)
            .then(|| self.db.get("select coalesce(name,'') as name from agents where id=?", args!(aid)).map(|r| s(&r["name"])))
            .flatten()
            .unwrap_or_default();
        let proj_raw = if tid > 0 {
            self.db.get("select coalesce(project,'') as p from tasks where id=?", args!(tid)).map(|r| s(&r["p"])).unwrap_or_default()
        } else {
            String::new()
        };
        let canon_proj = if include_project_subagents {
            super::project_lead::canonical_project_slug(self, &proj_raw)
        } else {
            String::new()
        };
        let match_named_proj = include_project_subagents && super::project_lead::is_named_project(&canon_proj);
        let rows = self.db.all(
            "select t.id, t.request_id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, t.status, t.nodes, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as agent_role, coalesce(a.kind,'') as agent_kind, coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) as parent_task_id, trim(coalesce(json_extract(r.context,'$.handoff_from'),'')) as handoff_from from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.status not in ('done','dropped') and coalesce(t.assignee,'agent')!='owner' and coalesce(t.mode,'worker')!='checklist' order by t.id asc",
            &[],
        );
        let mut parent_frontier = session_tids.clone();
        let mut found_ids: std::collections::HashSet<i64> = std::collections::HashSet::new();
        let mut out: Vec<Value> = Vec::new();
        for _depth in 0..4 {
            let mut added = false;
            for r in &rows {
                let cid = r["id"].as_i64().unwrap_or(0);
                let caid = r["agent_id"].as_i64().unwrap_or(0);
                if cid <= 0 || session_tids.contains(&cid) || (aid > 0 && caid == aid) || found_ids.contains(&cid) {
                    continue;
                }
                let p_id = r["parent_task_id"].as_i64().unwrap_or(0);
                let hf = s(&r["handoff_from"]);
                let by_parent = p_id > 0 && parent_frontier.contains(&p_id);
                let by_handoff = !session_name.is_empty() && !hf.is_empty() && hf == session_name;
                let by_project = match_named_proj
                    && super::project_lead::canonical_project_slug(self, &s(&r["project"])).eq_ignore_ascii_case(&canon_proj)
                    && (p_id > 0 || s(&r["agent_role"]) == "subagent" || s(&r["mode"]) == "subagent");
                if by_parent || by_handoff || by_project {
                    found_ids.insert(cid);
                    parent_frontier.insert(cid);
                    out.push(r.clone());
                    added = true;
                }
            }
            if !added { break; }
        }
        out
    }

    /// 1-click handoff of a session between Local-First Mac and 24/7 Cloud VM (with optional auto-failover on Mac sleep).
    pub fn handoff_task_node(self: &Arc<Self>, tid: i64, target: &str, reason: &str) -> Result<Value, String> { self.handoff_task_node_inner(tid, target, reason, None) }
    pub(crate) fn handoff_task_node_auto_failover(self: &Arc<Self>, tid: i64, from_node: &str, reason: &str) -> Result<Value, String> { self.handoff_task_node_inner(tid, "vm", reason, Some(from_node)) }
    fn handoff_task_node_inner(self: &Arc<Self>, tid: i64, target: &str, reason: &str, failover_from: Option<&str>) -> Result<Value, String> {
        let tgt = target.trim().to_ascii_lowercase();
        if !matches!(tgt.as_str(), "mac" | "vm" | "auto") { return Err("Target must be `mac`, `vm`, or `auto`.".into()); }
        let t = self.db.get("select t.id, t.request_id, t.agent_id, t.status, t.nodes, t.project from tasks t where t.id=?", args!(tid)).ok_or("No such task.")?;
        let (req_id, aid, proj) = (t["request_id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), crate::hive::project_lead::canonical_project_slug(self, &s(&t["project"])));
        let (want_node, edit_dev, ts, mut restored_local_folder) = (if tgt == "mac" { "mac" } else { "vm" }, if tgt == "mac" { "mac" } else { "" }, now(), String::new());
        let apply_one = |task_id: i64, rid: i64, nodes_val: &Value, restored_out: &mut String| {
            let mut nodes = list(nodes_val);
            if !nodes.iter().any(|n| n == want_node) { nodes.push(want_node.into()); }
            if rid > 0 {
                if let Some(req_row) = self.db.get("select context from requests where id=?", args!(rid)) {
                    let mut ctx: Value = serde_json::from_str(&s(&req_row["context"])).unwrap_or_else(|_| json!({}));
                    if !ctx.is_object() { ctx = json!({}); }
                    if let Some(m) = ctx.as_object_mut() {
                        m.insert("execution_target".into(), json!(tgt));
                        m.insert("edit_on_device".into(), json!(edit_dev));
                        if failover_from.is_some() { m.insert("auto_failover".into(), json!(true)); }
                        if tgt == "vm" && failover_from.is_some_and(|d| !d.trim().is_empty()) { m.insert("failover_from".into(), json!(failover_from.unwrap().trim().to_ascii_lowercase())); } else { m.remove("failover_from"); }
                        if tgt == "mac" { let lf = s(m.get("local_folder").unwrap_or(&Value::Null)).trim().to_string(); if !lf.is_empty() { m.insert("folder".into(), json!(lf.clone())); if restored_out.is_empty() { *restored_out = lf; } } }
                    }
                    self.db.run("update requests set context=? where id=?", args!(ctx.to_string(), rid));
                }
            }
            self.db.run("update tasks set nodes=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(json!(nodes).to_string(), ts, task_id));
        };
        if aid > 0 {
            for st_row in self.db.all("select id, request_id, nodes from tasks where agent_id=? and status!='dropped'", args!(aid)) {
                let stid = st_row["id"].as_i64().unwrap_or(0);
                let srid = st_row["request_id"].as_i64().unwrap_or(0);
                if stid > 0 { apply_one(stid, srid, &st_row["nodes"], &mut restored_local_folder); }
            }
        } else {
            apply_one(tid, req_id, &t["nodes"], &mut restored_local_folder);
        }
        if !proj.is_empty() {
            if tgt == "mac" && !restored_local_folder.is_empty() {
                self.db.run("update projects set node=?, default_nodes=?, path=?, updated=? where lower(slug)=lower(?)", args!(want_node, json!([want_node]).to_string(), restored_local_folder.clone(), ts, proj));
            } else {
                self.db.run("update projects set node=?, default_nodes=?, updated=? where lower(slug)=lower(?)", args!(want_node, json!([want_node]).to_string(), ts, proj));
            }
        }
        let target_lbl = if tgt == "mac" { "Mac (Local-First)" } else { "24/7 Cloud VM" };
        let children = self.non_done_child_subagents(tid, aid, false);
        let mut subagents_moved = 0usize;
        for ch in &children {
            let ctid = ch["id"].as_i64().unwrap_or(0);
            let crid = ch["request_id"].as_i64().unwrap_or(0);
            let caid = ch["agent_id"].as_i64().unwrap_or(0);
            if ctid <= 0 { continue; }
            apply_one(ctid, crid, &ch["nodes"], &mut restored_local_folder);
            let cnote = if reason.trim().is_empty() {
                format!("Execution target cascaded to {target_lbl} with parent session.")
            } else {
                format!("Handed off to {target_lbl} with parent session ({})", reason.trim())
            };
            self.log(caid, ctid, 0, "hive", &cnote);
            subagents_moved += 1;
        }
        let base_note = if reason.trim().is_empty() {
            format!("Execution target switched to {target_lbl}.")
        } else {
            format!("Handed off to {target_lbl} ({})", reason.trim())
        };
        let note = if subagents_moved > 0 {
            format!("{base_note} ({subagents_moved} subagent(s) moved).")
        } else {
            base_note
        };
        self.log(aid, tid, 0, "hive", &note);
        self.bump();
        Ok(json!({"ok": true, "task_id": tid, "target": tgt, "subagents_moved": subagents_moved, "note": note}))
    }

    /// Record Mac sleep/wake power transitions and automatically fail over active Mac-local tasks to 24/7 Cloud VM on sleep.
    pub fn handle_node_power(self: &Arc<Self>, node_kind: &str, power_state: &str) -> Value {
        let (kind, st, ts) = (if node_kind.trim().is_empty() { "mac" } else { node_kind.trim() }, power_state.trim().to_ascii_lowercase(), now());
        self.db.run("update nodes set meta=json_set(coalesce(meta,'{}'), '$.power', ?, '$.power_at', ?) where lower(kind)=lower(?)", args!(st.clone(), ts, kind));
        let (mut handed_off, mut restored) = (Vec::new(), Vec::new());
        if st == "sleeping" || st == "offline" {
            for r in self.db.all("select t.id, r.context from tasks t join requests r on r.id=t.request_id where t.status in ('working','open','queued') and t.mode!='checklist'", &[]) {
                let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or_else(|_| json!({}));
                if ctx["auto_failover"].as_bool() != Some(false) && (s(&ctx["edit_on_device"]).eq_ignore_ascii_case(kind) || s(&ctx["execution_target"]).eq_ignore_ascii_case(kind)) {
                    let tid = r["id"].as_i64().unwrap_or(0);
                    if tid > 0 && self.handoff_task_node_auto_failover(tid, kind, &format!("{kind} went to sleep — automatic Cloud VM failover")).is_ok() { handed_off.push(tid); }
                }
            }
        } else if st == "awake" && kind.eq_ignore_ascii_case("mac") {
            restored = self.restore_mac_tasks_on_wake();
        }
        self.bump();
        json!({"ok": true, "node": kind, "state": st, "handed_off": handed_off, "restored": restored})
    }

    pub fn start_now(&self, task_id: i64) -> Result<(), String> {
        let _lock = self.assignments.lock().unwrap();
        let t = self.db.get("select status, coalesce(assignee,'agent') as assignee from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        if s(&t["assignee"]) == "owner" { return Ok(()); }
        if !matches!(s(&t["status"]).as_str(), "queued" | "waiting_on") { return Err(format!("it's {}, not waiting", s(&t["status"]))); }
        self.db.run("update tasks set agent_id=null, status='open', updated=? where id=?", args!(now(), task_id));
        self.bump();
        Ok(())
    }

    pub(super) fn halt_task_locked(self: &Arc<Self>, task_id: i64, drop_it: bool, unblock_ids: &mut Vec<i64>, dropped_ids: &mut Vec<i64>) -> Result<(), String> {
        let task = self.db.get("select status, agent_id, request_id from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        let st = s(&task["status"]);
        let aid_row = task["agent_id"].as_i64().unwrap_or(0);
        let req_row = task["request_id"].as_i64().unwrap_or(0);
        let mut aids: Vec<i64> = self.db.all("select id from agents where task_id=?", args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()).collect();
        if aid_row > 0 && !aids.contains(&aid_row) { aids.push(aid_row); }
        let has_live_agent = aids.iter().any(|&aid| {
            self.is_agent_running(aid)
                || self.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working")
                || self.db.get("select 1 from tasks where agent_id=? and id!=? and status in ('open','queued','waiting_on','working','needs') limit 1", args!(aid, task_id)).is_some()
        });
        if !drop_it && !matches!(st.as_str(), "open" | "queued" | "waiting_on" | "working" | "needs") && !has_live_agent {
            return Err(format!("task is {st}, cannot pause"));
        }
        let ts = now();
        let preserve_done = drop_it && self.preserve_subagent_outcome_before_drop(task_id, aid_row, ts, unblock_ids);
        let (sql, child_sql) = if drop_it {
            ("update tasks set status='dropped', updated=? where id=?", "select t.id from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','queued','waiting_on','working','needs','idle') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1")
        } else {
            ("update tasks set status='idle', needs_kind='', needs_is_error=0, resume_at=0, progress='Paused by owner.', updated=? where id=? and status not in ('done','dropped')", "select t.id from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','queued','waiting_on','working','needs') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1")
        };
        if !preserve_done {
            self.db.run(sql, args!(ts, task_id));
        }
        self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, task_id));
        if drop_it && !preserve_done {
            if !dropped_ids.contains(&task_id) { dropped_ids.push(task_id); }
            self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{task_id}")));
            let sib_ids: Vec<i64> = if aid_row > 0 { self.db.all("select id from tasks where id!=? and agent_id=? and status!='dropped'", args!(task_id, aid_row)) }
                else if req_row > 0 { self.db.all("select id from tasks where id!=? and request_id=? and status!='dropped'", args!(task_id, req_row)) }
                else { vec![] }.into_iter().filter_map(|r| r["id"].as_i64()).collect();
            for sid in sib_ids {
                self.db.run("update tasks set status='dropped', updated=? where id=?", args!(ts, sid));
                if !dropped_ids.contains(&sid) { dropped_ids.push(sid); }
                self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{sid}")));
                self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, sid));
                ops::resolve_open_clarifications(self, sid, aid_row, "task_dropped");
                self.close_agent_tabs(sid, "drop_sibling");
            }
            ops::resolve_open_clarifications(self, task_id, aid_row, "task_dropped");
        }
        self.close_agent_tabs(task_id, if drop_it { "drop_task" } else { "pause_task" });
        for cid in self.db.all(child_sql, args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()) { let _ = self.halt_task_locked(cid, drop_it, unblock_ids, dropped_ids); }
        for &aid in &aids {
            self.kill_running(aid);
            self.bump_runner_epoch(aid);
            self.release_all(aid);
            self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, aid));
            if !drop_it {
                self.db.run(
                    "update tasks set status='idle', progress='Paused by owner.', updated=? where agent_id=? and id!=? and status='working' and coalesce(assignee,'agent')!='owner'",
                    args!(ts, aid, task_id),
                );
                self.close_agent_tabs_for_agent(aid, "pause_task", false);
            }
        }
        if !drop_it {
            let log_aid = aids.first().copied().unwrap_or(0);
            self.log(log_aid, task_id, 0, "hive", "Paused by owner.");
        }
        self.demote_assigned_target_tasks(task_id, ts);
        self.bump();
        Ok(())
    }

    pub fn pause_task(self: &Arc<Self>, task_id: i64) -> Result<(), String> {
        let pid = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id)).and_then(|r| r["pid"].as_i64()).unwrap_or(0);
        let mut to_unblock = Vec::new();
        let res = { let _lock = self.assignments.lock().unwrap(); self.halt_task_locked(task_id, false, &mut to_unblock, &mut Vec::new()) };
        for uid in to_unblock { self.unblock_dependents(uid); }
        if res.is_ok() { let _ = crate::hive::catchup_view::unblock_dependents_released(self, task_id, Some("paused")); }
        if res.is_ok() && pid > 0 && pid != task_id { self.drain_ready_subagent_slots(pid); }
        res
    }

    pub fn resume_task(self: &Arc<Self>, task_id: i64) -> Result<(), String> {
        self.resume_task_with_retry(task_id, false).map(|_| ())
    }

    /// Resumes or retries a paused, errored, usage-limited, idle, queued, waiting, open,
    /// or orphaned-working task/subagent cleanly. Automatically clears stale error flags,
    /// fails over off exhausted provider/model buckets, and repairs missing agent rows.
    pub fn resume_task_with_retry(self: &Arc<Self>, task_id: i64, is_retry: bool) -> Result<Value, String> {
        let task = self.db.get("select status, agent_id, coalesce(mode,'worker') as mode, coalesce(request_id,0) as request_id, coalesce(project,'') as project, coalesce(title,'') as title, coalesce(quote,'') as quote, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json, coalesce(provider,'') as provider, coalesce(model,'') as model, coalesce(effort,'') as effort, coalesce(needs_is_error,0) as needs_is_error, coalesce(why,'') as why from tasks where id=?", args!(task_id)).ok_or("No such task.")?;
        let st = s(&task["status"]);
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let is_err = task["needs_is_error"].as_i64().unwrap_or(0) == 1;
        let prev_why = s(&task["why"]);
        let agent_exists = aid > 0 && self.db.get("select 1 from agents where id=?", args!(aid)).is_some();

        if st == "working" && agent_exists && self.is_agent_running(aid) && !is_err {
            return Ok(json!({"ok": true, "status": "working", "already_running": true, "switched": false}));
        }
        if st == "dropped" && !is_retry {
            return Err("This task was dismissed.".into());
        }
        if st == "done" && !is_retry && !is_err {
            return Err("Task is already done.".into());
        }
        self.reset_spin_breaker(task_id);
        if aid > 0 {
            if let Some(head_tid) = self.db.get("select task_id from agents where id=?", args!(aid)).and_then(|r| r["task_id"].as_i64()).filter(|&n| n > 0 && n != task_id) {
                self.reset_spin_breaker(head_tid);
            }
        }

        let (mut cur_p, mut cur_m, mut cur_e, mut switched, req_id_ctx) = (s(&task["provider"]), s(&task["model"]), s(&task["effort"]), false, task["request_id"].as_i64().unwrap_or(0));
        if cur_p.is_empty() { cur_p = self.engine_name().to_string(); }
        if cur_m.is_empty() && aid > 0 { cur_m = self.db.get("select coalesce(model,'') as m from agents where id=?", args!(aid)).map(|r| s(&r["m"])).unwrap_or_default(); }
        if cur_m.is_empty() && req_id_ctx > 0 { cur_m = self.db.get("select coalesce(json_extract(context,'$.model'),'') as m from requests where id=?", args!(req_id_ctx)).map(|r| s(&r["m"])).unwrap_or_default(); }
        let prev_quota_or_exp = matches!(
            super::router::classify_provider_error(&prev_why),
            super::router::ProviderErrorKind::Cooldown(_) | super::router::ProviderErrorKind::Expired
        );
        if prev_quota_or_exp || !super::router::is_model_available(self, &cur_p, &cur_m) {
            if let Some((next_p, next_m, next_e)) = super::router::pick_best_failover_target_for_task(self, task_id, &cur_p, &cur_m, &cur_e) {
                let mut cfg = json!({"provider": next_p.as_str(), "effort": next_e.as_str(), "resume": false});
                if !next_m.is_empty() { cfg["model"] = json!(next_m.as_str()); }
                if let Ok(sw) = self.update_task_config(task_id, &cfg) {
                    cur_p = s(&sw["provider"]); cur_m = s(&sw["model"]); cur_e = s(&sw["effort"]); switched = true;
                    if agent_exists { self.db.run("update agents set thread=NULL, updated=? where id=?", args!(now(), aid)); }
                    self.log(aid, task_id, 0, "hive", &format!("Auto-switched to {} ({cur_m} · {cur_e}) on resume after quota/provider error.", crate::setup::label(&cur_p)));
                }
            }
        }
        if !agent_exists && req_id_ctx > 0 {
            if let Some(rc) = self.db.get("select context from requests where id=?", args!(req_id_ctx)) {
                let ctx: Value = serde_json::from_str(&s(&rc["context"])).unwrap_or(Value::Null);
                if s(&ctx["failover_from"]).eq_ignore_ascii_case("mac") && s(&ctx["execution_target"]).eq_ignore_ascii_case("vm") && self.mac_compute_eligible().is_ok() {
                    let _ = self.handoff_task_node(task_id, "mac", "Mac is awake — restored unstarted task to Mac");
                }
            }
        }

        let (ts, mode) = (now(), s(&task["mode"]));
        if let Some(wait_res) = self.check_resume_deps_and_locks(task_id, aid, &task, ts, (&cur_p, &cur_m, &cur_e, switched)) { return Ok(wait_res); }
        if agent_exists {
            self.db.run("update tasks set status=?, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='Resuming…', completed_at=case when status='done' then 0 else completed_at end, updated=? where id=?", args!(if mode == "checklist" { "open" } else { "idle" }, ts, task_id));
            if !self.is_agent_running(aid) {
                let sql = if mode == "checklist" { "update agents set status='idle', task_id=case when coalesce(task_id,0)<=0 then ? else task_id end, updated=? where id=?" } else { "update agents set status='idle', task_id=?, updated=? where id=?" };
                self.db.run(sql, args!(task_id, ts, aid));
            }
            let prompt = if switched { format!("Resumed on {} ({cur_m} · {cur_e}) — continue right where you left off.", crate::setup::label(&cur_p)) } else { "Resume where you left off.".to_string() };
            self.message_task(task_id, 0, &prompt, "owner")?;
            self.activate_assigned_target_tasks(task_id, ts);
            let final_st = self.db.get("select status from tasks where id=?", args!(task_id)).map(|r| s(&r["status"])).unwrap_or_else(|| "working".into());
            return Ok(json!({"ok": true, "status": final_st, "provider": cur_p, "model": cur_m, "effort": cur_e, "switched": switched}));
        }

        let req_id = task["request_id"].as_i64().unwrap_or(0);
        let parent_tid = (req_id > 0).then(|| self.db.get("select cast(coalesce(json_extract(context,'$.parent_task_id'),0) as integer) as pid from requests where id=?", args!(req_id)).and_then(|r| r["pid"].as_i64())).flatten().unwrap_or(0);
        if mode != "checklist" && parent_tid > 0 {
            let ro = self.is_readonly_subagent_task(task_id);
            if self.session_subagent_pool_counts(parent_tid).running_for(ro) >= SubagentPoolCounts::cap_for(ro) {
                self.db.run(
                    "update tasks set agent_id=null, status='queued', needs_is_error=0, needs_kind='', resume_at=0, progress='Queued for available subagent slot…', why=null, need=null, completed_at=case when status='done' then 0 else completed_at end, updated=? where id=?",
                    args!(ts, task_id),
                );
                self.log(0, task_id, 0, "hive", "Resumed — queued until a subagent slot opens.");
                self.bump();
                return Ok(json!({"ok": true, "status": "queued", "provider": cur_p, "model": cur_m, "effort": cur_e, "switched": switched}));
            }
        }
        let launch_st = if mode == "checklist" { "open" } else { "queued" };
        self.db.run(
            "update tasks set agent_id=null, status=?, needs_is_error=0, needs_kind='', resume_at=0, progress='Starting…', why=null, need=null, completed_at=case when status='done' then 0 else completed_at end, updated=? where id=?",
            args!(launch_st, ts, task_id),
        );
        self.log(0, task_id, 0, "hive", "Resumed — launching agent.");
        self.bump();
        if mode == "checklist" { self.wake_project_lead_for_resumed_checklist(task_id, &s(&task["project"])); }
        else if self.is_stub() { self.start_agent(task_id); }
        else { let me = self.clone(); std::thread::spawn(move || me.start_agent(task_id)); }
        let final_st = self.db.get("select status from tasks where id=?", args!(task_id)).map(|r| s(&r["status"])).unwrap_or_else(|| "working".into());
        Ok(json!({"ok": true, "status": final_st, "provider": cur_p, "model": cur_m, "effort": cur_e, "switched": switched}))
    }

    pub fn drop_task(self: &Arc<Self>, task_id: i64) {
        let pid = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id)).and_then(|r| r["pid"].as_i64()).unwrap_or(0);
        let mut to_unblock = Vec::new();
        let mut dropped_ids = Vec::new();
        { let _lock = self.assignments.lock().unwrap(); let _ = self.halt_task_locked(task_id, true, &mut to_unblock, &mut dropped_ids); }
        for uid in to_unblock { self.unblock_dependents(uid); }
        if !dropped_ids.is_empty() { self.reconcile_dependents_of_dropped(&dropped_ids); }
        if pid > 0 && pid != task_id { self.drain_ready_subagent_slots(pid); }
    }

    pub fn unblock_dependents(self: &Arc<Self>, completed_tid: i64) -> Vec<i64> {
        crate::hive::catchup_view::unblock_dependents(self, completed_tid)
    }

    pub(super) fn advance_or_set_agent_status(&self, agent: i64, fallback_status: &str) {
        let is_ext = self.db.get("select kind, coalesce(role,'') as role from agents where id=?", args!(agent)).is_some_and(|a| s(&a["kind"]) == "claude" || s(&a["role"]) == "external");
        let sql = if is_ext { "select id from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status in ('working','open') order by case status when 'working' then 0 else 1 end, id desc limit 1" } else { "select id from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status='working' order by id desc limit 1" };
        if let Some(next_id) = self.db.get(sql, args!(agent)).and_then(|r| r["id"].as_i64()) { self.db.run("update agents set task_id=?, status='working', updated=? where id=?", args!(next_id, now(), agent)); }
        else { self.db.run("update agents set status=?, updated=? where id=?", args!(fallback_status, now(), agent)); }
    }

    pub(crate) fn is_pure_lead_agent(&self, aid: i64) -> bool {
        aid > 0 && self.db.get("select coalesce(role,'') as role, coalesce(kind,'') as kind from agents where id=?", args!(aid)).is_some_and(|a| {
            let r = s(&a["role"]);
            r.eq_ignore_ascii_case("lead") || r.eq_ignore_ascii_case("project_lead")
                || (!matches!(r.as_str(), "external" | "subagent") && s(&a["kind"]) != "claude" && self.db.get("select 1 from projects where lead_agent_id=? limit 1", args!(aid)).is_some())
        })
    }
    pub(crate) fn checklist_working_cap(&self, aid: i64) -> usize {
        if aid <= 0 { return 0; }
        let subs = self.active_subagents_for_agent(aid).max(0) as usize;
        if subs > 0 { subs } else if self.is_pure_lead_agent(aid) { 0 } else { usize::from(self.is_agent_running(aid) || self.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working")) }
    }
    pub(crate) fn live_subagent_for_target_task(&self, target_tid: i64, exclude_sub_tid: i64, match_parent: bool) -> Option<Value> {
        if target_tid <= 0 { return None; }
        self.db.all("select t.id, t.title, t.status, coalesce(t.agent_id,0) as agent_id, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(r.context,'') as ctx from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.id!=?1 and t.id!=?2 and t.status in ('open','working') and coalesce(t.mode,'worker')!='checklist' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working') and (cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1 or instr(coalesce(r.context,''), '\"target_tasks\"')>0 or (?3=1 and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1)) order by case t.status when 'working' then 0 else 1 end, t.id desc", args!(target_tid, exclude_sub_tid, i64::from(match_parent)))
            .into_iter().find(|row| (s(&row["status"]) != "open" || self.unresolved_deps(&self.task_deps(row)).is_empty()) && {
                let ctx: Value = serde_json::from_str(&s(&row["ctx"])).unwrap_or(Value::Null);
                let bt = ctx["backing_task_id"].as_i64().unwrap_or(0);
                let tts = Self::parse_depends_on(&ctx["target_tasks"]);
                let primary = if bt > 0 { Some(bt) } else { tts.first().copied() };
                match primary {
                    Some(p) => p == target_tid,
                    None => match_parent && ctx["parent_task_id"].as_i64() == Some(target_tid),
                }
            })
    }
    pub(crate) fn has_other_active_checklist_subagent(&self, task_id: i64, exclude_sub_tid: i64, ts: i64) -> bool {
        task_id > 0 && (self.has_active_task_subagent(task_id, ts) || self.live_subagent_for_target_task(task_id, exclude_sub_tid, true).is_some())
    }
    pub(crate) fn has_active_checklist_subagent(&self, task_id: i64, ts: i64) -> bool { self.has_other_active_checklist_subagent(task_id, 0, ts) }
    pub(crate) fn has_active_or_pending_subagent_for_target(&self, task_id: i64) -> bool {
        if task_id <= 0 { return false; }
        if self.live_subagent_for_target_task(task_id, 0, true).is_some() { return true; }
        let needle = task_id.to_string();
        self.db.all(
            "select t.id, coalesce(r.context,'') as ctx from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and (cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1 or cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1 or instr(coalesce(json_extract(r.context,'$.target_tasks'),''),?2)>0)",
            args!(task_id, needle),
        ).into_iter().any(|r| {
            let ctx: Value = serde_json::from_str(&s(&r["ctx"])).unwrap_or(Value::Null);
            ctx["backing_task_id"].as_i64() == Some(task_id) || ctx["parent_task_id"].as_i64() == Some(task_id) || Self::parse_depends_on(&ctx["target_tasks"]).contains(&task_id)
        })
    }
    pub(crate) fn activate_assigned_target_tasks(&self, subagent_tid: i64, ts: i64) {
        if let Some(ttid) = self.assigned_target_tasks(subagent_tid).into_iter().next() {
            self.db.run("update tasks set status='working', started_at=case when coalesce(started_at,0)=0 then ?1 else started_at end, phase_changed_at=case when status!='working' then ?1 else phase_changed_at end, updated=?1 where id=?2 and status in ('open','queued','idle','waiting_on')", args!(ts, ttid));
        }
    }
    pub(crate) fn demote_assigned_target_tasks(&self, subagent_tid: i64, ts: i64) -> Vec<i64> {
        let mut out = Vec::new();
        for ttid in self.raw_assigned_target_tasks(subagent_tid) {
            let Some(tr) = self.db.get("select status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(ttid)) else { continue };
            let tst = s(&tr["status"]);
            if matches!(tst.as_str(), "done" | "dropped") { continue; }
            let deps_clear = self.unresolved_deps(&self.task_deps(&tr)).is_empty();
            if !self.has_other_active_checklist_subagent(ttid, subagent_tid, ts) {
                if tst == "working" { self.db.run("update tasks set status=?, updated=? where id=? and status='working'", args!(if deps_clear { "open" } else { "waiting_on" }, ts, ttid)); }
                else if tst == "waiting_on" && deps_clear { self.db.run("update tasks set status='open', progress=case when lower(coalesce(progress,'')) like 'waiting%' then '' else progress end, updated=? where id=? and status='waiting_on'", args!(ts, ttid)); }
            }
            out.push(ttid);
        }
        out
    }
    pub(crate) fn has_registered_followup(&self, agent: i64, tid: i64, outcome: &str) -> bool {
        let Some(row) = self.db.get("select request_id, at, coalesce(started_at,0) as started_at from tasks where id=?", args!(tid)) else { return false; };
        let (req_id, since_at) = (row["request_id"].as_i64().unwrap_or(0), row["started_at"].as_i64().filter(|&v| v > 0).unwrap_or_else(|| row["at"].as_i64().unwrap_or(0)));
        if self.db.get("select 1 from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status!='dropped' and (t.follows_up_id=?1 or t.depends_on=?1 or instr(coalesce(t.depends_on_json,''),?2)>0 or cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1 or (t.id>?1 and ((?3>0 and t.request_id=?3) or (?4>0 and t.agent_id=?4)) and (?5=0 or t.at>=?5))) limit 1", args!(tid, tid.to_string(), req_id, agent, since_at)).is_some() { return true; }
        let (b, mut i) = (outcome.as_bytes(), 0);
        while i < b.len() {
            if b[i] == b'#' {
                let mut j = i + 1; while j < b.len() && b[j].is_ascii_digit() { j += 1; }
                if (i == 0 || !b[i - 1].is_ascii_alphanumeric()) && (j == b.len() || !b[j].is_ascii_alphanumeric()) && j > i + 1 && outcome[i + 1..j].parse::<i64>().is_ok_and(|cid| cid > 0 && cid != tid && self.db.get("select 1 from tasks where id=? and status!='dropped' limit 1", args!(cid)).is_some()) { return true; }
                i = j;
            } else { i += 1; }
        }
        false
    }

    pub(crate) fn active_subagent_owner_key(&self, task_id: i64, ts: i64) -> Option<String> {
        if task_id <= 0 { return None; }
        if let Some(sub) = self.live_subagent_for_target_task(task_id, 0, true) {
            return Some(format!("task:{}", sub["id"].as_i64().unwrap_or(0)));
        }
        for r in self.db.all("select at, text from log where task_id=? and who='subagent' order by id desc limit 32", args!(task_id)) {
            let at = r["at"].as_i64().unwrap_or(0);
            if at <= 0 || ts.saturating_sub(at) >= 120_000 { continue; }
            let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            let st = s(&v["status"]).to_ascii_lowercase();
            if !st.is_empty() && !matches!(st.as_str(), "working" | "running" | "in_progress") { continue; }
            let key = s(&v["id"]);
            if !key.is_empty() { return Some(format!("inner:{key}")); }
        }
        None
    }
    pub(crate) fn active_subagent_summary_for_session(&self, aid: i64, ts: i64, extra_ids: &[String]) -> (usize, HashSet<i64>) {
        if aid <= 0 { return (0, HashSet::new()); }
        let db_ids: HashSet<i64> = self.db.all("select t.id from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working') and (coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in (select id from tasks where agent_id=?1) or (coalesce((select name from agents where id=?1),'')!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=(select name from agents where id=?1)))", args!(aid)).into_iter().filter_map(|r| r["id"].as_i64()).filter(|&n| n > 0).collect();
        let live = self.is_agent_running(aid) || self.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working");
        let mut subs: Vec<(Vec<String>, String, String, i64)> = Vec::new();
        for r in self.db.all("select at, text from log where who='subagent' and (agent_id=?1 or task_id in (select id from tasks where agent_id=?1)) order by id desc limit 256", args!(aid)).into_iter().rev() {
            let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            let (id, cid, at, np) = (s(&v["id"]), s(&v["call_id"]), r["at"].as_i64().unwrap_or(0), s(&v["prompt"]).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(64).collect::<String>());
            let st = { let raw = s(&v["status"]); if raw.is_empty() { "working".into() } else { raw.to_ascii_lowercase() } };
            if let Some((ks, p, cur_st, cur_at)) = subs.iter_mut().find(|(ks, p, _, _)| (!id.is_empty() && ks.contains(&id)) || (!cid.is_empty() && ks.contains(&cid)) || (np.len() >= 16 && *p == np)) {
                for k in [id, cid] { if !k.is_empty() && !ks.contains(&k) { ks.push(k); } }
                if np.len() > p.len() { *p = np; } *cur_st = st; *cur_at = (*cur_at).max(at);
            } else { subs.push(([id, cid].into_iter().filter(|k| !k.is_empty()).collect(), np, st, at)); }
        }
        let mut inner: HashSet<String> = HashSet::new();
        for (ks, _, st, at) in subs {
            if !matches!(st.as_str(), "working" | "running" | "in_progress") || at <= 0 || ts.saturating_sub(at) >= 120_000 { continue; }
            if let Some(c) = ks.iter().find_map(|k| k.strip_prefix("task-").or_else(|| k.strip_prefix("task:")).and_then(|n| n.parse::<i64>().ok())) {
                if !db_ids.contains(&c) && self.db.get("select 1 from tasks t left join agents a on a.id=t.agent_id where t.id=? and t.status='working' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working')", args!(c)).is_some() { inner.insert(format!("task-{c}")); }
            } else if live { if let Some(k) = ks.into_iter().next() { inner.insert(k); } }
        }
        for tid in extra_ids {
            if tid.strip_prefix("task-").or_else(|| tid.strip_prefix("task:")).and_then(|n| n.parse::<i64>().ok()).is_some_and(|c| db_ids.contains(&c)) { continue; }
            inner.insert(tid.clone());
        }
        (db_ids.len() + inner.len(), db_ids)
    }

    pub(crate) fn session_parity_cap(&self, aid: i64, is_ext: bool, aw: bool, extra_ids: &[String]) -> (usize, bool, bool) {
        let (active_subs, db_ids) = self.active_subagent_summary_for_session(aid, now(), extra_ids);
        let (pure_lead, no_db) = (self.is_pure_lead_agent(aid), db_ids.is_empty());
        let allow_non_sub = !is_ext && !pure_lead && no_db;
        let cap = if allow_non_sub && active_subs > 0 { usize::from(aw) + active_subs } else if active_subs > 0 { active_subs } else if pure_lead { 0 } else if aw { 1 } else { 0 };
        (cap, allow_non_sub, no_db)
    }

    pub(crate) fn reconcile_subagent_task_parity(&self) -> bool {
        let ts = now();
        let promoted = self.promote_active_subagent_checklists(ts);
        let rows = self.db.all("select t.id, t.agent_id, coalesce(t.mode,'worker') as mode, coalesce(a.kind,'') as a_kind, coalesce(a.role,'') as a_role, coalesce(a.status,'') as a_status, coalesce(a.task_id,0) as a_task_id, coalesce(t.at,0) as at, coalesce(t.started_at,0) as started_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.phase_changed_at,0) as phase_changed_at, coalesce(t.updated,0) as updated, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce((select max(at) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge')), 0) as last_log_at, coalesce((select count(*) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge')), 0) as work_logs from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status='working' and coalesce(t.mode,'worker') in ('checklist','external') and coalesce(t.assignee,'agent')!='owner' and coalesce(t.agent_id,0)>0 and not (coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='') and coalesce(a.role,'')!='subagent' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=0", &[]);
        if rows.is_empty() { return promoted; }
        let mut by_agent: std::collections::HashMap<i64, Vec<(bool, Option<String>, i64, i64, Value)>> = std::collections::HashMap::new();
        for r in rows {
            let (tid, aid, la) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), r["last_log_at"].as_i64().unwrap_or(0));
            let ok = self.active_subagent_owner_key(tid, ts);
            by_agent.entry(aid).or_default().push((ok.is_some(), ok, la, la.max(r["updated"].as_i64().unwrap_or(0)).max(r["started_at"].as_i64().unwrap_or(0)), r));
        }
        let mut demoted = false;
        for (aid, mut items) in by_agent {
            let has_any_ck = items.iter().any(|(_, _, _, _, r)| s(&r["mode"]) == "checklist") || self.db.get("select 1 from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and status!='dropped' limit 1", args!(aid)).is_some();
            let (is_ext, a_tid, aw) = (items.first().is_some_and(|(_, _, _, _, r)| s(&r["a_role"]) == "external" || s(&r["a_kind"]) == "claude" || s(&r["mode"]) == "external"), items.first().and_then(|(_, _, _, _, r)| r["a_task_id"].as_i64()).unwrap_or(0), self.is_agent_running(aid) || items.first().is_some_and(|(_, _, _, _, r)| s(&r["a_status"]) == "working"));
            let (cap, allow_non_sub, no_db) = self.session_parity_cap(aid, is_ext, aw, &[]);
            if aw && a_tid > 0 && (has_any_ck || no_db) { items.retain(|(_, _, _, _, r)| !(r["id"].as_i64() == Some(a_tid) && s(&r["mode"]) == "external")); }
            items.sort_by_key(|(b, _, la, act, r)| std::cmp::Reverse((*b, *la, *act, r["id"].as_i64().unwrap_or(0))));
            let (mut kept, mut non_sub_kept, mut seen) = (0usize, 0usize, HashSet::<String>::new());
            for (_, ok, _, _, r) in items {
                let tid = r["id"].as_i64().unwrap_or(0);
                if ok.as_ref().is_some_and(|k| !seen.insert(k.clone())) || (ok.is_none() && allow_non_sub && non_sub_kept >= 1) || kept >= cap {
                    let row_deps = self.task_deps(&r);
                    if self.unresolved_deps(&row_deps).is_empty() { self.demote_working_row_to_open(&r, ts); } else { self.db.run("update tasks set status='waiting_on', updated=? where id=? and status='working'", args!(ts, tid)); }
                    demoted = true;
                } else { kept += 1; if ok.is_none() { non_sub_kept += 1; } }
            }
        }
        promoted || demoted
    }

    pub(crate) fn can_lead_yield_to_subagents(&self, agent: i64, task: i64) -> bool {
        if agent <= 0 || self.is_subagent_task(agent, task) { return false; }
        let pools = self.session_subagent_pool_counts(task);
        if self.active_subagents_for_agent(agent) <= 0 && pools.total_running() <= 0 && pools.total_queued() <= 0 { return false; }
        if self.db.get("select 1 from messages where to_agent=? and seen=0 and kind in ('owner_steer','queued_owner') limit 1", args!(agent)).is_some() { return false; }
        let ts = now();
        let has_undelegated = self.db.all(
            "select t.id, t.status, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t left join requests r on r.id=t.request_id where t.agent_id=?1 and t.mode='checklist' and t.status in ('open','working') and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?2 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?2 and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later')",
            args!(agent, ts),
        ).into_iter().any(|r| {
            let cid = r["id"].as_i64().unwrap_or(0);
            cid > 0 && self.unresolved_deps(&self.task_deps(&r)).is_empty() && !self.has_active_or_pending_subagent_for_target(cid)
        });
        !has_undelegated
    }

    pub(crate) fn yield_lead_for_subagents(self: &Arc<Self>, agent: i64, task: i64, reply: &str, outcome: &str) {
        let ts = now();
        let is_ck_or_backed = self.db.get("select coalesce(mode,'worker') as mode from tasks where id=?", args!(task)).is_some_and(|r| s(&r["mode"]) == "checklist")
            || self.live_subagent_for_target_task(task, 0, false).is_some();
        let log_tid = if is_ck_or_backed { 0 } else { task };
        if !reply.trim().is_empty() {
            let prev = self.db.get("select text from log where agent_id=? and task_id=? and who='agent' order by id desc limit 1", args!(agent, log_tid)).map(|r| s(&r["text"])).unwrap_or_default();
            if prev.trim() != reply.trim() { self.log(agent, log_tid, 0, "agent", reply.trim()); }
        }
        if is_ck_or_backed {
            self.db.run(
                "update tasks set needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null where id=? and status='working'",
                args!(task),
            );
        } else {
            let prog = if !reply.trim().is_empty() { format!("Waiting on subagents — {}", short(reply.trim(), 180)) } else { "Waiting on running subagents".into() };
            let out_s = outcome.trim();
            self.db.run(
                "update tasks set needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress=?, outcome=case when ?!='' then ? else outcome end, updated=? where id=? and status='working'",
                args!(prog, out_s, out_s, ts, task),
            );
        }
        ops::expire_takeover_approvals(self, agent);
        self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent));
        self.close_agent_tabs(task, "lead_yield_subagents");
        self.monitors.lock().unwrap().remove(&task);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
    }

    pub(crate) fn pending_unanswered_owner_message(&self, aid: i64, tid: i64) -> String {
        if aid <= 0 { return String::new(); }
        let last_reply = self.db.get("select coalesce(max(id), 0) as id from log where agent_id=? and who in ('agent','done','needs you','handoff')", args!(aid)).and_then(|r| r["id"].as_i64()).unwrap_or(0);
        let Some(row) = self.db.get("select at, text from log where agent_id=? and who='owner' and id>? order by id desc limit 1", args!(aid, last_reply)) else { return String::new(); };
        let (owner_at, owner_text) = (row["at"].as_i64().unwrap_or(0), s(&row["text"]).trim().to_string());
        if owner_text.is_empty() { return String::new(); }
        let req_id = (tid > 0).then(|| self.db.get("select coalesce(request_id,0) as rid from tasks where id=?", args!(tid)).and_then(|r| r["rid"].as_i64())).flatten().unwrap_or(0);
        let registered_task = self.db.get(
            "select 1 from tasks where id!=?1 and status!='dropped' and at>=?2 and (agent_id=?3 or (?4>0 and request_id=?4)) limit 1",
            args!(tid, owner_at, aid, req_id),
        ).is_some();
        if registered_task { return String::new(); }
        let delegated_sub = self.db.get(
            "select 1 from tasks t join requests r on r.id=t.request_id where t.id!=?1 and t.status!='dropped' and t.at>=?2 and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where id=?1 or agent_id=?3) limit 1",
            args!(tid, owner_at, aid),
        ).is_some();
        if delegated_sub { return String::new(); }
        owner_text
    }

    pub(super) fn wake_idle_lead_checklists(self: &Arc<Self>, wake_ts: i64, bp_defer: bool, woken_agents: &mut HashSet<i64>) {
        let _ = self.drain_ready_subagent_slots(0);
        for q in self.db.all("select distinct a.id, coalesce(a.task_id,0) as task_id from agents a join messages m on m.to_agent=a.id and m.seen=0 and m.kind in ('queued_event','owner_steer','queued_owner') where coalesce(a.kind,'')!='claude' and coalesce(a.role,'')!='external' and a.status in ('idle','done') and not exists (select 1 from tasks rt where rt.id=a.task_id and rt.status='idle' and coalesce(rt.progress,'') in ('Paused by owner.','Parked for later'))", &[]) {
            let (aid, rtid) = (q["id"].as_i64().unwrap_or(0), q["task_id"].as_i64().unwrap_or(0));
            if aid <= 0 || rtid <= 0 || self.is_agent_running(aid) || woken_agents.contains(&aid) { continue; }
            if self.drain_queued_messages(aid, rtid) { woken_agents.insert(aid); }
        }
        for a in self.db.all("select a.id from agents a where coalesce(a.kind,'')!='claude' and coalesce(a.role,'')!='external' and a.status in ('idle','done') and not exists (select 1 from tasks t where t.agent_id=a.id and coalesce(t.assignee,'agent')!='owner' and t.status='needs') and not exists (select 1 from tasks rt where rt.id=a.task_id and rt.status='idle' and coalesce(rt.progress,'') in ('Paused by owner.','Parked for later')) and exists (select 1 from tasks t left join requests r on r.id=t.request_id where t.agent_id=a.id and t.mode='checklist' and t.status='open' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?1 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?1 and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later'))", args!(wake_ts)) {
            let aid = a["id"].as_i64().unwrap_or(0);
            if aid <= 0 || self.is_agent_running(aid) || woken_agents.contains(&aid) { continue; }
            let is_lead = self.is_pure_lead_agent(aid) || self.active_subagents_for_agent(aid) > 0;
            if !is_lead && self.db.get("select 1 from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status='working' limit 1", args!(aid)).is_some() { continue; }
            let last_owner_msg = self.db.get("select coalesce(max(at),0) as at from log where agent_id=? and who='owner'", args!(aid)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
            let last_done_self = self.db.get("select coalesce(max(completed_at),0) as at from tasks where agent_id=? and status='done'", args!(aid)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
            let last_done_sub = self.db.get("select coalesce(max(t.completed_at),0) as at from tasks t join requests r on r.id=t.request_id where t.status='done' and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where agent_id=?)", args!(aid)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
            let agent_change_at = last_owner_msg.max(last_done_self).max(last_done_sub);
            let mut to_wake: Vec<(i64, String)> = Vec::new();
            for t in self.db.all("select t.id, t.title, coalesce(t.updated,t.at,0) as updated, coalesce(t.project,'') as project, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(r.node,'') as req_node from tasks t left join requests r on r.id=t.request_id where t.agent_id=?1 and t.mode='checklist' and t.status='open' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?2 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?2 and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later') order by t.id", args!(aid, wake_ts)) {
                let tid = t["id"].as_i64().unwrap_or(0);
                if tid <= 0 || (bp_defer && s(&t["req_node"]) != "vitals" && self.backpressure_deferred_for_project(&s(&t["project"]))) || self.has_active_or_pending_subagent_for_target(tid) { continue; }
                let deps = self.task_deps(&t);
                if !self.unresolved_deps(&deps).is_empty() { continue; }
                let dep_done_at = deps.iter().filter_map(|&d| self.db.get("select coalesce(completed_at,0) as at from tasks where id=? and status='done'", args!(d)).and_then(|r| r["at"].as_i64())).max().unwrap_or(0);
                let change_at = t["updated"].as_i64().unwrap_or(0).max(dep_done_at).max(agent_change_at);
                let tag = format!("#{tid} (");
                let last_task_wake = self.db.get("select coalesce(max(at),0) as at from log where who in ('hive-dependency','scheduler') and (task_id=?1 or (agent_id=?2 and instr(text,?3)>0))", args!(tid, aid, tag)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
                if last_task_wake > 0 && change_at <= last_task_wake { continue; }
                to_wake.push((tid, short(s(&t["title"]).trim(), 80)));
            }
            if let Some((first_tid, _)) = to_wake.first() {
                let first_tid = *first_tid;
                let list = to_wake.iter().take(5).map(|(id, tl)| format!("#{id} ({tl})")).collect::<Vec<_>>().join(", ");
                let more = if to_wake.len() > 5 { format!(" (+{} more)", to_wake.len() - 5) } else { String::new() };
                let noun = if to_wake.len() == 1 { "task is" } else { "tasks are" };
                let msg = format!("Unblocked checklist {noun} ready: {list}{more} — start or delegate now.");
                if woken_agents.insert(aid) { let _ = self.message_task(first_tid, 0, &msg, "hive-dependency"); }
            }
        }
    }

    pub(crate) fn raw_assigned_target_tasks(&self, task_id: i64) -> Vec<i64> {
        if task_id <= 0 { return Vec::new(); }
        let Some(raw_ctx) = self
            .db
            .get("select coalesce(r.context,'') as ctx from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id))
            .map(|r| s(&r["ctx"]))
        else { return Vec::new(); };
        let ctx: Value = serde_json::from_str(&raw_ctx).unwrap_or(Value::Null);
        let mut out = Self::parse_depends_on(&ctx["target_tasks"]);
        if let Some(bt) = ctx["backing_task_id"].as_i64().filter(|&n| n > 0 && !out.contains(&n)) { out.insert(0, bt); }
        out
    }
    /// Strict 1:1 target binding: returns at most one primary target task ID for a subagent.
    pub fn assigned_target_tasks(&self, task_id: i64) -> Vec<i64> {
        self.raw_assigned_target_tasks(task_id).into_iter().take(1).collect()
    }

    pub(crate) fn is_assigned_target_task(&self, subagent_task_id: i64, target_task_id: i64) -> bool {
        if subagent_task_id <= 0 || target_task_id <= 0 { return false; }
        let assigned = self.assigned_target_tasks(subagent_task_id);
        if !assigned.contains(&target_task_id) { return false; }
        let Some(parent_tid) = self.db.get(
            "select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?",
            args!(subagent_task_id),
        ).and_then(|r| r["pid"].as_i64()).filter(|&p| p > 0) else {
            return false;
        };
        let parent_row = self.db.get("select coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid from tasks where id=?", args!(parent_tid));
        let target_row = self.db.get("select coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid, coalesce(mode,'worker') as mode from tasks where id=?", args!(target_task_id));
        match (parent_row, target_row) {
            (Some(pr), Some(tr)) => {
                matches!(s(&tr["mode"]).as_str(), "checklist" | "direct" | "worker")
                    && ((pr["aid"].as_i64().unwrap_or(0) > 0 && pr["aid"] == tr["aid"])
                        || (pr["rid"].as_i64().unwrap_or(0) > 0 && pr["rid"] == tr["rid"]))
            }
            _ => false,
        }
    }

    /// Auto-recovers provider/model errors (stale/missing conversation thread, API 400 thread reset,
    /// intra/cross-provider quota failover, and transient/quota backoff auto-resume) without owner clicks.
    pub(super) fn try_recover_turn_error(self: &Arc<Self>, agent: i64, task: i64, is_goal: bool, why: &str) -> bool {
        let low_err = why.to_ascii_lowercase();
        let has_thread = self.db.get("select thread from agents where id=?", args!(agent)).is_some_and(|r| !s(&r["thread"]).is_empty());
        let missing_thread = has_thread
            && ((low_err.contains("conversation") && low_err.contains("not found"))
                || low_err.contains("thread not found")
                || low_err.contains("session not found")
                || low_err.contains("no conversation found")
                || low_err.contains("unknown thread"));
        let bad_turn_state = missing_thread
            || low_err.contains("invalid_argument")
            || low_err.contains("code 400")
            || low_err.contains("thought_signature")
            || (why.contains("ActiveTurnOutputSchemaMismatch") && has_thread);
        if bad_turn_state {
            self.db.run("update agents set thread=NULL where id=?", args!(agent));
            let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
            let cap = if is_goal { 6 } else { 2 };
            if n <= cap {
                let last_input = self.db.get(
                    "select text from log where agent_id=? and who in ('model input','owner') and at>=? order by id desc limit 1",
                    args!(agent, now() - 600_000),
                ).map(|r| s(&r["text"]).trim().to_string()).filter(|t| !t.is_empty());
                let mut retry_msg = if missing_thread {
                    "Your previous provider conversation thread expired (`conversation not found`). You are now in a fresh thread — inspect saved Hive tasks/objects/memory/files and handle the prompt below cleanly without duplicating already-saved work.".to_string()
                } else {
                    "Your previous provider turn hit an API 400 / invalid-argument or thread-schema error (often from a large parallel tool batch or context limit). You are now in a fresh thread — inspect what you already saved in Hive (`objects`/`memory`/files) and continue right where you left off in smaller batches (≤4 tool calls per turn) without duplicating saved items.".to_string()
                };
                if let Some(inp) = last_input {
                    retry_msg.push_str("\n\nPrompt to handle now:\n");
                    retry_msg.push_str(&short(&inp, 6000));
                }
                self.log(agent, task, 0, "hive", &format!("Provider rejected turn state ({}) — auto-recovering cleanly in a fresh thread (attempt {n}/{cap}).", short(why, 120)));
                self.spawn_turn(agent, retry_msg);
                return true;
            }
        }
        let row = self.db.get("select provider, model, effort from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let cur_p = { let p = s(&row["provider"]); if p.is_empty() { self.engine_name().to_string() } else { p } };
        let cur_m = s(&row["model"]);
        let cur_e = s(&row["effort"]);
        let is_sub = self.is_subagent_task(agent, task);
        let err_kind = super::router::record_model_failure(self, &cur_p, &cur_m, why);
        let is_quota = matches!(err_kind, super::router::ProviderErrorKind::Cooldown(_));
        let is_expired = matches!(err_kind, super::router::ProviderErrorKind::Expired);
        if is_quota || is_expired {
            let recent_sw = self.db.get("select count(*) as n from log where task_id=? and who='hive' and text like 'Auto-switched%' and at>?", args!(task, now() - 900_000))
                .and_then(|r| r["n"].as_i64()).unwrap_or(0);
            let failover_target = if recent_sw < 3 {
                super::router::pick_best_failover_target_for_task(self, task, &cur_p, &cur_m, &cur_e).or_else(|| {
                    let cand = ["antigravity", "claude", "codex"];
                    super::router::pick_healthy_failover(self, &cur_p, &cand)
                        .filter(|p| self.is_stub() || crate::setup::probe_account(&self.state, p).1)
                        .or_else(|| self.quota_failover_provider(task).map(String::from).filter(|p| super::router::is_provider_available(self, p)))
                        .map(|p| (p, String::new(), cur_e.clone()))
                })
            } else { None };
            if let Some((next_prov, next_mdl, next_eff)) = failover_target {
                let cur_lbl = crate::setup::label(&cur_p);
                self.db.run("update tasks set status='queued', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, updated=? where id=? and status!='dropped'", args!(now(), task));
                let mut cfg = json!({"provider": next_prov.as_str(), "effort": next_eff, "resume": true});
                if !next_mdl.is_empty() { cfg["model"] = json!(next_mdl); }
                if let Ok(sw) = self.update_task_config(task, &cfg) {
                    let nl = crate::setup::label(&next_prov);
                    let cause = if is_expired { "expired subscription or sign-in error" } else { "quota/rate limit" };
                    let switched_lbl = if next_prov.eq_ignore_ascii_case(&cur_p) {
                        format!("Auto-switched model on {nl} from {} to {} after {cause} ({why}).", if cur_m.is_empty() { "previous model" } else { cur_m.as_str() }, s(&sw["model"]))
                    } else {
                        format!("Auto-switched provider from {cur_lbl} to {nl} ({}) after {cause} ({why}). Re-sign in or switch back anytime in Settings → AI & Harnesses.", s(&sw["model"]))
                    };
                    self.db.run("update tasks set progress=?, needs_is_error=0, needs_kind='', updated=? where id=?", args!(format!("[failover] Switched to {nl} ({}) after {cause}", s(&sw["model"])), now(), task));
                    self.log(agent, task, 0, "hive", &switched_lbl);
                    return true;
                }
            }
        }
        let is_transient = is_quota || ["502", "503", "504", "timed out", "connection reset", "unexpected eof", "stream disconnected", "overloaded", "temporarily unavailable"].iter().any(|k| low_err.contains(k));
        if (is_goal || is_sub) && is_transient {
            let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
            let max_n = if is_goal { 8 } else { 4 };
            if n <= max_n {
                let wait_secs = if is_goal { Self::backoff_retry_secs(n) } else { match n { 0 | 1 => 60, 2 => 180, 3 => 600, _ => 900 } };
                let (mins, resume_at) = (wait_secs.div_ceil(60), now() + (wait_secs as i64) * 1000);
                if !is_quota && n >= 2 { self.db.run("update agents set thread=NULL where id=?", args!(agent)); }
                let err_flag = i64::from(is_goal);
                self.db.run("update tasks set status='queued', needs_is_error=?, needs_kind='', resume_at=?, why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
                    args!(err_flag, resume_at, why, format!("Auto-resuming in {mins}m — switch provider/model anytime to retry immediately"), format!("[queued] Auto-retrying in {mins}m"), now(), task));
                self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                self.demote_assigned_target_tasks(task, now());
                let mode_lbl = if is_goal { "Goal mode" } else { "Subagent auto-recovery" };
                self.log(agent, task, 0, "hive", &format!("Provider error ({why}). {mode_lbl} retrying in {mins}m (attempt {n}/{max_n})."));
                self.schedule_quota_resume(task, wait_secs);
                return true;
            }
        }
        false
    }

    pub(crate) fn is_subagent_task(&self, agent: i64, task: i64) -> bool {
        if task > 0 {
            if let Some(row) = self.db.get(
                "select coalesce(t.mode,'') as mode, coalesce(a.role,'') as role, coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer), 0) as pid, coalesce(cast(json_extract(r.context,'$.monitor_task') as integer), 0) as mid, coalesce(json_extract(r.context,'$.handoff_from'), '') as hf from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?",
                args!(task),
            ) {
                let pid = row["pid"].as_i64().unwrap_or(0);
                let mid = row["mid"].as_i64().unwrap_or(0);
                if (pid > 0 && pid != task) || (mid > 0 && mid != task) || !s(&row["hf"]).trim().is_empty() || s(&row["mode"]) == "subagent" || s(&row["role"]) == "subagent" {
                    return true;
                }
            }
        }
        agent > 0 && self.db.get("select coalesce(role,'') as role from agents where id=?", args!(agent)).is_some_and(|r| s(&r["role"]) == "subagent")
    }

    pub(crate) fn owning_lead_task_for(&self, task: i64, agent: i64) -> Option<i64> {
        let r = self.db.get("select coalesce(t.project,'') as project, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as role, coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer),0) as pid from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?", args!(task))?;
        let pid = r["pid"].as_i64().unwrap_or(0);
        if pid > 0 && pid != task { return Some(pid); }
        let proj = s(&r["project"]);
        ((s(&r["role"]) == "subagent" || s(&r["mode"]) == "subagent" || self.is_subagent_task(agent, task)) && !proj.trim().is_empty())
            .then(|| super::project_lead::resolve_project_lead(self, &proj).map(|(_, lt)| lt).filter(|&lt| lt > 0 && lt != task)).flatten()
    }

    pub(crate) fn notify_parent_subagent_stall(self: &Arc<Self>, task: i64, agent: i64, mins: i64, title: &str) -> bool {
        let Some(lead_tid) = self.owning_lead_task_for(task, agent) else { return false; };
        let t_now = now();
        { let mut m = self.monitors.lock().unwrap(); let e = m.entry(task).or_insert((0, 0)); if e.1 >= super::MAX_STALL_CHECKS || (e.0 > 0 && t_now - e.0 < super::STALL_MS) { return true; } *e = (t_now, e.1 + 1); }
        self.log(agent, task, 0, "handoff", &format!("Stall (~{mins}m) routed directly to lead task #{lead_tid}."));
        let _ = self.message_task(lead_tid, 0, &format!("Subagent #{task} ({}) has been silent for ~{mins}m. Check progress via inspect/handoff, steer/switch model, or drop & take over.", short(title, 80)), "handoff");
        true
    }

    pub(super) fn note_stalled_worker_without_planner(&self, task: i64, agent: i64, mins: i64, title: &str, t_now: i64) {
        let emit = { let mut m = self.monitors.lock().unwrap(); let e = m.entry(task).or_insert((0, 0)); if e.1 < super::MAX_STALL_CHECKS && (e.0 == 0 || t_now - e.0 >= super::STALL_MS) { *e = (t_now, e.1 + 1); true } else { false } };
        if emit {
            self.log(agent, task, 0, "scheduler_notice", &json!({"kind":"scheduler_notice","internal":true,"event":"worker_silent","task_id":task,"title":short(title, 80),"silent_mins":mins}).to_string());
        }
    }

    pub(crate) fn try_grant_capability_deterministically(&self, agent_id: i64, task_id: i64, node: &str) -> Result<String, String> {
        let req = node.trim().to_ascii_lowercase();
        let Some(tr) = (task_id > 0 && !req.is_empty()).then(|| self.db.get("select t.nodes, coalesce(t.project,'') as project, coalesce(t.status,'') as status, coalesce((select json_extract(r.context,'$.folder') from requests r where r.id=t.request_id),'') as folder from tasks t where t.id=?", args!(task_id))).flatten() else {
            return Err("Give a valid active task and node kind.".into());
        };
        if matches!(s(&tr["status"]).as_str(), "done" | "dropped") {
            return Err(format!("Cannot grant '{req}': task #{task_id} is already {}.", s(&tr["status"])));
        }
        let ok_hive = req == "hive" && (s(&tr["project"]).eq_ignore_ascii_case("hive") || self.repo.as_deref().is_some_and(|r| crate::db::folder_matches(&s(&tr["folder"]), &r.to_string_lossy())));
        if !self.kinds().iter().any(|k| k.eq_ignore_ascii_case(&req)) || (!matches!(req.as_str(), "vm" | "browser" | "mac" | "windows" | "phone") && !ok_hive) {
            return Err(format!("Deterministic capability policy denied '{req}' for task #{task_id}."));
        }
        let online = matches!(req.as_str(), "vm" | "hive") || self.db.all("select id, seen from nodes where lower(kind)=?", args!(&req)).iter().any(super::node_online);
        if list(&tr["nodes"]).iter().any(|k| k.eq_ignore_ascii_case(&req)) {
            return Ok(format!("Capability '{req}' is already granted to task #{task_id} ({}).", if online { "and is online" } else { "but no matching device is currently online" }));
        }
        ops::grant_nodes(self, ops::Actor::orchestrator(), task_id, std::slice::from_ref(&req))?;
        self.log(agent_id, task_id, 0, "hive", &format!("Deterministically granted '{req}' capability to task #{task_id}."));
        Ok(format!("Granted '{req}' capability to task #{task_id}. {}", if online { "Your updated tools are now active." } else { "Granted, though no matching device is currently online." }))
    }

    pub(crate) fn notify_parent_subagent_paused(self: &Arc<Self>, task: i64, kind: &str, why: &str, need: &str) {
        self.demote_assigned_target_tasks(task, now());
        let Some(row) = self.db.get(
            "select t.title, coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer), 0) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?",
            args!(task),
        ) else { return; };
        let pid = row["pid"].as_i64().unwrap_or(0);
        if pid <= 0 || pid == task { return; }
        self.drain_ready_subagent_slots(pid);
        let title = short(&s(&row["title"]), 80);
        let w = short(why.trim(), 220);
        let n = short(need.trim(), 220);
        let msg = if kind == "owner" {
            format!("Subagent #{task} ({title}) is waiting for owner input: {w} | Need: {n}")
        } else {
            format!("Subagent #{task} ({title}) paused ({kind}) — {w} | Next: {n}. Handle recovery, switch provider/model, finish its scoped work, or drop it so it doesn't stay stalled.")
        };
        let _ = self.message_task(pid, 0, &msg, "handoff");
    }

    pub(super) fn escalate_stranded_idle_subagent(self: &Arc<Self>, aid: i64, tid: i64) {
        let (ts, why, need) = (now(), "Subagent remained idle after repeated recovery nudges without finishing.", "Inspect work, resume/reconfigure, complete target task(s), or drop.");
        self.db.run("update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status='idle' and coalesce(completed_at,0)=0", args!(why, need, format!("[needs] {}", short(why, 220)), ts, tid));
        self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, aid));
        self.nudges.lock().unwrap().remove(&aid);
        self.log(aid, tid, 0, "needs you", &format!("{why} Needs: {need}"));
        self.notify_parent_subagent_paused(tid, "error", why, need);
        self.bump();
    }

    fn preserve_subagent_outcome_before_drop(self: &Arc<Self>, task_id: i64, aid_row: i64, ts: i64, unblock_ids: &mut Vec<i64>) -> bool {
        let Some(row) = self.db.get("select t.title, t.status, coalesce(t.agent_id,0) as agent_id, coalesce(t.outcome,'') as outcome, coalesce(t.outcome_html,'') as outcome_html, coalesce(t.outcome_diff,'') as outcome_diff, coalesce(t.controls_json,'') as controls_json, coalesce((select status from agents where id=t.agent_id),'') as ag_status, coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=t.request_id), 0) as parent_tid from tasks t where t.id=?", args!(task_id)) else { return false; };
        let eff_aid = if aid_row > 0 { aid_row } else { row["agent_id"].as_i64().unwrap_or(0) };
        let pid = row["parent_tid"].as_i64().unwrap_or(0);
        if !(self.is_subagent_task(eff_aid, task_id) || pid > 0) { return false; }
        let (title, st, ag_done) = (s(&row["title"]), s(&row["status"]), s(&row["ag_status"]) == "done");
        let (out, out_html, out_diff, ctrl) = (s(&row["outcome"]), s(&row["outcome_html"]), s(&row["outcome_diff"]), s(&row["controls_json"]));
        let out_trim = out.trim();
        if out_trim.chars().count() < 80 && out_html.trim().is_empty() && out_diff.trim().is_empty() && !(ag_done && !out_trim.is_empty()) { return false; }
        let summary = if !out_trim.is_empty() { out_trim } else if !out_diff.trim().is_empty() { "Diff deliverable attached" } else { "Interactive deliverable attached" };
        for ttid in self.raw_assigned_target_tasks(task_id) {
            let Some(tr) = self.db.get("select status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(ttid)) else { continue };
            if matches!(s(&tr["status"]).as_str(), "done" | "dropped") { continue; }
            let deps_clear = self.unresolved_deps(&self.task_deps(&tr)).is_empty();
            let (next_st, done_at, prog) = if deps_clear { ("done", ts, format!("[done] {}", short(summary, 240))) } else { ("waiting_on", 0, "Deliverable preserved — waiting on prerequisites".into()) };
            self.db.run("update tasks set status=?, outcome=case when trim(coalesce(outcome,''))='' then ? else outcome end, outcome_html=case when trim(coalesce(outcome_html,''))='' then ? else outcome_html end, outcome_diff=case when trim(coalesce(outcome_diff,''))='' then ? else outcome_diff end, controls_json=case when trim(coalesce(controls_json,''))='' then ? else controls_json end, started_at=case when coalesce(started_at,0)=0 then ? else started_at end, completed_at=case when ?>0 and coalesce(completed_at,0)=0 then ? else completed_at end, progress=?, updated=? where id=?", args!(next_st, out_trim, out_html.trim(), out_diff.trim(), ctrl.trim(), ts, done_at, done_at, prog, ts, ttid));
            if deps_clear && !unblock_ids.contains(&ttid) { unblock_ids.push(ttid); }
        }
        if pid > 0 && pid != task_id && self.db.get("select 1 from log where task_id=? and who='handoff' and instr(text,?)>0 limit 1", args!(pid, format!("subagent #{task_id} ("))).is_none() {
            self.log(0, pid, 0, "handoff", &format!("[handoff:preserved from subagent #{task_id} ({})]: {}", short(&title, 60), short(summary, 500)));
        }
        if ag_done || st == "done" {
            self.db.run("update tasks set status='done', completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, progress=case when trim(coalesce(progress,''))='' then ? else progress end, updated=? where id=?", args!(ts, format!("[done] {}", short(summary, 240)), ts, task_id));
            if !unblock_ids.contains(&task_id) { unblock_ids.push(task_id); }
            return true;
        }
        false
    }

    pub(super) fn finish(self: &Arc<Self>, agent: i64, task: i64, e: &Value) -> bool {
        let info = self.db.get("select request_id, project, title, status, coalesce(mode,'worker') as mode, coalesce(completed_at,0) as completed_at, coalesce(title_refined,0) as title_refined, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(controls_json,'') as controls_json, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(at,0) as at, coalesce(updated,0) as updated, coalesce(reviewed_at,0) as reviewed_at, coalesce(every,0) as every, coalesce((select cast(json_extract(r.context,'$.repeat_every_mins') as integer) from requests r where r.id=tasks.request_id), 0) as repeat_mins, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let (req_id, proj, title, mode) = (info["request_id"].as_i64().unwrap_or(0), s(&info["project"]), s(&info["title"]), s(&info["mode"]));
        let is_repeating = info["every"].as_i64().unwrap_or(0) > 0 || info["repeat_mins"].as_i64().unwrap_or(0) > 0;
        let reply_txt = s(&e["reply"]);
        let turn_start = self.current_evidence(agent).turn_started_at;
        let is_session_anchor = e["manual"] != true && e["_explicit_end_task"] != true && agent > 0 && mode != "external"
            && self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(agent)).and_then(|r| r["tid"].as_i64()).unwrap_or(0) == task;
        let is_root = e["manual"] != true && agent > 0 && !matches!(mode.as_str(), "checklist" | "external");
        let closed_ck_this_turn = (is_root || is_session_anchor) && turn_start > 0 && self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='done' and (coalesce(completed_at,0)>=?3 or coalesce(updated,0)>=?3) limit 1", args!(agent, task, turn_start)).is_some();
        let delivered_in_checklist = closed_ck_this_turn || (is_root && (!s(&info["outcome"]).trim().is_empty() || !s(&info["outcome_html"]).trim().is_empty() || !s(&info["outcome_diff"]).trim().is_empty()) && self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='done' and (id>?2 or coalesce(at,0)>coalesce(?3,0)) limit 1", args!(agent, task, info["at"].as_i64().unwrap_or(0))).is_some());
        if e["done"] == true {
            let (out, out_html, mut out_diff, out_ctrl) = (s(&e["outcome"]), s(&e["outcome_html"]), s(&e["outcome_diff"]), s(&info["controls_json"]));
            let ts = now();
            if !reply_txt.trim().is_empty() {
                let dup_ck_reply = delivered_in_checklist && reply_txt.trim().chars().count() >= 80 && self.db.get(
                    "select 1 from tasks where agent_id=?1 and id!=?2 and mode='checklist' and status='done' and trim(coalesce(outcome,''))=?3 limit 1",
                    args!(agent, task, reply_txt.trim()),
                ).is_some();
                if !dup_ck_reply {
                    let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default();
                    if prev.trim() != reply_txt.trim() { self.log(agent, task, 0, "agent", reply_txt.trim()); }
                }
            }
            let is_sub = self.is_subagent_task(agent, task);
            let raw_deps = self.task_deps(&info);
            let unresolved = if e["manual"] != true && !is_sub { self.unresolved_deps(&raw_deps) } else { Vec::new() };
            if is_sub && !raw_deps.is_empty() {
                let done_deps: Vec<i64> = raw_deps.iter().copied().filter(|&d| self.db.get("select status from tasks where id=?", args!(d)).is_some_and(|r| s(&r["status"]) == "done")).collect();
                if done_deps.len() != raw_deps.len() {
                    let (dep, dep_json) = (done_deps.first().copied().unwrap_or(0), if done_deps.is_empty() { String::new() } else { json!(done_deps).to_string() });
                    self.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(dep, dep_json, task));
                }
            }
            let already_completed = s(&info["status"]) == "done" || info["completed_at"].as_i64().unwrap_or(0) > 0;
            let has_any_sib_ck = (is_session_anchor || (is_root && delivered_in_checklist))
                && self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and coalesce(mode,'worker')='checklist' and status!='dropped' limit 1", args!(agent, task)).is_some();
            let keep_open_anchor = (is_session_anchor || (is_root && delivered_in_checklist)) && !already_completed && !is_sub;
            let has_active_subs = keep_open_anchor && (self.session_subagent_counts(task).0 > 0 || !self.non_done_child_subagents(task, agent, false).is_empty());
            let defer_anchor = keep_open_anchor && (has_active_subs
                || self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued','idle','waiting_on','needs') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') limit 1", args!(agent, task)).is_some()
                || (is_session_anchor && has_any_sib_ck && (mode == "checklist" || info["title_refined"].as_i64().unwrap_or(0) == 1 || !s(&info["outcome"]).trim().is_empty()) && (closed_ck_this_turn || e["_from_mcp_end_turn"] == true)));
            if !unresolved.is_empty() || defer_anchor {
                if !unresolved.is_empty() {
                    let keep_out = is_session_anchor && !self.is_subagent_task(agent, task) && has_any_sib_ck && (closed_ck_this_turn || e["_from_mcp_end_turn"] == true);
                    let (so, sh, sd) = if keep_out { ("", "", "") } else { (out.trim(), out_html.trim(), out_diff.trim()) };
                    let wait_lbl = unresolved.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                    self.db.run("update tasks set status='waiting_on', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress='Deliverable saved — waiting on prerequisites', completed_at=0, updated=? where id=? and status!='dropped'", args!(so, so, sh, sh, sd, sd, ts, task));
                    ops::resolve_open_clarifications(self, task, agent, "waiting_on");
                    ops::expire_takeover_approvals(self, agent);
                    self.advance_or_set_agent_status(agent, "idle");
                    self.log(agent, task, 0, "progress", &format!("Deliverable saved — waiting on prerequisites ({wait_lbl})"));
                } else {
                    if mode != "checklist" { self.db.run("update tasks set status=?, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, completed_at=0, updated=? where id=? and status!='dropped'", args!(if has_active_subs { "working" } else { "idle" }, ts, task)); }
                    self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent));
                }
                self.release_all(agent);
                self.close_agent_tabs(task, if !unresolved.is_empty() { "waiting_on" } else { "finish_keep_open" });
                self.monitors.lock().unwrap().remove(&task); self.nudges.lock().unwrap().remove(&agent);
                self.rechecked.lock().unwrap().remove(&agent); self.evidence.lock().unwrap().remove(&agent);
                self.bump(); let _ = self.drain_queued_messages(agent, task);
                return true;
            }
            let (mut preserve_existing, mut engaged_or_followup) = if delivered_in_checklist {
                (true, true)
            } else if e["manual"] != true {
                self.should_preserve_existing_outcome(agent, task, &info, e, &out, &out_html, &out_diff, &out_ctrl)
            } else {
                (false, false)
            };
            if !preserve_existing && e["manual"] != true && is_same_substantive_done(&info, &out, &out_html, &out_diff) {
                preserve_existing = true;
                engaged_or_followup = true;
            }
            let eff_out = if preserve_existing { s(&info["outcome"]) } else { out.clone() };
            let (existing_updated, existing_reviewed) = (info["updated"].as_i64().unwrap_or(0), info["reviewed_at"].as_i64().unwrap_or(0));
            let already_reviewed = existing_reviewed > 0 && existing_reviewed >= existing_updated;
            if preserve_existing {
                let (old_out, old_diff) = (s(&info["outcome"]), s(&info["outcome_diff"]));
                let summary_src = if !old_out.trim().is_empty() { old_out.trim() } else if !old_diff.trim().is_empty() { "Diff attached" } else if delivered_in_checklist { "Completed in checklist task" } else { "Rich outcome attached" };
                let prog = format!("[done] {}", short(summary_src, 240));
                let new_updated = if is_repeating || existing_updated <= 0 { ts } else { existing_updated };
                let new_reviewed = if is_repeating && already_reviewed { ts } else if engaged_or_followup {
                    if s(&info["status"]) == "done" && existing_reviewed > 0 && existing_reviewed >= new_updated { existing_reviewed } else { existing_reviewed.max(new_updated).max(ts) }
                } else { existing_reviewed };
                self.db.run("update tasks set status='done', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress=?, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=?, updated=? where id=?", args!(prog, ts, new_reviewed, new_updated, task));
            } else {
                if out_diff.trim().is_empty() {
                    let folder_pb = { let f = self.task_folder(task); (!f.trim().is_empty()).then(|| std::path::PathBuf::from(f)) };
                    let repo_dir = folder_pb.as_deref().filter(|p| p.join(".git").exists()).or_else(|| self.repo.as_deref().filter(|p| p.join(".git").exists()));
                    let mut steps = self.db.all("select id, at, who, text from log where task_id=? and who in ('tool-item','tool','command','files','edit') order by id desc limit 80", args!(task));
                    steps.reverse();
                    let mut gc = std::collections::HashMap::new();
                    for sr in &mut steps { hive_protocol::compact_log_row(sr); crate::hive::catchup_view::enrich_step_edit_fields(repo_dir, sr, &mut gc); }
                    let ev = (agent > 0).then(|| self.current_evidence(agent));
                    let edited: Vec<String> = ev.as_ref().map(|v| v.edited_files.iter().cloned().collect()).unwrap_or_default();
                    let base = ev.as_ref().and_then(|v| v.base_head.clone());
                    out_diff = crate::db::outcome_diff::synthesize_task_outcome_diff(repo_dir, &out, &steps, &edited, base.as_deref());
                }
                let summary_src = if !out.trim().is_empty() { out.as_str() } else if !out_diff.trim().is_empty() { "Diff attached" } else { "Rich outcome attached" };
                let prog = format!("[done] {}", short(summary_src, 240));
                let chg = i64::from(s(&info["status"]) != "done" || s(&info["outcome"]).trim() != out.trim() || (!out_html.is_empty() && s(&info["outcome_html"]).trim() != out_html.trim()) || (!out_diff.is_empty() && s(&info["outcome_diff"]).trim() != out_diff.trim()));
                if e["manual"] == true {
                    let rep_i = i64::from(is_repeating);
                    self.db.run("update tasks set status='done', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=?, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, controls_json=case when ?!='' then ? else controls_json end, progress=?, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=case when ?=1 and coalesce(reviewed_at,0)>0 and reviewed_at>=coalesce(updated,0) then ? else max(coalesce(reviewed_at,0), case when ?=1 then ? else coalesce(nullif(updated,0), at, ?) end) end, updated=case when ?=1 then ? else coalesce(nullif(updated,0), at, ?) end where id=?", args!(out, out_html, out_html, out_diff, out_diff, out_ctrl, out_ctrl, prog, ts, rep_i, ts, rep_i, ts, ts, rep_i, ts, ts, task));
                } else {
                    let (bump_upd, next_reviewed) = (i64::from(chg == 1 || is_repeating), if chg == 1 { 0 } else if is_repeating && already_reviewed { ts } else { existing_reviewed });
                    self.db.run("update tasks set status='done', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=?, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, controls_json=case when ?!='' then ? else controls_json end, progress=?, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=?, updated=case when ?=1 then ? else updated end where id=?", args!(out, out_html, out_html, out_diff, out_diff, out_ctrl, out_ctrl, prog, ts, next_reviewed, bump_upd, ts, task));
                }
            }
            self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, task));
            ops::resolve_open_clarifications(self, task, agent, "task_done");
            self.advance_or_set_agent_status(agent, "done");
            self.release_all(agent);
            self.close_agent_tabs(task, "finish_done");
            if !delivered_in_checklist {
                self.log(agent, task, 0, "done", &eff_out);
                ops::record_project_outcome(self, &proj, task, &title, &eff_out);
                self.log(0, task, 0, "worker", &format!("Task #{task} ({}) done: {}", short(&title, 100), short(&eff_out, 240)));
            }
            self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{task}")));
            let unblocked = self.unblock_dependents(task); self.inherit_target_on_unblocked_subagents(task, &unblocked);
            for ttid in self.assigned_target_tasks(task) {
                let Some(tr) = self.db.get("select status, coalesce(completed_at,0) as completed_at, trim(coalesce(outcome,'')) as outcome, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(ttid)) else { continue };
                let tst = s(&tr["status"]);
                if tst == "done" { self.unblock_dependents(ttid); }
                else if tst != "dropped" && tr["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&tr["outcome"]).is_empty() && self.unresolved_deps(&self.task_deps(&tr)).is_empty() {
                    self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where id=?", args!(ttid));
                    self.unblock_dependents(ttid);
                }
            }
            let open_targets: Vec<String> = self.demote_assigned_target_tasks(task, ts).into_iter().map(|id| format!("#{id}")).collect();
            let parent_pid = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from requests r where r.id=?", args!(req_id)).and_then(|r| r["pid"].as_i64()).filter(|&p| p > 0 && p != task).or_else(|| is_sub.then(|| self.owning_lead_task_for(task, agent)).flatten().filter(|&p| p > 0 && p != task));
            if let Some(pid) = parent_pid {
                let handoff_out = if delivered_in_checklist && !out.trim().is_empty() { out.as_str() } else { eff_out.as_str() };
                self.drain_ready_subagent_slots(pid);
                self.notify_parent_subagent_finished(pid, task, &title, handoff_out, &open_targets);
            }
        } else if s(&e["status"]) == "parked" {
            return self.finish_parked(agent, task, e);
        } else {
            if !reply_txt.trim().is_empty() {
                let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default();
                if prev.trim() != reply_txt.trim() { self.log(agent, task, 0, "agent", reply_txt.trim()); }
            }
            if is_session_anchor && !is_repeating && s(&info["status"]) == "done" && info["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&info["outcome"]).trim().is_empty() && !self.is_subagent_task(agent, task) {
                ops::expire_takeover_approvals(self, agent);
                self.advance_or_set_agent_status(agent, "idle");
                self.close_agent_tabs(task, "finish_done_anchor");
                self.monitors.lock().unwrap().remove(&task); self.nudges.lock().unwrap().remove(&agent);
                self.rechecked.lock().unwrap().remove(&agent); self.evidence.lock().unwrap().remove(&agent);
                self.bump(); let _ = self.drain_queued_messages(agent, task);
                return true;
            }
            let unresolved = self.unresolved_deps(&self.task_deps(&info));
            if !unresolved.is_empty() {
                let wait_lbl = unresolved.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                let wait_human = self.dep_wait_label(&unresolved, &proj).unwrap_or_else(|| "Waiting on prerequisite task".into());
                let (w, no, nh, nd) = (s(&e["why"]), s(&e["outcome"]).trim().to_string(), s(&e["outcome_html"]).trim().to_string(), s(&e["outcome_diff"]).trim().to_string());
                let prog = if !w.trim().is_empty() && !w.trim().to_ascii_lowercase().starts_with("[blocked]") { format!("{wait_human} — {}", short(w.trim(), 180)) } else { wait_human };
                let was_done = s(&info["status"]) == "done" || info["completed_at"].as_i64().unwrap_or(0) > 0;
                let clear_stale = i64::from(was_done && no.is_empty());
                self.db.run("update tasks set status='waiting_on', completed_at=0, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=case when ?!='' then ? when ?=1 then '' else outcome end, outcome_html=case when ?!='' then ? when ?=1 then '' else outcome_html end, outcome_diff=case when ?!='' then ? when ?=1 then '' else outcome_diff end, reviewed_at=case when ?=1 then 0 else reviewed_at end, progress=?, updated=? where id=?", args!(no.as_str(), no.as_str(), clear_stale, nh.as_str(), nh.as_str(), clear_stale, nd.as_str(), nd.as_str(), clear_stale, i64::from(was_done), prog.clone(), now(), task));
                ops::resolve_open_clarifications(self, task, agent, "waiting_on");
                ops::expire_takeover_approvals(self, agent);
                self.advance_or_set_agent_status(agent, "idle");
                self.demote_assigned_target_tasks(task, now());
                self.close_agent_tabs(task, "waiting_on");
                self.log(agent, task, 0, "progress", &prog);
                self.log(0, task, 0, "worker", &format!("Task #{task} ({}) waiting on {wait_lbl}", short(&title, 100)));
            } else if !s(&e["why"]).trim().is_empty() && !s(&e["need"]).trim().is_empty() {
                if let Some(apr) = self.turn_decided_approval(agent, task) { self.resume_from_decided_approval(agent, task, &apr); return true; }
                let has_apr = ops::has_pending_approval(self, agent, task);
                let (why, need) = (s(&e["why"]), s(&e["need"]));
                let is_sub = self.is_subagent_task(agent, task);
                let explicit_owner = has_apr || (!is_sub && (s(&e["status"]) == "waiting_for_owner" || e["human_required"] == true || e["options"].as_array().is_some_and(|a| !a.is_empty()) || e["fields"].as_array().is_some_and(|a| !a.is_empty())));
                let raw_nk = { let r = s(&e["needs_kind"]); if r.trim().is_empty() && s(&e["status"]) == "blocked" { "blocked".into() } else { r } };
                let needs_kind = if e["is_error"] == true { "error" }
                    else if explicit_owner { "owner" }
                    else { ops::infer_needs_kind(&raw_nk, false, &why, &need, is_sub) };
                let prog = if has_apr { "Waiting for approval in floating window".into() } else { format!("[blocked] {}", short(&need, 240)) };
                let (nw, nn, no, nh, nd) = (if has_apr { "" } else { why.as_str() }, if has_apr { "" } else { need.as_str() }, s(&e["outcome"]).trim().to_string(), s(&e["outcome_html"]).trim().to_string(), s(&e["outcome_diff"]).trim().to_string());
                let no_new_rich = (nh.is_empty() || nh == s(&info["outcome_html"]).trim()) && (nd.is_empty() || nd == s(&info["outcome_diff"]).trim()) && !has_new_refs(&format!("{} {} {}", s(&info["why"]), s(&info["need"]), s(&info["outcome"])), &format!("{nw} {nn} {no}"));
                if !has_apr && (is_same_substantive_needs(&info, nw, nn, &no, &nh, &nd) || (s(&info["status"]) == "needs" && closed_ck_this_turn && no_new_rich && e["is_error"] != true && e["options"].as_array().is_none_or(|a| a.is_empty()) && e["fields"].as_array().is_none_or(|a| a.is_empty()))) {
                    self.db.run("update tasks set status='needs', completed_at=0, needs_is_error=?, needs_kind=?, resume_at=0 where id=? and status!='dropped'", args!(i64::from(e["is_error"] == true), needs_kind, task));
                } else {
                    let chg = i64::from(s(&info["status"]) != "needs" || s(&info["why"]).trim() != nw.trim() || s(&info["need"]).trim() != nn.trim() || (!no.is_empty() && s(&info["outcome"]).trim() != no.as_str()) || (!nh.is_empty() && s(&info["outcome_html"]).trim() != nh.as_str()) || (!nd.is_empty() && s(&info["outcome_diff"]).trim() != nd.as_str()));
                    self.db.run("update tasks set status='needs', completed_at=0, needs_is_error=?, needs_kind=?, resume_at=0, why=?, need=?, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress=?, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=? and status!='dropped'", args!(i64::from(e["is_error"] == true), needs_kind, nw, nn, no.as_str(), no.as_str(), nh.as_str(), nh.as_str(), nd.as_str(), nd.as_str(), prog, chg, chg, now(), task));
                    if !has_apr && !is_sub && needs_kind == "owner" { ops::save_clarification_with_fields(self, task, &why, &need, &e["options"], &e["fields"]); }
                    else if !has_apr { ops::resolve_open_clarifications(self, task, agent, if is_sub { "routed_to_parent" } else { "non_owner_pause" }); }
                    self.db.run("update tasks set view_rev=coalesce(view_rev,0)+1 where id=?", args!(task));
                }
                ops::expire_takeover_approvals(self, agent);
                self.advance_or_set_agent_status(agent, "idle");
                self.close_agent_tabs(task, "finish_needs");
                if is_sub {
                    self.notify_parent_subagent_paused(task, needs_kind, &why, &need);
                }
                if !has_apr {
                    if is_sub {
                        self.log(agent, task, 0, "handoff", &format!("Routed to lead agent ({needs_kind}): {why} | Need: {need}"));
                        self.log(0, task, 0, "worker", &format!("Subagent #{task} ({}) routed pause ({needs_kind}) to lead agent: {}", short(&title, 100), short(&need, 200)));
                    } else {
                        self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
                        self.log(0, task, 0, "worker", &format!("Task #{task} ({}) needs owner: {}", short(&title, 100), short(&need, 200)));
                    }
                }
            } else if s(&e["status"]) == "waiting_for_subagents" || (s(&e["need"]).trim().is_empty() && self.can_lead_yield_to_subagents(agent, task)) {
                self.yield_lead_for_subagents(agent, task, &reply_txt, &s(&e["outcome"]));
                let _ = self.drain_queued_messages(agent, task);
                return true;
            } else { return false; }
        }
        crate::db::outcome_diff::prune_latest_redundant_revision(&self.db, task);
        self.monitors.lock().unwrap().remove(&task);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
        let _ = self.drain_queued_messages(agent, task);
        true
    }

    pub fn end_task(self: &Arc<Self>, task: i64, e: &Value) -> Result<(), String> {
        let agent = self.db.get("select agent_id from tasks where id=?", args!(task)).and_then(|r| r["agent_id"].as_i64()).ok_or(format!("there's no task #{task} with an agent"))?;
        let norm_e = Self::normalize_end_payload(e, false)?;
        let e = &norm_e;
        let mut owned_e;
        let e = if let Some(raw_out) = e["outcome"].as_str().filter(|o| o.contains("![")) {
            let folder = self.task_folder(task);
            let uploaded = self.auto_upload_outcome_images(raw_out, &folder);
            if uploaded != raw_out {
                owned_e = e.clone();
                if let Some(m) = owned_e.as_object_mut() { m.insert("outcome".into(), json!(uploaded)); }
                &owned_e
            } else {
                e
            }
        } else {
            e
        };
        let task_row_for_bc = self.db.get("select id, title, coalesce(quote,'') as quote, coalesce(mode,'worker') as mode from tasks where id=?", args!(task)).unwrap_or_else(|| json!({}));
        if e["done"] == true {
            let mut gate_e = e.clone();
            if e["manual"] != true && (e["keep_outcome"] == true || s(&e["outcome"]).trim().is_empty()) {
                if let Some(ex) = self.db.get("select coalesce(outcome,'') as o, coalesce(outcome_html,'') as h, coalesce(outcome_diff,'') as d, coalesce(controls_json,'') as c from tasks where id=?", args!(task)) {
                    if let Some(m) = gate_e.as_object_mut() {
                        if !s(&ex["o"]).trim().is_empty() { m.insert("outcome".into(), json!(s(&ex["o"]))); }
                        if s(&e["outcome_html"]).trim().is_empty() && !s(&ex["h"]).trim().is_empty() { m.insert("outcome_html".into(), json!(s(&ex["h"]))); }
                        if s(&e["outcome_diff"]).trim().is_empty() && !s(&ex["d"]).trim().is_empty() { m.insert("outcome_diff".into(), json!(s(&ex["d"]))); }
                        if s(&e["controls_json"]).trim().is_empty() && !s(&ex["c"]).trim().is_empty() { m.insert("controls_json".into(), json!(s(&ex["c"]))); }
                    }
                }
            }
            if e["manual"] != true {
                self.precheck_bug_class_for_task_done(agent, agent, task, &task_row_for_bc, &gate_e, &s(&gate_e["outcome"]), e["keep_outcome"] == true)?;
            }
            if let Err((tag, msg)) = self.check_completion_gates(agent, task, &gate_e) { self.log(agent, task, 0, "gate", tag); return Err(msg); }
        } else if s(&e["status"]) != "parked" {
            let mut passed_deps = Self::parse_depends_on(&e["depends_on"]);
            for d in Self::parse_depends_on(&e["depends_on_json"]) { if d > 0 && !passed_deps.contains(&d) { passed_deps.push(d); } }
            if !passed_deps.is_empty() { self.update_task_depends_on_inner(task, &json!(passed_deps), true)?; }
            if e["is_error"] != true && !s(&e["need"]).trim().is_empty() {
                self.check_browser_autonomy_before_punt(agent, task, &format!("{} {}", s(&e["why"]), s(&e["need"])))?;
                let eff_deps = self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(task)).map(|r| self.task_deps(&r)).unwrap_or_default();
                if self.unresolved_deps(&eff_deps).is_empty() && !self.is_subagent_task(agent, task) && !ops::has_pending_approval(self, agent, task) && (s(&e["status"]) != "blocked" || e["options"].as_array().is_some_and(|a| !a.is_empty()) || e["fields"].as_array().is_some_and(|a| !a.is_empty())) {
                    Self::validate_waiting_for_owner_not_parked(&s(&e["why"]), &s(&e["need"]), e["options"].as_array().map(Vec::as_slice).unwrap_or(&[]), e["fields"].as_array().map(Vec::as_slice).unwrap_or(&[]))?;
                }
            }
        }
        let mut explicit_e;
        let finish_e = if e.is_object() && e["manual"] != true {
            explicit_e = e.clone();
            if let Some(m) = explicit_e.as_object_mut() { m.insert("_explicit_end_task".into(), json!(true)); }
            &explicit_e
        } else {
            e
        };
        if self.finish(agent, task, finish_e) {
            if e["done"] == true {
                if let Some(tr) = self.db.get("select id, coalesce(project,'') as project, status, coalesce(title,'') as title, coalesce(quote,'') as quote, coalesce(outcome,'') as outcome from tasks where id=?", args!(task)) {
                    crate::db::embeddings::index_task_summary(&self.db, task, &s(&tr["project"]), &s(&tr["status"]), &s(&tr["title"]), &s(&tr["quote"]), &s(&tr["outcome"]));
                }
            }
            if e["done"] == true && e["manual"] != true {
                let mut entry = json!({"kept_outcome": e["keep_outcome"] == true});
                let _ = self.apply_bug_class_on_task_done(agent, agent, task, &task_row_for_bc, e, &s(&e["outcome"]), &mut entry);
            }
            if let Some(infs) = e["influences"].as_array().filter(|x| !x.is_empty()) {
                crate::hive::catchup_view::record_influences(self, agent, task, "end_tasks", infs);
            }
            Ok(())
        } else {
            Err("Say done with outcome, or needs with why and need.".into())
        }
    }

    /// The owner worked a control in a task's live view: save the state they changed, then steer the task's agent with the exact action.
    pub fn view_action(self: &Arc<Self>, task_id: i64, action: &Value) -> Result<Value, String> {
        let state = ops::task_state(self, task_id, &action["state"])?;
        let kind = s(&action["kind"]);
        if kind == "clarify" || !s(&action["choice"]).trim().is_empty() {
            let mut res = ops::answer_clarification(self, task_id, action)?;
            res["state"] = state;
            return Ok(res);
        }
        self.message_task(task_id, 0, &ops::action_text("this task's live view", action, &state), "owner")?;
        Ok(json!({"ok": true, "state": state}))
    }

    /// A new request from the owner for the orchestrator to plan.
    pub fn owner_request(&self, node: &str, text: &str, context: &Value) -> i64 {
        let req_proj = {
            let raw = if !s(&context["project"]).trim().is_empty() { s(&context["project"]) } else { s(&context["folder"]) };
            let cp = super::project_lead::canonical_project_slug(self, &raw);
            if super::project_lead::is_named_project(&cp) && !cp.contains('/') { cp } else { String::new() }
        };
        let rid = self.db.run("insert into requests(at,node,agent,text,context,project) values(?,?,'',?,?,?)", args!(now(), node, text, context.clone(), req_proj));
        crate::db::embeddings::index_owner_request(&self.db, rid, node, &req_proj, text);
        self.log(0, 0, rid, &format!("owner via {node}"), text);
        self.bump();
        rid
    }

    /// "Tweak with Agent": open a session whose live view is the interface itself, so the owner can point at any part and say what to change.
    pub fn tweak_app(self: &Arc<Self>, slug: &str) -> Result<Value, String> {
        let app = ops::list_apps(self).into_iter().find(|a| a["slug"] == slug).ok_or("No such app.")?;
        let title = s(&app["title"]);
        let task = self.start_direct_session(&json!({
            "title": format!("Tweak {title}"),
            "prompt": format!("Customize my installed Hive app \"{title}\" (`{slug}`, served at `/app/{slug}`). Read its HTML with ui(action=\"export_addon\", slug=\"{slug}\") and save each change with ui(action=\"publish_app\", slug=\"{slug}\")."),
        }))?;
        Ok(task)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SubagentPoolCounts {
    pub running_writers: i64,
    pub running_readers: i64,
    pub queued_writers: i64,
    pub queued_readers: i64,
}

impl SubagentPoolCounts {
    pub(crate) fn running_for(self, readonly: bool) -> i64 { if readonly { self.running_readers } else { self.running_writers } }
    pub(crate) fn cap_for(readonly: bool) -> i64 { if readonly { super::scheduler::MAX_CONCURRENT_READERS } else { super::scheduler::MAX_CONCURRENT_WRITERS } }
    pub(crate) fn total_running(self) -> i64 { self.running_writers + self.running_readers }
    pub(crate) fn total_queued(self) -> i64 { self.queued_writers + self.queued_readers }
}

impl Hive {
    pub(crate) fn is_readonly_subagent_ctx(ctx: &Value, writes_empty: bool) -> bool {
        if !writes_empty { return false; }
        let mode = s(&ctx["subagent_mode"]).trim().to_ascii_lowercase();
        if matches!(mode.as_str(), "readonly" | "read_only" | "read-only") { return true; }
        if mode == "write" { return false; }
        ctx["readonly"] == true || ctx["read_only"] == true
    }

    pub(crate) fn is_readonly_subagent_task(&self, tid: i64) -> bool {
        if tid <= 0 { return false; }
        let fp_data: Value = self.db.get("select data_json from objects where kind='hive_config' and scope=? limit 1", args!(format!("task_footprint:{tid}")))
            .and_then(|r| serde_json::from_str(&s(&r["data_json"])).ok()).unwrap_or(Value::Null);
        let fp_writes_empty = fp_data["writes"].as_array().is_none_or(|a| a.is_empty());
        if !fp_writes_empty { return false; }
        if matches!(s(&fp_data["mode"]).trim().to_ascii_lowercase().as_str(), "readonly" | "read_only" | "read-only") { return true; }
        let ctx: Value = self.db.get("select r.context from tasks t join requests r on r.id=t.request_id where t.id=?", args!(tid))
            .and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(Value::Null);
        Self::is_readonly_subagent_ctx(&ctx, fp_writes_empty)
    }

    pub(crate) fn session_subagent_pool_counts(&self, parent_task_id: i64) -> SubagentPoolCounts {
        if parent_task_id <= 0 { return SubagentPoolCounts::default(); }
        let parent_aid = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(parent_task_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
        let rows = if parent_aid > 0 {
            self.db.all("select t.id, t.status, coalesce(t.agent_id,0) as agent_id, coalesce(a.status,'') as agent_status, coalesce(t.progress,'') as progress, coalesce(t.updated,t.at,0) as updated, r.context from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where id=?1 or agent_id=?2)", args!(parent_task_id, parent_aid))
        } else {
            self.db.all("select t.id, t.status, coalesce(t.agent_id,0) as agent_id, coalesce(a.status,'') as agent_status, coalesce(t.progress,'') as progress, coalesce(t.updated,t.at,0) as updated, r.context from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?", args!(parent_task_id))
        };
        let ts_now = now();
        let mut counts = SubagentPoolCounts::default();
        for r in rows {
            let (tid, st, aid, a_st) = (r["id"].as_i64().unwrap_or(0), s(&r["status"]), r["agent_id"].as_i64().unwrap_or(0), s(&r["agent_status"]));
            let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(Value::Null);
            let fp_data: Value = self.db.get("select data_json from objects where kind='hive_config' and scope=? limit 1", args!(format!("task_footprint:{tid}")))
                .and_then(|fp| serde_json::from_str(&s(&fp["data_json"])).ok()).unwrap_or(Value::Null);
            let fp_writes_empty = fp_data["writes"].as_array().is_none_or(|a| a.is_empty());
            let ro = fp_writes_empty && (matches!(s(&fp_data["mode"]).trim().to_ascii_lowercase().as_str(), "readonly" | "read_only" | "read-only") || Self::is_readonly_subagent_ctx(&ctx, true));
            let fresh_launch = !self.is_stub() && st == "open" && aid == 0 && s(&r["progress"]).trim().is_empty() && ts_now.saturating_sub(r["updated"].as_i64().unwrap_or(0)) < 10_000;
            let is_running = (st == "working" && (aid <= 0 || a_st == "working" || self.is_agent_running(aid)))
                || (st == "open" && aid > 0 && (a_st == "working" || self.is_agent_running(aid)))
                || fresh_launch;
            match (is_running, ro) {
                (true, false) => counts.running_writers += 1,
                (true, true) => counts.running_readers += 1,
                (false, false) => counts.queued_writers += 1,
                (false, true) => counts.queued_readers += 1,
            }
        }
        counts
    }

    pub(crate) fn drain_ready_subagent_slots(self: &Arc<Self>, parent_task_id: i64) -> usize {
        crate::hive::catchup_view::drain_ready_subagent_slots(self, parent_task_id)
    }

    pub(crate) fn session_subagent_counts(&self, parent_task_id: i64) -> (i64, i64) {
        let p = self.session_subagent_pool_counts(parent_task_id);
        (p.total_running(), p.total_queued())
    }
}

#[cfg(test)]
mod dedup_tests {
    use super::*;

    #[test]
    fn near_duplicate_active_tasks_coalesce_in_same_project_and_session() {
        let dir = std::env::temp_dir().join(format!("hive-dedup-4748-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, super::super::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        // 1. Overlapping titles (>=3 tokens) in same project coalesce cleanly and append new quote to log.
        let t1 = hive.try_add_task(0, &json!({"project":"hive","title":"Enforce strict subagent working parity","quote":"initial prompt"})).unwrap();
        let t2 = hive.try_add_task(0, &json!({"project":"hive","title":"Enforce strict subagent parity invariant","quote":"follow-up quote"})).unwrap();
        assert_eq!(t1, t2);
        assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and text='follow-up quote'", args!(t1)).is_some());

        // 2. Short titles (<3 meaningful tokens) or unrelated tasks do NOT coalesce.
        let s1 = hive.try_add_task(0, &json!({"project":"hive","title":"Fix UI","quote":"q1"})).unwrap();
        let s2 = hive.try_add_task(0, &json!({"project":"hive","title":"Fix UI","quote":"q2"})).unwrap();
        assert_ne!(s1, s2, "short <3 token titles must not false-positive coalesce");
        let u1 = hive.try_add_task(0, &json!({"project":"hive","title":"Optimize SQLite outcome cache performance","quote":"q3"})).unwrap();
        assert_ne!(u1, t1);

        // 3. Different project does NOT coalesce; explicit replaces bypasses dedup.
        let other_proj = hive.try_add_task(0, &json!({"project":"other","title":"Enforce strict subagent parity invariant","quote":"q4"})).unwrap();
        assert_ne!(other_proj, t1);
        let rep = hive.try_add_task(0, &json!({"project":"hive","title":"Enforce strict subagent parity invariant","quote":"q5","replaces":t1})).unwrap();
        assert_ne!(rep, t1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn external_session_with_11_working_tasks_and_4_subagents_reconciles_to_4_and_drop_task_does_not_deadlock() {
        let dir = std::env::temp_dir().join(format!("hive-ext-4787-4791-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, super::super::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let ts = now();
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:ext-11','working',?,?)", args!(ts, ts));
        let head = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Hive External Root','q','[\"mac\"]','normal','working',?,'external',?,?)", args!(aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(head, aid));
        let cks: Vec<i64> = (0..11).map(|i| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,started_at,updated) values(0,'hive',?,'q','[\"mac\"]','normal','working',?,'checklist',?,?,?)", args!(format!("Task {i}"), aid, ts, ts, ts + i))).collect();
        for i in 0..4 {
            let sr = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Sub',?,'direct')", args!(ts, json!({"parent_task_id": head, "target_tasks": [cks[i]]}).to_string()));
            let sa = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent',?,'working',?,?)", args!(format!("Sub {i}"), ts, ts));
            let st = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive',?,'q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sr, format!("Sub {i}"), sa, ts, ts));
            hive.db.run("update agents set task_id=? where id=?", args!(st, sa));
        }
        assert!(hive.reconcile_subagent_task_parity());
        assert_eq!(hive.db.get("select count(*) as n from tasks where agent_id=? and mode='checklist' and status='working'", args!(aid)).unwrap()["n"].as_i64(), Some(4));

        // drop_task on a completed subagent with a dependent task must NOT deadlock on self.assignments and MUST unblock the dependent task.
        let p_req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Parent','{}','direct')", args!(ts));
        let p_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
        let p_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive','Lead','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(p_req, p_aid, ts, ts));
        let s_req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Sub',?,'direct')", args!(ts, json!({"parent_task_id": p_tid}).to_string()));
        let s_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','SubDone','done',?,?)", args!(ts, ts));
        let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,at,updated) values(?,'hive','SubDone','q','[\"vm\"]','normal','done',?,'direct',?,?,?,?)", args!(s_req, s_aid, "Verified deliverable output exceeding eighty characters so preserve_subagent_outcome_before_drop triggers cleanly.", ts, ts, ts));
        let dep_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,at,updated) values(?,'hive','Followup','q','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?)", args!(p_req, p_aid, sub_tid, ts, ts));
        hive.drop_task(sub_tid);
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(dep_tid)).unwrap()["status"]), "working");
        std::fs::remove_dir_all(dir).ok();
    }
}
