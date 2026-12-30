//! Task timing estimate calibration and active vs human-wait time decomposition.
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const DAY_MS: i64 = 86_400_000;
const TIMING_WHO_SQL: &str = "('needs you','owner','agent','done','progress','tool-item','command','hive','handoff')";

/// Decomposed task duration separating true agent active time from human/dependency wait time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaskDuration {
    pub started_at: i64,
    pub ended_at: i64,
    pub wall_ms: i64,
    pub human_wait_ms: i64,
    pub active_ms: i64,
    pub in_human_wait: bool,
}

impl TaskDuration {
    pub fn wall_secs(self) -> i64 { self.wall_ms / 1000 }
    pub fn active_secs(self) -> i64 { self.active_ms / 1000 }
    pub fn human_wait_secs(self) -> i64 { self.human_wait_ms / 1000 }
    pub fn wall_mins(self) -> f64 { rnd(self.wall_ms as f64 / 60_000.0, 100.0) }
    pub fn active_mins(self) -> f64 { rnd(self.active_ms as f64 / 60_000.0, 100.0) }
    pub fn human_wait_mins(self) -> f64 { rnd(self.human_wait_ms as f64 / 60_000.0, 100.0) }
}

fn rnd(v: f64, k: f64) -> f64 { (v * k).round() / k }
fn median(vals: &[f64]) -> f64 { if vals.is_empty() { return 1.0; } let mut v = vals.to_vec(); v.sort_by(|a, b| a.total_cmp(b)); let m = v.len() / 2; if v.len().is_multiple_of(2) { (v[m - 1] + v[m]) / 2.0 } else { v[m] } }

pub fn is_wait_progress_text(text: &str) -> bool {
    let low = text.trim().to_ascii_lowercase();
    low.starts_with("[blocked]") || low.starts_with("[needs]") || low.starts_with("waiting on ") || low.starts_with("waiting for approval") || low.starts_with("waiting for owner")
}
fn is_pause_hive(text: &str) -> bool { text.trim().eq_ignore_ascii_case("Paused by owner.") }
fn is_resume_hive(text: &str) -> bool {
    let low = text.trim().to_ascii_lowercase();
    low == "resumed by owner." || low.contains("unblocked") || low.starts_with("switched to ") || low.starts_with("scheduled time arrived")
}

/// Returns true when active work time exceeds 2x the estimate and meets the minimum active threshold.
pub fn is_overrun(estimated_mins: i64, active_mins: f64, min_active_mins: f64) -> bool {
    estimated_mins > 0 && active_mins >= min_active_mins && active_mins > (estimated_mins as f64) * 2.0
}

/// Computes active milliseconds inside `[a, b]` after subtracting overlap with human-wait intervals.
pub fn active_span_between(a: i64, b: i64, waits: &[(i64, i64)]) -> i64 {
    if b <= a { return 0; }
    let mut overlap = 0i64;
    for &(ws, we) in waits {
        let (lo, hi) = (a.max(ws), b.min(we));
        if hi > lo { overlap += hi - lo; }
    }
    (b - a - overlap).max(0)
}

