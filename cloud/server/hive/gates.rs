//! Completion verification gates, TurnEvidence tracking, prompt instruction assembly, and post-turn recovery.

use super::{
    ended, runner, Engine, Hive, TurnEvidence, AGY_PLANNER, CLAUDE_PLANNER, PLANNER_MODEL,
    RECHECK, VM_NOTES,
};
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

pub(super) fn gate_completion(end: &Value, ev: &TurnEvidence) -> Option<(&'static str, String)> {
    if end["done"] != true {
        return None;
    }
    if s(&end["outcome"]).trim().is_empty() {
        return Some((
            "done:true empty outcome",
            "You ended with done=true and an empty outcome. Verify the deliverable and state the exact verified outcome.".into(),
        ));
    }
    if let Some(err) = &ev.last_failed {
        return Some((
            "done:true unrecovered failure",
            format!("Last action failed ({err}) with no verifying step afterward. Verify recovery, then end again."),
        ));
    }
    if ev.edited {
        return Some((
            "done:true unverified edit",
            "Files were edited without a verifying command/check afterward. Verify it, then end again.".into(),
        ));
    }
    None
}

pub(super) fn format_memory_hit(m: &Value) -> String {
    let mid = m["id"].as_i64().map(|n| if n > 0 { format!("[M{n}] ") } else { String::new() }).unwrap_or_default();
    match s(&m["tier"]).as_str() {
        "profile" => format!("- {mid}[{}] {}: {}\n", { let c = s(&m["category"]); if c.is_empty() { "profile".into() } else { c } }, s(&m["key"]), short(&s(&m["value"]), 200)),
        "contact" => format!("- {mid}[contact] {} ({}, {}): {}\n", s(&m["name"]), s(&m["relation"]), s(&m["email"]), short(&s(&m["notes"]), 160)),
        "playbook" => format!("- {mid}[playbook] {} ({}): {}\n", s(&m["host"]), s(&m["title"]), short(&s(&m["steps"]), 200)),
        "action_default" => format!("- [default:{}] {}: {}\n", { let sc = s(&m["scope"]); if sc.is_empty() { "general".into() } else { sc } }, s(&m["title"]), short(&s(&m["value"]), 220)),
        _ => String::new(),
    }
}

pub(super) fn active_session_state(hive: &Hive, nodes: &[String], site: &str, app: &str, folder: &str, proj: &str) -> (usize, String) {
    let eff_proj = ops::resolve_project(hive, folder, proj);
    let objs: Vec<Value> = ops::list_objects(hive, "session_state", "", "", "", 20)
        .into_iter()
        .filter(|o| !matches!(s(&o["status"]).as_str(), "done" | "archived" | "deleted"))
        .filter(|o| {
            let sc = s(&o["scope"]);
            sc.trim().is_empty() || crate::db::scope_applies(&sc, nodes, site, app, folder, &eff_proj)
        })
        .take(6)
        .collect();
    let mut out = String::new();
    for o in &objs {
        let d = if o["data"].as_object().is_none_or(|m| m.is_empty()) {
            String::new()
        } else {
            format!(": {}", short(&o["data"].to_string(), 240))
        };
        out += &format!("- {}{d}\n", s(&o["title"]));
    }
    (objs.len(), out)
}

