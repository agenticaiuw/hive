//! Subagent handoff authorization, resume/drop actions, and cross-project resource enrichment.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

impl Hive {
    /// Guard for parent subagent recovery (`handoff(action='resume'|'drop')`):
    /// control plane can manage any task; a worker can only manage its own child subagents
    /// or same-project secondary subagents (never itself or unrelated projects).
    pub(crate) fn can_manage_subagent(&self, actor: ops::Actor, to_tid: i64) -> Result<(), String> {
        if to_tid <= 0 { return Err("Give a valid target subagent task id.".into()); }
        let target = self.db.get(
            "select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as agent_role, coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) as parent_task_id, trim(coalesce(json_extract(r.context,'$.handoff_from'),'')) as handoff_from from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?",
            args!(to_tid),
        ).ok_or_else(|| format!("No such task #{to_tid}."))?;
        if actor.is_control_plane() { return Ok(()); }
        if to_tid == actor.task_id { return Err("Cannot resume or drop your own task via handoff.".into()); }
        let t_aid = target["agent_id"].as_i64().unwrap_or(0);
        if actor.agent_id > 0 && t_aid == actor.agent_id {
            return Err("Target belongs to the same session agent, not a child subagent.".into());
        }
        let parent_id = target["parent_task_id"].as_i64().unwrap_or(0);
        if parent_id > 0 {
            if parent_id == actor.task_id { return Ok(()); }
            if actor.agent_id > 0 && self.db.get("select 1 from tasks where id=? and agent_id=? limit 1", args!(parent_id, actor.agent_id)).is_some() {
                return Ok(());
            }
        }
        let hf = s(&target["handoff_from"]);
        if !hf.is_empty() && actor.agent_id > 0 && self.db.get("select name from agents where id=?", args!(actor.agent_id)).is_some_and(|r| s(&r["name"]) == hf) {
            return Ok(());
        }
        let caller_proj = self.db.get("select coalesce(project,'') as p from tasks where id=?", args!(actor.task_id))
            .map(|r| super::super::project_lead::canonical_project_slug(self, &s(&r["p"])))
            .unwrap_or_default();
        let target_proj = super::super::project_lead::canonical_project_slug(self, &s(&target["project"]));
        if super::super::project_lead::is_named_project(&caller_proj) && caller_proj.eq_ignore_ascii_case(&target_proj) {
            let is_sub_target = parent_id > 0 || s(&target["agent_role"]) == "subagent" || s(&target["mode"]) == "subagent";
            let is_secondary = super::super::project_lead::resolve_project_lead(self, &caller_proj)
                .is_some_and(|(lead_aid, lead_tid)| to_tid != lead_tid && (t_aid <= 0 || t_aid != lead_aid));
            if is_sub_target || is_secondary { return Ok(()); }
        }
        Err(format!("Permission denied: task #{to_tid} is not a child or same-project subagent of this session."))
    }