/// Decomposes wall clock duration into `(TaskDuration, human_wait_intervals)` from chronological `(at, who, text)` logs.
pub fn compute_duration_and_waits(status: &str, started_at: i64, completed_at: i64, updated: i64, now_ms: i64, logs: &[(i64, String, String)]) -> (TaskDuration, Vec<(i64, i64)>) {
    if started_at <= 0 { return (TaskDuration::default(), Vec::new()); }
    let end_ms = if completed_at > started_at { completed_at } else if status == "done" { updated.max(started_at) } else { now_ms.max(started_at) };
    let wall_ms = (end_ms - started_at).max(0);
    if wall_ms == 0 {
        return (TaskDuration { started_at, ended_at: end_ms, wall_ms: 0, human_wait_ms: 0, active_ms: 0, in_human_wait: matches!(status, "needs" | "waiting_on") }, Vec::new());
    }
    let (mut wait_start, mut waits, mut last_active_at, mut had_log) = (None::<i64>, Vec::<(i64, i64)>::new(), started_at, false);
    for (raw_at, who, text) in logs {
        if *raw_at > end_ms { continue; }
        let t = (*raw_at).max(started_at);
        had_log = true;
        let w = who.as_str();
        let enters_wait = w == "needs you" || (w == "hive" && is_pause_hive(text)) || (w == "progress" && is_wait_progress_text(text));
        if enters_wait {
            if wait_start.is_none() { wait_start = Some(t); }
            continue;
        }
        let resumes_work = matches!(w, "owner" | "agent" | "done" | "progress" | "tool-item" | "command" | "handoff") || (w == "hive" && is_resume_hive(text));
        if resumes_work {
            if let Some(ws) = wait_start.take() {
                if t > ws { waits.push((ws, t)); }
            }
            if t > last_active_at { last_active_at = t; }
        }
    }
    let mut in_human_wait = matches!(status, "needs" | "waiting_on");
    if let Some(ws) = wait_start {
        let close_at = if status == "working" && updated > ws && updated < end_ms { updated } else { if status != "done" { in_human_wait = true; } end_ms };
        if close_at > ws { waits.push((ws, close_at)); }
    } else if matches!(status, "needs" | "waiting_on") {
        let tail_start = if updated >= started_at && updated <= end_ms { updated.max(last_active_at) } else if had_log { last_active_at } else { started_at };
        if end_ms > tail_start { waits.push((tail_start, end_ms)); }
    }
    let human_wait_ms: i64 = waits.iter().map(|(a, b)| (b - a).max(0)).sum::<i64>().clamp(0, wall_ms);
    let active_ms = (wall_ms - human_wait_ms).max(0);
    (TaskDuration { started_at, ended_at: end_ms, wall_ms, human_wait_ms, active_ms, in_human_wait }, waits)
}

fn fetch_timing_logs_for_tasks(hive: &Hive, targets: &[(i64, &str)]) -> HashMap<i64, Vec<(i64, String, String)>> {
    let (mut need_full, mut check_wait) = (HashSet::new(), Vec::new());
    for &(tid, st) in targets {
        if tid > 0 { if matches!(st, "needs" | "waiting_on") { need_full.insert(tid); } else { check_wait.push(tid); } }
    }
    check_wait.sort_unstable(); check_wait.dedup();
    for chunk in check_wait.chunks(200) {
        let in_list = chunk.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let sql = format!("select task_id, who, case when who in ('hive','progress') then substr(coalesce(text,''),1,120) else '' end as text from log where task_id in ({in_list}) and who in ('needs you','hive','progress')");
        for r in hive.db.all(&sql, &[]) {
            let (tid, who) = (r["task_id"].as_i64().unwrap_or(0), s(&r["who"]));
            if tid > 0 && !need_full.contains(&tid) && (who == "needs you" || (who == "hive" && is_pause_hive(&s(&r["text"]))) || (who == "progress" && is_wait_progress_text(&s(&r["text"])))) { need_full.insert(tid); }
        }
    }
    let mut full_ids: Vec<i64> = need_full.into_iter().collect();
    full_ids.sort_unstable();
    let mut raw: HashMap<i64, Vec<(i64, i64, String, String)>> = HashMap::new();
    for chunk in full_ids.chunks(200) {
        let in_list = chunk.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let sql = format!("select task_id, id, at, who, case when who in ('hive','progress') then substr(coalesce(text,''),1,120) else '' end as text from log where task_id in ({in_list}) and who in {TIMING_WHO_SQL}");
        for r in hive.db.all(&sql, &[]) {
            let tid = r["task_id"].as_i64().unwrap_or(0);
            if tid > 0 { raw.entry(tid).or_default().push((r["at"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0), s(&r["who"]), s(&r["text"]))); }
        }
    }
    raw.into_iter().map(|(tid, mut rows)| { rows.sort_unstable_by_key(|(at, id, _, _)| (*at, *id)); (tid, rows.into_iter().map(|(at, _, w, t)| (at, w, t)).collect()) }).collect()
}

