use crate::{args, db::now, hive::{list, Hive}};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

impl Hive {
    /// Finds all non-done, non-dropped child subagent tasks belonging to `(tid, aid)` (including depth-2 children
    /// and optionally project-scoped subagents in the same named project).
    pub(crate) fn non_done_child_subagents(&self, tid: i64, aid: i64, include_project_subagents: bool) -> Vec<Value> {
        let mut session_tids: HashSet<i64> = HashSet::new();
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
            crate::hive::project_lead::canonical_project_slug(self, &proj_raw)
        } else {
            String::new()
        };
        let match_named_proj = include_project_subagents && crate::hive::project_lead::is_named_project(&canon_proj);
        let rows = self.db.all(
            "select t.id, t.request_id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, t.status, t.nodes, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as agent_role, coalesce(a.kind,'') as agent_kind, coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) as parent_task_id, trim(coalesce(json_extract(r.context,'$.handoff_from'),'')) as handoff_from from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.status not in ('done','dropped') and coalesce(t.assignee,'agent')!='owner' and coalesce(t.mode,'worker')!='checklist' order by t.id asc",
            &[],
        );
        let mut parent_frontier = session_tids.clone();
        let mut found_ids: HashSet<i64> = HashSet::new();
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
                    && crate::hive::project_lead::canonical_project_slug(self, &s(&r["project"])).eq_ignore_ascii_case(&canon_proj)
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
}
