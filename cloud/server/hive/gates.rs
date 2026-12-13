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

const LIFE_KERNEL: &str = "\nLife & Behavioral Science JIT Kernel (notes/diaries/habits/sleep/focus): Output 1–3 tiny `objects(kind=\"nudge\", status=\"open\")` (title ≤12 words, `data`: `{why, action: calendar_block|reminder|focus_rule|task|collapse_notes}`) — zero long essays, zero streak guilt. Read `life_pulse` + `calendar_sync`: schedule analytic work in peak alertness and creative exploration in off-peak troughs; cut social jetlag. Prefer `focus_rule` (`page_code` feed-strip + 10s pause) and Calendar blocks over nag timers; archive originals on `collapse_notes`.\n";

pub(super) fn life_kernel_for(text: &str) -> &'static str {
    let low = text.to_ascii_lowercase();
    const CUES: &[&str] = &["reflect", "diary", "diaries", "habit", "sleep", "screen time", "screentime", "nudge", "circadian", "life_pulse", "calendar_sync", "time block", "focus_rule", "distract", "tiktok", "instagram", "shorts", "my notes"];
    if CUES.iter().any(|c| low.contains(c)) { LIFE_KERNEL } else { "" }
}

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
    match s(&m["tier"]).as_str() {
        "profile" => format!("- [profile] {}: {}\n", s(&m["key"]), short(&s(&m["value"]), 200)),
        "contact" => format!(
            "- [contact] {} ({}, {}): {}\n",
            s(&m["name"]), s(&m["relation"]), s(&m["email"]), short(&s(&m["notes"]), 160)
        ),
        "playbook" => format!("- [playbook] {} ({}): {}\n", s(&m["host"]), s(&m["title"]), short(&s(&m["steps"]), 200)),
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
            ops::record_rule_telemetry(self, &rule_ids, true);
        }
        if !rules.is_empty() {
            t += &format!("\nRules (cite `[R<id>]` when enforcing):\n{rules}\n");
        }
        let mem_hits = crate::memory::search(&self.db, &format!("{} {} {}", s(&task["title"]), s(&task["quote"]), proj), "", 3);
        if !mem_hits.is_empty() {
            t += "\nRelevant memory:\n";
            for m in &mem_hits {
                t += &format_memory_hit(m);
            }
        }
        let (ss_count, ss_text) = active_session_state(self, &nodes, &site, &app, &folder, &proj);
        if ss_count > 0 {
            t += &format!("\nActive session constraints (`session_state`):\n{ss_text}");
        }
        let tid = task["id"].as_i64().unwrap_or(0);
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if tid > 0 || !rule_ids.is_empty() {
            let note = format!("rules:{}, memory:{}, session_state:{ss_count}", rule_ids.len(), mem_hits.len());
            ops::record_context_inject(self, tid, aid, "task_start", &rule_ids, &note);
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
        t += life_kernel_for(&prompt_low);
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
            ev.last_failed = None;
            ev.edited = false;
        } else if !cmd.is_empty() && ev.last_failed.as_deref().is_some_and(|e| e.starts_with(&format!("{cmd}:"))) {
            ev.last_failed = None;
        }
    }

    fn verify_diff_tier2(&self, cwd: &Path, base_ref: &str, title: &str, quote: &str) -> Result<(bool, String), String> {
        if self.is_stub() {
            return Ok((true, "stub".into()));
        }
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
        if diff.trim().is_empty() {
            return Ok((true, "empty diff".into()));
        }
        let cur = self.engine_name();
        let eng = if std::env::var("HIVE_TEST_SELF_VERIFIER").is_ok() {
            self.engine.clone()
        } else {
            ["claude", "codex", "antigravity"]
                .into_iter()
                .filter(|&p| p != cur)
                .chain(std::iter::once(cur))
                .find_map(|p| self.resolve_engine(p).ok())
                .ok_or_else(|| "no verifier engine available".to_string())?
        };
        let sel = match &eng {
            Engine::Codex { .. } => PLANNER_MODEL,
            Engine::Claude { .. } => CLAUDE_PLANNER,
            Engine::Antigravity { .. } => AGY_PLANNER,
        };
        let schema = json!({
            "type": "object", "additionalProperties": false, "required": ["approve", "issues"],
            "properties": {"approve": {"type": "boolean"}, "issues": {"type": "string"}}
        });
        let input = format!("Task: {title}\nRequest: {}\n\nGit diff ({ref_arg}):\n{}", short(quote, 500), short(&diff, 12_000));
        let (v, _) = runner::plan(
            &eng,
            cwd,
            &self.state,
            runner::PlanOpts {
                prompt: "Read-only independent code reviewer. Check ONLY whether the diff satisfies the task safely without bugs, missing edge cases, or weakened tests. Return JSON {approve, issues}.",
                schema: &schema,
                input: &input,
                mcp_url: None,
                selection: sel,
                timeout_secs: 90,
                read_only: true,
            },
        )?;
        let approve = v["approve"].as_bool().ok_or_else(|| "verifier omitted boolean `approve`".to_string())?;
        Ok((approve, s(&v["issues"])))
    }

    pub(super) fn check_completion_gates(&self, agent: i64, task: i64, end: &Value) -> Result<String, (&'static str, String)> {
        let (edited, base_head) = {
            let m = self.evidence.lock().unwrap();
            let ev = m.get(&agent).cloned().unwrap_or_default();
            if let Some(hit) = gate_completion(end, &ev) {
                return Err(hit);
            }
            (ev.edited, ev.base_head)
        };
        let base_ref = base_head.as_deref().unwrap_or("HEAD");
        let task_row = self.db.get("select * from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let req = self.db.get("select context from requests where id=?", args!(task_row["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let ctx_folder = s(&ctx["folder"]);
        let cwd = if !ctx_folder.trim().is_empty() && Path::new(ctx_folder.trim()).is_dir() {
            Path::new(ctx_folder.trim()).to_path_buf()
        } else {
            self.cwd(&task_row)
        };
        let cwd_str = cwd.to_string_lossy().into_owned();
        let is_git = Command::new("git")
            .args(["-C", &cwd_str, "rev-parse", "--is-inside-work-tree"])
            .output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true");
        let diff_files: Vec<String> = if is_git {
            hive_protocol::rules::diff_files_from(&cwd_str, base_ref)
        } else {
            vec![]
        };
        let is_external = s(&task_row["mode"]) == "external";
        if !is_external {
            if let Some(prot) = diff_files.iter().find(|f| hive_protocol::rules::is_protected_path(f)) {
                return Err((
                    "protected path modified",
                    format!("Blocked: protected file `{prot}` was modified (`SPECS.md` and `AGENTS.md` are human-owned). Revert changes to `{prot}` and verify again."),
                ));
            }
        }
        let (nodes, site, app, folder, proj) = (
            self.task_kinds(&task_row), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]), s(&task_row["project"]),
        );
        let prompt_low = format!("{} {} {}", s(&task_row["title"]), s(&task_row["quote"]), proj).to_lowercase();
        for r in ops::rules_for(self, &nodes, &site, &app, &folder, &proj) {
            let cmd = s(&r["check_cmd"]);
            if cmd.trim().is_empty() {
                continue;
            }
            let matches_when = hive_protocol::rules::when_matches(&r, "Stop", &cwd_str, &prompt_low)
                || diff_files.iter().any(|f| hive_protocol::rules::when_matches(&r, "Stop", f, &prompt_low));
            if !matches_when {
                continue;
            }
            let rid = r["id"].as_i64().unwrap_or(0);
            match hive_protocol::rules::run_check_cmd(&cmd, &cwd, 30) {
                Ok(()) => {
                    self.log(agent, task, 0, "check", &format!("pass: R{rid} `{}`", short(cmd.trim(), 80)));
                    ops::record_rule_telemetry(self, &[rid], true);
                }
                Err(err) => {
                    self.log(agent, task, 0, "check", &format!("fail: R{rid} `{}`: {}", short(cmd.trim(), 80), short(&err, 240)));
                    ops::record_rule_telemetry(self, &[rid], false);
                    return Err((
                        "check_cmd failed",
                        format!("Rule R{rid} check_cmd (`{}`) failed:\n{err}\nFix the failure, verify, and end again.", short(cmd.trim(), 80)),
                    ));
                }
            }
        }
        let (mut diff_stat, mut risk_tier) = (String::new(), 0u8);
        if is_git {
            if let Some(report) = hive_protocol::rules::bloat_report_from(&cwd_str, base_ref, 0, "") {
                return Err(("anti-bloat guard", report));
            }
            if let Some(msg) = hive_protocol::rules::bugfix_test_gate(
                &cwd_str,
                &format!("{} {}", s(&task_row["title"]), s(&task_row["quote"])),
                false,
                base_ref,
            ) {
                return Err(("bugfix missing test", msg));
            }
            let (tier, stat, tier_files) = hive_protocol::rules::diff_risk_tier_from(&cwd_str, base_ref);
            diff_stat = stat;
            risk_tier = tier;
            let only_human_specs = is_external && tier_files.iter().all(|f| hive_protocol::rules::is_protected_path(f));
            let need_verifier = tier == 2 && !only_human_specs && !self.evidence.lock().unwrap().get(&agent).is_some_and(|e| e.verifier_done);
            if need_verifier {
                match self.verify_diff_tier2(&cwd, base_ref, &s(&task_row["title"]), &s(&task_row["quote"])) {
                    Ok((true, _)) => {
                        self.evidence.lock().unwrap().entry(agent).or_default().verifier_done = true;
                        self.log(agent, task, 0, "check", "pass: verifier");
                    }
                    Ok((false, issues)) => {
                        self.log(agent, task, 0, "check", &format!("fail: verifier: {}", short(&issues, 240)));
                        return Err((
                            "tier-2 verifier rejected",
                            format!("Independent verifier rejected diff:\n{issues}\nFix these issues, verify, and end again."),
                        ));
                    }
                    Err(err) => {
                        self.log(agent, task, 0, "check", &format!("fail: verifier unavailable: {}", short(&err, 200)));
                        return Err((
                            "tier-2 verifier unavailable",
                            format!("Independent Tier-2 verifier could not approve this sensitive diff ({err}). Fix or retry before marking done."),
                        ));
                    }
                }
            }
        }
        if !diff_files.is_empty() || edited {
            let ctx_rows = self.db.all("select text from log where task_id=? and who='context' order by id desc limit 10", args!(task));
            let active_ids: std::collections::HashSet<i64> = if ctx_rows.is_empty() {
                Default::default()
            } else {
                self.db.all("select id from rules where active=1", &[]).into_iter().filter_map(|r| r["id"].as_i64()).collect()
            };
            let mut injected: Vec<i64> = ctx_rows
                .into_iter()
                .filter_map(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok())
                .flat_map(|v| v["rule_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect::<Vec<_>>())
                .filter(|id| *id > 0 && active_ids.contains(id))
                .collect();
            injected.sort_unstable();
            injected.dedup();
            if !injected.is_empty() {
                let cited = hive_protocol::rules::extract_rule_citations(&s(&end["outcome"]));
                if !cited.is_empty() {
                    let tags: Vec<String> = cited.iter().map(|id| format!("[R{id}]")).collect();
                    self.log(agent, task, 0, "cite", &format!("Cited rules in outcome: {}", tags.join(", ")));
                } else if risk_tier == 2 {
                    let tags: Vec<String> = injected.iter().map(|id| format!("R{id}")).collect();
                    self.log(agent, task, 0, "cite", &format!("warn: Tier-2 diff cited no [R<id>] provenance for active injected rules ({})", tags.join(", ")));
                }
            }
        }
        Ok(diff_stat)
    }

    fn needs_action_for(err: &str) -> &'static str {
        let low = err.to_ascii_lowercase();
        if ["limit", "quota", "429", "rate_limit", "overloaded", "billing"].iter().any(|k| low.contains(k)) {
            "Wait for the usage limit reset, switch model/provider, or reply to retry."
        } else if ["auth", "login", "sign in", "unauthorized", "401", "token", "expired", "api key"].iter().any(|k| low.contains(k)) {
            "Sign in to this provider again in Devices, or switch provider and reply to retry."
        } else {
            "Review the error above and reply to retry, switch model/provider, or drop this task."
        }
    }

    pub(super) fn after_turn(self: &Arc<Self>, agent: i64, task: i64, status: &str, err: Option<&str>) {
        // The caller that interrupted this turn owns the replacement/drop state.
        // A superseded turn must not mark the new turn idle or consume its result.
        if status == "interrupted" {
            return;
        }
        let t = self
            .db
            .get("select status from tasks where id=?", args!(task))
            .map(|r| s(&r["status"]))
            .unwrap_or_default();
        let end = self.last.lock().unwrap().remove(&agent).and_then(|m| ended(&m));
        if t != "working" {
            self.db.run(
                "update agents set status=?, updated=? where id=?",
                args!(if t == "done" { "done" } else { "idle" }, now(), agent),
            );
            self.bump();
            return;
        }
        let total_tokens = self.db.usage_for(agent).and_then(|u| u["total"].as_i64()).unwrap_or(0);
        let gate = end.as_ref().filter(|e| e["done"] == true).map(|e| self.check_completion_gates(agent, task, e));
        match (end, gate) {
            (Some(_), Some(Err((tag, mut msg)))) => {
                let (rejections, same_twice) = {
                    let mut m = self.evidence.lock().unwrap();
                    let ev = m.entry(agent).or_default();
                    ev.gate_rejections = ev.gate_rejections.saturating_add(1);
                    let same = ev.last_gate_tag == tag && ev.gate_rejections >= 2;
                    ev.last_gate_tag = tag.into();
                    (ev.gate_rejections, same)
                };
                self.log(agent, task, 0, "gate", tag);
                if rejections >= 3 || total_tokens > 600_000 {
                    let why = short(&msg, 600);
                    let need = if total_tokens > 600_000 {
                        "Agent exceeded 600k token limit while failing completion gate; inspect output and reply to retry or drop."
                    } else {
                        "3 completion gate attempts failed; fix the failing check or reply to retry/drop."
                    };
                    self.mark_needs(agent, task, &why, need);
                    self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
                    self.evidence.lock().unwrap().remove(&agent);
                } else {
                    if same_twice {
                        msg = format!("Attack the Premise: two attempts failed the same gate — stop patching symptoms and challenge the underlying assumption.\n\n{msg}");
                    }
                    self.spawn_turn(agent, msg);
                }
            }
            (Some(e), None) if e["done"] != true && total_tokens <= 600_000 && self.rechecked.lock().unwrap().insert(agent) => {
                self.log(agent, task, 0, "gate", "done:false recheck");
                self.spawn_turn(agent, RECHECK.into());
            }
            (Some(e), Some(Ok(diff_stat))) => {
                if !diff_stat.is_empty() {
                    self.log(agent, task, 0, "diff", &diff_stat);
                }
                let _ = self.finish(agent, task, &e);
            }
            (Some(e), None) if self.finish(agent, task, &e) => {}
            _ if err.is_some_and(|e| !e.trim().is_empty()) => {
                let why = short(err.unwrap().trim(), 600);
                let need = Self::needs_action_for(&why);
                self.mark_needs(agent, task, &why, need);
            }
            _ => {
                let n = {
                    let mut m = self.nudges.lock().unwrap();
                    let e = m.entry(agent).or_insert(0);
                    *e += 1;
                    *e
                };
                if n <= 2 && total_tokens <= 600_000 {
                    self.log(agent, task, 0, "gate", "missing structured end_turn");
                    self.spawn_turn(
                        agent,
                        "The task isn't finished and you didn't say why you stopped and what you need. Keep going."
                            .into(),
                    );
                } else {
                    let words = self
                        .db
                        .get(
                            "select text from log where agent_id=? and who in ('agent','hive','progress','command') and trim(text)!='' order by id desc limit 1",
                            args!(agent),
                        )
                        .map(|r| s(&r["text"]))
                        .unwrap_or_default();
                    let why = if words.trim().is_empty() {
                        "Agent exited 3 times without producing output or calling end_turn.".into()
                    } else {
                        format!("Agent stopped 3 times without finishing: {}", short(words.trim(), 500))
                    };
                    let need = "Check provider sign-in/usage limits in Devices, or reply to retry, switch model, or drop.";
                    self.mark_needs(agent, task, &why, need);
                }
            }
        }
        self.bump();
    }

    fn mark_needs(&self, agent: i64, task: i64, why: &str, need: &str) {
        self.db.run(
            "update tasks set status='needs', why=?, need=?, progress=?, updated=? where id=?",
            args!(why, need, format!("[needs] {}", short(why, 220)), now(), task),
        );
        self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
    }

}
