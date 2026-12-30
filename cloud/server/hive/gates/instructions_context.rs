//! Context brief, scoped rules, playbooks, workspace notes, and follow-up rule injection.
use super::prompt_parsing::{active_session_state, is_owner_followup_turn, unwrap_owner_body};
use super::super::{Hive, VM_NOTES};
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

impl Hive {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn append_instructions_context(
        &self,
        t: &mut String,
        task: &Value,
        req: &Value,
        nodes: &[String],
        site: &str,
        app: &str,
        folder: &str,
        proj: &str,
        is_subagent: bool,
    ) {
        let aid_for_tasks = task["agent_id"].as_i64().unwrap_or(0);
        let tid_for_subs = task["id"].as_i64().unwrap_or(0);
        if let Some(signin) = self.autonomous_signin_guidance() {
            *t += &format!("\n{signin}");
        }
        let followups: String = self
            .db
            .all("select text from log where task_id=? and who='owner' order by id desc limit 6", args!(task["id"].clone()))
            .into_iter()
            .map(|r| s(&r["text"]))
            .collect::<Vec<_>>()
            .join(" ");
        let prompt_low = format!("{} {} {} {} {}", s(&task["title"]), s(&task["quote"]), s(&req["text"]), followups, proj).to_lowercase();
        let target_path = if !folder.trim().is_empty() {
            folder.to_string()
        } else if !proj.is_empty() {
            self.db
                .get("select path from projects where lower(slug)=lower(?)", args!(proj))
                .map(|r| s(&r["path"]))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let scoped_rules = ops::rules_for(self, nodes, site, app, folder, proj);
        let (rules, rule_ids) = hive_protocol::rules::select_context_rules(&scoped_rules, "task_start", &target_path, &prompt_low, true, 3200);
        if !rule_ids.is_empty() {
            ops::record_rule_exposures(self, &rule_ids);
        }
        if !rules.is_empty() {
            *t += &format!("\nRules (disclose via structured `influences` ONLY when a rule actually shaped your decision — never mention raw `R<id>`/`M<id>`/`#<id>` in owner-facing text):\n{rules}\n");
        }
        if !is_subagent {
            if let Some(cue) = hive_protocol::rules::verifiers::detect_durable_rule_cue(&s(&req["text"])) {
                *t += &format!("Durable rule cue detected ({cue}): save this standing preference via `add_tasks.rules` or `add_rule` (default `folder:<cwd>`; ask before `scope=\"\"`) before finishing.\n");
            } else if let Some(hint) = self.recurring_workflow_preference_hint(&s(&req["text"]), aid_for_tasks, tid_for_subs, folder, proj) {
                *t += &format!("{hint}\n");
            }
        }
        let brief = crate::hive::brief::compile_context_brief(self, &target_path, proj, None);
        let mids: Vec<i64> = brief["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
        let brief_txt = s(&brief["brief_text"]);
        if !brief_txt.is_empty() {
            if !mids.is_empty() {
                crate::memory::record_exposures(&self.db, &mids);
            }
            *t += &format!("\n{brief_txt}\n");
        }
        if !brief_txt.contains("Learned playbooks:") {
            let pb = crate::hive::brief::format_scoped_playbooks_block(self, nodes, site, app, &target_path, proj, 4);
            if !pb.is_empty() {
                *t += &format!("\n{pb}\n");
            }
        }
        if !is_subagent {
            if let Some(pf) = hive_protocol::rules::preflight_alignment_guidance(&prompt_low, !target_path.is_empty()) {
                *t += &format!("\n{pf}\n");
            }
        }
        let (ss_count, ss_text) = active_session_state(self, nodes, site, app, folder, proj);
        if ss_count > 0 {
            *t += &format!("\nActive session constraints (`session_state`):\n{ss_text}");
        }
        if tid_for_subs > 0 || !rule_ids.is_empty() || !mids.is_empty() {
            let note = format!(
                "rules:{}, brief_mems:{}, brief_tok:{}, session_state:{ss_count}",
                rule_ids.len(),
                mids.len(),
                brief["token_estimate"].as_i64().unwrap_or(0)
            );
            ops::record_telemetry_event(self, tid_for_subs, aid_for_tasks, "task_start", "shown", &rule_ids, &mids, &note);
        }
        if nodes.iter().any(|n| n == "browser") {
            let mut hosts: Vec<String> = (!site.is_empty()).then(|| crate::memory::normalize_host(site)).into_iter().collect();
            for h in crate::memory::extract_hosts(&format!("{} {} {}", s(&task["title"]), s(&task["quote"]), s(&req["text"]))) {
                if !hosts.contains(&h) {
                    hosts.push(h);
                }
            }
            let mut pbs = Vec::new();
            for h in hosts {
                for p in crate::memory::playbooks_for_host(&self.db, &h) {
                    if !pbs.iter().any(|m: &Value| m["id"] == p["id"]) {
                        pbs.push(p);
                    }
                }
            }
            let hint = crate::memory::format_playbooks_hint(&pbs);
            if !hint.is_empty() {
                *t += &format!("\nVerified site playbook(s):\n{hint}\n");
            }
        }
        let fmaps = ops::list_objects(self, "feature_map", "", "", "", 8);
        let relevant_fmaps: Vec<Value> = fmaps
            .into_iter()
            .filter(|o| {
                let sc = s(&o["scope"]);
                sc.is_empty() || crate::db::scope_applies(&sc, nodes, site, app, folder, proj)
            })
            .take(4)
            .collect();
        if !relevant_fmaps.is_empty() && (nodes.iter().any(|n| matches!(n.as_str(), "browser" | "mac" | "windows" | "hive")) || !folder.is_empty()) {
            *t += "\nFeature Map (authoritative UI/module locations):\n";
            for fm in &relevant_fmaps {
                *t += &format!("- {}: {}\n", s(&fm["title"]), short(&fm["data"].to_string(), 240));
            }
        }
        *t += "\nWhere you work:\n";
        if nodes.iter().any(|n| n == "vm" || n == "hive") {
            *t += &if self.repo.is_some() {
                VM_NOTES.into()
            } else {
                format!("- Shell. Shared files: {}.", self.state.join("files").display())
            };
            if !proj.is_empty() && self.project_dir(proj).is_ok_and(|d| d.is_dir()) {
                *t += &format!("\n- Synced project workspace (`{proj}`) is already checked out in your working directory ({}).", self.cwd(task).display());
            }
        }
        if nodes.iter().any(|n| n == "hive") {
            if let Some(repo) = &self.repo {
                *t += &format!("\n- Hive repo at {}; lock files before editing, verify tests, then reinstall.", repo.display());
            }
        }
        let mut seen_notes = std::collections::HashSet::new();
        for n in self.db.all("select kind, notes from nodes order by seen desc", &[]) {
            let note = s(&n["notes"]);
            if nodes.iter().any(|k| k == &s(&n["kind"])) && !note.is_empty() && seen_notes.insert((s(&n["kind"]), note.clone())) {
                *t += &format!("\n- {note}");
            }
        }
        let vitals_line = self.vitals_brief_line();
        if !vitals_line.is_empty() {
            *t += &format!("\n\n{vitals_line}");
        }
    }

    pub(in crate::hive) fn with_followup_rules(&self, task: &Value, sys: &str, text: &str) -> String {
        let nodes = self.task_kinds(task);
        let req = self.db.get("select * from requests where id=?", args!(task["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (proj, site, raw_app, raw_folder) = (s(&task["project"]).trim().to_string(), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]));
        let folder = if !raw_folder.trim().is_empty() {
            raw_folder
        } else if nodes.iter().any(|n| n == "hive") {
            self.repo.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            String::new()
        };
        let (prompt_low, app) = (text.to_ascii_lowercase(), raw_app);
        let target_path = if !folder.trim().is_empty() {
            folder.clone()
        } else if !proj.is_empty() {
            self.db.get("select path from projects where lower(slug)=lower(?)", args!(proj.clone())).map(|r| s(&r["path"])).unwrap_or_default()
        } else {
            String::new()
        };
        let scoped_rules = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
        let (_, matched_ids) = hive_protocol::rules::select_context_rules(&scoped_rules, "on_prompt", &target_path, &prompt_low, false, 900);
        let edited_paths: Vec<String> = {
            let aid = task["agent_id"].as_i64().unwrap_or(0);
            if aid > 0 { self.current_evidence(aid).edited_files.into_iter().collect() } else { Vec::new() }
        };
        let jit_extra = if !edited_paths.is_empty() {
            let mut st = std::collections::HashSet::new();
            hive_protocol::rules::match_native_jit_rules(&scoped_rules, &edited_paths, "edit_file", "", true, &mut st)
        } else {
            Vec::new()
        };
        let mut add_lines: Vec<String> = Vec::new();
        let mut add_ids: Vec<i64> = Vec::new();
        for r in scoped_rules.iter().chain(jit_extra.iter()) {
            let id = r["id"].as_i64().unwrap_or(0);
            if id <= 0 || add_ids.contains(&id) || (!matched_ids.contains(&id) && !jit_extra.iter().any(|j| j["id"].as_i64() == Some(id))) {
                continue;
            }
            if sys.contains(&format!("- R{id} ")) {
                continue;
            }
            let sc = s(&r["scope"]);
            let line = if sc.trim().is_empty() { format!("- R{id} {}", s(&r["text"])) } else { format!("- R{id} [{sc}] {}", s(&r["text"])) };
            add_ids.push(id);
            add_lines.push(line);
            if add_lines.len() >= 4 {
                break;
            }
        }
        let cue_note = is_owner_followup_turn(text)
            .then(|| {
                let body = unwrap_owner_body(text, false).unwrap_or(text);
                hive_protocol::rules::verifiers::detect_durable_rule_cue(body)
                    .map(|cue| format!("[Durable rule cue detected ({cue}): save this standing preference via `add_tasks.rules` or `add_rule` (default `folder:<cwd>`; ask before `scope=\"\"`) and confirm the saved R<id>.]"))
                    .or_else(|| self.recurring_workflow_preference_hint(body, task["agent_id"].as_i64().unwrap_or(0), task["id"].as_i64().unwrap_or(0), &folder, &proj).map(|h| format!("[{h}]")))
            })
            .flatten();
        let (vitals_alert, clock_line) = (self.vitals_alerts_only_brief(), self.owner_device_clock_line());
        if add_lines.is_empty() && cue_note.is_none() && vitals_alert.is_empty() && clock_line.is_none() {
            return text.to_string();
        }
        let mut prefix = Vec::new();
        if let Some(clk) = clock_line { prefix.push(format!("[{clk}]")); }
        if !vitals_alert.is_empty() { prefix.push(vitals_alert); }
        if let Some(c) = cue_note { prefix.push(c); }
        if !add_lines.is_empty() {
            ops::record_rule_exposures(self, &add_ids);
            let (tid, aid) = (task["id"].as_i64().unwrap_or(0), task["agent_id"].as_i64().unwrap_or(0));
            ops::record_telemetry_event(self, tid, aid, "on_prompt", "shown", &add_ids, &[], &format!("followup_rules:{}", add_ids.len()));
            prefix.push(format!("[Relevant owner rules for this follow-up:\n{}\n]", add_lines.join("\n")));
        }
        format!("{}\n\n{text}", prefix.join("\n\n"))
    }
}
