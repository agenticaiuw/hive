//! Task & request scheduling, direct/external session lifecycle, and message routing.

use super::scheduler_lifecycle::SubagentPoolCounts;
use super::{list, Hive, STALL_MS};
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{atomic::Ordering, Arc};
use std::time::Duration;
fn auto_update_clis(state: &Path) {
    let stamp = state.join("cli-update.stamp");
    if stamp.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e < Duration::from_secs(12 * 3600)) { return; }
    let _ = std::fs::write(&stamp, now().to_string());
    let args = ["install", "-g", "@anthropic-ai/claude-code@latest", "@openai/codex@latest"];
    let run = |bin: &str, a: &[&str]| { let _ = Command::new(bin).args(a).env("BROWSER", "/usr/bin/false").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status(); };
    run("npm", &args);
    for (bin, arg) in [("claude", "update"), ("agy", "update")] { run(bin, &[arg]); }
    crate::setup::update_managed_clis(state);
}

pub(crate) const MAX_CONCURRENT_WRITERS: i64 = 3;
pub(crate) const MAX_CONCURRENT_READERS: i64 = 3;
pub(crate) const MAX_SESSION_SUBAGENTS: i64 = 12;

impl Hive {

    pub(crate) fn session_active_subagents(&self, parent_agent_id: i64, parent_task_id: i64) -> Vec<Value> {
        if parent_agent_id <= 0 && parent_task_id <= 0 { return Vec::new(); }
        if parent_agent_id > 0 {
            self.db.all(
                "select t.id, t.title, t.status, substr(coalesce(t.progress,''),1,140) as progress from tasks t join requests r on r.id=t.request_id where t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where id=?1 or agent_id=?2) order by case t.status when 'working' then 0 when 'open' then 1 when 'queued' then 2 else 3 end, t.id asc limit 12",
                args!(parent_task_id, parent_agent_id),
            )
        } else {
            self.db.all(
                "select t.id, t.title, t.status, substr(coalesce(t.progress,''),1,140) as progress from tasks t join requests r on r.id=t.request_id where t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=? order by case t.status when 'working' then 0 when 'open' then 1 when 'queued' then 2 else 3 end, t.id asc limit 12",
                args!(parent_task_id),
            )
        }
    }

    pub(crate) fn backpressure_deferred(&self) -> bool {
        !self.is_stub() && matches!(self.backpressure_decision(false), crate::vitals::BackpressureDecision::Defer { .. })
    }

    pub(crate) fn backpressure_deferred_for_project(&self, project: &str) -> bool {
        !self.is_stub() && matches!(self.backpressure_decision_for_project(false, project), crate::vitals::BackpressureDecision::Defer { .. })
    }

