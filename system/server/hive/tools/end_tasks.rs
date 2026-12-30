//! Handlers for `end_tasks`, `get_rules`, `type_password`, and `add_rule` tools.
use super::super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(in crate::hive) fn done_immutable_err(tid: i64) -> String {
        format!("Task #{tid} is already done and immutable; create a new task via add_tasks for follow-ups.")
    }

    pub(super) fn handle_end_tasks_tool(self: &Arc<Self>, a: &Value, agent: i64, task: i64) -> Result<Value, String> {
        if agent <= 0 { return Err("end_tasks requires an active session.".into()); }
        let mut raw_items: Vec<Value> = a["tasks"].as_array().cloned().unwrap_or_default();
        let is_batch = !raw_items.is_empty();
        if !is_batch { raw_items.push(a.clone()); }
        let top_status = s(&a["status"]);
        let mut items: Vec<Value> = Vec::with_capacity(raw_items.len());
        for mut it in raw_items {
            if is_batch && !top_status.trim().is_empty() && s(&it["status"]).trim().is_empty() && it.get("done").is_none() {
                if let Some(m) = it.as_object_mut() { m.insert("status".into(), json!(top_status)); }
            }
            items.push(Self::normalize_end_payload(&it, false)?);
        }
        if is_batch {
            if a["bug_class"].is_object() && !items.iter().any(|it| it["bug_class"].is_object()) { if let Some(it) = items.iter_mut().find(|it| it["done"] == true) { it["bug_class"] = a["bug_class"].clone(); } }
            if !s(&a["not_a_bug_class_reason"]).trim().is_empty() { for it in &mut items { if it["done"] == true && s(&it["not_a_bug_class_reason"]).trim().is_empty() { it["not_a_bug_class_reason"] = a["not_a_bug_class_reason"].clone(); } } }
            if a["follow_up"].is_object() && !items.iter().any(|it| it["follow_up"].is_object()) { if let Some(it) = items.iter_mut().find(|it| it["done"] == true) { it["follow_up"] = a["follow_up"].clone(); } }
            if !a["depends_on"].is_null() { for it in &mut items { if it["done"] != true && it["depends_on"].is_null() { it["depends_on"] = a["depends_on"].clone(); } } }
        }
        let ts = now();
        let mut closed = Vec::new();
        for item in items {
            let tid = item["task"].as_i64().unwrap_or(0);
            if tid <= 0 { return Err("Give `task` id for end_tasks.".into()); }
            let Some(row) = self.db.get("select id, title, coalesce(project,'') as project, coalesce(quote,'') as quote, agent_id, mode, status, coalesce(completed_at,0) as completed_at, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(controls_json,'') as controls_json, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(at,0) as at, coalesce(updated,0) as updated, coalesce(reviewed_at,0) as reviewed_at, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)) else {
                return Err(format!("No such task #{tid}."));
            };
            let allow_root = tid == task && matches!(s(&row["mode"]).as_str(), "checklist" | "direct" | "worker");
            let is_assigned_target = matches!(s(&row["mode"]).as_str(), "checklist" | "direct" | "worker") && self.is_assigned_target_task(task, tid);
            let row_aid = row["agent_id"].as_i64().unwrap_or(0);
            let is_same_named_project_authorized = s(&row["mode"]) == "checklist" && self.is_same_named_project_checklist_authorized(agent, task, &s(&row["project"]));
            if !is_assigned_target && !is_same_named_project_authorized && (row_aid != agent || (s(&row["mode"]) != "checklist" && !allow_root)) {
                return Err(format!("Task #{tid} is not a checklist item of this session; use `end_turn` to close the session itself."));
            }
            let owner_agent = if (is_assigned_target || is_same_named_project_authorized) && row_aid > 0 { row_aid } else { agent };
            let fu_needs_owner = item["done"] == true && item["follow_up"].as_object().is_some_and(|fu| fu.get("options").and_then(Value::as_array).is_some_and(|a| a.len() >= 2) || fu.get("fields").and_then(Value::as_array).is_some_and(|a| !a.is_empty()));
            if fu_needs_owner {
                if s(&row["status"]) == "done" { return Err(Self::done_immutable_err(tid)); }
                let (mut promoted, fu) = (item.clone(), &item["follow_up"]);
                promoted["done"] = json!(false); promoted["status"] = json!("waiting_for_owner");
                let why_s = s(&fu["why"]);
                promoted["need"] = json!(s(&fu["question"])); promoted["why"] = json!(if why_s.trim().is_empty() { "Owner choice needed before proceeding." } else { why_s.trim() });
                if fu["options"].is_array() { promoted["options"] = fu["options"].clone(); }
                if fu["fields"].is_array() { promoted["fields"] = fu["fields"].clone(); }
                closed.push(self.pause_checklist_task(owner_agent, tid, &row, &promoted, ts)?);
            } else if item["done"] == true {
                let mut res = self.close_checklist_task_done(owner_agent, tid, &row, &item, ts, if is_assigned_target { task } else { 0 })?;
                self.attach_checkpoint_reminder(agent, tid, &mut res);
                if is_assigned_target { self.log(agent, task, 0, "hive", &format!("Saved verified deliverable directly to assigned target task #{tid}.")); }
                else if is_same_named_project_authorized && row_aid != agent { self.log(agent, task, 0, "hive", &format!("Reconciled same-project checklist task #{tid}.")); }
                closed.push(res);
            } else if s(&item["status"]) == "parked" {
                closed.push(self.park_checklist_task_from_tool(owner_agent, tid, &item, ts)?);
            } else if crate::db::outcome_diff::is_live_working_end_item(&item) {
                closed.push(crate::hive::outcome_live::publish_worker_live_outcome(self, agent, task, tid, &item, ts)?);
            } else {
                closed.push(self.pause_checklist_task(owner_agent, tid, &row, &item, ts)?);
            }
        }
        self.bump();
        Ok(json!(json!({"ok": true, "updated": closed}).to_string()))
    }

    pub(super) fn handle_get_rules_tool(&self, a: &Value, task: i64) -> Result<Value, String> {
        let task_row = if task > 0 { self.db.get("select * from tasks where id=?", args!(task)).unwrap_or(json!({})) } else { json!({}) };
        let nodes = if task > 0 { self.task_kinds(&task_row) } else { vec![] };
        let req = if task > 0 { self.db.get("select context from requests where id=?", args!(task_row["request_id"].clone())).unwrap_or(json!({})) } else { json!({}) };
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (folder, proj, site, app) = ({ let f = s(&a["folder"]); if !f.is_empty() { f } else { s(&ctx["folder"]) } }, { let p = s(&a["project"]); if !p.is_empty() { p } else { s(&task_row["project"]) } }, { let v = s(&a["site"]); if !v.is_empty() { v } else { s(&ctx["site"]) } }, { let v = s(&a["app"]); if !v.is_empty() { v } else { s(&ctx["app"]) } });
        let (query, ns_filter) = (s(&a["query"]).trim().to_ascii_lowercase(), s(&a["namespace"]));
        let mut rows = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
        if !ns_filter.trim().is_empty() { rows.retain(|r| hive_rules::namespace_matches(&hive_rules::rule_namespace(r), &ns_filter)); }
        if !query.is_empty() {
            let lex_ids: Vec<i64> = rows.iter().filter(|r| s(&r["text"]).to_ascii_lowercase().contains(&query) || s(&r["scope"]).to_ascii_lowercase().contains(&query) || hive_rules::rule_namespace(r).contains(&query) || s(&r["source_url"]).to_ascii_lowercase().contains(&query)).filter_map(|r| r["id"].as_i64()).collect();
            let min_sim = crate::db::embeddings::default_min_sim(&self.db);
            let sem_ids: Vec<i64> = crate::db::embeddings::search_embeddings(&self.db, &query, &[hive_protocol::embeddings::ENTITY_RULE], &proj, true, 30, min_sim).into_iter().filter_map(|h| h.entity_id.strip_prefix("rule:")?.parse::<i64>().ok()).collect();
            let fused = hive_protocol::embeddings::rrf_fuse(&[(&lex_ids, 1.0), (&sem_ids, 0.9)], 60.0);
            let rank: std::collections::HashMap<i64, usize> = fused.into_iter().enumerate().map(|(i, (id, _))| (id, i)).collect();
            rows.retain(|r| r["id"].as_i64().is_some_and(|id| rank.contains_key(&id)));
            rows.sort_by_key(|r| r["id"].as_i64().and_then(|id| rank.get(&id).copied()).unwrap_or(usize::MAX));
        }
        Ok(json!(ops::format_rules_organized(&rows)))
    }

    pub(super) fn handle_type_password_tool(self: &Arc<Self>, a: &Value, agent: i64, task: i64, check_node: bool) -> Result<Value, String> {
        let kind_raw = s(&a["kind"]).trim().to_ascii_lowercase();
        let (site, user, tool, field) = (s(&a["site"]), s(&a["username"]), s(&a["tool"]), s(&a["field"]));
        if kind_raw == "list" {
            let all = crate::cred::list_safe()?;
            let q = site.trim().to_ascii_lowercase();
            let filtered: Vec<Value> = if q.is_empty() { all.clone() } else { all.iter().filter(|e| ["site", "url", "username", "label", "brand"].iter().any(|k| s(&e[*k]).to_ascii_lowercase().contains(&q))).cloned().collect() };
            let (total, shown): (usize, Vec<Value>) = (filtered.len(), filtered.into_iter().take(80).collect());
            let extra = if total > shown.len() { format!(" Showing {} of {total}; pass site='<keyword>' to filter.", shown.len()) } else { String::new() };
            return Ok(json!(json!({"total": total, "credentials": shown, "note": format!("Secrets are never shown.{extra} Fill usernames normally, then blind-fill passwords via type_password(kind='login', site=..., username=..., tool='browser_type', args='{{\"tab\":T,\"i\":N,\"enter\":true}}').")}).to_string()));
        }
        let kind = match kind_raw.as_str() { "" | "login" => "login", "card" => "card", o => return Err(format!("kind must be 'list', 'login', or 'card', got '{o}'")) };
        if kind == "card" && field.trim().is_empty() { return Err("Give field (number | exp | cvv | zip | cardholder) when kind='card'.".into()); }
        if tool.is_empty() { return (if kind == "card" { crate::vm::type_card_field(&site, &field) } else { crate::vm::type_password(&site, &user) }).map(|m| json!(m)); }
        let target = match tool.as_str() { "browser_type" => "browser_type_password", "mac_input" => "mac_type_password", "windows_input" => "windows_type_password", _ => return Err("tool must be browser_type, mac_input, or windows_input".into()) };
        let mut args = if a["args"].is_object() { a["args"].clone() } else { serde_json::from_str::<Value>(&s(&a["args"])).ok().filter(Value::is_object).unwrap_or(json!({})) };
        if args["browser"].is_null() && !s(&a["browser"]).is_empty() { args["browser"] = a["browser"].clone(); }
        for (k, v) in [("kind", kind), ("site", &site), ("username", &user), ("field", &field)] { args[k] = json!(v); }
        let r = self.tool_inner_opts(target, &args, agent, task, check_node)?;
        if !r["error"].is_null() { return Err(r["error"].as_str().map(String::from).unwrap_or_else(|| r["error"].to_string())); }
        let detail = if r.is_string() { s(&r) } else { s(&r["text"]) };
        let (trimmed, head) = (detail.trim(), detail.trim().lines().next().unwrap_or("").trim());
        if trimmed.is_empty() || head.eq_ignore_ascii_case("null") || head.eq_ignore_ascii_case("undefined") {
            if tool == "browser_type" && kind == "login" && !site.is_empty() {
                if let Some(u) = args["tab"].as_i64().filter(|&t| t > 0).and_then(|t| { let g = self.ui_elements.lock().unwrap(); g.get(&format!("browser:{}:{t}", s(&args["browser"]).trim())).or_else(|| g.iter().find(|(k, _)| k.starts_with("browser:") && k.ends_with(&format!(":{t}"))).map(|(_, v)| v)).map(|v| v.0.clone()) }).filter(|u| !u.is_empty() && !crate::cred::host_matches(u, &site)) {
                    return Err(format!("Refused to type saved password for {} on tab host {}: host mismatch (the tab is not on the requested login site).", crate::memory::normalize_host(&site), crate::memory::normalize_host(&u)));
                }
            }
            return Err(format!("Failed to type saved {kind} for {} with {tool}: inner tool returned an empty/null result.", if site.is_empty() { "default" } else { &site }));
        }
        let base = format!("Typed saved {kind} for {} with {tool}.", if site.is_empty() { "default" } else { &site });
        Ok(json!(if trimmed == "Typed password." { base } else { format!("{base} {trimmed}") }))
    }

    pub(super) fn handle_add_rule_tool(&self, a: &Value, task: i64) -> Result<Value, String> {
        let folder = { let f = s(&a["folder"]); if !f.is_empty() { f } else { self.task_folder(task) } };
        if s(&a["status"]).trim().eq_ignore_ascii_case("proposed") {
            let mut pay = a.clone();
            if let Some(m) = pay.as_object_mut() { m.insert("origin_task_id".into(), json!(task)); if !folder.is_empty() && m.get("scope").and_then(Value::as_str).unwrap_or("").trim().is_empty() { if let Some(cs) = hive_rules::canonical_project_scope_from_folder(&folder, &crate::db::project_paths(&self.db)) { m.insert("scope".into(), json!(cs)); } } }
            let res = crate::hive::rule_proposals::propose_rule(self, &pay)?;
            return Ok(json!(if res["already_active"] == true { format!("Already covered by active rule R{}.", res["id"]) } else { format!("Staged non-blocking rule proposal #{} in Settings -> Rules & Vault ({}).", res["id"], s(&res["dry_run"]["summary"])) }));
        }
        let ns = { let v = s(&a["namespace"]); if !v.trim().is_empty() { v } else { s(&a["when"]["namespace"]) } };
        let sk = { let v = s(&a["source_kind"]); if !v.trim().is_empty() { v } else { s(&a["when"]["source_kind"]) } };
        let su = { let v = s(&a["source_url"]); if !v.trim().is_empty() { v } else { s(&a["when"]["source_url"]) } };
        let meta = crate::db::rules_ops::RuleRationale { rationale: &s(&a["rationale"]), failure_mode: &s(&a["failure_mode"]), tradeoff: &s(&a["tradeoff"]), synthesis_note: &s(&a["synthesis_note"]), origin_task_id: task, namespace: &ns, source_kind: &sk, source_url: &su, source_quote: &s(&a["source_quote"]), enforce_provenance: true, allow_downgrade: a["allow_downgrade"] == true };
        let (rid, _, note) = ops::add_rule_in_folder_with_rationale(self, &s(&a["text"]), &s(&a["quote"]), &s(&a["scope"]), &folder, a["owner_confirmed_global"] == true, a["replaces"].as_i64().unwrap_or(0), meta)?;
        let (cmd, wj) = crate::hive::rule_proposals::merge_when_meta(a, "", "", false);
        ops::set_rule_meta(self, rid, &cmd, &json!(wj));
        Ok(json!(match note { Some(n) => format!("Saved as R{rid}. {n}"), None => format!("Saved as R{rid}.") }))
    }
}