/// Batch-computes `(TaskDuration, human_wait_intervals)` for a slice of task rows without N+1 queries.
pub fn task_durations_with_waits_batch(hive: &Hive, tasks: &[Value], now_ms: i64) -> HashMap<i64, (TaskDuration, Vec<(i64, i64)>)> {
    let targets: Vec<(i64, String)> = tasks.iter().filter(|r| r["started_at"].as_i64().unwrap_or(0) > 0).filter_map(|r| r["id"].as_i64().map(|id| (id, s(&r["status"])))).collect();
    let refs: Vec<(i64, &str)> = targets.iter().map(|(id, st)| (*id, st.as_str())).collect();
    let logs = fetch_timing_logs_for_tasks(hive, &refs);
    let mut out = HashMap::with_capacity(tasks.len());
    for r in tasks {
        let tid = r["id"].as_i64().unwrap_or(0);
        if tid <= 0 { continue; }
        let res = compute_duration_and_waits(&s(&r["status"]), r["started_at"].as_i64().unwrap_or(0), r["completed_at"].as_i64().unwrap_or(0), r["updated"].as_i64().unwrap_or(0), now_ms, logs.get(&tid).map(Vec::as_slice).unwrap_or(&[]));
        out.insert(tid, res);
    }
    out
}

/// Batch-computes decomposed `TaskDuration` for a slice of task rows.
pub fn task_durations_batch(hive: &Hive, tasks: &[Value], now_ms: i64) -> HashMap<i64, TaskDuration> {
    task_durations_with_waits_batch(hive, tasks, now_ms).into_iter().map(|(k, (d, _))| (k, d)).collect()
}

/// Computes decomposed `TaskDuration` for a single task row.
pub fn task_duration(hive: &Hive, task: &Value, now_ms: i64) -> TaskDuration {
    let (tid, s0) = (task["id"].as_i64().unwrap_or(0), task["started_at"].as_i64().unwrap_or(0));
    if tid <= 0 || s0 <= 0 { return TaskDuration::default(); }
    let st = s(&task["status"]);
    let logs = fetch_timing_logs_for_tasks(hive, &[(tid, st.as_str())]);
    compute_duration_and_waits(&st, s0, task["completed_at"].as_i64().unwrap_or(0), task["updated"].as_i64().unwrap_or(0), now_ms, logs.get(&tid).map(Vec::as_slice).unwrap_or(&[])).0
}

fn recent_done_rows(hive: &Hive, estimated_only: bool) -> Vec<Value> {
    let est_cond = if estimated_only { "and coalesce(estimated_mins,0)>0 " } else { "" };
    hive.db.all(
        &format!("select id,coalesce(project,'') as project,coalesce(status,'done') as status,coalesce(estimated_mins,0) as estimated_mins,coalesce(started_at,0) as started_at,coalesce(completed_at,0) as completed_at,coalesce(updated,0) as updated from tasks where status='done' and coalesce(quote,'')!='Imported session' {est_cond}and coalesce(started_at,0)>0 and coalesce(completed_at,0)>coalesce(started_at,0) and coalesce(completed_at,0)>=? order by completed_at desc limit 1000"),
        args!(now().saturating_sub(30 * DAY_MS)),
    )
}
fn recent_ratios(hive: &Hive, project: &str) -> Vec<f64> {
    let (proj, rows, ts) = (project.trim(), recent_done_rows(hive, true), now());
    let durs = task_durations_batch(hive, &rows, ts);
    let (mut all_r, mut proj_r) = (Vec::new(), Vec::new());
    for r in &rows {
        let (tid, e) = (r["id"].as_i64().unwrap_or(0), r["estimated_mins"].as_i64().unwrap_or(0) as f64);
        let a = durs.get(&tid).map(|d| d.active_ms as f64 / 60_000.0).unwrap_or(0.0);
        if e > 0.0 && a > 0.0 { all_r.push(a / e); if !proj.is_empty() && s(&r["project"]).trim().eq_ignore_ascii_case(proj) { proj_r.push(a / e); } }
    }
    if proj_r.len() >= 3 { proj_r } else { all_r }
}
fn hint_for(n: usize, med: f64) -> String { if n < 3 { String::new() } else if med >= 1.15 { format!("Recent tasks averaged {med:.2}x estimated duration — scale estimates up accordingly.") } else if med <= 0.85 { format!("Recent tasks averaged {med:.2}x estimated duration — tighten estimates accordingly.") } else { format!("Recent tasks averaged {med:.2}x estimated duration — current estimation pace is well calibrated.") } }

