//! Spin circuit breaker, Mac wake restoration, and closed-loop vitals remediation.

use super::alerts::record_spin_attempt;
use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path, process::{Command, Stdio}, sync::Arc};

impl Hive {
    /// Restores unstarted (`agent_id=0`) tasks that were auto-failed-over from Mac to VM once Mac is awake & eligible again.
    pub(crate) fn restore_mac_tasks_on_wake(self: &Arc<Self>) -> Vec<i64> {
        let rows = self.db.all(
            "select t.id, r.context from tasks t join requests r on r.id=t.request_id \
             where t.status in ('waiting_on','queued','open') and coalesce(t.agent_id,0)=0 \
               and coalesce(t.mode,'worker')!='checklist' and instr(coalesce(r.context,''), 'failover_from')>0 order by t.id",
            &[],
        );
        if rows.is_empty() || self.mac_compute_eligible().is_err() { return Vec::new(); }
        let mut restored = Vec::new();
        for r in rows {
            let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(Value::Null);
            if s(&ctx["failover_from"]).eq_ignore_ascii_case("mac") && s(&ctx["execution_target"]).eq_ignore_ascii_case("vm") {
                let tid = r["id"].as_i64().unwrap_or(0);
                if tid > 0 && self.handoff_task_node(tid, "mac", "Mac is awake — restored unstarted task to Mac").is_ok() {
                    restored.push(tid);
                }
            }
        }
        restored
    }

    pub fn is_spin_breaker_tripped(&self, task_id: i64) -> Option<String> {
        if task_id <= 0 { return None; }
        self.vitals.lock().unwrap().tripped_spins.get(&task_id).cloned()
    }

    fn spin_breaker_limit(&self, task_id: i64) -> usize {
        let is_lead = self.db.get(
            "select 1 from projects p join tasks t on t.id=?1 where p.lead_task_id=t.id or (coalesce(p.lead_agent_id,0)>0 and p.lead_agent_id=coalesce(t.agent_id,0)) limit 1",
            args!(task_id),
        ).is_some() || self.session_subagent_pool_counts(task_id).total_running() > 0;
        if is_lead { 24 } else { 12 }
    }

    pub fn check_spin_breaker(&self, task_id: i64) -> Result<(), String> {
        if task_id <= 0 { return Ok(()); }
        let limit = self.spin_breaker_limit(task_id);
        let (mut g, ts) = (self.vitals.lock().unwrap(), now());
        if let Some(r) = g.tripped_spins.get(&task_id) { return Err(r.clone()); }
        if g.spin_history.len() > 256 { g.spin_history.retain(|_, q| q.back().is_some_and(|&t| ts - t <= 600_000)); }
        if record_spin_attempt(g.spin_history.entry(task_id).or_default(), ts, 600_000, limit) {
            let r = "Paused automatically: too many rapid automated turns within 10 minutes.".to_string();
            g.tripped_spins.insert(task_id, r.clone());
            return Err(r);
        }
        Ok(())
    }

    pub fn reset_spin_breaker(&self, task_id: i64) {
        let mut g = self.vitals.lock().unwrap();
        g.spin_history.remove(&task_id);
        g.tripped_spins.remove(&task_id);
    }