    fn sweep_unseen_native_steers(self: &Arc<Self>) {
        for m in self.db.all("select distinct m.to_agent, m.to_task from messages m join agents a on a.id=m.to_agent where m.seen=0 and m.kind in ('owner_steer','queued_owner') and a.kind!='claude' and coalesce(a.role,'')!='external'", &[]) {
            let (aid, tid) = (m["to_agent"].as_i64().unwrap_or(0), m["to_task"].as_i64().unwrap_or(0));
            if aid <= 0 || self.is_agent_running(aid) { continue; }
            let eff = if tid > 0 { tid } else { self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(aid)).and_then(|r| r["tid"].as_i64()).unwrap_or(0) };
            if eff > 0 { let _ = self.drain_queued_messages(aid, eff); }
        }
    }

    pub(crate) fn promote_queued_subagents(self: &Arc<Self>, parent_task_id: i64) -> usize {
        if parent_task_id <= 0 { return 0; }
        let parent_row = self.db.get("select coalesce(agent_id,0) as aid, coalesce(project,'') as proj from tasks where id=?", args!(parent_task_id));
        let (parent_aid, parent_proj) = parent_row.map(|r| (r["aid"].as_i64().unwrap_or(0), s(&r["proj"]))).unwrap_or((0, String::new()));
        if self.backpressure_deferred_for_project(&parent_proj) { return 0; }
        let mut pools = self.session_subagent_pool_counts(parent_task_id);
        if pools.running_writers >= MAX_CONCURRENT_WRITERS && pools.running_readers >= MAX_CONCURRENT_READERS { return 0; }
        let ts = now();
        let queued = self.db.all(
            "select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.resume_at,0) as resume_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at from tasks t join requests r on r.id=t.request_id where t.status='queued' and coalesce(t.mode,'worker')!='checklist' and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1 or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1 or (?2>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where agent_id=?2) or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer) in (select id from tasks where agent_id=?2)))) order by t.id asc",
            args!(parent_task_id, parent_aid),
        );
        let mut promoted = 0usize;
        for row in queued {
            let cid = row["id"].as_i64().unwrap_or(0);
            if cid <= 0 || row["run_at"].as_i64().unwrap_or(0) > ts || row["resume_at"].as_i64().unwrap_or(0) > ts || !self.unresolved_deps(&self.task_deps(&row)).is_empty() || crate::db::catchup_view::backing_target_has_unmet_deps(self, cid) {
                continue;
            }
            let ro = self.is_readonly_subagent_task(cid);
            if pools.running_for(ro) >= SubagentPoolCounts::cap_for(ro) { continue; }
            if row["agent_id"].as_i64().unwrap_or(0) > 0 {
                if self.resume_task(cid).is_ok() {
                    if ro { pools.running_readers += 1; } else { pools.running_writers += 1; }
                    promoted += 1;
                }
                continue;
            }
            self.db.run("update tasks set status='open', agent_id=null, progress='', updated=? where id=? and status='queued'", args!(ts, cid));
            self.log(0, cid, 0, "hive", "Subagent slot opened — starting queued subagent now.");
            if ro { pools.running_readers += 1; } else { pools.running_writers += 1; }
            promoted += 1;
            if self.is_stub() { self.start_agent(cid); } else { let me = self.clone(); std::thread::spawn(move || me.start_agent(cid)); }
        }
        if promoted > 0 { self.bump(); }
        promoted
    }

    pub fn run(self: &Arc<Self>) {
        self.db.run(
            "update requests set status='dropped', reply='Retired legacy Orchestrator turn.' where status='planning' or (status='new' and (node like 'monitor:#%' or node like 'worker:#%'))",
            &[],
        );
        self.db.run(
            "update requests set status='external', reply='Handled in source session.' where status in ('new','planning') and coalesce(agent,'')!=''",
            &[],
        );
        self.resume_working();
        self.reconcile_statuses();
        {
            let state = self.state.clone();
            std::thread::spawn(move || loop {
                auto_update_clis(&state);
                std::thread::sleep(Duration::from_secs(12 * 3600));
            });
        }
        {
            let me = self.clone();
            std::thread::spawn(move || {
                if !me.is_stub() {
                    std::thread::sleep(Duration::from_secs(15));
                    me.db.prune_ephemeral();
                    let _ = me.cleanup_ephemeral_state_dir();
                    if crate::setup::find_bin(&me.state, "antigravity").is_some() {
                        let env = crate::setup::engine_env(&me.state, "antigravity");
                        let _ = me.warm_pool.prewarm_agy_homes(&env, 1);
                    }
                }
                let (mut last_prune, mut last_hyg, mut last_hyg_ev) = (std::time::Instant::now(), Option::<std::time::Instant>::None, 0i64);
                loop {
                    let seen = *me.changed.0.lock().unwrap();
                    let next_due_ms = me.db.get("select min(due) as m from (select cast(json_extract(r.context,'$.run_at') as integer) as due from tasks t join requests r on r.id=t.request_id where t.status='queued' and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)>0 union all select resume_at as due from tasks where status='queued' and coalesce(resume_at,0)>0)", &[])
                        .and_then(|r| r["m"].as_i64()).map(|ts| (ts - now()).clamp(1000, 300_000) as u64).unwrap_or(300_000);
                    me.wait_until(next_due_ms, || (*me.changed.0.lock().unwrap() != seen).then_some(()));
                    if me.is_stub() { continue; }
                    if last_prune.elapsed() >= Duration::from_secs(3600) { me.db.prune_ephemeral(); let _ = me.cleanup_ephemeral_state_dir(); last_prune = std::time::Instant::now(); }
                    let (pending, latest) = me.db.get("select count(*) as n, coalesce(max(updated),0) as latest from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'", &[])
                        .map(|r| (r["n"].as_i64().unwrap_or(0), r["latest"].as_i64().unwrap_or(0))).unwrap_or((0, 0));
                    if pending > 0 && latest > last_hyg_ev && last_hyg.is_none_or(|t| t.elapsed() >= Duration::from_secs(300)) {
                        let _ = crate::db::manager::run_hygiene(&me);
                        last_hyg = Some(std::time::Instant::now());
                        last_hyg_ev = latest;
                    }
                    let _ = me.dispatch_due_scheduled();
                }
            });
        }
        if let Some(repo) = self.repo.clone() {
            let me = self.clone();
            let startup_sha = crate::vm::head_sha(&repo);
            let startup_bin_mtime = crate::vm::server_bin_mtime(&repo);
            std::thread::spawn(move || {
                let (mut pending_since, mut attempted_sha) = (Option::<std::time::Instant>::None, String::new());
                loop {
                    std::thread::sleep(Duration::from_secs(30));
                    if me.is_stub() { continue; }
                    let mut ready = crate::vm::server_bin_updated(&repo, startup_bin_mtime);
                    if !ready && me.can_auto_update() && crate::vm::repo_needs_update(&repo, &startup_sha) {
                        let cur_sha = crate::vm::head_sha(&repo);
                        if cur_sha.is_empty() || cur_sha != attempted_sha {
                            attempted_sha = cur_sha;
                            ready = crate::vm::reinstall_build(&repo, true).is_ok();
                        }
                    }
                    if ready {
                        me.pending_restart.store(true, Ordering::SeqCst);
                        let since = *pending_since.get_or_insert_with(std::time::Instant::now);
                        if me.can_auto_update() || since.elapsed() >= Duration::from_secs(90) {
                            me.restart_after_turn();
                        }
                    }
                }
            });
        }
        {
            let me = self.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(8));
                if !me.is_stub() { let _ = me.sweep_unseen_external_inboxes(); }
            });
        }
        {
            let me = self.clone();
            std::thread::spawn(move || loop {
                if !me.is_stub() { let _ = me.refresh_vitals(); me.maybe_run_closed_loop_remediation(); }
                std::thread::sleep(Duration::from_secs(20));
            });
        }
        crate::db::embeddings::spawn_background_backfill(self);
        loop {
            self.tick();
            let seen = *self.changed.0.lock().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            self.wait_until(3000, || (*self.changed.0.lock().unwrap() != seen).then_some(()));
        }
    }

    pub fn external_check_in(&self, agent: i64) {
        if agent <= 0 || !self.is_external_agent(agent) || self.is_worker_running(agent) { return; }
        self.note_external_active(agent);
        let (ts, was_idle) = (now(), self.db.get("select status from agents where id=? and (kind='claude' or role='external')", args!(agent)).is_some_and(|r| s(&r["status"]) != "working"));
        self.db.run("update agents set task_id=coalesce((select id from tasks where agent_id=agents.id and coalesce(assignee,'agent')!='owner' and status in ('working','open','idle') and coalesce(progress,'')!='Paused by owner.' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by case status when 'working' then 0 when 'open' then 1 else 2 end, id desc limit 1), task_id) where id=? and (kind='claude' or role='external') and not exists (select 1 from tasks where id=agents.task_id and coalesce(assignee,'agent')!='owner' and status in ('open','idle','working') and coalesce(progress,'')!='Paused by owner.' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!=''))", args!(agent));
        self.db.run("update agents set status='working', updated=? where id=? and (kind='claude' or role='external') and exists (select 1 from tasks where agent_id=agents.id and coalesce(assignee,'agent')!='owner' and status in ('open','idle','working') and coalesce(progress,'')!='Paused by owner.' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!=''))", args!(ts, agent));
        self.db.run("update tasks set status='working', updated=? where agent_id=? and id=(select task_id from agents where id=?) and coalesce(assignee,'agent')!='owner' and status in ('open','idle','working') and coalesce(progress,'')!='Paused by owner.' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='')", args!(ts, agent, agent));
        if was_idle { self.bump(); }
    }

    pub fn external_idle(self: &Arc<Self>, agent: i64) {
        if agent <= 0 || !self.is_external_agent(agent) || self.is_worker_running(agent) { return; }
        self.clear_external_active(agent);
        let done_tids: Vec<i64> = self.db.all("select id from tasks where agent_id=? and status='working' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!=''", args!(agent))
            .into_iter().filter_map(|r| r["id"].as_i64()).filter(|&id| id > 0).collect();
        if !done_tids.is_empty() { self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where agent_id=? and status='working' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!=''", args!(agent)); }
        self.db.run("update tasks set status='idle', updated=? where agent_id=? and status='working' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='')", args!(now(), agent));
        self.db.run("update agents set status='idle', updated=? where id=? and (kind='claude' or role='external') and status='working'", args!(now(), agent));
        self.release_all(agent);
        for tid in done_tids { self.unblock_dependents(tid); }
        if let Some(m) = self.db.get("select m.id, m.to_task, m.text, a.name from messages m join agents a on a.id=m.to_agent where m.to_agent=? and m.kind='inbox' and m.seen=0 order by m.id desc limit 1", args!(agent)) {
            #[cfg(not(test))] self.schedule_external_resume(&s(&m["name"]), m["to_task"].as_i64().unwrap_or(0), m["id"].as_i64().unwrap_or(0), &s(&m["text"]), true);
            #[cfg(test)] let _ = m;
        } else { let _ = self.maybe_nudge_abandoned_external_tasks(agent); }
    }

    pub fn notify_agent_event(self: &Arc<Self>, agent: i64, task_id: i64, event: &str, text: &str) {
        let aid = if agent > 0 { agent } else { self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0) };
        if aid <= 0 { return; }
        let Some(a) = self.db.get("select role, kind, name, status from agents where id=?", args!(aid)) else { return };
        if s(&a["role"]) == "external" || s(&a["kind"]) == "claude" {
            let was_idle = matches!(s(&a["status"]).as_str(), "idle" | "done");
            let msg_text = format!("[{event}] {text}");
            let msg_id = self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(now(), aid, task_id, &msg_text));
            self.bump();
            #[cfg(not(test))]
            self.schedule_external_resume(&s(&a["name"]), task_id, msg_id, &msg_text, was_idle);
            #[cfg(test)]
            let _ = (msg_id, was_idle);
        } else if task_id > 0 && !self.running.lock().unwrap().contains_key(&aid) {
            let _ = self.message_task(task_id, 0, text, "owner");
        } else {
            if task_id > 0 && event == "approval" {
                if !self.is_dup_owner_msg(task_id, text, "queue") && !self.is_dup_owner_msg(task_id, text, "msg") {
                    self.log(aid, task_id, 0, "owner", text);
                    self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'owner_steer',1,?,0)", args!(now(), aid, task_id, text.trim()));
                }
            } else if task_id > 0 {
                self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_event',1,?,0)", args!(now(), aid, task_id, format!("[{event}] {text}")));
            }
            self.bump();
        }
    }

    pub(crate) fn has_unanswered_owner_messages(&self, tid: i64, aid: i64) -> bool {
        let (task_aid, mode, completed_at, outcome_at, has_outcome) = self.db.get(
            "select coalesce(agent_id,0) as agent_id, coalesce(mode,'worker') as mode, coalesce(completed_at,0) as completed_at, coalesce(outcome_at,0) as outcome_at, trim(coalesce(outcome,'')) as outcome from tasks where id=?",
            args!(tid),
        ).map(|r| (r["agent_id"].as_i64().unwrap_or(0), s(&r["mode"]), r["completed_at"].as_i64().unwrap_or(0), r["outcome_at"].as_i64().unwrap_or(0), !s(&r["outcome"]).is_empty()))
            .unwrap_or((aid, String::new(), 0, 0, false));
        // Verified completions (completed_at > 0 && non-empty outcome) are settled: explicit reopens clear completed_at=0.
        if completed_at > 0 && has_outcome { return false; }
        let (eff_aid, answered_at, is_ck) = (if aid > 0 { aid } else { task_aid }, completed_at.max(outcome_at), i64::from(mode == "checklist"));
        self.db.get("select 1 from messages m where m.kind in ('inbox','owner_steer') and m.seen=0 and m.at>?3 and (m.to_task=?1 or (m.to_task=0 and ?2>0 and m.to_agent=?2)) limit 1", args!(tid, eff_aid, answered_at)).is_some()
            || self.db.get("select 1 from log l join tasks t on t.id=l.task_id where l.task_id=?1 and l.who='owner' and l.at>?2 and l.id>coalesce((select max(id) from log a where a.task_id=?1 and a.who in ('agent','done')),0) and (exists (select 1 from log a where a.task_id=?1 and a.who in ('agent','done')) or l.at>coalesce(t.at,0)+1000 or trim(coalesce(l.text,''))!=trim(coalesce(t.quote,''))) and not (?3=1 and ?4>0 and exists (select 1 from tasks s where s.agent_id=?4 and s.id!=?1 and s.status!='dropped' and coalesce(s.assignee,'agent')!='owner' and coalesce(s.at,0)>=l.at)) limit 1", args!(tid, answered_at, is_ck, eff_aid)).is_some()
    }

    fn heal_task_done(&self, row: &Value, healed: &mut Vec<i64>) {
        let (tid, aid, mode) = (row["id"].as_i64().unwrap_or(0), row["agent_id"].as_i64().unwrap_or(0), s(&row["mode"]));
        if tid <= 0 { return; }
        let superseded_root = aid > 0 && !matches!(mode.as_str(), "checklist" | "external") && row["completed_at"].as_i64().unwrap_or(0) > 0
            && self.db.get("select 1 from tasks where agent_id=? and id>? and coalesce(mode,'worker')='checklist' and status!='dropped' limit 1", args!(aid, tid)).is_some();
        if superseded_root {
            let rev = row["reviewed_at"].as_i64().unwrap_or(0).max(row["updated"].as_i64().unwrap_or(0)).max(1);
            self.db.run("update tasks set status='done', needs_kind='', why=null, need=null, reviewed_at=? where id=?", args!(rev, tid));
        } else {
            self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where id=?", args!(tid));
        }
        healed.push(tid);
    }

    pub(super) fn is_dup_owner_msg(&self, task_id: i64, text: &str, scope: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() { return false; }
        let key = format!("owner_dedup:{scope}:{task_id}:{}", crate::api::hash(trimmed));
        let mut g = self.sent_ids.lock().unwrap();
        g.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(600));
        if g.get(&key).is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(5)) { return true; }
        let q = if scope == "queue" { "select 1 from messages where to_task=? and kind='queued_owner' and seen=0 and trim(text)=? and at>=? limit 1" } else { "select 1 from log where task_id=? and who='owner' and trim(text)=? and at>=? limit 1" };
        if self.db.get(q, args!(task_id, trimmed, now() - 5_000)).is_some() { return true; }
        if g.len() >= 512 { g.clear(); }
        g.insert(key, (std::time::Instant::now(), json!(true)));
        false
    }

    fn prune_deadlocked_deps(&self) -> bool {
        let mut changed = false;
        for row in self.db.all(
            "select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.mode,'worker') as mode, coalesce(a.task_id,0) as root_tid, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t left join agents a on a.id=t.agent_id where t.status in ('open','queued','waiting_on','working','idle') and (coalesce(t.depends_on,0)>0 or trim(coalesce(t.depends_on_json,''))!='') order by t.id desc",
            &[],
        ) {
            let (tid, aid, mode, root_tid, deps) = (
                row["id"].as_i64().unwrap_or(0),
                row["agent_id"].as_i64().unwrap_or(0),
                s(&row["mode"]),
                row["root_tid"].as_i64().unwrap_or(0),
                self.task_deps(&row),
            );
            if tid <= 0 || deps.is_empty() { continue; }
            let self_targets = self.raw_assigned_target_tasks(tid);
            let kept: Vec<i64> = deps.iter().copied().filter(|&d| {
                if d <= 0 || d == tid || self_targets.contains(&d) { return false; }
                let Some(dr) = self.db.get("select coalesce(agent_id,0) as agent_id, coalesce(mode,'worker') as mode, coalesce(assignee,'agent') as assignee from tasks where id=?", args!(d)) else { return false };
                let same_agent = aid > 0 && dr["agent_id"].as_i64().unwrap_or(0) == aid;
                let dr_mode = s(&dr["mode"]);
                if same_agent && s(&dr["assignee"]) != "owner" {
                    if (root_tid > 0 && d == root_tid && dr_mode != "checklist")
                        || (mode == "checklist" && !matches!(dr_mode.as_str(), "checklist" | "external"))
                    {
                        return false;
                    }
                }
                !self.has_dep_cycle(tid, &[d])
            }).collect();
            if kept.len() != deps.len() {
                let (dep, dep_json) = (kept.first().copied().unwrap_or(0), if kept.is_empty() { String::new() } else { json!(kept).to_string() });
                if kept.is_empty() && !matches!(mode.as_str(), "checklist" | "external") {
                    let is_sub = self.is_subagent_task(aid, tid);
                    let next_st = if is_sub { if crate::db::catchup_view::backing_target_has_unmet_deps(self, tid) { "waiting_on" } else { "queued" } } else { "open" };
                    let dead_working_sub = is_sub && next_st == "queued" && (aid <= 0 || !self.running.lock().unwrap().contains_key(&aid));
                    self.db.run("update tasks set depends_on=0, depends_on_json='', agent_id=case when coalesce(agent_id,0)<=0 or ? then null else agent_id end, status=case when status='waiting_on' or (status='working' and ?) then ? else status end, progress=case when (status='waiting_on' or (status='working' and ?)) and ?!='waiting_on' and lower(coalesce(progress,'')) like 'waiting%' then '' else progress end where id=?", args!(dead_working_sub as i64, dead_working_sub as i64, next_st, dead_working_sub as i64, next_st, tid));
                } else {
                    self.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(dep, dep_json, tid));
                }
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn reconcile_statuses(self: &Arc<Self>) {
        if self.db.get("select 1 from messages m join agents a on a.id=m.to_agent where m.kind='inbox' and m.seen=0 and coalesce(a.role,'')!='external' and coalesce(a.kind,'')!='claude' limit 1", &[]).is_some() {
            self.db.run("update messages set seen=1 where kind='inbox' and seen=0 and to_agent in (select id from agents where coalesce(role,'')!='external' and coalesce(kind,'')!='claude')", &[]);
        }
        // A stopped worker cannot leave its task claiming to be running. Keep the
        // activity timestamp so the watchdog can still supervise unfinished work.
        for row in self.db.all(
            "select t.id, coalesce(t.agent_id,0) as agent_id, t.status, coalesce(t.needs_is_error,0) as needs_is_error, coalesce(t.needs_kind,'') as needs_kind, coalesce(t.why,'') as why, coalesce(t.need,'') as need, coalesce(a.role,'') as agent_role, coalesce(t.mode,'worker') as mode, coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=t.request_id), 0) as parent_task_id from tasks t left join agents a on a.id=t.agent_id where t.status='needs' and (trim(coalesce(t.needs_kind,''))='' or lower(trim(t.needs_kind))='owner')",
            &[],
        ) {
            let (tid, aid) = (row["id"].as_i64().unwrap_or(0), row["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 { continue; }
            let is_sub = row["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&row["agent_role"]) == "subagent" || s(&row["mode"]) == "subagent";
            let cur_nk = s(&row["needs_kind"]).trim().to_ascii_lowercase();
            if cur_nk == "owner" && (!is_sub || ops::has_pending_approval(self, aid, tid)) { continue; }
            let nk = if ops::has_pending_approval(self, aid, tid) { "owner" } else { ops::row_needs_kind(&row, is_sub) };
            if !nk.is_empty() && nk != cur_nk {
                self.db.run("update tasks set needs_kind=? where id=?", args!(nk, tid));
                if is_sub && nk != "owner" {
                    ops::resolve_open_clarifications(self, tid, aid, "routed_to_parent");
                }
            }
        }
        let (mut healed_ids, ts) = (Vec::<i64>::new(), now());
        let deps_pruned = self.prune_deadlocked_deps();
        let live: std::collections::HashSet<i64> = self.running.lock().unwrap().keys().copied().collect();
        crate::db::catchup_view::heal_demoted_waiting_subagents(self, &live, ts, &mut healed_ids);
        // Self-heal already-completed tasks stuck in 'working' before any idle demotion pass.
        for row in self.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.mode,'worker') as mode, coalesce(t.completed_at,0) as completed_at, coalesce(a.status,'') as a_status, coalesce(a.task_id,0) as a_task_id, coalesce(t.updated,0) as updated, coalesce(t.reviewed_at,0) as reviewed_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t left join agents a on a.id=t.agent_id where t.status='working' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!=''", &[]) {
            let (tid, aid, mode, a_status, a_task_id) = (row["id"].as_i64().unwrap_or(0), row["agent_id"].as_i64().unwrap_or(0), s(&row["mode"]), s(&row["a_status"]), row["a_task_id"].as_i64().unwrap_or(0));
            let is_live = live.contains(&aid) && a_task_id == tid;
            let should_heal = tid > 0 && self.unresolved_deps(&self.task_deps(&row)).is_empty() && !self.has_unanswered_owner_messages(tid, aid) && match mode.as_str() {
                "checklist" => true,
                "external" => a_status != "working" || (a_task_id > 0 && a_task_id != tid) || self.db.get("select 1 from tasks n where n.agent_id=? and n.id!=? and n.status!='dropped' and coalesce(n.assignee,'agent')!='owner' and (n.status in ('working','open','needs','waiting_on') or n.id>?) limit 1", args!(aid, tid, tid)).is_some(),
                _ => !is_live && (a_status != "working" || (a_task_id > 0 && a_task_id != tid) || (aid > 0 && self.db.get("select 1 from tasks c where c.agent_id=? and c.id!=? and coalesce(c.mode,'worker')='checklist' and c.status!='dropped' limit 1", args!(aid, tid)).is_some())),
            };
            if should_heal { self.heal_task_done(&row, &mut healed_ids); }
        }
        self.db.run("update tasks set status='idle' where status='working' and coalesce(mode,'worker')!='checklist' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') and coalesce(updated,at,0)<? and agent_id in (select id from agents where status='idle')", args!(ts - 120_000));
        self.db.run(
            "update agents set task_id=coalesce((select t.id from tasks t where t.agent_id=agents.id and t.status='working' and coalesce(t.assignee,'agent')!='owner' order by t.id desc limit 1), task_id) where status='working' and exists (select 1 from tasks where id=agents.task_id and status in ('done','dropped','needs','waiting_on'))",
            &[],
        );
        for a in self.db.all("select a.id, (select status from tasks where id=a.task_id) as t_status from agents a where a.status='working' and exists (select 1 from tasks where id=a.task_id and status in ('done','dropped','needs','waiting_on')) and not exists (select 1 from tasks where agent_id=a.id and status='working' and coalesce(assignee,'agent')!='owner')", &[]) {
            let aid = a["id"].as_i64().unwrap_or(0);
            if aid <= 0 || live.contains(&aid) { continue; }
            self.db.run("update agents set status=? where id=?", args!(if s(&a["t_status"]) == "done" { "done" } else { "idle" }, aid));
        }
        for row in self.db.all("select t.id, t.agent_id, coalesce(t.completed_at,0) as completed_at, trim(coalesce(t.outcome,'')) as outcome, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t join agents a on a.id=t.agent_id left join tasks pt on pt.id=a.task_id where t.status='working' and coalesce(t.mode,'worker')='checklist' and coalesce(t.assignee,'agent')!='owner' and (a.status='done' or pt.status in ('done','needs','dropped','idle'))", &[]) {
            let (tid, aid) = (row["id"].as_i64().unwrap_or(0), row["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 || live.contains(&aid) || self.has_active_checklist_subagent(tid, ts) { continue; }
            if row["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&row["outcome"]).is_empty() && self.unresolved_deps(&self.task_deps(&row)).is_empty() { self.heal_task_done(&row, &mut healed_ids); }
            else { self.db.run("update tasks set status='idle' where id=?", args!(tid)); }
        }
        for t in self.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.mode,'worker') as mode, coalesce(t.completed_at,0) as completed_at, coalesce(t.updated,0) as updated, coalesce(t.reviewed_at,0) as reviewed_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t left join requests r on r.id=t.request_id where ((t.status in ('idle','queued') and (coalesce(t.completed_at,0)>0 or (coalesce(t.mode,'worker')!='checklist' and not exists (select 1 from tasks c where c.agent_id=t.agent_id and c.id!=t.id and c.mode='checklist' and c.status!='dropped'))) and coalesce(t.progress,'')!='Paused by owner.' and trim(coalesce(t.outcome,''))!='') or (t.status='waiting_on' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='')) and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=? and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?", args!(ts, ts)) {
            let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 || !self.unresolved_deps(&self.task_deps(&t)).is_empty() { continue; }
            let has_open_children = if s(&t["mode"]) == "checklist" { self.has_active_checklist_subagent(tid, ts) } else { !self.is_subagent_task(aid, tid) && (!self.non_done_child_subagents(tid, aid, false).is_empty() || self.session_subagent_counts(tid).0 > 0) };
            if !has_open_children && !self.has_unanswered_owner_messages(tid, aid) { self.heal_task_done(&t, &mut healed_ids); }
        }
        for t in self.db.all("select t.id, t.agent_id, coalesce(t.outcome,'') as outcome, coalesce(t.completed_at,0) as completed_at from tasks t join agents a on a.id=t.agent_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and a.status='done'", &[]) {
            let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 || live.contains(&aid) || self.has_unanswered_owner_messages(tid, aid) { continue; }
            let open_ck = self.db.get("select count(*) as n from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and status not in ('done','dropped')", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
            let last_done = self.db.get("select coalesce(nullif(trim(progress),''), nullif(trim(outcome),''), title) as p from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and status='done' order by id desc limit 1", args!(aid)).map(|r| s(&r["p"])).unwrap_or_default();
            let already_completed = t["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&t["outcome"]).trim().is_empty();
            if already_completed || (open_ck == 0 && (!last_done.is_empty() || !s(&t["outcome"]).trim().is_empty())) {
                let p = if !last_done.is_empty() { short(&last_done, 240) } else { format!("[done] {}", short(s(&t["outcome"]).trim(), 230)) };
                self.db.run("update tasks set status='done', needs_kind='', why=null, need=null, progress=?, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end where id=?", args!(p, ts, tid));
                healed_ids.push(tid);
            } else { self.db.run("update tasks set status='idle', progress=case when progress like '[blocked]%' or lower(progress) like 'waiting%' then '' else progress end where id=?", args!(tid)); }
        }
        for q in self.db.all("select t.id, t.agent_id, coalesce(t.resume_at,0) as resume_at, coalesce(t.completed_at,0) as completed_at, trim(coalesce(t.outcome,'')) as outcome, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce((select json_extract(r.context,'$.run_at') from requests r where r.id=t.request_id),0) as integer) as run_at from tasks t join agents a on a.id=t.agent_id where t.status='queued' and a.status in ('idle','done') and coalesce(t.updated,t.at,0)<?", args!(ts - 300_000)) {
            let (tid, aid) = (q["id"].as_i64().unwrap_or(0), q["agent_id"].as_i64().unwrap_or(0));
            if live.contains(&aid) || q["resume_at"].as_i64().unwrap_or(0) > ts || q["run_at"].as_i64().unwrap_or(0) > ts || !self.unresolved_deps(&self.task_deps(&q)).is_empty() { continue; }
            if q["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&q["outcome"]).is_empty() {
                self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where id=?", args!(tid));
                healed_ids.push(tid);
            } else {
                self.db.run("update tasks set status='idle' where id=?", args!(tid));
            }
        }
        healed_ids.sort_unstable();
        healed_ids.dedup();
        if !healed_ids.is_empty() {
            for tid in healed_ids { self.unblock_dependents(tid); }
            self.bump();
        } else if deps_pruned {
            self.bump();
        }
        if self.reconcile_subagent_task_parity() { self.bump(); }
        self.db.run(
            "update approvals set status='expired', decided_at=? where status='pending' and task_id>0 and exists (select 1 from tasks where id=approvals.task_id and status in ('done','dropped'))",
            args!(ts),
        );
        for a in self.db.all("select id, tool, detail, summary from approvals where status='pending' and action in ('destructive_shell','outbound_message','restart_hive')", &[]) {
            let (id, tool, det, sum) = (s(&a["id"]), s(&a["tool"]), s(&a["detail"]), s(&a["summary"]));
            match Self::classify_one_way_door(&tool, &json!({"command": det})) {
                None => { self.db.run("update approvals set status='dismissed', decided_at=? where id=? and status='pending'", args!(ts, id)); }
                Some((_, next)) if next != sum => { self.db.run("update approvals set summary=? where id=? and status='pending'", args!(next, id)); }
                _ => {}
            }
        }
    }

    /// Restarts the server now, or right after the planning turn in flight has saved its reply.
    pub(crate) fn can_auto_update(&self) -> bool {
        !self.planning.load(Ordering::SeqCst) && self.running.lock().unwrap().is_empty()
    }

    pub(crate) fn restart_after_turn(&self) -> bool {
        self.pending_restart.store(true, Ordering::SeqCst);
        if self.planning.load(Ordering::SeqCst) {
            return true;
        }
        if self.pending_restart.swap(false, Ordering::SeqCst) {
            crate::vm::restart_server();
        }
        false
    }

    fn pause_orphaned_worker(self: &Arc<Self>, agent: i64, task: i64, why: &str, need: &str) {
        let ts = now();
        let is_sub = self.is_subagent_task(agent, task) || self.owning_lead_task_for(task, agent).is_some();
        self.db.run(
            "update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
            args!(why, need, format!("[needs] {}", short(why, 220)), ts, task),
        );
        self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent));
        self.db.run(
            "update tasks set status=case when coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='' then 'done' else 'idle' end, needs_kind=case when coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='' then '' else needs_kind end where agent_id=? and coalesce(mode,'worker')='checklist' and status='working'",
            args!(agent),
        );
        self.close_agent_tabs(task, "orphaned_worker");
        self.close_agent_tabs_for_agent(agent, "orphaned_worker", false);
        self.nudges.lock().unwrap().remove(&agent);
        if is_sub {
            self.log(agent, task, 0, "handoff", &format!("Orphaned subagent routed to lead agent: {why}"));
            self.notify_parent_subagent_paused(task, "error", why, need);
        } else {
            self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
        }
        self.bump();
    }

    pub(crate) fn active_subagents_for_agent(&self, aid: i64) -> i64 {
        if aid <= 0 { return 0; }
        self.db.get("select count(*) as n from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where agent_id=?1)", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0)
    }

    pub(crate) fn agent_checklist_rows(&self, aid: i64, exclude_tid: i64, include_open: bool) -> Vec<Value> {
        let st_sql = if include_open { "t.status in ('working','open')" } else { "t.status='working'" };
        let ord_sql = if include_open { "case t.status when 'working' then 0 else 1 end, t.id asc limit 12" } else { "coalesce(nullif(t.started_at,0), t.at, 0) asc, t.id asc" };
        self.db.all(&format!("select t.id, t.title, t.status, coalesce(t.at,0) as at, coalesce(t.started_at,0) as started_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.phase_changed_at,0) as phase_changed_at, coalesce((select max(at) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge')), 0) as last_log_at, coalesce((select count(*) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge')), 0) as work_logs from tasks t where t.agent_id=? and t.id!=? and {st_sql} and coalesce(t.mode,'worker')='checklist' and coalesce(t.assignee,'agent')!='owner' and not (coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='') order by {ord_sql}"), args!(aid, exclude_tid))
    }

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
        for r in rows {
            if working_cnt <= cap { break; }
            let stid = r["id"].as_i64().unwrap_or(0);
            if stid <= 0 || exclude.contains(&stid) || self.has_active_checklist_subagent(stid, ts) { continue; }
            self.demote_working_row_to_open(&r, ts);
            out.push(stid);
            working_cnt -= 1;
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
        let canon = super::project_lead::canonical_project_slug(self, &proj);
        if !super::project_lead::is_named_project(&canon) { return false; }
        self.db.get(
            "select coalesce(lead_agent_id,0) as laid from projects where lower(slug)=lower(?) and coalesce(status,'active')!='archived'",
            args!(&canon),
        ).and_then(|r| r["laid"].as_i64()).is_some_and(|lead_aid| lead_aid > 0 && lead_aid != aid)
    }

    fn superseded_by_task_id(outcome: &str) -> Option<i64> {
        let rest = outcome.trim().strip_prefix("Superseded by task #")?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<i64>().ok().filter(|&n| n > 0)
    }

    fn reconcile_dropped_deps(self: &Arc<Self>, t: &Value, deps: &[i64], dropped: &[(i64, String, String, String, String)]) -> (Vec<i64>, String) {
        let (tid, aid, proj, st_now, title) = (
            t["id"].as_i64().unwrap_or(0),
            t["agent_id"].as_i64().unwrap_or(0),
            s(&t["project"]),
            s(&t["status"]),
            s(&t["title"]),
        );
        let ts = now();
        let mut replacements: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
        let mut non_superseded: Vec<&(i64, String, String, String, String)> = Vec::new();
        for item in dropped {
            let (dep_id, _, outcome, _, _) = item;
            if let Some(new_id) = Self::superseded_by_task_id(outcome) {
                let valid = new_id != tid
                    && self.db.get("select 1 from tasks where id=? and status!='dropped'", args!(new_id)).is_some()
                    && !self.has_dep_cycle(tid, &[new_id]);
                if valid {
                    replacements.insert(*dep_id, new_id);
                    continue;
                }
            }
            non_superseded.push(item);
        }
        if non_superseded.is_empty() && !replacements.is_empty() {
            let mut next_deps: Vec<i64> = Vec::with_capacity(deps.len());
            for &d in deps {
                let eff = replacements.get(&d).copied().unwrap_or(d);
                if eff > 0 && eff != tid && !next_deps.contains(&eff) { next_deps.push(eff); }
            }
            let (dep_primary, dep_json) = (next_deps.first().copied().unwrap_or(0), if next_deps.is_empty() { String::new() } else { json!(next_deps).to_string() });
            let rem_unresolved = self.unresolved_deps(&next_deps);
            let next_prog = self.dep_wait_label(&rem_unresolved, &proj).unwrap_or_default();
            self.db.run(
                "update tasks set depends_on=?, depends_on_json=?, progress=case when ?!='' then ? else progress end, updated=? where id=?",
                args!(dep_primary, dep_json, next_prog.clone(), next_prog, ts, tid),
            );
            self.bump();
            return (next_deps, st_now);
        }
        let dep_titles: Vec<String> = non_superseded.iter().map(|(_, dt, _, _, _)| if dt.trim().is_empty() { "prerequisite task".into() } else { short(dt.trim(), 72) }).collect();
        let should_cascade_drop = non_superseded.iter().any(|(_, _, outcome, progress, assignee)| {
            assignee.eq_ignore_ascii_case("owner") || {
                let low = format!("{} {}", outcome, progress).to_ascii_lowercase();
                low.contains("archived") || low.contains("archive") || low.contains("canceled by owner") || low.contains("cancelled by owner")
            }
        });
        if should_cascade_drop {
            let note = format!("Dropped because prerequisite ({}) was dropped/archived without completing.", dep_titles.join(", "));
            self.db.run(
                "update tasks set status='dropped', outcome='', progress=?, needs_kind='', why=null, need=null, updated=? where id=? and status not in ('done','dropped')",
                args!(short(&note, 240), ts, tid),
            );
            let notice = json!({"kind":"scheduler_notice","internal":true,"event":"dropped_prereq_cascaded","task_id":tid,"title":short(title.trim(), 80),"dropped":dep_titles}).to_string();
            self.log(aid, tid, 0, "scheduler_notice", &notice);
            self.bump();
            return (deps.to_vec(), "dropped".into());
        }
        let why = format!("Prerequisite ({}) was dropped without completing.", dep_titles.join(", "));
        let need = "Prerequisite was dropped without completing — confirm whether to drop or run anyway";
        self.db.run(
            "update tasks set status='needs', needs_kind='owner', needs_is_error=0, why=?, need=?, progress=?, updated=? where id=? and status not in ('done','dropped','needs')",
            args!(short(&why, 300), need, format!("[needs] {need}"), ts, tid),
        );
        let notice = json!({"kind":"scheduler_notice","internal":true,"event":"dropped_prereq_paused","task_id":tid,"title":short(title.trim(), 80),"dropped":dep_titles}).to_string();
        self.log(aid, tid, 0, "scheduler_notice", &notice);
        self.bump();
        (deps.to_vec(), "needs".into())
    }

    pub(crate) fn check_mac_vitals_failover(self: &Arc<Self>) -> Vec<i64> {
        let rows = self.db.all("select t.id, r.context from tasks t join requests r on r.id=t.request_id where t.status in ('working','open','queued') and coalesce(t.mode,'worker')!='checklist' and instr(coalesce(r.context,''), 'auto_failover')>0 order by t.id", &[]);
        let is_eligible = |raw: &str| serde_json::from_str::<Value>(raw).ok().is_some_and(|c| (s(&c["execution_target"]).eq_ignore_ascii_case("mac") || s(&c["edit_on_device"]).eq_ignore_ascii_case("mac")) && c["auto_failover"].as_bool() == Some(true));
        let cands: Vec<i64> = rows.into_iter().filter_map(|r| (is_eligible(&s(&r["context"]))).then(|| r["id"].as_i64().filter(|&id| id > 0)).flatten()).collect();
        #[cfg(not(test))]
        {
            let mut g = self.sent_ids.lock().unwrap();
            if g.get("mac_vitals_failover").is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(20)) { return Vec::new(); }
            g.insert("mac_vitals_failover".into(), (std::time::Instant::now(), Value::Null));
        }
        let Some(reason) = self.mac_failover_reason() else {
            let _ = self.restore_mac_tasks_on_wake();
            return Vec::new();
        };
        if cands.is_empty() { return Vec::new(); }
        let (msg, mut moved) = (format!("Automatic vitals failover: {reason}"), Vec::new());
        for tid in cands {
            if self.db.get("select r.context from tasks t join requests r on r.id=t.request_id where t.id=?", args!(tid)).is_some_and(|r| is_eligible(&s(&r["context"]))) && self.handoff_task_node_auto_failover(tid, "mac", &msg).is_ok() { moved.push(tid); }
        }
        moved
    }

    pub fn tick(self: &Arc<Self>) {
        self.reconcile_statuses();
        self.demote_stale_working_tasks();
        let _ = self.reconcile_subagent_task_parity();
        self.sweep_terminal_agent_tabs();
        let _ = self.check_mac_vitals_failover();
        let stale_ext = now() - 600_000;
        let stale_done: Vec<i64> = self.db.all("select id from tasks where status='working' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='' and agent_id in (select id from agents where kind='claude' and coalesce(updated,at,0)<?)", args!(stale_ext))
            .into_iter().filter_map(|r| r["id"].as_i64()).filter(|&id| id > 0).collect();
        if !stale_done.is_empty() {
            self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where status='working' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='' and agent_id in (select id from agents where kind='claude' and coalesce(updated,at,0)<?)", args!(stale_ext));
            for tid in stale_done { self.unblock_dependents(tid); }
        }
        self.db.run("update tasks set status='idle', updated=? where status='working' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') and agent_id in (select id from agents where kind='claude' and coalesce(updated,at,0)<?)", args!(now(), stale_ext));
        self.db.run("update agents set status='idle' where kind='claude' and status='working' and coalesce(updated,at,0)<?", args!(stale_ext));
        self.db.run("update tasks set status='dropped', updated=? where status='idle' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') and coalesce(updated,at,0)<?", args!(now(), now() - 7 * 86_400_000));

        let bp_defer = self.backpressure_deferred();
        let mut woken_agents = std::collections::HashSet::<i64>::new();
        for t in self.db.all("select t.id, t.agent_id, t.title, coalesce(t.project,'') as project, coalesce(t.progress,'') as progress, t.status, coalesce(t.mode,'worker') as mode, coalesce(t.assignee,'agent') as assignee, coalesce(t.resume_at,0) as resume_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id, coalesce(r.node,'') as req_node from tasks t left join requests r on r.id=t.request_id where t.status in ('open','queued','waiting_on') order by t.id", &[]) {
            let id = t["id"].as_i64().unwrap_or(0);
            let is_remediation = s(&t["req_node"]) == "vitals";
            let mut deps = self.task_deps(&t);
            let mut st_now = s(&t["status"]);
            let mut dropped_deps: Vec<(i64, String, String, String, String)> = Vec::new();
            for &dep in &deps {
                let Some(dr) = self.db.get("select status, coalesce(title,'') as title, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress, coalesce(assignee,'agent') as assignee from tasks where id=?", args!(dep)) else { continue };
                if s(&dr["status"]) == "dropped" {
                    dropped_deps.push((dep, s(&dr["title"]), s(&dr["outcome"]), s(&dr["progress"]), s(&dr["assignee"])));
                }
            }
            if !dropped_deps.is_empty() {
                let (kept, next_st) = self.reconcile_dropped_deps(&t, &deps, &dropped_deps);
                deps = kept;
                st_now = next_st;
                if matches!(st_now.as_str(), "needs" | "dropped") { continue; }
            }
            let mut wait_dep = false;
            for dep in deps {
                let st = self.db.get("select status from tasks where id=?", args!(dep)).map(|r| s(&r["status"])).unwrap_or_default();
                if st != "done" { wait_dep = true; break; }
            }
            if wait_dep { continue; }
            if s(&t["assignee"]) == "owner" {
                if st_now == "waiting_on" { self.db.run("update tasks set status='open', updated=? where id=?", args!(now(), id)); self.bump(); }
                continue;
            }
            let parent_tid = t["parent_task_id"].as_i64().unwrap_or(0);
            let run_at = t["run_at"].as_i64().unwrap_or(0);
            let resume_at = t["resume_at"].as_i64().unwrap_or(0);
            let aid = t["agent_id"].as_i64().unwrap_or(0);
            let can_start_queued = matches!(st_now.as_str(), "queued" | "waiting_on") && run_at <= now() && resume_at <= now() && (parent_tid > 0 || (st_now == "queued" && run_at > 0)) && s(&t["progress"]) != "Paused by owner.";
            if can_start_queued && parent_tid > 0 && aid > 0 {
                if bp_defer && !is_remediation && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
                if crate::db::catchup_view::backing_target_has_unmet_deps(self, id) { continue; }
                let ro = self.is_readonly_subagent_task(id);
                if self.session_subagent_pool_counts(parent_tid).running_for(ro) < SubagentPoolCounts::cap_for(ro) {
                    let _ = self.resume_task(id);
                } else if st_now == "waiting_on" {
                    self.db.run("update tasks set status='queued', progress='', updated=? where id=? and status='waiting_on'", args!(now(), id));
                    self.bump();
                }
                continue;
            }
            if st_now == "waiting_on" && aid > 0 && (s(&t["mode"]) == "checklist" || s(&t["mode"]) == "external") {
                if self.is_retired_project_agent(aid, &s(&t["project"]), parent_tid > 0 || s(&t["mode"]) == "subagent") { continue; }
                let ts = now();
                if run_at > ts {
                    self.db.run("update tasks set status='queued', updated=? where id=? and status='waiting_on'", args!(ts, id));
                    self.bump();
                    continue;
                }
                let ag = self.db.get("select status, kind, coalesce(role,'') as role from agents where id=?", args!(aid));
                let a_status = ag.as_ref().map(|r| s(&r["status"])).unwrap_or_default();
                let is_ext = ag.as_ref().is_some_and(|r| s(&r["kind"]) == "claude" || s(&r["role"]) == "external");
                let agent_working = a_status == "working" || self.running.lock().unwrap().contains_key(&aid);
                let working_now = self.db.get("select count(*) as n from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='working'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0).max(0) as usize;
                let next_st = if agent_working && working_now < self.checklist_working_cap(aid) { "working" } else { "open" };
                self.db.run(
                    "update tasks set status=?, progress=case when lower(coalesce(progress,'')) like 'waiting%' then '' else progress end, started_at=case when ?='working' and coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=? and status='waiting_on'",
                    args!(next_st, next_st, ts, ts, id),
                );
                self.log(aid, id, 0, "hive", &format!("All prerequisites completed — task #{id} unblocked ({next_st})."));
                if !agent_working && !is_ext && matches!(a_status.as_str(), "idle" | "done") && resume_at <= ts {
                    let has_active = self.db.get("select 1 from tasks where agent_id=? and status in ('working','needs') and coalesce(assignee,'agent')!='owner' limit 1", args!(aid)).is_some();
                    if !has_active && !self.has_active_or_pending_subagent_for_target(id) && woken_agents.insert(aid) {
                        let _ = self.message_task(id, 0, &format!("Prerequisites completed — task #{id} is now unblocked and ready."), "hive-dependency");
                    }
                }
                self.bump();
                continue;
            }
            if (matches!(st_now.as_str(), "open" | "waiting_on") || can_start_queued) && aid <= 0 && s(&t["mode"]) != "checklist" && s(&t["progress"]) != "Paused by owner." {
                if run_at > now() { self.db.run("update tasks set status='queued', agent_id=null, updated=? where id=?", args!(now(), id)); continue; }
                if bp_defer && !is_remediation && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
                if parent_tid > 0 {
                    if crate::db::catchup_view::backing_target_has_unmet_deps(self, id) { continue; }
                    let ro = self.is_readonly_subagent_task(id);
                    let cap = SubagentPoolCounts::cap_for(ro);
                    if self.session_subagent_pool_counts(parent_tid).running_for(ro) >= cap {
                        if st_now != "queued" {
                            let lane = if ro { "reader" } else { "writer" };
                            self.db.run("update tasks set status='queued', agent_id=null, progress=?, updated=? where id=?", args!(format!("Queued for balanced concurrency ({cap}/{cap} active {lane} subagent slots in use) — starts automatically when a slot opens."), now(), id));
                            self.bump();
                        }
                        continue;
                    }
                }
                self.db.run("update tasks set status='working', agent_id=null, progress='', updated=? where id=?", args!(now(), id));
                if self.is_stub() { self.start_agent(id); } else { let me = self.clone(); std::thread::spawn(move || me.start_agent(id)); }
            }
        }
        let wake_ts = now();
        for a in self.db.all("select id from agents where coalesce(kind,'')!='claude' and coalesce(role,'')!='external' and status in ('idle','done') and exists (select 1 from tasks where id=agents.task_id and status='done') and exists (select 1 from tasks t left join requests r on r.id=t.request_id where t.agent_id=agents.id and t.status in ('queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?1 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?1 and coalesce(t.progress,'')!='Paused by owner.')", args!(wake_ts)) {
            let aid = a["id"].as_i64().unwrap_or(0);
            if aid <= 0 || self.is_agent_running(aid) { continue; }
            for t in self.db.all("select t.id, coalesce(t.project,'') as project, coalesce(t.mode,'worker') as mode, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(r.node,'') as req_node, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id from tasks t left join requests r on r.id=t.request_id where t.agent_id=?1 and t.status in ('queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?2 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?2 and coalesce(t.progress,'')!='Paused by owner.' order by t.id", args!(aid, wake_ts)) {
                if self.is_retired_project_agent(aid, &s(&t["project"]), t["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&t["mode"]) == "subagent") { continue; }
                if bp_defer && s(&t["req_node"]) != "vitals" && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
                if self.unresolved_deps(&self.task_deps(&t)).is_empty() { self.start_agent(t["id"].as_i64().unwrap_or(0)); break; }
            }
        }
        self.wake_idle_lead_checklists(wake_ts, bp_defer, &mut woken_agents);
        for t in self.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, coalesce(t.mode,'worker') as mode, coalesce((select r.node from requests r where r.id=t.request_id),'') as req_node, cast(coalesce((select json_extract(r.context,'$.parent_task_id') from requests r where r.id=t.request_id),0) as integer) as parent_task_id from tasks t where t.status='queued' and coalesce(t.resume_at,0)>0 and t.resume_at<=?", args!(now())) {
            let (id, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if self.is_retired_project_agent(aid, &s(&t["project"]), t["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&t["mode"]) == "subagent") { continue; }
            if bp_defer && s(&t["req_node"]) != "vitals" && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
            self.db.run("update tasks set resume_at=0, needs_is_error=0, needs_kind='' where id=?", args!(id));
            let _ = self.message_task(id, 0, "Scheduled retry/quota resume time reached — continue right where you left off.", "hive");
        }
        let rep_now = now();
        for t in self.db.all(
            "select t.id, coalesce(t.project,'') as project, coalesce(t.agent_id,0) as agent_id, t.every, cast(coalesce(json_extract(r.context,'$.repeat_every_mins'),0) as integer) as repeat_mins, coalesce(r.node,'') as req_node from tasks t left join requests r on r.id=t.request_id where t.status='done' and coalesce(t.mode,'worker')!='checklist' and (t.every>0 or cast(coalesce(json_extract(r.context,'$.repeat_every_mins'),0) as integer)>0) and t.updated<=?-case when cast(coalesce(json_extract(r.context,'$.repeat_every_mins'),0) as integer)>0 then cast(json_extract(r.context,'$.repeat_every_mins') as integer)*60000 else t.every*3600000 end",
            args!(rep_now),
        ) {
            if bp_defer && s(&t["req_node"]) != "vitals" && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
            let (id, aid, every, rm) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["every"].as_i64().unwrap_or(0), t["repeat_mins"].as_i64().unwrap_or(0));
            if self.is_retired_project_agent(aid, &s(&t["project"]), false) { continue; }
            if aid > 0 && (self.is_agent_running(aid) || self.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working")) {
                continue;
            }
            // Always advance `tasks.updated` (preserving `reviewed_at` if already read) BEFORE firing
            // so a repeating task triggers at most once per interval even when `message_task` returns
            // `Ok(())` without changing `status` away from `'done'`.
            let bt = now();
            self.db.run("update tasks set reviewed_at=case when coalesce(reviewed_at,0)>0 and reviewed_at>=coalesce(updated,0) then ? else reviewed_at end, updated=? where id=?", args!(bt, bt, id));
            let cad = if rm > 0 { format!("{rm}m") } else { format!("{every}h") };
            if let Err(e) = self.message_task(
                id,
                0,
                &format!("Time for this task's next run (repeats every {cad}): do it again."),
                "hive",
            ) {
                eprintln!("couldn't repeat task {id}: {e}");
            }
        }
        self.sweep_unseen_native_steers();
        if !self.is_stub() && !bp_defer {
            for t in self.db.all("select t.id, t.agent_id from tasks t join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status='idle' and coalesce(t.mode,'worker') not in ('checklist','external') and coalesce(t.progress,'')!='Paused by owner.' and coalesce(t.completed_at,0)=0 and coalesce(t.assignee,'agent')!='owner' and coalesce(t.updated,t.at,0)<=? and a.kind!='claude' and coalesce(a.role,'')!='external' and (coalesce(a.role,'')='subagent' or cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)>0)", args!(now() - 120_000)) {
                let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
                if tid <= 0 || aid <= 0 || self.is_agent_running(aid) { continue; }
                let next_n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(aid).or_insert(0); if *c < 2 { *c += 1; Some(*c) } else { None } };
                if let Some(n) = next_n {
                    let _ = self.message_task(tid, 0, "Resuming stranded idle subagent — finish your scoped work or end_task clearly.", "hive");
                    self.nudges.lock().unwrap().entry(aid).and_modify(|c| *c = (*c).max(n)).or_insert(n);
                } else {
                    self.escalate_stranded_idle_subagent(aid, tid);
                }
            }
        }
        const ORPHAN_MS: i64 = 120_000;
        let t_now = now();
        for t in self.db.all(
            "select t.id, t.agent_id, t.title, coalesce(t.updated,t.at,0) as last_act from tasks t join agents a on a.id=t.agent_id where t.status='working' and coalesce(t.mode,'worker') not in ('checklist','external') and a.task_id=t.id and a.kind!='claude' and coalesce(a.role,'')!='external' and coalesce(t.updated,t.at,0)<=?",
            args!(t_now - ORPHAN_MS),
        ) {
            let (id, aid, last_act) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["last_act"].as_i64().unwrap_or(0));
            if self.running.lock().unwrap().contains_key(&aid) {
                if t_now - last_act >= STALL_MS {
                    let (title, mins) = (s(&t["title"]), ((t_now - last_act).max(0) / 60_000).max(1));
                    if !self.notify_parent_subagent_stall(id, aid, mins, &title) { self.note_stalled_worker_without_planner(id, aid, mins, &title, t_now); }
                }
                continue;
            }
            let attempts = {
                let mut m = self.nudges.lock().unwrap();
                let c = m.entry(aid).or_insert(0);
                *c += 1;
                *c
            };
            if attempts == 1 {
                self.db.run("update tasks set updated=? where id=?", args!(t_now, id));
                self.log(aid, id, 0, "hive", "Recovered orphaned worker after unexpected interruption.");
                self.spawn_turn(aid, format!("Hive recovered this session after an unexpected worker interruption. Check saved state and continue.{}", ops::active_children_resume_note(self, id, aid)));
            } else {
                self.pause_orphaned_worker(
                    aid,
                    id,
                    "Worker stopped unexpectedly and is no longer running.",
                    "Reply to resume or drop this session.",
                );
            }
        }
        self.tick_object_triggers();
    }

    pub fn tick_object_triggers(self: &Arc<Self>) {
        let t_now = now();
        for o in self.db.all("select id, scope, title, when_json, check_cmd, data_json, updated from objects where status='open' and trim(check_cmd)!='' limit 20", &[]) {
            let w: Value = serde_json::from_str(&s(&o["when_json"])).unwrap_or(json!({}));
            let interval_ms = w["interval_sec"].as_i64().unwrap_or(300).clamp(30, 86_400) * 1000;
            if t_now - o["updated"].as_i64().unwrap_or(0) < interval_ms {
                continue;
            }
            let cwd = w["folder"].as_str().map(std::path::PathBuf::from).filter(|p| p.is_dir())
                .or_else(|| self.repo.clone())
                .unwrap_or_else(|| self.state.clone());
            let (oid, cmd, title) = (o["id"].as_i64().unwrap_or(0), s(&o["check_cmd"]), s(&o["title"]));
            let mut data: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or(json!({}));
            match hive_protocol::rules::run_check_cmd(&cmd, &cwd, 20) {
                Ok(()) => {
                    data["last_status"] = json!("pass");
                    data["last_error"] = json!("");
                }
                Err(err) => {
                    let prev = s(&data["last_error"]);
                    let short_err = short(&err, 300);
                    data["last_status"] = json!("fail");
                    data["last_error"] = json!(short_err.clone());
                    if w["on_fail_task"].as_bool().unwrap_or(false) && prev != short_err {
                        let _ = self.start_direct_session(&json!({"node": "trigger", "prompt": format!("Watch trigger #{oid} ({title}) failed (`{cmd}`): {short_err}")}));
                    }
                }
            }
            self.db.run("update objects set data_json=?, updated=? where id=?", args!(data.to_string(), t_now, oid));
        }
    }

    pub(crate) fn resume_working(self: &Arc<Self>) {
        let ts = now();
        for a in self.db.all("select a.id, coalesce((select t.id from tasks t where t.agent_id=a.id and t.status='working' and coalesce(t.mode,'worker')!='external' and coalesce(t.progress,'')!='Paused by owner.' order by case when t.id=a.task_id then 0 else 1 end, t.id desc limit 1), a.task_id) as eff_tid, coalesce(a.task_id,0) as root_tid from agents a where a.kind!='claude' and coalesce(a.role,'')!='external' and a.status='working' and coalesce(a.task_id,0)>0 and not exists (select 1 from tasks t where t.id=a.task_id and (t.status='dropped' or coalesce(t.progress,'')='Paused by owner.'))", &[]) {
            let (aid, eff_tid, root_tid) = (a["id"].as_i64().unwrap_or(0), a["eff_tid"].as_i64().unwrap_or(0), a["root_tid"].as_i64().unwrap_or(0));
            let tid = if eff_tid > 0 { eff_tid } else { root_tid };
            if aid <= 0 || tid <= 0 || self.running.lock().unwrap().contains_key(&aid) { continue; }
            if self.db.get("select 1 from log where agent_id=?1 and who='hive' and text='Paused by owner.' and id>coalesce((select max(id) from log where agent_id=?1 and who in ('owner','agent','model input')),0) limit 1", args!(aid)).is_some() {
                self.db.run("update agents set status='idle', updated=? where id=? and status='working'", args!(ts, aid)); continue;
            }
            self.db.run("update agents set updated=? where id=?", args!(ts, aid));
            self.db.run("update tasks set updated=?1 where (id=?2 or id=?3) and status='working'", args!(ts, tid, root_tid));
            self.nudges.lock().unwrap().remove(&aid);
            if self.drain_queued_messages(aid, tid) { continue; }
            let pending = self.pending_unanswered_owner_message(aid, tid);
            let kids = ops::active_children_resume_note(self, tid, aid);
            let prompt = if pending.trim().is_empty() { format!("Hive restarted while you were working. Carry on with your task.{kids}") } else { format!("Hive restarted while you were working. Handle this unanswered owner message right away: {}{kids}", short(pending.trim(), 1200)) };
            self.spawn_turn(aid, prompt);
        }
        self.sweep_unseen_native_steers();
        for q in self.db.all("select id, need from tasks where status='queued' and need like '%(at:%)'", &[]) {
            let tid = q["id"].as_i64().unwrap_or(0);
            if let Some(ts) = s(&q["need"]).split("(at:").nth(1).and_then(|r| r.split(')').next()).and_then(|n| n.parse::<i64>().ok()) {
                let rem = ((ts - now()).max(5_000) / 1000) as u64;
                self.schedule_quota_resume(tid, rem);
            }
        }
    }

    pub fn parse_depends_on(v: &Value) -> Vec<i64> {
        let mut out = Vec::new();
        let mut push = |n: i64| { if n > 0 && !out.contains(&n) { out.push(n); } };
        if let Some(n) = v.as_i64() {
            push(n);
        } else if let Some(arr) = v.as_array() {
            for item in arr { if let Some(n) = item.as_i64() { push(n); } }
        } else if let Some(raw) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
                for n in Self::parse_depends_on(&parsed) { push(n); }
            } else {
                for tok in raw.split([',', ' ']) { if let Ok(n) = tok.trim().parse::<i64>() { push(n); } }
            }
        }
        out
    }

    pub(crate) fn task_deps(&self, row: &Value) -> Vec<i64> {
        let mut deps = Self::parse_depends_on(&row["depends_on"]);
        for n in Self::parse_depends_on(&row["depends_on_json"]) {
            if n > 0 && !deps.contains(&n) { deps.push(n); }
        }
        deps
    }

    pub(crate) fn unresolved_deps(&self, deps: &[i64]) -> Vec<i64> {
        deps.iter().copied().filter(|&d| {
            self.db.get("select status from tasks where id=?", args!(d)).map(|r| s(&r["status"])).unwrap_or_default() != "done"
        }).collect()
    }

    pub(crate) fn dep_wait_label(&self, blocked_by: &[i64], task_project: &str) -> Option<String> {
        if blocked_by.is_empty() { return None; }
        let titles: Vec<String> = blocked_by.iter().filter_map(|&d| {
            self.db.get("select title, coalesce(project,'') as project from tasks where id=?", args!(d)).and_then(|r| {
                let title = short(s(&r["title"]).trim(), 48);
                if title.is_empty() { return None; }
                let dp = s(&r["project"]).trim().to_string();
                if !dp.is_empty() && (task_project.trim().is_empty() || !dp.eq_ignore_ascii_case(task_project.trim())) {
                    Some(format!("[{}] {title}", short(&dp, 24)))
                } else {
                    Some(title)
                }
            })
        }).collect();
        if titles.is_empty() { return Some("Waiting on prerequisite task".into()); }
        Some(if titles.len() == 1 { format!("Waiting on {}", titles[0]) } else { format!("Waiting on {} (+{} more)", titles[0], titles.len() - 1) })
    }

    pub(crate) fn has_dep_cycle(&self, task_id: i64, candidate_deps: &[i64]) -> bool {
        if task_id <= 0 {
            return false;
        }
        let targets = self.raw_assigned_target_tasks(task_id);
        let (mut seen, mut stack) = (std::collections::HashSet::new(), candidate_deps.to_vec());
        while let Some(cur) = stack.pop() {
            if cur == task_id || targets.contains(&cur) {
                return true;
            }
            if cur <= 0 || !seen.insert(cur) {
                continue;
            }
            if let Some(row) = self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(cur)) {
                stack.extend(self.task_deps(&row));
            }
        }
        false
    }

    pub fn update_task_depends_on(&self, task_id: i64, depends_on: &Value) -> Result<Vec<i64>, String> {
        self.update_task_depends_on_inner(task_id, depends_on, false)
    }

    pub(crate) fn update_task_depends_on_inner(&self, task_id: i64, depends_on: &Value, allow_working_subagent: bool) -> Result<Vec<i64>, String> {
        let Some(row) = self.db.get("select status, coalesce(agent_id,0) as aid from tasks where id=?", args!(task_id)) else {
            return Err(format!("No task #{task_id}."));
        };
        let deps = Self::parse_depends_on(depends_on);
        if !deps.is_empty() {
            let (st, aid) = (s(&row["status"]), row["aid"].as_i64().unwrap_or(0));
            if self.is_subagent_task(aid, task_id) && (matches!(st.as_str(), "done" | "dropped") || (!allow_working_subagent && st == "working")) {
                return Err(format!("Cannot wire dependencies onto {st} subagent #{task_id}."));
            }
            if deps.iter().any(|d| self.raw_assigned_target_tasks(task_id).contains(d)) {
                return Err(format!("Subagent #{task_id} cannot depend on its own target task."));
            }
        }
        if self.has_dep_cycle(task_id, &deps) {
            return Err(format!("Dependency cycle rejected for task #{task_id}."));
        }
        let (dep, dep_json, has_unmet) = (deps.first().copied().unwrap_or(0), if deps.is_empty() { String::new() } else { json!(deps).to_string() }, i64::from(!self.unresolved_deps(&deps).is_empty()));
        self.db.run("update tasks set depends_on=?, depends_on_json=?, status=case when ?=1 and status in ('working','open','idle') then 'waiting_on' else status end, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(dep, dep_json, has_unmet, now(), task_id));
        self.bump();
        Ok(deps)
    }

    pub fn normalize_assignee(v: &Value) -> &'static str { match v.as_str().unwrap_or("").trim().to_ascii_lowercase().as_str() { "owner" | "human" => "owner", _ => "agent" } }

    pub fn try_add_task(self: &Arc<Self>, request: i64, t: &Value) -> Result<i64, String> {
        self.try_add_task_with_batch(request, t, &[])
    }

    pub(crate) fn try_add_task_with_batch(self: &Arc<Self>, request: i64, t: &Value, skip_quote_ids: &[i64]) -> Result<i64, String> {
        let level = "normal".to_string();
        let nodes = if t["nodes"].is_array() { t["nodes"].clone() } else { json!(["vm"]) };
        let req_row = self.db.get("select agent, context from requests where id=?", args!(request));
        let req_ctx = req_row
            .as_ref()
            .and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok())
            .unwrap_or(Value::Null);
        let mode = match s(&t["mode"]).trim() { "direct" => "direct", "external" => "external", _ => "worker" };
        let ext_agent = req_row.map(|r| s(&r["agent"])).filter(|x| !x.is_empty()).or_else(|| {
            let a = s(&t["agent"]); let sess = s(&t["session"]);
            let pick = if !a.trim().is_empty() { a.trim() } else { sess.trim() };
            (!pick.is_empty()).then(|| pick.to_string())
        });
        if let Some(ref ext) = ext_agent {
            self.fence_external_session(ext)?;
        }
        let model = { let m = s(&t["model"]); if !m.trim().is_empty() { m.trim().to_string() } else { s(&req_ctx["model"]).trim().to_string() } };
        let explicit_effort = {
            let e = s(&t["effort"]);
            let raw = if !e.trim().is_empty() { e } else { s(&req_ctx["effort"]) };
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("default") { trimmed.to_string() } else { String::new() }
        };
        let effort = if !explicit_effort.is_empty() || mode == "external" {
            explicit_effort.clone()
        } else {
            let text = format!("{} {}", s(&t["title"]), s(&t["quote"]));
            let (words, low) = (text.split_whitespace().count(), text.to_ascii_lowercase());
            let complex = words >= 45 || ["refactor", "architect", "audit", "redesign", "migrate", "security", "protocol", "benchmark", "investigate"].iter().any(|k| low.contains(k));
            let quick = words <= 14 && !complex && !low.contains("fix") && !low.contains("build");
            if complex { "high".to_string() } else if quick { "low".to_string() } else { String::new() }
        };
        let prov = {
            let p = s(&t["provider"]);
            let raw = if !p.trim().is_empty() { p.trim().to_string() } else { s(&req_ctx["provider"]).trim().to_string() };
            if !raw.is_empty() { raw }
            else if mode == "external" { ext_agent.as_deref().map(Self::infer_external_provider).unwrap_or_default() }
            else if !model.is_empty() {
                let (low, base) = (model.to_ascii_lowercase(), super::strip_effort_suffix(&model.to_ascii_lowercase()).to_string());
                ["claude", "codex", "antigravity"].into_iter().find(|&p| self.raw_provider_models(p).iter().any(|m| { let ml = m.to_ascii_lowercase(); ml == low || super::strip_effort_suffix(&ml) == base })).map(String::from).unwrap_or_default()
            } else { String::new() }
        };
        let mut dep_ids = Self::parse_depends_on(&t["depends_on"]);
        for d in Self::parse_depends_on(&t["depends_on_json"]) { if d > 0 && !dep_ids.contains(&d) { dep_ids.push(d); } }
        let next_tid = self.db.get("select coalesce(max(id), 0) + 1 as n from tasks", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(1);
        if !dep_ids.is_empty() && (dep_ids.contains(&next_tid) || self.has_dep_cycle(next_tid, &dep_ids)) {
            return Err("Dependency cycle rejected in depends_on.".into());
        }
        let (every, cont, proj) = (
            t["every"].as_i64().unwrap_or(0).max(0),
            t["continue_worker"].as_i64().or_else(|| t["continue_agent"].as_i64()).unwrap_or(0).max(0),
            s(&t["project"]).trim().to_string(),
        );
        ops::touch_project(self, &proj, &nodes);
        let (assignee, raw_est, ts) = (Self::normalize_assignee(&t["assignee"]), t["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080), now());
        let est_mins = if raw_est > 0 { crate::db::timing_analytics::calibrate_estimate_mins(self, &proj, raw_est) } else if s(&t["quote"]) != "Imported session" { crate::db::timing_analytics::default_estimate_mins(self, &proj) } else { 0 };
        let (folder_norm, writes, reads) = (crate::db::canonical_folder(&s(&req_ctx["folder"])), Self::parse_footprints(&t["writes"], &crate::db::canonical_folder(&s(&req_ctx["folder"]))), Self::parse_footprints(&t["reads"], &crate::db::canonical_folder(&s(&req_ctx["folder"]))));
        let parent_tid_ctx = req_ctx["parent_task_id"].as_i64().unwrap_or(0).max(req_ctx["monitor_task"].as_i64().unwrap_or(0));
        let mut exclude_fp = Self::parse_depends_on(&req_ctx["target_tasks"]);
        if let Some(bt) = req_ctx["backing_task_id"].as_i64().filter(|&n| n > 0 && !exclude_fp.contains(&n)) { exclude_fp.push(bt); }
        if !exclude_fp.is_empty() { dep_ids.retain(|d| !exclude_fp.contains(d)); }
        let mut parent_ck_ids = std::collections::HashSet::new();
        if parent_tid_ctx > 0 {
            if !exclude_fp.contains(&parent_tid_ctx) { exclude_fp.push(parent_tid_ctx); }
            if let Some(paid) = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(parent_tid_ctx)).and_then(|r| r["aid"].as_i64()).filter(|&a| a > 0) {
                for r in self.db.all("select id, status from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and status not in ('done','dropped')", args!(paid)) {
                    if let Some(cid) = r["id"].as_i64().filter(|&n| n > 0) {
                        parent_ck_ids.insert(cid);
                        if matches!(s(&r["status"]).as_str(), "open" | "working") && !exclude_fp.contains(&cid) { exclude_fp.push(cid); }
                    }
                }
            }
        }
        let (mut auto_deps, mut defer_after_new) = (Vec::new(), Vec::new());
        if !writes.is_empty() || !reads.is_empty() {
            let aid_hint = ext_agent.as_deref().map(|a| self.agent_for_session(a, 0)).unwrap_or(0);
            let active_fps = self.active_footprints_detailed(aid_hint, &proj, &folder_norm);
            let fp_plan = self.resolve_footprint_auto_deps(next_tid, &exclude_fp, &dep_ids, &writes, &reads, &active_fps);
            auto_deps = fp_plan.auto_deps.into_iter().filter(|&ad| ad != next_tid && !parent_ck_ids.contains(&ad) && !self.has_dep_cycle(next_tid, &[ad])).collect();
            defer_after_new = fp_plan.defer_after_new.into_iter().filter(|&dt| dt != next_tid && !dep_ids.contains(&dt) && !auto_deps.contains(&dt)).collect();
            for &ad in &auto_deps { if !dep_ids.contains(&ad) { dep_ids.push(ad); } }
        }
        let (dep, dep_json) = (dep_ids.first().copied().unwrap_or(0), if dep_ids.is_empty() { String::new() } else { json!(dep_ids).to_string() });
        let due_at = Self::parse_schedule_ms(&t["due_at"], ts);
        let blocked_by = self.unresolved_deps(&dep_ids);
        let wait_prog = self.dep_wait_label(&blocked_by, &proj);
        let bound_aid = ext_agent.as_deref().map(|req| self.agent_for_session(req, 0));
        let replaces_id = t["replaces"].as_i64().unwrap_or(0);
        if let Some(aid) = bound_aid {
            self.fence_external_agent(aid)?;
            if mode == "external" {
                let exclude: Vec<i64> = (replaces_id > 0).then_some(replaces_id).into_iter().collect();
                if let Some(existing_id) = self.find_recent_duplicate_task(aid, assignee, (&s(&t["title"]), &s(&t["quote"])), (&exclude, skip_quote_ids), 10_000).and_then(|d| d["id"].as_i64()).filter(|&id| id > 0) { return Ok(existing_id); }
            }
        }
        if replaces_id <= 0 && parent_tid_ctx <= 0 && s(&t["quote"]) != "Imported session" && !matches!(s(&t["status"]).as_str(), "done" | "dropped") {
            if let Some(existing_id) = self.coalesce_near_duplicate_active_task(&proj, bound_aid.unwrap_or(0), assignee, &s(&t["title"]), &s(&t["quote"])) { return Ok(existing_id); }
        }
        let (init_status, init_agent, init_prog) = if assignee == "owner" {
            if let Some(wp) = wait_prog { let p = s(&t["progress"]); ("waiting_on".to_string(), bound_aid, if p.trim().is_empty() { wp } else { p }) }
            else { ("open".to_string(), bound_aid, s(&t["progress"])) }
        } else if let Some(aid) = bound_aid {
            if let Some(wp) = wait_prog { ("waiting_on".to_string(), Some(aid), wp) } else { ("working".to_string(), Some(aid), String::new()) }
        } else if let Some(wp) = wait_prog {
            let p = s(&t["progress"]);
            ("waiting_on".to_string(), None, if p.trim().is_empty() { wp } else { p })
        } else {
            let st = match s(&t["status"]).trim() { "queued" => "queued", "waiting_on" => "waiting_on", _ => "open" };
            (st.to_string(), None, s(&t["progress"]))
        };
        let acceptance = if !t["acceptance"].is_null() { Self::parse_acceptance_criteria(&t["acceptance"])? } else if !req_ctx["acceptance"].is_null() { Self::parse_acceptance_criteria(&req_ctx["acceptance"])? } else { Vec::new() };
        let acceptance_json = if acceptance.is_empty() { String::new() } else { json!(acceptance).to_string() };
        let (title_refined, init_started) = (t["title_refined"].as_i64().unwrap_or(0), if assignee != "owner" && init_status == "working" { ts } else { 0 });
        let tid = self.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,every,depends_on,depends_on_json,continue_agent,at,updated,provider,model,effort,mode,title_refined,assignee,due_at,estimated_mins,started_at,acceptance_json) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            args!(request, proj.clone(), s(&t["title"]), s(&t["quote"]), nodes, level, init_status, init_agent, init_prog, every, dep, dep_json, cont, ts, ts, prov, model, effort, mode, title_refined, assignee, due_at, est_mins, init_started, acceptance_json),
        );
        let (sub_mode, verify_cmd) = (s(&t["subagent_mode"]).trim().to_ascii_lowercase(), s(&t["verify_cmd"]).trim().to_string());
        let is_sub = parent_tid_ctx > 0;
        self.save_task_footprint_with_meta((tid, init_agent.unwrap_or(0), ts), (&proj, &folder_norm), (&writes, &reads), &auto_deps, &sub_mode, &verify_cmd, is_sub);
        let safe_defer: Vec<i64> = defer_after_new.into_iter().filter(|&dt| dt > 0 && dt != tid && !dep_ids.contains(&dt) && !self.has_dep_cycle(dt, &[tid]) && self.db.get("select status from tasks where id=?", args!(dt)).is_some_and(|r| s(&r["status"]) == "waiting_on")).collect();
        self.serialize_deferred_waiting_after(tid, &safe_defer);
        if let Some(aid) = init_agent {
            let replace_head = init_status == "working" && assignee != "owner";
            self.db.run("update agents set task_id=?1 where id=?2 and (?3=1 or not exists (select 1 from tasks where id=agents.task_id and status='working' and coalesce(assignee,'agent')!='owner'))", args!(tid, aid, i64::from(replace_head)));
            if !model.is_empty() || !explicit_effort.is_empty() {
                self.db.run("update agents set model=case when ?!='' then ? else model end, effort=case when ?!='' then ? else effort end where id=?", args!(model.clone(), model.clone(), explicit_effort.clone(), explicit_effort.clone(), aid));
            }
            if let Some(prev) = self.db.get("select view_html, view_state, coalesce(view_rev,0) as view_rev from tasks where agent_id=? and id!=? and length(coalesce(view_html,''))>0 order by updated desc, id desc limit 1", args!(aid, tid)) {
                self.db.run("update tasks set view_html=?, view_state=?, view_rev=? where id=?", args!(s(&prev["view_html"]), s(&prev["view_state"]), prev["view_rev"].as_i64().unwrap_or(1).max(1), tid));
            }
            let quote = s(&t["quote"]);
            let qt = quote.trim();
            if !qt.is_empty() && self.db.get("select 1 from log where agent_id=? and who='owner' and at>=? and (trim(text)=? or instr(text, ?)>0) limit 1", args!(aid, ts - 600_000, qt, qt)).is_none() {
                self.log(aid, tid, request, "owner", &quote);
            }
        }
        if let Some(old_id) = t["replaces"].as_i64().filter(|&n| n > 0 && n != tid) {
            let note = format!("Superseded by task #{tid}: {}", short(&s(&t["title"]), 120));
            self.db.run("update tasks set status='dropped', outcome=?, progress=?, updated=? where id=? and status not in ('done','dropped')", args!(note.clone(), note, now(), old_id));
        }
        self.log(0, tid, request, "hive", &format!("New task #{tid}: {}", s(&t["title"])));
        self.bump();
        Ok(tid)
    }

    pub fn add_task(self: &Arc<Self>, request: i64, t: &Value) -> i64 {
        match self.try_add_task(request, t) {
            Ok(tid) => tid,
            Err(_) => {
                let mut clean = t.clone();
                if let Some(m) = clean.as_object_mut() {
                    m.remove("depends_on");
                }
                self.try_add_task(request, &clean).unwrap_or(0)
            }
        }
    }

    pub fn start_direct_session(self: &Arc<Self>, b: &Value) -> Result<Value, String> {
        let raw_prompt = { let p = s(&b["prompt"]); if p.trim().is_empty() { s(&b["text"]) } else { p } };
        let prompt = if s(&b["mode"]) == "plan" && !raw_prompt.starts_with("[PLAN MODE:") { format!("[PLAN MODE: outline a plan and wait before editing]\n{raw_prompt}") } else { raw_prompt };
        if prompt.trim().is_empty() { return Err("Give a starting prompt for the session.".into()); }
        let parent_tid = b["parent_task"].as_i64().or_else(|| b["parent_task_id"].as_i64()).unwrap_or(0).max(0);
        let parent_row = (parent_tid > 0).then(|| self.db.get("select t.project, t.nodes, t.provider, t.model, t.effort, r.context from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(parent_tid))).flatten();
        let parent_ctx = parent_row.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok()).unwrap_or(Value::Null);
        let folder = crate::db::canonical_folder(&{ let f = s(&b["folder"]); if !f.trim().is_empty() { f } else { s(&parent_ctx["folder"]) } });
        let proj = ops::resolve_project(self, &folder, &{ let p = s(&b["project"]); if !p.trim().is_empty() { p } else { parent_row.as_ref().map(|r| s(&r["project"])).unwrap_or_default() } });
        let raw_title_arg = s(&b["title"]);
        let has_explicit_title = !raw_title_arg.trim().is_empty() && !raw_title_arg.trim().to_ascii_lowercase().starts_with("life coach lookup:");
        let title = if raw_title_arg.trim().is_empty() { hive_protocol::derive_session_title(&prompt, &proj) } else { raw_title_arg.trim().into() };
        let mut nodes = if b["nodes"].is_array() { list(&b["nodes"]) } else if let Some(ref pr) = parent_row { list(&pr["nodes"]) } else { vec!["vm".into()] };
        if nodes.is_empty() { nodes.push("vm".into()); }
        if !b["nodes"].is_array() || nodes.iter().any(|n| n == "vm") {
            for r in self.db.all("select distinct kind from nodes order by seen desc", &[]) {
                let k = s(&r["kind"]);
                if matches!(k.as_str(), "browser" | "mac" | "windows" | "phone") && !nodes.iter().any(|n| n == &k) {
                    nodes.push(k);
                }
            }
        }
        let (parent_exec_target, parent_edit_dev, req_exec_target, transferred) = (s(&parent_ctx["execution_target"]).trim().to_ascii_lowercase(), s(&parent_ctx["edit_on_device"]).trim().to_string(), s(&b["execution_target"]).trim().to_ascii_lowercase(), b["workspace_transferred"].as_bool().unwrap_or(false));
        let edit_dev_arg = b["edit_on_device"].as_str().map(str::trim).unwrap_or("");
        let explicit_edit_dev = b["edit_on_device"].as_bool() == Some(true) || !edit_dev_arg.is_empty();
        let mut exec_target = if !req_exec_target.is_empty() { req_exec_target.clone() } else if parent_tid > 0 && !parent_exec_target.is_empty() { parent_exec_target.clone() } else { String::new() };
        let mut auto_failover = b["auto_failover"].as_bool().or_else(|| (parent_tid > 0 && req_exec_target.is_empty()).then(|| parent_ctx["auto_failover"].as_bool()).flatten());
        let want_auto = !transferred && (exec_target == "auto" || (exec_target.is_empty() && !explicit_edit_dev && parent_edit_dev.is_empty() && crate::vitals::is_compute_heavy_hint(&title, &prompt, &s(&b["verify_cmd"]))));
        let mac_offload = if want_auto {
            match self.mac_compute_eligible() {
                Ok(mac) => { exec_target = "mac".into(); auto_failover = Some(b["auto_failover"].as_bool().unwrap_or(true)); Some(mac) }
                Err(_) => { exec_target = "vm".into(); None }
            }
        } else { None };
        let force_vm = !explicit_edit_dev && (req_exec_target == "vm" || (want_auto && mac_offload.is_none()) || (parent_tid > 0 && exec_target == "vm" && parent_edit_dev.is_empty()));
        let dev_node = if mac_offload.is_some() || (exec_target == "mac" && !transferred) { "mac".into() } else if force_vm { String::new() } else if !edit_dev_arg.is_empty() { edit_dev_arg.into() } else { let n = s(&b["node"]); if !n.trim().is_empty() { n } else { parent_edit_dev.clone() } };
        let on_device = mac_offload.is_some() || (!force_vm && !transferred && ((exec_target == "mac" && dev_node == "mac") || (!folder.is_empty() && matches!(dev_node.as_str(), "mac" | "windows") && (explicit_edit_dev || !parent_edit_dev.is_empty() || !std::path::Path::new(&folder).is_dir()))));
        if force_vm && !nodes.iter().any(|n| n == "vm") { nodes.insert(0, "vm".into()); }
        if on_device && !nodes.iter().any(|n| n == &dev_node) { nodes.push(dev_node.clone()); }
        if !folder.is_empty() && self.repo.as_deref().is_some_and(|r| crate::db::folder_matches(&folder, &r.to_string_lossy())) && !nodes.iter().any(|n| n == "hive") { nodes.push("hive".into()); }
        let (provider, model, effort) = super::model_routing::resolve_direct_runtime(self, b, parent_row.as_ref());
        let is_goal = b["goal"].as_bool() == Some(true) || parent_ctx["goal"] == true || Self::has_goal_command(&prompt) || Self::has_goal_command(&title);
        let now_ms = now();
        let delay_mins = b["delay_minutes"].as_i64().unwrap_or(0).clamp(0, 525_600);
        let run_at = { let p = Self::parse_schedule_ms(&b["run_at"], now_ms); if p > now_ms { p } else if delay_mins > 0 { now_ms + delay_mins * 60_000 } else { 0 } };
        let repeat_mins = b["repeat_every_mins"].as_i64().or_else(|| b["every"].as_i64()).unwrap_or(0).clamp(0, 43_200);
        let approved_draft = b["approved_draft"].as_bool().unwrap_or(false);
        let eff_parent_tid = super::project_lead::effective_parent_task_id(self, b, &proj, parent_tid, repeat_mins > 0);
        let req_targets = Self::parse_depends_on(&b["target_tasks"]);
        let primary_target = req_targets.iter().copied().find(|&ttid| self.live_subagent_for_target_task(ttid, 0, false).is_none())
            .or_else(|| (b["allow_shared_backing_task"] == true).then(|| req_targets.first().copied()).flatten());
        let sub_mode = s(&b["subagent_mode"]).trim().to_ascii_lowercase();
        let verify_cmd = s(&b["verify_cmd"]).trim().to_string();
        let acceptance = Self::parse_acceptance_criteria(&b["acceptance"])?;
        let mut ctx = json!({"folder": folder, "project": proj, "provider": provider, "model": model, "effort": effort, "direct": true, "goal": is_goal, "edit_on_device": if on_device { dev_node.as_str() } else { "" }, "parent_task_id": eff_parent_tid, "handoff_from": s(&b["handoff_from"]), "run_at": run_at, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft});
        if !sub_mode.is_empty() { ctx["subagent_mode"] = json!(sub_mode); }
        if !verify_cmd.is_empty() { ctx["verify_cmd"] = json!(verify_cmd); }
        if !acceptance.is_empty() { ctx["acceptance"] = json!(acceptance); }
        if let Some(pt) = primary_target { ctx["target_tasks"] = json!([pt]); ctx["backing_task_id"] = json!(pt); }
        if !exec_target.is_empty() { ctx["execution_target"] = json!(exec_target); }
        if let Some(af) = auto_failover { ctx["auto_failover"] = json!(af); }
        let req_proj = {
            let cp = super::project_lead::canonical_project_slug(self, if !proj.trim().is_empty() { &proj } else { &folder });
            if super::project_lead::is_named_project(&cp) && !cp.contains('/') { cp } else { String::new() }
        };
        let req_node = if s(&b["node"]).is_empty() { "direct".into() } else { s(&b["node"]) };
        let rid = self.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,?,'',?,?,'direct','',?)", args!(now_ms, req_node, prompt.trim(), ctx, req_proj));
        crate::db::embeddings::index_owner_request(&self.db, rid, &req_node, &req_proj, prompt.trim());
        let wait_mins = if run_at > now_ms { ((run_at - now_ms) / 60_000).max(1) } else { 0 };
        let mut req_deps = Self::parse_depends_on(&b["depends_on"]);
        for d in Self::parse_depends_on(&b["depends_on_json"]) { if d > 0 && !req_deps.contains(&d) { req_deps.push(d); } }
        let blocked_by = self.unresolved_deps(&req_deps);
        let concurrency_queued = b["concurrency_queued"].as_bool().unwrap_or(false);
        let delay_msg = if run_at > now_ms {
            Some(format!("[scheduled] Queued on always-on server (in {wait_mins}m{}{})", if repeat_mins > 0 { format!(", repeats every {repeat_mins}m") } else { String::new() }, if approved_draft { " · draft approved upfront" } else { "" }))
        } else if !blocked_by.is_empty() {
            self.dep_wait_label(&blocked_by, &proj)
        } else if concurrency_queued {
            let writes_empty = !b["writes"].as_array().is_some_and(|a| !a.is_empty()) && s(&b["writes"]).trim().is_empty();
            let ro = Self::is_readonly_subagent_ctx(&ctx, writes_empty);
            let (lane, cap) = if ro { ("reader", MAX_CONCURRENT_READERS) } else { ("writer", MAX_CONCURRENT_WRITERS) };
            Some(format!("Queued for balanced concurrency ({cap}/{cap} active {lane} subagent slots in use) — starts automatically when a slot opens."))
        } else { None };
        let init_st = if !blocked_by.is_empty() { "waiting_on" } else if run_at > now_ms || concurrency_queued { "queued" } else { "open" };
        let mut tspec = json!({"title": title, "title_refined": i64::from(has_explicit_title), "quote": prompt.trim(), "project": proj, "nodes": nodes, "provider": provider, "model": model, "effort": effort, "estimated_mins": b["estimated_mins"], "every": if repeat_mins > 0 { 0 } else { b["every"].as_i64().unwrap_or(0).max(0) }, "mode": "direct", "status": init_st, "progress": delay_msg.clone().unwrap_or_default()});
        if !sub_mode.is_empty() { tspec["subagent_mode"] = json!(sub_mode); }
        if !verify_cmd.is_empty() { tspec["verify_cmd"] = json!(verify_cmd); }
        if !acceptance.is_empty() { tspec["acceptance"] = json!(acceptance); }
        if !b["writes"].is_null() { tspec["writes"] = b["writes"].clone(); }
        if !b["reads"].is_null() { tspec["reads"] = b["reads"].clone(); }
        if !req_deps.is_empty() { tspec["depends_on"] = json!(req_deps); }
        let tid = self.add_task(rid, &tspec);
        self.log(0, tid, 0, "owner", prompt.trim());
        if let Some(mac) = mac_offload { self.log(0, tid, 0, "hive", &format!("Vitals-gated Mac compute offload: routed to {} ({}).", mac.name, mac.id)); }
        if let Some(msg) = delay_msg {
            self.log(0, tid, 0, "hive", &msg); self.bump();
            return Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "provider": provider, "model": model, "effort": effort, "mode": "direct", "status": init_st, "run_at": run_at, "delay_minutes": wait_mins, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft, "execution_target": exec_target, "auto_failover": auto_failover}));
        }
        self.bump();
        if self.is_stub() { self.start_agent(tid); } else { let me = self.clone(); std::thread::spawn(move || me.start_agent(tid)); }
        Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "provider": provider, "model": model, "effort": effort, "mode": "direct", "status": "open", "run_at": 0, "delay_minutes": 0, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft, "execution_target": exec_target, "auto_failover": auto_failover}))
    }
    pub fn parse_schedule_ms(v: &Value, now_ms: i64) -> i64 {
        if let Some(n) = v.as_i64() { return if n > 1_000_000_000_000 { n } else if n > 1_000_000_000 { n * 1000 } else { 0 }; }
        let raw = v.as_str().unwrap_or("").trim();
        if let Some(rest) = raw.strip_prefix('+') {
            let (num, unit) = rest.split_at(rest.bytes().take_while(|b| b.is_ascii_digit()).count());
            if let Ok(n) = num.parse::<i64>() {
                let m = match unit.trim().to_ascii_lowercase().as_str() { "s" | "sec" => 1_000, "m" | "min" | "" => 60_000, "h" | "hr" => 3_600_000, "d" | "day" => 86_400_000, _ => 0 };
                if m > 0 { return now_ms + n.clamp(1, 525_600) * m; }
            }
        }
        let b = raw.as_bytes();
        let (iso_full, iso_date) = (b.len() >= 16 && b[4] == b'-' && b[7] == b'-' && matches!(b[10], b'T' | b't' | b' ') && b[13] == b':', b.len() == 10 && b[4] == b'-' && b[7] == b'-');
        if iso_full || iso_date {
            let p = |r: std::ops::Range<usize>| raw.get(r).and_then(|s| s.parse::<i64>().ok());
            if let (Some(yr), Some(mo), Some(dy)) = (p(0..4), p(5..7), p(8..10)) {
                let (hr, mn) = if iso_full { match (p(11..13), p(14..16)) { (Some(h), Some(m)) => (h, m), _ => return 0 } } else { (17, 0) };
                let sc = if iso_full && b.len() >= 19 && b[16] == b':' { p(17..19).unwrap_or(0) } else { 0 };
                let (y, m) = if mo <= 2 { (yr - 1, mo + 9) } else { (yr, mo - 3) };
                let mut secs = (365 * y + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + dy - 719_469) * 86_400 + hr * 3600 + mn * 60 + sc;
                if iso_full { if let Some(tz) = raw.get(16..).and_then(|t| t.find(['+', '-']).map(|i| &t[i..])) {
                    let sgn = if tz.starts_with('-') { -1 } else { 1 };
                    if tz.len() >= 6 && tz.as_bytes()[3] == b':' {
                        secs -= sgn * (tz[1..3].parse::<i64>().unwrap_or(0) * 60 + tz[4..6].parse::<i64>().unwrap_or(0)) * 60;
                    } else if tz.len() >= 5 && tz.as_bytes()[1..5].iter().all(u8::is_ascii_digit) {
                        secs -= sgn * (tz[1..3].parse::<i64>().unwrap_or(0) * 60 + tz[3..5].parse::<i64>().unwrap_or(0)) * 60;
                    }
                } }
                return secs * 1000;
            }
        }
        0
    }
    pub fn dispatch_due_scheduled(self: &Arc<Self>) -> usize {
        let bp_global = self.backpressure_deferred();
        let ts = now();
        let due = self.db.all("select t.id, coalesce(t.project,'') as project from tasks t join requests r on r.id=t.request_id where t.status='queued' and coalesce(t.assignee,'agent')!='owner' and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) between 1 and ? order by t.id limit 8", args!(ts));
        let mut fired = 0usize;
        for row in due {
            let tid = row["id"].as_i64().unwrap_or(0);
            if bp_global && self.backpressure_deferred_for_project(&s(&row["project"])) { continue; }
            let deps = self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)).map(|r| self.task_deps(&r)).unwrap_or_default();
            if tid <= 0 || !self.unresolved_deps(&deps).is_empty() { continue; }
            self.db.run("update tasks set status='open', progress='Scheduled time arrived — starting…', updated=? where id=? and status='queued'", args!(ts, tid));
            self.log(0, tid, 0, "hive", "Scheduled time arrived — starting task on always-on server.");
            let me = self.clone(); std::thread::spawn(move || me.start_agent(tid));
            fired += 1;
        }
        if fired > 0 { self.bump(); }
        fired
    }
}

