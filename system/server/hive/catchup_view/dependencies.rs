//! Subagent waiting-slot healing, slot draining, and task dependency unblocking.

use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

pub(crate) fn backing_target_has_unmet_deps(hive: &Hive, sub_tid: i64) -> bool {
    hive.raw_assigned_target_tasks(sub_tid).into_iter().any(|ttid| {
        hive.db.get("select status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(ttid))
            .is_some_and(|tr| s(&tr["status"]) == "waiting_on" && !hive.unresolved_deps(&hive.task_deps(&tr).into_iter().filter(|&d| d != sub_tid).collect::<Vec<_>>()).is_empty())
    })
}

fn clean_self_target_deps(hive: &Hive, sub_tid: i64, row: &Value) -> Vec<i64> {
    let (deps, targets) = (hive.task_deps(row), hive.raw_assigned_target_tasks(sub_tid));
    if deps.is_empty() || (!deps.contains(&sub_tid) && !deps.iter().any(|d| targets.contains(d))) { return deps; }
    let kept: Vec<i64> = deps.into_iter().filter(|d| *d != sub_tid && !targets.contains(d)).collect();
    let (dep, dj) = (kept.first().copied().unwrap_or(0), if kept.is_empty() { String::new() } else { json!(kept).to_string() });
    hive.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(dep, dj, sub_tid));
    kept
}

fn resolve_sub_parent_tid(hive: &Hive, sub_tid: i64, sub_aid: i64, raw_pid: i64) -> i64 {
    if raw_pid > 0 && raw_pid != sub_tid { return raw_pid; }
    if let Some(pid) = hive.owning_lead_task_for(sub_tid, sub_aid).filter(|&p| p > 0 && p != sub_tid) { return pid; }
    hive.raw_assigned_target_tasks(sub_tid).into_iter().find_map(|ttid| {
        let taid = hive.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(ttid)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
        (taid > 0).then(|| hive.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(taid)).and_then(|a| a["tid"].as_i64()).filter(|&p| p > 0 && p != sub_tid)).flatten().or_else(|| (ttid != sub_tid).then_some(ttid))
    }).unwrap_or(0)
}

pub(crate) fn heal_demoted_waiting_subagents(hive: &Arc<Hive>, live: &HashSet<i64>, ts: i64, healed_ids: &mut Vec<i64>) {
    let mut drain_parents = Vec::new();
    for t in hive.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.outcome,'') as outcome, coalesce(t.depends_on,0) as depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_tid from tasks t left join requests r on r.id=t.request_id where t.status='waiting_on' and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and (lower(coalesce(t.progress,'')) like 'deliverable saved%' or (coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!=''))", &[]) {
        let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
        if tid <= 0 || live.contains(&aid) || !hive.is_subagent_task(aid, tid) { continue; }
        let done_deps: Vec<i64> = hive.task_deps(&t).into_iter().filter(|&d| hive.db.get("select status from tasks where id=?", args!(d)).is_some_and(|r| s(&r["status"]) == "done")).collect();
        let (dep, dj, out) = (done_deps.first().copied().unwrap_or(0), if done_deps.is_empty() { String::new() } else { json!(done_deps).to_string() }, s(&t["outcome"]));
        let prog = if !out.trim().is_empty() { format!("[done] {}", short(out.trim(), 240)) } else { "[done]".into() };
        hive.db.run("update tasks set status='done', depends_on=?, depends_on_json=?, needs_kind='', why=null, need=null, progress=?, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, updated=? where id=?", args!(dep, dj, prog, ts, ts, tid));
        hive.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{tid}")));
        if aid > 0 { hive.db.run("update agents set status='done', updated=? where id=? and status!='working'", args!(ts, aid)); }
        healed_ids.push(tid);
        let pid = resolve_sub_parent_tid(hive, tid, aid, t["parent_tid"].as_i64().unwrap_or(0));
        if pid > 0 && !drain_parents.contains(&pid) { drain_parents.push(pid); }
    }
    for pid in drain_parents { let _ = drain_ready_subagent_slots(hive, pid); }
}