impl Hive {
    pub(super) fn instructions(&self, task: &Value) -> String {
        let nodes = self.task_kinds(task);
        let req =
            self.db.get("select * from requests where id=?", args!(task["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (proj, site, app, folder) =
            (s(&task["project"]).trim().to_string(), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]));
        let mut t = format!(
            "{}\n\nTask #{} {}\nOwner words: \"{}\"\nRequest (from {}): {}\n",
            self.prompt("worker").unwrap_or_default(),
            task["id"],
            s(&task["title"]),
            s(&task["quote"]),
            s(&req["node"]),
            s(&req["text"])
        );
        if !proj.is_empty() {
            t += &format!("Project: {proj}\n");
        }
        for e in self.db.all(
            "select who,text from log where task_id=? and who in ('owner','orchestrator') order by id",
            args!(task["id"].clone()),
        ) {
            t += &format!(
                "\n{} follow-up: {}\n",
                if e["who"] == "owner" { "Owner" } else { "Orchestrator" },
                s(&e["text"])
            );
        }
        for m in self.db.all(
            "select from_task, kind, text from messages where to_task=? and kind!='inbox' order by id limit 10",
            args!(task["id"].clone()),
        ) {
            t += &format!("\nHandoff [{}] from #{}: {}\n", s(&m["kind"]), m["from_task"], s(&m["text"]));
        }
        if !ctx.as_object().is_none_or(|o| o.is_empty()) {
            t += &format!("Context: {ctx}\n");
        }
        let dev_edit = s(&ctx["edit_on_device"]);
        if !dev_edit.is_empty() && !folder.is_empty() {
            t += &format!("Workspace on owner's {dev_edit}: edit files and run commands directly inside `{folder}` via `{dev_edit}_shell`, `{dev_edit}_get_file`, and `{dev_edit}_put_file` (workspace stays on the owner's device unless explicitly transferred to the VM).\n");
        }
        if ctx["approved_draft"] == true {
            t += "Write-only delegated execution: the owner already reviewed and approved this exact draft/action upfront so they never have to unblock distracting sites on their own devices. Execute it directly via connected Cloud VM / browser / vault tools without redundant confirmation (use `request_help(kind=\"rescue\")` only if 2FA/CAPTCHA blocks you), verify delivery, and report the confirmation link or receipt.\n";
        }
        if !proj.is_empty() {
            if let Some(sum) = self
                .db
                .get("select summary from projects where lower(slug)=lower(?)", args!(proj.clone()))
                .map(|r| s(&r["summary"]))
                .filter(|x| !x.is_empty())
            {
                t += &format!("\nProject summary: {sum}\n");
            }
            for r in self.db.all("select id, title, outcome from tasks where lower(project)=lower(?) and status='done' and id!=? order by id desc limit 2", args!(proj.clone(), task["id"].clone())).iter().rev() {
                t += &format!("- Done #{} {}: {}\n", r["id"], s(&r["title"]), short(&s(&r["outcome"]), 240));
            }
        }
        t += "\nUse `memory`, `history`, `handoff` (action='list'|'send'), `ui` (live HTML task dashboard / shareable apps), `request_help` on demand.\n";
        let prompt_low = format!("{} {} {} {}", s(&task["title"]), s(&task["quote"]), s(&req["text"]), proj).to_lowercase();
        let target_path = if !folder.trim().is_empty() {
            folder.clone()
        } else if !proj.is_empty() {
            self.db.get("select path from projects where lower(slug)=lower(?)", args!(proj.clone()))
                .map(|r| s(&r["path"])).unwrap_or_default()
        } else {
            String::new()
        };
        let scoped_rules = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
        let (rules, rule_ids) = hive_protocol::rules::select_context_rules(&scoped_rules, "task_start", &target_path, &prompt_low, true, 900);
        if !rule_ids.is_empty() {
            ops::record_rule_exposures(self, &rule_ids);
        }
        if !rules.is_empty() {
            t += &format!("\nRules (cite `[R<id>]` in your verified outcome ONLY when a rule actually shaped your decision):\n{rules}\n");
        }
        let mem_hits = crate::memory::search(&self.db, &format!("{} {} {}", s(&task["title"]), s(&task["quote"]), proj), "", 5);
        let mids: Vec<i64> = mem_hits.iter().filter_map(|m| m["id"].as_i64()).collect();
        if !mem_hits.is_empty() {
            crate::memory::record_exposures(&self.db, &mids);
            t += "\nRelevant memory (cite `[M<id>]` or call `memory(action='ack')` ONLY when it genuinely guided your decision):\n";
            for m in &mem_hits { t += &format_memory_hit(m); }
        }
        let (ss_count, ss_text) = active_session_state(self, &nodes, &site, &app, &folder, &proj);
        if ss_count > 0 { t += &format!("\nActive session constraints (`session_state`):\n{ss_text}"); }
        let (tid, aid) = (task["id"].as_i64().unwrap_or(0), task["agent_id"].as_i64().unwrap_or(0));
        if tid > 0 || !rule_ids.is_empty() || !mids.is_empty() {
            let note = format!("rules:{}, memory:{}, session_state:{ss_count}", rule_ids.len(), mem_hits.len());
            ops::record_telemetry_event(self, tid, aid, "task_start", "shown", &rule_ids, &mids, &note);
        }
        if nodes.iter().any(|n| n == "browser") {
            let mut hosts: Vec<String> =
                (!site.is_empty()).then(|| crate::memory::normalize_host(&site)).into_iter().collect();
            for h in crate::memory::extract_hosts(&format!(
                "{} {} {}",
                s(&task["title"]),
                s(&task["quote"]),
                s(&req["text"])
            )) {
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
                t += &format!("\nVerified site playbook(s):\n{hint}\n");
            }
        }
        let fmaps = ops::list_objects(self, "feature_map", "", "", "", 8);
        let relevant_fmaps: Vec<Value> = fmaps.into_iter().filter(|o| {
            let sc = s(&o["scope"]);
            sc.is_empty() || crate::db::scope_applies(&sc, &nodes, &site, &app, &folder, &proj)
        }).take(4).collect();
        if !relevant_fmaps.is_empty() && (nodes.iter().any(|n| matches!(n.as_str(), "browser" | "mac" | "windows" | "hive")) || !folder.is_empty()) {
            t += "\nFeature Map (authoritative UI/module locations):\n";
            for fm in &relevant_fmaps {
                t += &format!("- {}: {}\n", s(&fm["title"]), short(&fm["data"].to_string(), 240));
            }
        }
        t += "\nWhere you work:\n";
        if nodes.iter().any(|n| n == "vm" || n == "hive") {
            t += &if self.repo.is_some() {
                VM_NOTES.into()
            } else {
                format!("- Shell. Shared files: {}.", self.state.join("files").display())
            };
            if !proj.is_empty() && self.project_dir(&proj).is_ok_and(|d| d.is_dir()) {
                t += &format!("\n- Synced project workspace (`{proj}`) is already checked out in your working directory ({}).", self.cwd(task).display());
            }
        }
        if nodes.iter().any(|n| n == "hive") {
            if let Some(repo) = &self.repo {
                t += &format!("\n- Hive repo at {}; lock files before editing, verify tests, then reinstall.", repo.display());
            }
        }
        for n in self.db.all("select kind, notes from nodes order by seen desc", &[]) {
            if nodes.contains(&s(&n["kind"])) && !s(&n["notes"]).is_empty() {
                t += &format!("\n- {}", s(&n["notes"]));
            }
        }
        t
    }

    pub(crate) fn record_evidence(&self, agent: i64, edited: bool, cmd: &str, failed: Option<String>) {
        if agent <= 0 {
            return;
        }
        let mut map = self.evidence.lock().unwrap();
        let ev = map.entry(agent).or_default();
        if edited {
            ev.edited = true;
        } else if let Some(e) = failed {
            ev.last_failed = Some(e);
        } else if hive_protocol::rules::is_verify_command(cmd) {
            ev.last_failed = None; ev.edited = false;
        } else if !cmd.is_empty() && ev.last_failed.as_deref().is_some_and(|prev| {
            let bin = |s: &str| s.trim().trim_start_matches("$ ").split_once("-lc ").map(|(_, r)| r.trim().trim_matches(&['\'', '"'][..])).unwrap_or(s.trim()).split_whitespace().next().unwrap_or("").to_ascii_lowercase();
            prev.starts_with(&format!("{cmd}:")) || (!bin(cmd).is_empty() && bin(cmd) == bin(prev)) || (!ev.edited && matches!(cmd, "ui" | "memory" | "objects"))
        }) {
            ev.last_failed = None;
        }
    }

    fn verify_diff_tier2(&self, cwd: &Path, base_ref: &str, title: &str, quote: &str) -> Result<(bool, String), String> {
        if self.is_stub() { return Ok((true, "stub".into())); }
        let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() };
        let mut diff = Command::new("git").args(["-C", &cwd.to_string_lossy(), "diff", ref_arg]).output().ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if let Ok(u) = Command::new("git").args(["-C", &cwd.to_string_lossy(), "ls-files", "--others", "--exclude-standard"]).output() {
            for rel in String::from_utf8_lossy(&u.stdout).lines().map(str::trim).filter(|s| !s.is_empty()).take(5) {
                if let Ok(body) = std::fs::read_to_string(cwd.join(rel)) {
                    diff.push_str(&format!("\n--- /dev/null\n+++ b/{rel}\n{}\n", short(&body, 2_000)));
                }
            }
        }
        if diff.trim().is_empty() { return Ok((true, "empty diff".into())); }
        let cur = self.engine_name();
        let eng = if std::env::var("HIVE_TEST_SELF_VERIFIER").is_ok() { self.engine.clone() } else {
            ["claude", "codex", "antigravity"].into_iter().filter(|&p| p != cur).chain(std::iter::once(cur))
                .find_map(|p| self.resolve_engine(p).ok()).ok_or_else(|| "no verifier engine available".to_string())?
        };
        let sel = match &eng { Engine::Codex { .. } => PLANNER_MODEL, Engine::Claude { .. } => CLAUDE_PLANNER, Engine::Antigravity { .. } => AGY_PLANNER };
        let schema = json!({"type":"object","additionalProperties":false,"required":["approve","issues"],"properties":{"approve":{"type":"boolean"},"issues":{"type":"string"}}});
        let input = format!("Task: {title}\nRequest: {}\n\nGit diff ({ref_arg}):\n{}", short(quote, 500), short(&diff, 12_000));
        let (v, _) = runner::plan(&eng, cwd, &self.state, runner::PlanOpts {
            prompt: "Read-only independent code reviewer. Check ONLY whether the diff satisfies the task safely without bugs, missing edge cases, or weakened tests. Return JSON {approve, issues}.",
            schema: &schema, input: &input, mcp_url: None, selection: sel, timeout_secs: 90, read_only: true,
        })?;
        Ok((v["approve"].as_bool().ok_or_else(|| "verifier omitted boolean `approve`".to_string())?, s(&v["issues"])))
    }

