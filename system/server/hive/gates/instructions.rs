//! Worker and lead-agent system prompt assembly.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

impl Hive {
    pub(crate) fn autonomous_signin_guidance(&self) -> Option<&'static str> {
        ops::is_always_allowed(self, "mac_input", "mac_authenticate").then_some("Autonomous platform sign-in (Mac password auto-allowed): Signing into a platform is NOT a one-way door — NEVER pause to ask the owner to sign in manually. Autonomously complete platform sign-ins (including Apple / App Store Connect) using `type_password` / `hive-cred`, Safari saved passwords or Passkey autofill + `mac_input(action=\"authenticate\", enter=true)`, and macOS trusted-device 2FA popups (click \"Allow\" and read the 6-digit code via `mac_screenshot` + `mac_input`). Only pause for genuine irreversible one-way doors (e.g., publishing, App Review submission, outbound sends) or physical-only hardware/CAPTCHA gates with no Mac password fallback.\n")
    }

    pub(crate) fn instructions(&self, task: &Value) -> String {
        let nodes = self.task_kinds(task);
        let req = self.db.get("select * from requests where id=?", args!(task["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (proj, site, raw_app, raw_folder) = (s(&task["project"]).trim().to_string(), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]));
        let folder = if !raw_folder.trim().is_empty() {
            raw_folder.clone()
        } else if nodes.iter().any(|n| n == "hive") {
            self.repo.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            String::new()
        };
        let aid_for_tasks = task["agent_id"].as_i64().unwrap_or(0);
        let tid_for_subs = task["id"].as_i64().unwrap_or(0);
        let is_subagent = ctx["parent_task_id"].as_i64().unwrap_or(0) > 0
            || ctx["monitor_task"].as_i64().unwrap_or(0) > 0
            || !s(&ctx["handoff_from"]).trim().is_empty()
            || s(&task["mode"]) == "subagent"
            || (aid_for_tasks > 0
                && self.db.get("select coalesce(role,'') as r from agents where id=?", args!(aid_for_tasks)).is_some_and(|r| s(&r["r"]) == "subagent"));
        let mut prompt_tags = nodes.clone();
        prompt_tags.push(if is_subagent { "subagent".into() } else { "lead".into() });
        let mut t = format!(
            "{}\n\nTask #{} {}\nOwner words: \"{}\"\nRequest (from {}): {}\n",
            self.prompt_for("worker", &prompt_tags),
            task["id"],
            s(&task["title"]),
            s(&task["quote"]),
            s(&req["node"]),
            s(&req["text"])
        );
        if !proj.is_empty() {
            t += &format!("Project: {proj}\n");
        }
        if let Some(clk) = self.owner_device_clock_line() {
            t += &format!("{clk}\n");
        }
        let mut fups: Vec<(String, String)> = self
            .db
            .all("select who,text from log where task_id=? and who in ('owner','orchestrator') order by id", args!(task["id"].clone()))
            .into_iter()
            .map(|e| (if e["who"] == "owner" { "Owner" } else { "Orchestrator" }.to_string(), s(&e["text"])))
            .collect();
        // Keep newest follow-ups completely intact (never silently drop the tail of the latest owner turn when history is long).
        let (mut kept, mut fup_chars) = (Vec::new(), 0usize);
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
        if aid_for_tasks > 0 {
            let open_items = self.db.all("select id, title, status from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued','idle') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by id", args!(aid_for_tasks));
            if !open_items.is_empty() {
                t += "\nOpen tracked tasks for this session (close each via `end_tasks` once verified):\n";
                for it in &open_items {
                    t += &format!("- #{} [{}] {}\n", it["id"], s(&it["status"]), s(&it["title"]));
                }
            }
            let waiting = self.db.all("select id, title, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='waiting_on' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by id", args!(aid_for_tasks));
            if !waiting.is_empty() {
                t += "\nBlocked / waiting_on tasks (auto-unblock once prerequisites finish):\n";
                for wt in &waiting {
                    let mut ds: Vec<i64> = serde_json::from_str(&s(&wt["depends_on_json"])).unwrap_or_default();
                    let d0 = wt["depends_on"].as_i64().unwrap_or(0);
                    if d0 > 0 && !ds.contains(&d0) {
                        ds.push(d0);
                    }
                    t += &format!(
                        "- #{} [waiting_on] {}{}\n",
                        wt["id"],
                        s(&wt["title"]),
                        if ds.is_empty() { String::new() } else { format!(" (waiting on {})", ds.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ")) }
                    );
                }
            }
            let active_subs = self.session_active_subagents(aid_for_tasks, tid_for_subs);
            if !active_subs.is_empty() {
                let pools = self.session_subagent_pool_counts(tid_for_subs);
                t += &format!(
                    "\nActive/queued subagents already running for this session (writers {}/{}, readers {}/{} — do NOT duplicate their work):\n",
                    pools.running_writers,
                    super::super::scheduler::MAX_CONCURRENT_WRITERS,
                    pools.running_readers,
                    super::super::scheduler::MAX_CONCURRENT_READERS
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
        t += &super::super::model_routing::build_runtime_model_guidance(self, task, is_subagent);
        if !is_subagent {
            let aid_nm = task["agent_id"].as_i64().unwrap_or(0);
            if aid_nm > 0 && self.db.get("select coalesce(session_title,'') as st from agents where id=?", args!(aid_nm)).is_some_and(|r| s(&r["st"]).trim().is_empty()) {
                t += "Session identity: this Agent Session does not have a clean session name yet — pass a concise 2-4 word noun-phrase `session_title` (describing this session's role/workspace, e.g. 'Hive Core', 'Glyph Studio', NEVER an imperative task sentence starting with Fix/Add/Explain/Switch) on your first `report_progress` or `end_turn`.\n";
            }
        }
        if is_subagent {
            let assigned_targets = self.assigned_target_tasks(tid_for_subs);
            if !assigned_targets.is_empty() {
                let target_descs: Vec<String> = assigned_targets
                    .iter()
                    .map(|&ttid| {
                        self.db
                            .get("select title, status from tasks where id=?", args!(ttid))
                            .map(|r| format!("#{ttid} “{}” ({})", short(&s(&r["title"]), 72), s(&r["status"])))
                            .unwrap_or_else(|| format!("#{ttid}"))
                    })
                    .collect();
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
        self.append_instructions_context(&mut t, task, &req, &nodes, &site, &raw_app, &folder, &proj, is_subagent);
        t
    }
}
