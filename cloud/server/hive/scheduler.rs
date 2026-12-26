//! Task & request scheduling, direct/external session lifecycle, and message routing.

use super::{list, Hive, STALL_MS};
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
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

impl Hive {
    pub fn run(self: &Arc<Self>) {
        self.db.run(
            "update requests set status='dropped', reply='Skipped stale check-in from before restart.' where status in ('new','planning') and node like 'monitor:#%'",
            &[],
        );
        self.db.run(
            "update requests set status='external', reply='Handled in source session.' where status in ('new','planning') and coalesce(agent,'')!=''",
            &[],
        );
        self.db.run("update requests set status='new' where status='planning'", &[]);
        self.reconcile_statuses();
        {
            let me = self.clone();
            std::thread::spawn(move || me.resume_working());
        }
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
                if !me.is_stub() { me.db.prune_ephemeral(); }
                let (mut last_prune, mut last_hyg, mut last_hyg_ev) = (std::time::Instant::now(), Option::<std::time::Instant>::None, 0i64);
                loop {
                    let seen = *me.changed.0.lock().unwrap();
                    let next_due_ms = me.db.get("select min(due) as m from (select cast(json_extract(r.context,'$.run_at') as integer) as due from tasks t join requests r on r.id=t.request_id where t.status='queued' and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)>0 union all select resume_at as due from tasks where status='queued' and coalesce(resume_at,0)>0)", &[])
                        .and_then(|r| r["m"].as_i64()).map(|ts| (ts - now()).clamp(1000, 300_000) as u64).unwrap_or(300_000);
                    me.wait_until(next_due_ms, || (*me.changed.0.lock().unwrap() != seen).then_some(()));
                    if me.is_stub() { continue; }
                    if last_prune.elapsed() >= Duration::from_secs(6 * 3600) { me.db.prune_ephemeral(); last_prune = std::time::Instant::now(); }
                    let (pending, latest) = me.db.get("select count(*) as n, coalesce(max(updated),0) as latest from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'", &[])
                        .map(|r| (r["n"].as_i64().unwrap_or(0), r["latest"].as_i64().unwrap_or(0))).unwrap_or((0, 0));
                    if pending > 0 && latest > last_hyg_ev && last_hyg.is_none_or(|t| t.elapsed() >= Duration::from_secs(300)) {
                        let _ = crate::db::manager::run_hygiene(&me);
                        last_hyg = Some(std::time::Instant::now());
                        last_hyg_ev = latest;
                    }
                    let _ = crate::db::manager::maybe_run_manager_llm(&me);
                    let _ = me.dispatch_due_scheduled();
                    let _ = me.maybe_run_continuous_index();
                    let _ = crate::db::life_os::maybe_run_planner(&me);
                }
            });
        }
        if let Some(repo) = self.repo.clone() {
            let me = self.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(600));
                if !me.is_stub() && me.can_auto_update() && crate::vm::repo_behind_main(&repo)
                    && crate::vm::reinstall_build(&repo, true).is_ok() && me.can_auto_update()
                {
                    me.restart_after_turn();
                }
                std::thread::sleep(Duration::from_secs(2 * 3600));
            });
        }
        {
            let me = self.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(8));
                if !me.is_stub() { let _ = me.sweep_unseen_external_inboxes(); }
            });
        }
        loop {
            self.tick();
            let seen = *self.changed.0.lock().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            self.wait_until(3000, || (*self.changed.0.lock().unwrap() != seen).then_some(()));
        }
    }

    pub fn external_check_in(&self, agent: i64) {
        self.note_external_active(agent);
        let (ts, was_idle) = (now(), self.db.get("select status from agents where id=? and (kind='claude' or role='external')", args!(agent)).is_some_and(|r| s(&r["status"]) != "working"));
        self.db.run("update agents set task_id=coalesce((select id from tasks where agent_id=agents.id and coalesce(assignee,'agent')!='owner' and status in ('working','open','idle') and coalesce(progress,'')!='Paused by owner.' order by case status when 'working' then 0 when 'open' then 1 else 2 end, id desc limit 1), task_id) where id=? and (kind='claude' or role='external') and not exists (select 1 from tasks where id=agents.task_id and coalesce(assignee,'agent')!='owner' and status in ('open','idle','working') and coalesce(progress,'')!='Paused by owner.')", args!(agent));
        self.db.run("update agents set status='working', updated=? where id=? and (kind='claude' or role='external') and exists (select 1 from tasks where agent_id=agents.id and coalesce(assignee,'agent')!='owner' and status in ('open','idle','working') and coalesce(progress,'')!='Paused by owner.')", args!(ts, agent));
        self.db.run("update tasks set status='working', updated=? where agent_id=? and id=(select task_id from agents where id=?) and coalesce(assignee,'agent')!='owner' and status in ('open','idle','working') and coalesce(progress,'')!='Paused by owner.'", args!(ts, agent, agent));
        if was_idle { self.bump(); }
    }

    pub fn external_idle(self: &Arc<Self>, agent: i64) {
        self.clear_external_active(agent);
        self.db.run("update tasks set status='idle', updated=? where agent_id=? and status='working'", args!(now(), agent));
        self.db.run("update agents set status='idle', updated=? where id=? and (kind='claude' or role='external') and status='working'", args!(now(), agent));
        self.release_all(agent);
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
            if task_id > 0 { self.log(aid, task_id, 0, "owner", text); }
            if event == "approval" && task_id > 0 && !self.is_dup_owner_msg(task_id, text, "queue") {
                self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_owner',1,?,0)", args!(now(), aid, task_id, text));
            }
            self.bump();
        }
    }

    pub(crate) fn has_unanswered_owner_messages(&self, tid: i64, aid: i64) -> bool {
        // Check unseen inbox messages addressed to THIS task (or untargeted session-level to_task=0 messages),
        // never letting a pending message on a different sibling task block reviewing an already-completed task.
        self.db.get("select 1 from messages where kind='inbox' and seen=0 and (to_task=?1 or (to_task=0 and ?2>0 and to_agent=?2)) limit 1", args!(tid, aid)).is_some()
            || self.db.get("select 1 from log l join tasks t on t.id=l.task_id where l.task_id=?1 and l.who='owner' and l.id>coalesce((select max(id) from log a where a.task_id=?1 and a.who in ('agent','done')),0) and (exists (select 1 from log a where a.task_id=?1 and a.who in ('agent','done')) or l.at>coalesce(t.at,0)+1000 or trim(coalesce(l.text,''))!=trim(coalesce(t.quote,''))) limit 1", args!(tid)).is_some()
    }

    fn is_dup_owner_msg(&self, task_id: i64, text: &str, scope: &str) -> bool {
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

    pub(crate) fn reconcile_statuses(&self) {
        // Hive-managed workers consume turns directly via spawn_turn, never /api/inbox; clear any
        // legacy orphaned kind='inbox' rows on non-external workers so delivery receipts stay accurate.
        self.db.run(
            "update messages set seen=1 where kind='inbox' and seen=0 and to_agent in (select id from agents where coalesce(role,'')!='external' and coalesce(kind,'')!='claude')",
            &[],
        );
        // A stopped worker cannot leave its task claiming to be running. Keep the
        // activity timestamp so the watchdog can still supervise unfinished work.
        self.db.run(
            "update tasks set status='idle' where status='working' and coalesce(updated,at,0)<? and agent_id in (select id from agents where status='idle')",
            args!(now() - 120_000),
        );
        self.db.run(
            "update agents set task_id=coalesce((select t.id from tasks t where t.agent_id=agents.id and t.status='working' and coalesce(t.assignee,'agent')!='owner' order by t.id desc limit 1), task_id) where status='working' and exists (select 1 from tasks where id=agents.task_id and status in ('done','dropped','needs','waiting_on'))",
            &[],
        );
        self.db.run(
            "update agents set status=case when (select status from tasks where id=agents.task_id)='done' then 'done' else 'idle' end where status='working' and exists (select 1 from tasks where id=agents.task_id and status in ('done','dropped','needs','waiting_on')) and not exists (select 1 from tasks where agent_id=agents.id and status='working' and coalesce(assignee,'agent')!='owner')",
            &[],
        );
        self.db.run(
            "update tasks set status='idle' where status='working' and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and agent_id in (select a.id from agents a left join tasks pt on pt.id=a.task_id where a.status='done' or pt.status in ('done','needs','dropped','idle'))",
            &[],
        );
        for t in self.db.all("select id, coalesce(agent_id,0) as agent_id from tasks where status in ('idle','queued') and trim(coalesce(outcome,''))!=''", &[]) {
            let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if tid > 0 && !self.has_unanswered_owner_messages(tid, aid) { self.db.run("update tasks set status='done' where id=?", args!(tid)); }
        }
        let live: std::collections::HashSet<i64> = self.running.lock().unwrap().keys().copied().collect();
        let ts = now();
        for t in self.db.all("select t.id, t.agent_id, coalesce(t.outcome,'') as outcome from tasks t join agents a on a.id=t.agent_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and a.status='done'", &[]) {
            let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 || live.contains(&aid) || self.has_unanswered_owner_messages(tid, aid) { continue; }
            let open_ck = self.db.get("select count(*) as n from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and status not in ('done','dropped')", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
            let last_done = self.db.get("select coalesce(nullif(trim(progress),''), nullif(trim(outcome),''), title) as p from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and status='done' order by id desc limit 1", args!(aid)).map(|r| s(&r["p"])).unwrap_or_default();
            if open_ck == 0 && (!last_done.is_empty() || !s(&t["outcome"]).trim().is_empty()) {
                let p = if !last_done.is_empty() { short(&last_done, 240) } else { format!("[done] {}", short(s(&t["outcome"]).trim(), 230)) };
                self.db.run("update tasks set status='done', why=null, need=null, progress=?, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end where id=?", args!(p, ts, tid));
            } else { self.db.run("update tasks set status='idle', progress=case when progress like '[blocked]%' or lower(progress) like 'waiting%' then '' else progress end where id=?", args!(tid)); }
        }
        for q in self.db.all("select t.id, t.agent_id, coalesce(t.resume_at,0) as resume_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce((select json_extract(r.context,'$.run_at') from requests r where r.id=t.request_id),0) as integer) as run_at from tasks t join agents a on a.id=t.agent_id where t.status='queued' and a.status in ('idle','done') and coalesce(t.updated,t.at,0)<?", args!(ts - 300_000)) {
            let (tid, aid) = (q["id"].as_i64().unwrap_or(0), q["agent_id"].as_i64().unwrap_or(0));
            if live.contains(&aid) || q["resume_at"].as_i64().unwrap_or(0) > ts || q["run_at"].as_i64().unwrap_or(0) > ts || !self.unresolved_deps(&self.task_deps(&q)).is_empty() { continue; }
            self.db.run("update tasks set status='idle' where id=?", args!(tid));
        }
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

    pub(crate) fn next_request_to_plan(&self) -> Option<i64> {
        self.db
            .get(
                "select id from requests where status='new' and coalesce(agent,'')='' order by case when node like 'monitor:#%' then 2 when node like 'worker:#%' then 1 else 0 end, id limit 1",
                &[],
            )
            .and_then(|r| r["id"].as_i64())
    }

    /// Starts the next planning turn and returns the request it answers. Messages the owner sent to the same chat while
    /// the planner was busy ride along with the newest of them, so a burst costs one turn instead of one each.
    pub(crate) fn start_turn(&self) -> Option<i64> {
        const BURST: &str = "status='new' and coalesce(agent,'')='' and id>=?1 and node not like 'monitor:#%' and node not like 'worker:#%' and node=(select node from requests where id=?1) and coalesce(context,'')=(select coalesce(context,'') from requests where id=?1)";
        let first = self.next_request_to_plan()?;
        let id = self
            .db
            .get(&format!("select max(id) id from requests where {BURST}"), args!(first))
            .and_then(|r| r["id"].as_i64())
            .unwrap_or(first);
        self.db.run(&format!("update requests set status='planning' where id=?1 or ({BURST})"), args!(first));
        Some(id)
    }

    /// Closes the messages that rode along with request `id`: answered by its reply, or back in line if it failed.
    pub(crate) fn settle_burst(&self, id: i64, answered: bool) {
        if answered {
            self.db.run(
                "update requests set status='planned', reply=? where status='planning' and id<>?",
                args!(format!("Answered together with request #{id}."), id),
            );
        } else {
            self.db.run("update requests set status='new' where status='planning' and id<>?", args!(id));
        }
    }

    /// Restarts the server now, or right after the planning turn in flight has saved its reply: a restart that kills
    /// a turn makes it run again from the start. True when the restart is waiting for a turn.
    pub(crate) fn can_auto_update(&self) -> bool {
        !self.planning.load(Ordering::SeqCst)
            && self.running.lock().unwrap().is_empty()
            && self.db.get("select 1 from tasks where status='working' and coalesce(mode,'')!='external' limit 1", &[]).is_none()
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

    fn pause_orphaned_worker(&self, agent: i64, task: i64, why: &str, need: &str) {
        let ts = now();
        self.db.run(
            "update tasks set status='needs', needs_is_error=1, resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
            args!(why, need, format!("[needs] {}", short(why, 220)), ts, task),
        );
        self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent));
        self.db.run(
            "update tasks set status='idle' where agent_id=? and coalesce(mode,'worker')='checklist' and status='working'",
            args!(agent),
        );
        self.nudges.lock().unwrap().remove(&agent);
        self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
        self.bump();
    }

    fn has_active_task_subagent(&self, task_id: i64, ts: i64) -> bool {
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
        subs.into_iter().any(|(_, _, st, at)| matches!(st.as_str(), "working" | "running" | "in_progress") && at > 0 && ts.saturating_sub(at) < 1_800_000)
    }
    fn demote_orphaned_external_tasks(&self) {
        let (ts, mut demoted) = (now(), false);
        for r in self.db.all("select t.id, coalesce(t.at,0) as at, coalesce(t.started_at,0) as started_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.phase_changed_at,0) as phase_changed_at, coalesce((select max(at) from log where task_id=t.id and who not in ('context','cite','hive-nudge')), 0) as last_log_at, coalesce((select count(*) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge')), 0) as work_logs from tasks t join agents a on a.id=t.agent_id where t.status='working' and coalesce(t.assignee,'agent')!='owner' and (a.kind='claude' or coalesce(a.role,'')='external') and coalesce(a.task_id,0)>0 and t.id!=a.task_id", &[]) {
            let (tid, at, started, old_act, ph, last_log, work_logs) = (r["id"].as_i64().unwrap_or(0), r["at"].as_i64().unwrap_or(0), r["started_at"].as_i64().unwrap_or(0), r["active_ms"].as_i64().unwrap_or(0).max(0), r["phase_changed_at"].as_i64().unwrap_or(0), r["last_log_at"].as_i64().unwrap_or(0), r["work_logs"].as_i64().unwrap_or(0));
            let last_act = last_log.max(ph).max(started).max(at);
            if tid <= 0 || last_act <= 0 || ts.saturating_sub(last_act) < 300_000 || self.has_active_task_subagent(tid, ts) { continue; }
            let base_ph = if ph > 0 { ph } else if started > 0 { started } else { at };
            let next_act = old_act + if work_logs > 0 && last_log > base_ph { (last_log - base_ph).min(ts - base_ph).max(0) } else { 0 };
            self.db.run("update tasks set status='open', started_at=?, active_ms=?, phase_changed_at=?, updated=? where id=? and status='working'", args!(if next_act > 0 { started } else { 0 }, next_act, ts, last_act, tid));
            demoted = true;
        }
        if demoted { self.bump(); }
    }

    pub(crate) fn tick(self: &Arc<Self>) {
        self.reconcile_statuses();
        self.demote_orphaned_external_tasks();
        self.db.run("update tasks set status='idle', updated=? where status='working' and agent_id in (select id from agents where kind='claude' and coalesce(updated,at,0)<?)", args!(now(), now() - 600_000));
        self.db.run(
            "update agents set status='idle' where kind='claude' and status='working' and coalesce(updated,at,0)<?",
            args!(now() - 600_000),
        );
        self.db.run(
            "update tasks set status='dropped', updated=? where status='idle' and coalesce(updated,at,0)<?",
            args!(now(), now() - 7 * 86_400_000),
        );

        if self.planning.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            if let Some(id) = self.start_turn() {
                self.bump();
                let me = self.clone();
                std::thread::spawn(move || me.plan(id));
            } else {
                self.planning.store(false, Ordering::SeqCst);
            }
        }
        for t in self.db.all("select t.id, t.agent_id, t.status, coalesce(t.assignee,'agent') as assignee, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at from tasks t left join requests r on r.id=t.request_id where t.status in ('open','queued','waiting_on') order by t.id", &[]) {
            let id = t["id"].as_i64().unwrap_or(0);
            let mut wait_dep = false;
            for dep in self.task_deps(&t) {
                let st = self.db.get("select status from tasks where id=?", args!(dep)).map(|r| s(&r["status"])).unwrap_or_default();
                if st == "dropped" {
                    self.db.run("update tasks set status='needs', why=?, need=?, updated=? where id=?", args!(format!("Prerequisite task #{dep} was dropped."), "Drop this task or tell Hive how to proceed.", now(), id));
                    self.bump(); wait_dep = true; break;
                }
                if st != "done" { wait_dep = true; break; }
            }
            if wait_dep { continue; }
            if s(&t["assignee"]) == "owner" {
                if s(&t["status"]) == "waiting_on" { self.db.run("update tasks set status='open', updated=? where id=?", args!(now(), id)); self.bump(); }
                continue;
            }
            if matches!(s(&t["status"]).as_str(), "open" | "waiting_on") && t["agent_id"].is_null() {
                if t["run_at"].as_i64().unwrap_or(0) > now() { self.db.run("update tasks set status='queued', updated=? where id=?", args!(now(), id)); continue; }
                self.db.run("update tasks set status='working', updated=? where id=?", args!(now(), id));
                let me = self.clone();
                std::thread::spawn(move || me.start_agent(id));
            }
        }
        for a in self.db.all("select id from agents where kind!='claude' and status in ('idle','done') and exists (select 1 from tasks where id=agents.task_id and status='done') and exists (select 1 from tasks where agent_id=agents.id and status in ('queued','waiting_on') and coalesce(assignee,'agent')!='owner')", &[]) {
            for t in self.db.all("select id, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and status in ('queued','waiting_on') and coalesce(assignee,'agent')!='owner' order by id", args!(a["id"].as_i64().unwrap_or(0))) {
                if self.unresolved_deps(&self.task_deps(&t)).is_empty() {
                    self.start_agent(t["id"].as_i64().unwrap_or(0));
                    break;
                }
            }
        }
        for t in self.db.all("select id from tasks where status='queued' and coalesce(resume_at,0)>0 and resume_at<=?", args!(now())) {
            let id = t["id"].as_i64().unwrap_or(0);
            self.db.run("update tasks set resume_at=0 where id=?", args!(id));
            let _ = self.message_task(id, 0, "Scheduled retry/quota resume time reached — continue your /goal right where you left off.", "orchestrator");
        }
        for t in self.db.all(
            "select t.id, t.every, cast(coalesce(json_extract(r.context,'$.repeat_every_mins'),0) as integer) as repeat_mins from tasks t left join requests r on r.id=t.request_id where t.status='done' and (t.every>0 or cast(coalesce(json_extract(r.context,'$.repeat_every_mins'),0) as integer)>0) and t.updated<=?-case when cast(coalesce(json_extract(r.context,'$.repeat_every_mins'),0) as integer)>0 then cast(json_extract(r.context,'$.repeat_every_mins') as integer)*60000 else t.every*3600000 end",
            args!(now()),
        ) {
            let (id, every, rm) = (t["id"].as_i64().unwrap_or(0), t["every"].as_i64().unwrap_or(0), t["repeat_mins"].as_i64().unwrap_or(0));
            let cad = if rm > 0 { format!("{rm}m") } else { format!("{every}h") };
            if let Err(e) = self.message_task(
                id,
                0,
                &format!("Time for this task's next run (repeats every {cad}): do it again."),
                "hive",
            ) {
                eprintln!("couldn't repeat task {id}: {e}");
                let bt = now(); self.db.run("update tasks set reviewed_at=case when coalesce(reviewed_at,0)>0 and reviewed_at>=coalesce(updated,0) then ? else reviewed_at end, updated=? where id=?", args!(bt, bt, id));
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
                    self.maybe_schedule_monitor(id, "stall", &format!("Watchdog: task #{id} ({title}) silent for ~{mins}m. Inspect live logs via inspect(kind=\"task\", id={id}), steer/unblock with manage_worker, or update the owner."));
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
                        self.owner_request("trigger", &format!("Watch trigger #{oid} ({title}) failed (`{cmd}`): {short_err}"), &json!({"object_id": oid}));
                    }
                }
            }
            self.db.run("update objects set data_json=?, updated=? where id=?", args!(data.to_string(), t_now, oid));
        }
    }

    pub(crate) fn resume_working(self: &Arc<Self>) {
        for a in self.db.all(
            "select id, task_id from agents where kind!='claude' and coalesce(role,'')!='external' and status='working' and exists (select 1 from tasks t where t.id=agents.task_id and t.status='working' and coalesce(t.mode,'worker')!='external')",
            &[],
        ) {
            let (aid, tid) = (a["id"].as_i64().unwrap_or(0), a["task_id"].as_i64().unwrap_or(0));
            if aid <= 0 || self.running.lock().unwrap().contains_key(&aid) { continue; }
            if tid > 0 { self.db.run("update tasks set updated=? where id=?", args!(now(), tid)); }
            if self.drain_queued_messages(aid, tid) { continue; }
            let pending = self.db.get("select text from log where agent_id=?1 and who='owner' and id>coalesce((select max(id) from log where agent_id=?1 and who in ('agent','done')),0) order by id desc limit 1", args!(aid)).map(|r| s(&r["text"])).unwrap_or_default();
            let kids = ops::active_children_resume_note(self, tid, aid);
            let prompt = if pending.trim().is_empty() { format!("Hive restarted while you were working. Carry on with your task.{kids}") } else { format!("Hive restarted while you were working. Handle this unanswered owner message right away: {}{kids}", short(pending.trim(), 1200)) };
            self.spawn_turn(aid, prompt);
        }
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

    pub(crate) fn dep_wait_label(&self, blocked_by: &[i64]) -> Option<String> {
        if blocked_by.is_empty() { return None; }
        let titles: Vec<String> = blocked_by.iter().filter_map(|&d| {
            self.db.get("select title from tasks where id=?", args!(d)).map(|r| short(s(&r["title"]).trim(), 48)).filter(|t| !t.is_empty())
        }).collect();
        if titles.is_empty() { return Some("Waiting on prerequisite task".into()); }
        Some(if titles.len() == 1 { format!("Waiting on {}", titles[0]) } else { format!("Waiting on {} (+{} more)", titles[0], titles.len() - 1) })
    }

    pub(crate) fn has_dep_cycle(&self, task_id: i64, candidate_deps: &[i64]) -> bool {
        if task_id <= 0 {
            return false;
        }
        let (mut seen, mut stack) = (std::collections::HashSet::new(), candidate_deps.to_vec());
        while let Some(cur) = stack.pop() {
            if cur == task_id {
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
        if task_id <= 0 || self.db.get("select 1 from tasks where id=?", args!(task_id)).is_none() {
            return Err(format!("No task #{task_id}."));
        }
        let deps = Self::parse_depends_on(depends_on);
        if self.has_dep_cycle(task_id, &deps) {
            return Err(format!("Dependency cycle rejected for task #{task_id}."));
        }
        let (dep, dep_json) = (deps.first().copied().unwrap_or(0), if deps.is_empty() { String::new() } else { json!(deps).to_string() });
        self.db.run("update tasks set depends_on=?, depends_on_json=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(dep, dep_json, now(), task_id));
        self.bump();
        Ok(deps)
    }

    pub fn normalize_assignee(v: &Value) -> &'static str { match v.as_str().unwrap_or("").trim().to_ascii_lowercase().as_str() { "owner" | "human" => "owner", _ => "agent" } }

    pub fn try_add_task(self: &Arc<Self>, request: i64, t: &Value) -> Result<i64, String> {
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
        if !writes.is_empty() {
            let aid_hint = ext_agent.as_deref().map(|a| self.agent_for_session(a, 0)).unwrap_or(0);
            for (otid, owrites) in self.active_write_footprints(aid_hint, &proj, &folder_norm) {
                if otid > 0 && !dep_ids.contains(&otid) && writes.iter().any(|w| owrites.iter().any(|ow| Self::footprints_overlap(w, ow))) { dep_ids.push(otid); }
            }
        }
        let (dep, dep_json) = (dep_ids.first().copied().unwrap_or(0), if dep_ids.is_empty() { String::new() } else { json!(dep_ids).to_string() });
        let due_at = Self::parse_schedule_ms(&t["due_at"], ts);
        let blocked_by = self.unresolved_deps(&dep_ids);
        let wait_prog = self.dep_wait_label(&blocked_by);
        let bound_aid = ext_agent.as_deref().map(|req| self.agent_for_session(req, 0));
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
        let (title_refined, init_started) = (t["title_refined"].as_i64().unwrap_or(0), if assignee != "owner" && init_status == "working" { ts } else { 0 });
        let tid = self.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,every,depends_on,depends_on_json,continue_agent,at,updated,provider,model,effort,mode,title_refined,assignee,due_at,estimated_mins,started_at) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            args!(request, proj.clone(), s(&t["title"]), s(&t["quote"]), nodes, level, init_status, init_agent, init_prog, every, dep, dep_json, cont, ts, ts, prov, model, effort, mode, title_refined, assignee, due_at, est_mins, init_started),
        );
        self.save_task_footprint((tid, init_agent.unwrap_or(0), ts), (&proj, &folder_norm), (&writes, &reads));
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
        let pa_plan = if b["personal_audit"].is_object() {
            let mode = hive_protocol::rules::personal_audit_mode(b["personal_audit"]["mode"].as_str().or_else(|| b["personal_audit"]["depth"].as_str()).unwrap_or("full"));
            let mut p = hive_protocol::rules::personal_audit_plan_for(mode);
            if b["personal_audit"]["exclude"].is_array() { p["exclude"] = b["personal_audit"]["exclude"].clone(); }
            if b["personal_audit"]["steps"].is_array() { p["steps"] = b["personal_audit"]["steps"].clone(); }
            if b["personal_audit"]["allow_screen"].as_bool() == Some(true) { p["allow_screen"] = json!(true); }
            if let Some(f) = b["personal_audit"]["focus"].as_str() { p["focus"] = json!(f); }
            if let Some(ms) = b["personal_audit"]["since_ms"].as_i64().filter(|&x| x > 0) { p["since_ms"] = json!(ms); }
            p["mode"] = json!(mode);
            Some(p)
        } else if b["personal_audit"].as_bool() == Some(true) {
            Some(hive_protocol::rules::personal_audit_plan())
        } else {
            None
        };
        let raw_prompt = if b["audit_plan"].is_object() { hive_protocol::rules::audit_session_prompt(&b["audit_plan"]) }
            else if let Some(ref pa) = pa_plan { hive_protocol::rules::personal_audit_prompt(pa) }
            else { let p = s(&b["prompt"]); if p.trim().is_empty() { s(&b["text"]) } else { p } };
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
        if !b["nodes"].is_array() || pa_plan.is_some() || nodes.iter().any(|n| n == "vm") {
            for r in self.db.all("select distinct kind from nodes order by seen desc", &[]) {
                let k = s(&r["kind"]);
                if matches!(k.as_str(), "browser" | "mac" | "windows" | "phone") && !nodes.iter().any(|n| n == &k) {
                    nodes.push(k);
                }
            }
        }
        let dev_node = { let n = s(&b["node"]); if !n.trim().is_empty() { n } else { s(&parent_ctx["edit_on_device"]) } };
        let transferred = b["workspace_transferred"].as_bool().unwrap_or(false);
        let on_device = !transferred && !folder.is_empty() && matches!(dev_node.as_str(), "mac" | "windows")
            && (b["edit_on_device"].as_bool() == Some(true) || !s(&parent_ctx["edit_on_device"]).is_empty() || !std::path::Path::new(&folder).is_dir());
        if on_device && !nodes.iter().any(|n| n == &dev_node) { nodes.push(dev_node.clone()); }
        if !folder.is_empty() && self.repo.as_deref().is_some_and(|r| crate::db::folder_matches(&folder, &r.to_string_lossy())) && !nodes.iter().any(|n| n == "hive") { nodes.push("hive".into()); }
        let (provider, model, mut effort) = super::model_routing::resolve_direct_runtime(self, b, parent_row.as_ref());
        let pa_mode = pa_plan.as_ref().map(|p| hive_protocol::rules::personal_audit_mode(&s(&p["mode"])).to_string()).unwrap_or_default();
        let pa_exclude: Vec<String> = pa_plan.as_ref().map(hive_protocol::rules::personal_audit_exclusions).unwrap_or_default();
        if effort.trim().is_empty() && !pa_mode.is_empty() { effort = if pa_mode == "sync" { "low" } else { "high" }.into(); }
        let is_goal = b["goal"].as_bool() == Some(true) || parent_ctx["goal"] == true || pa_plan.is_some() || Self::has_goal_command(&prompt) || Self::has_goal_command(&title);
        let now_ms = now();
        let delay_mins = b["delay_minutes"].as_i64().unwrap_or(0).clamp(0, 525_600);
        let run_at = { let p = Self::parse_schedule_ms(&b["run_at"], now_ms); if p > now_ms { p } else if delay_mins > 0 { now_ms + delay_mins * 60_000 } else { 0 } };
        let repeat_mins = b["repeat_every_mins"].as_i64().or_else(|| b["every"].as_i64()).unwrap_or(0).clamp(0, 43_200);
        let approved_draft = b["approved_draft"].as_bool().unwrap_or(false);
        let eff_parent_tid = super::project_lead::effective_parent_task_id(self, b, &proj, parent_tid, repeat_mins > 0 || pa_plan.is_some() || b["audit_plan"].is_object());
        let ctx = json!({"folder": folder, "project": proj, "provider": provider, "model": model, "effort": effort, "direct": true, "goal": is_goal, "personal_audit_mode": pa_mode, "personal_audit_exclude": pa_exclude, "edit_on_device": if on_device { dev_node.as_str() } else { "" }, "parent_task_id": eff_parent_tid, "handoff_from": s(&b["handoff_from"]), "run_at": run_at, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft});
        let rid = self.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,'',?,?,'direct','')", args!(now_ms, if s(&b["node"]).is_empty() { "direct".into() } else { s(&b["node"]) }, prompt.trim(), ctx));
        let wait_mins = if run_at > now_ms { ((run_at - now_ms) / 60_000).max(1) } else { 0 };
        let mut req_deps = Self::parse_depends_on(&b["depends_on"]);
        for d in Self::parse_depends_on(&b["depends_on_json"]) { if d > 0 && !req_deps.contains(&d) { req_deps.push(d); } }
        let blocked_by = self.unresolved_deps(&req_deps);
        let delay_msg = if run_at > now_ms {
            Some(format!("[scheduled] Queued on always-on server (in {wait_mins}m{}{})", if repeat_mins > 0 { format!(", repeats every {repeat_mins}m") } else { String::new() }, if approved_draft { " · draft approved upfront" } else { "" }))
        } else { self.dep_wait_label(&blocked_by) };
        let init_st = if !blocked_by.is_empty() { "waiting_on" } else if run_at > now_ms { "queued" } else { "open" };
        let mut tspec = json!({"title": title, "title_refined": i64::from(has_explicit_title), "quote": prompt.trim(), "project": proj, "nodes": nodes, "provider": provider, "model": model, "effort": effort, "estimated_mins": b["estimated_mins"], "every": if repeat_mins > 0 { 0 } else { b["every"].as_i64().unwrap_or(0).max(0) }, "mode": "direct", "status": init_st, "progress": delay_msg.clone().unwrap_or_default()});
        if !req_deps.is_empty() { tspec["depends_on"] = json!(req_deps); }
        let tid = self.add_task(rid, &tspec);
        if b["audit_plan"].is_object() { let _ = ops::set_task_view(self, tid, &hive_protocol::rules::render_audit_workspace_html(&b["audit_plan"]), &b["audit_plan"]); }
        else if let Some(ref pa) = pa_plan {
            let _ = ops::set_task_view(self, tid, &hive_protocol::rules::render_personal_audit_workspace_html(pa), pa);
            let mut patch = json!({"last_run_at": now()});
            if pa_mode != "sync" {
                patch["enabled"] = json!(b["personal_audit"]["continuous"].as_bool().unwrap_or(true));
                patch["exclude"] = json!(pa_exclude);
                if !provider.is_empty() { patch["provider"] = json!(provider); }
                if !model.is_empty() { patch["model"] = json!(model); }
                if !effort.is_empty() { patch["effort"] = json!(effort); }
            }
            let _ = crate::db::manager::save_index_life_config(self, &patch);
        }
        self.log(0, tid, 0, "owner", prompt.trim());
        if let Some(msg) = delay_msg {
            self.log(0, tid, 0, "hive", &msg); self.bump();
            return Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "provider": provider, "model": model, "effort": effort, "mode": "direct", "status": init_st, "run_at": run_at, "delay_minutes": wait_mins, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft}));
        }
        self.bump();
        if self.is_stub() { self.start_agent(tid); } else { let me = self.clone(); std::thread::spawn(move || me.start_agent(tid)); }
        Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "provider": provider, "model": model, "effort": effort, "mode": "direct", "status": "open", "run_at": 0, "delay_minutes": 0, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft}))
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
        let ts = now();
        let due = self.db.all("select t.id from tasks t join requests r on r.id=t.request_id where t.status='queued' and coalesce(t.assignee,'agent')!='owner' and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) between 1 and ? order by t.id limit 8", args!(ts));
        let mut fired = 0usize;
        for row in due {
            let tid = row["id"].as_i64().unwrap_or(0);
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

    pub fn maybe_run_continuous_index(self: &Arc<Self>) -> Option<i64> {
        let cfg = crate::db::manager::index_life_config(self);
        if cfg["enabled"] != true || !self.bg_budget_ok("continuous", 2) { return None; }
        let busy = self.db.get("select 1 from tasks t join requests r on r.id=t.request_id where t.status in ('open','working','queued','waiting_on') and (coalesce(json_extract(r.context,'$.personal_audit_mode'),'')!='' or coalesce(json_extract(r.context,'$.personal_audit_depth'),'')!='') limit 1", &[]).is_some();
        if busy { return None; }
        let ts = now();
        if self.db.get("select 1 from nodes where kind in ('browser','mac','windows','phone') and seen>=? limit 1", args!(ts - 600_000)).is_none() { return None; }
        let last_done = self.db.get("select coalesce(max(updated),0) as t from tasks where status='done' and coalesce(title,'') like 'Index My Life%'", &[]).and_then(|r| r["t"].as_i64()).unwrap_or(0);
        let last = cfg["last_run_at"].as_i64().unwrap_or(0).max(last_done);
        let interval_ms = cfg["interval_hours"].as_i64().unwrap_or(24).clamp(12, 168) * 3_600_000;
        let cooldown_ms = cfg["cooldown_mins"].as_i64().unwrap_or(720).clamp(360, 1440) * 60_000;
        let elapsed = ts.saturating_sub(last);
        let gaps = self.db.all("select id, scope, json_extract(data_json,'$.summary') as summary from objects where kind='hive_event' and status='open' and json_extract(data_json,'$.event_kind')='index_gap' order by id desc limit 5", &[]);
        let focus = gaps.iter().filter_map(|g| { let sum = s(&g["summary"]); (!sum.trim().is_empty()).then(|| format!("{}: {}", s(&g["scope"]), sum.trim())) }).collect::<Vec<_>>().join("; ");
        let fresh_act = self.db.get("select 1 from objects where kind='note' and status='open' and updated>? limit 1", args!(last)).is_some();
        if elapsed < interval_ms && ((focus.is_empty() && !fresh_act) || elapsed < cooldown_ms) { return None; }
        let prov = s(&cfg["provider"]);
        let sync_effort = { let e = s(&cfg["sync_effort"]); if !e.trim().is_empty() { e } else { "low".into() } };
        let sync_model = { let m = s(&cfg["sync_model"]); if !m.trim().is_empty() { m } else { let p = self.resolve_engine(&prov).map(|e| Self::engine_id(&e)).unwrap_or(self.engine_name()); self.provider_models(p).into_iter().find(|x| { let l = x.to_ascii_lowercase(); l.contains("flash") || l.contains("mini") || l.contains("haiku") }).unwrap_or_default() } };
        let started = self.start_direct_session(&json!({
            "title": "Index My Life (Incremental Sync)", "node": "continuous",
            "provider": prov, "model": sync_model, "effort": sync_effort,
            "personal_audit": {"mode": "sync", "since_ms": last, "exclude": cfg["exclude"], "focus": focus}
        })).ok()?;
        for g in &gaps { self.db.run("update objects set status='done', updated=? where id=?", args!(ts, g["id"].clone())); }
        started["id"].as_i64()
    }

    fn agent_for_session(&self, name: &str, task: i64) -> i64 {
        let (raw, bare) = crate::db::ops::session_args(name);
        let sql = format!(
            "select a.id from agents a where coalesce(a.role,'')!='subagent' and {} order by case when exists (select 1 from projects p where p.lead_agent_id=a.id) then 0 else 1 end, (select count(*) from tasks t where t.agent_id=a.id and t.status!='dropped') desc, a.id desc limit 1",
            crate::db::ops::SESSION_NAME_SQL
        );
        if let Some(a) = self.db.get(&sql, args!(raw, bare)) {
            let id = a["id"].as_i64().unwrap_or(0);
            if self.running.lock().unwrap().contains_key(&id) {
                self.db.run("update agents set updated=?1 where id=?2", args!(now(), id));
            } else {
                self.db.run("update agents set task_id=case when ?1>0 then ?1 else task_id end, role='external', kind='claude', status='working', updated=?2 where id=?3", args!(task, now(), id));
            }
            return id;
        }
        self.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'claude','external',?,'working',?,?)", args!(task, name, now(), now()))
    }

    fn ready_for_task(&self, agent: i64) -> bool {
        self.db.get("select 1 from agents a join tasks t on t.id=a.task_id where a.id=? and a.status in ('idle','done') and t.status='done'", args!(agent)).is_some()
            && !self.running.lock().unwrap().contains_key(&agent)
    }

    pub fn start_agent(self: &Arc<Self>, task_id: i64) {
        let _lock = self.assignments.lock().unwrap();
        let Some(task) = self.db.get("select * from tasks where id=?", args!(task_id)) else {
            return;
        };
        if s(&task["assignee"]) == "owner" || !matches!(s(&task["status"]).as_str(), "open" | "working" | "queued" | "waiting_on")
            || (task["agent_id"].as_i64().is_some() && s(&task["status"]) == "working") { return; }
        let selection = self.resolve_engine(&s(&task["provider"])).and_then(|eng| {
            let (model, effort) = self.resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))?;
            Ok((eng, model, effort))
        });
        let (eng, resolved_m, effort) = match selection {
            Ok(selection) => selection,
            Err(e) => {
                self.db.run(
                    "update tasks set status='needs', needs_is_error=1, why=?, need='Sign in on Accounts or choose another AI provider.', updated=? where id=?",
                    args!(e.clone(), now(), task_id),
                );
                self.log(0, task_id, 0, "hive", &e);
                self.bump();
                return;
            }
        };
        let kind = Self::worker_kind_for(&eng);
        let model = super::model_family(&eng, &resolved_m);
        let owner = task["agent_id"].as_i64().or_else(|| {
            let cont = task["continue_agent"].as_i64().unwrap_or(0);
            (cont > 0
                && self.db.get("select 1 from agents where id=? and kind=?", args!(cont, kind)).is_some()
                && self.ready_for_task(cont))
            .then_some(cont)
        });
        let agent = if let Some(aid) = owner {
            let own = self.db.get("select task_id, status from agents where id=?", args!(aid)).is_some_and(|r| r["task_id"].as_i64() == Some(task_id) && matches!(s(&r["status"]).as_str(), "idle" | "done"));
            if !own || self.running.lock().unwrap().contains_key(&aid) {
                self.db.run("update tasks set agent_id=?, status='queued' where id=?", args!(aid, task_id));
                if !self.ready_for_task(aid) { self.bump(); return; }
            }
            self.db.run("update agents set task_id=?, thread=null, tools='', status='working', updated=?, model=?, effort=? where id=?", args!(task_id, now(), model, effort, aid));
            aid
        } else {
            let role = super::project_lead::worker_role_for_task(self, &task);
            self.db.run("insert into agents(task_id,kind,role,name,status,at,updated,model,effort) values(?,?,?,?,'working',?,?,?,?)",
                args!(task_id, kind, role, short(&s(&task["title"]), 60), now(), now(), model, effort))
        };
        let ts = now();
        let upd = if owner.is_some() { "update tasks set agent_id=?, status='working', started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=?" } else { "update tasks set agent_id=?, status='working', started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=? and agent_id is null" };
        self.db.run(upd, args!(agent, ts, ts, task_id));
        self.spawn_turn(agent, "Start on your task now.".into());
        self.bump();
    }

    pub(crate) fn resolve_followup_task_id(&self, request_id: i64, agent_id: i64, text: &str) -> i64 {
        let rows = if agent_id > 0 {
            self.db.all(
                "select id, title, status, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(outcome,'') as outcome from tasks where (agent_id=? or (request_id=? and request_id>0)) and mode in ('checklist','external') and status!='dropped' order by id desc limit 60",
                args!(agent_id, request_id),
            )
        } else if request_id > 0 {
            self.db.all(
                "select id, title, status, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(outcome,'') as outcome from tasks where request_id=? and mode in ('checklist','external') and status!='dropped' order by id desc limit 60",
                args!(request_id),
            )
        } else {
            return 0;
        };
        if rows.is_empty() { return 0; }
        // 1. Explicit `Follow up on “Title”` or `Follow up on "Title"` quote line.
        for line in text.lines() {
            let trimmed = line.trim().trim_start_matches('>').trim();
            let tlow = trimmed.to_ascii_lowercase();
            if let Some(idx) = tlow.find("follow up on ") {
                let raw_t = trimmed[idx + "follow up on ".len()..]
                    .trim()
                    .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '”' | '`'))
                    .trim()
                    .to_ascii_lowercase();
                if raw_t.len() >= 6 {
                    if let Some(hit) = rows.iter().find(|r| {
                        let rt = s(&r["title"]).trim().to_ascii_lowercase();
                        !rt.is_empty() && (rt == raw_t || rt.contains(&raw_t) || raw_t.contains(&rt))
                    }) {
                        return hit["id"].as_i64().unwrap_or(0);
                    }
                }
            }
        }
        // 2. Quoted text (`> ...`) matching a waiting (`needs`) or completed checklist task's title/why/need/outcome.
        let quoted_lines: Vec<String> = text.lines()
            .filter_map(|l| l.trim().strip_prefix('>').map(|r| r.trim().to_ascii_lowercase()))
            .filter(|q| q.len() >= 18)
            .collect();
        if !quoted_lines.is_empty() {
            for prefer_needs in [true, false] {
                for r in &rows {
                    if prefer_needs && s(&r["status"]) != "needs" { continue; }
                    let hay = format!("{}\n{}\n{}\n{}", s(&r["title"]), s(&r["why"]), s(&r["need"]), s(&r["outcome"])).to_ascii_lowercase();
                    if quoted_lines.iter().any(|q| {
                        let needle = match q.char_indices().nth(80) { Some((i, _)) => &q[..i], None => q.as_str() };
                        hay.contains(needle)
                    }) {
                        return r["id"].as_i64().unwrap_or(0);
                    }
                }
            }
        }
        0
    }

    pub fn list_queued_messages(&self, task_id: i64) -> Vec<Value> {
        let aid = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        if aid > 0 { self.db.all("select id, at, from_task as follows_up_task_id, text from messages where kind='queued_owner' and seen=0 and (to_task=? or to_agent=?) order by id asc", args!(task_id, aid)) }
        else { self.db.all("select id, at, from_task as follows_up_task_id, text from messages where kind='queued_owner' and seen=0 and to_task=? order by id asc", args!(task_id)) }
    }

    pub fn queue_owner_message(self: &Arc<Self>, task_id: i64, text: &str, follows_up_task_id: i64) -> Result<Value, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() { return Err("Give a message to queue.".into()); }
        let task = self.db.get("select * from tasks where id=?", args!(task_id)).ok_or(format!("there's no task #{task_id}"))?;
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let a = (aid > 0).then(|| self.db.get("select * from agents where id=?", args!(aid))).flatten();
        let active_worker = a.as_ref().is_some_and(|ag| {
            let role = s(&ag["role"]);
            let is_busy_status = s(&task["status"]) == "working" || s(&ag["status"]) == "working";
            let is_running = self.running.lock().unwrap().contains_key(&aid);
            is_busy_status && (is_running || role == "external" || s(&ag["kind"]) == "claude" || self.is_stub())
        });
        if !active_worker {
            self.message_task_with_followup(task_id, 0, trimmed, "owner", follows_up_task_id)?;
            return Ok(json!({"ok": true, "queued": false, "queued_messages": self.list_queued_messages(task_id)}));
        }
        if self.is_dup_owner_msg(task_id, trimmed, "queue") {
            return Ok(json!({"ok": true, "queued": true, "queued_messages": self.list_queued_messages(task_id)}));
        }
        let mid = self.db.run(
            "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,?,?,?,'queued_owner',1,?,0)",
            args!(now(), follows_up_task_id, aid, task_id, trimmed),
        );
        self.bump();
        Ok(json!({"ok": true, "queued": true, "id": mid, "queued_messages": self.list_queued_messages(task_id)}))
    }

    pub fn cancel_queued_message(&self, task_id: i64, msg_id: i64) -> Result<Value, String> {
        let aid = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        if self.db.get("select id from messages where id=? and kind='queued_owner' and seen=0 and (to_task=? or (? > 0 and to_agent=?))", args!(msg_id, task_id, aid, aid)).is_none() { return Err("Queued message not found.".into()); }
        self.db.run("update messages set seen=1 where id=?", args!(msg_id));
        self.bump();
        Ok(json!({"ok": true, "queued_messages": self.list_queued_messages(task_id)}))
    }

    pub fn send_queued_message_now(self: &Arc<Self>, task_id: i64, msg_id: i64) -> Result<Value, String> {
        let aid = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        let row = self.db.get("select id, from_task, text from messages where id=? and kind='queued_owner' and seen=0 and (to_task=? or (? > 0 and to_agent=?))", args!(msg_id, task_id, aid, aid)).ok_or("Queued message not found.")?;
        self.db.run("update messages set seen=1 where id=?", args!(msg_id));
        self.message_task_with_followup(task_id, 0, &s(&row["text"]), "owner", row["from_task"].as_i64().unwrap_or(0))?;
        Ok(json!({"ok": true, "queued_messages": self.list_queued_messages(task_id)}))
    }

    pub(super) fn drain_queued_messages(self: &Arc<Self>, agent: i64, task_id: i64) -> bool {
        let rows = self.db.all(
            "select id, from_task, text from messages where kind='queued_owner' and seen=0 and (to_task=? or (? > 0 and to_agent=?)) order by id asc",
            args!(task_id, agent, agent),
        );
        if rows.is_empty() { return false; }
        let mut combined = Vec::new();
        let mut last_fu = 0i64;
        for r in &rows {
            let mid = r["id"].as_i64().unwrap_or(0);
            self.db.run("update messages set seen=1 where id=?", args!(mid));
            let txt = s(&r["text"]);
            if !txt.trim().is_empty() { combined.push(txt); }
            let fu = r["from_task"].as_i64().unwrap_or(0);
            if fu > 0 { last_fu = fu; }
        }
        if combined.is_empty() { self.bump(); return false; }
        let merged = combined.join("\n\n");
        let _ = self.message_task_with_followup(task_id, 0, &merged, "owner", last_fu);
        true
    }

    pub fn message_task(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str) -> Result<(), String> {
        self.message_task_with_followup(task_id, request, text, from, 0)
    }

    pub fn message_task_with_followup(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64) -> Result<(), String> {
        self.message_task_with_delivery(task_id, request, text, from, follows_up_task_id, false)
    }

    pub fn message_task_with_delivery(self: &Arc<Self>, mut task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64, desktop_delivered: bool) -> Result<(), String> {
        let mut task = self.db.get("select * from tasks where id=?", args!(task_id)).ok_or(format!("there's no task #{task_id}"))?;
        if s(&task["status"]) == "dropped" && from != "owner" { return Ok(()); }
        if from == "owner" && self.is_dup_owner_msg(task_id, text, "msg") { return Ok(()); }
        let (req_id, mut agent_opt) = (task["request_id"].as_i64().unwrap_or(request), task["agent_id"].as_i64());
        if from == "owner" {
            let explicit = if follows_up_task_id > 0 { follows_up_task_id } else if text.starts_with("Clarification selected:") { 0 } else { self.resolve_followup_task_id(req_id, agent_opt.unwrap_or(0), text) };
            if explicit > 0 {
                if let Some(aid) = agent_opt { self.evidence.lock().unwrap().entry(aid).or_default().pending_follows_up = explicit; }
                if explicit != task_id { if let Some(ft) = self.db.get("select * from tasks where id=?", args!(explicit)) { let fa = ft["agent_id"].as_i64(); if fa == agent_opt || fa.is_none() || (req_id > 0 && ft["request_id"].as_i64() == Some(req_id)) { task_id = explicit; task = ft; if fa.is_some() { agent_opt = fa; } } } }
            }
        }
        let dep_dropped = self.task_deps(&task).into_iter().any(|dep| self.db.get("select status from tasks where id=?", args!(dep)).is_some_and(|r| s(&r["status"]) == "dropped"));
        let Some(agent) = agent_opt else {
            self.log(0, task_id, request, from, text);
            let ts = now();
            if matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "done" | "queued" | "waiting_on") {
                let sql = if dep_dropped { "update tasks set status='open', depends_on=0, depends_on_json='', why=null, need=null, updated=? where id=?" } else { "update tasks set status='open', why=null, need=null, updated=? where id=?" };
                self.db.run(sql, args!(ts, task_id));
            } else { self.db.run("update tasks set updated=? where id=?", args!(ts, task_id)); }
            if from == "owner" { self.db.run("update tasks set reviewed_at=0 where id=?", args!(task_id)); ops::resolve_open_clarifications(self, task_id, 0, "owner_reply"); }
            self.bump();
            return Ok(());
        };
        if dep_dropped && matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "done") {
            self.db.run("update tasks set depends_on=0, depends_on_json='' where id=?", args!(task_id));
        }
        self.log(agent, task_id, request, from, text);
        let a = self.db.get("select * from agents where id=?", args!(agent)).ok_or("no such agent")?;
        let (was_needs, ts) = (s(&task["status"]) == "needs", now());
        if s(&a["role"]) == "external" || s(&a["kind"]) == "claude" {
            let was_idle = matches!(s(&a["status"]).as_str(), "idle" | "done");
            let has_unmet = s(&task["status"]) == "waiting_on" || !self.unresolved_deps(&self.task_deps(&task)).is_empty();
            self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
            if !has_unmet {
                let sql = if was_needs { "update tasks set status='working', why=null, need=null, progress='', view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status in ('needs','done','dropped','idle')" } else { "update tasks set status='working', why=null, need=null, progress='', updated=? where id=? and status in ('needs','done','dropped','idle')" };
                self.db.run(sql, args!(ts, task_id));
            }
            if from == "owner" { self.db.run("update tasks set reviewed_at=case when id=?1 then 0 else reviewed_at end, progress=case when status='working' then '' else progress end, updated=?2 where id=?1 or (agent_id=?3 and coalesce(mode,'worker')!='checklist' and status='working')", args!(task_id, ts, agent)); ops::resolve_open_clarifications(self, task_id, 0, "owner_reply"); }
            if desktop_delivered { self.bump(); return Ok(()); }
            let msg_text = format!("From {from} about task #{task_id}: {text}");
            let msg_id = self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(ts, agent, task_id, &msg_text));
            self.bump();
            #[cfg(not(test))]
            self.schedule_external_resume(&s(&a["name"]), task_id, msg_id, &msg_text, was_idle);
            #[cfg(test)]
            let _ = (msg_id, was_idle);
            return Ok(());
        }
        if from == "handoff" && was_needs {
            self.db.run("update tasks set updated=? where id=?", args!(ts, task_id));
            self.bump();
            return Ok(());
        }
        if matches!(s(&task["status"]).as_str(), "idle" | "needs" | "done" | "dropped" | "queued" | "waiting_on") {
            let sql = if was_needs { "update tasks set status='working', why=null, need=null, progress='', view_rev=coalesce(view_rev,0)+1, updated=? where id=?" } else { "update tasks set status='working', why=null, need=null, progress='', updated=? where id=?" };
            self.db.run(sql, args!(ts, task_id));
        }
        if from == "owner" { self.db.run("update tasks set reviewed_at=case when id=?1 then 0 else reviewed_at end, progress=case when status='working' then '' else progress end, updated=?2 where id=?1 or (agent_id=?3 and coalesce(mode,'worker')!='checklist' and status='working')", args!(task_id, ts, agent)); ops::resolve_open_clarifications(self, task_id, 0, "owner_reply"); }
        let (root_tid, is_ck) = (a["task_id"].as_i64().unwrap_or(0), s(&task["mode"]) == "checklist");
        if is_ck && root_tid > 0 && root_tid != task_id {
            self.db.run("update tasks set status='working', progress='', updated=? where id=? and status in ('idle','done','dropped','queued')", args!(ts, root_tid));
        } else if a["task_id"] != task["id"] {
            let busy = self.running.lock().unwrap().contains_key(&agent) || s(&a["status"]) == "working";
            if busy {
                self.db.run("update tasks set status='queued', updated=? where id=?", args!(ts, task_id));
                self.bump();
                return Ok(());
            }
            self.db.run("update agents set task_id=?, updated=? where id=?", args!(task_id, ts, agent));
        }
        let _lock = self.assignments.lock().unwrap();
        self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        if let Some(ev) = self.evidence.lock().unwrap().get_mut(&agent) { ev.gate_rejections = 0; ev.last_gate_tag.clear(); }
        let prompt = if is_ck && root_tid > 0 && root_tid != task_id { format!("Message from {from} about task #{task_id}: {text}") } else { format!("Message from {from}: {text}") };
        self.spawn_turn(agent, prompt);
        Ok(())
    }

    pub fn update_task_config(self: &Arc<Self>, tid: i64, b: &Value) -> Result<Value, String> {
        if b["provider"].is_null() && b["model"].is_null() && b["effort"].is_null() && !s(&b["title"]).trim().is_empty() {
            if self.db.get("select 1 from tasks where id=?", args!(tid)).is_none() { return Err("No such task.".into()); }
            let title = short(s(&b["title"]).trim(), 96);
            self.db.run("update tasks set title=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(title.clone(), now(), tid));
            self.bump(); return Ok(json!({"ok":true,"title":title,"resumed":false}));
        }
        let (aid, canon_prov, stored_m, effort, resume_mode) = {
            let _lock = self.assignments.lock().unwrap();
            let Some(t) = self.db.get("select id,agent_id,status,provider,model,effort from tasks where id=?", args!(tid)) else { return Err("No such task.".into()); };
            let old_prov = s(&t["provider"]);
            let req_prov = { let p = s(&b["provider"]); if !p.trim().is_empty() { p.trim().into() } else { old_prov.clone() } };
            let eng = self.resolve_engine(&req_prov)?;
            let canon_prov = Self::engine_id(&eng);
            let aid = t["agent_id"].as_i64().unwrap_or(0);
            let old_agent = (aid > 0).then(|| self.db.get("select kind, role from agents where id=?", args!(aid))).flatten();
            let is_external = old_agent.as_ref().is_some_and(|a| s(&a["role"]) == "external");
            let new_kind = Self::worker_kind_for(&eng);
            let prov_changed = !old_prov.eq_ignore_ascii_case(canon_prov) || old_agent.as_ref().is_some_and(|a| !is_external && s(&a["kind"]) != new_kind);
            let raw_m = if !b["model"].is_null() { s(&b["model"]) } else if prov_changed { String::new() } else { s(&t["model"]) };
            let raw_e = if !b["effort"].is_null() { s(&b["effort"]) } else { s(&t["effort"]) };
            let (resolved_m, effort) = self.resolve_worker_selection(&eng, &raw_m, &raw_e)?;
            let stored_m = super::model_family(&eng, &resolved_m).to_owned();
            // Keep automatic requests unpinned across account changes and preserve explicit IDs.
            let requested = raw_m.trim();
            let new_title = s(&b["title"]);
            if !new_title.trim().is_empty() {
                self.db.run("update tasks set title=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(short(new_title.trim(), 96), now(), tid));
            }
            self.db.run("update tasks set provider=?, model=?, effort=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(canon_prov, requested, effort, now(), tid));
            if aid > 0 && !is_external {
                if prov_changed { self.db.run("update agents set kind=?, model=?, effort=?, thread=NULL, updated=? where id=? or task_id=?", args!(new_kind, stored_m, effort, now(), aid, tid)); }
                else { self.db.run("update agents set kind=?, model=?, effort=?, updated=? where id=? or task_id=?", args!(new_kind, stored_m, effort, now(), aid, tid)); }
            }
            let st = s(&t["status"]);
            let cfg_changed = prov_changed || requested != s(&t["model"]) || effort != s(&t["effort"]);
            let want_resume = b["resume"].as_bool().unwrap_or(cfg_changed);
            let mode = if want_resume && !is_external && (matches!(st.as_str(), "needs" | "queued" | "idle") || (st == "working" && cfg_changed)) {
                self.db.run("update tasks set why=NULL, need=NULL, progress='', status=?, updated=? where id=?", args!(if aid > 0 { "working" } else { "open" }, now(), tid));
                if aid > 0 { self.db.run("update agents set status='working', updated=? where id=?", args!(now(), aid)); 1u8 } else { 2u8 }
            } else { 0u8 };
            (aid, canon_prov, stored_m, effort, mode)
        };
        let lbl = crate::setup::label(canon_prov);
        if resume_mode == 1 {
            self.kill_running(aid);
            self.nudges.lock().unwrap().remove(&aid);
            self.rechecked.lock().unwrap().remove(&aid);
            if let Some(ev) = self.evidence.lock().unwrap().get_mut(&aid) { ev.gate_rejections = 0; ev.last_gate_tag.clear(); }
            self.log(aid, tid, 0, "hive", &format!("Switched to {lbl} ({stored_m} · {effort}) — resuming."));
            self.spawn_turn(aid, format!("Model/provider switched to {lbl} ({stored_m} · {effort}) — continue your task right where you left off."));
        } else if resume_mode == 2 {
            self.log(0, tid, 0, "hive", &format!("Switched to {lbl} ({stored_m} · {effort}) — starting now."));
            let me = self.clone();
            std::thread::spawn(move || me.start_agent(tid));
        }
        self.bump();
        Ok(json!({"ok":true,"provider":canon_prov,"model":stored_m,"effort":effort,"resumed":resume_mode > 0}))
    }

    /// 1-click handoff of a session between Local-First Mac and 24/7 Cloud VM (with optional auto-failover on Mac sleep).
    pub fn handoff_task_node(self: &Arc<Self>, tid: i64, target: &str, reason: &str) -> Result<Value, String> {
        let tgt = target.trim().to_ascii_lowercase();
        if !matches!(tgt.as_str(), "mac" | "vm" | "auto") {
            return Err("Target must be `mac`, `vm`, or `auto`.".into());
        }
        let t = self.db.get("select id, request_id, agent_id, status, nodes from tasks where id=?", args!(tid)).ok_or("No such task.")?;
        let req_id = t["request_id"].as_i64().unwrap_or(0);
        let aid = t["agent_id"].as_i64().unwrap_or(0);
        let mut nodes = list(&t["nodes"]);
        let want_node = if tgt == "mac" { "mac" } else { "vm" };
        if !nodes.iter().any(|n| n == want_node) { nodes.push(want_node.into()); }
        if req_id > 0 {
            if let Some(req_row) = self.db.get("select context from requests where id=?", args!(req_id)) {
                let mut ctx: Value = serde_json::from_str(&s(&req_row["context"])).unwrap_or_else(|_| json!({}));
                if !ctx.is_object() { ctx = json!({}); }
                if let Some(m) = ctx.as_object_mut() {
                    m.insert("execution_target".into(), json!(tgt));
                    m.insert("edit_on_device".into(), json!(if tgt == "mac" { "mac" } else { "" }));
                    m.insert("auto_failover".into(), json!(true));
                }
                self.db.run("update requests set context=? where id=?", args!(ctx.to_string(), req_id));
            }
        }
        let ts = now();
        self.db.run("update tasks set nodes=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(json!(nodes).to_string(), ts, tid));
        let note = if reason.trim().is_empty() {
            format!("Execution target switched to {}.", if tgt == "mac" { "Mac (Local-First)" } else { "24/7 Cloud VM" })
        } else {
            format!("Handed off to {} ({})", if tgt == "mac" { "Mac (Local-First)" } else { "24/7 Cloud VM" }, reason.trim())
        };
        self.log(aid, tid, 0, "hive", &note);
        self.bump();
        Ok(json!({"ok": true, "task_id": tid, "target": tgt, "note": note}))
    }

    /// Record Mac sleep/wake power transitions and automatically fail over active Mac-local tasks to 24/7 Cloud VM on sleep.
    pub fn handle_node_power(self: &Arc<Self>, node_kind: &str, power_state: &str) -> Value {
        let kind = if node_kind.trim().is_empty() { "mac" } else { node_kind.trim() };
        let st = power_state.trim().to_ascii_lowercase();
        let ts = now();
        let mut handed_off = Vec::new();
        if st == "sleeping" || st == "offline" {
            let rows = self.db.all(
                "select t.id, r.context from tasks t join requests r on r.id=t.request_id where t.status in ('working','open','queued','waiting_on') and t.mode!='checklist'",
                &[],
            );
            for r in rows {
                let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or_else(|_| json!({}));
                let on_dev = s(&ctx["edit_on_device"]);
                let exec_tgt = s(&ctx["execution_target"]);
                if on_dev == kind || exec_tgt == kind {
                    let tid = r["id"].as_i64().unwrap_or(0);
                    if tid > 0 && self.handoff_task_node(tid, "vm", &format!("{kind} went to sleep — automatic Cloud VM failover")).is_ok() {
                        handed_off.push(tid);
                    }
                }
            }
        }
        self.db.run("update nodes set meta=json_set(coalesce(meta,'{}'), '$.power', ?, '$.power_at', ?) where kind=?", args!(st.clone(), ts, kind));
        self.bump();
        json!({"ok": true, "node": kind, "state": st, "handed_off": handed_off})
    }

    pub fn start_now(&self, task_id: i64) -> Result<(), String> {
        let _lock = self.assignments.lock().unwrap();
        let t = self.db.get("select status, coalesce(assignee,'agent') as assignee from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        if s(&t["assignee"]) == "owner" { return Ok(()); }
        if !matches!(s(&t["status"]).as_str(), "queued" | "waiting_on") { return Err(format!("it's {}, not waiting", s(&t["status"]))); }
        self.db.run("update tasks set agent_id=null, status='open', updated=? where id=?", args!(now(), task_id));
        self.bump();
        Ok(())
    }

    fn halt_task_locked(self: &Arc<Self>, task_id: i64, drop_it: bool) -> Result<(), String> {
        let task = self.db.get("select status, agent_id, request_id from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        let st = s(&task["status"]);
        let aid_row = task["agent_id"].as_i64().unwrap_or(0);
        let req_row = task["request_id"].as_i64().unwrap_or(0);
        if !drop_it && !matches!(st.as_str(), "open" | "queued" | "waiting_on" | "working" | "needs") {
            return Err(format!("task is {st}, cannot pause"));
        }
        let ts = now();
        let (sql, child_sql) = if drop_it {
            ("update tasks set status='dropped', updated=? where id=?", "select t.id from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','queued','waiting_on','working','needs','idle') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1")
        } else {
            ("update tasks set status='idle', progress='Paused by owner.', updated=? where id=?", "select t.id from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','queued','waiting_on','working','needs') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1")
        };
        self.db.run(sql, args!(ts, task_id));
        self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, task_id));
        if drop_it {
            let sib_ids: Vec<i64> = if aid_row > 0 { self.db.all("select id from tasks where id!=? and agent_id=? and status!='dropped'", args!(task_id, aid_row)) }
                else if req_row > 0 { self.db.all("select id from tasks where id!=? and request_id=? and status!='dropped'", args!(task_id, req_row)) }
                else { vec![] }.into_iter().filter_map(|r| r["id"].as_i64()).collect();
            for sid in sib_ids {
                self.db.run("update tasks set status='dropped', updated=? where id=?", args!(ts, sid));
                self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, sid));
                ops::resolve_open_clarifications(self, sid, aid_row, "task_dropped");
            }
            ops::resolve_open_clarifications(self, task_id, aid_row, "task_dropped");
        }
        for cid in self.db.all(child_sql, args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()) {
            let _ = self.halt_task_locked(cid, drop_it);
        }
        let mut aids: Vec<i64> = self.db.all("select id from agents where task_id=?", args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()).collect();
        if let Some(aid) = task["agent_id"].as_i64().filter(|&id| id > 0 && !aids.contains(&id)) { aids.push(aid); }
        for aid in aids {
            self.kill_running(aid);
            self.release_all(aid);
            self.nudges.lock().unwrap().remove(&aid);
            self.rechecked.lock().unwrap().remove(&aid);
            self.db.run("update agents set status='idle', updated=? where id=? and task_id=?", args!(ts, aid, task_id));
        }
        if !drop_it { self.log(0, task_id, 0, "hive", "Paused by owner."); }
        self.bump();
        Ok(())
    }

    pub fn pause_task(self: &Arc<Self>, task_id: i64) -> Result<(), String> {
        let _lock = self.assignments.lock().unwrap();
        self.halt_task_locked(task_id, false)
    }

    pub fn resume_task(self: &Arc<Self>, task_id: i64) -> Result<(), String> {
        let task = self.db.get("select status, agent_id from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        if !matches!(s(&task["status"]).as_str(), "idle" | "queued" | "waiting_on" | "needs") {
            return Err(format!("task is {}, not paused", s(&task["status"])));
        }
        if task["agent_id"].as_i64().is_some_and(|id| id > 0) {
            return self.message_task(task_id, 0, "Resume where you left off.", "owner");
        }
        self.db.run("update tasks set status='open', progress='Resuming…', why=null, need=null, updated=? where id=?", args!(now(), task_id));
        self.log(0, task_id, 0, "hive", "Resumed by owner.");
        self.bump();
        let me = self.clone();
        std::thread::spawn(move || me.start_agent(task_id));
        Ok(())
    }

    pub fn drop_task(self: &Arc<Self>, task_id: i64) {
        let _lock = self.assignments.lock().unwrap();
        let _ = self.halt_task_locked(task_id, true);
    }

    pub fn unblock_dependents(self: &Arc<Self>, completed_tid: i64) -> Vec<i64> {
        crate::db::catchup_view::unblock_dependents(self, completed_tid)
    }

    fn advance_or_set_agent_status(&self, agent: i64, fallback_status: &str) {
        let is_ext = self.db.get("select kind, coalesce(role,'') as role from agents where id=?", args!(agent)).is_some_and(|a| s(&a["kind"]) == "claude" || s(&a["role"]) == "external");
        let sql = if is_ext { "select id from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status in ('working','open') order by case status when 'working' then 0 else 1 end, id desc limit 1" } else { "select id from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status='working' order by id desc limit 1" };
        if let Some(next_id) = self.db.get(sql, args!(agent)).and_then(|r| r["id"].as_i64()) { self.db.run("update agents set task_id=?, status='working', updated=? where id=?", args!(next_id, now(), agent)); }
        else { self.db.run("update agents set status=?, updated=? where id=?", args!(fallback_status, now(), agent)); }
    }

    pub(super) fn close_agent_tabs(self: &Arc<Self>, task: i64) {
        let tabs = self.agent_tabs.lock().unwrap().remove(&task).unwrap_or_default();
        if tabs.is_empty() { return; }
        let hive = Arc::clone(self);
        std::thread::spawn(move || {
            for (node_id, tab_id) in tabs {
                if let Some(node) = hive.db.get("select id, kind, name, seen, tools from nodes where id=?", args!(node_id)) {
                    let _ = hive.call_node(&node, "browser_close", &json!({"tab": tab_id}), 0, 15);
                }
            }
        });
    }

    pub(super) fn finish(self: &Arc<Self>, agent: i64, task: i64, e: &Value) -> bool {
        let info = self.db.get("select request_id, project, title, status, coalesce(mode,'worker') as mode, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(controls_json,'') as controls_json, coalesce(why,'') as why, coalesce(need,'') as need, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let (req_id, proj, title, mode) = (info["request_id"].as_i64().unwrap_or(0), s(&info["project"]), s(&info["title"]), s(&info["mode"]));
        let reply_txt = s(&e["reply"]);
        if !reply_txt.trim().is_empty() {
            let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default();
            if prev.trim() != reply_txt.trim() { self.log(agent, task, 0, "agent", reply_txt.trim()); }
        }
        if e["done"] == true {
            let (out, out_html, out_diff, out_ctrl) = (!matches!(mode.as_str(), "checklist" | "external")).then(|| crate::db::catchup_view::resolve_direct_session_deliverable(self, task, agent, req_id, &s(&e["outcome"]), &s(&e["outcome_html"]), &s(&e["outcome_diff"]), &s(&info["controls_json"]))).flatten().unwrap_or_else(|| (s(&e["outcome"]), s(&e["outcome_html"]), s(&e["outcome_diff"]), s(&info["controls_json"])));
            let summary_src = if !out.trim().is_empty() { out.as_str() } else if !out_diff.trim().is_empty() { "Diff attached" } else { "Rich outcome attached" };
            let prog = format!("[done] {}", short(summary_src, 240));
            let ts = now();
            let chg = i64::from(s(&info["status"]) != "done" || s(&info["outcome"]).trim() != out.trim() || (!out_html.is_empty() && s(&info["outcome_html"]).trim() != out_html.trim()) || (!out_diff.is_empty() && s(&info["outcome_diff"]).trim() != out_diff.trim()));
            if e["manual"] == true { self.db.run("update tasks set status='done', needs_is_error=0, resume_at=0, why=null, need=null, outcome=?, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, controls_json=case when ?!='' then ? else controls_json end, progress=?, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=max(coalesce(reviewed_at,0), coalesce(nullif(updated,0), at, ?)), updated=coalesce(nullif(updated,0), at, ?) where id=?", args!(out, out_html, out_html, out_diff, out_diff, out_ctrl, out_ctrl, prog, ts, ts, ts, task)); }
            else { self.db.run("update tasks set status='done', needs_is_error=0, resume_at=0, why=null, need=null, outcome=?, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, controls_json=case when ?!='' then ? else controls_json end, progress=?, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(out, out_html, out_html, out_diff, out_diff, out_ctrl, out_ctrl, prog, ts, chg, chg, ts, task)); }
            self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, task));
            ops::resolve_open_clarifications(self, task, agent, "task_done");
            self.advance_or_set_agent_status(agent, "done");
            self.release_all(agent);
            self.close_agent_tabs(task);
            self.log(agent, task, 0, "done", &out);
            ops::record_project_outcome(self, &proj, task, &title, &out);
            self.log(0, task, 0, "worker", &format!("Task #{task} ({}) done: {}", short(&title, 100), short(&out, 240)));
            crate::db::life_os::complete_linked_opportunity(self, task, &out);
            self.unblock_dependents(task);
            if let Some(pid) = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from requests r where r.id=?", args!(req_id)).and_then(|r| r["pid"].as_i64()).filter(|&p| p > 0 && p != task) {
                let _ = self.message_task(pid, 0, &format!("Subagent #{task} ({}) finished: {}", short(&title, 80), short(&out, 400)), "handoff");
            }
        } else {
            let unresolved = self.unresolved_deps(&self.task_deps(&info));
            if !unresolved.is_empty() {
                let wait_lbl = unresolved.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                let (w, no, nh, nd) = (s(&e["why"]), s(&e["outcome"]).trim().to_string(), s(&e["outcome_html"]).trim().to_string(), s(&e["outcome_diff"]).trim().to_string());
                let prog = if !w.trim().is_empty() && !w.trim().to_ascii_lowercase().starts_with("[blocked]") { format!("Waiting on {wait_lbl} — {}", short(w.trim(), 180)) } else { format!("Waiting on {wait_lbl}") };
                self.db.run("update tasks set status='waiting_on', needs_is_error=0, resume_at=0, why=null, need=null, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress=?, updated=? where id=?", args!(no.as_str(), no.as_str(), nh.as_str(), nh.as_str(), nd.as_str(), nd.as_str(), prog.clone(), now(), task));
                ops::resolve_open_clarifications(self, task, agent, "waiting_on");
                ops::expire_takeover_approvals(self, agent);
                self.advance_or_set_agent_status(agent, "idle");
                self.log(agent, task, 0, "progress", &prog);
                self.log(0, task, 0, "worker", &format!("Task #{task} ({}) waiting on {wait_lbl}", short(&title, 100)));
            } else if !s(&e["why"]).trim().is_empty() && !s(&e["need"]).trim().is_empty() {
                if let Some(apr) = self.turn_decided_approval(agent, task) { self.resume_from_decided_approval(agent, task, &apr); return true; }
                let has_apr = ops::has_pending_approval(self, agent, task);
                let (why, need) = (s(&e["why"]), s(&e["need"]));
                let prog = if has_apr { "Waiting for approval in floating window".into() } else { format!("[blocked] {}", short(&need, 240)) };
                let (nw, nn, no, nh, nd) = (if has_apr { "" } else { why.as_str() }, if has_apr { "" } else { need.as_str() }, s(&e["outcome"]).trim().to_string(), s(&e["outcome_html"]).trim().to_string(), s(&e["outcome_diff"]).trim().to_string());
                let chg = i64::from(s(&info["status"]) != "needs" || s(&info["why"]).trim() != nw.trim() || s(&info["need"]).trim() != nn.trim() || (!no.is_empty() && s(&info["outcome"]).trim() != no.as_str()) || (!nh.is_empty() && s(&info["outcome_html"]).trim() != nh.as_str()) || (!nd.is_empty() && s(&info["outcome_diff"]).trim() != nd.as_str()));
                self.db.run("update tasks set status='needs', needs_is_error=?, resume_at=0, why=?, need=?, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress=?, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(i64::from(e["is_error"] == true), nw, nn, no.as_str(), no.as_str(), nh.as_str(), nh.as_str(), nd.as_str(), nd.as_str(), prog, chg, chg, now(), task));
                if !has_apr { ops::save_clarification_with_fields(self, task, &why, &need, &e["options"], &e["fields"]); }
                ops::expire_takeover_approvals(self, agent);
                self.db.run("update tasks set view_rev=coalesce(view_rev,0)+1 where id=?", args!(task));
                self.advance_or_set_agent_status(agent, "idle");
                if !has_apr {
                    self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
                    self.log(0, task, 0, "worker", &format!("Task #{task} ({}) needs owner: {}", short(&title, 100), short(&need, 200)));
                    if !self.local.is_empty() {
                        self.maybe_schedule_monitor(task, "needs", &format!("Task #{task} ({}) stopped needing help: {why} | Needs: {need}. Inspect task #{task}; unblock via manage_worker if you can, else leave a clear note (or empty reply if already clear).", short(&title, 100)));
                    }
                }
            } else { return false; }
        }
        self.monitors.lock().unwrap().remove(&task);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
        let _ = self.drain_queued_messages(agent, task);
        true
    }

    pub fn end_task(self: &Arc<Self>, task: i64, e: &Value) -> Result<(), String> {
        let agent = self.db.get("select agent_id from tasks where id=?", args!(task)).and_then(|r| r["agent_id"].as_i64()).ok_or(format!("there's no task #{task} with an agent"))?;
        if e["done"] == true {
            if let Err((tag, msg)) = self.check_completion_gates(agent, task, e) { self.log(agent, task, 0, "gate", tag); return Err(msg); }
        } else {
            let mut passed_deps = Self::parse_depends_on(&e["depends_on"]);
            for d in Self::parse_depends_on(&e["depends_on_json"]) { if d > 0 && !passed_deps.contains(&d) { passed_deps.push(d); } }
            if !passed_deps.is_empty() { self.update_task_depends_on(task, &json!(passed_deps))?; }
            if e["is_error"] != true && !s(&e["need"]).trim().is_empty() { self.check_browser_autonomy_before_punt(agent, task, &format!("{} {}", s(&e["why"]), s(&e["need"])))?; }
        }
        if self.finish(agent, task, e) {
            if let Some(infs) = e["influences"].as_array().filter(|x| !x.is_empty()) {
                crate::db::catchup_view::record_influences(self, agent, task, "end_tasks", infs);
            }
            Ok(())
        } else {
            Err("Say done with outcome, or needs with why and need.".into())
        }
    }

    /// The owner worked a control in a task's live view: save the state they changed, then steer the task's agent with the exact action.
    pub fn view_action(self: &Arc<Self>, task_id: i64, action: &Value) -> Result<Value, String> {
        let state = ops::task_state(self, task_id, &action["state"])?;
        let kind = s(&action["kind"]);
        if kind == "clarify" || !s(&action["choice"]).trim().is_empty() {
            let mut res = ops::answer_clarification(self, task_id, action)?;
            res["state"] = state;
            return Ok(res);
        }
        self.message_task(task_id, 0, &ops::action_text("this task's live view", action, &state), "owner")?;
        Ok(json!({"ok": true, "state": state}))
    }

    /// A new request from the owner for the orchestrator to plan.
    pub fn owner_request(&self, node: &str, text: &str, context: &Value) -> i64 {
        let rid = self.db.run("insert into requests(at,node,agent,text,context) values(?,?,'',?,?)", args!(now(), node, text, context.clone()));
        self.log(0, 0, rid, &format!("owner via {node}"), text);
        self.bump();
        rid
    }

    /// "Tweak with Agent": open a session whose live view is the interface itself, so the owner can point at any part and say what to change.
    pub fn tweak_app(self: &Arc<Self>, slug: &str) -> Result<Value, String> {
        let app = ops::list_apps(self).into_iter().find(|a| a["slug"] == slug).ok_or("No such app.")?;
        let title = s(&app["title"]);
        let task = self.start_direct_session(&json!({
            "title": format!("Tweak {title}"),
            "prompt": format!("Customize my installed interface \"{title}\" (`{slug}`). It is this task's live view: I'll point at parts of it and say what to change. Read its HTML with ui(action=\"export_addon\", slug=\"{slug}\"), save each change with ui(action=\"publish_app\", slug=\"{slug}\"), then show it again with ui(action=\"use_interface\", slug=\"{slug}\")."),
        }))?;
        ops::use_interface(self, task["id"].as_i64().unwrap_or(0), slug, &Value::Null)?;
        Ok(task)
    }

}