    pub(super) fn check_completion_gates(&self, agent: i64, task: i64, end: &Value) -> Result<String, (&'static str, String)> {
        let (edited, base_head) = {
            let ev = self.evidence.lock().unwrap().get(&agent).cloned().unwrap_or_default();
            if let Some(hit) = gate_completion(end, &ev) { return Err(hit); }
            (ev.edited, ev.base_head)
        };
        let base_ref = base_head.as_deref().unwrap_or("HEAD");
        let task_row = self.db.get("select * from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let req = self.db.get("select context from requests where id=?", args!(task_row["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let ctx_folder = s(&ctx["folder"]);
        let cwd = if !ctx_folder.trim().is_empty() && Path::new(ctx_folder.trim()).is_dir() { Path::new(ctx_folder.trim()).to_path_buf() } else { self.cwd(&task_row) };
        let cwd_str = cwd.to_string_lossy().into_owned();
        let is_git = Command::new("git").args(["-C", &cwd_str, "rev-parse", "--is-inside-work-tree"]).output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true");
        let diff_files = if is_git { hive_protocol::rules::diff_files_from(&cwd_str, base_ref) } else { vec![] };
        let is_external = s(&task_row["mode"]) == "external";
        if !is_external {
            if let Some(prot) = diff_files.iter().find(|f| hive_protocol::rules::is_protected_path(f)) {
                return Err(("protected path modified", format!("Blocked: protected file `{prot}` was modified (`SPECS.md` and `AGENTS.md` are human-owned). Revert changes to `{prot}` and verify again.")));
            }
        }
        let (nodes, site, app, folder, proj) = (self.task_kinds(&task_row), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]), s(&task_row["project"]));
        let prompt_low = format!("{} {} {}", s(&task_row["title"]), s(&task_row["quote"]), proj).to_lowercase();
        for r in ops::rules_for(self, &nodes, &site, &app, &folder, &proj) {
            let cmd = s(&r["check_cmd"]);
            if cmd.trim().is_empty() { continue; }
            if !hive_protocol::rules::when_matches(&r, "Stop", &cwd_str, &prompt_low) && !diff_files.iter().any(|f| hive_protocol::rules::when_matches(&r, "Stop", f, &prompt_low)) { continue; }
            let rid = r["id"].as_i64().unwrap_or(0);
            match hive_protocol::rules::run_check_cmd(&cmd, &cwd, 30) {
                Ok(()) => { self.log(agent, task, 0, "check", &format!("pass: R{rid} `{}`", short(cmd.trim(), 80))); ops::record_rule_acks(self, &[rid], true); ops::record_telemetry_event(self, task, agent, "check_cmd", "check", &[rid], &[], cmd.trim()); }
                Err(err) => {
                    self.log(agent, task, 0, "check", &format!("fail: R{rid} `{}`: {}", short(cmd.trim(), 80), short(&err, 240)));
                    ops::record_rule_acks(self, &[rid], false);
                    ops::record_telemetry_event(self, task, agent, "check_cmd", "fail", &[rid], &[], cmd.trim());
                    return Err(("check_cmd failed", format!("Rule R{rid} check_cmd (`{}`) failed:\n{err}\nFix the failure, verify, and end again.", short(cmd.trim(), 80))));
                }
            }
        }
        let (mut diff_stat, mut risk_tier) = (String::new(), 0u8);
        if is_git {
            if let Some(report) = hive_protocol::rules::bloat_report_from(&cwd_str, base_ref, 0, "") { return Err(("anti-bloat guard", report)); }
            if let Some(msg) = hive_protocol::rules::bugfix_test_gate(&cwd_str, &format!("{} {}", s(&task_row["title"]), s(&task_row["quote"])), false, base_ref) { return Err(("bugfix missing test", msg)); }
            let (tier, stat, tier_files) = hive_protocol::rules::diff_risk_tier_from(&cwd_str, base_ref);
            diff_stat = stat; risk_tier = tier;
            let only_human_specs = is_external && tier_files.iter().all(|f| hive_protocol::rules::is_protected_path(f));
            if tier == 2 && !only_human_specs && !self.evidence.lock().unwrap().get(&agent).is_some_and(|e| e.verifier_done) {
                match self.verify_diff_tier2(&cwd, base_ref, &s(&task_row["title"]), &s(&task_row["quote"])) {
                    Ok((true, _)) => { self.evidence.lock().unwrap().entry(agent).or_default().verifier_done = true; self.log(agent, task, 0, "check", "pass: verifier"); }
                    Ok((false, issues)) => { self.log(agent, task, 0, "check", &format!("fail: verifier: {}", short(&issues, 240))); return Err(("tier-2 verifier rejected", format!("Independent verifier rejected diff:\n{issues}\nFix these issues, verify, and end again."))); }
                    Err(err) => { self.log(agent, task, 0, "check", &format!("fail: verifier unavailable: {}", short(&err, 200))); return Err(("tier-2 verifier unavailable", format!("Independent Tier-2 verifier could not approve this sensitive diff ({err}). Fix or retry before marking done."))); }
                }
            }
        }
        let outcome_txt = s(&end["outcome"]);
        let cited_rules = hive_protocol::rules::extract_rule_citations(&outcome_txt);
        let cited_mems = hive_protocol::rules::extract_memory_citations(&outcome_txt);
        if !cited_rules.is_empty() || !cited_mems.is_empty() {
            ops::record_telemetry_event(self, task, agent, "end_turn", "ack", &cited_rules, &cited_mems, &short(&outcome_txt, 240));
        }
        if !cited_rules.is_empty() {
            ops::record_rule_acks(self, &cited_rules, true);
            self.log(agent, task, 0, "cite", &format!("Acknowledged rules: {}", cited_rules.iter().map(|id| format!("[R{id}]")).collect::<Vec<_>>().join(", ")));
        }
        if !cited_mems.is_empty() {
            crate::memory::record_acks(&self.db, &cited_mems, true);
            self.log(agent, task, 0, "cite", &format!("Acknowledged memory: {}", cited_mems.iter().map(|id| format!("[M{id}]")).collect::<Vec<_>>().join(", ")));
        }
        if (!diff_files.is_empty() || edited) && cited_rules.is_empty() && risk_tier == 2 {
            let ctx_rows = self.db.all("select text from log where task_id=? and who='context' order by id desc limit 10", args!(task));
            let active_ids: std::collections::HashSet<i64> = if ctx_rows.is_empty() { Default::default() } else { self.db.all("select id from rules where active=1", &[]).into_iter().filter_map(|r| r["id"].as_i64()).collect() };
            let mut injected: Vec<i64> = ctx_rows.into_iter().filter_map(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok())
                .flat_map(|v| v["rule_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect::<Vec<_>>())
                .filter(|id| *id > 0 && active_ids.contains(id)).collect();
            injected.sort_unstable(); injected.dedup();
            if !injected.is_empty() {
                self.log(agent, task, 0, "cite", &format!("warn: Tier-2 diff cited no [R<id>] provenance for active injected rules ({})", injected.iter().map(|id| format!("R{id}")).collect::<Vec<_>>().join(", ")));
            }
        }
        let view_missing = s(&task_row["view_html"]).trim().is_empty();
        let edited_work = !diff_files.is_empty() || edited;
        if !is_external && !self.is_stub() && (view_missing || edited_work) {
            let tool_calls = self.db.get("select count(*) as n from calls where agent_id=?", args!(agent)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
            if edited_work || (view_missing && tool_calls >= 2) {
                let mut m = self.evidence.lock().unwrap();
                let ev = m.entry(agent).or_default();
                if !ev.workspace_updated && !ev.workspace_nudged {
                    ev.workspace_nudged = true;
                    return Err((
                        if view_missing { "missing workspace" } else { "stale workspace" },
                        if view_missing {
                            "Publish a genuinely useful interactive Workspace via `ui(action=\"task_view\", idiom=..., controls=..., html=...)` with real live data, visual comparisons, media, or direct controls (never decorative summary boxes), then end again.".into()
                        } else {
                            "Your Workspace HTML is stale — refresh it via `ui(action=\"task_view\", idiom=..., controls=..., html=...)` with live data/controls reflecting your latest changes (never decorative summary boxes), then end again.".into()
                        },
                    ));
                }
            }
        }
        Ok(diff_stat)
    }

    pub(crate) fn needs_action_for(err: &str) -> &'static str {
        let low = err.to_ascii_lowercase();
        if ["cybersecurity risk", "flagged for possible", "content policy", "safety filter", "try rephrasing"].iter().any(|k| low.contains(k)) {
            "The provider's safety filter blocked that prompt phrasing — rephrase the request or switch provider and reply to retry."
        } else if ["limit", "quota", "429", "rate_limit", "overloaded", "billing"].iter().any(|k| low.contains(k)) {
            "Wait for the usage limit reset, switch model/provider, or reply to retry."
        } else if ["authentication", "unauthenticated", "unauthorized", "sign in", "logged out", "login", "401", "invalid token", "token expired", "api key"].iter().any(|k| low.contains(k)) {
            "Sign in to this provider again in Devices, or switch provider and reply to retry."
        } else {
            "Review the error above and reply to retry, switch model/provider, or drop this task."
        }
    }

    pub(crate) fn parse_resume_at(need: &str) -> Option<i64> {
        let rest = need.split_once("(at:")?.1;
        rest.split(')').next()?.trim().parse::<i64>().ok().filter(|&ms| ms > 0)
    }

    pub(crate) fn parse_quota_reset_secs(err: &str, now_ms: i64) -> Option<u64> {
        let low = err.to_ascii_lowercase();
        if !["limit", "quota", "429", "rate_limit", "overloaded", "usage limit", "5-hour"].iter().any(|k| low.contains(k)) { return None; }
        let (mut rel, bytes, mut i) = (0u64, low.as_bytes(), 0usize);
        while i < bytes.len() {
            if !bytes[i].is_ascii_digit() { i += 1; continue; }
            let start = i; while i < bytes.len() && bytes[i].is_ascii_digit() { i += 1; }
            let n = low[start..i].parse::<u64>().unwrap_or(0);
            let mut j = i; while j < bytes.len() && bytes[j] == b' ' { j += 1; }
            let rest = &low[j..];
            let alpha = |k: usize| rest.as_bytes().get(k).is_some_and(u8::is_ascii_alphabetic);
            if rest.starts_with("hr") || rest.starts_with("hour") || (rest.starts_with('h') && !alpha(1)) {
                if !low[..start].ends_with("5-") && !rest.starts_with("hour limit") { rel = rel.saturating_add(n.saturating_mul(3600)); }
            } else if rest.starts_with("min") || (rest.starts_with('m') && !alpha(1)) { rel = rel.saturating_add(n.saturating_mul(60)); }
            else if rest.starts_with("sec") || (rest.starts_with('s') && !alpha(1)) { rel = rel.saturating_add(n); }
        }
        if rel > 0 { return Some((rel + 60).clamp(60, 86_400)); }
        if let Some(secs) = Self::parse_month_date_secs(&low, now_ms) { return Some(secs); }
        if let Some(pos) = low.find("reset") {
            for tok in low[pos..].split(|c: char| !c.is_ascii_alphanumeric() && c != ':') {
                let (pm, am) = (tok.ends_with("pm"), tok.ends_with("am"));
                if !am && !pm { continue; }
                let (hh, mm) = match tok[..tok.len() - 2].split_once(':') { Some((h, m)) => (h.parse::<u64>().ok(), m.parse::<u64>().ok()), None => (tok[..tok.len() - 2].parse::<u64>().ok(), Some(0)) };
                if let (Some(mut h), Some(m)) = (hh, mm) {
                    if (1..=12).contains(&h) && m < 60 {
                        if pm && h != 12 { h += 12; } else if am && h == 12 { h = 0; }
                        let (tgt, cur) = (h * 3600 + m * 60, ((now_ms / 1000).rem_euclid(86_400)) as u64);
                        return Some(((if tgt > cur { tgt - cur } else { 86_400 - cur + tgt }) + 60).clamp(60, 86_400));
                    }
                }
            }
        }
        Some(1800)
    }

    fn parse_month_date_secs(low: &str, now_ms: i64) -> Option<u64> {
        const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
        let toks: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric() && c != ':').filter(|t| !t.is_empty()).collect();
        let now_s = now_ms / 1000;
        let cur_year = { let z = now_s.div_euclid(86_400) + 719_468; let era = z.div_euclid(146_097); let doe = (z - era * 146_097) as u64; let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; (yoe as i64) + era * 400 };
        for i in 0..toks.len() {
            let Some(m) = MONTHS.iter().position(|p| toks[i].starts_with(p)).map(|idx| (idx + 1) as i64) else { continue };
            let day_s = toks.get(i + 1)?.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            let Ok(d) = day_s.parse::<i64>() else { continue };
            if !(1..=31).contains(&d) { continue; }
            let (mut y, mut k) = (cur_year, i + 2);
            if let Some(yr) = toks.get(k).and_then(|t| t.parse::<i64>().ok()).filter(|&n| (2024..=2100).contains(&n)) { y = yr; k += 1; }
            let (mut h, mut min) = (0i64, 0i64);
            if let Some(tt) = toks.get(k) {
                let (t_ampm, next_ampm) = (if tt.ends_with("pm") || tt.ends_with("am") { Some(&tt[tt.len() - 2..]) } else { None }, toks.get(k + 1).copied().filter(|&x| x == "am" || x == "pm"));
                let core = if t_ampm.is_some() { &tt[..tt.len() - 2] } else { *tt };
                if let Some((hs, ms)) = core.split_once(':') {
                    if let (Ok(mut hv), Ok(mv)) = (hs.parse::<i64>(), ms.parse::<i64>()) {
                        if mv < 60 && hv <= 23 {
                            match t_ampm.or(next_ampm) { Some("pm") if hv < 12 => hv += 12, Some("am") if hv == 12 => hv = 0, _ => {} }
                            h = hv; min = mv;
                        }
                    }
                }
            }
            let (yy, mp) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
            let era = yy.div_euclid(400);
            let yoe = (yy - era * 400) as u64;
            let doy = ((153 * mp as u64 + 2) / 5) + (d as u64) - 1;
            let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
            let target = (era * 146_097 + doe as i64 - 719_468) * 86_400 + h * 3600 + min * 60;
            if target > now_s + 60 { return Some(((target - now_s) as u64 + 60).clamp(60, 7 * 86_400)); }
        }
        None
    }