    pub(crate) fn handoff_resume_subagent(self: &Arc<Self>, actor: ops::Actor, to_tid: i64, a: &Value) -> Result<Value, String> {
        self.can_manage_subagent(actor, to_tid)?;
        let row = self.db.get("select status, coalesce(agent_id,0) as agent_id, coalesce(mode,'worker') as mode from tasks where id=?", args!(to_tid)).ok_or_else(|| format!("No such task #{to_tid}."))?;
        if s(&row["status"]) == "dropped" { return Err(format!("Task #{to_tid} was dropped and cannot be resumed.")); }
        let t_aid = row["agent_id"].as_i64().unwrap_or(0);
        let agent_exists = t_aid > 0 && self.db.get("select 1 from agents where id=?", args!(t_aid)).is_some();
        let has_cfg = ["provider", "model", "effort"].iter().any(|k| !s(&a[*k]).trim().is_empty());
        let text = s(&a["text"]).trim().to_string();
        if has_cfg {
            let mut cfg_a = a.clone();
            if !text.is_empty() || !agent_exists {
                let cur = self.db.get("select provider, model, effort from tasks where id=?", args!(to_tid));
                let (prov, mdl, eff) = super::super::model_routing::resolve_direct_runtime(self, a, cur.as_ref());
                let mut cfg = json!({"resume": false});
                if !s(&a["provider"]).trim().is_empty() && !prov.is_empty() { cfg["provider"] = json!(prov); }
                if !s(&a["model"]).trim().is_empty() && !mdl.is_empty() { cfg["model"] = json!(mdl); }
                if (!s(&a["effort"]).trim().is_empty() || super::super::model_routing::extract_inline_effort(&s(&a["model"])).is_some()) && !eff.is_empty() { cfg["effort"] = json!(eff); }
                let _ = self.update_task_config(to_tid, &cfg)?;
            } else {
                let _ = super::super::model_routing::reconfigure_subagent(self, to_tid, &cfg_a)?;
            }
            if cfg_a.is_object() { cfg_a["reconfigured"] = json!(true); }
        }
        let mut resume_res: Option<Value> = None;
        if !agent_exists && s(&row["mode"]) != "checklist" {
            if !text.is_empty() {
                let from_lbl = if actor.is_control_plane() { "orchestrator".into() } else { format!("worker #{}", actor.task_id) };
                self.log(0, to_tid, 0, &from_lbl, &text);
            }
            resume_res = Some(self.resume_task_with_retry(to_tid, false)?);
        } else if !text.is_empty() {
            let from_lbl = if actor.is_control_plane() { "orchestrator".into() } else { format!("worker #{}", actor.task_id) };
            self.message_task(to_tid, 0, &text, &from_lbl)?;
        } else if !has_cfg {
            resume_res = Some(self.resume_task_with_retry(to_tid, false)?);
        }
        if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) {
            self.db.run("update tasks set estimated_mins=? where id=?", args!(em.clamp(1, 10_080), to_tid));
        }
        let st = self.db.get("select status from tasks where id=?", args!(to_tid)).map(|r| s(&r["status"])).unwrap_or_default();
        let mut out = json!({"ok": true, "resumed": to_tid, "status": st, "reconfigured": has_cfg});
        if let Some(rr) = resume_res {
            for k in ["waiting_on", "progress", "switched"] {
                if let Some(v) = rr.get(k).filter(|v| !v.is_null()) {
                    out[k] = v.clone();
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn handoff_drop_subagent(self: &Arc<Self>, actor: ops::Actor, to_tid: i64) -> Result<Value, String> {
        self.can_manage_subagent(actor, to_tid)?;
        self.drop_task(to_tid);
        Ok(json!({"ok": true, "dropped": to_tid}))
    }

    /// Enriches `handoff(action="list")` session rows with each session's active tasks and active global
    /// compute/quota resource footprints (`gpu:*`, `quota:*`, etc.), and appends any active cross-project
    /// global resource holders not already present so agents can discover cross-project `depends_on` targets.
    pub(crate) fn enrich_handoff_list(&self, rows: &mut Vec<Value>) {
        let mut res_by_task: HashMap<i64, Vec<String>> = HashMap::new();
        for o in self.db.all(
            "select t.id, o.data_json from objects o join tasks t on t.id=cast(json_extract(o.data_json,'$.task_id') as integer) where o.kind='hive_config' and o.scope like 'task_footprint:%' and t.status in ('open','working','waiting_on','queued','needs')",
            &[],
        ) {
            let tid = o["id"].as_i64().unwrap_or(0);
            if tid <= 0 { continue; }
            let data: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or(Value::Null);
            let mut tags: Vec<String> = Vec::new();
            for k in ["writes", "reads"] {
                for tok in data[k].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if Self::is_global_resource_footprint(tok) && !tags.iter().any(|x| x == tok) {
                        tags.push(tok.to_string());
                    }
                }
            }
            if !tags.is_empty() { res_by_task.insert(tid, tags); }
        }
        let mut tasks_by_agent: HashMap<i64, Vec<Value>> = HashMap::new();
        for t in self.db.all(
            "select id, coalesce(agent_id,0) as agent_id, title, project, status from tasks where status in ('working','open','queued','waiting_on','needs') and coalesce(quote,'')!='Imported session' and coalesce(assignee,'agent')!='owner' order by case status when 'working' then 0 when 'open' then 1 when 'waiting_on' then 2 when 'queued' then 3 else 4 end, id desc limit 200",
            &[],
        ) {
            let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 || aid <= 0 { continue; }
            let bucket = tasks_by_agent.entry(aid).or_default();
            if bucket.len() >= 8 { continue; }
            let mut item = json!({"id": tid, "title": short(&s(&t["title"]), 90), "status": s(&t["status"]), "project": s(&t["project"])});
            if let Some(rs) = res_by_task.get(&tid) { item["resources"] = json!(rs); }
            bucket.push(item);
        }
        let mut seen_tids: HashSet<i64> = HashSet::new();
        for r in rows.iter_mut() {
            let (tid, aid) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0));
            if tid > 0 { seen_tids.insert(tid); }
            let mut row_res: Vec<String> = res_by_task.get(&tid).cloned().unwrap_or_default();
            if let Some(at) = tasks_by_agent.get(&aid) {
                for it in at {
                    for rs in it["resources"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        if !row_res.iter().any(|x| x == rs) { row_res.push(rs.to_string()); }
                    }
                }
                r["active_tasks"] = json!(at);
            }
            if !row_res.is_empty() { r["resources"] = json!(row_res); }
        }
        for (tid, tags) in res_by_task {
            if seen_tids.contains(&tid) { continue; }
            if let Some(t) = self.db.get("select id, coalesce(agent_id,0) as agent_id, title, project, coalesce(mode,'worker') as mode, status, substr(coalesce(progress,''),1,140) as progress, provider, updated from tasks where id=?", args!(tid)) {
                let mut entry = t;
                entry["resources"] = json!(tags);
                rows.push(entry);
            }
        }
    }
}
