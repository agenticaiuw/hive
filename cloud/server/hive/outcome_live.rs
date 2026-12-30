//! Live non-closing working task outcome publishing for native Hive workers and external sessions.
use crate::{
    args,
    db::{now, outcome_diff::{extract_live_outcome, prune_latest_redundant_revision}},
    hive::Hive,
    ops,
};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

/// Persist a live non-closing outcome on an active task while keeping `status='working'` (never flips to `done` or `needs`).
/// Append-only revision safe: SQLite `tasks_outcome_history` snapshots prior outcomes automatically before update.
pub(crate) fn apply_live_working_outcome(hive: &Hive, tid: i64, aid: i64, cur_st: &str, prev_started: i64, b: &Value, ts: i64) -> Result<bool, String> {
    if b["log_only"] == true || matches!(cur_st, "done" | "needs" | "dropped") { return Ok(false); }
    let Some(raw_out) = extract_live_outcome(b) else { return Ok(false); };
    let (out_html, out_diff) = (s(&b["outcome_html"]), s(&b["outcome_diff"]));
    if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
    let uploaded = hive.auto_upload_outcome_images(&raw_out, &hive.task_folder(tid));
    let exp_prog = short(ops::summary_text(&s(&b["progress"])), 240);
    let prog_hint = if !exp_prog.is_empty() { exp_prog } else if !s(&b["summary"]).trim().is_empty() { String::new() } else { short(ops::summary_text(&uploaded), 240) };
    let refresh_start = prev_started <= 0;
    hive.db.run(
        "update tasks set status=case when status in ('open','idle','queued','waiting_on') then 'working' else status end, outcome=?1, outcome_html=case when trim(?2)!='' then ?2 else outcome_html end, outcome_diff=case when trim(?3)!='' then ?3 else outcome_diff end, outcome_at=?4, progress=case when trim(?5)!='' then ?5 else progress end, started_at=case when ?6=1 then ?4 else started_at end, phase_changed_at=case when status!='working' then ?4 else phase_changed_at end, updated=?4 where id=?7 and status not in ('done','needs','dropped')",
        args!(uploaded.clone(), out_html, out_diff, ts, prog_hint, i64::from(refresh_start), tid),
    );
    prune_latest_redundant_revision(&hive.db, tid);
    if s(&b["text"]).trim() != raw_out { hive.log(aid, tid, 0, "agent", &uploaded); }
    Ok(true)
}

/// Publish a live non-closing outcome from a native Hive worker (`report_progress` or `end_tasks(status='working')`).
pub(crate) fn publish_worker_live_outcome(hive: &Hive, agent: i64, root_task: i64, target_tid: i64, a: &Value, ts: i64) -> Result<Value, String> {
    if target_tid <= 0 { return Err("Give `task` id to publish a live working outcome.".into()); }
    if extract_live_outcome(a).is_none() { return Err("Give non-empty `outcome` when publishing a live `working` task update.".into()); }
    let Some(row) = hive.db.get("select id, coalesce(agent_id,0) as agent_id, coalesce(project,'') as project, coalesce(mode,'worker') as mode, status, coalesce(started_at,0) as started_at from tasks where id=?", args!(target_tid)) else {
        return Err(format!("No such task #{target_tid}."));
    };
    let (row_aid, cur_st, prev_started) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["status"]), row["started_at"].as_i64().unwrap_or(0));
    if agent > 0 {
        let allow_root = target_tid == root_task && matches!(s(&row["mode"]).as_str(), "checklist" | "direct" | "worker");
        let is_assigned = matches!(s(&row["mode"]).as_str(), "checklist" | "direct" | "worker") && hive.is_assigned_target_task(root_task, target_tid);
        let same_proj = s(&row["mode"]) == "checklist" && hive.is_same_named_project_checklist_authorized(agent, root_task, &s(&row["project"]));
        if !is_assigned && !same_proj && (row_aid != agent || (s(&row["mode"]) != "checklist" && !allow_root)) {
            return Err(format!("Task #{target_tid} is not owned by this session."));
        }
    }
    if matches!(cur_st.as_str(), "done" | "needs" | "dropped") {
        return Err(format!("Task #{target_tid} is already `{cur_st}`; cannot publish a live working outcome."));
    }
    let owner_aid = if row_aid > 0 { row_aid } else { agent };
    apply_live_working_outcome(hive, target_tid, owner_aid, &cur_st, prev_started, a, ts)?;
    hive.bump();
    Ok(json!({"task": target_tid, "status": "working", "outcome_updated": true}))
}