    fn quota_failover_provider(&self, task: i64) -> Option<&'static str> {
        let cur = self.db.get("select provider from tasks where id=?", args!(task)).map(|r| s(&r["provider"])).unwrap_or_default();
        let cur_id = self.resolve_engine(&cur).map(|e| Self::engine_id(&e)).unwrap_or(self.engine_name());
        let recent = self.db.get("select count(*) as n from log where task_id=? and who='hive' and text like 'Auto-switched provider%' and at>?", args!(task, now() - 900_000)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        if recent >= 2 { return None; }
        self.fallback_provider(cur_id)
    }

    pub(super) fn personal_audit_depth_gap(&self, agent: i64, task: i64) -> Option<(usize, usize, String)> {
        if self.is_stub() { return None; }
        let row = self.db.get("select request_id, at from tasks where id=?", args!(task))?;
        let rid = row["request_id"].as_i64().unwrap_or(0);
        let ctx: Value = self.db.get("select context from requests where id=?", args!(rid))
            .and_then(|r| serde_json::from_str(&s(&r["context"])).ok())
            .unwrap_or(Value::Null);
        let depth = s(&ctx["personal_audit_depth"]);
        if depth.trim().is_empty() { return None; }
        // Respect explicit owner stop/wrap-up follow-ups.
        if self.db.all("select text from log where task_id=? and who='owner' order by id desc limit 4", args!(task))
            .iter().skip(1).any(|r| {
                let low = s(&r["text"]).to_ascii_lowercase();
                ["stop", "wrap up", "enough", "finish now", "cancel"].iter().any(|k| low.contains(k))
            }) {
            return None;
        }
        let waves_done = self.db.get("select count(*) as n from log where task_id=? and who='gate' and text like 'audit depth wave%'", args!(task))
            .and_then(|r| r["n"].as_i64()).unwrap_or(0).max(0) as usize;
        let log_actions = self.db.get("select count(*) as n from log where task_id=? and who in ('tool','command','subagent')", args!(task))
            .and_then(|r| r["n"].as_i64()).unwrap_or(0).max(0) as usize;
        let call_actions = self.db.get("select count(*) as n from calls where agent_id=? or agent_id in (select id from agents where task_id=?)", args!(agent, task))
            .and_then(|r| r["n"].as_i64()).unwrap_or(0).max(0) as usize;
        let excluded: Vec<String> = ctx["personal_audit_exclude"].as_array().into_iter().flatten()
            .filter_map(|v| v.as_str().map(str::to_string)).collect();
        hive_protocol::rules::eval_personal_audit_depth_gap(&depth, waves_done, log_actions + call_actions, &excluded)
    }

