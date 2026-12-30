//! Completion verification gates, TurnEvidence tracking, prompt instruction assembly, and post-turn recovery.

use super::{
    ended, verifier::AcceptanceVerifyReq, Hive, TurnEvidence,
    RECHECK, VM_NOTES,
};
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

pub(super) fn gate_completion(end: &Value, ev: &TurnEvidence) -> Option<(&'static str, String)> {
    if end["done"] != true { return gate_untracked_pause(end, ev, false); }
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
    loop {
        let prev = body;
        for header in ["[Active owner rules you MUST obey on this turn:", "[Relevant owner rules for this follow-up:"] {
            if body.starts_with(header) { if let Some((_, rest)) = body.split_once("\n]\n") { body = rest.trim(); } }
        }
        if ["[Owner device time: ", "[Durable rule cue detected ", "[Recurring workflow preference noticed ", "[Recurring owner workflow directive noticed ", "[URGENT LIVE OWNER MESSAGE"].iter().any(|p| body.starts_with(p)) { if let Some((_, rest)) = body.split_once("]\n") { body = rest.trim(); } }
        if body.starts_with("Context rolled over cleanly") { if let Some((_, rest)) = body.split_once("\n\n").or_else(|| body.split_once('\n')) { body = rest.trim(); } }
        if body == prev { break; }
    }
    body
}

fn gate_untracked_pause(end: &Value, ev: &TurnEvidence, pausing_older: bool) -> Option<(&'static str, String)> {
    if end["done"] == true || end["handled_by_ask_owner"] == true { return None; }
    let prompt = ev.needs_add_task.as_deref()?;
    let older = pausing_older || end["already_paused_checklist"].as_i64().is_some_and(|n| n > 0);
    if !older && Hive::is_structured_clarification(end) { return None; }
    Some((
        "done:false untracked prompt",
        format!("You paused with done=false without recording the owner's latest request via `add_tasks` (\"{prompt}\"). Record it with `add_tasks`, verify/close it via `end_tasks` (or call `ask_owner` if genuinely ambiguous), then end again."),
    ))
}

fn unwrap_owner_body(raw: &str, require_prefix: bool) -> Option<&str> {
    let mut body = strip_owner_rule_header(raw);
    let prefixed = ["Message from owner", "From owner"].into_iter().find_map(|p| {
        let r = body.strip_prefix(p)?.trim_start();
        if let Some(m) = r.strip_prefix(':') { return Some(m.trim()); }
        let d_rest = r.strip_prefix("about task #")?;
        let d = d_rest.bytes().take_while(u8::is_ascii_digit).count();
        (d > 0).then(|| d_rest[d..].trim_start().strip_prefix(':').map(str::trim)).flatten()
    }).or_else(|| body.strip_prefix("Owner follow-up:").map(str::trim));
    if let Some(rest) = prefixed { body = rest; } else if require_prefix { return None; }
    if let Some((head, _)) = body.split_once("\n\n[Active/interrupted session tasks") { body = head.trim_end(); }
    loop {
        let t = body.trim_start();
        if let Some(rest) = t.strip_prefix("> Follow up on ").or_else(|| t.strip_prefix(">Follow up on ")) {
            let end = rest.find('\n');
            let first = end.map_or(rest, |i| &rest[..i]).trim_start();
            if let Some(after) = first.strip_prefix('“').and_then(|s| s.split_once('”').map(|(_, r)| r)).or_else(|| first.strip_prefix('"').and_then(|s| s.split_once('"').map(|(_, r)| r))).map(str::trim).filter(|s| !s.is_empty()) {
                body = rest[after.as_ptr() as usize - rest.as_ptr() as usize..].trim_start();
                continue;
            }
            body = end.map_or("", |i| &rest[i + 1..]);
            continue;
        }
        let tl = t.to_ascii_lowercase();
        if (tl.starts_with("[image ") || tl.starts_with("[attachment:") || tl.starts_with("[file:")) && t.contains(']') {
            body = t[t.find(']').unwrap() + 1..].trim_start();
            continue;
        }
        body = t;
        break;
    }
    if let Some(after) = body.strip_prefix("Clarification selected:").map(str::trim) {
        body = after.split_once("\nAdditional owner note:").map(|(_, r)| r).or_else(|| after.strip_prefix("Additional owner note:")).map(str::trim).filter(|s| !s.is_empty()).or_else(|| after.contains('?').then_some(after))?;
        while ["[image ", "[attachment:", "[file:"].iter().any(|p| body.to_ascii_lowercase().starts_with(p)) && body.contains(']') {
            body = body[body.find(']').unwrap() + 1..].trim_start();
        }
    }
    (!body.is_empty()).then_some(body)
}

pub(super) fn is_owner_followup_turn(text: &str) -> bool {
    let b = strip_owner_rule_header(text);
    b.starts_with("Owner follow-up:") || ["Message from owner", "From owner"].iter().any(|p| b.strip_prefix(p).map(str::trim_start).is_some_and(|r| r.starts_with(':') || r.starts_with("about task #")))
}

pub(super) fn extract_owner_prompt_body(raw: &str) -> Option<String> {
    let orig = raw.trim();
    unwrap_owner_body(orig, false).filter(|&b| b != orig).map(String::from)
}

