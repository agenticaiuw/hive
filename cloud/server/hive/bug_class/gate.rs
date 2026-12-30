//! Bug-class completion gates, MCP schema-skew degradation, and `objects(kind='bug_class')` handler.

use crate::{args, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

impl Hive {
    pub(crate) const CURRENT_END_TASKS_SCHEMA_VER: u64 = 2;

    pub(crate) fn stamp_http_end_mcp_schema(payload: &mut Value, headers: &std::collections::HashMap<String, String>) {
        let Some(m) = payload.as_object_mut() else { return };
        m.insert("_http_end_api".into(), json!(true));
        let Some(hdr) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-hive-mcp-schema")).map(|(_, v)| v.trim()).filter(|v| !v.is_empty()) else { return };
        if let Ok(v) = hdr.parse::<u64>() { m.entry("_mcp_schema_ver").or_insert_with(|| json!(v)); return; }
        for part in hdr.split(';') {
            let Some((k, val)) = part.split_once('=') else { continue };
            match k.trim().to_ascii_lowercase().as_str() {
                "ver" | "v" | "version" => { if let Ok(v) = val.trim().parse::<u64>() { m.entry("_mcp_schema_ver").or_insert_with(|| json!(v)); } }
                "fields" => {
                    let fs: Vec<Value> = val.split(',').map(str::trim).filter(|f| !f.is_empty()).map(|f| json!(f)).collect();
                    if !fs.is_empty() { m.entry("_mcp_end_fields").or_insert(Value::Array(fs)); }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn end_task_client_supports_field(item: &Value, field: &str, min_ver: u64) -> bool {
        if item["_http_end_api"] != true { return true; }
        if item["_mcp_schema_stale"] == true { return !item[field].is_null(); }
        if let Some(arr) = item["_mcp_end_fields"].as_array() { return arr.iter().any(|v| v.as_str().is_some_and(|f| f.eq_ignore_ascii_case(field))); }
        if let Some(ver) = item["_mcp_schema_ver"].as_u64() { return ver >= min_ver; }
        !item[field].is_null()
    }

    fn bug_class_gate_state(&self, agent: i64, caller_agent: i64, tid: i64, row: &Value, item: &Value) -> (bool, String, bool) {
        let (ev, out_diff) = (self.current_evidence(agent), s(&item["outcome_diff"]));
        let caller_ev = (caller_agent > 0 && caller_agent != agent).then(|| self.current_evidence(caller_agent));
        let touched = ev.ever_edited || ev.edited || caller_ev.as_ref().is_some_and(|ce| ce.ever_edited || ce.edited) || !out_diff.trim().is_empty();
        let quote = { let q = s(&row["quote"]); if !q.is_empty() { q } else { self.db.get("select coalesce(quote,'') as q from tasks where id=?", args!(tid)).map(|r| s(&r["q"])).unwrap_or_default() } };
        let turn_start = caller_ev.as_ref().map(|ce| ce.turn_started_at).filter(|&t| t > 0).unwrap_or(ev.turn_started_at);
        let already = self.db.all("select updated, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by updated desc limit 40", &[]).into_iter().any(|r| {
            (turn_start > 0 && r["updated"].as_i64().unwrap_or(0) >= turn_start) || {
                let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(Value::Null);
                d["_origin"]["task_id"].as_i64() == Some(tid) || d["source_task_ids"].as_array().into_iter().flatten().any(|v| v.as_i64() == Some(tid))
            }
        });
        (touched, quote, already)
    }

    fn missing_bug_class_err(title: &str) -> String {
        format!("Bug-fix generalization gate: closing bug-fix task \"{}\" with code edits requires a non-trivial `bug_class` payload (`title`, `invariant`, `category`, `detection_pattern` or `population_audit_cmd`, and `prevention_guard`) so Hive sweeps siblings and guards future agents — or pass a concrete `not_a_bug_class_reason` (>= 12 chars, >= 3 words) if genuinely one-off/environmental.", short(title, 72))
    }

    fn legacy_schema_skew_msg(tid: i64) -> String {
        format!("Legacy MCP client schema skew: degraded required `bug_class` gate on task #{tid} to a non-blocking warning because the local MCP binary does not advertise `bug_class` (schema v{}); update your local `hive` binary to enable strict bug-class enforcement.", Self::CURRENT_END_TASKS_SCHEMA_VER)
    }

    pub(crate) fn legacy_mcp_schema_skew_warning_for_task(&self, tid: i64, item: &Value) -> Option<String> {
        let done_req = item["done"] == true || s(&item["status"]).trim().eq_ignore_ascii_case("done");
        if !done_req || item["manual"] == true || item["keep_outcome"] == true || item["bug_class"].is_object() || !s(&item["not_a_bug_class_reason"]).trim().is_empty() || Self::end_task_client_supports_field(item, "bug_class", Self::CURRENT_END_TASKS_SCHEMA_VER) {
            return None;
        }
        let row = self.db.get("select id, title, coalesce(quote,'') as quote, coalesce(agent_id,0) as agent_id from tasks where id=?", args!(tid))?;
        let aid = row["agent_id"].as_i64().unwrap_or(0);
        let (touched, quote, already) = self.bug_class_gate_state(aid, aid, tid, &row, item);
        (touched && !already && Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, &s(&item["outcome"]), item)).then(|| Self::legacy_schema_skew_msg(tid))
    }

    // @synthesis: preserves 069c66f7 bug_class & rules.json gates while consolidating shared gate state and degrading legacy pre-Wave-5 MCP binaries on schema skew
    pub(crate) fn precheck_bug_class_for_task_done(&self, agent: i64, caller_agent: i64, tid: i64, row: &Value, item: &Value, out: &str, preserve_existing: bool) -> Result<(), String> {
        let (has_bc, raw_no_bc) = (item["bug_class"].is_object(), s(&item["not_a_bug_class_reason"]));
        let (touched, quote, already_recorded) = self.bug_class_gate_state(agent, caller_agent, tid, row, item);
        if has_bc {
            let spec = &item["bug_class"];
            let (title, inv) = (s(&spec["title"]).trim().to_string(), s(&spec["invariant"]).trim().to_string());
            if title.is_empty() || inv.is_empty() { return Err("`bug_class` requires non-empty `title` and `invariant`.".into()); }
            let (nt, new_toks, np) = (Self::normalize_quote_key(&title), Self::outcome_content_tokens(&format!("{title} {inv}")), s(&spec["detection_pattern"]).trim().to_ascii_lowercase());
            let (prev_cmd, prev_data) = self.db.all("select title, check_cmd, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by updated desc, id desc limit 200", &[]).into_iter().find_map(|r| {
                let (et, ed) = (s(&r["title"]), serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or(Value::Null));
                let hit = (!nt.is_empty() && Self::normalize_quote_key(&et) == nt) || (np.len() >= 8 && s(&ed["detection_pattern"]).trim().eq_ignore_ascii_case(&np)) || { let etoks = Self::outcome_content_tokens(&format!("{et} {}", s(&ed["invariant"]))); let d = new_toks.len().min(etoks.len()); d >= 3 && new_toks.intersection(&etoks).count() * 100 >= d * 72 };
                hit.then_some((s(&r["check_cmd"]), ed))
            }).unwrap_or_else(|| (String::new(), json!({})));
            let pick = |a: String, b: String| if !a.is_empty() { a } else { b };
            let (eff_pat, eff_up, eff_pop, eff_guard, eff_cmd) = (pick(s(&spec["detection_pattern"]).trim().into(), s(&prev_data["detection_pattern"]).trim().into()), pick(s(&spec["upstream_source"]).trim().into(), s(&prev_data["upstream_source"]).trim().into()), pick(s(&spec["population_audit_cmd"]).trim().into(), s(&prev_data["population_audit_cmd"]).trim().into()), pick(s(&spec["prevention_guard"]).trim().into(), s(&prev_data["prevention_guard"]).trim().into()), pick(s(&spec["check_cmd"]).trim().into(), prev_cmd));
            let ncat = |r: &str| { let l = r.trim().to_ascii_lowercase(); matches!(l.as_str(), "code_pattern" | "upstream_generator" | "shared_ui_surface" | "algorithmic_rule" | "data_or_model_eval").then_some(l).unwrap_or_default() };
            let raw_cat = pick(ncat(&s(&spec["category"])), ncat(&s(&prev_data["category"])));
            let eff_cat = if !raw_cat.is_empty() { raw_cat } else if !eff_up.is_empty() { "upstream_generator".into() } else if !eff_pat.is_empty() { "code_pattern".into() } else { String::new() };
            Self::validate_bug_class_completeness(&json!({"invariant": if inv.len() >= s(&prev_data["invariant"]).len() { inv } else { s(&prev_data["invariant"]) }, "category": eff_cat, "detection_pattern": eff_pat, "upstream_source": eff_up, "population_audit_cmd": eff_pop, "prevention_guard": eff_guard}), &eff_cmd)?;
            if touched && !preserve_existing {
                let eff_diff = self.resolve_task_diff_for_hardcode_check(agent, caller_agent, tid, item);
                if let Some(hc_msg) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&eff_diff) {
                    let has_sweep = !Self::merge_str_lists(&[&prev_data["sibling_sweep"], &spec["sibling_sweep"]], 24, 180, false).is_empty() && (!eff_guard.is_empty() || !eff_cmd.is_empty());
                    if Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, out, item) && !has_sweep && !Self::diff_has_regression_guard(&eff_diff) {
                        return Err(format!("Single-item hardcode gate: {hc_msg} Sweep sibling occurrences (record non-empty `bug_class.sibling_sweep` + `prevention_guard`) and/or add a regression test in the diff — or explain why a one-off override is genuinely required via `not_a_bug_class_reason`."));
                    }
                }
            }
            return Ok(());
        }
        if !raw_no_bc.trim().is_empty() { Self::validate_not_a_bug_class_reason(&raw_no_bc)?; return Ok(()); }
        if !touched || preserve_existing || !Self::end_task_client_supports_field(item, "bug_class", Self::CURRENT_END_TASKS_SCHEMA_VER) { return Ok(()); }
        let eff_diff = self.resolve_task_diff_for_hardcode_check(agent, caller_agent, tid, item);
        if let Some(hc_msg) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&eff_diff) {
            if Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, out, item) && !Self::diff_has_regression_guard(&eff_diff) {
                return Err(format!("Bug-fix generalization gate (Single-item hardcode gate): {hc_msg} Sweep sibling occurrences (provide `bug_class` with `sibling_sweep` + `prevention_guard`) and/or add a regression test in the diff — or pass a concrete `not_a_bug_class_reason` if genuinely one-off."));
            }
        }
        if !already_recorded && Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, out, item) {
            return Err(Self::missing_bug_class_err(&s(&row["title"])));
        }
        Ok(())
    }

    pub(crate) fn apply_bug_class_on_task_done(&self, agent: i64, caller_agent: i64, tid: i64, row: &Value, item: &Value, out: &str, entry: &mut Value) -> Result<(), String> {
        let (has_bc, raw_no_bc) = (item["bug_class"].is_object(), s(&item["not_a_bug_class_reason"]));
        let (touched, quote, already_recorded) = self.bug_class_gate_state(agent, caller_agent, tid, row, item);
        if !has_bc && raw_no_bc.trim().is_empty() && !touched { return Ok(()); }
        let (proj, folder) = self.task_project_and_folder(tid);
        if touched && entry["kept_outcome"] != true {
            let eff_diff = self.resolve_task_diff_for_hardcode_check(agent, caller_agent, tid, item);
            if let Some(h) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&eff_diff) {
                entry["generalization_warning"] = json!(h);
                entry["generalization_hint"] = json!(h);
                self.log(agent, tid, 0, "warning", &h);
            }
        }
        if has_bc {
            let saved = self.upsert_bug_class(&item["bug_class"], &proj, &folder, tid, "end_tasks.bug_class", true)?;
            let mut bc = json!({"id":saved["id"],"scope":saved["scope"],"deduplicated":saved["deduplicated"]});
            if saved["sweep"].is_object() {
                bc["scanned_projects"] = saved["sweep"]["scanned_projects"].clone();
                bc["affected_projects"] = saved["sweep"]["affected_projects"].clone();
            }
            if let Some(pr) = crate::hive::rule_proposals::maybe_stage_from_bug_class(self, &item["bug_class"], &s(&saved["scope"]), tid) {
                entry["proposed_rule"] = json!({"id": pr["id"], "status": "proposed", "dry_run_summary": pr["dry_run"]["summary"]});
            }
            entry["bug_class"] = bc;
            return Ok(());
        }
        if !raw_no_bc.trim().is_empty() {
            entry["not_a_bug_class_reason"] = json!(Self::validate_not_a_bug_class_reason(&raw_no_bc)?);
            return Ok(());
        }
        if touched && entry["kept_outcome"] != true && !already_recorded {
            if let Some(h) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&s(&item["outcome_diff"])) {
                entry["generalization_hint"] = json!(h);
            }
            if Self::is_bug_fix_task_classification(&s(&row["title"]), &quote, out, item) {
                if !Self::end_task_client_supports_field(item, "bug_class", Self::CURRENT_END_TASKS_SCHEMA_VER) {
                    let warn = Self::legacy_schema_skew_msg(tid);
                    self.log(agent, tid, 0, "warning", &warn);
                    entry["warning"] = json!(warn);
                    entry["schema_skew_degraded"] = json!(true);
                    return Ok(());
                }
                return Err(Self::missing_bug_class_err(&s(&row["title"])));
            }
        }
        Ok(())
    }

    pub(crate) fn handle_bug_class_object_tool(&self, a: &Value) -> Result<String, String> {
        let (act, tid) = (s(&a["action"]).trim().to_string(), a["_origin_task_id"].as_i64().unwrap_or(0));
        let (proj, folder) = self.task_project_and_folder(tid);
        if act == "put" && a["data"].is_object() && !s(&a["data"]["invariant"]).trim().is_empty() && !s(&a["title"]).trim().is_empty() {
            let mut spec = a["data"].clone();
            if let Some(m) = spec.as_object_mut() {
                m.insert("title".into(), json!(s(&a["title"])));
                for k in ["scope", "check_cmd"] {
                    if !s(&a[k]).trim().is_empty() { m.insert(k.into(), json!(s(&a[k]))); }
                }
            }
            let src = s(&a["source"]);
            let saved = self.upsert_bug_class(&spec, &proj, &folder, tid, if src.trim().is_empty() { "objects(kind='bug_class')" } else { src.trim() }, true)?;
            let mut obj = saved["object"].clone();
            obj["deduplicated"] = saved["deduplicated"].clone();
            if saved["sweep"].is_object() { obj["sweep"] = saved["sweep"].clone(); }
            return Ok(obj.to_string());
        }
        let mut obj = if act == "update" { ops::update_object(self, a["id"].as_i64().ok_or("give object id")?, a)? } else { ops::put_object(self, a)? };
        let oid = obj["id"].as_i64().unwrap_or(0);
        if oid > 0 && (s(&obj["scope"]).eq_ignore_ascii_case("global") || obj["data"]["applies_globally"] == true) {
            let sw = self.sweep_sibling_projects_for_bug_class(oid, &proj, &folder);
            if sw["scanned_projects"].as_u64().unwrap_or(0) > 0 { obj["sweep"] = sw; }
        }
        Ok(obj.to_string())
    }
}