pub(crate) fn drain_ready_subagent_slots(hive: &Arc<Hive>, parent_task_id: i64) -> usize {
    let (ts, paid) = (now(), if parent_task_id > 0 { hive.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(parent_task_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0) } else { 0 });
    let rows = hive.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, t.status, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(t.resume_at,0) as resume_at, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_tid, cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer) as backing_tid from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.status in ('waiting_on','queued') and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later') and ((?1>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1 or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1 or (?2>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where agent_id=?2) or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer) in (select id from tasks where agent_id=?2))))) or (?1<=0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)>0 or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)>0 or coalesce(a.role,'')='subagent' or coalesce(t.mode,'')='subagent'))) order by t.id asc", args!(parent_task_id, paid));
    let mut parents: Vec<i64> = if parent_task_id > 0 { vec![parent_task_id] } else { Vec::new() };
    let mut orphans = Vec::new();
    for r in rows {
        let (cid, aid, st) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), s(&r["status"]));
        if cid <= 0 || r["run_at"].as_i64().unwrap_or(0) > ts || r["resume_at"].as_i64().unwrap_or(0) > ts { continue; }
        let deps = clean_self_target_deps(hive, cid, &r);
        if !hive.unresolved_deps(&deps).is_empty() || backing_target_has_unmet_deps(hive, cid) { continue; }
        let pid = resolve_sub_parent_tid(hive, cid, aid, r["parent_tid"].as_i64().unwrap_or(0));
        if pid > 0 && hive.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(pid)).and_then(|p| p["aid"].as_i64()).is_some_and(|pa| pa > 0 && hive.is_retired_project_agent(pa, &s(&r["project"]), false)) { continue; }
        if st == "waiting_on" || aid == 0 {
            hive.db.run("update tasks set status='queued', agent_id=case when coalesce(agent_id,0)<=0 then null else agent_id end, progress=case when lower(coalesce(progress,'')) like 'waiting%' or lower(coalesce(progress,'')) like 'queued%' then '' else progress end, updated=? where id=? and status in ('waiting_on','queued')", args!(ts, cid));
        }
        if pid > 0 { if !parents.contains(&pid) { parents.push(pid); } } else { orphans.push((cid, aid, s(&r["project"]))); }
    }
    let mut promoted: usize = parents.into_iter().map(|pid| hive.promote_queued_subagents(pid)).sum();
    for (cid, aid, proj) in orphans {
        if hive.backpressure_deferred_for_project(&proj) { continue; }
        if aid > 0 { if hive.resume_task(cid).is_ok() { promoted += 1; } }
        else {
            hive.db.run("update tasks set status='open', agent_id=null, progress='', updated=? where id=? and status='queued'", args!(ts, cid));
            if hive.is_stub() { hive.start_agent(cid); } else { let me = hive.clone(); std::thread::spawn(move || me.start_agent(cid)); }
            promoted += 1;
        }
    }
    promoted
}

pub fn unblock_dependents(hive: &Arc<Hive>, completed_tid: i64) -> Vec<i64> {
    unblock_dependents_released(hive, completed_tid, None)
}

