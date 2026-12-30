//! Post-turn completion, retry, escalation, and error recovery state machine (`after_turn`).
use super::prompt_parsing::gate_untracked_pause;
use super::super::{ended, Hive, RECHECK};
use crate::{args, db::now};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(crate) fn after_turn(self: &Arc<Self>, agent: i64, task: i64, status: &str, err: Option<&str>) {
        if status == "interrupted" { return; }
        let task_row = self.db.get("select status, coalesce(mode,'worker') as mode, coalesce(outcome,'') as outcome, coalesce(provider,'') as provider from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let t = s(&task_row["status"]);
        let end = self.last.lock().unwrap().remove(&agent).and_then(|m| ended(&m));
        if t != "working" { self.after_turn_non_working(agent, task, &task_row, end.as_ref(), err); return; }
        if self.try_park_paused_or_approval(agent, task, end.as_ref(), err) { return; }
        let is_goal = self.is_goal_task(task);
        let active_tokens = self.db.active_thread_tokens(agent);
        let is_older_target = |pid: i64| pid > 0 && (pid != task || self.db.get("select 1 from log where task_id=? and who in ('agent','done') limit 1", args!(pid)).is_some());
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
                        super::super::model_routing::escalate_subagent_on_double_rejection(self, agent, task, tag)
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
                    if let Err(ambig) = finish_pause(&e) { self.log(agent, task, 0, "gate", "ambiguous pause target"); self.spawn_turn(agent, ambig); }
                } else {
                    self.log(agent, task, 0, "gate", if is_goal { "goal continue" } else { "done:false recheck" });
                    self.spawn_turn(agent, if is_goal { "Goal mode (/goal) is active — never stop early. Record what you proved or ruled out, pick a genuinely new concrete angle, verify formally, and keep going." } else { RECHECK }.into());
                }
            }
            (Some(e), Some(Ok(diff_stat))) => {
                let row = self.db.get("select provider from tasks where id=?", args!(task)).unwrap_or(json!({}));
                let cur_p = { let p = s(&row["provider"]); if p.is_empty() { self.engine_name().into() } else { p } };
                super::super::router::record_provider_healthy(self, &cur_p);
                if !diff_stat.is_empty() { self.log(agent, task, 0, "diff", &diff_stat); }
                self.nudges.lock().unwrap().remove(&agent);
                let _ = self.finish(agent, task, &e);
            }
            (Some(e), None) if err.is_none_or(|x| x.trim().is_empty()) => match finish_pause(&e) {
                Ok(true) => { let row = self.db.get("select provider from tasks where id=?", args!(task)).unwrap_or(json!({})); let cur_p = { let p = s(&row["provider"]); if p.is_empty() { self.engine_name().into() } else { p } }; super::super::router::record_provider_healthy(self, &cur_p); }
                Err(ambig) => {
                    let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
                    if n <= 1 && (is_goal || active_tokens <= 600_000) { self.log(agent, task, 0, "gate", "ambiguous pause target"); self.spawn_turn(agent, ambig); }
                    else { self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent)); self.log(agent, task, 0, "hive", &ambig); }
                }
                Ok(false) => self.nudge_or_pause_unfinished(agent, task, is_goal, active_tokens),
            },
            _ if err.is_some_and(|e| !e.trim().is_empty()) => {
                let why = short(err.unwrap().trim(), 600);
                if self.try_recover_turn_error(agent, task, is_goal, &why) { self.bump(); return; }
                if self.is_subagent_task(agent, task) { self.mark_needs_with_kind(agent, task, true, "error", "subagent_error", &why, "Lead agent will recover, switch model/provider, or reassign this subagent."); }
                else { self.mark_needs(agent, task, &why, "Review the error above and reply to retry, switch model/provider, or drop this task."); }
            }
            _ => self.nudge_or_pause_unfinished(agent, task, is_goal, active_tokens),
        }
        self.bump();
    }

    fn nudge_or_pause_unfinished(self: &Arc<Self>, agent: i64, task: i64, is_goal: bool, active_tokens: i64) {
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