    pub fn trip_spin_breaker(self: &Arc<Self>, agent: i64, task_id: i64, reason: &str) {
        let (ts, why) = (now(), if reason.trim().is_empty() { "Paused automatically: too many rapid automated turns within 10 minutes." } else { reason.trim() });
        if task_id > 0 {
            self.vitals.lock().unwrap().tripped_spins.insert(task_id, why.into());
            self.db.run("update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need='Inspect spin loop or reply to reset circuit breaker.', progress=?, updated=? where id=? and status not in ('done','dropped')", args!(why, format!("Paused by spin breaker: {}", short(why, 120)), ts, task_id));
        }
        if agent > 0 {
            self.bump_runner_epoch(agent);
            self.kill_running(agent);
            self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent));
        }
        if task_id > 0 && self.is_subagent_task(agent, task_id) {
            self.demote_assigned_target_tasks(task_id, ts);
            let need = "Inspect spin loop, reconfigure, or drop subagent.";
            if self.assignments.try_lock().is_ok() {
                self.notify_parent_subagent_paused(task_id, "error", why, need);
            } else {
                let (me, why_s) = (self.clone(), why.to_string());
                std::thread::spawn(move || me.notify_parent_subagent_paused(task_id, "error", &why_s, need));
            }
        }
        self.log(agent, task_id, 0, "hive", &format!("Spin breaker tripped: {why}"));
        self.bump();
    }

    pub fn maybe_run_closed_loop_remediation(self: &Arc<Self>) {
        let (snap, ts) = (self.vitals_snapshot(false), now());
        if snap["subagent_parity"]["drift_agents"].as_i64().unwrap_or(0) > 0 {
            self.reconcile_statuses();
            self.demote_stale_working_tasks();
            self.log(0, 0, 0, "hive", "Vitals auto-remediation reconciled subagent parity drift.");
        }
        if self.is_stub() { return; }
        let (wal, fl, fg, du, ah) = (snap["db"]["wal_mb"].as_f64().unwrap_or(0.0), snap["db"]["freelist_mb"].as_f64().unwrap_or(0.0), snap["vm"]["disk"]["free_gb"].as_f64(), snap["vm"]["disk"]["used_pct"].as_f64(), snap["vm"]["agy_home_count"].as_u64().unwrap_or(0));
        let (dp, dc, dh) = {
            let mut g = self.vitals.lock().unwrap();
            let p = (wal >= 40.0 || fl >= 80.0) && ts - g.last_db_prune_at >= 300_000;
            if p { g.last_db_prune_at = ts; }
            let c = (fg.is_some_and(|v| v < 22.0) || du.is_some_and(|u| u >= 78.0) || ah >= 10) && ts - g.last_state_clean_at >= 300_000;
            if c { g.last_state_clean_at = ts; }
            let h = (fg.is_some_and(|v| v < 22.0) || du.is_some_and(|u| u >= 78.0)) && Path::new("/usr/local/sbin/hive-disk-hygiene.sh").exists() && ts - g.last_disk_hygiene_at >= 600_000;
            if h { g.last_disk_hygiene_at = ts; }
            (p, c, h)
        };
        if dp { let (c, l) = self.db.prune_ephemeral(); self.log(0, 0, 0, "hive", &format!("Vitals auto-remediation pruned DB (calls={c}, logs={l}).")); }
        if dc { let n = self.cleanup_ephemeral_state_dir(); if n > 0 { self.log(0, 0, 0, "hive", &format!("Vitals auto-remediation cleaned {n} stale state entries.")); } }
        if dh { std::thread::spawn(|| { let _ = Command::new("/usr/local/sbin/hive-disk-hygiene.sh").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status(); }); }
        let crits: Vec<(String, String, String, String)> = snap["alerts"].as_array().into_iter().flatten().filter(|a| a["severity"] == "crit").map(|a| (s(&a["id"]), s(&a["scope"]), s(&a["summary"]), s(&a["action"]))).filter(|(id, _, _, _)| !id.is_empty()).collect();
        let active: HashSet<String> = crits.iter().map(|(id, _, _, _)| id.clone()).collect();
        let ready: Vec<_> = {
            let mut g = self.vitals.lock().unwrap();
            g.crit_since.retain(|k, _| active.contains(k));
            crits.into_iter().filter(|(id, _, _, _)| {
                let since = *g.crit_since.entry(id.clone()).or_insert(ts);
                ts - since >= 120_000 && g.last_remediation_at.get(id).copied().unwrap_or(0) <= ts - 6 * 3_600_000
            }).collect()
        };
        for (id, scope, summary, action) in ready {
            let (title, pfx) = (format!("Auto-remediate: {}", short(&summary, 64)), format!("Auto-remediate: {}%", summary.split([':', '(']).next().unwrap_or(&summary).trim()));
            if self.db.get("select 1 from tasks where status not in ('done','dropped') and (title=? or title like ?) limit 1", args!(title.clone(), pfx)).is_some() || !self.bg_budget_ok("vitals-remediation", 3) { continue; }
            self.vitals.lock().unwrap().last_remediation_at.insert(id.clone(), ts);
            let prompt = format!("Autonomous System Vitals remediation for persistent critical alert `{id}` (scope `{scope}`).\nAlert: {summary}\nAction: {action}\nCall `inspect(kind=\"vitals\")`, diagnose root cause, apply safe reversible remediation, verify recovery, and report evidence.");
            if let Ok(st) = self.start_direct_session(&json!({"title": title, "project": "hive", "node": "vitals", "prompt": prompt})) {
                self.log(0, st["id"].as_i64().unwrap_or(0), 0, "vitals-remediation", &format!("Dispatched remediation for {id}: {summary}"));
                break;
            }
        }
    }
}
