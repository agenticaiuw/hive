//! External inbox wake scheduling, failure reporting, dirty-flag sync, and abandoned-task sweeps.
use super::{node_online, Hive};
use crate::{args, db::now};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

impl Hive {
    pub(crate) fn report_external_resume_failure(&self, agent_name: &str, task_id: i64, msg_id: i64, reason: &str) -> bool {
        if matches!(reason, "busy" | "transferred") || self.db.get("select seen from messages where id=?", args!(msg_id)).is_none_or(|r| r["seen"].as_i64() != Some(0)) { return false; }
        let Some(row) = self.db.get("select agent_id, status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(task_id)) else { return false; };
        let (aid, st, ts) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["status"]), now());
        if aid > 0 && (self.is_hive_managed_worker(aid) || self.is_worker_running(aid)) { return false; }
        let has_unmet_deps = !self.unresolved_deps(&self.task_deps(&row)).is_empty();
        if st == "waiting_on" || has_unmet_deps || !matches!(st.as_str(), "working" | "open") {
            if aid > 0 { self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, aid)); }
            self.bump();
            return false;
        }
        let harness = agent_name.split_once(':').map(|(p, _)| match p { "antigravity" => "Antigravity", "claude" => "Claude Code", "codex" => "Codex", _ => p }).unwrap_or("External agent");
        let (why, need) = match reason {
            "agy_not_signed_in" => (
                "Saved your reply in Hive, but Antigravity on your Mac isn’t signed in yet so Hive couldn’t deliver it automatically.",
                "Click Sign in to Antigravity below once (one-time browser sign-in) and Hive will deliver your saved reply automatically.",
            ),
            "cli_missing" => (
                "Saved your reply in Hive, but the external CLI wasn’t found on your Mac so Hive couldn’t deliver it automatically.",
                "Install the CLI on your Mac or continue directly in the external app to deliver your saved reply.",
            ),
            _ => (
                "Saved your reply in Hive, but Hive couldn’t deliver it while your Mac was offline or busy.",
                "Click Deliver now below once your Mac is connected, or open the app to continue.",
            ),
        };
        let prog = format!("[blocked] {need}");
        self.db.run("update tasks set status='needs', needs_is_error=1, needs_kind='error', why=?, need=?, progress=?, updated=? where id=? and status in ('working','open')", args!(why, need, prog, ts, task_id));
        if aid > 0 { self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, aid)); }
        self.log(aid, task_id, 0, "hive", &format!("Couldn’t deliver to {harness}: {why} {need}"));
        self.bump();
        true
    }

    fn mac_inbox_dirty_cmd(sids: &[&str]) -> Option<String> {
        let keys: Vec<&str> = sids.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        if keys.is_empty() { return None; }
        let py = "import json,os,sys,time; p=os.path.expanduser(sys.argv[1]); os.makedirs(os.path.dirname(p),exist_ok=True); d={}\ntry: d=json.load(open(p))\nexcept Exception: pass\nnow=int(time.time()*1000)\nfor s in sys.argv[2:]:\n if s: d[s]=max(now,int(d.get(s,0))+1)\ntmp=p+'.tmp'; open(tmp,'w').write(json.dumps(d)); os.replace(tmp,p)";
        Some(format!("command -v python3 >/dev/null 2>&1 && python3 -c {} '~/.config/hive/inbox-dirty.json' {}", Self::shell_quote(py), keys.iter().map(|k| Self::shell_quote(k)).collect::<Vec<_>>().join(" ")))
    }

    pub(crate) fn queue_mac_inbox_dirty_for_agent(&self, aid: i64) {
        if aid <= 0 || cfg!(test) || Self::test_engine_isolated() { return; }
        let Some(a) = self.db.get("select coalesce(name,'') as name, coalesce(thread,'') as thread from agents where id=?", args!(aid)) else { return };
        let (name, thr) = (s(&a["name"]), s(&a["thread"]));
        let sid = name.split_once(':').map(|(_, r)| r).unwrap_or(&name);
        let Some(cmd) = Self::mac_inbox_dirty_cmd(&[sid, &thr]) else { return };
        let Some(node) = self.db.all("select id, kind, name, seen, tools from nodes where kind='mac' order by seen desc limit 4", &[]).into_iter().find(node_online) else { return };
        self.db.run("insert into calls(node,tool,args,agent_id,at) values(?,?,?,?,?)", args!(s(&node["id"]), "mac_shell", json!({"command": cmd, "timeout": 8}).to_string(), 0, now()));
        self.bump();
    }

    pub(crate) fn mark_mac_inbox_dirty(self: &Arc<Self>, sids: &[&str]) {
        if cfg!(test) || Self::test_engine_isolated() { return; }
        let Some(cmd) = Self::mac_inbox_dirty_cmd(sids) else { return };
        let Some(node) = self.db.all("select id, kind, name, seen, tools from nodes where kind='mac' order by seen desc limit 4", &[]).into_iter().find(node_online) else { return };
        let _ = self.call_node(&node, "mac_shell", &json!({"command": cmd, "timeout": 8}), 0, 10);
    }

    #[cfg(not(test))]
    pub(crate) fn schedule_external_resume(self: &Arc<Self>, agent_name: &str, task_id: i64, msg_id: i64, msg: &str, was_idle: bool) {
        if Self::test_engine_isolated() || Self::cli_resume_args(agent_name, msg).is_none() { return; }
        let (me, name, text) = (self.clone(), agent_name.to_string(), msg.to_string());
        std::thread::spawn(move || {
            let mut primary_active = false;
            if let Some(("antigravity", sid)) = name.split_once(':') {
                let row = me.db.get("select a.id, coalesce(a.thread,'') as thread from tasks t join agents a on a.id=t.agent_id where t.id=?", args!(task_id));
                let (aid, thr) = (row.as_ref().and_then(|r| r["id"].as_i64()).unwrap_or(0), row.as_ref().map(|r| s(&r["thread"])).unwrap_or_default());
                if aid > 0 && (me.is_hive_managed_worker(aid) || me.is_worker_running(aid)) { return; }
                primary_active = aid > 0 && me.active_coordinator(aid).is_some_and(|(_, p)| p);
                me.mark_mac_inbox_dirty(&[sid.trim(), thr.trim()]);
            }
            std::thread::sleep(Duration::from_millis(if !was_idle || primary_active { 1_200 } else { 350 }));
            if let Err(reason) = me.try_resume_external_cli_detail(&name, task_id, msg_id, &text) {
                if !matches!(reason, "already_seen" | "busy" | "transferred") && (was_idle || matches!(reason, "agy_not_signed_in" | "cli_missing")) { me.report_external_resume_failure(&name, task_id, msg_id, reason); }
            }
        });
    }

    pub(crate) fn unseen_external_inbox_candidates(&self, min_age_ms: i64, include_errored: bool) -> Vec<Value> {
        let ts = now();
        let sql = if include_errored {
            "select m.id as mid, m.to_agent as aid, m.to_task as tid, m.text, m.at as mat, a.name as aname from messages m join agents a on a.id=m.to_agent left join tasks t on t.id=m.to_task where m.seen=0 and m.kind='inbox' and (a.role='external' or a.kind='claude') and ((m.at>=? and m.at<=?) or (a.status!='working' and t.status='needs' and coalesce(t.needs_is_error,0)=1 and coalesce(t.why,'') like 'Saved your reply in Hive%')) order by m.id desc limit 24"
        } else {
            "select m.id as mid, m.to_agent as aid, m.to_task as tid, m.text, m.at as mat, a.name as aname from messages m join agents a on a.id=m.to_agent left join tasks t on t.id=m.to_task where m.seen=0 and m.kind='inbox' and (a.role='external' or a.kind='claude') and m.at>=? and m.at<=? and not (coalesce(t.status,'')='needs' and coalesce(t.needs_is_error,0)=1) order by m.id desc limit 24"
        };
        self.db.all(sql, args!(ts - 86_400_000, ts - min_age_ms.max(0)))
    }

    fn wake_external_candidates(self: &Arc<Self>, min_age_ms: i64, cooldown_secs: u64, include_errored: bool) -> (usize, usize) {
        let (mut woken, mut failed, mut seen_agents, ts) = (0usize, 0usize, HashSet::new(), now());
        for r in self.unseen_external_inbox_candidates(min_age_ms, include_errored) {
            let (mid, aid, tid, txt, mat, aname) = (r["mid"].as_i64().unwrap_or(0), r["aid"].as_i64().unwrap_or(0), r["tid"].as_i64().unwrap_or(0), s(&r["text"]), r["mat"].as_i64().unwrap_or(0), s(&r["aname"]));
            if mid <= 0 || aid <= 0 || !seen_agents.insert(aid) || self.is_hive_managed_worker(aid) || self.is_worker_running(aid) || Self::cli_resume_args(&aname, &txt).is_none() { continue; }
            if cooldown_secs > 0 {
                if self.is_external_recently_active(aid, 30_000) { continue; }
                if self.db.get("select 1 from log where agent_id=? and who in ('agent','tool','done','progress') and at>=? limit 1", args!(aid, ts - 15_000)).is_some() && ts - mat < 45_000 { continue; }
                let (key, mut g) = (format!("ext_sweep:{aid}"), self.sent_ids.lock().unwrap());
                if g.get(&key).is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(cooldown_secs)) { continue; }
                if g.len() >= 512 { g.clear(); }
                g.insert(key, (Instant::now(), json!(mid)));
            }
            match self.try_resume_external_cli_detail(&aname, tid, mid, &txt) {
                Ok(()) => {
                    woken += 1;
                    let nts = now();
                    self.db.run("update agents set status='working', updated=? where id=?", args!(nts, aid));
                    self.db.run("update tasks set status='working', needs_is_error=0, why=null, need=null, progress='', updated=? where agent_id=? and status='needs' and needs_is_error=1 and coalesce(why,'') like 'Saved your reply in Hive%'", args!(nts, aid));
                }
                Err("already_seen" | "busy" | "transferred") => {}
                Err(_) => { failed += 1; }
            }
        }
        if woken > 0 { self.bump(); }
        (woken, failed)
    }

    pub(crate) fn actionable_external_tasks(&self, agent: i64) -> Vec<Value> {
        if agent <= 0 { return Vec::new(); }
        self.db.all("select id, title, status, coalesce(updated,at,0) as updated, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and coalesce(quote,'')!='Imported session' and status in ('open','working','idle') and coalesce(progress,'')!='Paused by owner.' order by id asc", args!(agent))
            .into_iter().filter(|row| self.unresolved_deps(&self.task_deps(row)).is_empty()).collect()
    }

    pub(crate) fn maybe_nudge_abandoned_external_tasks(self: &Arc<Self>, agent: i64) -> bool {
        let Some(a) = (agent > 0).then(|| self.db.get("select name, role, kind from agents where id=?", args!(agent))).flatten() else { return false };
        let (aname, open, ts) = (s(&a["name"]), self.actionable_external_tasks(agent), now());
        if (s(&a["role"]) != "external" && s(&a["kind"]) != "claude") || self.is_worker_running(agent) || Self::cli_resume_args(&aname, "x").is_none() || open.is_empty() || !open.iter().any(|t| ts.saturating_sub(t["updated"].as_i64().unwrap_or(0)) <= 1_800_000) || self.db.get("select 1 from messages where to_agent=? and kind='inbox' and seen=0 limit 1", args!(agent)).is_some() { return false; }
        let mut ids: Vec<i64> = open.iter().filter_map(|t| t["id"].as_i64()).filter(|&n| n > 0).collect(); ids.sort_unstable();
        let marker = format!("[abandoned-tasks:{}]", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
        if self.db.get("select 1 from log where agent_id=? and who='hive-nudge' and at>=? and (at>=? or instr(text,?)>0) limit 1", args!(agent, ts - 1_800_000, ts - 120_000, &marker)).is_some() || self.db.get("select count(*) as n from log where agent_id=? and who='hive-nudge' and at>=?", args!(agent, ts - 1_800_000)).and_then(|r| r["n"].as_i64()).unwrap_or(0) >= 2 { return false; }
        let (first_tid, list) = (open[0]["id"].as_i64().unwrap_or(0), open.iter().take(6).map(|t| format!("- #{} [{}] {}", t["id"], s(&t["status"]), short(&s(&t["title"]), 100))).collect::<Vec<_>>().join("\n"));
        let par = if open.len() >= 2 { format!("\nPARALLEL SUBAGENT COMMAND: {} independent actionable tasks remain — delegate a balanced batch of 2–4 cohesive parallel subagents via `spawn_subagent` (group related items instead of working everything solo or launching 10+ at once; max 3 writers + 3 readers run concurrently and extras auto-queue).", open.len()) } else { String::new() };
        let msg = format!("From hive about task #{first_tid}: Session went idle with unfinished actionable tasks still open:\n{list}{par}\nResume now, finish remaining work, and close each verified task via `end_tasks` (or pause explicitly with `done=false, why, need`).");
        let msg_id = self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(ts, agent, first_tid, &msg));
        self.log(agent, first_tid, 0, "hive-nudge", &format!("{marker} Enqueued bounded resume nudge for {} open task(s).", open.len()));
        #[cfg(not(test))] self.schedule_external_resume(&aname, first_tid, msg_id, &msg, true);
        #[cfg(test)] let _ = msg_id;
        true
    }

    pub fn sweep_unseen_external_inboxes(self: &Arc<Self>) -> usize {
        let ts = now();
        for a in self.db.all("select id from agents where (role='external' or kind='claude') and status='idle' and coalesce(updated,at,0)>=? and coalesce(updated,at,0)<=? order by id desc limit 12", args!(ts - 1_800_000, ts - 60_000)) {
            if let Some(aid) = a["id"].as_i64().filter(|&id| id > 0 && !self.is_worker_running(id) && !self.is_external_recently_active(id, 60_000)) { let _ = self.maybe_nudge_abandoned_external_tasks(aid); }
        }
        self.wake_external_candidates(5_000, 15, false).0
    }

    pub fn retry_pending_external_wakes(self: &Arc<Self>) -> Value { let (w, f) = self.wake_external_candidates(0, 0, true); json!({"ok": true, "woken": w, "pending": f}) }
}
