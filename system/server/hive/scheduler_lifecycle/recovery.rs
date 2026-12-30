use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::json;
use std::sync::Arc;

impl Hive {
    /// Auto-recovers provider/model errors (stale/missing conversation thread, API 400 thread reset,
    /// intra/cross-provider quota failover, and transient/quota backoff auto-resume) without owner clicks.
    pub(in crate::hive) fn try_recover_turn_error(self: &Arc<Self>, agent: i64, task: i64, is_goal: bool, why: &str) -> bool {
        let low_err = why.to_ascii_lowercase();
        let has_thread = self.db.get("select thread from agents where id=?", args!(agent)).is_some_and(|r| !s(&r["thread"]).is_empty());
        let missing_thread = has_thread
            && ((low_err.contains("conversation") && low_err.contains("not found"))
                || low_err.contains("thread not found")
                || low_err.contains("session not found")
                || low_err.contains("no conversation found")
                || low_err.contains("unknown thread"));
        let bad_turn_state = missing_thread
            || low_err.contains("invalid_argument")
            || low_err.contains("code 400")
            || low_err.contains("thought_signature")
            || (why.contains("ActiveTurnOutputSchemaMismatch") && has_thread);
        if bad_turn_state {
            self.db.run("update agents set thread=NULL where id=?", args!(agent));
            let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
            let cap = if is_goal { 6 } else { 2 };
            if n <= cap {
                let last_input = self.db.get(
                    "select text from log where agent_id=? and who in ('model input','owner') and at>=? order by id desc limit 1",
                    args!(agent, now() - 600_000),
                ).map(|r| s(&r["text"]).trim().to_string()).filter(|t| !t.is_empty());
                let mut retry_msg = if missing_thread {
                    "Your previous provider conversation thread expired (`conversation not found`). You are now in a fresh thread — inspect saved Hive tasks/objects/memory/files and handle the prompt below cleanly without duplicating already-saved work.".to_string()
                } else {
                    "Your previous provider turn hit an API 400 / invalid-argument or thread-schema error (often from a large parallel tool batch or context limit). You are now in a fresh thread — inspect what you already saved in Hive (`objects`/`memory`/files) and continue right where you left off in smaller batches (≤4 tool calls per turn) without duplicating saved items.".to_string()
                };
                if let Some(inp) = last_input {
                    retry_msg.push_str("\n\nPrompt to handle now:\n");
                    retry_msg.push_str(&short(&inp, 6000));
                }
                self.log(agent, task, 0, "hive", &format!("Provider rejected turn state ({}) — auto-recovering cleanly in a fresh thread (attempt {n}/{cap}).", short(why, 120)));
                self.spawn_turn(agent, retry_msg);
                return true;
            }
        }
        let row = self.db.get("select provider, model, effort from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let cur_p = { let p = s(&row["provider"]); if p.is_empty() { self.engine_name().to_string() } else { p } };
        let cur_m = s(&row["model"]);
        let cur_e = s(&row["effort"]);
        let is_sub = self.is_subagent_task(agent, task);
        let err_kind = crate::hive::router::record_model_failure(self, &cur_p, &cur_m, why);
        let is_quota = matches!(err_kind, crate::hive::router::ProviderErrorKind::Cooldown(_));
        let is_expired = matches!(err_kind, crate::hive::router::ProviderErrorKind::Expired);
        if is_quota || is_expired {
            let recent_sw = self.db.get("select count(*) as n from log where task_id=? and who='hive' and text like 'Auto-switched%' and at>?", args!(task, now() - 900_000))
                .and_then(|r| r["n"].as_i64()).unwrap_or(0);
            let failover_target = if recent_sw < 3 {
                crate::hive::router::pick_best_failover_target_for_task(self, task, &cur_p, &cur_m, &cur_e).or_else(|| {
                    let cand = ["antigravity", "claude", "codex"];
                    crate::hive::router::pick_healthy_failover(self, &cur_p, &cand)
                        .filter(|p| self.is_stub() || crate::setup::probe_account(&self.state, p).1)
                        .or_else(|| self.quota_failover_provider(task).map(String::from).filter(|p| crate::hive::router::is_provider_available(self, p)))
                        .map(|p| (p, String::new(), cur_e.clone()))
                })
            } else { None };
            if let Some((next_prov, next_mdl, next_eff)) = failover_target {
                let cur_lbl = crate::setup::label(&cur_p);
                self.db.run("update tasks set status='queued', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, updated=? where id=? and status not in ('done','dropped')", args!(now(), task));
                let mut cfg = json!({"provider": next_prov.as_str(), "effort": next_eff, "resume": true});
                if !next_mdl.is_empty() { cfg["model"] = json!(next_mdl); }
                if let Ok(sw) = self.update_task_config(task, &cfg) {
                    let nl = crate::setup::label(&next_prov);
                    let cause = if is_expired { "expired subscription or sign-in error" } else { "quota/rate limit" };
                    let switched_lbl = if next_prov.eq_ignore_ascii_case(&cur_p) {
                        format!("Auto-switched model on {nl} from {} to {} after {cause} ({why}).", if cur_m.is_empty() { "previous model" } else { cur_m.as_str() }, s(&sw["model"]))
                    } else {
                        format!("Auto-switched provider from {cur_lbl} to {nl} ({}) after {cause} ({why}). Re-sign in or switch back anytime in Settings → AI & Harnesses.", s(&sw["model"]))
                    };
                    self.db.run("update tasks set progress=?, needs_is_error=0, needs_kind='', updated=? where id=? and status not in ('done','dropped')", args!(format!("[failover] Switched to {nl} ({}) after {cause}", s(&sw["model"])), now(), task));
                    self.log(agent, task, 0, "hive", &switched_lbl);
                    return true;
                }
            }
        }
        let is_transient = is_quota || ["502", "503", "504", "timed out", "connection reset", "unexpected eof", "stream disconnected", "overloaded", "temporarily unavailable"].iter().any(|k| low_err.contains(k));
        if (is_goal || is_sub) && is_transient {
            let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
            let max_n = if is_goal { 8 } else { 4 };
            if n <= max_n {
                let wait_secs = if is_goal { Self::backoff_retry_secs(n) } else { match n { 0 | 1 => 60, 2 => 180, 3 => 600, _ => 900 } };
                let (mins, resume_at) = (wait_secs.div_ceil(60), now() + (wait_secs as i64) * 1000);
                if !is_quota && n >= 2 { self.db.run("update agents set thread=NULL where id=?", args!(agent)); }
                let err_flag = i64::from(is_goal);
                self.db.run("update tasks set status='queued', needs_is_error=?, needs_kind='', resume_at=?, why=?, need=?, progress=?, updated=? where id=? and status not in ('done','dropped')",
                    args!(err_flag, resume_at, why, format!("Auto-resuming in {mins}m — switch provider/model anytime to retry immediately"), format!("[queued] Auto-retrying in {mins}m"), now(), task));
                self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                self.demote_assigned_target_tasks(task, now());
                let mode_lbl = if is_goal { "Goal mode" } else { "Subagent auto-recovery" };
                self.log(agent, task, 0, "hive", &format!("Provider error ({why}). {mode_lbl} retrying in {mins}m (attempt {n}/{max_n})."));
                self.schedule_quota_resume(task, wait_secs);
                return true;
            }
        }
        false
    }
}
