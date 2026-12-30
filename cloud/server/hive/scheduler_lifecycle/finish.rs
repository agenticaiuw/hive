use super::dedup::{has_new_refs, is_same_substantive_needs};
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) struct FinishMeta {
    pub req_id: i64,
    pub proj: String,
    pub title: String,
    pub mode: String,
    pub is_repeating: bool,
    pub reply_txt: String,
    pub is_session_anchor: bool,
    pub is_root: bool,
    pub closed_ck_this_turn: bool,
    pub delivered_in_checklist: bool,
}

impl Hive {
    pub(in crate::hive) fn finish(self: &Arc<Self>, agent: i64, task: i64, e: &Value) -> bool {
        let info = self.db.get("select request_id, project, title, status, coalesce(mode,'worker') as mode, coalesce(completed_at,0) as completed_at, coalesce(title_refined,0) as title_refined, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(controls_json,'') as controls_json, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(at,0) as at, coalesce(updated,0) as updated, coalesce(reviewed_at,0) as reviewed_at, coalesce(every,0) as every, coalesce((select cast(json_extract(r.context,'$.repeat_every_mins') as integer) from requests r where r.id=tasks.request_id), 0) as repeat_mins, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let (req_id, proj, title, mode) = (info["request_id"].as_i64().unwrap_or(0), s(&info["project"]), s(&info["title"]), s(&info["mode"]));
        let is_repeating = info["every"].as_i64().unwrap_or(0) > 0 || info["repeat_mins"].as_i64().unwrap_or(0) > 0;
        let reply_txt = s(&e["reply"]);
        let turn_start = self.current_evidence(agent).turn_started_at;
        let is_session_anchor = e["manual"] != true && e["_explicit_end_task"] != true && agent > 0 && mode != "external"
            && self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(agent)).and_then(|r| r["tid"].as_i64()).unwrap_or(0) == task;
        let is_root = e["manual"] != true && agent > 0 && !matches!(mode.as_str(), "checklist" | "external");
        let closed_ck_this_turn = (is_root || is_session_anchor) && turn_start > 0 && self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='done' and (coalesce(completed_at,0)>=?3 or coalesce(updated,0)>=?3) limit 1", args!(agent, task, turn_start)).is_some();
        let delivered_in_checklist = closed_ck_this_turn || (is_root && (!s(&info["outcome"]).trim().is_empty() || !s(&info["outcome_html"]).trim().is_empty() || !s(&info["outcome_diff"]).trim().is_empty()) && self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='done' and (id>?2 or coalesce(at,0)>coalesce(?3,0)) limit 1", args!(agent, task, info["at"].as_i64().unwrap_or(0))).is_some());
        if e["done"] == true {
            let meta = FinishMeta { req_id, proj, title, mode, is_repeating, reply_txt, is_session_anchor, is_root, closed_ck_this_turn, delivered_in_checklist };
            if self.finish_done(agent, task, e, &info, &meta) { return true; }
        } else if s(&e["status"]) == "parked" {
            return self.finish_parked(agent, task, e);
        } else {
            if !reply_txt.trim().is_empty() {
                let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default();
                if prev.trim() != reply_txt.trim() { self.log(agent, task, 0, "agent", reply_txt.trim()); }
            }
            if is_session_anchor && !is_repeating && s(&info["status"]) == "done" && info["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&info["outcome"]).trim().is_empty() && !self.is_subagent_task(agent, task) {
                ops::expire_takeover_approvals(self, agent);
                self.advance_or_set_agent_status(agent, "idle");
                self.close_agent_tabs(task, "finish_done_anchor");
                self.monitors.lock().unwrap().remove(&task); self.nudges.lock().unwrap().remove(&agent);
                self.rechecked.lock().unwrap().remove(&agent); self.evidence.lock().unwrap().remove(&agent);
                self.bump(); let _ = self.drain_queued_messages(agent, task);
                return true;
            }
            let unresolved = self.unresolved_deps(&self.task_deps(&info));
            if !unresolved.is_empty() {
                let wait_lbl = unresolved.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                let wait_human = self.dep_wait_label(&unresolved, &proj).unwrap_or_else(|| "Waiting on prerequisite task".into());
                let (w, no, nh, nd) = (s(&e["why"]), s(&e["outcome"]).trim().to_string(), s(&e["outcome_html"]).trim().to_string(), s(&e["outcome_diff"]).trim().to_string());
                let prog = if !w.trim().is_empty() && !w.trim().to_ascii_lowercase().starts_with("[blocked]") { format!("{wait_human} — {}", short(w.trim(), 180)) } else { wait_human };
                let was_done = s(&info["status"]) == "done" || info["completed_at"].as_i64().unwrap_or(0) > 0;
                let clear_stale = i64::from(was_done && no.is_empty());
                self.db.run("update tasks set status='waiting_on', completed_at=0, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=case when ?!='' then ? when ?=1 then '' else outcome end, outcome_html=case when ?!='' then ? when ?=1 then '' else outcome_html end, outcome_diff=case when ?!='' then ? when ?=1 then '' else outcome_diff end, reviewed_at=case when ?=1 then 0 else reviewed_at end, progress=?, updated=? where id=?", args!(no.as_str(), no.as_str(), clear_stale, nh.as_str(), nh.as_str(), clear_stale, nd.as_str(), nd.as_str(), clear_stale, i64::from(was_done), prog.clone(), now(), task));
                ops::resolve_open_clarifications(self, task, agent, "waiting_on");
                ops::expire_takeover_approvals(self, agent);
                self.advance_or_set_agent_status(agent, "idle");
                self.demote_assigned_target_tasks(task, now());
                self.close_agent_tabs(task, "waiting_on");
                self.log(agent, task, 0, "progress", &prog);
                self.log(0, task, 0, "worker", &format!("Task #{task} ({}) waiting on {wait_lbl}", short(&title, 100)));
            } else if !s(&e["why"]).trim().is_empty() && !s(&e["need"]).trim().is_empty() {
                if let Some(apr) = self.turn_decided_approval(agent, task) { self.resume_from_decided_approval(agent, task, &apr); return true; }
                let has_apr = ops::has_pending_approval(self, agent, task);
                let (why, need) = (s(&e["why"]), s(&e["need"]));
                let is_sub = self.is_subagent_task(agent, task);
                let explicit_owner = has_apr || (!is_sub && (s(&e["status"]) == "waiting_for_owner" || e["human_required"] == true || e["options"].as_array().is_some_and(|a| !a.is_empty()) || e["fields"].as_array().is_some_and(|a| !a.is_empty())));
                let raw_nk = { let r = s(&e["needs_kind"]); if r.trim().is_empty() && s(&e["status"]) == "blocked" { "blocked".into() } else { r } };
                let needs_kind = if e["is_error"] == true { "error" }
                    else if explicit_owner { "owner" }
                    else { ops::infer_needs_kind(&raw_nk, false, &why, &need, is_sub) };
                let prog = if has_apr { "Waiting for approval in floating window".into() } else { format!("[blocked] {}", short(&need, 240)) };
                let (nw, nn, no, nh, nd) = (if has_apr { "" } else { why.as_str() }, if has_apr { "" } else { need.as_str() }, s(&e["outcome"]).trim().to_string(), s(&e["outcome_html"]).trim().to_string(), s(&e["outcome_diff"]).trim().to_string());
                let no_new_rich = (nh.is_empty() || nh == s(&info["outcome_html"]).trim()) && (nd.is_empty() || nd == s(&info["outcome_diff"]).trim()) && !has_new_refs(&format!("{} {} {}", s(&info["why"]), s(&info["need"]), s(&info["outcome"])), &format!("{nw} {nn} {no}"));
                if !has_apr && (is_same_substantive_needs(&info, nw, nn, &no, &nh, &nd) || (s(&info["status"]) == "needs" && closed_ck_this_turn && no_new_rich && e["is_error"] != true && e["options"].as_array().is_none_or(|a| a.is_empty()) && e["fields"].as_array().is_none_or(|a| a.is_empty()))) {
                    self.db.run("update tasks set status='needs', completed_at=0, needs_is_error=?, needs_kind=?, resume_at=0 where id=? and status!='dropped'", args!(i64::from(e["is_error"] == true), needs_kind, task));
                } else {
                    let chg = i64::from(s(&info["status"]) != "needs" || s(&info["why"]).trim() != nw.trim() || s(&info["need"]).trim() != nn.trim() || (!no.is_empty() && s(&info["outcome"]).trim() != no.as_str()) || (!nh.is_empty() && s(&info["outcome_html"]).trim() != nh.as_str()) || (!nd.is_empty() && s(&info["outcome_diff"]).trim() != nd.as_str()));
                    self.db.run("update tasks set status='needs', completed_at=0, needs_is_error=?, needs_kind=?, resume_at=0, why=?, need=?, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress=?, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=? and status!='dropped'", args!(i64::from(e["is_error"] == true), needs_kind, nw, nn, no.as_str(), no.as_str(), nh.as_str(), nh.as_str(), nd.as_str(), nd.as_str(), prog, chg, chg, now(), task));
                    if !has_apr && !is_sub && needs_kind == "owner" { ops::save_clarification_with_fields(self, task, &why, &need, &e["options"], &e["fields"]); }
                    else if !has_apr { ops::resolve_open_clarifications(self, task, agent, if is_sub { "routed_to_parent" } else { "non_owner_pause" }); }
                    self.db.run("update tasks set view_rev=coalesce(view_rev,0)+1 where id=?", args!(task));
                }
                ops::expire_takeover_approvals(self, agent);
                self.advance_or_set_agent_status(agent, "idle");
                self.close_agent_tabs(task, "finish_needs");
                if is_sub {
                    self.notify_parent_subagent_paused(task, needs_kind, &why, &need);
                }
                if !has_apr {
                    if is_sub {
                        self.log(agent, task, 0, "handoff", &format!("Routed to lead agent ({needs_kind}): {why} | Need: {need}"));
                        self.log(0, task, 0, "worker", &format!("Subagent #{task} ({}) routed pause ({needs_kind}) to lead agent: {}", short(&title, 100), short(&need, 200)));
                    } else {
                        self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
                        self.log(0, task, 0, "worker", &format!("Task #{task} ({}) needs owner: {}", short(&title, 100), short(&need, 200)));
                    }
                }
            } else if s(&e["status"]) == "waiting_for_subagents" || (s(&e["need"]).trim().is_empty() && self.can_lead_yield_to_subagents(agent, task)) {
                self.yield_lead_for_subagents(agent, task, &reply_txt, &s(&e["outcome"]));
                let _ = self.drain_queued_messages(agent, task);
                return true;
            } else { return false; }
        }
        crate::db::outcome_diff::prune_latest_redundant_revision(&self.db, task);
        self.monitors.lock().unwrap().remove(&task);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
        let _ = self.drain_queued_messages(agent, task);
        true
    }
}