#[cfg(test)]
mod dropped_prereq_safety_tests {
    use super::*;

    #[test]
    fn dropping_prereq_never_auto_runs_downstream_and_retired_lead_never_wakes() {
        let dir = std::env::temp_dir().join(format!("hive-dropped-prereq-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, super::super::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let ts = now() - 10_000;
        let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);

        let active_aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:lead-new','worker','idle','lead-new',0,?,?)", args!(ts, ts));
        let retired_aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:lead-old','worker','idle','lead-old',0,?,?)", args!(ts - 5000, ts - 5000));
        let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'demo-proj','Lead root','q','idle',?,'direct',?,?)", args!(active_aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(lead_root, active_aid));
        hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('demo-proj','Demo Proj','active',?,?,?)", args!(active_aid, lead_root, ts));

        // 1. Dropped prereq with empty outcome -> downstream pauses to `needs` with confirm prompt and NEVER auto-runs or wakes.
        let draft_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,at,updated) values(0,'demo-proj','Draft outbound email','q','dropped',?,'checklist','',?,?)", args!(active_aid, ts, ts));
        let send_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'demo-proj','Send outbound email','q','waiting_on',?,'checklist',?,'Waiting on draft',?,?)", args!(active_aid, draft_t, ts, ts));

        // 2. Dropped owner-assigned / archived prereq -> downstream cascade-drops with zero wakeup.
        let archived_dep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,assignee,progress,at,updated) values(0,'demo-proj','Owner archived step','q','dropped',0,'worker','owner','Archived by owner',?,?)", args!(ts, ts));
        let cascade_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'demo-proj','Follow-up after archived','q','waiting_on',?,'checklist',?,?,?)", args!(active_aid, archived_dep, ts, ts));

        // 3. Retired project agent with a completed prerequisite -> MUST NOT be unblocked or woken by tick().
        let done_dep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'demo-proj','Completed dep','q','done',?,'checklist','Finished',?,?,?)", args!(retired_aid, ts, ts, ts));
        let retired_wait = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'demo-proj','Legacy session followup','q','waiting_on',?,'checklist',?,'Waiting',?,?)", args!(retired_aid, done_dep, ts, ts));

        let wakes_before = hive.db.get("select count(*) as n from log where who in ('scheduler','hive-dependency')", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        hive.tick();
        hive.tick(); // second tick must keep paused `needs` task paused, never auto-clearing it!
        let wakes_after = hive.db.get("select count(*) as n from log where who in ('scheduler','hive-dependency')", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);

        let send_row = hive.db.get("select status, needs_kind, need, depends_on from tasks where id=?", args!(send_t)).unwrap();
        assert_eq!(s(&send_row["status"]), "needs");
        assert_eq!(s(&send_row["needs_kind"]), "owner");
        assert!(s(&send_row["need"]).contains("Prerequisite was dropped without completing — confirm whether to drop or run anyway"));
        assert_eq!(send_row["depends_on"].as_i64(), Some(draft_t), "dropped prereq must remain recorded, never stripped to unblock");
        assert_eq!(st_of(cascade_t), "dropped");
        assert_eq!(st_of(retired_wait), "waiting_on", "retired project agent must never be woken or auto-unblocked");
        assert_eq!(wakes_before, wakes_after, "no scheduler or dependency wakeups should fire");
        assert!(!hive.is_agent_running(active_aid) && !hive.is_agent_running(retired_aid));
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod stuck_task_tests {
    use super::*;
    #[test]
    fn completed_tasks_heal_and_unblock_and_tick_unblocks_waiting_checklists() {
        let dir = std::env::temp_dir().join(format!("hive-sched-stuck-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, super::super::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);
        let ts = now() - 60_000;
        let a_ext = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:s1','external','working','s1',0,?,?)", args!(ts, ts));
        let t_done_w = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Done work','q','working',?,'checklist','Verified',?,?,?)", args!(a_ext, ts, ts - 10_000, ts));
        let t_dep1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'hive','Dep 1','q','waiting_on',?,'checklist',?,?,?)", args!(a_ext, t_done_w, ts, ts));
        hive.external_idle(a_ext);
        assert_eq!((st_of(t_done_w).as_str(), st_of(t_dep1).as_str()), ("done", "open"));

        let aid2 = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:s2','worker','idle','s2',0,?,?)", args!(ts, ts));
        let t_idle_d = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,outcome_at,at,updated) values(0,'hive','Idle done','q','idle',?,'checklist','Shipped',?,?,?,?)", args!(aid2, ts + 2000, ts + 2000, ts, ts + 2000));
        let t_q_d = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,outcome_at,at,updated) values(0,'hive','Queued done','q','queued',?,'checklist','Shipped q',?,?,?,?)", args!(aid2, ts + 2000, ts + 2000, ts, ts + 2000));
        let t_dep2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'hive','Dep 2','q','waiting_on',?,'checklist',?,?,?)", args!(aid2, t_idle_d, ts, ts));
        hive.db.run("insert into log(agent_id,task_id,request_id,at,who,text) values(?,?,0,?,'owner','Pre'),(?,?,0,?,'owner','Routed')", args!(aid2, t_idle_d, ts + 1000, aid2, t_idle_d, ts + 5000));
        let t_root = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,reviewed_at,at,updated) values(0,'hive','Root','q','idle',?,'direct','Old root',?,0,?,?)", args!(aid2, ts, ts - 5000, ts));
        let _newer_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'hive','Newer ck','q','open',?,'checklist',?,?)", args!(aid2, ts + 7000, ts + 7000));
        assert!(!hive.has_unanswered_owner_messages(t_idle_d, aid2));
        hive.reconcile_statuses();
        let r_root = hive.db.get("select status, reviewed_at, updated from tasks where id=?", args!(t_root)).unwrap();
        assert_eq!((st_of(t_idle_d).as_str(), st_of(t_q_d).as_str(), st_of(t_dep2).as_str(), s(&r_root["status"]).as_str()), ("done", "done", "open", "done"));
        assert!(r_root["reviewed_at"].as_i64().unwrap_or(0) >= r_root["updated"].as_i64().unwrap_or(0) && r_root["reviewed_at"].as_i64().unwrap_or(0) > 0);
        let t_comp_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Done ck','q','working',?,'checklist','Finished',?,?,?)", args!(aid2, ts, ts, ts));
        let t_live_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'hive','Open ck','q','working',?,'checklist',?,?)", args!(aid2, ts, ts));
        hive.pause_orphaned_worker(aid2, t_root, "Stopped", "Resume");
        assert_eq!((st_of(t_comp_ck).as_str(), st_of(t_live_ck).as_str()), ("done", "idle"));

        let (now_ts, old) = (now(), now() - 9 * 86_400_000);
        let a_work = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:w','external','working','w',0,?,?)", args!(now_ts, now_ts));
        let a_idle = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:i','external','idle','i',0,?,?)", args!(now_ts, now_ts));
        let a_stale = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','claude:st','external','working','st',0,?,?)", args!(old, old));
        let dep_ok = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Prereq','q','done',?,'checklist','Done',?,?,?)", args!(a_work, now_ts, now_ts, now_ts));
        let wait_w = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'hive','W','q','waiting_on',?,'checklist',?,'Waiting',?,?)", args!(a_work, dep_ok, now_ts, now_ts));
        let wait_i = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'hive','I','q','waiting_on',?,'checklist',?,'Waiting',?,?)", args!(a_idle, dep_ok, now_ts, now_ts));
        let stale_d = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Stale','q','working',?,'external','All done',?,?,?)", args!(a_stale, old, old, old));
        let future_q = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,resume_at,at,updated) values(0,'hive','Future retry','q','queued',?,'direct','Prev run',?,?,?,?)", args!(aid2, now_ts - 5000, now_ts + 600_000, now_ts, now_ts));
        let wait_done = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,depends_on,at,updated) values(0,'hive','Wait done','q','waiting_on',?,'checklist','Finished',?,?,?,?)", args!(a_idle, now_ts - 5000, dep_ok, now_ts, now_ts));
        let cyc_a = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'hive','Cyc A','q','waiting_on',?,'checklist',?,?)", args!(a_work, now_ts, now_ts));
        let cyc_b = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'hive','Cyc B','q','waiting_on',?,'checklist',?,?,?)", args!(a_work, cyc_a, now_ts, now_ts));
        hive.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(cyc_b, json!([cyc_b]).to_string(), cyc_a));
        hive.tick();
        assert_eq!((st_of(wait_w).as_str(), st_of(wait_i).as_str(), st_of(stale_d).as_str(), st_of(future_q).as_str(), st_of(wait_done).as_str(), st_of(cyc_b).as_str()), ("working", "open", "done", "queued", "done", "open"));
        std::fs::remove_dir_all(dir).ok();
    }
}