    fn goal_nudge_cap(&self, task: i64) -> usize {
        let rid = self.db.get("select request_id from tasks where id=?", args!(task)).and_then(|r| r["request_id"].as_i64()).unwrap_or(0);
        let depth = self.db.get("select context from requests where id=?", args!(rid))
            .and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok())
            .map(|c| s(&c["personal_audit_depth"])).unwrap_or_default();
        if depth.trim().is_empty() { 12 } else { hive_protocol::rules::personal_audit_depth_targets(&depth).3 }
    }

    pub(super) fn is_goal_task(&self, task: i64) -> bool {
        let Some(row) = self.db.get("select request_id, title, quote from tasks where id=?", args!(task)) else { return false };
        if s(&row["title"]).to_ascii_lowercase().contains("/goal") || s(&row["quote"]).to_ascii_lowercase().contains("/goal") { return true; }
        let rid = row["request_id"].as_i64().unwrap_or(0);
        if rid > 0 && self.db.get("select text, context from requests where id=?", args!(rid)).is_some_and(|req| s(&req["text"]).to_ascii_lowercase().contains("/goal") || serde_json::from_str::<Value>(&s(&req["context"])).ok().is_some_and(|c| c["goal"] == true)) { return true; }
        self.db.get("select 1 from log where task_id=? and who='owner' and lower(text) like '%/goal%' limit 1", args!(task)).is_some()
    }

    pub(super) fn schedule_quota_resume(self: &Arc<Self>, task: i64, wait_secs: u64) {
        if self.is_stub() { return; }
        let me = self.clone();
        std::thread::spawn(move || {
            let mut left = wait_secs;
            while left > 0 {
                let step = left.min(60); std::thread::sleep(std::time::Duration::from_secs(step)); left -= step;
                if !me.db.get("select status from tasks where id=?", args!(task)).is_some_and(|r| s(&r["status"]) == "queued") { return; }
            }
            if me.db.get("select status from tasks where id=?", args!(task)).is_some_and(|r| s(&r["status"]) == "queued") {
                let _ = me.message_task(task, 0, "Quota limit reset window reached — continue your /goal right where you left off.", "orchestrator");
            }
        });
    }

    pub(super) fn after_turn(self: &Arc<Self>, agent: i64, task: i64, status: &str, err: Option<&str>) {
        if status == "interrupted" { return; }
        let t = self.db.get("select status from tasks where id=?", args!(task)).map(|r| s(&r["status"])).unwrap_or_default();
        let end = self.last.lock().unwrap().remove(&agent).and_then(|m| ended(&m));
        if t != "working" {
            self.db.run("update agents set status=?, updated=? where id=?", args!(if t == "done" { "done" } else { "idle" }, now(), agent));
            self.bump(); return;
        }
        let is_goal = self.is_goal_task(task);
        let total_tokens = self.db.usage_for(agent).and_then(|u| u["total"].as_i64()).unwrap_or(0);
        let gate = end.as_ref().filter(|e| e["done"] == true).map(|e| self.check_completion_gates(agent, task, e));
        match (end, gate) {
            (Some(_), Some(Err((tag, mut msg)))) => {
                let (rejections, same_twice) = {
                    let mut m = self.evidence.lock().unwrap(); let ev = m.entry(agent).or_default();
                    ev.gate_rejections = ev.gate_rejections.saturating_add(1);
                    let same = ev.last_gate_tag == tag && ev.gate_rejections >= 2;
                    ev.last_gate_tag = tag.into(); (ev.gate_rejections, same)
                };
                self.log(agent, task, 0, "gate", tag);
                if rejections >= 3 || (!is_goal && total_tokens > 600_000) {
                    let why = short(&msg, 600);
                    let need = if !is_goal && total_tokens > 600_000 { "Agent exceeded 600k token limit while failing completion gate; inspect output and reply to retry or drop." } else { "3 completion gate attempts failed; fix the failing check or reply to retry/drop." };
                    self.mark_needs(agent, task, &why, need);
                    self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
                    self.evidence.lock().unwrap().remove(&agent);
                } else {
                    if same_twice { msg = format!("Attack the Premise: two attempts failed the same gate — stop patching symptoms and challenge the underlying assumption.\n\n{msg}"); }
                    self.spawn_turn(agent, msg);
                }
            }
            (Some(e), None) if e["done"] != true && (is_goal || total_tokens <= 600_000) && (self.rechecked.lock().unwrap().insert(agent) || is_goal) => {
                let goal_n = if is_goal { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c } else { 0 };
                let low = format!("{} {}", s(&e["why"]), s(&e["need"])).to_ascii_lowercase();
                let human_only = ["sign in", "password", "2fa", "billing", "credit card", "biometric", "approval"].iter().any(|k| low.contains(k));
                let cap = self.goal_nudge_cap(task) as u32;
                if is_goal && (human_only || goal_n > cap) { let _ = self.finish(agent, task, &e); }
                else {
                    self.log(agent, task, 0, "gate", if is_goal { "goal continue" } else { "done:false recheck" });
                    self.spawn_turn(agent, if is_goal { "Goal mode (/goal) is active — never stop early. Record what you proved or ruled out, pick a genuinely new concrete angle, verify formally, and keep going." } else { RECHECK }.into());
                }
            }
            (Some(e), Some(Ok(diff_stat))) => {
                if let Some((wave, min_waves, directive)) = self.personal_audit_depth_gap(agent, task) {
                    self.log(agent, task, 0, "gate", &format!("audit depth wave {wave}/{min_waves}"));
                    self.spawn_turn(agent, directive);
                } else {
                    if !diff_stat.is_empty() { self.log(agent, task, 0, "diff", &diff_stat); }
                    self.nudges.lock().unwrap().remove(&agent);
                    let _ = self.finish(agent, task, &e);
                }
            }
            (Some(e), None) if self.finish(agent, task, &e) => {}
            _ if err.is_some_and(|e| !e.trim().is_empty()) => {
                let why = short(err.unwrap().trim(), 600);
                let low_err = why.to_ascii_lowercase();
                let bad_turn_state = low_err.contains("invalid_argument") || low_err.contains("code 400") || low_err.contains("thought_signature") || (why.contains("ActiveTurnOutputSchemaMismatch") && self.db.get("select thread from agents where id=?", args!(agent)).is_some_and(|r| !s(&r["thread"]).is_empty()));
                if bad_turn_state {
                    self.db.run("update agents set thread=NULL where id=?", args!(agent));
                    let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
                    let cap = if is_goal { 6 } else { 2 };
                    if n <= cap {
                        self.log(agent, task, 0, "hive", &format!("Provider rejected turn state ({}) — auto-recovering cleanly in a fresh thread (attempt {n}/{cap}).", short(&why, 120)));
                        self.spawn_turn(agent, "Your previous provider turn hit an API 400 / invalid-argument or thread-schema error (often from a large parallel tool batch or context limit). You are now in a fresh thread — inspect what you already saved in Hive (`objects`/`memory`/files) and continue right where you left off in smaller batches (≤4 tool calls per turn) without duplicating saved items.".into());
                        self.bump(); return;
                    }
                }
                if is_goal {
                    if let Some(wait_secs) = Self::parse_quota_reset_secs(&why, now()) {
                        if let Some(next_prov) = self.quota_failover_provider(task) {
                            let row = self.db.get("select provider, effort from tasks where id=?", args!(task)).unwrap_or(json!({}));
                            let cur_lbl = { let p = s(&row["provider"]); crate::setup::label(if p.is_empty() { self.engine_name() } else { &p }) };
                            self.db.run("update tasks set status='queued', updated=? where id=? and status!='dropped'", args!(now(), task));
                            if let Ok(sw) = self.update_task_config(task, &json!({"provider": next_prov, "effort": s(&row["effort"]), "resume": true})) {
                                let nl = crate::setup::label(next_prov);
                                let note = format!("Auto-switched provider from {cur_lbl} to {nl} ({}) after quota limit ({why}). Switch back anytime from the model menu.", s(&sw["model"]));
                                self.db.run("update tasks set progress=?, updated=? where id=?", args!(format!("[failover] Switched to {nl} after {cur_lbl} quota limit"), now(), task));
                                self.log(agent, task, 0, "hive", &note);
                                self.bump(); return;
                            }
                        }
                        let wait_lbl = if wait_secs >= 172_800 { format!("{}d", wait_secs.div_ceil(86_400)) } else if wait_secs >= 7200 { format!("{}h", wait_secs.div_ceil(3600)) } else { format!("{}m", wait_secs.div_ceil(60)) };
                        let resume_at = now() + (wait_secs as i64) * 1000;
                        self.db.run("update tasks set status='queued', why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
                            args!(why.clone(), format!("Switch provider/model below to retry now, or auto-resuming in {wait_lbl} (at:{resume_at})"), format!("[queued] Quota limit reached — auto-resuming in {wait_lbl}"), now(), task));
                        self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                        self.log(agent, task, 0, "hive", &format!("Quota limit reached ({why}). Goal mode scheduled auto-resume in {wait_lbl}."));
                        self.schedule_quota_resume(task, wait_secs); self.bump(); return;
                    }
                    let low = why.to_ascii_lowercase();
                    if ["stream disconnected", "request blocked", "connection reset", "unexpected eof", "timed out", "502", "503", "504"].iter().any(|k| low.contains(k)) {
                        let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
                        if n <= 12 {
                            let wait_secs = (n.min(5) as u64) * 120;
                            let (mins, resume_at) = (wait_secs.div_ceil(60), now() + (wait_secs as i64) * 1000);
                            if low.contains("request blocked") || n >= 2 { self.db.run("update agents set thread=NULL where id=?", args!(agent)); }
                            self.db.run("update tasks set status='queued', why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
                                args!(why.clone(), format!("Transient provider stream drop — auto-retrying in {mins}m (at:{resume_at})"), format!("[queued] Provider stream dropped — retrying in {mins}m"), now(), task));
                            self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                            self.log(agent, task, 0, "hive", &format!("Transient stream error ({why}). Goal mode retrying in {mins}m (attempt {n}/12)."));
                            self.schedule_quota_resume(task, wait_secs); self.bump(); return;
                        }
                    }
                }
                self.mark_needs(agent, task, &why, Self::needs_action_for(&why));
            }
            _ => {
                let n = { let mut m = self.nudges.lock().unwrap(); let e = m.entry(agent).or_insert(0); *e += 1; *e };
                if n <= (if is_goal { 8 } else { 2 }) && (is_goal || total_tokens <= 600_000) {
                    self.log(agent, task, 0, "gate", "missing structured end_turn");
                    self.spawn_turn(agent, "The task isn't finished and you didn't say why you stopped and what you need. Keep going.".into());
                } else {
                    let words = self.db.get("select text from log where agent_id=? and who in ('agent','hive','progress','command') and trim(text)!='' order by id desc limit 1", args!(agent)).map(|r| s(&r["text"])).unwrap_or_default();
                    let why = if words.trim().is_empty() { "Agent exited 3 times without producing output or calling end_turn.".into() } else { format!("Agent stopped 3 times without finishing: {}", short(words.trim(), 500)) };
                    self.mark_needs(agent, task, &why, "Check provider sign-in/usage limits in Devices, or reply to retry, switch model, or drop.");
                }
            }
        }
        self.bump();
    }

    fn mark_needs(&self, agent: i64, task: i64, why: &str, need: &str) {
        self.db.run(
            "update tasks set status='needs', why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
            args!(why, need, format!("[needs] {}", short(why, 220)), now(), task),
        );
        self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
    }

}