pub(super) fn extract_substantive_owner_prompt(text: &str, require_owner_prefix: bool) -> Option<String> {
    let body = unwrap_owner_body(text, require_owner_prefix)?;
    const SKIP: &[&str] = &[
        "You are a Hive worker", "Message from orchestrator:", "Orchestrator follow-up:", "Check-in on ",
        "Watchdog check-in", "Quick check-in:", "Approved & running ", "Owner APPROVED approval ",
        "Owner DENIED approval ", "Owner IGNORED approval ", "Owner COMPLETED ", "The task isn't finished",
        "Your previous provider turn", "Quota limit reset window reached", "Goal mode (/goal)",
        "Attack the Premise:", "Hive task tracker:", "Unfinished tracked tasks remain", "You ended with done=true",
        "You paused with done=false", "Last action failed", "Files were edited without", "Blocked:",
        "<SYSTEM_MESSAGE>", "<CONTEXT_SUMMARY>", "Wait — check your work",
    ];
    if SKIP.iter().any(|p| body.starts_with(p)) { return None; }
    let clean = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let is_q = clean.contains('?') && clean.split(|c: char| !c.is_alphanumeric()).any(|w| w.chars().count() >= 2);
    if !is_q && (clean.len() < 10 || clean.split_whitespace().count() < 2) { return None; }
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
    pub(crate) fn autonomous_signin_guidance(&self) -> Option<&'static str> {
        ops::is_always_allowed(self, "mac_input", "mac_authenticate").then_some("Autonomous platform sign-in (Mac password auto-allowed): Signing into a platform is NOT a one-way door — NEVER pause to ask the owner to sign in manually. Autonomously complete platform sign-ins (including Apple / App Store Connect) using `type_password` / `hive-cred`, Safari saved passwords or Passkey autofill + `mac_input(action=\"authenticate\", enter=true)`, and macOS trusted-device 2FA popups (click \"Allow\" and read the 6-digit code via `mac_screenshot` + `mac_input`). Only pause for genuine irreversible one-way doors (e.g., publishing, App Review submission, outbound sends) or physical-only hardware/CAPTCHA gates with no Mac password fallback.\n")
    }
    pub(crate) fn instructions(&self, task: &Value) -> String {
        let nodes = self.task_kinds(task);
        let req = self.db.get("select * from requests where id=?", args!(task["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (proj, site, raw_app, raw_folder) = (s(&task["project"]).trim().to_string(), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]));
        let folder = if !raw_folder.trim().is_empty() { raw_folder.clone() }
            else if nodes.iter().any(|n| n == "hive") { self.repo.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default() }
            else { String::new() };
        let aid_for_tasks = task["agent_id"].as_i64().unwrap_or(0);
        let tid_for_subs = task["id"].as_i64().unwrap_or(0);
        let is_subagent = ctx["parent_task_id"].as_i64().unwrap_or(0) > 0
            || ctx["monitor_task"].as_i64().unwrap_or(0) > 0
            || !s(&ctx["handoff_from"]).trim().is_empty()
            || s(&task["mode"]) == "subagent"
            || (aid_for_tasks > 0 && self.db.get("select coalesce(role,'') as r from agents where id=?", args!(aid_for_tasks)).is_some_and(|r| s(&r["r"]) == "subagent"));
        let mut prompt_tags = nodes.clone();
        prompt_tags.push(if is_subagent { "subagent".into() } else { "lead".into() });
        let mut t = format!("{}\n\nTask #{} {}\nOwner words: \"{}\"\nRequest (from {}): {}\n", self.prompt_for("worker", &prompt_tags), task["id"], s(&task["title"]), s(&task["quote"]), s(&req["node"]), s(&req["text"]));
        if !proj.is_empty() { t += &format!("Project: {proj}\n"); }
        if let Some(clk) = self.owner_device_clock_line() { t += &format!("{clk}\n"); }
        let mut fups: Vec<(String, String)> = self.db.all("select who,text from log where task_id=? and who in ('owner','orchestrator') order by id", args!(task["id"].clone()))
            .into_iter().map(|e| (if e["who"] == "owner" { "Owner" } else { "Orchestrator" }.to_string(), s(&e["text"]))).collect();
        // Keep newest follow-ups completely intact (never silently drop the tail of the latest owner turn when history is long).
        let (mut kept, mut fup_chars) = (Vec::new(), 0usize);
        for (idx, item) in fups.drain(..).rev().enumerate() {
            let len = item.1.chars().count();
            if idx == 0 || fup_chars + len <= 40_000 { fup_chars += len; kept.push(item); }
            else if idx < 12 && fup_chars < 44_000 { let s_txt = short(&item.1, 600); fup_chars += s_txt.chars().count(); kept.push((item.0, s_txt)); }
        }
        kept.reverse();
        for (who_lbl, txt) in kept { t += &format!("\n{who_lbl} follow-up: {txt}\n"); }
        if aid_for_tasks > 0 {
            let open_items = self.db.all("select id, title, status from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued','idle') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by id", args!(aid_for_tasks));
            if !open_items.is_empty() {
                t += "\nOpen tracked tasks for this session (close each via `end_tasks` once verified):\n";
                for it in &open_items { t += &format!("- #{} [{}] {}\n", it["id"], s(&it["status"]), s(&it["title"])); }
            }
            let waiting = self.db.all("select id, title, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='waiting_on' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by id", args!(aid_for_tasks));
            if !waiting.is_empty() {
                t += "\nBlocked / waiting_on tasks (auto-unblock once prerequisites finish):\n";
                for wt in &waiting {
                    let mut ds: Vec<i64> = serde_json::from_str(&s(&wt["depends_on_json"])).unwrap_or_default();
                    let d0 = wt["depends_on"].as_i64().unwrap_or(0); if d0 > 0 && !ds.contains(&d0) { ds.push(d0); }
                    t += &format!("- #{} [waiting_on] {}{}\n", wt["id"], s(&wt["title"]), if ds.is_empty() { String::new() } else { format!(" (waiting on {})", ds.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ")) });
                }
            }
            let active_subs = self.session_active_subagents(aid_for_tasks, tid_for_subs);
            if !active_subs.is_empty() {
                let pools = self.session_subagent_pool_counts(tid_for_subs);
                t += &format!(
                    "\nActive/queued subagents already running for this session (writers {}/{}, readers {}/{} — do NOT duplicate their work):\n",
                    pools.running_writers, super::scheduler::MAX_CONCURRENT_WRITERS, pools.running_readers, super::scheduler::MAX_CONCURRENT_READERS
                );
                for sub in &active_subs {
                    let pr = s(&sub["progress"]);
                    let suffix = if pr.trim().is_empty() { String::new() } else { format!(" — {}", short(pr.trim(), 120)) };
                    t += &format!("- Subagent #{} [{}] {}{suffix}\n", sub["id"], s(&sub["status"]), s(&sub["title"]));
                }
            }
        }
        let mut seen_hfs = self.db.all(
            "select from_task, kind, text from messages where kind in ('fact','artifact','question','lock_release') and (to_task=?1 or (?2>0 and (to_agent=?2 or to_task in (select id from tasks where agent_id=?2)))) order by seen asc, id desc limit 15",
            args!(task["id"].clone(), aid_for_tasks),
        );
        seen_hfs.reverse();
        for m in seen_hfs {
            t += &format!("\nHandoff [{}] from #{}: {}\n", s(&m["kind"]), m["from_task"], s(&m["text"]));
        }
        if !ctx.as_object().is_none_or(|o| o.is_empty()) {
            t += &format!("Context: {ctx}\n");
        }
        let dev_edit = s(&ctx["edit_on_device"]);
        if !dev_edit.is_empty() && !folder.is_empty() {
            t += &format!("Workspace on owner's {dev_edit}: edit files and run commands directly inside `{folder}` via `{dev_edit}_shell`, `{dev_edit}_get_file`, and `{dev_edit}_put_file` (workspace stays on the owner's device unless explicitly transferred to the VM). After verifying edits in `{folder}`, checkpoint cleanly via `git -C \"{folder}\" add <verified-files> && git -C \"{folder}\" commit -m \"<summary>\"` (never stage secrets/build artifacts; never force-push).\n");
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
        t += &super::model_routing::build_runtime_model_guidance(self, task, is_subagent);
        if !is_subagent {
            let aid_nm = task["agent_id"].as_i64().unwrap_or(0);
            if aid_nm > 0 && self.db.get("select coalesce(session_title,'') as st from agents where id=?", args!(aid_nm)).is_some_and(|r| s(&r["st"]).trim().is_empty()) {
                t += "Session identity: this Agent Session does not have a clean session name yet — pass a concise 2-4 word noun-phrase `session_title` (describing this session's role/workspace, e.g. 'Hive Core', 'Glyph Studio', NEVER an imperative task sentence starting with Fix/Add/Explain/Switch) on your first `report_progress` or `end_turn`.\n";
            }
        }
        if is_subagent {
            let assigned_targets = self.assigned_target_tasks(tid_for_subs);
            if !assigned_targets.is_empty() {
                let target_descs: Vec<String> = assigned_targets.iter().map(|&ttid| {
                    let ttl = self.db.get("select title, status from tasks where id=?", args!(ttid))
                        .map(|r| format!("#{ttid} “{}” ({})", short(&s(&r["title"]), 72), s(&r["status"])))
                        .unwrap_or_else(|| format!("#{ttid}"));
                    ttl
                }).collect();
                t += &format!("\nSubagent tracking & direct deliverable saving: this subagent ALREADY IS a single tracked task in the Subagents tab — do NOT call `add_tasks` for internal steps. Assigned parent checklist target task(s): {}. You MUST save each verified deliverable directly onto its target checklist task via `end_tasks(task=<id>, done=true, outcome=...)` (with visible screenshots/links above `<details>` when visual/UI proof is genuinely requested — NEVER recycle a screenshot from another task, 1-3 short scannable lines at top) before calling `end_turn` — do NOT dump verified deliverables only into parent logs. You report blockers/questions strictly to your parent lead agent via `end_turn(done=false, why=..., need=...)` or `handoff` (NEVER ask the human owner directly). `memory`, `history`, `get_rules`/`add_rule`, `handoff`, `ui`, and `request_help` are available on demand.\n", target_descs.join(", "));
            } else {
                t += "\nSubagent tracking & reporting: this subagent ALREADY IS a single tracked task in the Subagents tab — do NOT call `add_tasks` for internal steps. You report strictly to your parent lead agent — NEVER ask the human owner directly for scope, file-boundary, sibling-worker coordination, or implementation choices. Return blockers or questions to your lead agent via `end_turn(done=false, why=..., need=...)` or `handoff`; only the lead agent decides whether to escalate to the owner. Finish and report your verified deliverable via `end_turn` (1-3 short scannable visible lines + visible screenshots/links above `<details>` ONLY when visual/UI proof is genuinely requested — NEVER recycle a screenshot from another task). `memory`, `history`, `get_rules`/`add_rule`, `handoff`, `ui`, and `request_help` are available on demand.\n";
            }
            let acc_block = Self::format_acceptance_contract(&self.task_acceptance_criteria(tid_for_subs, 0));
            if !acc_block.is_empty() {
                t += &format!("\n{acc_block}\n");
            }
        } else {
            t += "\nProject Lead Manager (strict pure non-blocking orchestrator): immediately register every discrete owner ask via `add_tasks`, manage rules/tasks/subagents, recover paused subagents, and delegate ALL substantive coding, research, and browser execution to specialist `spawn_subagent(title, prompt, provider, model, effort)` workers (2–4 cohesive tracks; max 3 writers + 3 readers concurrent, extras auto-queue) — NEVER execute long solo coding/research on the lead thread so new owner prompts are answered immediately without interrupting active work. Use `add_tasks`/`start_tasks`/`end_tasks` (1:1 owner-prompt grounding with verbatim `quote` — NEVER invent subtasks for internal phases; declare `depends_on`/`writes`/`reads` broadly for shared files/schemas/builds; keep `end_tasks` outcomes to 1-3 short scannable lines + visible screenshots/links above `<details>` ONLY when visual/UI proof is genuinely requested — NEVER recycle a screenshot from another task), `memory`, `history`, `get_rules`/`add_rule`, `handoff` (action='list'|'send'|'resume'|'drop'), `ui`, `request_help` on demand.\n";
        }
        if let Some(signin) = self.autonomous_signin_guidance() { t += &format!("\n{signin}"); }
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
            t += &format!("\nRules (disclose via structured `influences` ONLY when a rule actually shaped your decision — never mention raw `R<id>`/`M<id>`/`#<id>` in owner-facing text):\n{rules}\n");
        }
        if !is_subagent {
            if let Some(cue) = hive_protocol::rules::verifiers::detect_durable_rule_cue(&s(&req["text"])) {
                t += &format!("Durable rule cue detected ({cue}): save this standing preference via `add_tasks.rules` or `add_rule` (default `folder:<cwd>`; ask before `scope=\"\"`) before finishing.\n");
            } else if let Some(hint) = self.recurring_workflow_preference_hint(&s(&req["text"]), aid_for_tasks, tid_for_subs, &folder, &proj) {
                t += &format!("{hint}\n");
            }
        }
        let brief = crate::hive::brief::compile_context_brief(self, &target_path, &proj, None);
        let mids: Vec<i64> = brief["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
        let brief_txt = s(&brief["brief_text"]);
        if !brief_txt.is_empty() {
            if !mids.is_empty() { crate::memory::record_exposures(&self.db, &mids); }
            t += &format!("\n{brief_txt}\n");
        }
        if !brief_txt.contains("Learned playbooks:") { let pb = crate::hive::brief::format_scoped_playbooks_block(self, &nodes, &site, &app, &target_path, &proj, 4); if !pb.is_empty() { t += &format!("\n{pb}\n"); } }
        if !is_subagent { if let Some(pf) = hive_protocol::rules::preflight_alignment_guidance(&prompt_low, !target_path.is_empty()) { t += &format!("\n{pf}\n"); } }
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
        let vitals_line = self.vitals_brief_line();
        if !vitals_line.is_empty() {
            t += &format!("\n\n{vitals_line}");
        }
        t
    }

    pub(super) fn with_followup_rules(&self, task: &Value, sys: &str, text: &str) -> String {
        let nodes = self.task_kinds(task);
        let req = self.db.get("select * from requests where id=?", args!(task["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (proj, site, raw_app, raw_folder) = (s(&task["project"]).trim().to_string(), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]));
        let folder = if !raw_folder.trim().is_empty() { raw_folder }
            else if nodes.iter().any(|n| n == "hive") { self.repo.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default() }
            else { String::new() };
        let (prompt_low, app) = (text.to_ascii_lowercase(), raw_app);
        let target_path = if !folder.trim().is_empty() { folder.clone() }
            else if !proj.is_empty() { self.db.get("select path from projects where lower(slug)=lower(?)", args!(proj.clone())).map(|r| s(&r["path"])).unwrap_or_default() }
            else { String::new() };
        let scoped_rules = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
        let (_, matched_ids) = hive_protocol::rules::select_context_rules(&scoped_rules, "on_prompt", &target_path, &prompt_low, false, 900);
        let edited_paths: Vec<String> = { let aid = task["agent_id"].as_i64().unwrap_or(0); if aid > 0 { self.current_evidence(aid).edited_files.into_iter().collect() } else { Vec::new() } };
        let jit_extra = if !edited_paths.is_empty() { let mut st = std::collections::HashSet::new(); hive_protocol::rules::match_native_jit_rules(&scoped_rules, &edited_paths, "edit_file", "", true, &mut st) } else { Vec::new() };
        let mut add_lines: Vec<String> = Vec::new();
        let mut add_ids: Vec<i64> = Vec::new();
        for r in scoped_rules.iter().chain(jit_extra.iter()) {
            let id = r["id"].as_i64().unwrap_or(0);
            if id <= 0 || add_ids.contains(&id) || (!matched_ids.contains(&id) && !jit_extra.iter().any(|j| j["id"].as_i64() == Some(id))) { continue; }
            if sys.contains(&format!("- R{id} ")) { continue; }
            let sc = s(&r["scope"]);
            let line = if sc.trim().is_empty() { format!("- R{id} {}", s(&r["text"])) } else { format!("- R{id} [{sc}] {}", s(&r["text"])) };
            add_ids.push(id); add_lines.push(line);
            if add_lines.len() >= 4 { break; }
        }
        let cue_note = is_owner_followup_turn(text).then(|| {
            let body = unwrap_owner_body(text, false).unwrap_or(text);
            hive_protocol::rules::verifiers::detect_durable_rule_cue(body)
                .map(|cue| format!("[Durable rule cue detected ({cue}): save this standing preference via `add_tasks.rules` or `add_rule` (default `folder:<cwd>`; ask before `scope=\"\"`) and confirm the saved R<id>.]"))
                .or_else(|| self.recurring_workflow_preference_hint(body, task["agent_id"].as_i64().unwrap_or(0), task["id"].as_i64().unwrap_or(0), &folder, &proj).map(|h| format!("[{h}]")))
        }).flatten();
        let (vitals_alert, clock_line) = (self.vitals_alerts_only_brief(), self.owner_device_clock_line());
        if add_lines.is_empty() && cue_note.is_none() && vitals_alert.is_empty() && clock_line.is_none() { return text.to_string(); }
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

    pub(crate) fn record_evidence(&self, agent: i64, edited: bool, cmd: &str, failed: Option<String>) {
        if agent <= 0 {
            return;
        }
        if failed.as_deref().is_some_and(Self::is_policy_gate_error) {
            return;
        }
        let ok = failed.is_none();
        self.with_evidence_mut(agent, |ev| {
            if edited {
                ev.edited = true;
                ev.ever_edited = true;
                ev.acceptance_verified = false;
                ev.verifier_done = false;
                for p in Self::extract_edited_paths(cmd) {
                    ev.edited_files.insert(p);
                }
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
        if ok && (edited || !cmd.trim().is_empty()) { self.observe_worker_jit(agent, edited, cmd); }
    }
    pub(crate) fn observe_worker_jit(&self, agent: i64, edited: bool, cmd_or_paths: &str) -> Vec<i64> {
        let Some(tid) = self.db.get("select task_id from agents where id=?", args!(agent)).and_then(|r| r["task_id"].as_i64()).filter(|&n| n > 0) else { return vec![]; };
        let Some(tr) = self.db.get("select * from tasks where id=?", args!(tid)) else { return vec![]; };
        let ctx: Value = self.db.get("select context from requests where id=?", args!(tr["request_id"].clone())).and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(json!({}));
        let scoped = ops::rules_for(self, &self.task_kinds(&tr), &s(&ctx["site"]), &s(&ctx["app"]), &s(&ctx["folder"]), &s(&tr["project"]));
        let paths = if edited { Self::extract_edited_paths(cmd_or_paths) } else { vec![] };
        let hits = if scoped.is_empty() { vec![] } else { self.with_evidence_mut(agent, |ev| hive_protocol::rules::match_native_jit_rules(&scoped, &paths, if edited { "edit_file" } else { "run_command" }, if edited { "" } else { cmd_or_paths }, edited, &mut ev.seen_jit_rules)) };
        let ids: Vec<i64> = hits.iter().filter_map(|r| r["id"].as_i64()).filter(|&i| i > 0).collect();
        if !ids.is_empty() {
            ops::record_rule_exposures(self, &ids);
            ops::record_telemetry_event(self, tid, agent, "before_edit", "shown", &ids, &[], &short(cmd_or_paths.trim(), 120));
            self.log(agent, tid, 0, "jit", &hits.iter().map(|r| hive_protocol::rules::format_rule_with_why(r)).collect::<Vec<_>>().join("\n"));
        }
        ids
    }

    pub(crate) fn record_evidence_for_epoch(&self, agent: i64, expected_epoch: u64, edited: bool, cmd: &str, failed: Option<String>) {
        if agent <= 0 || self.runner_epoch(agent) != expected_epoch {
            return;
        }
        self.record_evidence(agent, edited, cmd, failed);
    }

    pub(crate) fn extract_edited_paths(raw: &str) -> Vec<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() { return Vec::new(); }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            let p = s(&v["path"]);
            if !p.trim().is_empty() { return vec![p.trim().to_string()]; }
        }
        let mut out = Vec::new();
        for part in trimmed.split(',') {
            let mut toks = part.split_whitespace();
            let first = toks.next().unwrap_or("");
            let candidate = if matches!(first, "Updated" | "Created" | "Deleted" | "Moved") {
                toks.next().unwrap_or("")
            } else {
                first
            };
            let clean = candidate.trim().trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | ';'));
            if !clean.is_empty() && (clean.contains('/') || clean.contains('.')) && !clean.starts_with('+') {
                out.push(clean.to_string());
            }
        }
        out
    }

    pub(crate) fn check_completion_gates(&self, agent: i64, task: i64, end: &Value) -> Result<String, (&'static str, String)> {
        let (edited, ever_edited, edited_files, base_head, protected_baseline) = {
            let ev = self.current_evidence(agent);
            if let Some(hit) = gate_completion(end, &ev) { return Err(hit); }
            (ev.edited, ev.ever_edited, ev.edited_files, ev.base_head, ev.protected_baseline)
        };
        if agent > 0 {
            let open_sub = self.unfinished_session_checklist_tasks(agent, task, false);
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
        let req = self.db.get("select context, node from requests where id=?", args!(task_row["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let end_folder = s(&end["folder"]);
        let ctx_folder = if !end_folder.trim().is_empty() { end_folder } else { s(&ctx["folder"]) };
        let is_external = s(&task_row["mode"]) == "external";
        let req_node = s(&req["node"]).to_ascii_lowercase();
        let remote_os = (matches!(req_node.as_str(), "mac" | "macos" | "darwin") && !cfg!(target_os = "macos")) || (req_node == "windows" && !cfg!(target_os = "windows"));
        let remote_external_folder = is_external && ((!ctx_folder.trim().is_empty() && !Path::new(ctx_folder.trim()).is_dir()) || (ctx_folder.trim().is_empty() && remote_os));
        let cwd = if remote_external_folder || (!ctx_folder.trim().is_empty() && Path::new(ctx_folder.trim()).is_dir()) { Path::new(ctx_folder.trim()).to_path_buf() } else { self.cwd(&task_row) };
        let cwd_str = cwd.to_string_lossy().into_owned();
        let is_git = !remote_external_folder && cwd.is_dir() && Command::new("git").args(["-C", &cwd_str, "rev-parse", "--is-inside-work-tree"]).output()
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
        let scoped_rules = if !remote_external_folder {
            let (nodes, site, app, folder, proj) = (self.task_kinds(&task_row), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]), s(&task_row["project"]));
            let prompt_low = format!("{} {} {}", s(&task_row["title"]), s(&task_row["quote"]), proj).to_lowercase();
            let rules_list = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
            for r in &rules_list {
                let cmd = s(&r["check_cmd"]);
                if cmd.trim().is_empty() { continue; }
                if !hive_protocol::rules::when_matches(r, "Stop", &cwd_str, &prompt_low) && !diff_files.iter().chain(edited_files.iter()).any(|f| hive_protocol::rules::when_matches(r, "Stop", f, &prompt_low)) { continue; }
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
            rules_list
        } else { vec![] };
        self.run_subagent_verify_cmd(agent, task, &ctx, &cwd, remote_external_folder, &ctx_folder)?;
        let (mut diff_stat, mut needs_review, mut need_diff_review) = (String::new(), false, false);
        let mut verify_scope_owned: Vec<String> = Vec::new();
        // Skip bloat/diff/verifier checks for internal workers that made zero edits/commits in the repo
        // (prevents unrelated concurrent commits or dirty edits in a shared checkout from blocking read-only or non-code tasks).
        // External CLI sessions do not stream file-edit events into `self.evidence`, so keep diff gates active for them.
        let is_subagent = ctx["parent_task_id"].as_i64().unwrap_or(0) > 0;
        let bloat_scope: Vec<String> = edited_files.iter().map(|p| Path::new(p).strip_prefix(&cwd).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone())).collect();
        if !remote_external_folder && (ever_edited || edited || is_external) && (!bloat_scope.is_empty() || (!is_subagent && is_git)) {
            let comp_viols = hive_protocol::rules::evaluate_diff_checks(&hive_protocol::rules::compile_rule_checks(&scoped_rules), &cwd, base_ref, &bloat_scope);
            if !comp_viols.is_empty() { return Err(("compiled rule verifier failed", format!("Compiled Hive rule checks failed:\n{}\nFix these issues, verify, and end again.", comp_viols.iter().take(6).map(|v| format!("- [{}] {}:{} — {}", v.rule_id, v.file, v.line, v.message)).collect::<Vec<_>>().join("\n")))); }
        }
        let run_diff_gates = !remote_external_folder && is_git && (ever_edited || edited || is_external);
        if run_diff_gates {
            let repo_viols = if !bloat_scope.is_empty() {
                hive_protocol::rules::verifiers::check_repo_rules_json_scoped(&cwd, base_ref, &bloat_scope)
            } else if is_subagent {
                Vec::new()
            } else {
                hive_protocol::rules::verifiers::check_repo_rules_json(&cwd, base_ref)
            };
            if !repo_viols.is_empty() {
                let msg = repo_viols.iter().take(6).map(|v| format!("- [{}] {}:{} — {}", v.rule_id, v.file, v.line, v.message)).collect::<Vec<_>>().join("\n");
                return Err(("rules.json verifier failed", format!("Repo `rules.json` checks failed:\n{msg}\nFix these issues, verify, and end again.")));
            }
            let bloat_err = if !is_external && !bloat_scope.is_empty() {
                hive_protocol::rules::bloat_report_scoped(&cwd_str, base_ref, &[], &bloat_scope)
            } else if !is_external && is_subagent {
                None
            } else {
                hive_protocol::rules::bloat_report_from(&cwd_str, base_ref, &[])
            };
            if let Some(report) = bloat_err { return Err(("anti-bloat guard", report)); }
            let (review, stat, review_files) = if !is_external && is_subagent && bloat_scope.is_empty() {
                (false, String::new(), Vec::new())
            } else if !is_external && !bloat_scope.is_empty() {
                hive_protocol::rules::diff_needs_review_scoped(&cwd_str, base_ref, &bloat_scope)
            } else {
                hive_protocol::rules::diff_needs_review_from(&cwd_str, base_ref)
            };
            diff_stat = stat; needs_review = review;
            let only_human_specs = is_external && review_files.iter().all(|f| hive_protocol::rules::is_protected_path(f));
            need_diff_review = needs_review && !only_human_specs && !self.current_evidence(agent).verifier_done;
            if !is_external && !bloat_scope.is_empty() { verify_scope_owned = bloat_scope; }
            self.maybe_log_hardcode_hint(agent, task, &task_row, &cwd, base_ref);
        }
        let acceptance_criteria = self.task_acceptance_criteria(task, 0);
        let need_acceptance = !acceptance_criteria.is_empty() && !self.current_evidence(agent).acceptance_verified;
        if need_acceptance {
            let vreq = AcceptanceVerifyReq {
                agent, task, cwd: &cwd, base_ref,
                title: &s(&task_row["title"]), quote: &s(&task_row["quote"]),
                criteria: &acceptance_criteria,
                outcome: &s(&end["outcome"]), outcome_diff: &s(&end["outcome_diff"]), outcome_html: &s(&end["outcome_html"]),
                scoped_files: &verify_scope_owned, is_git: !remote_external_folder && is_git,
                also_review_diff: need_diff_review,
            };
            match self.verify_acceptance_independently(&vreq) {
                Ok((true, _)) => {
                    self.with_evidence_mut(agent, |ev| {
                        ev.acceptance_verified = true;
                        if need_diff_review { ev.verifier_done = true; }
                    });
                    self.log(agent, task, 0, "check", if need_diff_review { "pass: acceptance+verifier" } else { "pass: acceptance verifier" });
                }
                Ok((false, issues)) => {
                    self.log(agent, task, 0, "check", &format!("fail: acceptance verifier: {}", short(&issues, 240)));
                    return Err(("acceptance verifier failed", format!("Independent acceptance verifier rejected completion:\n{issues}\nFix the failing criteria, verify with concrete proof, and end again.")));
                }
                Err(err) => {
                    if agent > 0 {
                        self.with_evidence_mut(agent, |ev| {
                            ev.acceptance_verified = true;
                            if need_diff_review { ev.verifier_done = true; }
                        });
                    }
                    self.log(agent, task, 0, "check", &format!("warn: acceptance verifier unavailable (provider/quota outage): {}", short(&err, 240)));
                }
            }
        } else if need_diff_review {
            match self.verify_diff_independently((agent, task), &cwd, base_ref, &s(&task_row["title"]), &s(&task_row["quote"]), &verify_scope_owned) {
                Ok((true, _)) => { self.with_evidence_mut(agent, |ev| ev.verifier_done = true); self.log(agent, task, 0, "check", "pass: verifier"); }
                Ok((false, issues)) => { self.log(agent, task, 0, "check", &format!("fail: verifier: {}", short(&issues, 240))); return Err(("independent verifier rejected", format!("Independent verifier rejected diff:\n{issues}\nFix these issues, verify, and end again."))); }
                Err(err) => {
                    if agent > 0 { self.with_evidence_mut(agent, |ev| ev.verifier_done = true); }
                    self.log(agent, task, 0, "check", &format!("warn: independent verifier unavailable (provider/quota outage): {}", short(&err, 240)));
                }
            }
        }
        let outcome_txt = s(&end["outcome"]);
        let mut all_assigned_done = false;
        if self.is_subagent_session(agent, &task_row, &ctx) {
            let assigned = self.assigned_target_tasks(task);
            let open_assigned: Vec<String> = assigned.iter().filter_map(|&ttid| {
                let r = self.db.get("select title, status, depends_on, depends_on_json, outcome, outcome_html, outcome_diff, controls_json from tasks where id=?", args!(ttid))?;
                let st = s(&r["status"]);
                (!matches!(st.as_str(), "done" | "dropped") && !self.promote_waiting_target_on_caller(ttid, task, &r)).then(|| format!("#{ttid} “{}” ({st})", short(&s(&r["title"]), 64)))
            }).collect();
            if !open_assigned.is_empty() {
                return Err((
                    "assigned target tasks open",
                    format!(
                        "Assigned target checklist task(s) are still open: {}. Save each verified deliverable directly via `end_tasks(task=<id>, done=true, outcome=...)` before calling `end_turn(done=true)`.",
                        open_assigned.join(", ")
                    ),
                ));
            }
            all_assigned_done = !assigned.is_empty();
        }
        self.check_end_turn_copy_gates(task, &outcome_txt, &s(&end["reply"]))?;
        self.check_compiled_prose_rules(task, &outcome_txt).and_then(|()| self.check_compiled_prose_rules(task, &s(&end["reply"])))?;
        let ctrl_json = end.get("setting_controls").and_then(Value::as_array).filter(|a| !a.is_empty()).and_then(|a| serde_json::to_string(a).ok()).unwrap_or_else(|| s(&end["controls_json"]));
        if let Some(err) = hive_protocol::rules::verifiers::check_visible_outcome_surface(&outcome_txt, &s(&end["outcome_html"]), &s(&end["outcome_diff"]), &ctrl_json) { return Err(("tangible deliverable required", err)); }
        if let Err(err) = self.check_outcome_file_refs(&outcome_txt) { return Err(("broken outcome file reference", err)); }
        if let Err(err) = self.check_recycled_outcome_images(task, &s(&task_row["title"]), &outcome_txt) { return Err(("recycled outcome image", err)); }
        let is_ck_wrapup = agent > 0 && s(&task_row["mode"]) != "checklist" && outcome_txt.split_whitespace().count() <= 12 && (all_assigned_done || self.db.get("select 1 from tasks where agent_id=? and id!=? and mode='checklist' and status='done' limit 1", args!(agent, task)).is_some());
        let hyg_err = if is_ck_wrapup { hive_protocol::rules::verifiers::check_outcome_hygiene(&outcome_txt) } else { hive_protocol::rules::verifiers::check_outcome_hygiene_for_task_db(&s(&task_row["title"]), &s(&task_row["quote"]), &outcome_txt, self.has_registered_followup(agent, task, &outcome_txt)) };
        if let Some(err) = hyg_err { return Err(("outcome hygiene", err)); }
        if let Some(err) = hive_protocol::rules::verifiers::check_unmet_owner_prereq(&outcome_txt) {
            let has_open_owner = self.db.get("select 1 from tasks where agent_id=? and id!=? and ((coalesce(assignee,'agent')='owner' and status in ('open','working','needs')) or status='needs') limit 1", args!(agent, task)).is_some();
            if !has_open_owner { return Err(("unmet owner prerequisite", err)); }
        }
        if let Err(err) = self.check_deferred_work_tracked(agent, task, &outcome_txt) { return Err(("untracked deferred work", err)); }
        if !is_ck_wrapup {
            if let Some(mut err) = hive_protocol::rules::verifiers::check_task_outcome_alignment_with_policy(&s(&task_row["title"]), &s(&task_row["quote"]), &outcome_txt, &s(&end["outcome_html"]), &s(&end["outcome_diff"]), self.has_before_after_screenshot_rule(&task_row)) {
                if err.contains("visual proof") { err.push_str(" Capture a fresh screenshot specifically for this task — NEVER recycle a screenshot from another task, and only attach screenshots when the task genuinely requests visual/UI proof."); }
                return Err(("task outcome alignment", err));
            }
            if let Err(err) = self.check_tangible_deliverable_gate(agent, task, &s(&task_row["title"]), &s(&task_row["quote"]), &outcome_txt, &s(&end["outcome_html"]), &s(&end["outcome_diff"]), &ctrl_json) { return Err(("tangible deliverable required", err)); }
        }
        let is_sub = self.is_subagent_session(agent, &task_row, &ctx);
        if !remote_external_folder && is_git { if let Some(hit) = self.check_local_workspace_checkpoint(agent, task, &cwd, ever_edited || edited, is_sub, is_external) { return Err(hit); } }
        if !is_external { if let Some(hit) = self.check_remote_mac_commit_checkpoint(agent, task, &ctx) { return Err(hit); } }
        let (cited_rules, cited_mems) = Self::collect_cited_ids_with_influences(&outcome_txt, end);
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

    /// Reject `/api/files/<id>` image URLs recycled across distinct `done` tasks in the same project.
    pub(crate) fn check_recycled_outcome_images(&self, tid: i64, title: &str, outcome: &str) -> Result<(), String> {
        if !(outcome.contains("/api/files/") || outcome.contains("api/files/")) { return Ok(()); }
        let is_img_ext = |name: &str| name.rsplit('.').next().is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg"));
        let extract_refs = |txt: &str, check_kind: bool| -> Vec<(String, String, String, String)> {
            let st = hive_protocol::rules::verifiers::strip_markdown_code(txt);
            let (b, mut refs, mut pos) = (st.as_bytes(), Vec::new(), 0usize);
            let mut push_url = |alt: String, raw: String, is_img: bool| {
                let u = raw.trim().strip_prefix('<').and_then(|x| x.strip_suffix('>')).unwrap_or(raw.trim()).trim().to_string();
                let Some(tail) = u.strip_prefix("/api/files/").or_else(|| u.strip_prefix("api/files/")).or_else(|| u.find("/api/files/").map(|k| &u[k + "/api/files/".len()..])) else { return; };
                let clean = tail.split(['?', '#']).next().unwrap_or(tail).trim().trim_start_matches('/');
                if clean.is_empty() || clean.contains("..") || clean.contains(['/', '\\']) { return; }
                let (key, fname) = if let Some(fid) = clean.parse::<i64>().ok().filter(|&n| n > 0) {
                    let fnm = if check_kind { self.db.get("select name from files where id=?", args!(fid)).map(|r| s(&r["name"])).unwrap_or_default() } else { String::new() };
                    if check_kind && !is_img && !is_img_ext(&fnm) { return; }
                    (format!("id:{fid}"), fnm)
                } else { if check_kind && !is_img && !is_img_ext(clean) { return; } (format!("name:{}", clean.to_ascii_lowercase()), clean.to_string()) };
                refs.push((key, alt, u, fname));
            };
            while let Some(rel) = st[pos..].find("](") {
                let (cb, ob) = (pos + rel, st[..pos + rel].rfind('[').unwrap_or(pos + rel));
                let is_img = ob > 0 && b[ob - 1] == b'!';
                let (us, mut j, mut depth, mut cp) = (cb + 2, cb + 2, 0usize, None);
                while j < b.len() { match b[j] { b'\n' => break, b'(' => depth += 1, b')' if depth == 0 => { cp = Some(j); break; } b')' => depth -= 1, _ => {} } j += 1; }
                let Some(cp) = cp else { pos = us; continue; };
                push_url(if ob < cb { st[ob + 1..cb].trim().to_string() } else { String::new() }, st[us..cp].to_string(), is_img);
                pos = cp + 1;
            }
            let (low, mut p) = (st.to_ascii_lowercase(), 0usize);
            while let Some(rel) = low[p..].find("<img") {
                let (s0, a0) = (p + rel, p + rel + 4);
                if low.as_bytes().get(a0).is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>')) {
                    if let Some(er) = st[a0..].find('>') {
                        let tag = &st[s0..a0 + er + 1];
                        if let Some(sp) = tag.to_ascii_lowercase().find("src=") {
                            let val = tag[sp + 4..].trim_start();
                            let src = if let Some(q) = val.chars().next().filter(|&c| c == '"' || c == '\'') { val[1..].find(q).map(|e| &val[1..1 + e]).unwrap_or("") } else { val.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("") };
                            push_url(String::new(), src.to_string(), true);
                        }
                        p = a0 + er + 1; continue;
                    }
                }
                p = a0;
            }
            refs
        };
        let cur_refs = extract_refs(outcome, true);
        if cur_refs.is_empty() { return Ok(()); }
        let cur_proj = self.db.get("select coalesce(project,'') as project from tasks where id=?", args!(tid)).map(|r| s(&r["project"]).trim().to_string()).unwrap_or_default();
        let used_keys: std::collections::HashSet<String> = self.db.all("select outcome from tasks where id!=?1 and status='done' and lower(trim(coalesce(project,'')))=lower(?2) and outcome like '%api/files/%'", args!(tid, cur_proj))
            .into_iter().flat_map(|r| extract_refs(&s(&r["outcome"]), false).into_iter().map(|x| x.0)).collect();
        if !cur_refs.iter().any(|(k, _, _, _)| used_keys.contains(k)) { return Ok(()); }
        let owner_logs = self.db.all("select text from log where (who='owner' or who like 'owner %') and text like '%api/files/%' order by id desc limit 200", &[]);
        let mut owner_keys: std::collections::HashSet<String> = owner_logs.iter().flat_map(|r| extract_refs(&s(&r["text"]), false).into_iter().map(|x| x.0)).collect();
        for r in &owner_logs {
            let txt = s(&r["text"]); let mut from = 0usize;
            while let Some(rel) = txt[from..].find("api/files/") {
                let tok = txt[from + rel + "api/files/".len()..].split(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"' | '\'' | ',' | '?' | '#')).next().unwrap_or("").trim_start_matches('/');
                if let Some(fid) = tok.parse::<i64>().ok().filter(|&n| n > 0) { owner_keys.insert(format!("id:{fid}")); }
                else if !tok.is_empty() && !tok.contains("..") { owner_keys.insert(format!("name:{}", tok.to_ascii_lowercase())); }
                from += rel + "api/files/".len();
            }
        }
        let ba_text = format!("{title}\n{}", hive_protocol::rules::verifiers::strip_markdown_code(outcome)).to_ascii_lowercase();
        let has_ba = { let (mut wb, mut wa) = (false, false); for w in ba_text.split(|c: char| !c.is_ascii_alphanumeric()) { if w == "before" { wb = true; } else if w == "after" { wa = true; } } wb && wa };
        for (idx, (key, alt, raw, fname)) in cur_refs.iter().enumerate() {
            if !used_keys.contains(key) || owner_keys.contains(key) { continue; }
            let labeled_before = format!("{alt} {raw} {fname}").to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "before" || (w.starts_with("before") && w[6..].chars().all(|c| c.is_ascii_digit())));
            let has_fresh_other = cur_refs.iter().enumerate().any(|(j, (ok, _, _, _))| j != idx && ok != key && !used_keys.contains(ok));
            if has_ba && labeled_before && has_fresh_other { continue; }
            return Err(format!("Duplicate visual proof / Recycled screenshot blocked: image {raw} was already used in another task's outcome. Capture a fresh screenshot specifically showing this task's changed UI state, or omit the screenshot and rely on the code diff + test output if this task has no unique visual change."));
        }
        Ok(())
    }

    pub(crate) fn check_compiled_prose_rules(&self, _task: i64, text: &str) -> Result<(), (&'static str, String)> {
        if text.trim().is_empty() { return Ok(()); }
        self.check_raw_utc_rule(text).map_err(|e| ("raw utc timestamp", e))?;
        Ok(())
    }
    /// Reject `done=true` outcomes that dump deferred / "noted for later" / future-roadmap prose
    /// without registering matching tracked Hive tasks (typically via `add_tasks(..., depends_on=[...])`).
    pub(crate) fn check_deferred_work_tracked(&self, agent: i64, tid: i64, outcome: &str) -> Result<(), String> {
        let title = if tid > 0 { self.db.get("select title from tasks where id=?", args!(tid)).map(|r| s(&r["title"])).unwrap_or_default() } else { String::new() };
        self.check_recycled_outcome_images(tid, &title, outcome)?;
        self.check_compiled_prose_rules(tid, outcome).map_err(|(_, e)| e)?;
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
            self.db.all("select id, title, quote, status, mode, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and id!=? and status in ('waiting_on','open','working','queued','needs','idle')", args!(agent, tid))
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
    /// Prior non-empty outcomes are archived atomically in `task_outcome_revisions` before update (append-only).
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
        self.check_compiled_prose_rules(tid, &format!("{new_trim}\n{prompt_txt}")).map_err(|(_, e)| e)?;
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
                let tail = if ops::is_always_allowed(self, "mac_input", "mac_authenticate") { "Signing into a platform is NOT a one-way door: use Safari saved passwords/Passkey + mac_input(action=\"authenticate\", enter=true) and Mac trusted-device 2FA popups (\"Allow\" + 6-digit code via mac_screenshot + mac_input) autonomously; pause only for hard CAPTCHA or hardware-only gates, and leave the tab open (keep_open: true)." } else { "only pause for the owner if SSO itself hits a genuine CAPTCHA/2FA/Passkey gate, and leave the tab open (keep_open: true)." };
                return Some(format!("[Hive auth hint: Social SSO button(s) detected ({}). If no direct vault login exists in type_password(kind='list') or the email/password form has a CAPTCHA, click the Google/GitHub/Apple SSO button FIRST via browser_click using Safari's signed-in session; {tail}]", labels.join(", ")));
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
        let auth_tail = if ops::is_always_allowed(self, "mac_input", "mac_authenticate") { "Signing into a platform is NOT a one-way door: complete Apple/platform sign-ins autonomously via `type_password`/`hive-cred`, Safari saved passwords/Passkey + `mac_input(action=\"authenticate\", enter=true)`, and Mac trusted-device 2FA popups (\"Allow\" + 6-digit code via `mac_screenshot` + `mac_input`). Only pause after genuinely trying and hitting a hard CAPTCHA, SMS/hardware-only gate, KYC/bank/SSN, or missing credentials." } else { "Only pause or assign to the owner after genuinely trying and hitting a hard human-only gate (CAPTCHA, 2FA/Passkey, KYC/bank/SSN, or missing vault login)." };
        Err(format!("Do not ask the owner to manually perform web dashboard/browser steps while Hive's browser extension is online ({}). Call `hive_hive:device(action=\"list\")` then `device(action=\"call\", tool=\"browser_open\", args={{\"url\":\"...\"}})` (plus `browser_read`/`browser_click`/`browser_type` and blind vault `type_password` if login is needed) to execute it directly yourself first. {auth_tail}", browsers.join(", ")))
    }

    pub(crate) fn backoff_retry_secs(attempt: u32) -> u64 { match attempt { 0 | 1 => 300, 2 => 900, _ => 1800 } }
    pub(super) fn quota_failover_provider(&self, task: i64) -> Option<&'static str> {
        let cur = self.db.get("select provider from tasks where id=?", args!(task)).map(|r| s(&r["provider"])).unwrap_or_default();
        let cur_id = self.resolve_engine(&cur).map(|e| Self::engine_id(&e)).unwrap_or(self.engine_name());
        let recent = self.db.get("select count(*) as n from log where task_id=? and who='hive' and text like 'Auto-switched provider%' and at>?", args!(task, now() - 900_000)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        if recent >= 2 { return None; }
        self.fallback_provider(cur_id)
    }
    fn goal_nudge_cap(&self, _task: i64) -> usize { 12 }
    pub(super) fn has_goal_command(text: &str) -> bool {
        text.lines().any(|line| { let t = line.trim_start(); if t.starts_with('>') { return false; } let low = t.to_ascii_lowercase(); low == "/goal" || low.starts_with("/goal ") || low.starts_with("/goal\t") })
    }
    pub(super) fn is_goal_task(&self, task: i64) -> bool {
        let Some(row) = self.db.get("select request_id, title, quote from tasks where id=?", args!(task)) else { return false };
        if Self::has_goal_command(&s(&row["title"])) || Self::has_goal_command(&s(&row["quote"])) { return true; }
        let rid = row["request_id"].as_i64().unwrap_or(0);
        if rid > 0 && self.db.get("select text, context from requests where id=?", args!(rid)).is_some_and(|req| Self::has_goal_command(&s(&req["text"])) || serde_json::from_str::<Value>(&s(&req["context"])).ok().is_some_and(|c| c["goal"] == true)) { return true; }
        self.db.all("select text from log where task_id=? and who='owner' and lower(text) like '%/goal%'", args!(task)).into_iter().any(|r| Self::has_goal_command(&s(&r["text"])))
    }
    pub(super) fn schedule_quota_resume(self: &Arc<Self>, task: i64, wait_secs: u64) {
        if self.is_stub() { return; }
        let me = self.clone();
        std::thread::spawn(move || {
            let mut left = wait_secs;
            while left > 0 { let step = left.min(60); std::thread::sleep(std::time::Duration::from_secs(step)); left -= step; if !me.db.get("select status from tasks where id=?", args!(task)).is_some_and(|r| s(&r["status"]) == "queued") { return; } }
            if me.db.get("select status from tasks where id=?", args!(task)).is_some_and(|r| s(&r["status"]) == "queued") { let _ = me.message_task(task, 0, "Quota limit reset window reached — continue your /goal right where you left off.", "hive"); }
        });
    }
    pub(crate) fn is_structured_clarification(e: &Value) -> bool { e["human_required"] == true || e["handled_by_ask_owner"] == true || e["options"].as_array().is_some_and(|a| !a.is_empty()) || e["fields"].as_array().is_some_and(|a| !a.is_empty()) || e["clarify"].is_object() }

    pub(crate) fn after_turn(self: &Arc<Self>, agent: i64, task: i64, status: &str, err: Option<&str>) {
        if status == "interrupted" { return; }
        let task_row = self.db.get("select status, coalesce(mode,'worker') as mode, coalesce(outcome,'') as outcome, coalesce(provider,'') as provider from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let (t, mode) = (s(&task_row["status"]), s(&task_row["mode"]));
        let end = self.last.lock().unwrap().remove(&agent).and_then(|m| ended(&m));
        if t != "working" {
            let (is_goal, active_tokens) = (self.is_goal_task(task), self.db.active_thread_tokens(agent));
            if t == "done" && matches!(mode.as_str(), "checklist" | "direct" | "worker") {
                let open_sub = self.unfinished_session_checklist_tasks(agent, task, true);
                let paused_explicitly = end.as_ref().is_some_and(|e| e["done"] != true) || ops::has_pending_approval(self, agent, task) || self.recently_paused_checklist_in_turn(agent).is_some() || !ops::open_clarify_for(self, task).is_null();
                if !open_sub.is_empty() && !paused_explicitly {
                    let (next_tid, ts) = (open_sub[0]["id"].as_i64().unwrap_or(0), now());
                    if next_tid > 0 { self.db.run("update tasks set status='working', updated=? where id=? and status in ('open','queued','idle')", args!(ts, next_tid)); self.db.run("update agents set task_id=?, status='working', updated=? where id=?", args!(next_tid, ts, agent)); }
                    let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
                    if n <= (if is_goal { 8 } else { 2 }) && (is_goal || active_tokens <= 600_000) {
                        let list = open_sub.iter().map(|r| format!("- #{} {}", r["id"], s(&r["title"]))).collect::<Vec<_>>().join("\n");
                        self.log(agent, next_tid.max(task), 0, "gate", "unfinished session tasks");
                        self.spawn_turn(agent, format!("Unfinished tracked tasks remain in this session:\n{list}\nClose every completed task via `end_tasks(task=ID, done=true, outcome=...)`, finish remaining items, or pause explicitly via `end_turn(done=false, why=..., need=...)`."));
                        self.bump(); return;
                    }
                    self.mark_needs_gate(agent, if next_tid > 0 { next_tid } else { task }, "Unfinished tracked tasks remain after closing an earlier checklist item.", "Reply to continue the remaining open tasks or drop them.");
                    self.bump(); return;
                }
            }
            if t != "dropped" {
                if let Some(e) = &end {
                    let reply_txt = s(&e["reply"]);
                    if !reply_txt.trim().is_empty() { let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default(); if prev.trim() != reply_txt.trim() { self.log(agent, task, 0, "agent", reply_txt.trim()); } }
                    if t == "done" && e["done"] == true {
                        let ev = self.current_evidence(agent);
                        if ev.edited || ev.last_failed.is_some() || ev.needs_add_task.is_some() {
                            if let Err((tag, msg)) = self.check_completion_gates(agent, task, e) {
                                let n = self.with_evidence_mut(agent, |e| { e.gate_rejections = e.gate_rejections.saturating_add(1); e.gate_rejections });
                                self.log(agent, task, 0, "gate", tag);
                                if n < 3 && (is_goal || active_tokens <= 600_000) { self.spawn_turn(agent, msg); self.bump(); return; }
                            }
                        }
                        let cur_p = { let p = s(&task_row["provider"]); if p.is_empty() { self.engine_name().into() } else { p } };
                        super::router::record_provider_healthy(self, &cur_p);
                        let delivered_in_sibling = !matches!(mode.as_str(), "checklist" | "external") && ev.turn_started_at > 0 && self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and mode='checklist' and status='done' and (coalesce(completed_at,0)>=?3 or coalesce(updated,0)>=?3) limit 1", args!(agent, task, ev.turn_started_at)).is_some();
                        if !delivered_in_sibling {
                            let done_txt = [s(&e["outcome"]), reply_txt, s(&task_row["outcome"])].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default();
                            if !done_txt.trim().is_empty() { let prev_done = self.db.get("select text from log where task_id=? and who='done' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default(); if prev_done.trim() != done_txt.trim() { self.log(agent, task, 0, "done", done_txt.trim()); } }
                        }
                    }
                } else if t == "done" && matches!(mode.as_str(), "checklist" | "direct" | "worker") && err.is_none_or(|x| x.trim().is_empty()) {
                    let (out_txt, turn_start) = (s(&task_row["outcome"]), self.current_evidence(agent).turn_started_at);
                    let already_logged = self.db.get("select 1 from log where agent_id=? and who='done' and at>=? limit 1", args!(agent, turn_start)).is_some();
                    if !out_txt.trim().is_empty() && !already_logged { self.log(agent, task, 0, "done", out_txt.trim()); }
                }
            }
            self.advance_or_set_agent_status(agent, if t == "done" { "done" } else { "idle" });
            self.monitors.lock().unwrap().remove(&task); self.nudges.lock().unwrap().remove(&agent);
            self.rechecked.lock().unwrap().remove(&agent); self.evidence.lock().unwrap().remove(&agent);
            self.bump();
            let _ = self.drain_queued_messages(agent, task);
            return;
        }
        let is_goal = self.is_goal_task(task);
        let active_tokens = self.db.active_thread_tokens(agent);
        let is_older_target = |pid: i64| pid > 0 && (pid != task || self.db.get("select 1 from log where task_id=? and who in ('agent','done') limit 1", args!(pid)).is_some());
        if end.as_ref().is_none_or(|e| e["done"] != true) && err.is_none_or(|e| e.trim().is_empty()) {
            let paused_tid = end.as_ref().and_then(|e| {
                if e["handled_by_ask_owner"] == true { e["task"].as_i64().filter(|&n| n > 0).or(Some(task)) }
                else if e["already_paused_checklist"].as_i64().is_some_and(|n| n > 0) { e["already_paused_checklist"].as_i64() }
                else if e["is_error"] != true && e["task"].as_i64().unwrap_or(0) <= 0 { self.recently_paused_checklist_in_turn(agent) }
                else { None }
            }).or_else(|| if end.is_none() { self.recently_paused_checklist_in_turn(agent).or_else(|| (!ops::open_clarify_for(self, task).is_null()).then_some(task)) } else { None });
            let ev_pause = self.current_evidence(agent);
            if let Some(pid) = paused_tid.filter(|&p| !end.as_ref().is_some_and(|e| gate_untracked_pause(e, &ev_pause, is_older_target(p)).is_some())) {
                if let Some(e) = &end {
                    let reply_txt = s(&e["reply"]);
                    if !reply_txt.trim().is_empty() {
                        let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(pid)).map(|r| s(&r["text"])).unwrap_or_default();
                        if prev.trim() != reply_txt.trim() { self.log(agent, pid, 0, "agent", reply_txt.trim()); }
                    }
                }
                self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                self.monitors.lock().unwrap().remove(&task);
                self.nudges.lock().unwrap().remove(&agent);
                self.rechecked.lock().unwrap().remove(&agent);
                self.evidence.lock().unwrap().remove(&agent); self.bump();
                if self.has_unseen_owner_steer(agent, task) || self.has_unseen_queued_owner(agent, task) { let _ = self.drain_queued_messages(agent, task); }
                return;
            }
            if let Some(apr) = self.turn_decided_approval(agent, task) {
                self.resume_from_decided_approval(agent, task, &apr);
                return;
            }
            if ops::has_pending_approval(self, agent, task) {
                // Floating approval popup is active — park cleanly without nudging the worker or creating a duplicate Workspace choice card.
                self.db.run("update tasks set status='needs', needs_is_error=0, needs_kind='owner', why='', need='', progress='Waiting for approval in floating window', view_rev=coalesce(view_rev,0)+1, updated=? where id=?", args!(now(), task));
                ops::resolve_open_clarifications(self, task, agent, "pending_approval");
                self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                self.notify_parent_subagent_paused(task, "owner", "Waiting for approval in floating window", "Approve or reject the pending action");
                self.nudges.lock().unwrap().remove(&agent);
                self.rechecked.lock().unwrap().remove(&agent);
                self.evidence.lock().unwrap().remove(&agent); self.bump();
                if self.has_unseen_owner_steer(agent, task) || self.has_unseen_queued_owner(agent, task) { let _ = self.drain_queued_messages(agent, task); }
                return;
            }
        }
        let finish_pause = |e: &Value| -> Result<bool, String> {
            let explicit = e["task"].as_i64().unwrap_or(0);
            let target = if e["is_error"] == true { Ok(if explicit > 0 { explicit } else { task }) } else { self.resolve_clarify_target_task(agent, task, explicit) }?;
            let ok = self.finish(agent, target, e);
            if ok && target != task && agent > 0 { self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent)); self.bump(); }
            Ok(ok)
        };
        let gate = end.as_ref().and_then(|e| {
            if e["done"] == true { Some(self.check_completion_gates(agent, task, e)) }
            else if err.is_none_or(|x| x.trim().is_empty()) {
                let ev_now = self.current_evidence(agent);
                let pt = e["task"].as_i64().filter(|&n| n > 0).or_else(|| e["already_paused_checklist"].as_i64().filter(|&n| n > 0));
                gate_untracked_pause(e, &ev_now, pt.is_some_and(is_older_target)).map(Err)
                    .or_else(|| self.check_compiled_prose_rules(task, &format!("{}\n{}\n{}", s(&e["why"]), s(&e["need"]), s(&e["reply"]))).err().map(Err))
            } else { None }
        });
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
                    let clean_detail = msg.replace("Fix the failure, verify, and end again.", "").replace("Fix these issues, verify, and end again.", "").replace("Fix or retry before marking done.", "").trim().to_string();
                    let prefix = match tag {
                        "protected path modified" => "Paused because a human-owned file was edited",
                        "check_cmd failed" => "Paused because an automated verification check failed",
                        "verify_cmd failed" => "Paused because the subagent's verification command failed",
                        "anti-bloat guard" => "Paused because the diff exceeded Hive's file-size or diff-growth guard",
                        "independent verifier rejected" => "Paused because the independent code verifier flagged issues",
                        "independent verifier unavailable" => "Paused because the independent code verifier could not run",
                        "acceptance verifier failed" => "Paused because the independent acceptance verifier found unmet criteria",
                        "acceptance verifier unavailable" => "Paused because the independent acceptance verifier could not run",
                        "done:true untracked prompt" | "done:false untracked prompt" => "Paused because the owner's latest request was not recorded as a task",
                        _ => "Paused because a final verification check did not pass",
                    };
                    let user_summary = if clean_detail.is_empty() { format!("{prefix}.") } else { format!("{prefix}: {}", short(&clean_detail, 460)) };
                    let need = if token_cap_hit { "Auto-retry paused to save session tokens (not your provider quota). Inspect the latest checks and reply to continue or drop." } else { "Verification failed 3 times. Inspect the check log and reply to continue or drop." };
                    self.mark_needs_gate(agent, task, &user_summary, need);
                    if self.is_subagent_task(agent, task) { self.log(agent, task, 0, "handoff", &format!("Routed to lead agent (harness): {user_summary} {need}")); }
                    else { self.log(agent, task, 0, "needs you", &format!("{user_summary} {need}")); }
                    self.evidence.lock().unwrap().remove(&agent);
                } else {
                    let is_verifier_infra = matches!(tag, "acceptance verifier unavailable" | "independent verifier unavailable");
                    let escalation_note = if !is_verifier_infra && same_twice && rejections == 2 && self.is_subagent_task(agent, task) {
                        super::model_routing::escalate_subagent_on_double_rejection(self, agent, task, tag)
                    } else { String::new() };
                    if !is_verifier_infra && same_twice { msg = format!("{escalation_note}Attack the Premise: two attempts failed the same gate — stop patching symptoms and challenge the underlying assumption.\n\n{msg}"); }
                    self.spawn_turn(agent, msg);
                }
            }
            (Some(e), None) if e["done"] != true && Self::is_structured_clarification(&e) && err.is_none_or(|x| x.trim().is_empty()) => {
                if let Err(ambig) = finish_pause(&e) { self.log(agent, task, 0, "gate", "ambiguous pause target"); self.spawn_turn(agent, ambig); }
            }
            (Some(e), None) if e["done"] != true && (is_goal || active_tokens <= 600_000) && (self.rechecked.lock().unwrap().insert(agent) || is_goal) => {
                let goal_n = if is_goal { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c } else { 0 };
                let cap = self.goal_nudge_cap(task) as u32;
                if is_goal && goal_n > cap {
                    if let Err(ambig) = finish_pause(&e) {
                        self.log(agent, task, 0, "gate", "ambiguous pause target");
                        self.spawn_turn(agent, ambig);
                    }
                } else {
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
            (Some(e), None) if err.is_none_or(|x| x.trim().is_empty()) => match finish_pause(&e) {
                Ok(true) => { let row = self.db.get("select provider from tasks where id=?", args!(task)).unwrap_or(json!({})); let cur_p = { let p = s(&row["provider"]); if p.is_empty() { self.engine_name().into() } else { p } }; super::router::record_provider_healthy(self, &cur_p); }
                Err(ambig) => {
                    let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
                    if n <= 1 && (is_goal || active_tokens <= 600_000) { self.log(agent, task, 0, "gate", "ambiguous pause target"); self.spawn_turn(agent, ambig); }
                    else { self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent)); self.log(agent, task, 0, "hive", &ambig); }
                }
                Ok(false) => {
                    let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
                    if n <= (if is_goal { 8 } else { 2 }) && (is_goal || active_tokens <= 600_000) { self.log(agent, task, 0, "gate", "missing structured end_turn"); self.spawn_turn(agent, "The task isn't finished and you didn't say why you stopped and what you need. Keep going.".into()); }
                    else {
                        let words = self.db.get("select text from log where agent_id=? and who in ('agent','hive','progress','command') and trim(text)!='' order by id desc limit 1", args!(agent)).map(|r| s(&r["text"])).unwrap_or_default();
                        let why = if words.trim().is_empty() { "Agent exited 3 times without producing output or calling end_turn.".into() } else { format!("Agent stopped 3 times without finishing: {}", short(words.trim(), 500)) };
                        self.mark_needs(agent, task, &why, "Check provider sign-in/usage limits in Settings, or reply to retry, switch model, or drop.");
                    }
                }
            }
            _ if err.is_some_and(|e| !e.trim().is_empty()) => {
                let why = short(err.unwrap().trim(), 600);
                if self.try_recover_turn_error(agent, task, is_goal, &why) { self.bump(); return; }
                if self.is_subagent_task(agent, task) { self.mark_needs_with_kind(agent, task, true, "error", "subagent_error", &why, "Lead agent will recover, switch model/provider, or reassign this subagent."); }
                else { self.mark_needs(agent, task, &why, "Review the error above and reply to retry, switch model/provider, or drop this task."); }
            }
            _ => {
                let n = { let mut m = self.nudges.lock().unwrap(); let e = m.entry(agent).or_insert(0); *e += 1; *e };
                if n <= (if is_goal { 8 } else { 2 }) && (is_goal || active_tokens <= 600_000) { self.log(agent, task, 0, "gate", "missing structured end_turn"); self.spawn_turn(agent, "The task isn't finished and you didn't say why you stopped and what you need. Keep going.".into()); }
                else {
                    let words = self.db.get("select text from log where agent_id=? and who in ('agent','hive','progress','command') and trim(text)!='' order by id desc limit 1", args!(agent)).map(|r| s(&r["text"])).unwrap_or_default();
                    let why = if words.trim().is_empty() { "Agent exited 3 times without producing output or calling end_turn.".into() } else { format!("Agent stopped 3 times without finishing: {}", short(words.trim(), 500)) };
                    self.mark_needs(agent, task, &why, "Check provider sign-in/usage limits in Settings, or reply to retry, switch model/provider, or drop.");
                }
            }
        }
        self.bump();
    }

    fn check_local_workspace_checkpoint(&self, agent: i64, task: i64, cwd: &Path, edited_in_turn: bool, is_subagent: bool, is_external: bool) -> Option<(&'static str, String)> {
        let dir_s = cwd.to_string_lossy();
        let touched: Vec<String> = if !is_subagent && !is_external { self.current_evidence(agent).edited_files.into_iter().collect() } else { Vec::new() };
        let edited_in_repo = if touched.is_empty() { edited_in_turn } else { edited_in_turn && touched.iter().any(|p| hive_protocol::rules::repo_relative_path(&dir_s, p).is_some()) };
        let health = (!is_subagent && !is_external).then(|| hive_protocol::rules::inspect_repo_checkpoint_health(cwd)).flatten()
            .map(|h| if touched.is_empty() { h } else { hive_protocol::rules::filter_checkpoint_health_for_agent(&dir_s, &h, &touched, false) });
        if touched.is_empty() || health.as_ref().is_some_and(|h| h.dirty_files > 0) {
            if let Some((tag, mut msg)) = self.check_dirty_commit_guard(agent, task, cwd, edited_in_repo, is_subagent, is_external) {
                if let Some((_, extra)) = health.as_ref().and_then(|h| hive_protocol::rules::format_repo_checkpoint_notice(&dir_s, h, None, true)) { msg = format!("{msg} {extra}"); }
                return Some((tag, msg));
            }
        }
        if !edited_in_repo { return None; }
        let (need_commit, notice) = hive_protocol::rules::format_repo_checkpoint_notice(&dir_s, &health?, None, false)?;
        let since = now().saturating_sub(600_000);
        if !need_commit {
            if self.db.get("select 1 from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='hint' and text like 'unpushed commits%' and at>=?3 limit 1", args!(agent, task, since)).is_none() { self.log(agent, task, 0, "hint", &format!("unpushed commits: {notice}")); }
            return None;
        }
        if self.db.get("select 1 from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='hint' and text='dirty workspace commit' and at>=?3 limit 1", args!(agent, task, since)).is_some() { return None; }
        self.log(agent, task, 0, "hint", "dirty workspace commit");
        Some(("dirty workspace commit", notice))
    }
    fn remote_mac_uncommitted_target(&self, agent: i64, task: i64, ctx: &Value) -> Option<(String, usize, Vec<String>, bool)> {
        let ev = self.current_evidence(agent);
        let fb = { let f = s(&ctx["folder"]); if !f.trim().is_empty() { f } else { self.task_folder(task) } };
        let is_rem = |p: &str| !p.trim().is_empty() && !Path::new(p.trim()).is_dir() && (p.trim().starts_with("/Users/") || p.trim().starts_with("~/") || s(&ctx["edit_on_device"]).eq_ignore_ascii_case("mac"));
        let (mut last_ed, mut last_cm, mut cnt, mut tgt, mut touched, mut shell_mut) = (0i64, 0i64, 0usize, String::new(), Vec::<String>::new(), false);
        let since = if ev.turn_started_at > 0 { ev.turn_started_at.saturating_sub(1_000) } else { now().saturating_sub(3_600_000) };
        for r in self.db.all("select id, text from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='tool-item' and at>=?3 and (text like '%mac_put_file%' or text like '%mac_shell%') order by id asc", args!(agent, task, since)) {
            let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            if s(&v["status"]) != "completed" { continue; }
            let (id, tool) = (r["id"].as_i64().unwrap_or(0), s(&v["tool"]));
            if tool == "mac_put_file" {
                let p = s(&v["arguments"]["path"]);
                if let Some(d) = hive_protocol::rules::extract_remote_repo_folder(&p, &fb) {
                    if !tgt.is_empty() && tgt != d { touched.clear(); shell_mut = false; }
                    last_ed = id; cnt += 1; tgt = d;
                    if !p.trim().is_empty() && !touched.contains(&p) { touched.push(p); }
                }
            } else if tool == "mac_shell" {
                let cmd = s(&v["arguments"]["command"]);
                if let Some((cdir, _)) = hive_protocol::rules::git_commit_target(&cmd, &fb) {
                    if tgt.is_empty() || hive_protocol::rules::repo_relative_path(&tgt, &cdir).as_deref() == Some("") { last_cm = id; touched.clear(); shell_mut = false; }
                } else if hive_protocol::rules::is_remote_shell_mutating(&cmd) {
                    if let Some(d) = hive_protocol::rules::extract_remote_repo_folder(&cmd, &fb) {
                        if !tgt.is_empty() && tgt != d { touched.clear(); }
                        last_ed = id; cnt += 1; shell_mut = true;
                        for p in hive_protocol::rules::extract_remote_shell_touched_paths(&cmd, &d) { if !touched.contains(&p) { touched.push(p); } }
                        tgt = d;
                    }
                }
            }
        }
        if cnt > 0 && last_cm < last_ed && !tgt.trim().is_empty() { return Some((tgt, cnt, touched, shell_mut)); }
        if cnt == 0 && last_cm == 0 && is_rem(&fb) {
            let matched: Vec<String> = ev.edited_files.iter().filter(|p| hive_protocol::rules::repo_relative_path(&fb, p).is_some()).cloned().collect();
            if !matched.is_empty() { return Some((fb.clone(), matched.len(), matched.clone(), matched.iter().any(|p| hive_protocol::rules::repo_relative_path(&fb, p).as_deref() == Some("")))); }
        }
        None
    }
    fn check_remote_mac_commit_checkpoint(&self, agent: i64, task: i64, ctx: &Value) -> Option<(&'static str, String)> {
        let (folder, edits, touched, shell_mut) = self.remote_mac_uncommitted_target(agent, task, ctx)?;
        let since = now().saturating_sub(600_000);
        if self.db.get("select 1 from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='hint' and text='remote workspace commit' and at>=?3 limit 1", args!(agent, task, since)).is_some() { return None; }
        let probe_raw = (!self.is_stub()).then(|| self.db.all("select id, kind, coalesce(display_name,name) as name, seen from nodes where kind='mac' order by seen desc", &[]).into_iter().find(super::node_online))
            .flatten().and_then(|mac| self.call_node(&mac, "mac_shell", &json!({"command": hive_protocol::rules::remote_repo_probe_command(&folder), "timeout": 8}), agent, 10).ok())
            .map(|o| if o.is_string() { s(&o) } else { s(&o["text"]) });
        if probe_raw.as_deref().is_some_and(|t| t.lines().any(|l| l.trim() == "HIVE_NOT_GIT")) { return None; }
        let msg = if let Some(h) = probe_raw.as_deref().and_then(hive_protocol::rules::parse_remote_repo_probe) {
            let scoped = hive_protocol::rules::filter_checkpoint_health_for_agent(&folder, &h, &touched, shell_mut);
            let (need_c, notice) = hive_protocol::rules::format_repo_checkpoint_notice(&folder, &scoped, Some("mac"), true)?;
            if !need_c { self.log(agent, task, 0, "hint", &format!("unpushed commits: {notice}")); return None; }
            notice
        } else { hive_protocol::rules::format_remote_checkpoint_fallback(&folder, "mac", edits) };
        self.log(agent, task, 0, "hint", "remote workspace commit");
        Some(("remote workspace commit", msg))
    }
    pub(super) fn attach_checkpoint_reminder(&self, agent: i64, tid: i64, entry: &mut Value) {
        let ctx: Value = self.db.get("select request_id from tasks where id=?", args!(tid)).and_then(|r| self.db.get("select context from requests where id=?", args!(r["request_id"].clone()))).and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(json!({}));
        let (mut notes, existing) = (Vec::new(), s(&entry["commit_reminder"]));
        if !self.is_subagent_task(agent, tid) {
            let f = self.task_folder(tid);
            let ws = if !f.trim().is_empty() && Path::new(f.trim()).is_dir() { Some(std::path::PathBuf::from(f.trim())) } else { self.db.get("select id, project, nodes from tasks where id=?", args!(tid)).map(|r| self.cwd(&r)).filter(|d| d.is_dir()) };
            if let Some(dir) = ws { if let Some((_, n)) = hive_protocol::rules::inspect_repo_checkpoint_health(&dir).and_then(|h| hive_protocol::rules::format_repo_checkpoint_notice(&dir.to_string_lossy(), &h, None, !existing.is_empty())) { notes.push(n); } }
        }
        if let Some((rf, ed, _, _)) = self.remote_mac_uncommitted_target(agent, tid, &ctx) { notes.push(hive_protocol::rules::format_remote_checkpoint_fallback(&rf, "mac", ed)); }
        if !notes.is_empty() { entry["commit_reminder"] = json!(if existing.is_empty() { notes.join(" ") } else { format!("{existing} {}", notes.join(" ")) }); }
    }
    fn mark_needs(self: &Arc<Self>, agent: i64, task: i64, why: &str, need: &str) { self.mark_needs_with_kind(agent, task, true, "error", "mark_needs", why, need); }
    pub(super) fn mark_needs_gate(self: &Arc<Self>, agent: i64, task: i64, why: &str, need: &str) { self.mark_needs_with_kind(agent, task, false, "harness", "mark_needs_gate", why, need); }
    fn mark_needs_with_kind(self: &Arc<Self>, agent: i64, task: i64, is_err: bool, kind: &str, tab_reason: &str, why: &str, need: &str) {
        self.db.run("update tasks set status='needs', needs_is_error=?, needs_kind=?, resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status!='dropped'", args!(i64::from(is_err), kind, why, need, format!("[needs] {}", short(why, 220)), now(), task));
        self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
        self.close_agent_tabs(task, tab_reason);
        self.notify_parent_subagent_paused(task, kind, why, need);
    }
}

fn is_git_mutating_command(cmd: &str) -> bool {
    let mut it = cmd.split_whitespace().peekable();
    while let Some(tok) = it.next() {
        if tok != "git" { continue; }
        while let Some(&next) = it.peek() {
            if matches!(next, "-C" | "-c" | "--git-dir" | "--work-tree") { it.next(); it.next(); }
            else if next.starts_with('-') { it.next(); }
            else { return matches!(next, "commit" | "apply" | "cherry-pick" | "merge" | "rebase" | "am" | "revert" | "rm" | "mv"); }
        }
    }
    false
}

#[cfg(test)]
#[path = "tests_gates.rs"]
mod hygiene_and_dependency_tests;

#[cfg(test)]
mod recycled_image_tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn blocks_recycled_api_files_across_project_with_safe_exemptions_and_alignment_guidance() {
        let state = std::env::temp_dir().join(format!("hive-recycled-srv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(state.join("files")).unwrap();
        let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let seed_file = |name: &str| -> i64 { let fid = hive.db.run("insert into files(at,name,node) values(1,?,'vm')", args!(name)); std::fs::write(state.join("files").join(format!("{fid}-{name}")), b"\x89PNG\r\n\x1a\n").unwrap(); fid };
        let (f1, f2, f_own, f10) = (seed_file("shot1.png"), seed_file("shot2.png"), seed_file("owner_ref.png"), { for _ in 0..7 { seed_file("pad.png"); } seed_file("shot10.png") });
        let req = hive.db.run("insert into requests(text,node,context,status,at) values('UI checks','mac',?,'done',1)", args!(json!({"project":"alpha","folder":state.to_string_lossy()}).to_string()));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',1,1)", &[]);
        let mk_t = |proj: &str, title: &str, quote: &str, status: &str| hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,?,?,?,?,?,'checklist',1,1)", args!(req, proj, title, quote, status, aid));
        let t1 = mk_t("alpha", "Fix header", "fix header", "done");
        hive.db.run("update tasks set outcome=? where id=?", args!(format!("Fixed header.\n![Header](/api/files/{f1})"), t1));
        let t2 = mk_t("alpha", "Fix footer", "fix footer", "working");
        assert!(hive.tool_inner("end_tasks", &json!({"task": t2, "done": true, "outcome": format!("Fixed footer.\n![Footer](/api/files/{f1})")}), aid, t1).unwrap_err().contains("Recycled screenshot blocked:"));
        assert_eq!(hive.check_completion_gates(aid, t2, &json!({"done": true, "outcome": format!("Fixed.\n![F](/api/files/{f1})")})).unwrap_err().0, "recycled outcome image");
        assert!(hive.tool_inner("end_tasks", &json!({"task": t2, "done": true, "outcome": format!("Fixed footer.\n![Footer](/api/files/{f10})")}), aid, t1).is_ok());
        assert!(hive.tool_inner("end_tasks", &json!({"task": t1, "done": true, "outcome": format!("Updated header.\n![Header](/api/files/{f1})")}), aid, t1).is_ok());
        let t_beta = mk_t("beta", "Fix beta header", "fix", "working");
        assert!(hive.tool_inner("end_tasks", &json!({"task": t_beta, "done": true, "outcome": format!("Fixed beta.\n![B](/api/files/{f1})")}), aid, t1).is_ok());
        let (t_ba, t_ba_bad) = (mk_t("alpha", "Before and after navbar polish", "polish navbar", "working"), mk_t("alpha", "Before and after card polish", "polish card", "working"));
        assert!(hive.tool_inner("end_tasks", &json!({"task": t_ba, "done": true, "outcome": format!("Comparison:\n![Before](/api/files/{f1})\n![After](/api/files/{f2})")}), aid, t1).is_ok());
        assert!(hive.tool_inner("end_tasks", &json!({"task": t_ba_bad, "done": true, "outcome": format!("Comparison:\n![Before](/api/files/{f1})\n![After](/api/files/{f10})")}), aid, t1).is_err());
        hive.db.run("update tasks set status='done' where id=?", args!(t_ba_bad));
        hive.db.run("insert into log(task_id,who,text,at) values(?,'owner',?,1)", args!(t1, format!("Ref screenshot /api/files/{f_own}")));
        let (to1, to2) = (mk_t("alpha", "Owner ref 1", "check", "working"), mk_t("alpha", "Owner ref 2", "check", "working"));
        assert!(hive.tool_inner("end_tasks", &json!({"task": to1, "done": true, "outcome": format!("Checked ![Ref](/api/files/{f_own})")}), aid, t1).is_ok());
        assert!(hive.tool_inner("end_tasks", &json!({"task": to2, "done": true, "outcome": format!("Verified ![Ref](/api/files/{f_own})")}), aid, t1).is_ok());
        let t_vis = mk_t("alpha", "Capture screenshot of sidebar", "capture screenshot of sidebar", "working");
        let (_, align_err) = hive.check_completion_gates(aid, t_vis, &json!({"done": true, "outcome": "Updated sidebar layout."})).unwrap_err();
        assert!(align_err.contains("NEVER recycle a screenshot from another task"), "got: {align_err}");
        assert!(hive.check_compiled_prose_rules(t_vis, "Completed at 10:09 UTC.").is_ok());
        hive.db.run("insert into rules(scope,text,active,at) values('','Never report timestamps in UTC; always use the owner device local timezone.',1,1)", &[]);
        assert!(hive.check_compiled_prose_rules(t_vis, "Completed at 10:09 UTC.").unwrap_err().0 == "raw utc timestamp" && hive.check_compiled_prose_rules(t_vis, "Completed at 4:09 AM CST (`10:09 UTC` in log).").is_ok());
        let r_req = hive.db.run("insert into requests(text,node,context,status,at) values('Fix remote repo','vm',?,'done',1)", args!(json!({"project":"demo-app","folder":"/Users/you/demo-app","edit_on_device":"mac"}).to_string()));
        let r_tid = hive.add_task(r_req, &json!({"title":"Remote fix","quote":"Fix remote repo","nodes":["vm","mac"],"mode":"direct"}));
        let r_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','Remote','working',1,1)", args!(r_tid));
        hive.db.run("update tasks set agent_id=? where id=?", args!(r_aid, r_tid));
        hive.log(r_aid, r_tid, 0, "tool-item", &json!({"tool":"mac_put_file","status":"completed","arguments":{"path":"/Users/you/demo-app/src/app.ts"}}).to_string());
        let (r_tag, r_msg) = hive.check_completion_gates(r_aid, r_tid, &json!({"done":true,"outcome":"Updated remote app."})).unwrap_err();
        assert!(r_tag == "remote workspace commit" && r_msg.contains("git -C \"/Users/you/demo-app\"") && r_msg.contains("mac_shell"), "got: {r_tag} {r_msg}");
        let mut ck_entry = json!({"id": r_tid, "status": "done"});
        hive.attach_checkpoint_reminder(r_aid, r_tid, &mut ck_entry);
        assert!(s(&ck_entry["commit_reminder"]).contains("git -C \"/Users/you/demo-app\""));
        hive.db.run("delete from log where who='hint' and text='remote workspace commit'", &[]);
        hive.log(r_aid, r_tid, 0, "tool-item", &json!({"tool":"mac_shell","status":"completed","arguments":{"command":"git -C /Users/you/demo-app add src/app.ts && git -C /Users/you/demo-app commit -m 'checkpoint'"}}).to_string());
        assert!(hive.check_completion_gates(r_aid, r_tid, &json!({"done":true,"outcome":"Updated and committed remote app."})).is_ok());
        let _ = std::fs::remove_dir_all(&state);
    }
}