/// Returns the project's recent 30-day median active completed task duration (clamped 3..=120 mins),
/// excluding human-wait time, falling back to the global 30-day median or 10 mins.
pub fn default_estimate_mins(hive: &Hive, project: &str) -> i64 {
    let (proj, rows, ts) = (project.trim(), recent_done_rows(hive, false), now());
    let durs = task_durations_batch(hive, &rows, ts);
    let (mut all_d, mut proj_d) = (Vec::new(), Vec::new());
    for r in &rows {
        let tid = r["id"].as_i64().unwrap_or(0);
        let mins = durs.get(&tid).map(|d| d.active_ms as f64 / 60_000.0).unwrap_or(0.0);
        if mins > 0.0 {
            all_d.push(mins);
            if !proj.is_empty() && s(&r["project"]).trim().eq_ignore_ascii_case(proj) { proj_d.push(mins); }
        }
    }
    let pick = if !proj_d.is_empty() { &proj_d } else { &all_d };
    if pick.is_empty() { 10 } else { (median(pick).round() as i64).clamp(3, 120) }
}
/// Applies project (or global fallback) median ratio when >= 3 samples exist, clamped to [0.5x, 3.0x] and >= 1 min.
pub fn calibrate_estimate_mins(hive: &Hive, project: &str, raw_est_mins: i64) -> i64 { if raw_est_mins <= 0 { return 0; } let r = recent_ratios(hive, project); if r.len() < 3 { raw_est_mins } else { ((raw_est_mins as f64) * median(&r).clamp(0.5, 3.0)).round().max(1.0) as i64 } }
/// Returns a calibration guidance hint when >= 3 completed estimated samples exist for this project or globally.
pub fn calibration_hint(hive: &Hive, project: &str) -> Option<String> { let r = recent_ratios(hive, project); let h = hint_for(r.len(), rnd(median(&r).clamp(0.25, 4.0), 100.0)); (!h.is_empty()).then_some(h) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    use serde_json::json;
    fn test_hive() -> std::sync::Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), "http://127.0.0.1:8790".into()) }
    fn add(h: &Hive, (p, t, st, who): (&str, &str, &str, &str), (est, s0, d0): (i64, i64, i64), (dep, dj, fu): (i64, &str, i64)) -> i64 { h.db.run("insert into tasks(project,title,status,assignee,estimated_mins,started_at,completed_at,at,updated,depends_on,depends_on_json,follows_up_id) values(?,?,?,?,?,?,?,?,?,?,?,?)", args!(p, t, st, who, est, s0, d0, s0, d0.max(s0).max(now()), dep, dj, fu)) }
    #[test]
    fn calibration_ratios_and_hints_scale_estimates() {
        let (hive, t0, m) = (test_hive(), now() - 3 * DAY_MS, 60_000i64);
        add(&hive, ("demo-api", "Spec endpoint", "done", "agent"), (20, t0, t0 + 30 * m), (0, "", 0)); add(&hive, ("demo-api", "Add handler", "done", "agent"), (20, t0 + 40 * m, t0 + 60 * m), (0, "", 0));
        assert_eq!((calibrate_estimate_mins(&hive, "demo-api", 20), calibration_hint(&hive, "demo-api")), (20, None));
        add(&hive, ("demo-api", "Write tests", "done", "agent"), (20, t0 + 80 * m, t0 + 110 * m), (0, "", 0));
        assert!(calibration_hint(&hive, "demo-api").unwrap().contains("1.50x"));
        assert_eq!((calibrate_estimate_mins(&hive, "demo-api", 20), calibrate_estimate_mins(&hive, "other", 20), calibrate_estimate_mins(&hive, "demo-api", 0)), (30, 30, 0));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w','working',?,?)", args!(now(), now()));
        let ptid = hive.db.run("insert into tasks(project,title,status,agent_id,mode,at,updated) values('demo-api','Session','working',?,'worker',?,?)", args!(aid, now(), now()));
        let added: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Track A","quote":"Run Track A","estimated_mins":20},{"title":"Track B","quote":"Run Track B","estimated_mins":10}]}), aid, ptid).unwrap())).unwrap();
        assert_eq!((added["tasks"][0]["estimated_mins"].as_i64(), added["tasks"][0]["raw_estimated_mins"].as_i64()), (Some(30), Some(20)));
        assert!(s(&added["calibration_hint"]).contains("1.50x") && s(&added["tip"]).contains("spawn_subagent"));
        for i in 0..3 { add(&hive, ("slow-svc", &format!("Slow {i}"), "done", "agent"), (10, t0 + i * 60 * m, t0 + (i * 60 + 50) * m), (0, "", 0)); add(&hive, ("fast-svc", &format!("Fast {i}"), "done", "agent"), (20, t0 + i * 60 * m, t0 + (i * 60 + 4) * m), (0, "", 0)); }
        assert_eq!((calibrate_estimate_mins(&hive, "slow-svc", 10), calibrate_estimate_mins(&hive, "fast-svc", 10), calibrate_estimate_mins(&hive, "fast-svc", 1)), (30, 5, 1));
    }

    #[test]
    fn default_estimate_auto_fill_and_session_tasks_timing() {
        let (hive, t0, m) = (test_hive(), now() - 2 * DAY_MS, 60_000i64);
        assert_eq!(default_estimate_mins(&hive, "alpha-app"), 10);
        // Ignore imported sessions, non-done rows, and >30d old history.
        hive.db.run("insert into tasks(project,title,quote,status,started_at,completed_at,at,updated) values('alpha-app','Imp','Imported session','done',?,?,?,?)", args!(t0, t0 + 90 * m, t0, t0 + 90 * m));
        add(&hive, ("alpha-app", "Still working", "working", "agent"), (0, t0, t0 + 50 * m), (0, "", 0));
        add(&hive, ("alpha-app", "Old task", "done", "agent"), (0, t0 - 40 * DAY_MS, t0 - 40 * DAY_MS + 60 * m), (0, "", 0));
        assert_eq!(default_estimate_mins(&hive, "alpha-app"), 10);
        // Global median fallback when project has no history.
        add(&hive, ("alpha-app", "A1", "done", "agent"), (0, t0, t0 + 20 * m), (0, "", 0));
        add(&hive, ("alpha-app", "A2", "done", "agent"), (0, t0 + 30 * m, t0 + 70 * m), (0, "", 0));
        add(&hive, ("alpha-app", "A3", "done", "agent"), (0, t0 + 80 * m, t0 + 110 * m), (0, "", 0));
        assert_eq!((default_estimate_mins(&hive, "alpha-app"), default_estimate_mins(&hive, "beta-app"), default_estimate_mins(&hive, "")), (30, 30, 30));
        // Project median overrides global median (case-insensitive); clamp to 3..=120 mins.
        add(&hive, ("beta-app", "B1", "done", "agent"), (0, t0, t0 + 14 * m), (0, "", 0));
        add(&hive, ("beta-app", "B2", "done", "agent"), (0, t0 + 20 * m, t0 + 38 * m), (0, "", 0));
        assert_eq!((default_estimate_mins(&hive, "beta-app"), default_estimate_mins(&hive, "BETA-APP"), default_estimate_mins(&hive, "gamma-app")), (16, 16, 20));
        add(&hive, ("fast-svc", "F1", "done", "agent"), (0, t0, t0 + 30_000), (0, "", 0));
        add(&hive, ("huge-svc", "H1", "done", "agent"), (0, t0, t0 + 240 * m), (0, "", 0));
        assert_eq!((default_estimate_mins(&hive, "fast-svc"), default_estimate_mins(&hive, "huge-svc")), (3, 120));
        // add_tasks auto-fills omitted estimated_mins and never stores 0.
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','external','antigravity:sess-timing','working',?,?)", args!(now(), now()));
        let ptid = hive.db.run("insert into tasks(project,title,status,agent_id,mode,at,updated) values('beta-app','Session','working',?,'worker',?,?)", args!(aid, now(), now()));
        let added: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"No est task","quote":"No est task"}]}), aid, ptid).unwrap())).unwrap();
        let ck_id = added["tasks"][0]["id"].as_i64().unwrap();
        assert_eq!((added["tasks"][0]["estimated_mins"].as_i64(), added["tasks"][0].get("raw_estimated_mins")), (Some(16), None));
        assert_eq!(hive.db.get("select estimated_mins from tasks where id=?", args!(ck_id)).unwrap()["estimated_mins"].as_i64(), Some(16));
        // add_task auto-fills omitted estimated_mins (except Imported session) and honors explicit estimates.
        let auto_tid = hive.add_task(0, &json!({"title":"Auto est task","project":"beta-app","mode":"external","agent":"antigravity:sess-timing"}));
        let exp_tid = hive.add_task(0, &json!({"title":"Explicit est task","project":"beta-app","estimated_mins":25}));
        let imp_tid = hive.add_task(0, &json!({"title":"Imported","quote":"Imported session","project":"beta-app"}));
        assert_eq!(hive.db.get("select estimated_mins from tasks where id=?", args!(auto_tid)).unwrap()["estimated_mins"].as_i64(), Some(16));
        assert_eq!(hive.db.get("select estimated_mins from tasks where id=?", args!(exp_tid)).unwrap()["estimated_mins"].as_i64(), Some(25));
        assert_eq!(hive.db.get("select estimated_mins from tasks where id=?", args!(imp_tid)).unwrap()["estimated_mins"].as_i64(), Some(0));
        // ops::session_tasks returns estimated_mins, started_at, completed_at.
        let done_ts = now();
        hive.db.run("update tasks set status='done', started_at=?, completed_at=? where id=?", args!(done_ts - 5 * m, done_ts, auto_tid));
        let st_rows = crate::ops::session_tasks(&hive, "sess-timing", false);
        let row = st_rows.iter().find(|r| r["id"].as_i64() == Some(auto_tid)).expect("missing session task");
        assert_eq!((row["estimated_mins"].as_i64(), row["started_at"].as_i64(), row["completed_at"].as_i64()), (Some(16), Some(done_ts - 5 * m), Some(done_ts)));
    }

    #[test]
    fn two_phase_timing_batch_matches_wait_and_non_wait_tasks() {
        let (hive, t0, m) = (test_hive(), now() - 2 * 3_600_000, 60_000i64);
        let (t_clean, t_needs, t_hive, t_prog, t_open) = (add(&hive, ("p", "Clean", "done", "agent"), (10, t0, t0 + 20 * m), (0, "", 0)), add(&hive, ("p", "Needs", "done", "agent"), (10, t0, t0 + 30 * m), (0, "", 0)), add(&hive, ("p", "Hive", "done", "agent"), (10, t0, t0 + 25 * m), (0, "", 0)), add(&hive, ("p", "Prog", "done", "agent"), (10, t0, t0 + 20 * m), (0, "", 0)), add(&hive, ("p", "Open", "needs", "agent"), (10, t0, 0), (0, "", 0)));
        hive.db.run("update tasks set updated=? where id=?", args!(t0 + 10 * m, t_open));
        for (at, tid, who, txt) in [(t0 + m, t_clean, "tool-item", "big"), (t0 + 5 * m, t_needs, "needs you", "Approve?"), (t0 + 15 * m, t_needs, "tool-item", "ok"), (t0 + 5 * m, t_hive, "hive", "Paused by owner."), (t0 + 20 * m, t_hive, "hive", "Resumed by owner."), (t0 + 2 * m, t_prog, "progress", "[blocked] wait"), (t0 + 12 * m, t_prog, "command", "test"), (t0 + 6 * m, t_open, "tool-item", "work")] {
            hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,?,1,?,?)", args!(at, tid, who, txt));
        }
        let durs = task_durations_batch(&hive, &hive.db.all("select id,status,started_at,completed_at,updated from tasks where id in (?,?,?,?,?)", args!(t_clean, t_needs, t_hive, t_prog, t_open)), t0 + 30 * m);
        assert_eq!((durs[&t_clean].active_ms, durs[&t_clean].human_wait_ms, durs[&t_needs].active_ms, durs[&t_needs].human_wait_ms, durs[&t_hive].active_ms, durs[&t_hive].human_wait_ms, durs[&t_prog].active_ms, durs[&t_prog].human_wait_ms, durs[&t_open].active_ms, durs[&t_open].human_wait_ms, durs[&t_open].in_human_wait), (20 * m, 0, 20 * m, 10 * m, 10 * m, 15 * m, 10 * m, 10 * m, 10 * m, 20 * m, true));
    }
}
