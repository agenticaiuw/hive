//! Completion verification gates, TurnEvidence tracking, prompt instruction assembly, and post-turn recovery.

use super::{
    ended, runner, Hive, TurnEvidence,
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
    if let Some(prompt) = &ev.needs_add_task {
        return Some((
            "done:true untracked prompt",
            format!("You ended with done=true without recording the owner's latest request via `add_tasks` (\"{prompt}\"). Record it with `add_tasks`, verify/close it via `end_tasks`, then end again."),
        ));
    }
    None
}

fn strip_owner_rule_header(text: &str) -> &str {
    let mut body = text.trim();
    for header in [
        "[Active owner rules you MUST obey on this turn:",
        "[Relevant owner rules for this follow-up:",
    ] {
        if body.starts_with(header) {
            if let Some((_, rest)) = body.split_once("\n]\n") {
                body = rest.trim();
            }
        }
    }
    body
}

pub(super) fn is_owner_followup_turn(text: &str) -> bool {
    let body = strip_owner_rule_header(text);
    body.starts_with("Message from owner:") || body.starts_with("Owner follow-up:")
}

pub(super) fn extract_substantive_owner_prompt(text: &str, require_owner_prefix: bool) -> Option<String> {
    let mut body = strip_owner_rule_header(text);
    let has_owner_prefix = if let Some(rest) = body.strip_prefix("Message from owner:") {
        body = rest.trim();
        true
    } else if let Some(rest) = body.strip_prefix("Owner follow-up:") {
        body = rest.trim();
        true
    } else {
        false
    };
    if require_owner_prefix && !has_owner_prefix {
        return None;
    }
    if body.is_empty() {
        return None;
    }
    let skip_prefixes = [
        "You are a Hive worker",
        "Message from orchestrator:",
        "Orchestrator follow-up:",
        "Check-in on ",
        "Watchdog check-in",
        "Quick check-in:",
        "Approved & running ",
        "Owner APPROVED approval ",
        "Owner DENIED approval ",
        "Owner IGNORED approval ",
        "Owner COMPLETED ",
        "Clarification selected:",
        "The task isn't finished",
        "Your previous provider turn",
        "Quota limit reset window reached",
        "Goal mode (/goal)",
        "Attack the Premise:",
        "Hive task tracker:",
        "Unfinished tracked tasks remain",
        "You ended with done=true",
        "Last action failed",
        "Files were edited without",
        "Your Workspace HTML is stale",
        "Blocked:",
        "<SYSTEM_MESSAGE>",
        "<CONTEXT_SUMMARY>",
        "Wait — check your work",
    ];
    if skip_prefixes.iter().any(|p| body.starts_with(p)) {
        return None;
    }
    let clean = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.len() < 10 || clean.split_whitespace().count() < 2 {
        return None;
    }
    Some(short(&clean, 140))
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

pub(super) fn is_bg_service_task(task: &Value, ctx: &Value) -> bool {
    let title_low = s(&task["title"]).trim().to_ascii_lowercase();
    title_low == "life coach"
        || title_low.starts_with("life coach lookup")
        || title_low.starts_with("life coach device check")
        || title_low.starts_with("index my life")
        || title_low.starts_with("learn about me")
        || !s(&ctx["personal_audit_mode"]).trim().is_empty()
        || !s(&ctx["personal_audit_depth"]).trim().is_empty()
}

impl Hive {
    pub(super) fn instructions(&self, task: &Value) -> String {
        let nodes = self.task_kinds(task);
        let req =
            self.db.get("select * from requests where id=?", args!(task["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (proj, site, raw_app, raw_folder) =
            (s(&task["project"]).trim().to_string(), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]));
        let folder = if !raw_folder.trim().is_empty() {
            raw_folder.clone()
        } else if nodes.iter().any(|n| n == "hive") {
            self.repo.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            String::new()
        };
        let mut t = format!(
            "{}\n\nTask #{} {}\nOwner words: \"{}\"\nRequest (from {}): {}\n",
            self.prompt_for("worker", &nodes),
            task["id"],
            s(&task["title"]),
            s(&task["quote"]),
            s(&req["node"]),
            s(&req["text"])
        );
        if !proj.is_empty() {
            t += &format!("Project: {proj}\n");
        }
        let mut fups: Vec<(String, String)> = self
            .db
            .all(
                "select who,text from log where task_id=? and who in ('owner','orchestrator') order by id",
                args!(task["id"].clone()),
            )
            .into_iter()
            .map(|e| (if e["who"] == "owner" { "Owner" } else { "Orchestrator" }.to_string(), s(&e["text"])))
            .collect();
        // Keep newest follow-ups completely intact (never silently drop the tail of the latest owner turn when history is long).
        let mut kept = Vec::new();
        let mut fup_chars = 0usize;
        for (idx, item) in fups.drain(..).rev().enumerate() {
            let len = item.1.chars().count();
            if idx == 0 || fup_chars + len <= 40_000 {
                fup_chars += len;
                kept.push(item);
            } else if idx < 12 && fup_chars < 44_000 {
                let s_txt = short(&item.1, 600);
                fup_chars += s_txt.chars().count();
                kept.push((item.0, s_txt));
            }
        }
        kept.reverse();
        for (who_lbl, txt) in kept {
            t += &format!("\n{who_lbl} follow-up: {txt}\n");
        }
        let aid_for_tasks = task["agent_id"].as_i64().unwrap_or(0);
        if aid_for_tasks > 0 {
            let open_items = self.db.all(
                "select id, title, status from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued') order by id",
                args!(aid_for_tasks),
            );
            if !open_items.is_empty() {
                t += "\nOpen tracked tasks for this session (close each via `end_tasks` once verified):\n";
                for it in &open_items {
                    t += &format!("- #{} [{}] {}\n", it["id"], s(&it["status"]), s(&it["title"]));
                }
            }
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
        let is_subagent = ctx["parent_task_id"].as_i64().unwrap_or(0) > 0
            || ctx["monitor_task"].as_i64().unwrap_or(0) > 0
            || !s(&ctx["handoff_from"]).trim().is_empty()
            || s(&task["mode"]) == "subagent"
            || (aid_for_tasks > 0 && self.db.get("select coalesce(role,'') as r from agents where id=?", args!(aid_for_tasks)).is_some_and(|r| s(&r["r"]) == "subagent"));
        t += &super::model_routing::build_runtime_model_guidance(self, task, is_subagent);
        if !is_subagent {
            let aid_nm = task["agent_id"].as_i64().unwrap_or(0);
            if aid_nm > 0 && self.db.get("select coalesce(session_title,'') as st from agents where id=?", args!(aid_nm)).is_some_and(|r| s(&r["st"]).trim().is_empty()) {
                t += "Session identity: this Agent Session does not have a clean session name yet — pass a concise 2-4 word noun-phrase `session_title` (describing this session's role/workspace, e.g. 'Hive Core', 'Glyph Studio', NEVER an imperative task sentence starting with Fix/Add/Explain/Switch) on your first `report_progress` or `end_turn`.\n";
            }
        }
        if is_subagent {
            t += "\nSubagent tracking: this subagent ALREADY IS a single tracked task in the Subagents tab — do NOT call `add_tasks` for internal implementation, testing, or verification steps. Finish and report your verified deliverable via `end_turn` (1-3 short scannable visible lines + visible screenshots/links above `<details>`). `memory`, `history`, `get_rules`/`add_rule`, `handoff`, `ui`, and `request_help` are available on demand.\n";
        } else {
            t += "\nUse `add_tasks`/`start_tasks`/`end_tasks` (1:1 owner-prompt grounding: every `add_tasks` item MUST correspond to a discrete ask in the owner's prompt with a required verbatim owner `quote` — NEVER invent subtasks for internal implementation, experiment, wave, or testing phases in `add_tasks`, use `spawn_subagent(title, prompt, provider, model, effort)` for parallel workstreams instead; declare `depends_on`/`writes`/`reads` broadly for shared files, UI components, schemas, build/deploy outputs, or prerequisites; start every non-dependent task immediately in parallel via `spawn_subagent`; keep `end_tasks` outcomes to 1-3 short scannable visible lines + visible screenshots/links above `<details>`, using `<details>` only for genuinely long secondary technical reference), `memory`, `history`, `get_rules`/`add_rule`, `handoff` (action='list'|'send'), `ui` (live HTML workspace/apps), `request_help` on demand.\n";
        }
        let followups: String = self.db.all(
            "select text from log where task_id=? and who='owner' order by id desc limit 6",
            args!(task["id"].clone()),
        ).into_iter().map(|r| s(&r["text"])).collect::<Vec<_>>().join(" ");
        let prompt_low = format!("{} {} {} {} {}", s(&task["title"]), s(&task["quote"]), s(&req["text"]), followups, proj).to_lowercase();
        let app = raw_app.clone();
        let target_path = if !folder.trim().is_empty() {
            folder.clone()
        } else if !proj.is_empty() {
            self.db.get("select path from projects where lower(slug)=lower(?)", args!(proj.clone()))
                .map(|r| s(&r["path"])).unwrap_or_default()
        } else {
            String::new()
        };
        let scoped_rules = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
        let (rules, rule_ids) = hive_protocol::rules::select_context_rules(&scoped_rules, "task_start", &target_path, &prompt_low, true, 3200);
        if !rule_ids.is_empty() {
            ops::record_rule_exposures(self, &rule_ids);
        }
        if !rules.is_empty() {
            t += &format!("\nRules (cite `[R<id>]` in your verified outcome ONLY when a rule actually shaped your decision):\n{rules}\n");
        }
        let brief = crate::db::brief::compile_context_brief(self, &target_path, &proj, None);
        let mids: Vec<i64> = brief["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
        let brief_txt = s(&brief["brief_text"]);
        if !brief_txt.is_empty() {
            if !mids.is_empty() { crate::memory::record_exposures(&self.db, &mids); }
            t += &format!("\n{brief_txt}\n");
        }
        let (ss_count, ss_text) = active_session_state(self, &nodes, &site, &app, &folder, &proj);
        if ss_count > 0 { t += &format!("\nActive session constraints (`session_state`):\n{ss_text}"); }
        let (tid, aid) = (task["id"].as_i64().unwrap_or(0), task["agent_id"].as_i64().unwrap_or(0));
        if tid > 0 || !rule_ids.is_empty() || !mids.is_empty() {
            let note = format!("rules:{}, brief_mems:{}, brief_tok:{}, session_state:{ss_count}", rule_ids.len(), mids.len(), brief["token_estimate"].as_i64().unwrap_or(0));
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
        let mut seen_notes = std::collections::HashSet::new();
        for n in self.db.all("select kind, notes from nodes order by seen desc", &[]) {
            let note = s(&n["notes"]);
            if nodes.contains(&s(&n["kind"])) && !note.is_empty() && seen_notes.insert((s(&n["kind"]), note.clone())) {
                t += &format!("\n- {note}");
            }
        }
        t
    }

    pub(super) fn with_followup_rules(&self, task: &Value, sys: &str, text: &str) -> String {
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
        let prompt_low = text.to_ascii_lowercase();
        let app = raw_app;
        let target_path = if !folder.trim().is_empty() {
            folder.clone()
        } else if !proj.is_empty() {
            self.db.get("select path from projects where lower(slug)=lower(?)", args!(proj.clone()))
                .map(|r| s(&r["path"])).unwrap_or_default()
        } else {
            String::new()
        };
        let scoped_rules = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
        let (_, matched_ids) = hive_protocol::rules::select_context_rules(&scoped_rules, "on_prompt", &target_path, &prompt_low, false, 900);
        let mut add_lines: Vec<String> = Vec::new();
        let mut add_ids: Vec<i64> = Vec::new();
        for r in &scoped_rules {
            let id = r["id"].as_i64().unwrap_or(0);
            if id <= 0 || add_ids.contains(&id) || !matched_ids.contains(&id) { continue; }
            if sys.contains(&format!("- R{id} ")) { continue; }
            let sc = s(&r["scope"]);
            let line = if sc.trim().is_empty() {
                format!("- R{id} {}", s(&r["text"]))
            } else {
                format!("- R{id} [{sc}] {}", s(&r["text"]))
            };
            add_ids.push(id);
            add_lines.push(line);
            if add_lines.len() >= 3 { break; }
        }
        if add_lines.is_empty() { return text.to_string(); }
        ops::record_rule_exposures(self, &add_ids);
        let (tid, aid) = (task["id"].as_i64().unwrap_or(0), task["agent_id"].as_i64().unwrap_or(0));
        ops::record_telemetry_event(self, tid, aid, "on_prompt", "shown", &add_ids, &[], &format!("followup_rules:{}", add_ids.len()));
        format!("[Relevant owner rules for this follow-up:\n{}\n]\n\n{text}", add_lines.join("\n"))
    }

    pub(crate) fn record_evidence(&self, agent: i64, edited: bool, cmd: &str, failed: Option<String>) {
        if agent <= 0 {
            return;
        }
        if failed.as_deref().is_some_and(Self::is_policy_gate_error) {
            return;
        }
        self.with_evidence_mut(agent, |ev| {
            if edited {
                ev.edited = true;
                ev.ever_edited = true;
            } else if let Some(e) = failed {
                ev.last_failed = Some(e);
            } else {
                if is_git_mutating_command(cmd) {
                    ev.ever_edited = true;
                }
                if hive_protocol::rules::is_verify_command(cmd) {
                    ev.last_failed = None; ev.edited = false;
                } else if !cmd.is_empty() && ev.last_failed.as_deref().is_some_and(|prev| {
                    let bin = |s: &str| s.trim().trim_start_matches("$ ").split_once("-lc ").map(|(_, r)| r.trim().trim_matches(&['\'', '"'][..])).unwrap_or(s.trim()).split_whitespace().next().unwrap_or("").to_ascii_lowercase();
                    let browser_recovered = prev.starts_with("browser_screenshot:") && matches!(cmd, "browser_js" | "browser_read" | "browser_verify");
                    browser_recovered || prev.starts_with(&format!("{cmd}:")) || (!bin(cmd).is_empty() && bin(cmd) == bin(prev)) || (!ev.edited && matches!(cmd, "ui" | "memory" | "objects"))
                }) {
                    ev.last_failed = None;
                }
            }
        });
    }

    pub(crate) fn record_evidence_for_epoch(&self, agent: i64, expected_epoch: u64, edited: bool, cmd: &str, failed: Option<String>) {
        if agent <= 0 || self.runner_epoch(agent) != expected_epoch {
            return;
        }
        self.record_evidence(agent, edited, cmd, failed);
    }

    const VERIFIER_INLINE_DIFF_BUDGET: usize = 24_000;
    const VERIFIER_PROMPT: &'static str = "Read-only independent code reviewer. Check ONLY whether the diff satisfies the task safely without bugs, missing edge cases, or weakened tests. When the inline diff excerpt is truncated, you MUST inspect the listed changed files directly in cwd (or evaluate based on the diff stat, inline excerpt, and files you inspect) and NEVER reject solely because the inline diff excerpt was truncated. Return JSON {approve, issues}.";

    pub(crate) fn format_verifier_input(
        ref_arg: &str,
        title: &str,
        quote: &str,
        diff_stat: &str,
        diff: &str,
        untracked: &[String],
        max_chars: usize,
    ) -> String {
        let is_low_priority = |chunk: &str| -> bool {
            let hdr = chunk.lines().next().unwrap_or("").to_ascii_lowercase();
            ["cargo.lock", "package-lock.json", "pnpm-lock.yaml", "yarn.lock", "podfile.lock", ".min.js", ".min.css", ".svg", ".csv", ".snap", ".pbxproj"]
                .iter()
                .any(|pat| hdr.contains(pat))
                || (hdr.contains(".json") && chunk.len() > 20_000)
        };
        let ordered = if diff.chars().count() > max_chars && diff.contains("diff --git ") {
            let mut chunks: Vec<&str> = Vec::new();
            let mut start = 0usize;
            for (idx, _) in diff.match_indices("\ndiff --git ") {
                if idx > start { chunks.push(&diff[start..idx]); }
                start = idx + 1;
            }
            if start < diff.len() { chunks.push(&diff[start..]); }
            let (mut primary, mut secondary): (Vec<&str>, Vec<&str>) = chunks.into_iter().partition(|c| !is_low_priority(c));
            primary.append(&mut secondary);
            primary.join("\n")
        } else {
            diff.to_string()
        };
        let total_bytes = ordered.len();
        let total_chars = ordered.chars().count();
        let mut out = format!("Task: {title}\nRequest: {}\n", short(quote, 500));
        if !diff_stat.trim().is_empty() {
            out += &format!("\nGit diff --stat ({ref_arg}):\n{}\n", diff_stat.trim());
        }
        if !untracked.is_empty() {
            out += &format!("\nUntracked new files ({}): {}\n", untracked.len(), untracked.join(", "));
        }
        if total_chars > max_chars {
            let shown = short(&ordered, max_chars);
            let shown_chars = shown.chars().count();
            let omitted_chars = total_chars.saturating_sub(shown_chars);
            out += &format!(
                "\n[Diff excerpt truncated: showing {shown_chars} of {total_chars} chars ({total_bytes} bytes total; {omitted_chars} chars omitted; code files prioritized ahead of lock/data files). Inspect any listed changed files directly in cwd if needed — do NOT reject solely due to inline diff truncation.]\n\nGit diff excerpt ({ref_arg}):\n{shown}"
            );
        } else {
            out += &format!("\nGit diff ({ref_arg}, {total_chars} chars / {total_bytes} bytes):\n{ordered}");
        }
        out
    }

    fn verify_diff_independently(&self, cwd: &Path, base_ref: &str, title: &str, quote: &str) -> Result<(bool, String), String> {
        if self.is_stub() { return Ok((true, "stub".into())); }
        let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() };
        let cwd_s = cwd.to_string_lossy();
        let diff_stat = Command::new("git").args(["-C", &cwd_s, "diff", "--stat", ref_arg]).output().ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let mut diff = Command::new("git").args(["-C", &cwd_s, "diff", ref_arg]).output().ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let mut untracked = Vec::new();
        if let Ok(u) = Command::new("git").args(["-C", &cwd_s, "ls-files", "--others", "--exclude-standard"]).output() {
            for rel in String::from_utf8_lossy(&u.stdout).lines().map(str::trim).filter(|s| !s.is_empty()).take(20) {
                untracked.push(rel.to_string());
                if untracked.len() <= 5 {
                    if let Ok(body) = std::fs::read_to_string(cwd.join(rel)) {
                        diff.push_str(&format!("\n--- /dev/null\n+++ b/{rel}\n{}\n", short(&body, 2_000)));
                    }
                }
            }
        }
        if diff.trim().is_empty() { return Ok((true, "empty diff".into())); }
        let cur = self.engine_name();
        let eng = if std::env::var("HIVE_TEST_SELF_VERIFIER").is_ok() { self.engine.clone() } else {
            ["claude", "codex", "antigravity"].into_iter().filter(|&p| p != cur).chain(std::iter::once(cur))
                .find_map(|p| self.resolve_engine(p).ok()).ok_or_else(|| "no verifier engine available".to_string())?
        };
        let selection = self.catalog_default(Self::engine_id(&eng))?;
        let sel = (selection.0.as_str(), selection.1.as_str());
        let schema = json!({"type":"object","additionalProperties":false,"required":["approve","issues"],"properties":{"approve":{"type":"boolean"},"issues":{"type":"string"}}});
        let input = Self::format_verifier_input(ref_arg, title, quote, &diff_stat, &diff, &untracked, Self::VERIFIER_INLINE_DIFF_BUDGET);
        let (v, _) = runner::plan(&eng, cwd, &self.state, runner::PlanOpts {
            prompt: Self::VERIFIER_PROMPT,
            schema: &schema, input: &input, mcp_url: None, selection: sel, timeout_secs: 90, read_only: true,
        })?;
        Ok((v["approve"].as_bool().ok_or_else(|| "verifier omitted boolean `approve`".to_string())?, s(&v["issues"])))
    }

    pub(super) fn protected_file_hash(cwd: &Path, rel: &str) -> Option<String> {
        std::fs::read(cwd.join(rel)).ok().map(|b| crate::api::hash(&String::from_utf8_lossy(&b)))
    }

    pub(super) fn snapshot_protected_files(cwd: &Path, base_ref: &str) -> std::collections::HashMap<String, Option<String>> {
        let mut snap = std::collections::HashMap::new();
        for f in hive_protocol::rules::diff_files_from(&cwd.to_string_lossy(), base_ref) {
            if hive_protocol::rules::is_protected_path(&f) {
                snap.insert(f.clone(), Self::protected_file_hash(cwd, &f));
            }
        }
        snap
    }

    pub(super) fn check_completion_gates(&self, agent: i64, task: i64, end: &Value) -> Result<String, (&'static str, String)> {
        let (edited, ever_edited, base_head, protected_baseline) = {
            let ev = self.current_evidence(agent);
            if let Some(hit) = gate_completion(end, &ev) { return Err(hit); }
            (ev.edited, ev.ever_edited, ev.base_head, ev.protected_baseline)
        };
        if agent > 0 {
            let open_sub = self.db.all(
                "select id, title from tasks where agent_id=? and id!=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued') order by id",
                args!(agent, task),
            );
            if !open_sub.is_empty() {
                let list = open_sub.iter().map(|r| format!("- #{} {}", r["id"], s(&r["title"]))).collect::<Vec<_>>().join("\n");
                return Err((
                    "unfinished session tasks",
                    format!("Unfinished tracked tasks remain in this session:\n{list}\nClose every completed task via `end_tasks(task=ID, done=true, outcome=...)`, finish remaining items, or pause explicitly via `end_turn(done=false, why=..., need=...)`."),
                ));
            }
        }
        let base_ref = base_head.as_deref().unwrap_or("HEAD");
        let task_row = self.db.get("select * from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let req = self.db.get("select context from requests where id=?", args!(task_row["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let ctx_folder = s(&ctx["folder"]);
        let is_external = s(&task_row["mode"]) == "external";
        let remote_external_folder = is_external && !ctx_folder.trim().is_empty() && !Path::new(ctx_folder.trim()).is_dir();
        let cwd = if remote_external_folder || (!ctx_folder.trim().is_empty() && Path::new(ctx_folder.trim()).is_dir()) { Path::new(ctx_folder.trim()).to_path_buf() } else { self.cwd(&task_row) };
        let cwd_str = cwd.to_string_lossy().into_owned();
        let is_git = !remote_external_folder && Command::new("git").args(["-C", &cwd_str, "rev-parse", "--is-inside-work-tree"]).output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true");
        let diff_files = if is_git { hive_protocol::rules::diff_files_from(&cwd_str, base_ref) } else { vec![] };
        if !is_external {
            let violated = diff_files.iter().find(|f| {
                if !hive_protocol::rules::is_protected_path(f) { return false; }
                match &protected_baseline {
                    Some(base) => base.get(*f) != Some(&Self::protected_file_hash(&cwd, f)),
                    None => true,
                }
            });
            if let Some(prot) = violated {
                return Err(("protected path modified", format!("Blocked: protected file `{prot}` was modified (`SPECS.md` and `AGENTS.md` are human-owned). Revert changes to `{prot}` and verify again.")));
            }
        }
        if !remote_external_folder {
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
        }
        let (mut diff_stat, mut needs_review) = (String::new(), false);
        // Skip bloat/diff/verifier checks for internal workers that made zero edits/commits in the repo
        // (prevents unrelated concurrent commits or dirty edits in a shared checkout from blocking read-only or non-code tasks).
        // External CLI sessions do not stream file-edit events into `self.evidence`, so keep diff gates active for them.
        let run_diff_gates = !remote_external_folder && is_git && (ever_edited || edited || is_external);
        if run_diff_gates {
            if !is_external {
                let repo_viols = hive_protocol::rules::verifiers::check_repo_rules_json(&cwd, base_ref);
                if !repo_viols.is_empty() {
                    let msg = repo_viols.iter().take(6).map(|v| format!("- [{}] {}:{} — {}", v.rule_id, v.file, v.line, v.message)).collect::<Vec<_>>().join("\n");
                    return Err(("rules.json verifier failed", format!("Repo `rules.json` checks failed:\n{msg}\nFix these issues, verify, and end again.")));
                }
            }
            if let Some(report) = hive_protocol::rules::bloat_report_from(&cwd_str, base_ref, &[]) { return Err(("anti-bloat guard", report)); }
            let (review, stat, review_files) = hive_protocol::rules::diff_needs_review_from(&cwd_str, base_ref);
            diff_stat = stat; needs_review = review;
            let only_human_specs = is_external && review_files.iter().all(|f| hive_protocol::rules::is_protected_path(f));
            if needs_review && !only_human_specs && !self.current_evidence(agent).verifier_done {
                match self.verify_diff_independently(&cwd, base_ref, &s(&task_row["title"]), &s(&task_row["quote"])) {
                    Ok((true, _)) => { self.with_evidence_mut(agent, |ev| ev.verifier_done = true); self.log(agent, task, 0, "check", "pass: verifier"); }
                    Ok((false, issues)) => { self.log(agent, task, 0, "check", &format!("fail: verifier: {}", short(&issues, 240))); return Err(("independent verifier rejected", format!("Independent verifier rejected diff:\n{issues}\nFix these issues, verify, and end again."))); }
                    Err(err) => { self.log(agent, task, 0, "check", &format!("fail: verifier unavailable: {}", short(&err, 200))); return Err(("independent verifier unavailable", format!("Independent verifier could not approve this sensitive diff ({err}). Fix or retry before marking done."))); }
                }
            }
        }
        let outcome_txt = s(&end["outcome"]);
        if let Some(err) = hive_protocol::rules::verifiers::check_n_layer_framing(&outcome_txt) {
            return Err(("n-layer taxonomy framing", err));
        }
        if let Some(err) = hive_protocol::rules::verifiers::check_outcome_hygiene(&outcome_txt) {
            return Err(("outcome hygiene", err));
        }
        if let Some(err) = hive_protocol::rules::verifiers::check_unmet_owner_prereq(&outcome_txt) {
            let has_open_owner = self.db.get("select 1 from tasks where agent_id=? and id!=? and ((coalesce(assignee,'agent')='owner' and status in ('open','working','needs')) or status='needs') limit 1", args!(agent, task)).is_some();
            if !has_open_owner { return Err(("unmet owner prerequisite", err)); }
        }
        if let Err(err) = self.check_outcome_file_refs(&outcome_txt) { return Err(("broken outcome file reference", err)); }
        if let Err(err) = self.check_deferred_work_tracked(agent, task, &outcome_txt) { return Err(("untracked deferred work", err)); }
        let cited_rules = hive_protocol::rules::extract_rule_citations(&outcome_txt);
        let cited_mems = hive_protocol::rules::extract_memory_citations(&outcome_txt);
        if !cited_rules.is_empty() || !cited_mems.is_empty() {
            ops::record_telemetry_event(self, task, agent, "end_turn", "ack", &cited_rules, &cited_mems, &short(&outcome_txt, 240));
        }
        let is_bg_service = is_bg_service_task(&task_row, &ctx);
        if !cited_rules.is_empty() {
            // Do not let recurring background sync jobs farm ack scores and starve standing owner rules.
            if !is_bg_service { ops::record_rule_acks(self, &cited_rules, true); }
            self.log(agent, task, 0, "cite", &format!("Acknowledged rules: {}", cited_rules.iter().map(|id| format!("[R{id}]")).collect::<Vec<_>>().join(", ")));
        }
        if !cited_mems.is_empty() {
            if !is_bg_service { crate::memory::record_acks(&self.db, &cited_mems, true); }
            self.log(agent, task, 0, "cite", &format!("Acknowledged memory: {}", cited_mems.iter().map(|id| format!("[M{id}]")).collect::<Vec<_>>().join(", ")));
        }
        if (!diff_files.is_empty() || edited) && cited_rules.is_empty() && needs_review {
            let ctx_rows = self.db.all("select text from log where task_id=? and who='context' order by id desc limit 10", args!(task));
            let active_ids: std::collections::HashSet<i64> = if ctx_rows.is_empty() { Default::default() } else { self.db.all("select id from rules where active=1", &[]).into_iter().filter_map(|r| r["id"].as_i64()).collect() };
            let mut injected: Vec<i64> = ctx_rows.into_iter().filter_map(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok())
                .flat_map(|v| v["rule_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect::<Vec<_>>())
                .filter(|id| *id > 0 && active_ids.contains(id)).collect();
            injected.sort_unstable(); injected.dedup();
            if !injected.is_empty() {
                self.log(agent, task, 0, "cite", &format!("warn: sensitive diff cited no [R<id>] provenance for active injected rules ({})", injected.iter().map(|id| format!("R{id}")).collect::<Vec<_>>().join(", ")));
            }
        }
        let raw_view = s(&task_row["view_html"]);
        let view_missing = if crate::db::view_guard::is_clarify_only_view(&raw_view) {
            let _ = crate::db::ops::set_task_view_checked(self, task, "", &Value::Null, false);
            true
        } else {
            raw_view.trim().is_empty()
        };
        let edited_work = !diff_files.is_empty() || edited;
        // Only nudge stale Workspace refreshes when a task already has a non-clarify Workspace view; never force fake HTML dashboards on browser/CLI/message tasks.
        if !is_external && !is_bg_service && !self.is_stub() && !view_missing && edited_work {
            let nudge = self.with_evidence_mut(agent, |ev| {
                if !ev.workspace_updated && !ev.workspace_nudged {
                    ev.workspace_nudged = true;
                    true
                } else {
                    false
                }
            });
            if nudge {
                return Err((
                    "stale workspace",
                    "Your Workspace HTML is stale — refresh it via `ui(action=\"task_view\", html=...)` (or clear it with `ui(action=\"clear_view\")` if no longer relevant), then end again.".into(),
                ));
            }
        }
        Ok(diff_stat)
    }

    /// Reject broken/fabricated `/api/files/...` links or un-uploaded local markdown images in a task outcome before closing Done.
    pub(crate) fn check_outcome_file_refs(&self, outcome: &str) -> Result<(), String> {
        if !(outcome.contains("/api/files/") || outcome.contains("api/files/") || outcome.contains("![")) { return Ok(()); }
        let stripped = hive_protocol::rules::verifiers::strip_markdown_code(outcome);
        let check_api_ref = |raw_url: &str, api_tail: &str| -> Result<(), String> {
            let clean = api_tail.split(['?', '#']).next().unwrap_or(api_tail).trim();
            let mut dec = Vec::with_capacity(clean.len());
            let bs = clean.as_bytes();
            let mut i = 0;
            while i < bs.len() {
                if bs[i] == b'%' && i + 2 < bs.len() {
                    if let Ok(v) = u8::from_str_radix(&clean[i + 1..i + 3], 16) { dec.push(v); i += 3; continue; }
                }
                dec.push(bs[i]); i += 1;
            }
            let fid = String::from_utf8_lossy(&dec).trim().to_string();
            let ok = if fid.is_empty() || fid.starts_with('.') || fid.contains(['/', '\\']) || fid.contains("..") {
                false
            } else if let Ok(id_num) = fid.parse::<i64>() {
                id_num > 0 && self.db.get("select name from files where id=?", args!(id_num))
                    .is_some_and(|f| self.state.join("files").join(format!("{id_num}-{}", s(&f["name"]))).is_file())
            } else {
                self.state.join("files").join(&fid).is_file()
            };
            if !ok {
                return Err(format!("Broken file reference `{raw_url}` in outcome: no such file exists on the Hive server. Pass the real local image path directly (e.g. `![caption](/absolute/path/to/shot.png)` — Hive auto-uploads existing local images on `end_tasks`) or upload via `POST /api/files` first."));
            }
            Ok(())
        };
        let b = stripped.as_bytes();
        let mut pos = 0;
        while let Some(rel) = stripped[pos..].find("](") {
            let close_br = pos + rel;
            let is_img = stripped[..close_br].rfind('[').is_some_and(|ob| ob > 0 && b[ob - 1] == b'!');
            let url_start = close_br + 2;
            let (mut j, mut depth, mut cp) = (url_start, 0usize, None);
            while j < b.len() { match b[j] { b'\n' => break, b'(' => depth += 1, b')' if depth == 0 => { cp = Some(j); break; } b')' => depth -= 1, _ => {} } j += 1; }
            let Some(cp) = cp else { pos = url_start; continue; };
            let raw = stripped[url_start..cp].trim();
            let url = raw.strip_prefix('<').and_then(|x| x.strip_suffix('>')).unwrap_or(raw).trim();
            let low = url.to_ascii_lowercase();
            if let Some(tail) = url.strip_prefix("/api/files/").or_else(|| url.strip_prefix("api/files/")).or_else(|| url.find("/api/files/").map(|k| &url[k + "/api/files/".len()..])) {
                check_api_ref(url, tail)?;
            } else if is_img && !url.is_empty() && !low.starts_with("http://") && !low.starts_with("https://") && !low.starts_with("data:image/") && !low.starts_with("/app/") {
                let remote_resolvable = {
                    let clean = url
                        .strip_prefix("file://localhost")
                        .or_else(|| url.strip_prefix("file://"))
                        .or_else(|| url.strip_prefix("hive://"))
                        .unwrap_or(url);
                    let is_mac_path = clean.starts_with("/Users/");
                    let is_win_path = clean.as_bytes().len() >= 3 && clean.as_bytes()[0].is_ascii_alphabetic() && clean.as_bytes()[1] == b':';
                    let target_kind = if is_win_path { Some("windows") } else if is_mac_path { Some("mac") } else { None };
                    target_kind.is_some_and(|k| {
                        self.db
                            .all("select id, kind, seen from nodes where lower(kind)=?", args!(k))
                            .iter()
                            .any(super::node_online)
                    })
                };
                if !remote_resolvable {
                    return Err(format!("Image `{url}` was not uploaded to Hive (`/api/files/...`). Verify the local file exists at that exact path (Hive auto-uploads existing local images on `end_tasks`) or upload it via `POST /api/files` first."));
                }
            }
            pos = cp + 1;
        }
        Ok(())
    }

    /// Reject `done=true` outcomes that dump deferred / "noted for later" / future-roadmap prose
    /// without registering matching tracked Hive tasks (typically via `add_tasks(..., depends_on=[...])`).
    pub(crate) fn check_deferred_work_tracked(&self, agent: i64, tid: i64, outcome: &str) -> Result<(), String> {
        let items = hive_protocol::rules::verifiers::extract_untracked_deferred_items(outcome);
        if items.is_empty() { return Ok(()); }
        let sig_tokens = |text: &str| -> std::collections::HashSet<String> {
            const STOP: &[&str] = &[
                "about", "after", "again", "also", "been", "before", "could", "deferred", "each", "follow", "from",
                "future", "have", "into", "item", "items", "just", "later", "left", "more", "most", "need", "needs",
                "next", "noted", "once", "only", "other", "over", "parked", "pass", "phase", "roadmap", "saved",
                "should", "some", "still", "task", "tasks", "that", "their", "them", "then", "there", "these", "they",
                "this", "todo", "under", "until", "using", "very", "when", "will", "with", "work", "would", "your",
            ];
            let low = text.to_ascii_lowercase();
            let mut toks: std::collections::HashSet<String> = low.split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| w.len() >= 4 && !STOP.contains(w))
                .map(|w| if w.len() >= 5 && w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("us") && !w.ends_with("is") { w[..w.len() - 1].to_string() } else { w.to_string() })
                .collect();
            if toks.is_empty() {
                const SSTOP: &[&str] = &["to", "of", "in", "on", "at", "by", "as", "or", "an", "is", "be", "it", "we", "do", "so", "if", "no", "for", "and", "the"];
                toks = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 2 && !SSTOP.contains(w)).map(String::from).collect();
            }
            toks
        };
        let mut tracked = if agent > 0 {
            self.db.all("select id, title, quote, status, mode, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and id!=? and status in ('waiting_on','open','working','queued','needs')", args!(agent, tid))
        } else { vec![] };
        tracked.sort_by_key(|r| match s(&r["status"]).as_str() { "waiting_on" => 0, "open" | "queued" => 1, _ => 2 });
        let cands: Vec<std::collections::HashSet<String>> = tracked.into_iter()
            .filter(|r| !(s(&r["mode"]) == "direct" && s(&r["status"]) == "working"))
            .map(|r| sig_tokens(&if matches!(s(&r["status"]).as_str(), "waiting_on" | "open" | "queued") { format!("{} {}", s(&r["title"]), s(&r["quote"])) } else { s(&r["title"]) }))
            .collect();
        let missing: Vec<&str> = items.iter().filter(|it| {
            let itoks = sig_tokens(it);
            let req = if itoks.len() <= 1 { 1 } else { 2 };
            itoks.is_empty() || !cands.iter().any(|ct| itoks.intersection(ct).count() >= req)
        }).map(String::as_str).collect();
        if missing.is_empty() { return Ok(()); }
        let preview = missing.iter().take(3).map(|x| format!("\"{}\"", short(x, 80))).collect::<Vec<_>>().join("; ");
        let more = if missing.len() > 3 { format!(" (+{} more)", missing.len() - 3) } else { String::new() };
        Err(format!("Outcome lists deferred/future work not tracked as Hive tasks ({preview}{more}). Register each deferred item via add_tasks(..., depends_on=[<prereq_task_id>]) so it stays tracked in waiting_on until prerequisites finish (creating an open prerequisite/milestone task if needed), then cite the new #<id> task IDs in your outcome before closing Done."))
    }

    /// Validates a `done=false` pause/clarification outcome against dangling prior-turn pointers.
    /// Prior non-empty outcomes are archived atomically in `task_outcome_revisions` before update (append-only, R450).
    pub(crate) fn prepare_pause_outcome(&self, tid: i64, new_out: &str, why: &str, need: &str, has_rich_attachment: bool) -> Result<String, String> {
        let (existing, ex_rich) = self.db
            .get("select coalesce(outcome,'') as o, (length(trim(coalesce(outcome_html,'')))>0 or length(trim(coalesce(outcome_diff,'')))>0) as r from tasks where id=?", args!(tid))
            .map(|r| (s(&r["o"]), r["r"].as_i64().unwrap_or(0) > 0))
            .unwrap_or_default();
        let archived_rich = self.db
            .get("select 1 from task_outcome_revisions where task_id=? and (length(trim(coalesce(outcome,'')))>=400 or length(trim(coalesce(outcome_html,'')))>0 or length(trim(coalesce(outcome_diff,'')))>0) limit 1", args!(tid))
            .is_some();
        let (new_trim, ex_trim, prompt_txt) = (new_out.trim(), existing.trim(), format!("{why}\n{need}"));
        if !new_trim.is_empty() {
            if let Some(err) = hive_protocol::rules::verifiers::check_dangling_review_pointer(new_trim, "", false) { return Err(err); }
        }
        let eff = if new_trim.is_empty() { ex_trim } else { new_trim };
        let has_saved_rich = has_rich_attachment || ex_rich || archived_rich || ex_trim.len() >= 400;
        if let Some(err) = hive_protocol::rules::verifiers::check_dangling_review_pointer(eff, &prompt_txt, has_saved_rich) { return Err(err); }
        Ok(new_trim.to_string())
    }

    /// Appends a concise SSO-first hint when `browser_read` sees sign-in inputs + social SSO buttons,
    /// or when `browser_open` navigates to an auth URL with no matching vault login.
    pub(crate) fn auth_sso_browser_hint(&self, tool: &str, url: &str, raw_out: &str) -> Option<String> {
        if tool == "browser_read" {
            let labels = hive_protocol::rules::verifiers::extract_sso_buttons_from_elements(raw_out);
            let low = raw_out.to_ascii_lowercase();
            let auth_surface = ["password", "email", "sign in", "signin", "log in", "login", "register", "sign up", "signup", "account", "oauth"].iter().any(|k| low.contains(k));
            if !labels.is_empty() && auth_surface {
                return Some(format!("[Hive auth hint: Social SSO button(s) detected ({}). If no direct vault login exists in type_password(kind='list') or the email/password form has a CAPTCHA, click the Google/GitHub/Apple SSO button FIRST via browser_click using Safari's signed-in session; only pause for the owner if SSO itself hits a genuine CAPTCHA/2FA/Passkey gate, and leave the tab open (keep_open: true).]", labels.join(", ")));
            }
        } else if tool == "browser_open" && crate::cred::matching_logins(url).is_empty() {
            let low = url.to_ascii_lowercase();
            if ["/login", "/signin", "/sign-in", "/acc/l", "/acc/r", "/auth", "/register", "/signup", "/sign-up", "/oauth", "accounts."].iter().any(|k| low.contains(k)) {
                return Some("[Hive auth hint: No direct vault login found for this auth URL. Run browser_read to check for a Google/GitHub/Apple SSO button and click it first via browser_click using Safari's signed-in session before pausing for the owner.]".into());
            }
        }
        None
    }

    /// Block punting web-dashboard/browser/sign-in tasks to the owner when a Hive browser extension is online
    /// and this session has not yet performed genuine interactive browser effort (`browser_click`/`browser_type`/
    /// `browser_js`/`type_password`) on the target host — or saw a social SSO button and never clicked it.
    pub(crate) fn check_browser_autonomy_before_punt(&self, agent: i64, task: i64, text: &str) -> Result<(), String> {
        let browsers: Vec<String> = self.db
            .all("select id, kind, coalesce(display_name, name) as name, seen from nodes where kind='browser' order by seen desc", &[])
            .into_iter().filter(super::node_online)
            .map(|n| s(&n["name"])).filter(|n| !n.is_empty()).collect();
        if browsers.is_empty() { return Ok(()); }
        let target_hosts = hive_protocol::rules::verifiers::extract_url_hosts(text);
        let host_ok = |h: &str| target_hosts.is_empty() || (!h.is_empty() && target_hosts.iter().any(|th| h == th || h.ends_with(&format!(".{th}")) || th.ends_with(&format!(".{h}"))));
        let hosts_in = |raw: &str| hive_protocol::rules::verifiers::extract_url_hosts(raw);
        let cutoff = now() - 900_000;
        let (mut sso_labels, mut sso_host, mut last_sso_at, mut last_click_at, mut tried_target) = (Vec::<String>::new(), String::new(), 0i64, 0i64, false);
        let mut tab_hosts: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
        {
            let g = self.ui_elements.lock().unwrap();
            for (k, (url, excerpt, els)) in g.iter() {
                if !k.starts_with("browser:") { continue; }
                let hs = hosts_in(url);
                let uh = hs.first().cloned().unwrap_or_default();
                if let Some(tid) = k.rsplit(':').next().and_then(|n| n.parse::<i64>().ok()) { if !uh.is_empty() { tab_hosts.insert(tid, uh.clone()); } }
                if !host_ok(&uh) { continue; }
                let mut blob = format!("{excerpt}\n");
                for (idx, (role, lbl)) in els { blob.push_str(&format!("[{idx}] {role} \"{lbl}\"\n")); }
                for lbl in hive_protocol::rules::verifiers::extract_sso_buttons_from_elements(&blob) {
                    if !sso_labels.iter().any(|x| x.eq_ignore_ascii_case(&lbl)) { sso_labels.push(lbl); }
                    if sso_host.is_empty() { sso_host = uh.clone(); }
                }
            }
        }
        let mut active_host = String::new();
        let mut inspect_evt = |tool: &str, args_v: &Value, out_s: &str, at: i64| {
            let tab_h = args_v["tab"].as_i64().and_then(|t| tab_hosts.get(&t)).cloned().unwrap_or_default();
            let ev_host = hosts_in(&s(&args_v["url"])).into_iter().next()
                .or_else(|| hosts_in(out_s).into_iter().next())
                .filter(|h| !h.is_empty())
                .unwrap_or_else(|| if !tab_h.is_empty() { tab_h } else { active_host.clone() });
            if matches!(tool, "browser_open" | "browser_read") && !ev_host.is_empty() {
                active_host = ev_host.clone();
                if let Some(t) = args_v["tab"].as_i64().filter(|&n| n > 0) { tab_hosts.insert(t, ev_host.clone()); }
            }
            if tool == "browser_read" && host_ok(&ev_host) {
                let found = hive_protocol::rules::verifiers::extract_sso_buttons_from_elements(out_s);
                if !found.is_empty() {
                    last_sso_at = last_sso_at.max(at);
                    if sso_host.is_empty() && !ev_host.is_empty() { sso_host = ev_host.clone(); }
                    for lbl in found { if !sso_labels.iter().any(|x| x.eq_ignore_ascii_case(&lbl)) { sso_labels.push(lbl); } }
                }
            }
            let interactive = matches!(tool, "browser_click" | "browser_type" | "browser_js" | "browser_type_password")
                || (tool == "type_password" && s(&args_v["kind"]).trim() != "list");
            if interactive && (target_hosts.is_empty() || (!ev_host.is_empty() && host_ok(&ev_host)) || (ev_host.is_empty() && tab_hosts.values().any(|h| host_ok(h)))) {
                tried_target = true;
                if matches!(tool, "browser_click" | "browser_js") { last_click_at = last_click_at.max(at); }
            }
        };
        if agent > 0 {
            for r in self.db.all("select tool, coalesce(args,'{}') as args, coalesce(result,'') as result, at from calls where agent_id=? and (tool like 'browser_%' or tool='type_password') and at>? order by id asc", args!(agent, cutoff)) {
                let av: Value = serde_json::from_str(&s(&r["args"])).unwrap_or(Value::Null);
                let res_raw = s(&r["result"]);
                let out_s = serde_json::from_str::<Value>(&res_raw).ok().and_then(|v| v["text"].as_str().map(String::from)).unwrap_or(res_raw);
                inspect_evt(&s(&r["tool"]), &av, &out_s, r["at"].as_i64().unwrap_or(0));
            }
        }
        if agent > 0 || task > 0 {
            for r in self.db.all("select text, at from log where ((?>0 and agent_id=?) or (?>0 and task_id=?)) and who='tool-item' and (text like '%browser_%' or text like '%type_password%') and at>? order by id asc", args!(agent, agent, task, task, cutoff)) {
                if let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) {
                    inspect_evt(&s(&v["tool"]), &v["arguments"], &s(&v["output"]), r["at"].as_i64().unwrap_or(0));
                }
            }
        }
        let untried_sso = !sso_labels.is_empty() && (last_click_at == 0 || (last_sso_at > 0 && last_click_at < last_sso_at));
        if untried_sso && hive_protocol::rules::verifiers::check_manual_browser_punt_with_sso(text, true) {
            let host_lbl = if !sso_host.is_empty() { sso_host } else { target_hosts.first().cloned().unwrap_or_else(|| "the page".into()) };
            return Err(format!("Do not ask the owner to sign in manually yet — a social SSO button ({}) was visible on {host_lbl} and you have not clicked it yet. Try clicking the SSO button first via browser_click using Safari's live signed-in session (and pick up routine email OTP/verification links from signed-in Gmail in a background tab) before treating email/password CAPTCHA or missing vault credentials as a human-only blocker.", sso_labels.join(", ")));
        }
        if !hive_protocol::rules::verifiers::check_manual_browser_punt_with_sso(text, false) || tried_target { return Ok(()); }
        Err(format!(
            "Do not ask the owner to manually perform web dashboard/browser steps while Hive's browser extension is online ({}). Call `hive_hive:device(action=\"list\")` then `device(action=\"call\", tool=\"browser_open\", args={{\"url\":\"...\"}})` (plus `browser_read`/`browser_click`/`browser_type` and blind vault `type_password` if login is needed) to execute it directly yourself first. Only pause or assign to the owner after genuinely trying and hitting a hard human-only gate (CAPTCHA, 2FA/Passkey, KYC/bank/SSN, or missing vault login).",
            browsers.join(", ")
        ))
    }

    pub(crate) fn backoff_retry_secs(attempt: u32) -> u64 {
        match attempt { 0 | 1 => 300, 2 => 900, _ => 1800 }
    }

    fn quota_failover_provider(&self, task: i64) -> Option<&'static str> {
        let cur = self.db.get("select provider from tasks where id=?", args!(task)).map(|r| s(&r["provider"])).unwrap_or_default();
        let cur_id = self.resolve_engine(&cur).map(|e| Self::engine_id(&e)).unwrap_or(self.engine_name());
        let recent = self.db.get("select count(*) as n from log where task_id=? and who='hive' and text like 'Auto-switched provider%' and at>?", args!(task, now() - 900_000)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        if recent >= 2 { return None; }
        self.fallback_provider(cur_id)
    }

    fn goal_nudge_cap(&self, _task: i64) -> usize { 12 }

    pub(super) fn has_goal_command(text: &str) -> bool {
        text.lines().any(|line| {
            let t = line.trim_start();
            if t.starts_with('>') {
                return false;
            }
            let low = t.to_ascii_lowercase();
            low == "/goal" || low.starts_with("/goal ") || low.starts_with("/goal\t")
        })
    }

    pub(super) fn is_goal_task(&self, task: i64) -> bool {
        let Some(row) = self.db.get("select request_id, title, quote from tasks where id=?", args!(task)) else { return false };
        if Self::has_goal_command(&s(&row["title"])) || Self::has_goal_command(&s(&row["quote"])) { return true; }
        let rid = row["request_id"].as_i64().unwrap_or(0);
        if rid > 0 && self.db.get("select text, context from requests where id=?", args!(rid)).is_some_and(|req| Self::has_goal_command(&s(&req["text"])) || serde_json::from_str::<Value>(&s(&req["context"])).ok().is_some_and(|c| c["goal"] == true)) { return true; }
        self.db
            .all("select text from log where task_id=? and who='owner' and lower(text) like '%/goal%'", args!(task))
            .into_iter()
            .any(|r| Self::has_goal_command(&s(&r["text"])))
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
            self.bump();
            let _ = self.drain_queued_messages(agent, task);
            return;
        }
        let is_goal = self.is_goal_task(task);
        let active_tokens = self.db.active_thread_tokens(agent);
        let end_not_done = end.as_ref().is_none_or(|e| e["done"] != true);
        if end_not_done && err.is_none_or(|e| e.trim().is_empty()) {
            if let Some(apr) = self.turn_decided_approval(agent, task) {
                self.resume_from_decided_approval(agent, task, &apr);
                return;
            }
            if ops::has_pending_approval(self, agent, task) {
                // Floating approval popup is active — park cleanly without nudging the worker or creating a duplicate Workspace choice card.
                self.db.run("update tasks set status='needs', needs_is_error=0, why='', need='', progress='Waiting for approval in floating window', view_rev=coalesce(view_rev,0)+1, updated=? where id=?", args!(now(), task));
                ops::resolve_open_clarifications(self, task, agent, "pending_approval");
                self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                self.nudges.lock().unwrap().remove(&agent);
                self.rechecked.lock().unwrap().remove(&agent);
                self.evidence.lock().unwrap().remove(&agent);
                self.bump();
                return;
            }
        }
        let gate = end.as_ref().filter(|e| e["done"] == true).map(|e| self.check_completion_gates(agent, task, e));
        match (end, gate) {
            (Some(_), Some(Err((tag, mut msg)))) => {
                let (rejections, same_twice) = self.with_evidence_mut(agent, |ev| {
                    ev.gate_rejections = ev.gate_rejections.saturating_add(1);
                    let same = ev.last_gate_tag == tag && ev.gate_rejections >= 2;
                    ev.last_gate_tag = tag.into();
                    (ev.gate_rejections, same)
                });
                self.log(agent, task, 0, "gate", tag);
                let token_cap_hit = !is_goal && active_tokens > 600_000;
                if rejections >= 3 || token_cap_hit {
                    let clean_detail = msg
                        .replace("Fix the failure, verify, and end again.", "")
                        .replace("Fix these issues, verify, and end again.", "")
                        .replace("Fix or retry before marking done.", "")
                        .trim().to_string();
                    let prefix = match tag {
                        "protected path modified" => "Paused because a human-owned file was edited",
                        "check_cmd failed" => "Paused because an automated verification check failed",
                        "anti-bloat guard" => "Paused because the diff exceeded Hive's file-size or diff-growth guard",
                        "independent verifier rejected" => "Paused because the independent code verifier flagged issues",
                        "independent verifier unavailable" => "Paused because the independent code verifier could not run",
                        _ => "Paused because a final verification check did not pass",
                    };
                    let user_summary = if clean_detail.is_empty() {
                        format!("{prefix}.")
                    } else {
                        format!("{prefix}: {}", short(&clean_detail, 460))
                    };
                    let need = if token_cap_hit {
                        "Auto-retry paused to save session tokens (not your provider quota). Inspect the latest checks and reply to continue or drop."
                    } else {
                        "Verification failed 3 times. Inspect the check log and reply to continue or drop."
                    };
                    self.mark_needs_gate(agent, task, &user_summary, need);
                    self.log(agent, task, 0, "needs you", &format!("{user_summary} {need}"));
                    self.evidence.lock().unwrap().remove(&agent);
                } else {
                    if same_twice { msg = format!("Attack the Premise: two attempts failed the same gate — stop patching symptoms and challenge the underlying assumption.\n\n{msg}"); }
                    self.spawn_turn(agent, msg);
                }
            }
            (Some(e), None) if e["done"] != true && (is_goal || active_tokens <= 600_000) && (self.rechecked.lock().unwrap().insert(agent) || is_goal) => {
                let goal_n = if is_goal { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c } else { 0 };
                let human_only = e["human_required"] == true || e["options"].as_array().is_some_and(|a| !a.is_empty()) || e["fields"].as_array().is_some_and(|a| !a.is_empty());
                let cap = self.goal_nudge_cap(task) as u32;
                if human_only || (is_goal && goal_n > cap) { let _ = self.finish(agent, task, &e); }
                else {
                    self.log(agent, task, 0, "gate", if is_goal { "goal continue" } else { "done:false recheck" });
                    self.spawn_turn(agent, if is_goal { "Goal mode (/goal) is active — never stop early. Record what you proved or ruled out, pick a genuinely new concrete angle, verify formally, and keep going." } else { RECHECK }.into());
                }
            }
            (Some(e), Some(Ok(diff_stat))) => {
                let row = self.db.get("select provider from tasks where id=?", args!(task)).unwrap_or(json!({}));
                let cur_p = { let p = s(&row["provider"]); if p.is_empty() { self.engine_name().into() } else { p } };
                super::router::record_provider_healthy(self, &cur_p);
                if !diff_stat.is_empty() { self.log(agent, task, 0, "diff", &diff_stat); }
                self.nudges.lock().unwrap().remove(&agent);
                let _ = self.finish(agent, task, &e);
            }
            (Some(e), None) if self.finish(agent, task, &e) => {
                let row = self.db.get("select provider from tasks where id=?", args!(task)).unwrap_or(json!({}));
                let cur_p = { let p = s(&row["provider"]); if p.is_empty() { self.engine_name().into() } else { p } };
                super::router::record_provider_healthy(self, &cur_p);
            }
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
                let row = self.db.get("select provider, effort from tasks where id=?", args!(task)).unwrap_or(json!({}));
                let cur_p = { let p = s(&row["provider"]); if p.is_empty() { self.engine_name().to_string() } else { p } };
                let err_kind = super::router::record_provider_failure(self, &cur_p, &why);
                let is_quota = matches!(err_kind, super::router::ProviderErrorKind::Cooldown(_));
                let is_expired = matches!(err_kind, super::router::ProviderErrorKind::Expired);
                if is_quota || is_expired {
                    let cand = ["antigravity", "claude", "codex"];
                    let next_prov = super::router::pick_healthy_failover(self, &cur_p, &cand)
                        .filter(|p| crate::setup::probe_account(&self.state, p).1)
                        .or_else(|| self.quota_failover_provider(task).map(String::from).filter(|p| super::router::is_provider_available(self, p)));
                    if let Some(next_prov) = next_prov {
                        let cur_lbl = crate::setup::label(&cur_p);
                        self.db.run("update tasks set status='queued', resume_at=0, updated=? where id=? and status!='dropped'", args!(now(), task));
                        if let Ok(sw) = self.update_task_config(task, &json!({"provider": next_prov.as_str(), "effort": s(&row["effort"]), "resume": true})) {
                            let nl = crate::setup::label(&next_prov);
                            let cause = if is_expired { "expired subscription or sign-in error" } else { "quota/rate limit" };
                            let note = format!("Auto-switched provider from {cur_lbl} to {nl} ({}) after {cause} ({why}). Re-sign in or switch back anytime in Settings → AI & Harnesses.", s(&sw["model"]));
                            self.db.run("update tasks set progress=?, updated=? where id=?", args!(format!("[failover] Switched to {nl} after {cur_lbl} {cause}"), now(), task));
                            self.log(agent, task, 0, "hive", &note);
                            self.bump(); return;
                        }
                    }
                }
                if is_goal {
                    let is_transient = is_quota || ["502", "503", "504", "timed out", "connection reset", "unexpected eof", "stream disconnected"].iter().any(|k| low_err.contains(k));
                    if is_transient {
                        let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
                        if n <= 8 {
                            let wait_secs = Self::backoff_retry_secs(n);
                            let (mins, resume_at) = (wait_secs.div_ceil(60), now() + (wait_secs as i64) * 1000);
                            if !is_quota && n >= 2 { self.db.run("update agents set thread=NULL where id=?", args!(agent)); }
                            self.db.run("update tasks set status='queued', needs_is_error=1, resume_at=?, why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
                                args!(resume_at, why.clone(), format!("Switch provider/model below to retry now, or auto-resuming in {mins}m"), format!("[queued] Auto-retrying in {mins}m"), now(), task));
                            self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                            self.log(agent, task, 0, "hive", &format!("Provider error ({why}). Goal mode retrying in {mins}m (attempt {n}/8)."));
                            self.schedule_quota_resume(task, wait_secs); self.bump(); return;
                        }
                    }
                }
                self.mark_needs(agent, task, &why, "Review the error above and reply to retry, switch model/provider, or drop this task.");
            }
            _ => {
                let n = { let mut m = self.nudges.lock().unwrap(); let e = m.entry(agent).or_insert(0); *e += 1; *e };
                if n <= (if is_goal { 8 } else { 2 }) && (is_goal || active_tokens <= 600_000) {
                    self.log(agent, task, 0, "gate", "missing structured end_turn");
                    self.spawn_turn(agent, "The task isn't finished and you didn't say why you stopped and what you need. Keep going.".into());
                } else {
                    let words = self.db.get("select text from log where agent_id=? and who in ('agent','hive','progress','command') and trim(text)!='' order by id desc limit 1", args!(agent)).map(|r| s(&r["text"])).unwrap_or_default();
                    let why = if words.trim().is_empty() { "Agent exited 3 times without producing output or calling end_turn.".into() } else { format!("Agent stopped 3 times without finishing: {}", short(words.trim(), 500)) };
                    self.mark_needs(agent, task, &why, "Check provider sign-in/usage limits in Settings, or reply to retry, switch model, or drop.");
                }
            }
        }
        self.bump();
    }

    fn mark_needs(&self, agent: i64, task: i64, why: &str, need: &str) {
        self.db.run(
            "update tasks set status='needs', needs_is_error=1, resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
            args!(why, need, format!("[needs] {}", short(why, 220)), now(), task),
        );
        self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
    }

    fn mark_needs_gate(&self, agent: i64, task: i64, why: &str, need: &str) {
        // Completion-gate pauses are Hive harness checks, NOT model/provider crashes — keep needs_is_error=0 so UI doesn't show "Switch to Codex".
        self.db.run(
            "update tasks set status='needs', needs_is_error=0, resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
            args!(why, need, format!("[needs] {}", short(why, 220)), now(), task),
        );
        self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
    }

}

fn is_git_mutating_command(cmd: &str) -> bool {
    let mut it = cmd.split_whitespace().peekable();
    while let Some(tok) = it.next() {
        if tok == "git" {
            while let Some(&next) = it.peek() {
                if matches!(next, "-C" | "-c" | "--git-dir" | "--work-tree") { it.next(); it.next(); }
                else if next.starts_with('-') { it.next(); }
                else {
                    if matches!(next, "commit" | "apply" | "cherry-pick" | "merge" | "rebase" | "am" | "revert" | "rm" | "mv") {
                        return true;
                    }
                    break;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod hygiene_and_dependency_tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn completion_gates_and_end_tasks_enforce_outcome_hygiene_and_broad_deps() {
        let state = std::env::temp_dir().join(format!("hive-gates-test-{}", std::process::id()));
        std::fs::create_dir_all(state.join("files")).unwrap();
        std::fs::write(state.join("files").join("preview.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let req = hive.db.run("insert into requests(text, node, context, status, at) values('Outcome Hygiene: install font, update schema, verify schema, read docs A and B, rewrite docs, deploy prod, global deploy audit, second prod deploy, toggle Kakao Pay in Stripe Dashboard','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
        let tid = hive.add_task(req, &json!({"title": "Outcome Hygiene", "quote": "Outcome Hygiene: install font, update schema, verify schema, read docs A and B, rewrite docs, deploy prod, global deploy audit, second prod deploy", "nodes": ["vm"], "mode": "direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Outcome Hygiene','working',?,?)", args!(tid, now(), now()));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));
        let (hidden, inverted, broken, good) = ("Installed font.\n<details><summary>Render</summary>![Sample](/api/files/preview.png)</details>", format!("{}\n<details><summary>Details</summary>Four brief bullets.</details>", "Long verbose setup narrative explaining every step ".repeat(16)), "Fixed modal.\n\n![QR](/api/files/staging_qa/01_qr.png)", "Installed font and opened ready-to-type sample.\n\n![Sample](/api/files/preview.png)");
        assert!(gate_completion(&json!({"done": true, "outcome": "Done cleanly."}), &TurnEvidence::default()).is_none() && hive.instructions(&hive.db.get("select * from tasks where id=?", args!(tid)).unwrap()).contains("visible screenshots/links above `<details>`"));
        assert_eq!((hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": hidden})).unwrap_err().0, hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": inverted})).unwrap_err().0, hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": broken})).unwrap_err().0, hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": good})).is_ok()), ("outcome hygiene", "outcome hygiene", "broken outcome file reference", true));
        let cid = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title": "Install font", "quote": "install font", "estimated_mins": 5}), aid, tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
        assert!(hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": hidden}), aid, tid).unwrap_err().contains("Do not hide screenshots or images") && hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": inverted}), aid, tid).unwrap_err().contains("Outcome is inverted") && hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": good}), aid, tid).is_ok());
        // Unresolved owner secret/key prerequisite blocks done=true until paused (needs) or tracked via an open assignee='owner' task.
        let unmet = "Route deployed (falling back to fixed link until the secret STRIPE_SECRET_KEY is added via `npx wrangler secret put STRIPE_SECRET_KEY`).";
        assert_eq!(hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": unmet})).unwrap_err().0, "unmet owner prerequisite");
        let sec_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Wire Stripe checkout','Wire checkout','working',?,'checklist',1,1)", args!(req, aid));
        assert!(hive.tool_inner("end_tasks", &json!({"task": sec_tid, "done": true, "outcome": unmet}), aid, tid).unwrap_err().contains("Unresolved owner"));
        let _own_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,assignee,at,updated) values(?,'Add STRIPE_SECRET_KEY to Worker','Add key','open',?,'checklist','owner',1,1)", args!(req, aid));
        assert!(hive.tool_inner("end_tasks", &json!({"task": sec_tid, "done": true, "outcome": unmet}), aid, tid).is_ok());
        let b1: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks": [{"title": "Update schema", "quote": "update schema", "estimated_mins": 5, "writes": ["src/schema.ts"]}, {"title": "Verify schema", "quote": "verify schema", "estimated_mins": 4, "reads": ["src/schema.ts"], "writes": ["tests/schema.test.ts"]}, {"title": "Read docs A", "quote": "read docs A", "estimated_mins": 3, "reads": ["docs/spec.md"]}, {"title": "Read docs B", "quote": "read docs B", "estimated_mins": 3, "reads": ["docs/spec.md"]}, {"title": "Rewrite docs", "quote": "rewrite docs", "estimated_mins": 4, "writes": ["docs/spec.md"]}, {"title": "Deploy prod", "quote": "deploy prod", "estimated_mins": 5, "writes": ["deploy:prod"]}, {"title": "Global deploy audit", "quote": "global deploy audit", "estimated_mins": 4, "writes": ["deploy"]}]}), aid, tid).unwrap())).unwrap();
        let ts = b1["tasks"].as_array().unwrap();
        let (t_schema, t_r1, t_r2, t_dep, t_dep2) = (ts[0]["id"].as_i64().unwrap(), ts[2]["id"].as_i64().unwrap(), ts[3]["id"].as_i64().unwrap(), ts[5]["id"].as_i64().unwrap(), ts[6]["id"].as_i64().unwrap());
        assert_eq!((&ts[1]["status"], &ts[1]["depends_on"], &ts[2]["status"], ts[2].get("depends_on"), &ts[3]["status"], ts[3].get("depends_on"), &ts[4]["status"], &ts[4]["depends_on"], &ts[6]["status"], &ts[6]["depends_on"]), (&json!("waiting_on"), &json!([t_schema]), &json!("working"), None, &json!("working"), None, &json!("waiting_on"), &json!([t_r1, t_r2]), &json!("waiting_on"), &json!([t_dep])));
        assert!(s(&b1["tip"]).contains("start ALL non-dependent tasks immediately in parallel"));
        hive.tool_inner("end_tasks", &json!({"task": t_dep, "done": false, "why": "Need deploy approval", "need": "Approve deploy?", "options": [{"label": "Approve", "recommended": true}]}), aid, tid).unwrap();
        let after_needs: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Second prod deploy", "quote": "second prod deploy", "estimated_mins": 3, "writes": ["deploy:prod"]}), aid, tid).unwrap())).unwrap();
        assert_eq!((&after_needs["tasks"][0]["status"], &after_needs["tasks"][0]["depends_on"]), (&json!("waiting_on"), &json!([t_dep, t_dep2])));
        // Online Hive Safari extension blocks punting Stripe Dashboard steps to the owner until browser_* is attempted or a human-only gate is hit.
        hive.db.run("insert into nodes(id,kind,name,tools,seen) values('browser-safari','browser','Safari','[]',?)", args!(now()));
        let stripe_punt = "Toggle Kakao Pay ON inside https://dashboard.stripe.com/settings/payment_methods — we do not have your Stripe login.";
        let punt_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Enable Stripe wallets','Enable wallets','working',?,'checklist',1,1)", args!(req, aid));
        assert!(hive.tool_inner("end_tasks", &json!({"task": punt_tid, "done": false, "why": "Need dashboard toggle", "need": stripe_punt, "options": [{"label": "I'll do it", "recommended": true}]}), aid, tid).unwrap_err().contains("hive_hive:device"));
        assert!(hive.tool_inner("add_tasks", &json!({"title": "Toggle Kakao Pay in Stripe Dashboard", "quote": "toggle Kakao Pay in Stripe Dashboard", "assignee": "owner", "estimated_mins": 5}), aid, tid).unwrap_err().contains("Safari"));
        assert!(hive.end_task(punt_tid, &json!({"done": false, "why": "Need dashboard", "need": stripe_punt, "options": [{"label": "OK"}]})).unwrap_err().contains("hive_hive:device"));
        assert!(hive.tool_inner("end_tasks", &json!({"task": punt_tid, "done": false, "why": "Stripe 2FA Passkey required", "need": "Approve Stripe Passkey 2FA on dashboard.stripe.com", "options": [{"label": "Approved 2FA", "recommended": true}]}), aid, tid).is_ok());
        hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_click','{\"tab\":1,\"i\":4}','{\"text\":\"Clicked on https://dashboard.stripe.com/settings/payment_methods\"}','done',?,?)", args!(aid, now()));
        assert!(hive.check_browser_autonomy_before_punt(aid, punt_tid, stripe_punt).is_ok());
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn deferred_work_gate_blocks_untracked_roadmap_and_allows_tracked_waiting_on_tasks() {
        let state = std::env::temp_dir().join(format!("hive-deferred-gate-{}", std::process::id()));
        std::fs::create_dir_all(state.join("files")).unwrap();
        let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let req = hive.db.run("insert into requests(text, node, context, status, at) values('Ship ingestion pipeline, rotate staging TLS certificate, build Parquet export pipeline for nightly snapshots, and publish benchmark report and dataset paper','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
        let root_tid = hive.add_task(req, &json!({"title": "Ingestion pipeline", "quote": "Ship ingestion pipeline", "nodes": ["vm"], "mode": "direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Ingestion pipeline','working',?,?)", args!(root_tid, now(), now()));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));
        let add = |a: Value| -> Value { serde_json::from_str(&s(&hive.tool_inner("add_tasks", &a, aid, root_tid).unwrap())).unwrap() };
        let work_tid = add(json!({"title": "Ship ingestion worker", "quote": "Ship ingestion pipeline", "estimated_mins": 10}))["tasks"][0]["id"].as_i64().unwrap();
        let def_out = "Shipped ingestion worker and verified 48 tests.\n\n### Future Roadmap (Deferred)\n1. Build Parquet export pipeline for nightly snapshots\n2. Publish benchmark report and dataset paper\n";
        assert!(hive.tool_inner("end_tasks", &json!({"task": work_tid, "done": true, "outcome": def_out}), aid, root_tid).unwrap_err().contains("deferred/future work not tracked as Hive tasks"));
        hive.db.run("update tasks set status='done' where id=?", args!(work_tid));
        let (tag_root, err_root) = hive.check_completion_gates(aid, root_tid, &json!({"done": true, "outcome": def_out})).unwrap_err();
        assert_eq!(tag_root, "untracked deferred work");
        assert!(err_root.contains("deferred/future work not tracked as Hive tasks"));
        hive.db.run("update tasks set status='working' where id=?", args!(work_tid));
        // Even with an UNRELATED waiting_on task, untracked deferred items are still rejected.
        let prereq_tid = add(json!({"title": "Collect 30 days of nightly snapshots", "quote": "nightly snapshots", "assignee": "owner", "estimated_mins": 10}))["tasks"][0]["id"].as_i64().unwrap();
        let _unrelated = add(json!({"title": "Rotate staging TLS certificate", "quote": "rotate staging TLS certificate", "estimated_mins": 5, "depends_on": [prereq_tid]}));
        assert!(hive.tool_inner("end_tasks", &json!({"task": work_tid, "done": true, "outcome": def_out}), aid, root_tid).unwrap_err().contains("deferred/future work not tracked as Hive tasks"));
        // Adding matching waiting_on tasks via depends_on=[prereq_tid] lets done=true pass both with and without #<id> citations.
        let added = add(json!({"tasks": [
            {"title": "Build Parquet export pipeline for nightly snapshots", "quote": "build Parquet export pipeline for nightly snapshots", "estimated_mins": 15, "depends_on": [prereq_tid]},
            {"title": "Publish benchmark report and dataset paper", "quote": "publish benchmark report and dataset paper", "estimated_mins": 20, "depends_on": [prereq_tid]}
        ]}));
        let (d1, d2) = (added["tasks"][0]["id"].as_i64().unwrap(), added["tasks"][1]["id"].as_i64().unwrap());
        assert_eq!((&added["tasks"][0]["status"], &added["tasks"][1]["status"]), (&json!("waiting_on"), &json!("waiting_on")));
        assert!(hive.tool_inner("end_tasks", &json!({"task": work_tid, "done": true, "outcome": def_out}), aid, root_tid).is_ok());
        assert!(hive.check_completion_gates(aid, root_tid, &json!({"done": true, "outcome": def_out})).is_ok());
        let cited = format!("Shipped ingestion worker.\n\n### Future Roadmap (Deferred)\n1. Build Parquet export pipeline (#{d1})\n2. Publish benchmark report (#{d2})\n");
        assert!(hive.check_completion_gates(aid, root_tid, &json!({"done": true, "outcome": cited})).is_ok());
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn pause_outcome_rejects_dangling_pointers_and_preserves_rich_prior_drafts() {
        let state = std::env::temp_dir().join(format!("hive-pause-preserve-{}", std::process::id()));
        std::fs::create_dir_all(state.join("files")).unwrap();
        let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), "http://127.0.0.1:8790".into());
        hive.db.run("insert into tokens(hash,node,at) values(?,'test',1)", args!(crate::api::hash("test")));
        let req_id = hive.db.run("insert into requests(text, node, context, status, at) values('Grant drafts','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
        let ext_tid = hive.add_task(req_id, &json!({"title": "Grant drafts", "quote": "Draft applications", "nodes": ["mac"], "mode": "external", "agent": "antigravity:grant-ext"}));
        let root_tid = hive.add_task(req_id, &json!({"title": "Grant drafts worker", "quote": "Draft applications", "nodes": ["vm"], "mode": "direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Grant drafts','working',?,?)", args!(root_tid, now(), now()));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));
        let rich = format!("### Draft A\n{}\n\n### Draft B\n{}", "Complete application draft covering architecture, impact, and timeline. ".repeat(6), "Detailed research grant section ready for submission. ".repeat(5));
        let post_end = |tid: i64, body: Value| crate::api::handle(&hive, crate::http::Req { method: "POST".into(), path: format!("/api/tasks/{tid}/end"), query: Default::default(), headers: [("authorization".into(), "Bearer test".into())].into_iter().collect(), body: body.to_string().into_bytes(), peer: "127.0.0.1".into() });
        assert_eq!(post_end(root_tid, json!({"done": true, "outcome": "Stale external close"})).status, 409);
        hive.db.run("update tasks set outcome=?, status='working' where id=?", args!(rich.clone(), ext_tid));
        let bad_stub = "1. First form submitted. (See full Drafts A–C in the prior grant report above — ready once you approve.)";
        assert_eq!(post_end(ext_tid, json!({"done": false, "why": "Need approval", "need": "Approve remaining drafts", "outcome": bad_stub, "options": [{"label": "Approve", "recommended": true}]})).status, 400);
        let after_bad = hive.db.get("select status, outcome from tasks where id=?", args!(ext_tid)).unwrap();
        assert_eq!((s(&after_bad["status"]), s(&after_bad["outcome"])), ("working".into(), rich.clone()));
        let delta = "1. First form submitted.\n2. Remaining application drafts are ready for approval.";
        assert_eq!(post_end(ext_tid, json!({"done": false, "why": "Ready for review", "need": "Review the full drafts below and approve.", "outcome": delta, "outcome_html": "<div>v2 chart</div>", "options": [{"label": "Approve", "recommended": true}]})).status, 200);
        let p1 = crate::db::catchup_view::task_outcome_payload(&hive, ext_tid).unwrap();
        let h1 = p1["outcome_history"].as_array().unwrap();
        assert_eq!((s(&p1["outcome"]).as_str(), h1.len(), p1["outcome_rev_count"].as_i64()), (delta, 2, Some(2)));
        assert_eq!((s(&h1[0]["outcome"]).as_str(), h1[0]["rev"].as_i64(), h1[0]["is_current"].as_bool()), (rich.as_str(), Some(1), Some(false)));
        assert_eq!((s(&h1[1]["outcome"]).as_str(), h1[1]["rev"].as_i64(), h1[1]["is_current"].as_bool()), (delta, Some(2), Some(true)));
        // Idempotent repeat of identical outcome must NOT create a duplicate archived revision.
        assert_eq!(post_end(ext_tid, json!({"done": false, "why": "Ready for review", "need": "Review the full drafts below and approve.", "outcome": delta, "outcome_html": "<div>v2 chart</div>", "options": [{"label": "Approve", "recommended": true}]})).status, 200);
        assert_eq!(crate::db::catchup_view::task_outcome_payload(&hive, ext_tid).unwrap()["outcome_history"].as_array().unwrap().len(), 2);
        // Completing the task archives v2 (with its outcome_html) and serves archived HTML via ?rev=<id>.
        assert_eq!(post_end(ext_tid, json!({"done": true, "outcome": "All applications submitted.", "outcome_html": "<div>v3 final</div>"})).status, 200);
        let p2 = crate::db::catchup_view::task_outcome_payload(&hive, ext_tid).unwrap();
        let h2 = p2["outcome_history"].as_array().unwrap();
        assert_eq!((h2.len(), s(&h2[0]["outcome"]).as_str(), s(&h2[1]["outcome"]).as_str(), s(&h2[2]["outcome"]).as_str()), (3, rich.as_str(), delta, "All applications submitted."));
        let v2_id = h2[1]["id"].as_i64().unwrap();
        assert!(v2_id > 0);
        let rev_view = crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: format!("/api/tasks/{ext_tid}/outcome/view"), query: [("rev".into(), v2_id.to_string())].into_iter().collect(), headers: [("authorization".into(), "Bearer test".into())].into_iter().collect(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(rev_view.status, 200);
        assert!(String::from_utf8_lossy(&rev_view.body).contains("<div>v2 chart</div>"));
        let sub_tid = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title": "Review grant drafts", "quote": "Grant drafts", "estimated_mins": 10}), aid, root_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
        hive.db.run("update tasks set outcome=? where id=?", args!(rich.clone(), sub_tid));
        hive.tool_inner("end_tasks", &json!({"task": sub_tid, "done": false, "why": "Updated status", "need": "Approve Draft B", "outcome": "Second status note: budget line verified.", "options": [{"label": "Approve Draft B", "recommended": true}]}), aid, root_tid).unwrap();
        let sub_p = crate::db::catchup_view::task_outcome_payload(&hive, sub_tid).unwrap();
        let sub_h = sub_p["outcome_history"].as_array().unwrap();
        assert_eq!((sub_h.len(), s(&sub_h[0]["outcome"]).as_str(), s(&sub_h[1]["outcome"]).as_str()), (2, rich.as_str(), "Second status note: budget line verified."));
        let empty_tid = hive.add_task(req_id, &json!({"title": "Email outreach", "quote": "Draft outreach", "nodes": ["vm"], "mode": "direct"}));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, empty_tid));
        assert!(hive.tool_inner("ask_owner", &json!({"question": "Review the draft emails above and pick one", "grounded_in": "Checked inbox", "options": [{"label": "Send A", "recommended": true}]}), aid, empty_tid).is_err());
        assert!(hive.tool_inner("ask_owner", &json!({"question": "Use SQLite or Postgres?", "grounded_in": "Checked db.rs", "options": [{"label": "SQLite", "recommended": true}, {"label": "Postgres"}]}), aid, empty_tid).is_ok());
        hive.db.run("update tasks set outcome=?, status='working' where id=?", args!(rich, empty_tid));
        assert!(hive.tool_inner("ask_owner", &json!({"question": "Review the draft emails above and confirm", "grounded_in": "Drafted options", "options": [{"label": "Send", "recommended": true}]}), aid, empty_tid).is_ok());
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn untried_sso_and_host_scoped_browser_autonomy_gate_blocks_passive_and_unrelated_bypasses() {
        let state = std::env::temp_dir().join(format!("hive-sso-gate-{}", std::process::id()));
        std::fs::create_dir_all(state.join("files")).unwrap();
        let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.db.run("insert into nodes(id,kind,name,tools,seen) values('browser-safari','browser','Safari','[]',?)", args!(now()));
        let req_id = hive.db.run("insert into requests(text, node, context, status, at) values('Apply portal','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
        let tid = hive.add_task(req_id, &json!({"title": "Apply portal", "quote": "Submit form", "nodes": ["vm"], "mode": "direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Apply portal','working',?,?)", args!(tid, now(), now()));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));
        let t0 = now();
        let read_out = "Sign In\nhttps://portal.example.org/acc/l\nSign in to your account\nElements:\n[1] input \"Email\"\n[2] input \"Password\"\n[6] button \"google signin\"\n";
        assert!(hive.auth_sso_browser_hint("browser_read", "", read_out).unwrap().contains("google signin"));
        assert!(hive.auth_sso_browser_hint("browser_open", "https://portal.example.org/acc/l", "").unwrap().contains("browser_read"));
        hive.cache_ui_elements("browser_read", &json!({"browser":"browser-safari","tab":5}), read_out);
        hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_open','{\"url\":\"https://portal.example.org/acc/l\",\"keep_open\":true}','{\"text\":\"Tab 5: Sign In\\nhttps://portal.example.org/acc/l\"}','done',?,?)", args!(aid, t0 - 3000));
        hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_read','{\"tab\":5}',?,'done',?,?)", args!(json!({"text": read_out}).to_string(), aid, t0 - 2000));
        hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_close','{\"tab\":9}','{\"text\":\"Closed https://other.example.com\"}','done',?,?)", args!(aid, t0 - 1000));
        let punt_need = "I opened portal.example.org in Safari — sign in with Google SSO or password + reCAPTCHA so I can continue.";
        let err = hive.end_task(tid, &json!({"done": false, "why": "Portal login needed", "need": punt_need, "options": [{"label": "Signed in", "recommended": true}]})).unwrap_err();
        assert!(err.contains("google signin") && err.contains("portal.example.org"), "got: {err}");
        // Native worker ask_owner also enforces browser/SSO autonomy before punting.
        let ask_err = hive.tool_inner("ask_owner", &json!({"question": punt_need, "grounded_in": "Opened portal.example.org", "options": [{"label": "Signed in", "recommended": true}]}), aid, tid).unwrap_err();
        assert!(ask_err.contains("google signin"), "got: {ask_err}");
        // Unrelated browser_click on other.example.com does NOT unblock portal.example.org.
        hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_click','{\"tab\":9,\"i\":2}','{\"text\":\"Clicked on https://other.example.com\"}','done',?,?)", args!(aid, t0 - 500));
        assert!(hive.check_browser_autonomy_before_punt(aid, tid, punt_need).is_err());
        // Once the agent actually clicks on portal.example.org after seeing SSO, genuine post-click reCAPTCHA/2FA pause is allowed.
        hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_click','{\"tab\":5,\"i\":6}','{\"text\":\"Clicked google signin on https://portal.example.org/acc/l\"}','done',?,?)", args!(aid, t0));
        assert!(hive.check_browser_autonomy_before_punt(aid, tid, punt_need).is_ok());
        assert!(hive.end_task(tid, &json!({"done": false, "why": "Post-SSO reCAPTCHA challenge", "need": punt_need, "options": [{"label": "Solved challenge", "recommended": true}]})).is_ok());
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn native_ask_owner_and_end_tasks_support_structured_fields_and_backwards_compat() {
        let state = std::env::temp_dir().join(format!("hive-fields-gate-{}", std::process::id()));
        std::fs::create_dir_all(state.join("files")).unwrap();
        let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let req = hive.db.run("insert into requests(text, node, context, status, at) values('Structured review: confirm WASM scope and classic options task','mac','{}','done',?)", args!(now()));
        let root_tid = hive.add_task(req, &json!({"title": "OpenAI Grant", "quote": "Submit grant", "nodes": ["vm"], "mode": "direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','OpenAI Grant','working',?,?)", args!(root_tid, now(), now()));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));

        // 1. Native ask_owner with structured fields (no explicit options needed) persists fields and exposes clarify.fields
        assert!(ops::normalize_clarify_fields(&json!("bad")).is_err() && ops::normalize_clarify_fields(&json!([{"label":"","kind":"text"}])).is_err() && ops::normalize_clarify_fields(&json!([{"label":"Stage","kind":"choice","options":[]}])).is_err() && ops::normalize_clarify_fields(&json!([{"label":"Stage","kind":"bogus"}])).is_err());
        let fields = json!([
            {"id": "org_id", "label": "Organization ID", "kind": "text", "placeholder": "org-...", "hint": "Find in Org Settings", "required": true},
            {"id": "timeline", "label": "Timeline", "kind": "choice", "options": [{"label": "6 months"}, {"label": "12 months", "recommended": true}], "required": true},
            {"id": "solo", "label": "Solo project", "kind": "toggle", "default": "true"},
            {"id": "confirm_submit", "label": "Submit live form", "kind": "confirm", "default": "true", "required": true}
        ]);
        let ask_res = hive.tool_inner("ask_owner", &json!({"question": "Confirm application details", "grounded_in": "Mapped 20 SMApply fields", "fields": fields}), aid, root_tid).unwrap();
        assert!(s(&ask_res).contains("Paused and presented options"));
        let root_cl = ops::open_clarify_for(&hive, root_tid);
        let root_out = crate::db::catchup_view::task_outcome_payload(&hive, root_tid).unwrap();
        let root_snap = crate::db::catchup_view::catchup_snapshot(&hive, root_tid).unwrap();
        assert_eq!((root_cl["fields"].as_array().map(Vec::len), s(&root_cl["fields"][1]["default"]), root_cl["options"].as_array().map(Vec::len), root_out["clarify"]["fields"].as_array().map(Vec::len), root_snap["waiting"]["fields"].as_array().map(Vec::len)), (Some(4), "12 months".into(), Some(1), Some(4), Some(4)));

        // 2. Native end_tasks(done=false, fields=...) on a checklist sibling isolates per-task clarify payloads
        let sub_tid = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title": "Confirm WASM scope", "quote": "confirm WASM scope", "estimated_mins": 5}), aid, root_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
        let classic_tid = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title": "Classic options task", "quote": "classic options task", "estimated_mins": 3}), aid, root_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
        let sub_fields = json!([{"id": "wasm", "label": "Compile to WASM", "kind": "toggle", "default": "true", "hint": "4ms p95 vs 19ms JS"}]);
        assert!(hive.tool_inner("end_tasks", &json!({"task": sub_tid, "done": false, "why": "Checked benchmarks", "need": "Confirm WASM scope", "fields": sub_fields}), aid, root_tid).is_ok());
        assert!(hive.tool_inner("end_tasks", &json!({"task": classic_tid, "done": false, "why": "Need route", "need": "Pick storage?", "options": [{"label": "SQLite", "recommended": true}, {"label": "Postgres"}]}), aid, root_tid).is_ok());
        assert_eq!((ops::open_clarify_for(&hive, sub_tid)["fields"].as_array().map(Vec::len), ops::open_clarify_for(&hive, classic_tid).get("fields").is_none()), (Some(1), true));

        // Required field validation rejects missing or blank required fields without mutating task status
        assert!(ops::answer_clarification(&hive, root_tid, &json!({"answers": {"timeline": "6 months"}})).unwrap_err().contains("Organization ID"));
        assert!(ops::answer_clarification(&hive, root_tid, &json!({"answers": {"org_id": "   "}})).is_err());
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(root_tid)).unwrap()["status"]), "needs");

        // Answering sub_tid unlocks ONLY sub_tid; root_tid and classic_tid remain untouched in needs
        let sub_ans = ops::answer_clarification(&hive, sub_tid, &json!({"answers": {"wasm": true}})).unwrap();
        assert_eq!(s(&sub_ans["answer"]), "Compile to WASM: Yes");
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(sub_tid)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(root_tid)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(classic_tid)).unwrap()["status"]), ops::open_clarify_for(&hive, root_tid)["fields"].as_array().map(Vec::len)), ("working".into(), "needs".into(), "needs".into(), Some(4)));

        // Answering root_tid merges defaults, formats clean lines, persists resolved answers, delivers message, and unlocks ONLY root_tid
        let root_ans = ops::answer_clarification(&hive, root_tid, &json!({"answers": {"org_id": "org-abc123", "solo": false}, "note": "Keep Q11 brief"})).unwrap();
        let ans_s = s(&root_ans["answer"]);
        assert!(ans_s.contains("Organization ID: org-abc123") && ans_s.contains("Timeline: 12 months") && ans_s.contains("Solo project: No") && ans_s.contains("Submit live form: Yes"), "got: {ans_s}");
        let delivered = hive.db.get("select text from log where task_id=? and who='owner' order by id desc limit 1", args!(root_tid)).map(|r| s(&r["text"])).unwrap_or_default();
        assert!(delivered.contains("Organization ID: org-abc123") && delivered.contains("Solo project: No") && delivered.contains("Keep Q11 brief"));
        let traj: Value = serde_json::from_str(&s(&hive.db.get("select data_json from objects where kind='clarification_trajectory' and scope=? order by id desc limit 1", args!(format!("task:{root_tid}"))).unwrap()["data_json"])).unwrap();
        assert_eq!((&traj["answers"]["org_id"], &traj["answers"]["solo"], &traj["answers"]["timeline"], traj["fields"].as_array().map(Vec::len)), (&json!("org-abc123"), &json!(false), &json!("12 months"), Some(4)));
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(root_tid)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(classic_tid)).unwrap()["status"])), ("working".into(), "needs".into()));

        // Backwards compatibility: classic options-only ask/clarify still works identically
        let classic_ans = ops::answer_clarification(&hive, classic_tid, &json!({"option_index": 0})).unwrap();
        assert_eq!((&classic_ans["ok"], s(&classic_ans["choice"]), classic_ans.get("answers").is_none(), s(&hive.db.get("select status from tasks where id=?", args!(classic_tid)).unwrap()["status"])), (&json!(true), "SQLite".into(), true, "working".into()));
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn verify_diff_input_includes_stat_truncation_notice_and_code_first_guidance() {
        let lock_chunk = format!("diff --git a/Cargo.lock b/Cargo.lock\n{}", "+lockline\n".repeat(400));
        let code_chunk = format!("diff --git a/cloud/server/hive/gates.rs b/cloud/server/hive/gates.rs\n+fn real_fix() {{}}\n{}", "+code\n".repeat(120));
        let full_diff = format!("{lock_chunk}\n{code_chunk}");
        let stat = " Cargo.lock               | 400 ++++\n cloud/server/hive/gates.rs | 121 ++++\n 2 files changed, 521 insertions(+)";
        let formatted = Hive::format_verifier_input("HEAD~1", "Ship large refactor", "Fix verifier truncation", stat, &full_diff, &["cloud/server/new.rs".into()], 1_500);
        assert!(formatted.contains("Git diff --stat (HEAD~1):"));
        assert!(formatted.contains("cloud/server/hive/gates.rs | 121"));
        assert!(formatted.contains("Untracked new files (1): cloud/server/new.rs"));
        assert!(formatted.contains("Diff excerpt truncated:"));
        assert!(formatted.contains("do NOT reject solely due to inline diff truncation"));
        assert!(formatted.contains("fn real_fix()"), "code diff must be prioritized ahead of Cargo.lock when truncating");
        assert!(Hive::VERIFIER_PROMPT.contains("inspect the listed changed files directly in cwd"));
        assert!(Hive::VERIFIER_PROMPT.contains("NEVER reject solely because the inline diff excerpt was truncated"));
    }
}