pub(crate) fn handle_worker_report_progress(hive: &Hive, actor: ops::Actor, a: &Value) -> Result<String, String> {
    let (phase, summary, blocker, has_live) = (s(&a["phase"]), s(&a["summary"]), s(&a["blocker"]), extract_live_outcome(a).is_some());
    let mut msg = if !summary.trim().is_empty() || !blocker.trim().is_empty() {
        ops::report_progress(hive, actor, &phase, &summary, &blocker)?
    } else if has_live {
        String::new()
    } else {
        return Err("Give a progress summary, blocker, or live `outcome`.".into());
    };
    if has_live {
        let target_tid = a["task"].as_i64().filter(|&n| n > 0).unwrap_or(actor.task_id);
        let pub_res = publish_worker_live_outcome(hive, actor.agent_id, actor.task_id, target_tid, a, now())?;
        let note = format!("Published live outcome on task #{} (status remains working).", pub_res["task"].as_i64().unwrap_or(target_tid));
        if msg.is_empty() { msg = note; } else { msg.push('\n'); msg.push_str(&note); }
    }
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api, db::Db, hive::Engine, http::Req};

    #[test]
    fn live_non_closing_outcome_updates_persist_on_working_tasks_and_surface_immediately() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
        let (ts, tok) = (now(), "tok-5244-live");
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(api::hash(tok), "test", ts));
        let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','external','antigravity:ext-5244','working',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,updated) values('hive','Fix cache bug','Why is cache broken? Fix it.','working',?,'external',?,?,?)", args!(ext_aid, ts, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, ext_aid));

        let post = |path: String, body: Value| api::handle(&hive, Req {
            method: "POST".into(), path, query: Default::default(),
            headers: [("authorization".into(), format!("Bearer {tok}")), ("content-type".into(), "application/json".into())].into(),
            body: serde_json::to_vec(&body).unwrap(), peer: "127.0.0.1".into(),
        });
        let get = |path: String| api::handle(&hive, Req {
            method: "GET".into(), path, query: Default::default(),
            headers: [("authorization".into(), format!("Bearer {tok}"))].into(),
            body: vec![], peer: "127.0.0.1".into(),
        });

        let r_lo = post(format!("/api/tasks/{tid}/progress"), json!({"who": "agent", "outcome": "Ignored log_only", "log_only": true}));
        assert_eq!(r_lo.status, 200);
        assert_eq!(s(&hive.db.get("select coalesce(outcome,'') as o from tasks where id=?", args!(tid)).unwrap()["o"]), "");

        let v_before = hive.state_ver();
        let diag1 = "Root cause: cache key omits tenant_id, causing cross-tenant misses. Implementing the keyed fix now.";
        let r1 = post(format!("/api/tasks/{tid}/progress"), json!({"who": "agent", "outcome": diag1}));
        assert_eq!(r1.status, 200);
        assert!(hive.state_ver() > v_before, "live outcome update must call hive.bump()");
        let row1 = hive.db.get("select status, outcome, outcome_at, completed_at, why, need from tasks where id=?", args!(tid)).unwrap();
        assert_eq!((s(&row1["status"]).as_str(), s(&row1["outcome"]).as_str(), row1["completed_at"].as_i64()), ("working", diag1, Some(0)));
        assert!(row1["outcome_at"].as_i64().unwrap_or(0) >= ts && row1["why"].is_null() && row1["need"].is_null());

        let st_v: Value = serde_json::from_slice(&get("/api/state".into()).body).unwrap();
        let st_t = st_v["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(tid)).unwrap();
        assert_eq!((s(&st_t["status"]).as_str(), s(&st_t["outcome"]).as_str()), ("working", diag1));
        assert!(st_t["outcome_at"].as_i64().unwrap_or(0) >= ts);
        let out_v: Value = serde_json::from_slice(&get(format!("/api/tasks/{tid}/outcome")).body).unwrap();
        assert_eq!((s(&out_v["status"]).as_str(), s(&out_v["outcome"]).as_str()), ("working", diag1));

        let diag2 = "Benchmarks confirm 42% lower latency after patching the tenant prefix; running full integration suite.";
        let r2 = post(format!("/api/tasks/{tid}/progress"), json!({"live_answer": diag2, "progress": "Running integration tests"}));
        assert_eq!(r2.status, 200);
        let row2 = hive.db.get("select status, outcome, progress from tasks where id=?", args!(tid)).unwrap();
        assert_eq!((s(&row2["status"]).as_str(), s(&row2["outcome"]).as_str(), s(&row2["progress"]).as_str()), ("working", diag2, "Running integration tests"));
        let revs = hive.db.all("select outcome, status from task_outcome_revisions where task_id=? order by id asc", args!(tid));
        assert_eq!(revs.len(), 1);
        assert_eq!((s(&revs[0]["outcome"]).as_str(), s(&revs[0]["status"]).as_str()), (diag1, "working"));

        hive.db.run("update tasks set status='done', outcome='Shipped tenant-keyed cache fix.', completed_at=?, updated=? where id=?", args!(ts + 50, ts + 50, tid));
        assert_eq!(post(format!("/api/tasks/{tid}/progress"), json!({"outcome": "Late overwrite"})).status, 200);
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"]).as_str(), s(&hive.db.get("select outcome from tasks where id=?", args!(tid)).unwrap()["outcome"]).as_str()), ("done", "Shipped tenant-keyed cache fix."));

        let w_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Lead','working',?,?)", args!(ts, ts));
        let root = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,updated) values('hive','Root','Diagnose and fix cache bug','working',?,'direct',?,?,?)", args!(w_aid, ts, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(root, w_aid));
        let w_tid = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,updated) values('hive','Verify staging','Verify staging migration','working',?,'checklist',?,?,?)", args!(w_aid, ts, ts, ts));
        let diag3 = "Migration script verified on staging snapshot with zero lock contention.";
        let rp = hive.tool_inner("report_progress", &json!({"phase": "verifying", "summary": "Staging verified", "task": w_tid, "outcome": diag3}), w_aid, root).unwrap();
        assert!(s(&rp).contains("Published live outcome") && s(&hive.db.get("select status from tasks where id=?", args!(w_tid)).unwrap()["status"]) == "working");
        assert_eq!(s(&hive.db.get("select outcome from tasks where id=?", args!(w_tid)).unwrap()["outcome"]), diag3);
        let diag4 = "All 18 regression tests green; waiting for final CI artifact checksum before closing.";
        let ew = hive.tool_inner("end_tasks", &json!({"task": w_tid, "status": "working", "outcome": diag4}), w_aid, root).unwrap();
        assert!(s(&ew).contains("\"status\":\"working\"") && s(&ew).contains("\"outcome_updated\":true"));
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(w_tid)).unwrap()["status"]).as_str(), s(&hive.db.get("select outcome from tasks where id=?", args!(w_tid)).unwrap()["outcome"]).as_str()), ("working", diag4));
        assert!(hive.tool_inner("end_tasks", &json!({"task": w_tid, "status": "working", "outcome": "  "}), w_aid, root).is_err());
    }
}
