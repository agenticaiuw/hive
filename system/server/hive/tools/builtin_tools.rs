//! Built-in handlers for `objects`, `ui`, `launch_agent`, and `schedule_task` tools.
use super::super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(super) fn run_objects_tool(&self, a: &Value) -> Result<String, String> {
        let (act, id) = (s(&a["action"]).trim().to_string(), a["id"].as_i64().unwrap_or(0));
        if matches!(act.as_str(), "put" | "update" | "delete") && (s(&a["kind"]).trim().eq_ignore_ascii_case("life_goal") || (id > 0 && self.db.get("select 1 from objects where id=? and kind='life_goal'", args!(id)).is_some())) {
            return Err("Refused: Long-Term Goals (life_goal) are strictly human-authored and can only be created or edited directly by the owner.".into());
        }
        if matches!(act.as_str(), "put" | "update") && (s(&a["kind"]).trim().eq_ignore_ascii_case("bug_class") || (id > 0 && self.db.get("select 1 from objects where id=? and kind='bug_class'", args!(id)).is_some())) { return self.handle_bug_class_object_tool(a); }
        if act == "put" && s(&a["kind"]).trim().eq_ignore_ascii_case("project_lineage") { return self.handle_project_lineage_object_tool(a); }
        match act.as_str() {
            "" | "list" | "search" => Ok(serde_json::to_string(&ops::list_objects(self, &s(&a["kind"]), &s(&a["scope"]), &s(&a["status"]), &s(&a["query"]), a["limit"].as_i64().unwrap_or(50))).unwrap_or_default()),
            "put" => ops::put_object(self, a).map(|v| v.to_string()),
            "update" => ops::update_object(self, a["id"].as_i64().ok_or("give object id")?, a).map(|v| v.to_string()),
            "delete" => {
                let id = a["id"].as_i64().ok_or("give object id")?;
                if self.db.get("select 1 from objects where id=? and kind='approval_allow'", args!(id)).is_some() { return Err("Refused: approval_allow cannot be deleted via objects tool.".into()); }
                ops::delete_object(self, id).map(|()| "Deleted object.".into())
            }
            "feedback" => ops::report_feedback(self, &s(&a["category"]), &s(&a["title"]), &s(&a["detail"]), &s(&a["component"])).map(|v| format!("Logged privacy-scrubbed Hive feedback #{}.", v["id"])),
            other => Err(format!("Unknown objects action '{other}' (use list|search|put|update|delete|feedback).")),
        }
    }

    /// Run a gated `ui` tool action (such as `publish_addon`) for an external connected harness through the same one-way-door approval gate as native Hive workers.
    pub fn run_gated_ui_action(self: &Arc<Self>, args: &Value, session: &str, task_hint: i64) -> Result<Value, String> {
        let sname = session.trim();
        if !sname.is_empty() { self.fence_external_session(sname)?; }
        let (aid, resolved_tid) = if sname.is_empty() {
            (0, 0)
        } else {
            ops::resolve_active_session_task(self, sname)
                .map(|(tid, aid)| (aid, tid))
                .or_else(|| ops::resolve_session_agent(self, sname))
                .unwrap_or((0, 0))
        };
        if aid > 0 { self.fence_external_agent(aid)?; }
        let tid = if task_hint > 0 { task_hint } else { resolved_tid };
        if tid > 0 { self.fence_external_task(tid)?; }
        let res = self.tool_inner_opts("ui", args, aid, tid, false)?;
        if let Some(txt) = res.as_str() {
            Ok(serde_json::from_str::<Value>(txt).unwrap_or_else(|_| json!({"ok": true, "text": txt})))
        } else {
            Ok(res)
        }
    }

    pub(super) fn run_ui_tool(&self, a: &Value) -> Result<String, String> {
        match s(&a["action"]).trim() {
            "publish_app" => ops::save_app(self, a).map(|v| format!("Published app '{}' at /app/{}. Share via Hive → Apps.", s(&v["title"]), s(&v["slug"]))),
            "update_app_meta" => ops::update_app_meta(self, &s(&a["slug"]), a).map(|v| v.to_string()),
            "publish_addon" => ops::publish_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "list_apps" => Ok(serde_json::to_string(&ops::list_apps(self)).unwrap_or_default()),
            "export_addon" => ops::export_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "search_addons" => Ok(ops::search_addons(self, &s(&a["query"])).to_string()),
            "install_addon" => ops::install_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "settings_catalog" => Ok(crate::hive::settings_catalog::catalog(self).to_string()),
            other => Err(format!("Unknown ui action '{other}' (use publish_app|update_app_meta|publish_addon|list_apps|export_addon|search_addons|install_addon|settings_catalog).")),
        }
    }

    pub(crate) fn launch_agent_tool(self: &Arc<Self>, a: &Value, origin_task: i64) -> Result<String, String> {
        let (title, prompt) = (s(&a["title"]), s(&a["prompt"]));
        if title.trim().is_empty() || prompt.trim().is_empty() { return Err("Give both title and prompt for launch_agent.".into()); }
        let mut req = json!({"title": short(title.trim(), 72), "prompt": prompt.trim(), "folder": s(&a["folder"]), "project": s(&a["project"]), "estimated_mins": a["estimated_mins"]});
        for k in ["provider", "model", "effort", "execution_target", "verify_cmd"] { if !s(&a[k]).trim().is_empty() { req[k] = json!(s(&a[k]).trim()); } }
        if a["auto_failover"].is_boolean() { req["auto_failover"] = a["auto_failover"].clone(); }
        if a["nodes"].as_array().is_some_and(|v| !v.is_empty()) { req["nodes"] = a["nodes"].clone(); }
        if !a["depends_on"].is_null() { req["depends_on"] = a["depends_on"].clone(); }
        super::super::model_routing::apply_origin_runtime(self, &mut req, origin_task);
        let started = self.start_direct_session(&req)?;
        Ok(json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "provider": started["provider"], "model": started["model"], "effort": started["effort"], "url": format!("hive://task/{}", started["id"])}).to_string())
    }

    pub(super) fn schedule_task_tool(self: &Arc<Self>, a: &Value, origin_task: i64) -> Result<String, String> {
        let (title, prompt) = (s(&a["title"]), s(&a["prompt"]));
        if title.trim().is_empty() || prompt.trim().is_empty() { return Err("Give both title and prompt for schedule_task.".into()); }
        let now_ms = now();
        let delay = a["delay_minutes"].as_i64().unwrap_or(0).clamp(0, 525_600);
        let run_at_ms = Self::parse_schedule_ms(&a["run_at"], now_ms);
        if run_at_ms <= now_ms && delay <= 0 {
            return Err("Give a future run_at (ISO-8601 with timezone or +30m/+2h/+1d) or delay_minutes > 0.".into());
        }
        let mut req = json!({"title": short(title.trim(), 72), "prompt": prompt.trim(), "run_at": a["run_at"], "delay_minutes": delay, "repeat_every_mins": a["repeat_every_mins"].as_i64().unwrap_or(0), "approved_draft": a["approved_draft"].as_bool().unwrap_or(false), "folder": s(&a["folder"]), "project": s(&a["project"]), "estimated_mins": a["estimated_mins"]});
        super::super::model_routing::apply_origin_runtime(self, &mut req, origin_task);
        let started = self.start_direct_session(&req)?;
        Ok(json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "run_at": started["run_at"], "delay_minutes": started["delay_minutes"], "repeat_every_mins": started["repeat_every_mins"]}).to_string())
    }
}
