use crate::{args, db::now, hive::{Hive, STALL_MS}, ops};
use hive_protocol::{short, str_val as s};
use std::sync::Arc;

impl Hive {
    pub(super) fn pause_orphaned_worker(self: &Arc<Self>, agent: i64, task: i64, why: &str, need: &str) {
        let ts = now();
        let is_sub = self.is_subagent_task(agent, task) || self.owning_lead_task_for(task, agent).is_some();
        self.db.run(
            "update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status not in ('done','dropped')",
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

    pub(super) fn sweep_orphans_and_stranded_subagents(self: &Arc<Self>, bp_defer: bool) {
        if !self.is_stub() && !bp_defer {
            for t in self.db.all("select t.id, t.agent_id from tasks t join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status='idle' and coalesce(t.mode,'worker') not in ('checklist','external') and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later') and coalesce(t.completed_at,0)=0 and coalesce(t.assignee,'agent')!='owner' and coalesce(t.updated,t.at,0)<=? and a.kind!='claude' and coalesce(a.role,'')!='external' and (coalesce(a.role,'')='subagent' or cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)>0)", args!(now() - 120_000)) {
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
    }
}
