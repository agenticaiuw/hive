use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::sync::Arc;

impl Hive {
    pub(crate) fn has_active_task_subagent(&self, task_id: i64, ts: i64) -> bool {
        let parent_aid = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(task_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
        let parent_live = parent_aid <= 0 || self.is_agent_running(parent_aid) || self.db.get("select status from agents where id=?", args!(parent_aid)).is_some_and(|r| s(&r["status"]) == "working");
        let mut subs: Vec<(Vec<String>, String, String, i64)> = Vec::new();
        for r in self.db.all("select at, text from log where task_id=? and who='subagent' order by id desc limit 128", args!(task_id)).into_iter().rev() {
            let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            let (id, cid, at, np) = (s(&v["id"]), s(&v["call_id"]), r["at"].as_i64().unwrap_or(0), s(&v["prompt"]).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(64).collect::<String>());
            let st = { let raw = s(&v["status"]); if raw.is_empty() { "working".into() } else { raw.to_ascii_lowercase() } };
            if let Some((ks, p, cur_st, cur_at)) = subs.iter_mut().find(|(ks, p, _, _)| (!id.is_empty() && ks.contains(&id)) || (!cid.is_empty() && ks.contains(&cid)) || (np.len() >= 16 && *p == np)) {
                for k in [id, cid] { if !k.is_empty() && !ks.contains(&k) { ks.push(k); } }
                if np.len() > p.len() { *p = np; }
                *cur_st = st; *cur_at = (*cur_at).max(at);
            } else { subs.push(([id, cid].into_iter().filter(|k| !k.is_empty()).collect(), np, st, at)); }
        }
        subs.into_iter().any(|(ks, _, st, at)| {
            if !matches!(st.as_str(), "working" | "running" | "in_progress") || at <= 0 || ts.saturating_sub(at) >= 120_000 { return false; }
            if let Some(child_tid) = ks.iter().find_map(|k| k.strip_prefix("task-").or_else(|| k.strip_prefix("task:")).and_then(|n| n.parse::<i64>().ok())) {
                return self.db.get("select 1 from tasks t left join agents a on a.id=t.agent_id where t.id=? and t.status='working' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working')", args!(child_tid)).is_some();
            }
            parent_live
        })
    }

    pub(crate) fn demote_working_row_to_open(&self, r: &Value, ts: i64) {
        let (tid, at, started, old_act, ph, last_log, work_logs) = (r["id"].as_i64().unwrap_or(0), r["at"].as_i64().unwrap_or(0), r["started_at"].as_i64().unwrap_or(0), r["active_ms"].as_i64().unwrap_or(0).max(0), r["phase_changed_at"].as_i64().unwrap_or(0), r["last_log_at"].as_i64().unwrap_or(0), r["work_logs"].as_i64().unwrap_or(0));
        if tid <= 0 { return; }
        let (last_act, base_ph) = (last_log.max(ph).max(started).max(at), if ph > 0 { ph } else if started > 0 { started } else { at });
        let delta = if work_logs > 0 && last_log > base_ph { (last_log - base_ph).min(ts - base_ph).max(0) } else { 0 };
        let keep_ext = s(&r["mode"]) == "external" && old_act == 0 && delta > 0 && delta < 5_000;
        let next_act = if keep_ext { 0 } else { old_act + delta };
        self.db.run("update tasks set status='open', started_at=?, active_ms=?, phase_changed_at=?, updated=? where id=? and status='working'", args!(if next_act > 0 || keep_ext { started } else { 0 }, next_act, ts, if last_act > 0 { last_act } else { ts }, tid));
    }

    pub(crate) fn demote_excess_working_checklists(&self, aid: i64, exclude: &std::collections::HashSet<i64>, ts: i64) -> Vec<i64> {
        let cap = self.checklist_working_cap(aid);
        let (rows, mut out) = (self.agent_checklist_rows(aid, 0, false), Vec::new());
        let mut working_cnt = rows.len();
        for pass in 0..2 {
            for r in &rows {
                if working_cnt <= cap { break; }
                let stid = r["id"].as_i64().unwrap_or(0);
                if stid <= 0 || out.contains(&stid) || (pass == 0 && exclude.contains(&stid)) || self.has_active_checklist_subagent(stid, ts) { continue; }
                self.demote_working_row_to_open(r, ts);
                out.push(stid);
                working_cnt -= 1;
            }
        }
        out
    }

    pub(crate) fn demote_stale_working_tasks(&self) {
        const STALE_MS: i64 = 120_000;
        const LIVE_WIN_MS: i64 = 60_000;
        const LIVE_GAP_MS: i64 = 60_000;
        const LIVE_OLD_MS: i64 = 90_000;
        let (ts, mut demoted, live) = (now(), false, self.running.lock().unwrap().keys().copied().collect::<std::collections::HashSet<i64>>());
        let mut by_agent: std::collections::HashMap<i64, Vec<(bool, i64, i64, Value)>> = std::collections::HashMap::new();
        for r in self.db.all("select t.id, t.agent_id, coalesce(t.mode,'worker') as mode, coalesce(t.at,0) as at, coalesce(t.started_at,0) as started_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.phase_changed_at,0) as phase_changed_at, coalesce(a.status,'') as a_status, coalesce(a.kind,'') as a_kind, coalesce(a.role,'') as a_role, coalesce(a.task_id,0) as a_task_id, coalesce((select max(at) from log where task_id=t.id and who not in ('context','cite','hive-nudge')), 0) as last_log_at, coalesce((select max(at) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge','model input','session input','subagent')), 0) as work_log_at, coalesce((select count(*) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge','model input','session input')), 0) as work_logs from tasks t join agents a on a.id=t.agent_id where t.status='working' and not (coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='') and coalesce(t.assignee,'agent')!='owner'", &[]) {
            let (tid, aid, mode, a_st, a_tid) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), s(&r["mode"]), s(&r["a_status"]), r["a_task_id"].as_i64().unwrap_or(0));
            if tid <= 0 || aid <= 0 { continue; }
            let work_at = r["work_log_at"].as_i64().unwrap_or(0);
            let last_act = r["last_log_at"].as_i64().unwrap_or(0).max(r["phase_changed_at"].as_i64().unwrap_or(0)).max(r["started_at"].as_i64().unwrap_or(0)).max(r["at"].as_i64().unwrap_or(0));
            if s(&r["a_kind"]) == "claude" || s(&r["a_role"]) == "external" {
                let drop_it = (mode == "checklist" && a_st != "working" && !self.is_external_recently_active(aid, STALE_MS)) || (a_tid > 0 && tid != a_tid && last_act > 0 && ts.saturating_sub(last_act) >= STALE_MS);
                if drop_it && !self.has_active_checklist_subagent(tid, ts) { self.demote_working_row_to_open(&r, ts); demoted = true; continue; }
                let is_ext_head = a_tid > 0 && tid == a_tid && mode != "checklist";
                by_agent.entry(aid).or_default().push((is_ext_head, work_at, last_act, r));
            } else if mode == "checklist" {
                if a_st != "working" && !live.contains(&aid) {
                    if !self.has_active_checklist_subagent(tid, ts) { self.demote_working_row_to_open(&r, ts); demoted = true; }
                } else {
                    by_agent.entry(aid).or_default().push((false, work_at, last_act, r));
                }
            }
        }
        for (aid, mut items) in by_agent {
            let cap = self.checklist_working_cap(aid);
            let root_act = self.db.get("select coalesce((select max(at) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge','model input','session input')), 0) as la from tasks t join agents a on a.task_id=t.id where a.id=? and t.status='working' and coalesce(t.mode,'worker')!='checklist'", args!(aid)).and_then(|r| r["la"].as_i64()).unwrap_or(0);
            let max_live = items.iter().map(|(_, wla, _, _)| *wla).max().unwrap_or(0).max(root_act);
            let has_live_now = max_live > 0 && ts.saturating_sub(max_live) <= LIVE_WIN_MS;
            let max_act = items.iter().map(|(_, _, la, _)| *la).max().unwrap_or(0).max(root_act);
            items.sort_by_key(|(_, wla, la, r)| (*wla, *la, r["id"].as_i64().unwrap_or(0)));
            let mut rem = items.iter().filter(|(is_head, _, _, r)| !*is_head && !self.has_active_task_subagent(r["id"].as_i64().unwrap_or(0), ts)).count();
            for (is_ext_head, wla, la, r) in items {
                let tid = r["id"].as_i64().unwrap_or(0);
                if self.has_active_checklist_subagent(tid, ts) { continue; }
                let excess_now = !is_ext_head && rem > cap;
                let stale_vs_live = has_live_now
                    && wla < max_live
                    && (wla == 0 || max_live.saturating_sub(wla) >= LIVE_GAP_MS || ts.saturating_sub(wla) >= LIVE_OLD_MS);
                let stale_classic = !is_ext_head && la > 0 && ts.saturating_sub(la) >= STALE_MS && max_act > la;
                if excess_now || stale_vs_live || stale_classic {
                    self.demote_working_row_to_open(&r, ts);
                    if !is_ext_head { rem = rem.saturating_sub(1); }
                    demoted = true;
                }
            }
        }
        if demoted { self.bump(); }
    }

    pub(crate) fn is_retired_project_agent(&self, aid: i64, project: &str, is_subagent: bool) -> bool {
        if aid <= 0 || is_subagent { return false; }
        if self.db.get("select coalesce(role,'') as role from agents where id=?", args!(aid))
            .is_some_and(|r| s(&r["role"]) == "subagent")
        {
            return false;
        }
        let proj = if !project.trim().is_empty() {
            project.trim().to_string()
        } else {
            self.db.get("select coalesce(project,'') as p from tasks where agent_id=? and trim(coalesce(project,''))!='' order by id desc limit 1", args!(aid))
                .map(|r| s(&r["p"])).unwrap_or_default()
        };
        let canon = crate::hive::project_lead::canonical_project_slug(self, &proj);
        if !crate::hive::project_lead::is_named_project(&canon) { return false; }
        self.db.get(
            "select coalesce(lead_agent_id,0) as laid from projects where lower(slug)=lower(?) and coalesce(status,'active')!='archived'",
            args!(&canon),
        ).and_then(|r| r["laid"].as_i64()).is_some_and(|lead_aid| lead_aid > 0 && lead_aid != aid)
    }

    /// Never silently fail over Mac sessions to Cloud VM on vitals degradation without explicit owner action
    /// (clean Mac storage first instead). Only restores previously failed-over unstarted tasks when Mac recovers.
    pub(crate) fn check_mac_vitals_failover(self: &Arc<Self>) -> Vec<i64> {
        #[cfg(not(test))]
        {
            let mut g = self.sent_ids.lock().unwrap();
            if g.get("mac_vitals_failover").is_some_and(|(at, _)| at.elapsed() < std::time::Duration::from_secs(20)) { return Vec::new(); }
            g.insert("mac_vitals_failover".into(), (std::time::Instant::now(), Value::Null));
        }
        if self.mac_failover_reason().is_none() { let _ = self.restore_mac_tasks_on_wake(); }
        Vec::new()
    }
}
