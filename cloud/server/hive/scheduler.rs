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
                let mut last_run = std::time::Instant::now();
                loop {
                    let seen = *me.changed.0.lock().unwrap();
                    let next_due_ms = me.db.get("select min(due) as m from (select cast(json_extract(r.context,'$.run_at') as integer) as due from tasks t join requests r on r.id=t.request_id where t.status='queued' and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)>0 union all select resume_at as due from tasks where status='queued' and coalesce(resume_at,0)>0)", &[])
                        .and_then(|r| r["m"].as_i64()).map(|ts| (ts - now()).clamp(1000, 300_000) as u64).unwrap_or(300_000);
                    me.wait_until(next_due_ms, || (*me.changed.0.lock().unwrap() != seen).then_some(()));
                    if me.is_stub() { continue; }
                    let pending = me.db.get("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
                    let last_mgr = me.db.get("select coalesce(cast(json_extract(data_json,'$.last_run_at') as integer),0) as t from objects where kind='manager_status' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| r["t"].as_i64()).unwrap_or(0);
                    let periodic_due = last_run.elapsed() >= Duration::from_secs(1800) && (
                        me.db.get("select 1 from memory where updated>? limit 1", args!(last_mgr)).is_some()
                        || me.db.get("select 1 from objects where kind not in ('manager_status','hive_event','life_pulse') and updated>? limit 1", args!(last_mgr)).is_some()
                        || me.db.get("select 1 from tasks where status='done' and updated>? limit 1", args!(last_mgr)).is_some()
                    );
                    if pending >= 3 || (pending > 0 && last_run.elapsed() >= Duration::from_secs(90)) || periodic_due {
                        let _ = crate::db::manager::run_manager_cycle(&me);
                        last_run = std::time::Instant::now();
                    }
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
        loop {
            self.tick();
            let seen = *self.changed.0.lock().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            self.wait_until(3000, || (*self.changed.0.lock().unwrap() != seen).then_some(()));
        }
    }

    pub fn external_check_in(&self, agent: i64) {
        let was_idle = self.db.get("select status from agents where id=? and kind='claude'", args!(agent)).is_some_and(|r| s(&r["status"]) != "working");
        self.db.run("update agents set status='working', updated=? where id=? and kind='claude' and exists (select 1 from tasks where agent_id=agents.id and status in ('idle','working'))", args!(now(), agent));
        self.db.run("update tasks set status='working', updated=? where agent_id=? and status in ('idle','working')", args!(now(), agent));
        if was_idle { self.bump(); }
    }

    pub fn external_idle(self: &Arc<Self>, agent: i64) {
        self.db.run("update tasks set status='idle', updated=? where agent_id=? and status='working'", args!(now(), agent));
        self.db.run("update agents set status='idle', updated=? where id=? and kind='claude' and status='working'", args!(now(), agent));
        self.release_all(agent);
    }

    pub fn notify_agent_event(self: &Arc<Self>, agent: i64, task_id: i64, event: &str, text: &str) {
        let aid = if agent > 0 { agent } else { self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0) };
        if aid <= 0 { return; }
        let Some(a) = self.db.get("select role, kind, name from agents where id=?", args!(aid)) else { return };
        if s(&a["role"]) == "external" || s(&a["kind"]) == "claude" {
            let msg_text = format!("[{event}] {text}");
            let msg_id = self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(now(), aid, task_id, &msg_text));
            self.bump();
            #[cfg(not(test))]
            self.maybe_resume_external_cli(&s(&a["name"]), task_id, msg_id, &msg_text);
            #[cfg(test)]
            let _ = msg_id;
        } else if task_id > 0 && !self.running.lock().unwrap().contains_key(&aid) {
            let _ = self.message_task(task_id, 0, text, "owner");
        } else {
            if task_id > 0 { self.log(aid, task_id, 0, "owner", text); }
            self.bump();
        }
    }

    pub(crate) fn reconcile_statuses(&self) {
        // A stopped worker cannot leave its task claiming to be running. Keep the
        // activity timestamp so the watchdog can still supervise unfinished work.
        self.db.run(
            "update tasks set status='idle' where status='working' and coalesce(updated,at,0)<? and agent_id in (select id from agents where status='idle')",
            args!(now() - 120_000),
        );
        self.db.run(
            "update agents set status=case when (select status from tasks where id=agents.task_id)='done' then 'done' else 'idle' end where status='working' and exists (select 1 from tasks where id=agents.task_id and status in ('done','dropped','needs'))",
            &[],
        );
        self.db.run("update tasks set status='done' where status in ('idle','queued') and trim(coalesce(outcome,''))!=''", &[]);
        let live: std::collections::HashSet<i64> = self.running.lock().unwrap().keys().copied().collect();
        for q in self.db.all("select t.id, t.agent_id, coalesce(t.resume_at,0) as resume_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t join agents a on a.id=t.agent_id where t.status='queued' and a.task_id=t.id and a.status in ('idle','done') and coalesce(t.updated,t.at,0)<?", args!(now() - 300_000)) {
            let (tid, aid) = (q["id"].as_i64().unwrap_or(0), q["agent_id"].as_i64().unwrap_or(0));
            if live.contains(&aid) || q["resume_at"].as_i64().unwrap_or(0) > now() || !self.unresolved_deps(&self.task_deps(&q)).is_empty() { continue; }
            self.db.run("update tasks set status='idle' where id=?", args!(tid));
        }
        let ts = now();
        self.db.run(
            "update approvals set status='expired', decided_at=? where status='pending' and task_id>0 and exists (select 1 from tasks where id=approvals.task_id and status in ('done','dropped'))",
            args!(ts),
        );
        for a in self.db.all("select id, tool, detail, summary from approvals where status='pending' and action='destructive_shell'", &[]) {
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

    pub(super) fn tick(self: &Arc<Self>) {
        self.reconcile_statuses();
        self.db.run("update tasks set status='idle', updated=? where status='working' and coalesce(updated,at,0)<? and agent_id in (select id from agents where kind='claude')", args!(now(), now() - 300_000));
        self.db.run(
            "update agents set status='idle' where kind='claude' and status='working' and coalesce(updated,at,0)<?",
            args!(now() - 300_000),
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
        for t in
            self.db.all("select id, agent_id, status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where status in ('open','queued') order by id", &[])
        {
            let id = t["id"].as_i64().unwrap_or(0);
            let deps = self.task_deps(&t);
            let mut wait_dep = false;
            for dep in deps {
                let st = self
                    .db
                    .get("select status from tasks where id=?", args!(dep))
                    .map(|r| s(&r["status"]))
                    .unwrap_or_default();
                if st == "dropped" {
                    self.db.run(
                        "update tasks set status='needs', why=?, need=?, updated=? where id=?",
                        args!(
                            format!("Prerequisite task #{dep} was dropped."),
                            "Drop this task or tell Hive how to proceed.",
                            now(),
                            id
                        ),
                    );
                    self.bump();
                    wait_dep = true;
                    break;
                }
                if st != "done" {
                    wait_dep = true;
                    break;
                }
            }
            if wait_dep {
                continue;
            }
            if s(&t["status"]) == "open" && t["agent_id"].is_null() {
                self.db.run("update tasks set status='working', updated=? where id=?", args!(now(), id));
                let me = self.clone();
                std::thread::spawn(move || me.start_agent(id));
            }
        }
        for a in self.db.all("select id from agents where kind!='claude' and status in ('idle','done') and exists (select 1 from tasks where id=agents.task_id and status='done') and exists (select 1 from tasks where agent_id=agents.id and status='queued')", &[]) {
            for t in self.db.all("select id, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and status='queued' order by id", args!(a["id"].as_i64().unwrap_or(0))) {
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
                self.db.run("update tasks set updated=? where id=?", args!(now(), id));
            }
        }
        for t in self.db.all("select t.id, t.agent_id, t.title, coalesce(t.updated,t.at,0) as last_act from tasks t join agents a on a.id=t.agent_id where t.status='working' and a.kind!='claude' and coalesce(t.updated,t.at,0)<=?", args!(now() - STALL_MS)) {
            let aid = t["agent_id"].as_i64().unwrap_or(0);
            if !self.running.lock().unwrap().contains_key(&aid) {
                continue;
            }
            let (id, title, mins) = (t["id"].as_i64().unwrap_or(0), s(&t["title"]), ((now() - t["last_act"].as_i64().unwrap_or(0)).max(0) / 60_000).max(1));
            self.maybe_schedule_monitor(id, "stall", &format!("Watchdog: task #{id} ({title}) silent for ~{mins}m. Inspect live logs via inspect(kind=\"task\", id={id}), steer/unblock with manage_worker, or update the owner."));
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

    fn resume_working(self: &Arc<Self>) {
        for a in
            self.db.all("select id from agents where kind!='claude' and status='working' and thread is not null", &[])
        {
            self.spawn_turn(
                a["id"].as_i64().unwrap_or(0),
                "Hive restarted while you were working. Carry on with your task.".into(),
            );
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
        self.db.run("update tasks set depends_on=?, depends_on_json=?, updated=? where id=?", args!(dep, dep_json, now(), task_id));
        self.bump();
        Ok(deps)
    }

    pub fn try_add_task(self: &Arc<Self>, request: i64, t: &Value) -> Result<i64, String> {
        let level = "normal".to_string();
        let nodes = if t["nodes"].is_array() { t["nodes"].clone() } else { json!(["vm"]) };
        let req_row = self.db.get("select agent, context from requests where id=?", args!(request));
        let req_ctx = req_row
            .as_ref()
            .and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok())
            .unwrap_or(Value::Null);
        let model = {
            let m = s(&t["model"]);
            if !m.trim().is_empty() { m.trim().to_string() } else { s(&req_ctx["model"]).trim().to_string() }
        };
        let effort = {
            let e = s(&t["effort"]);
            let raw = if !e.trim().is_empty() { e } else { s(&req_ctx["effort"]) };
            if raw.trim().eq_ignore_ascii_case("default") { String::new() } else { raw.trim().to_string() }
        };
        let prov = {
            let p = s(&t["provider"]);
            let raw = if !p.trim().is_empty() { p.trim().to_string() } else { s(&req_ctx["provider"]).trim().to_string() };
            if !raw.is_empty() {
                raw
            } else if !model.is_empty() {
                let low = model.to_ascii_lowercase();
                let base = super::strip_effort_suffix(&low);
                ["claude", "codex", "antigravity"].into_iter().find(|&p| {
                    self.raw_provider_models(p).iter().any(|m| {
                        let ml = m.to_ascii_lowercase();
                        ml == low || super::strip_effort_suffix(&ml) == base
                    })
                }).map(String::from).unwrap_or_default()
            } else {
                String::new()
            }
        };
        let dep_ids = Self::parse_depends_on(&t["depends_on"]);
        let next_tid = self.db.get("select coalesce(max(id), 0) + 1 as n from tasks", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(1);
        if !dep_ids.is_empty() && (dep_ids.contains(&next_tid) || self.has_dep_cycle(next_tid, &dep_ids)) {
            return Err("Dependency cycle rejected in depends_on.".into());
        }
        let (every, dep, dep_json, cont, proj) = (
            t["every"].as_i64().unwrap_or(0).max(0),
            dep_ids.first().copied().unwrap_or(0),
            if dep_ids.is_empty() { String::new() } else { json!(dep_ids).to_string() },
            t["continue_worker"].as_i64().or_else(|| t["continue_agent"].as_i64()).unwrap_or(0).max(0),
            s(&t["project"]).trim().to_string(),
        );
        ops::touch_project(self, &proj, &nodes);
        let mode = match s(&t["mode"]).trim() {
            "direct" => "direct",
            "external" => "external",
            _ => "worker",
        };
        let ext_agent = req_row
            .map(|r| s(&r["agent"]))
            .filter(|x| !x.is_empty())
            .or_else(|| {
                let a = s(&t["agent"]);
                (!a.trim().is_empty()).then(|| a.trim().to_string())
            });
        let blocked_by = self.unresolved_deps(&dep_ids);
        let (init_status, init_agent, init_prog) = if let Some(ref req) = ext_agent {
            let aid = self.agent_for_session(req, 0);
            if !blocked_by.is_empty() {
                let wait_lbl = blocked_by.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                ("queued".to_string(), Some(aid), format!("Waiting on {wait_lbl}"))
            } else {
                ("working".to_string(), Some(aid), String::new())
            }
        } else {
            let st = match s(&t["status"]).trim() {
                "queued" => "queued".to_string(),
                _ => "open".to_string(),
            };
            (st, None, s(&t["progress"]))
        };
        let ts = now();
        let tid = self.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,every,depends_on,depends_on_json,continue_agent,at,updated,provider,model,effort,mode) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            args!(request, proj, s(&t["title"]), s(&t["quote"]), nodes, level, init_status, init_agent, init_prog, every, dep, dep_json, cont, ts, ts, prov, model, effort, mode),
        );
        if let Some(aid) = init_agent {
            self.db.run("update agents set task_id=? where id=?", args!(tid, aid));
            if let Some(prev) = self.db.get("select view_html, view_state, coalesce(view_rev,0) as view_rev from tasks where agent_id=? and id!=? and length(coalesce(view_html,''))>0 order by updated desc, id desc limit 1", args!(aid, tid)) {
                self.db.run("update tasks set view_html=?, view_state=?, view_rev=? where id=?", args!(s(&prev["view_html"]), s(&prev["view_state"]), prev["view_rev"].as_i64().unwrap_or(1).max(1), tid));
            }
            let quote = s(&t["quote"]);
            if !quote.trim().is_empty() {
                self.log(aid, tid, request, "owner", &quote);
            }
        }
        if let Some(old_id) = t["replaces"].as_i64().filter(|&n| n > 0 && n != tid) {
            let note = format!("Superseded by task #{tid}: {}", short(&s(&t["title"]), 120));
            self.db.run("update tasks set status='done', outcome=?, progress=?, updated=? where id=? and status!='done'", args!(note.clone(), note, now(), old_id));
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
        let raw_prompt = if b["audit_plan"].is_object() {
            hive_protocol::rules::audit_session_prompt(&b["audit_plan"])
        } else if let Some(ref pa) = pa_plan {
            hive_protocol::rules::personal_audit_prompt(pa)
        } else {
            let p = s(&b["prompt"]);
            if p.trim().is_empty() { s(&b["text"]) } else { p }
        };
        let prompt = if s(&b["mode"]) == "plan" && !raw_prompt.starts_with("[PLAN MODE:") {
            format!("[PLAN MODE: outline a plan and wait before editing]\n{raw_prompt}")
        } else { raw_prompt };
        if prompt.trim().is_empty() {
            return Err("Give a starting prompt for the session.".into());
        }
        let parent_tid = b["parent_task"].as_i64().or_else(|| b["parent_task_id"].as_i64()).unwrap_or(0).max(0);
        let parent_row = (parent_tid > 0).then(|| self.db.get("select t.project, t.nodes, t.provider, t.model, t.effort, r.context from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(parent_tid))).flatten();
        let parent_ctx = parent_row.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok()).unwrap_or(Value::Null);
        let folder = crate::db::canonical_folder(&{ let f = s(&b["folder"]); if !f.trim().is_empty() { f } else { s(&parent_ctx["folder"]) } });
        let proj = ops::resolve_project(self, &folder, &{ let p = s(&b["project"]); if !p.trim().is_empty() { p } else { parent_row.as_ref().map(|r| s(&r["project"])).unwrap_or_default() } });
        let title = { let t = s(&b["title"]); if t.trim().is_empty() { hive_protocol::derive_session_title(&prompt, &proj) } else { t.trim().into() } };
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
        let inh = |k: &str| { let v = s(&b[k]); if !v.trim().is_empty() { v } else { parent_row.as_ref().map(|r| s(&r[k])).unwrap_or_default() } };
        let (provider, model, mut raw_effort) = (inh("provider"), inh("model"), inh("effort"));
        let pa_mode = pa_plan.as_ref().map(|p| hive_protocol::rules::personal_audit_mode(&s(&p["mode"])).to_string()).unwrap_or_default();
        let pa_exclude: Vec<String> = pa_plan.as_ref().map(hive_protocol::rules::personal_audit_exclusions).unwrap_or_default();
        if raw_effort.trim().is_empty() && !pa_mode.is_empty() {
            raw_effort = "high".into();
        }
        let effort = if raw_effort.trim().is_empty() { String::new() } else if let Ok(eng) = self.resolve_engine(&provider) { super::normalize_effort(&eng, &raw_effort, "") } else { raw_effort };
        let is_goal = b["goal"].as_bool() == Some(true) || parent_ctx["goal"] == true || pa_plan.is_some() || prompt.to_ascii_lowercase().contains("/goal") || title.to_ascii_lowercase().contains("/goal");
        let now_ms = now();
        let delay_mins = b["delay_minutes"].as_i64().unwrap_or(0).clamp(0, 525_600);
        let run_at = { let p = Self::parse_schedule_ms(&b["run_at"], now_ms); if p > now_ms { p } else if delay_mins > 0 { now_ms + delay_mins * 60_000 } else { 0 } };
        let repeat_mins = b["repeat_every_mins"].as_i64().or_else(|| b["every"].as_i64()).unwrap_or(0).clamp(0, 43_200);
        let approved_draft = b["approved_draft"].as_bool().unwrap_or(false);
        let ctx = json!({"folder": folder, "project": proj, "provider": provider, "model": model, "effort": effort, "direct": true, "goal": is_goal, "personal_audit_mode": pa_mode, "personal_audit_exclude": pa_exclude, "edit_on_device": if on_device { dev_node.as_str() } else { "" }, "parent_task_id": parent_tid, "handoff_from": s(&b["handoff_from"]), "run_at": run_at, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft});
        let rid = self.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,'',?,?,'direct','')", args!(now_ms, if s(&b["node"]).is_empty() { "direct".into() } else { s(&b["node"]) }, prompt.trim(), ctx));
        let wait_mins = if run_at > now_ms { ((run_at - now_ms) / 60_000).max(1) } else { 0 };
        let blocked_by = self.unresolved_deps(&Self::parse_depends_on(&b["depends_on"]));
        let delay_msg = if run_at > now_ms {
            Some(format!("[scheduled] Queued on always-on server (in {wait_mins}m{}{})", if repeat_mins > 0 { format!(", repeats every {repeat_mins}m") } else { String::new() }, if approved_draft { " · draft approved upfront" } else { "" }))
        } else if !blocked_by.is_empty() {
            Some(format!("Waiting on {}", blocked_by.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ")))
        } else { None };
        let mut tspec = json!({"title": title, "quote": prompt.trim(), "project": proj, "nodes": nodes, "provider": provider, "model": model, "effort": effort, "every": if repeat_mins > 0 { 0 } else { b["every"].as_i64().unwrap_or(0).max(0) }, "mode": "direct", "status": if delay_msg.is_some() { "queued" } else { "open" }, "progress": delay_msg.clone().unwrap_or_default()});
        if !b["depends_on"].is_null() { tspec["depends_on"] = b["depends_on"].clone(); }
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
            return Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "mode": "direct", "status": "queued", "run_at": run_at, "delay_minutes": wait_mins, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft}));
        }
        self.bump();
        let me = self.clone();
        std::thread::spawn(move || me.start_agent(tid));
        Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "mode": "direct", "status": "open", "run_at": 0, "delay_minutes": 0, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft}))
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
        if b.len() >= 16 && b[4] == b'-' && b[7] == b'-' && matches!(b[10], b'T' | b't' | b' ') && b[13] == b':' {
            let p = |r: std::ops::Range<usize>| raw.get(r).and_then(|s| s.parse::<i64>().ok());
            if let (Some(yr), Some(mo), Some(dy), Some(hr), Some(mn)) = (p(0..4), p(5..7), p(8..10), p(11..13), p(14..16)) {
                let sc = if b.len() >= 19 && b[16] == b':' { p(17..19).unwrap_or(0) } else { 0 };
                let (y, m) = if mo <= 2 { (yr - 1, mo + 9) } else { (yr, mo - 3) };
                let mut secs = (365 * y + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + dy - 719_469) * 86_400 + hr * 3600 + mn * 60 + sc;
                if let Some(tz) = raw.get(16..).and_then(|t| t.find(['+', '-']).map(|i| &t[i..])) {
                    if tz.len() >= 6 && tz.as_bytes()[3] == b':' {
                        let sgn = if tz.starts_with('-') { -1 } else { 1 };
                        secs -= sgn * (tz[1..3].parse::<i64>().unwrap_or(0) * 60 + tz[4..6].parse::<i64>().unwrap_or(0)) * 60;
                    }
                }
                return secs * 1000;
            }
        }
        0
    }
    pub fn dispatch_due_scheduled(self: &Arc<Self>) -> usize {
        let ts = now();
        let due = self.db.all("select t.id from tasks t join requests r on r.id=t.request_id where t.status='queued' and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) between 1 and ? order by t.id limit 8", args!(ts));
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

    /// Quietly launch a rate-limited incremental `Index My Life` sync when continuous sync is enabled,
    /// a device is online, no index session is running, and either the interval elapsed or an `index_gap` fired.
    pub fn maybe_run_continuous_index(self: &Arc<Self>) -> Option<i64> {
        let cfg = crate::db::manager::index_life_config(self);
        if cfg["enabled"] != true { return None; }
        let busy = self.db.get("select 1 from tasks t join requests r on r.id=t.request_id where t.status in ('open','working','queued') and (coalesce(json_extract(r.context,'$.personal_audit_mode'),'')!='' or coalesce(json_extract(r.context,'$.personal_audit_depth'),'')!='') limit 1", &[]).is_some();
        if busy { return None; }
        let ts = now();
        if self.db.get("select 1 from nodes where kind in ('browser','mac','windows','phone') and seen>=? limit 1", args!(ts - 600_000)).is_none() { return None; }
        let last_done = self.db.get("select coalesce(max(updated),0) as t from tasks where status='done' and coalesce(title,'') like 'Index My Life%'", &[]).and_then(|r| r["t"].as_i64()).unwrap_or(0);
        let last = cfg["last_run_at"].as_i64().unwrap_or(0).max(last_done);
        let interval_ms = cfg["interval_hours"].as_i64().unwrap_or(24).clamp(1, 168) * 3_600_000;
        let cooldown_ms = cfg["cooldown_mins"].as_i64().unwrap_or(120).clamp(10, 1440) * 60_000;
        let elapsed = ts.saturating_sub(last);
        let gaps = self.db.all("select id, scope, json_extract(data_json,'$.summary') as summary from objects where kind='hive_event' and status='open' and json_extract(data_json,'$.event_kind')='index_gap' order by id desc limit 5", &[]);
        let fresh_act = self.db.get("select 1 from objects where kind in ('note','life_signal','calendar_sync') and updated>? limit 1", args!(last)).is_some();
        if elapsed < interval_ms && ((gaps.is_empty() && !fresh_act) || elapsed < cooldown_ms) { return None; }
        let focus = gaps.iter().filter_map(|g| { let sum = s(&g["summary"]); (!sum.trim().is_empty()).then(|| format!("{}: {}", s(&g["scope"]), sum.trim())) }).collect::<Vec<_>>().join("; ");
        let started = self.start_direct_session(&json!({
            "title": "Index My Life (Incremental Sync)", "node": "continuous",
            "provider": s(&cfg["provider"]), "model": s(&cfg["model"]), "effort": s(&cfg["effort"]),
            "personal_audit": {"mode": "sync", "since_ms": last, "exclude": cfg["exclude"], "focus": focus}
        })).ok()?;
        for g in &gaps { self.db.run("update objects set status='done', updated=? where id=?", args!(ts, g["id"].clone())); }
        started["id"].as_i64()
    }

    fn agent_for_session(&self, name: &str, task: i64) -> i64 {
        if let Some(a) = self.db.get("select id from agents where kind='claude' and name=?", args!(name)) {
            let id = a["id"].as_i64().unwrap_or(0);
            self.db.run(
                "update agents set task_id=?, role='external', status='working', updated=? where id=?",
                args!(task, now(), id),
            );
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
        if !matches!(s(&task["status"]).as_str(), "open" | "working" | "queued")
            || (task["agent_id"].as_i64().is_some() && s(&task["status"]) == "working")
        {
            return;
        }
        let selection = self.resolve_engine(&s(&task["provider"])).and_then(|eng| {
            let (model, effort) = self.resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))?;
            Ok((eng, model, effort))
        });
        let (eng, resolved_m, effort) = match selection {
            Ok(selection) => selection,
            Err(e) => {
                self.db.run(
                    "update tasks set status='needs', why=?, need='Sign in on Accounts or choose another AI provider.', updated=? where id=?",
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
            self.db.run("insert into agents(task_id,kind,role,name,status,at,updated,model,effort) values(?,?,'worker',?,'working',?,?,?,?)",
                args!(task_id, kind, short(&s(&task["title"]), 60), now(), now(), model, effort))
        };
        self.db
            .run("update tasks set agent_id=?, status='working', updated=? where id=?", args!(agent, now(), task_id));
        self.spawn_turn(agent, "Start on your task now.".into());
        self.bump();
    }

    pub fn message_task(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str) -> Result<(), String> {
        let task = self.db.get("select * from tasks where id=?", args!(task_id)).ok_or(format!("there's no task #{task_id}"))?;
        if s(&task["status"]) == "dropped" && from != "owner" { return Ok(()); }
        let dep_dropped = self.task_deps(&task).into_iter().any(|dep| self.db.get("select status from tasks where id=?", args!(dep)).is_some_and(|r| s(&r["status"]) == "dropped"));
        let Some(agent) = task["agent_id"].as_i64() else {
            self.log(0, task_id, request, from, text);
            if matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "done" | "queued") {
                let sql = if dep_dropped { "update tasks set status='open', depends_on=0, depends_on_json='', why=null, need=null, updated=? where id=?" } else { "update tasks set status='open', why=null, need=null, updated=? where id=?" };
                self.db.run(sql, args!(now(), task_id));
            } else { self.db.run("update tasks set updated=? where id=?", args!(now(), task_id)); }
            self.bump();
            return Ok(());
        };
        if dep_dropped && matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "done") {
            self.db.run("update tasks set depends_on=0, depends_on_json='' where id=?", args!(task_id));
        }
        self.log(agent, task_id, request, from, text);
        let a = self.db.get("select * from agents where id=?", args!(agent)).ok_or("no such agent")?;
        let was_needs = s(&task["status"]) == "needs";
        if s(&a["role"]) == "external" || s(&a["kind"]) == "claude" {
            self.db.run("update agents set status='working', updated=? where id=?", args!(now(), agent));
            let sql = if was_needs { "update tasks set status='working', why=null, need=null, progress='', view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status in ('needs','done','dropped','idle')" } else { "update tasks set status='working', why=null, need=null, progress='', updated=? where id=? and status in ('needs','done','dropped','idle')" };
            self.db.run(sql, args!(now(), task_id));
            let msg_text = format!("From {from} about task #{task_id}: {text}");
            let msg_id = self.db.run(
                "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)",
                args!(now(), agent, task_id, &msg_text),
            );
            self.bump();
            #[cfg(not(test))]
            self.maybe_resume_external_cli(&s(&a["name"]), task_id, msg_id, &msg_text);
            #[cfg(test)]
            let _ = msg_id;
            return Ok(());
        }
        if matches!(s(&task["status"]).as_str(), "idle" | "needs" | "done" | "dropped" | "queued") {
            let sql = if was_needs { "update tasks set status='working', why=null, need=null, view_rev=coalesce(view_rev,0)+1, updated=? where id=?" } else { "update tasks set status='working', why=null, need=null, updated=? where id=?" };
            self.db.run(sql, args!(now(), task_id));
        }
        if a["task_id"] != task["id"] {
            self.db.run("update tasks set status='queued', updated=? where id=?", args!(now(), task_id));
            self.bump();
            return Ok(());
        }
        self.kill_running(agent);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        if let Some(ev) = self.evidence.lock().unwrap().get_mut(&agent) {
            ev.gate_rejections = 0;
            ev.last_gate_tag.clear();
        }
        self.spawn_turn(agent, format!("Message from {from}: {text}"));
        Ok(())
    }

    pub fn cli_resume_args(agent_name: &str, msg: &str) -> Option<(&'static str, Vec<String>)> {
        let (prefix, sid) = agent_name.split_once(':')?;
        let sid = sid.trim();
        if sid.is_empty() || sid.chars().any(char::is_whitespace) || sid.starts_with('-') {
            return None;
        }
        match prefix {
            "claude" => Some(("claude", vec!["--resume".into(), sid.into(), "-p".into(), msg.into()])),
            "codex" => Some(("codex", vec!["exec".into(), "resume".into(), sid.into(), msg.into()])),
            _ => None,
        }
    }

    #[cfg(not(test))]
    fn maybe_resume_external_cli(self: &Arc<Self>, agent_name: &str, task_id: i64, msg_id: i64, msg: &str) {
        let Some((cli, args_vec)) = Self::cli_resume_args(agent_name, msg) else { return };
        let Some(bin) = crate::setup::find_bin(&self.state, cli) else { return };
        let cwd = self.db.get("select r.context from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id))
            .and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok())
            .and_then(|c| c["folder"].as_str().map(String::from))
            .filter(|f| std::path::Path::new(f).is_dir());
        let Some(cwd) = cwd else { return };
        let me = self.clone();
        std::thread::spawn(move || {
            // Yield 600ms so an active `hive wait` long-poll consumes the message first without double-waking.
            std::thread::sleep(Duration::from_millis(600));
            if me.db.get("select seen from messages where id=?", args!(msg_id)).is_none_or(|r| r["seen"].as_i64() != Some(0)) {
                return;
            }
            me.db.run("update messages set seen=1 where id=? and seen=0", args!(msg_id));
            let _ = std::process::Command::new(&bin)
                .args(&args_vec)
                .current_dir(&cwd)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        });
    }

    pub fn update_task_config(self: &Arc<Self>, tid: i64, b: &Value) -> Result<Value, String> {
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
            let requested = if matches!(eng, super::Engine::Antigravity { .. }) { raw_m.trim() } else { &stored_m };
            let new_title = s(&b["title"]);
            if !new_title.trim().is_empty() {
                self.db.run("update tasks set title=?, updated=? where id=?", args!(short(new_title.trim(), 96), now(), tid));
            }
            self.db.run("update tasks set provider=?, model=?, effort=?, updated=? where id=?", args!(canon_prov, requested, effort, now(), tid));
            if aid > 0 && !is_external {
                if prov_changed { self.db.run("update agents set kind=?, model=?, effort=?, thread=NULL, updated=? where id=? or task_id=?", args!(new_kind, stored_m, effort, now(), aid, tid)); }
                else { self.db.run("update agents set kind=?, model=?, effort=?, updated=? where id=? or task_id=?", args!(new_kind, stored_m, effort, now(), aid, tid)); }
            }
            let st = s(&t["status"]);
            let want_resume = b["resume"].as_bool().unwrap_or(prov_changed || requested != s(&t["model"]) || effort != s(&t["effort"]));
            let mode = if want_resume && !is_external && matches!(st.as_str(), "needs" | "queued" | "idle") {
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

    pub fn start_now(&self, task_id: i64) -> Result<(), String> {
        let _lock = self.assignments.lock().unwrap();
        let t = self.db.get("select status from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        if s(&t["status"]) != "queued" {
            return Err(format!("it's {}, not waiting", s(&t["status"])));
        }
        self.db.run("update tasks set agent_id=null, status='open', updated=? where id=?", args!(now(), task_id));
        self.bump();
        Ok(())
    }

    pub fn pause_task(self: &Arc<Self>, task_id: i64) -> Result<(), String> {
        let task = self.db.get("select status, agent_id from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        if !matches!(s(&task["status"]).as_str(), "open" | "queued" | "working" | "needs") {
            return Err(format!("task is {}, cannot pause", s(&task["status"])));
        }
        let ts = now();
        self.db.run("update tasks set status='idle', progress='Paused by owner.', updated=? where id=?", args!(ts, task_id));
        self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, task_id));
        for cid in self.db.all("select t.id from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','queued','working','needs') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1", args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()) {
            let _ = self.pause_task(cid);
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
        self.log(0, task_id, 0, "hive", "Paused by owner.");
        self.bump();
        Ok(())
    }

    pub fn resume_task(self: &Arc<Self>, task_id: i64) -> Result<(), String> {
        let task = self.db.get("select status, agent_id from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        if !matches!(s(&task["status"]).as_str(), "idle" | "queued" | "needs") {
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
        let Some(task) = self.db.get("select status, agent_id from tasks where id=?", args!(task_id)) else { return };
        if !matches!(s(&task["status"]).as_str(), "open" | "queued" | "working" | "needs" | "idle") { return; }
        self.db.run("update tasks set status='dropped', updated=? where id=?", args!(now(), task_id));
        self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(now(), task_id));
        for cid in self.db.all("select t.id from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','queued','working','needs','idle') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1", args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()) {
            self.drop_task(cid);
        }
        let mut aids: Vec<i64> = self.db.all("select id from agents where task_id=?", args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()).collect();
        if let Some(aid) = task["agent_id"].as_i64().filter(|&id| id > 0 && !aids.contains(&id)) { aids.push(aid); }
        for aid in aids {
            self.kill_running(aid);
            self.release_all(aid);
            self.nudges.lock().unwrap().remove(&aid);
            self.rechecked.lock().unwrap().remove(&aid);
            self.db.run("update agents set status='idle', updated=? where id=? and task_id=?", args!(now(), aid, task_id));
        }
        self.bump();
    }

    pub(super) fn trigger_dependents(self: &Arc<Self>, done_id: i64, done_title: &str, outcome: &str) {
        let rows = self.db.all(
            "select t.id, t.agent_id, t.title, t.status, t.mode, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at from tasks t left join requests r on r.id=t.request_id where t.status in ('open','queued','idle','working') and (t.depends_on>0 or coalesce(t.depends_on_json,'')!='')",
            &[],
        );
        for row in rows {
            let dep_tid = row["id"].as_i64().unwrap_or(0);
            if dep_tid <= 0 || dep_tid == done_id { continue; }
            let deps = self.task_deps(&row);
            if !deps.contains(&done_id) || !self.unresolved_deps(&deps).is_empty() { continue; }
            let dep_title = s(&row["title"]);
            let note = format!(
                "Dependency #{done_id} ({}) completed! Outcome: {}. Dependent task #{dep_tid} ({}) is now UNBLOCKED — start it now.",
                short(done_title, 90), short(outcome, 300), short(&dep_title, 90)
            );
            let aid = row["agent_id"].as_i64().unwrap_or(0);
            let is_external = aid > 0 && self.db.get("select role, kind from agents where id=?", args!(aid)).is_some_and(|a| s(&a["role"]) == "external" || s(&a["kind"]) == "claude");
            if is_external {
                self.db.run("update tasks set status='working', progress=?, updated=? where id=?", args!(format!("[unblocked] #{done_id} done"), now(), dep_tid));
                let _ = self.message_task(dep_tid, 0, &note, "hive-dependency");
            } else {
                let run_at = row["run_at"].as_i64().unwrap_or(0);
                let direct_ready = s(&row["mode"]) == "direct" && aid == 0 && (run_at <= 0 || run_at <= now());
                let next_st = if aid > 0 || (run_at > now()) { "queued" } else { "open" };
                self.db.run("update tasks set status=?, progress=?, updated=? where id=? and status in ('open','queued')", args!(next_st, format!("[unblocked] #{done_id} done"), now(), dep_tid));
                self.log(aid, dep_tid, 0, "hive", &note);
                self.bump();
                if direct_ready { let me = self.clone(); std::thread::spawn(move || me.start_agent(dep_tid)); }
            }
        }
    }

    fn advance_or_set_agent_status(&self, agent: i64, fallback_status: &str) {
        if let Some(next_id) = self
            .db
            .get("select id from tasks where agent_id=? and status='working' order by id desc limit 1", args!(agent))
            .and_then(|r| r["id"].as_i64())
        {
            self.db.run("update agents set task_id=?, status='working', updated=? where id=?", args!(next_id, now(), agent));
        } else {
            self.db.run("update agents set status=?, updated=? where id=?", args!(fallback_status, now(), agent));
        }
    }

    pub(super) fn finish(self: &Arc<Self>, agent: i64, task: i64, e: &Value) -> bool {
        let info =
            self.db.get("select request_id, project, title from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let (req_id, proj, title) = (info["request_id"].as_i64().unwrap_or(0), s(&info["project"]), s(&info["title"]));
        let reply_txt = s(&e["reply"]);
        if !reply_txt.trim().is_empty() {
            let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default();
            if prev.trim() != reply_txt.trim() { self.log(agent, task, 0, "agent", reply_txt.trim()); }
        }
        if e["done"] == true {
            let out = s(&e["outcome"]);
            let prog = format!("[done] {}", short(&out, 240));
            let manual_close = e["manual"] == true;
            self.db.run(
                if manual_close { "update tasks set status='done', needs_is_error=0, resume_at=0, outcome=?, progress=?, updated=coalesce(nullif(updated,0), at, ?) where id=?" }
                else { "update tasks set status='done', needs_is_error=0, resume_at=0, outcome=?, progress=?, updated=? where id=?" },
                args!(out, prog, now(), task),
            );
            self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(now(), task));
            self.advance_or_set_agent_status(agent, "done");
            self.release_all(agent);
            self.log(agent, task, 0, "done", &out);
            ops::record_project_outcome(self, &proj, task, &title, &out);
            self.log(0, task, 0, "worker", &format!("Task #{task} ({}) done: {}", short(&title, 100), short(&out, 240)));
            crate::db::life_os::complete_linked_opportunity(self, task, &out);
            self.trigger_dependents(task, &title, &out);
            if let Some(pid) = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from requests r where r.id=?", args!(req_id)).and_then(|r| r["pid"].as_i64()).filter(|&p| p > 0 && p != task) {
                let _ = self.message_task(pid, 0, &format!("Subagent #{task} ({}) finished: {}", short(&title, 80), short(&out, 400)), "handoff");
            }
            if !self.local.is_empty() && req_id > 0 {
                let total = self
                    .db
                    .get("select count(*) as n from tasks where request_id=?", args!(req_id))
                    .and_then(|r| r["n"].as_i64())
                    .unwrap_or(0);
                let left = self.db.get("select count(*) as n from tasks where request_id=? and status in ('open','queued','working','needs')", args!(req_id)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
                if total > 1 && left == 0 {
                    self.maybe_schedule_monitor(task, "complete", &format!("All {total} tasks for request #{req_id} finished (last #{task}: {title}). Inspect outcomes, verify quality, and synthesize a concise update (or reply empty string if already clear)."));
                }
            }
        } else if !s(&e["why"]).trim().is_empty() && !s(&e["need"]).trim().is_empty() {
            let (why, need) = (s(&e["why"]), s(&e["need"]));
            let prog = format!("[blocked] {}", short(&need, 240));
            let is_err = i64::from(e["is_error"] == true);
            self.db.run(
                "update tasks set status='needs', needs_is_error=?, resume_at=0, why=?, need=?, progress=?, updated=? where id=?",
                args!(is_err, why, need, prog, now(), task),
            );
            ops::save_clarification(self, task, &why, &need, &e["options"]);
            ops::expire_takeover_approvals(self, agent);
            self.db.run("update tasks set view_rev=coalesce(view_rev,0)+1 where id=?", args!(task));
            self.advance_or_set_agent_status(agent, "idle");
            self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
            self.log(0, task, 0, "worker", &format!("Task #{task} ({}) needs owner: {}", short(&title, 100), short(&need, 200)));
            if !self.local.is_empty() {
                self.maybe_schedule_monitor(task, "needs", &format!("Task #{task} ({}) stopped needing help: {why} | Needs: {need}. Inspect task #{task}; unblock via manage_worker if you can, else leave a clear note (or empty reply if already clear).", short(&title, 100)));
            }
        } else {
            return false;
        }
        self.monitors.lock().unwrap().remove(&task);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
        true
    }

    pub fn end_task(self: &Arc<Self>, task: i64, e: &Value) -> Result<(), String> {
        let agent = self
            .db
            .get("select agent_id from tasks where id=?", args!(task))
            .and_then(|r| r["agent_id"].as_i64())
            .ok_or(format!("there's no task #{task} with an agent"))?;
        if e["done"] == true {
            if let Err((tag, msg)) = self.check_completion_gates(agent, task, e) {
                self.log(agent, task, 0, "gate", tag);
                return Err(msg);
            }
        }
        if self.finish(agent, task, e) {
            if let Some(infs) = e["influences"].as_array().filter(|x| !x.is_empty()) {
                crate::db::catchup_view::record_influences(self, agent, task, "end_task", infs);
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
