use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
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
            let cp = crate::hive::project_lead::canonical_project_slug(self, &raw);
            if crate::hive::project_lead::is_named_project(&cp) && !cp.contains('/') { cp } else { String::new() }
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
