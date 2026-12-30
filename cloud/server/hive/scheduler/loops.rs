use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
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

impl Hive {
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
                    let seen = me.db.change_seq();
                    let next_due_ms = me.db.get("select min(due) as m from (select cast(json_extract(r.context,'$.run_at') as integer) as due from tasks t join requests r on r.id=t.request_id where t.status='queued' and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)>0 union all select resume_at as due from tasks where status='queued' and coalesce(resume_at,0)>0)", &[])
                        .and_then(|r| r["m"].as_i64()).map(|ts| (ts - now()).clamp(1000, 300_000) as u64).unwrap_or(300_000);
                    me.wait_until(next_due_ms, || (me.db.change_seq() != seen).then_some(()));
                    if me.is_stub() { continue; }
                    if last_prune.elapsed() >= Duration::from_secs(3600) { me.db.prune_ephemeral(); let _ = me.cleanup_ephemeral_state_dir(); last_prune = std::time::Instant::now(); }
                    let (pending, latest) = me.db.get("select count(*) as n, coalesce(max(updated),0) as latest from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'", &[])
                        .map(|r| (r["n"].as_i64().unwrap_or(0), r["latest"].as_i64().unwrap_or(0))).unwrap_or((0, 0));
                    if pending > 0 && latest > last_hyg_ev && last_hyg.is_none_or(|t| t.elapsed() >= Duration::from_secs(300)) {
                        let _ = crate::hive::manager::run_hygiene(&me);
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
        let me = self.clone();
        std::thread::spawn(move || {
            if me.is_stub() { return; }
            std::thread::sleep(Duration::from_secs(5));
            loop {
                let mut repos: Vec<(String, std::path::PathBuf)> = crate::db::project_paths(&me.db)
                    .into_iter()
                    .map(|(sl, p)| (sl, std::path::PathBuf::from(p)))
                    .filter(|(_, p)| p.is_dir())
                    .collect();
                if let Some(r) = me.repo.clone().filter(|p| p.is_dir()) {
                    if !repos.iter().any(|(sl, _)| sl.eq_ignore_ascii_case("hive")) {
                        repos.push(("hive".into(), r));
                    }
                }
                let res = crate::db::embeddings::backfill_selective_corpus(&me.db, &repos, 48, 30, 800);
                std::thread::sleep(Duration::from_secs(if res["remaining"].as_u64().unwrap_or(0) > 0 { 2 } else { 600 }));
            }
        });
        loop {
            self.tick();
            let seen = self.db.change_seq();
            std::thread::sleep(Duration::from_millis(200));
            self.wait_until(3000, || (self.db.change_seq() != seen).then_some(()));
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

    pub(crate) fn resume_working(self: &Arc<Self>) {
        let ts = now();
        for a in self.db.all("select a.id, coalesce((select t.id from tasks t where t.agent_id=a.id and t.status='working' and coalesce(t.mode,'worker')!='external' and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later') order by case when t.id=a.task_id then 0 else 1 end, t.id desc limit 1), a.task_id) as eff_tid, coalesce(a.task_id,0) as root_tid from agents a where a.kind!='claude' and coalesce(a.role,'')!='external' and a.status='working' and coalesce(a.task_id,0)>0 and not exists (select 1 from tasks t where t.id=a.task_id and (t.status='dropped' or coalesce(t.progress,'') in ('Paused by owner.','Parked for later')))", &[]) {
            let (aid, eff_tid, root_tid) = (a["id"].as_i64().unwrap_or(0), a["eff_tid"].as_i64().unwrap_or(0), a["root_tid"].as_i64().unwrap_or(0));
            let tid = if eff_tid > 0 { eff_tid } else { root_tid };
            if aid <= 0 || tid <= 0 || self.running.lock().unwrap().contains_key(&aid) { continue; }
            if self.db.get("select 1 from log where agent_id=?1 and who='hive' and text in ('Paused by owner.','Parked for later.') and id>coalesce((select max(id) from log where agent_id=?1 and who in ('owner','agent','model input')),0) limit 1", args!(aid)).is_some() {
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
}
