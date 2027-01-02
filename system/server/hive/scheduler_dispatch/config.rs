use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub fn update_task_config(self: &Arc<Self>, tid: i64, b: &Value) -> Result<Value, String> {
        if b["provider"].is_null() && b["model"].is_null() && b["effort"].is_null() && !s(&b["title"]).trim().is_empty() {
            if self.db.get("select 1 from tasks where id=?", args!(tid)).is_none() { return Err("No such task.".into()); }
            let title = short(s(&b["title"]).trim(), 96);
            self.db.run("update tasks set title=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(title.clone(), now(), tid));
            self.bump(); return Ok(json!({"ok":true,"title":title,"resumed":false}));
        }
        let (aid, canon_prov, stored_m, effort, resume_mode) = {
            let _lock = self.assignments.lock().unwrap();
            let Some(t) = self.db.get("select id,agent_id,status,provider,model,effort,depends_on,coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)) else { return Err("No such task.".into()); };
            let old_prov = s(&t["provider"]);
            let req_prov = { let p = s(&b["provider"]); if !p.trim().is_empty() { p.trim().into() } else { old_prov.clone() } };
            let eng = self.resolve_engine(&req_prov)?;
            let canon_prov = Self::engine_id(&eng);
            let aid = t["agent_id"].as_i64().unwrap_or(0);
            let old_agent = (aid > 0).then(|| self.db.get("select kind, role from agents where id=?", args!(aid))).flatten();
            let is_external = old_agent.as_ref().is_some_and(|a| s(&a["role"]) == "external");
            let new_kind = Self::worker_kind_for(&eng);
            let prov_changed = !old_prov.eq_ignore_ascii_case(canon_prov) || old_agent.as_ref().is_some_and(|a| !is_external && s(&a["kind"]) != new_kind);
            let raw_m = if !b["model"].is_null() { s(&b["model"]) } else if prov_changed { String::new() } else { s(&t["model"]) };
            let raw_e = if !b["effort"].is_null() { s(&b["effort"]) } else { s(&t["effort"]) };
            let (resolved_m, effort) = self.resolve_worker_selection(&eng, &raw_m, &raw_e)?;
            let stored_m = crate::hive::model_family(&eng, &resolved_m).to_owned();
            // Keep automatic requests unpinned across account changes and preserve explicit IDs.
            let requested = raw_m.trim();
            let new_title = s(&b["title"]);
            if !new_title.trim().is_empty() {
                self.db.run("update tasks set title=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(short(new_title.trim(), 96), now(), tid));
            }
            self.db.run("update tasks set provider=?, model=?, effort=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(canon_prov, requested, effort, now(), tid));
            if aid > 0 && !is_external {
                if prov_changed { self.db.run("update agents set kind=?, model=?, effort=?, thread=NULL, updated=? where id=? or task_id=?", args!(new_kind, stored_m, effort, now(), aid, tid)); }
                else { self.db.run("update agents set kind=?, model=?, effort=?, updated=? where id=? or task_id=?", args!(new_kind, stored_m, effort, now(), aid, tid)); }
            }
            let st = s(&t["status"]);
            let cfg_changed = prov_changed || requested != s(&t["model"]) || effort != s(&t["effort"]);
            let want_resume = b["resume"].as_bool().unwrap_or(cfg_changed);
            let mode = if want_resume && !is_external && (matches!(st.as_str(), "needs" | "queued" | "idle" | "error" | "failed") || (st == "waiting_on" && self.unresolved_deps(&self.task_deps(&t)).is_empty()) || (st == "working" && cfg_changed)) {
                self.db.run("update tasks set needs_is_error=0, needs_kind='', resume_at=0, why=NULL, need=NULL, progress='', status=?, updated=? where id=?", args!(if aid > 0 { "working" } else { "open" }, now(), tid));
                if aid > 0 { self.db.run("update agents set status='working', updated=? where id=?", args!(now(), aid)); 1u8 } else { 2u8 }
            } else { 0u8 };
            (aid, canon_prov, stored_m, effort, mode)
        };
        let lbl = crate::setup::label(canon_prov);
        if resume_mode > 0 {
            self.reset_spin_breaker(tid);
            if aid > 0 {
                if let Some(head_tid) = self.db.get("select task_id from agents where id=?", args!(aid)).and_then(|r| r["task_id"].as_i64()).filter(|&n| n > 0 && n != tid) {
                    self.reset_spin_breaker(head_tid);
                }
            }
        }
        if resume_mode == 1 {
            self.kill_running(aid);
            self.bump_runner_epoch(aid);
            self.log(aid, tid, 0, "hive", &format!("Switched to {lbl} ({stored_m} · {effort}) — resuming."));
            self.spawn_turn(aid, format!("Model/provider switched to {lbl} ({stored_m} · {effort}) — continue your task right where you left off."));
        } else if resume_mode == 2 {
            self.log(0, tid, 0, "hive", &format!("Switched to {lbl} ({stored_m} · {effort}) — starting now."));
            let me = self.clone();
            std::thread::spawn(move || me.start_agent(tid));
        }
        self.bump();
        Ok(json!({"ok":true,"provider":canon_prov,"model":stored_m,"effort":effort,"resumed":resume_mode > 0}))
    }
}