pub(crate) fn unblock_dependents_released(hive: &Arc<Hive>, completed_tid: i64, released_reason: Option<&str>) -> Vec<i64> {
    let done = hive.db.get("select t.title, coalesce(t.project,'') as project, coalesce(t.outcome,'') as outcome, coalesce(t.agent_id,0) as agent_id, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_tid from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(completed_tid));
    let (done_title, done_proj, outcome, done_aid, done_pid) = done.map(|r| (s(&r["title"]), s(&r["project"]), s(&r["outcome"]), r["agent_id"].as_i64().unwrap_or(0), r["parent_tid"].as_i64().unwrap_or(0))).unwrap_or_default();
    let (ts, mut unblocked, mut drain_parents) = (now(), Vec::new(), Vec::new());
    let mut push_parent = |pid: i64| { if pid > 0 && !drain_parents.contains(&pid) { drain_parents.push(pid); } };
    if done_pid > 0 && done_pid != completed_tid { push_parent(done_pid); }
    let auto_waiters: Option<HashSet<i64>> = released_reason.map(|_| {
        hive.db.all("select data_json from objects where kind='hive_config' and scope like 'task_footprint:%' and instr(coalesce(data_json,''), '\"auto_deps\"')>0", &[])
            .into_iter().filter_map(|o| serde_json::from_str::<Value>(&s(&o["data_json"])).ok())
            .filter(|d| d["auto_deps"].as_array().is_some_and(|a| a.iter().any(|x| x.as_i64() == Some(completed_tid))))
            .filter_map(|d| d["task_id"].as_i64().filter(|&id| id > 0 && id != completed_tid)).collect()
    });
    let drop_set = HashSet::from([completed_tid]);
    for row in hive.db.all("select t.id, t.agent_id, t.title, coalesce(t.project,'') as project, t.status, coalesce(t.mode,'worker') as mode, coalesce(t.assignee,'agent') as assignee, coalesce(t.progress,'') as progress, coalesce(t.resume_at,0) as resume_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id from tasks t left join requests r on r.id=t.request_id where t.status in ('waiting_on','open','queued','idle','working') and (coalesce(t.depends_on,0)>0 or coalesce(t.depends_on_json,'')!='')", &[]) {
        let (dep_tid, mode) = (row["id"].as_i64().unwrap_or(0), s(&row["mode"]));
        if let Some(ref allow) = auto_waiters { if !allow.contains(&dep_tid) || !matches!(s(&row["status"]).as_str(), "waiting_on" | "open" | "queued") { continue; } }
        let deps = if mode == "checklist" { hive.task_deps(&row) } else { clean_self_target_deps(hive, dep_tid, &row) };
        if dep_tid <= 0 || dep_tid == completed_tid || !deps.contains(&completed_tid) { continue; }
        let (st, aid, dep_proj) = (s(&row["status"]), row["agent_id"].as_i64().unwrap_or(0), s(&row["project"]));
        if released_reason.is_some() {
            let next_deps: Vec<i64> = deps.into_iter().filter(|&d| d != completed_tid).collect();
            let (dp, dj, rem) = (next_deps.first().copied().unwrap_or(0), if next_deps.is_empty() { String::new() } else { json!(next_deps).to_string() }, hive.unresolved_deps(&next_deps));
            hive.update_footprint_auto_deps(dep_tid, &Default::default(), &drop_set, ts);
            if !rem.is_empty() {
                let lbl = hive.dep_wait_label(&rem, &dep_proj).unwrap_or_else(|| "Waiting on prerequisite task(s)".into());
                hive.db.run("update tasks set depends_on=?, depends_on_json=?, progress=case when status='waiting_on' then ? else progress end, updated=? where id=?", args!(dp, dj, lbl, ts, dep_tid));
                continue;
            }
            hive.db.run("update tasks set depends_on=?, depends_on_json=?, updated=? where id=?", args!(dp, dj, ts, dep_tid));
        } else if !hive.unresolved_deps(&deps).is_empty() { continue; }
        let done_lbl = if !done_proj.trim().is_empty() && !done_proj.trim().eq_ignore_ascii_case(dep_proj.trim()) {
            format!("[{}] {}", short(done_proj.trim(), 24), short(&done_title, 90))
        } else {
            short(&done_title, 90)
        };
        if s(&row["assignee"]) == "owner" {
            if matches!(st.as_str(), "waiting_on" | "queued") {
                hive.db.run("update tasks set status='open', progress=?, updated=? where id=? and status not in ('done','dropped')", args!(format!("[ready] #{completed_tid} done"), ts, dep_tid));
                hive.log(0, dep_tid, 0, "hive", &format!("Prerequisite #{completed_tid} ({done_lbl}) completed — ready for owner."));
                unblocked.push(dep_tid);
                hive.bump();
            }
            continue;
        }
        let note = if let Some(rsn) = released_reason {
            format!("Shared resource released because #{completed_tid} ({done_lbl}) was {rsn}. Dependent task #{dep_tid} ({}) is now UNBLOCKED — start or delegate it now.", short(&s(&row["title"]), 90))
        } else {
            format!("Dependency #{completed_tid} ({done_lbl}) completed! Outcome: {}. Dependent task #{dep_tid} ({}) is now UNBLOCKED — start or delegate it now.", short(&outcome, 300), short(&s(&row["title"]), 90))
        };
        let is_external = aid > 0 && hive.db.get("select role, kind from agents where id=?", args!(aid)).is_some_and(|a| s(&a["role"]) == "external" || s(&a["kind"]) == "claude");
        if mode == "checklist" && matches!(st.as_str(), "open" | "waiting_on" | "queued") {
            let dep_has_sub = hive.has_active_or_pending_subagent_for_target(dep_tid);
            let done_is_child_with_siblings = aid > 0 && hive.is_child_subagent_of_agent_with_active_siblings(completed_tid, aid);
            let wake_other = aid > 0 && (aid != done_aid || released_reason.is_some()) && !dep_has_sub && !done_is_child_with_siblings;
            let working_now = if aid > 0 { hive.db.get("select count(*) as n from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='working'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0) } else { 0 };
            let cap = if aid > 0 { hive.checklist_working_cap(aid) as i64 } else { 0 };
            let next_st = if wake_other && working_now < cap { "working" } else { "open" };
            hive.db.run(
                "update tasks set status=?, progress=case when ?='open' then ? else '' end, started_at=case when ?='working' and coalesce(started_at,0)=0 then ? else started_at end, phase_changed_at=case when ?='working' and status!='working' then ? else phase_changed_at end, updated=? where id=? and status not in ('done','dropped')",
                args!(next_st, next_st, format!("[ready] #{completed_tid} {}", released_reason.unwrap_or("done")), next_st, ts, next_st, ts, ts, dep_tid),
            );
            if wake_other { let _ = hive.message_task(dep_tid, 0, &note, "hive-dependency"); }
            if dep_has_sub {
                let ck_root = if aid > 0 { hive.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(aid)).and_then(|a| a["tid"].as_i64()).filter(|&p| p > 0).unwrap_or(dep_tid) } else { dep_tid };
                push_parent(ck_root);
            }
            unblocked.push(dep_tid);
            hive.bump();
        } else if is_external {
            hive.db.run("update tasks set status='working', progress=?, started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=? and status not in ('done','dropped')", args!(format!("[unblocked] #{completed_tid} {}", released_reason.unwrap_or("done")), ts, ts, dep_tid));
            let _ = hive.message_task(dep_tid, 0, &note, "hive-dependency");
            unblocked.push(dep_tid);
        } else {
            let (run_at, resume_at, parent_tid) = (row["run_at"].as_i64().unwrap_or(0), row["resume_at"].as_i64().unwrap_or(0), row["parent_task_id"].as_i64().unwrap_or(0));
            let eff_pid = if parent_tid > 0 || hive.is_subagent_task(aid, dep_tid) { resolve_sub_parent_tid(hive, dep_tid, aid, parent_tid) } else { 0 };
            let due_now = (run_at <= 0 || run_at <= ts) && resume_at <= ts;
            if eff_pid > 0 && due_now && matches!(st.as_str(), "waiting_on" | "open" | "queued") && !matches!(s(&row["progress"]).trim(), "Paused by owner." | "Parked for later") && !backing_target_has_unmet_deps(hive, dep_tid) {
                hive.db.run("update tasks set status='queued', agent_id=case when coalesce(agent_id,0)<=0 then null else agent_id end, progress='', updated=? where id=? and status in ('waiting_on','open','queued')", args!(ts, dep_tid));
                hive.log(aid, dep_tid, 0, "hive", &note);
                unblocked.push(dep_tid);
                push_parent(eff_pid);
                hive.bump();
                continue;
            }
            let wake_native = aid > 0 && run_at <= ts && st == "waiting_on"
                && (aid != done_aid || hive.db.get("select task_id from agents where id=?", args!(aid)).is_some_and(|a| a["task_id"].as_i64() == Some(dep_tid)));
            if wake_native { let _ = hive.message_task(dep_tid, 0, &note, "hive-dependency"); unblocked.push(dep_tid); continue; }
            if !matches!(st.as_str(), "waiting_on" | "open" | "queued") { continue; }
            if aid == 0 && matches!(mode.as_str(), "direct" | "subagent") && due_now {
                hive.db.run("update tasks set status='queued', agent_id=null, progress='', updated=? where id=? and status in ('waiting_on','open','queued')", args!(ts, dep_tid));
                hive.log(0, dep_tid, 0, "hive", &note);
                unblocked.push(dep_tid);
                hive.bump();
                if mode == "direct" { if hive.is_stub() { hive.start_agent(dep_tid); } else { let me = hive.clone(); std::thread::spawn(move || me.start_agent(dep_tid)); } }
                continue;
            }
            let next_st = if aid > 0 || run_at > ts { "queued" } else { "open" };
            hive.db.run("update tasks set status=?, progress=?, updated=? where id=? and status in ('waiting_on','open','queued')", args!(next_st, format!("[unblocked] #{completed_tid} done"), ts, dep_tid));
            hive.log(aid, dep_tid, 0, "hive", &note);
            unblocked.push(dep_tid);
            hive.bump();
        }
    }
    if done_aid > 0 {
        if let Some(rt) = hive.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(done_aid)).and_then(|a| a["tid"].as_i64()).filter(|&p| p > 0) { push_parent(rt); }
    }
    for pid in drain_parents { let _ = drain_ready_subagent_slots(hive, pid); }
    unblocked
}
