//! Scheduler agent dispatch, follow-up resolution and owner message queue delivery.
use super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DispatchOutcome {
    Delivered,
    Steered,
    Deferred,
    Deduped,
}

#[derive(Clone, Copy, Default)]
struct DispatchOpts<'a> {
    desktop_delivered: bool,
    skip_dedup: bool,
    existing_msg_ids: &'a [i64],
    send_now: bool,
    skip_owner_log: bool,
    urgent_banner: bool,
}

impl Hive {
    pub(super) fn agent_for_session(&self, name: &str, task: i64) -> i64 {
        let (raw, bare) = crate::db::ops::session_args(name);
        let sql = format!(
            "select a.id from agents a where coalesce(a.role,'')!='subagent' and {} order by case when exists (select 1 from projects p where p.lead_agent_id=a.id) then 0 else 1 end, (select count(*) from tasks t where t.agent_id=a.id and t.status!='dropped') desc, a.id desc limit 1",
            crate::db::ops::SESSION_NAME_SQL
        );
        if let Some(a) = self.db.get(&sql, args!(raw, bare)) {
            let id = a["id"].as_i64().unwrap_or(0);
            if self.is_worker_running(id) || self.is_hive_managed_worker(id) {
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
            || (task["agent_id"].as_i64().filter(|&a| a > 0).is_some() && s(&task["status"]) == "working") { return; }
        if !self.is_stub() {
            let req_id = task["request_id"].as_i64().unwrap_or(0);
            let is_vitals = req_id > 0 && self.db.get("select coalesce(node,'') as node from requests where id=?", args!(req_id)).is_some_and(|r| s(&r["node"]) == "vitals");
            if !is_vitals {
                if let crate::vitals::BackpressureDecision::Defer { reason, retry_ms } = self.backpressure_decision_for_project(false, &s(&task["project"])) {
                    let (ts, prog) = (now(), format!("[backpressure] {}", short(&reason, 200)));
                    let changed = s(&task["status"]) != "queued" || s(&task["progress"]) != prog;
                    self.db.run("update tasks set status='queued', resume_at=?, progress=?, updated=? where id=?", args!(ts + retry_ms, prog.clone(), ts, task_id));
                    if changed { self.log(task["agent_id"].as_i64().unwrap_or(0), task_id, 0, "hive", &prog); }
                    self.bump();
                    return;
                }
            }
        }
        let selection = self.resolve_engine(&s(&task["provider"])).and_then(|eng| {
            let (model, effort) = self.resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))?;
            Ok((eng, model, effort))
        });
        let (eng, resolved_m, effort) = match selection {
            Ok(selection) => selection,
            Err(e) => {
                let (ts, need) = (now(), "Sign in on Accounts or choose another AI provider.");
                self.db.run(
                    "update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need=?, updated=? where id=? and status!='dropped'",
                    args!(e.clone(), need, ts, task_id),
                );
                self.log(0, task_id, 0, "hive", &e);
                self.demote_assigned_target_tasks(task_id, ts);
                drop(_lock);
                if self.is_subagent_task(0, task_id) { self.notify_parent_subagent_paused(task_id, "error", &e, need); }
                self.bump();
                return;
            }
        };
        let kind = Self::worker_kind_for(&eng);
        let model = super::model_family(&eng, &resolved_m);
        let owner = task["agent_id"].as_i64().filter(|&a| a > 0).or_else(|| {
            let cont = task["continue_agent"].as_i64().unwrap_or(0);
            (cont > 0
                && self.db.get("select 1 from agents where id=? and kind=? and coalesce(role,'')!='external'", args!(cont, kind)).is_some()
                && self.ready_for_task(cont))
            .then_some(cont)
        });
        if owner.is_some_and(|aid| self.is_external_agent(aid)) {
            return;
        }
        let agent = if let Some(aid) = owner {
            let own = self.db.get("select task_id, status from agents where id=?", args!(aid)).is_some_and(|r| r["task_id"].as_i64() == Some(task_id) && matches!(s(&r["status"]).as_str(), "idle" | "done"));
            if !own || self.running.lock().unwrap().contains_key(&aid) {
                self.db.run("update tasks set agent_id=?, status='queued' where id=?", args!(aid, task_id));
                if !self.ready_for_task(aid) { self.bump(); return; }
            }
            if s(&task["mode"]) == "checklist" {
                self.db.run("update agents set task_id=?, status='working', updated=?, model=?, effort=? where id=?", args!(task_id, now(), model, effort, aid));
            } else {
                self.db.run("update agents set task_id=?, thread=null, tools='', status='working', updated=?, model=?, effort=? where id=?", args!(task_id, now(), model, effort, aid));
            }
            aid
        } else {
            let role = super::project_lead::worker_role_for_task(self, &task);
            self.db.run("insert into agents(task_id,kind,role,name,status,at,updated,model,effort) values(?,?,?,?,'working',?,?,?,?)",
                args!(task_id, kind, role, short(&s(&task["title"]), 60), now(), now(), model, effort))
        };
        let ts = now();
        let upd = if owner.is_some() { "update tasks set agent_id=?, status='working', started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=?" } else { "update tasks set agent_id=?, status='working', started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=? and agent_id is null" };
        self.db.run(upd, args!(agent, ts, ts, task_id));
        self.activate_assigned_target_tasks(task_id, ts);
        self.spawn_turn(agent, "Start on your task now.".into());
        self.bump();
    }

    pub(crate) fn resolve_thread_root_id(&self, follows_up_id: i64) -> i64 {
        // Direct 1-hop parent grouping only — never walk transitive multi-hop ancestors into a mega-thread.
        follows_up_id.max(0)
    }

    pub(crate) fn resolve_followup_task_id(&self, request_id: i64, agent_id: i64, text: &str) -> i64 {
        // Match ONLY explicit quoted `> Follow up on “<Title>”` / `> Follow up on "<Title>"` lines;
        // never fuzzily match prose mentions, generic blockquotes, or version tags.
        let mut quoted_titles: Vec<String> = Vec::new();
        for line in text.lines() {
            let Some(after_gt) = line.trim().strip_prefix('>') else { continue; };
            let inner = after_gt.trim();
            let Some(pfx) = inner.get(.."follow up on ".len()) else { continue; };
            if !pfx.eq_ignore_ascii_case("follow up on ") { continue; }
            let rest = inner["follow up on ".len()..].trim();
            let extracted = rest
                .strip_prefix('“').and_then(|r| r.strip_suffix('”'))
                .or_else(|| rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
                .map(|r| r.trim().to_ascii_lowercase());
            if let Some(t) = extracted.filter(|t| !t.is_empty()) {
                quoted_titles.push(t);
            }
        }
        if quoted_titles.is_empty() { return 0; }
        let rows = if agent_id > 0 {
            self.db.all(
                "select id, title from tasks where (agent_id=? or (request_id=? and request_id>0)) and mode in ('checklist','external') and status!='dropped' order by id desc limit 60",
                args!(agent_id, request_id),
            )
        } else if request_id > 0 {
            self.db.all(
                "select id, title from tasks where request_id=? and mode in ('checklist','external') and status!='dropped' order by id desc limit 60",
                args!(request_id),
            )
        } else {
            return 0;
        };
        if rows.is_empty() { return 0; }
        for raw_t in &quoted_titles {
            if let Some(hit) = rows.iter().find(|r| s(&r["title"]).trim().to_ascii_lowercase() == *raw_t) {
                return hit["id"].as_i64().unwrap_or(0);
            }
            let trunc = raw_t.strip_suffix('…').or_else(|| raw_t.strip_suffix("...")).map(str::trim);
            if let Some(pfx) = trunc.filter(|p| p.chars().count() >= 12) {
                if let Some(hit) = rows.iter().find(|r| s(&r["title"]).trim().to_ascii_lowercase().starts_with(pfx)) {
                    return hit["id"].as_i64().unwrap_or(0);
                }
            }
        }
        0
    }

    pub(crate) fn is_agent_running(&self, agent: i64) -> bool {
        agent > 0 && self.running.lock().unwrap().contains_key(&agent)
    }

    pub fn list_queued_messages(&self, task_id: i64) -> Vec<Value> {
        let aid = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        if aid > 0 { self.db.all("select id, at, from_task as follows_up_task_id, text from messages where kind='queued_owner' and seen=0 and (to_task=? or to_agent=?) order by id asc", args!(task_id, aid)) }
        else { self.db.all("select id, at, from_task as follows_up_task_id, text from messages where kind='queued_owner' and seen=0 and to_task=? order by id asc", args!(task_id)) }
    }

    pub(crate) fn validate_follows_up_task_id(&self, agent: i64, req_id: i64, proj: &str, cand: i64) -> i64 {
        if cand <= 0 { return 0; }
        let Some(r) = self.db.get("select coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid, coalesce(project,'') as proj, status from tasks where id=?", args!(cand)) else { return 0; };
        if s(&r["status"]) == "dropped" { return 0; }
        let (raid, rrid, rproj) = (r["aid"].as_i64().unwrap_or(0), r["rid"].as_i64().unwrap_or(0), s(&r["proj"]));
        let ok = (agent > 0 && raid == agent) || (req_id > 0 && rrid == req_id) || (!proj.trim().is_empty() && !rproj.trim().is_empty() && super::project_lead::canonical_project_slug(self, proj).eq_ignore_ascii_case(&super::project_lead::canonical_project_slug(self, &rproj)) && (agent == 0 || raid == 0 || raid == agent));
        if ok { cand } else { 0 }
    }

    fn validate_fu_for_task(&self, agent: i64, task_id: i64, cand: i64) -> i64 {
        if cand <= 0 { return 0; }
        let eff = if task_id > 0 { task_id } else { self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(agent)).and_then(|r| r["tid"].as_i64()).unwrap_or(0) };
        let (rid, proj) = if eff > 0 { self.db.get("select coalesce(request_id,0) as rid, coalesce(project,'') as proj from tasks where id=?", args!(eff)).map(|r| (r["rid"].as_i64().unwrap_or(0), s(&r["proj"]))).unwrap_or((0, String::new())) } else { (0, String::new()) };
        self.validate_follows_up_task_id(agent, rid, &proj, cand)
    }

    pub fn queue_owner_message(self: &Arc<Self>, task_id: i64, text: &str, follows_up_task_id: i64) -> Result<Value, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() { return Err("Give a message to queue.".into()); }
        let task = self.db.get("select * from tasks where id=?", args!(task_id)).ok_or(format!("there's no task #{task_id}"))?;
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let mut follows_up_task_id = self.validate_follows_up_task_id(aid, task["request_id"].as_i64().unwrap_or(0), &s(&task["project"]), follows_up_task_id);
        if follows_up_task_id <= 0 && !trimmed.starts_with("Clarification selected:") {
            follows_up_task_id = self.validate_follows_up_task_id(aid, task["request_id"].as_i64().unwrap_or(0), &s(&task["project"]), self.resolve_followup_task_id(task["request_id"].as_i64().unwrap_or(0), aid, trimmed));
        }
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

    pub(crate) fn is_native_project_lead(&self, agent: i64, task_id: i64) -> bool {
        if agent <= 0 {
            return false;
        }
        let Some(a) = self.db.get("select role, kind, coalesce(task_id,0) as root_tid from agents where id=?", args!(agent)) else {
            return false;
        };
        let role = s(&a["role"]);
        if role == "external" || role == "subagent" || s(&a["kind"]) == "claude" {
            return false;
        }
        if self.is_subagent_task(agent, task_id) {
            return false;
        }
        let root_tid = a["root_tid"].as_i64().unwrap_or(0);
        if root_tid > 0 && root_tid != task_id && self.is_subagent_task(agent, root_tid) {
            return false;
        }
        true
    }

    fn has_unseen_msg_kind(&self, kind: &str, agent: i64, task_id: i64) -> bool {
        if agent > 0 && task_id > 0 { self.db.get("select 1 from messages where kind=? and seen=0 and (to_agent=? or to_task=?) limit 1", args!(kind, agent, task_id)).is_some() }
        else if agent > 0 { self.db.get("select 1 from messages where kind=? and seen=0 and to_agent=? limit 1", args!(kind, agent)).is_some() }
        else if task_id > 0 { self.db.get("select 1 from messages where kind=? and seen=0 and to_task=? limit 1", args!(kind, task_id)).is_some() }
        else { false }
    }
    pub(crate) fn has_unseen_owner_steer(&self, agent: i64, task_id: i64) -> bool { self.has_unseen_msg_kind("owner_steer", agent, task_id) }
    pub(crate) fn has_unseen_queued_owner(&self, agent: i64, task_id: i64) -> bool { self.has_unseen_msg_kind("queued_owner", agent, task_id) }

    /// Collects all unseen `owner_steer` messages for `(agent, task_id)` and marks ONLY those exact
    /// delivered IDs `seen=1` atomically on injection into a live Hive MCP tool response.
    pub(crate) fn consume_live_owner_steers(&self, agent: i64, task_id: i64) -> Option<String> {
        if agent <= 0 && task_id <= 0 {
            return None;
        }
        let _lock = self.assignments.lock().unwrap();
        let rows = if agent > 0 && task_id > 0 {
            self.db.all(
                "select id, from_task, text from messages where kind='owner_steer' and seen=0 and (to_agent=? or to_task=?) order by id asc",
                args!(agent, task_id),
            )
        } else if agent > 0 {
            self.db.all(
                "select id, from_task, text from messages where kind='owner_steer' and seen=0 and to_agent=? order by id asc",
                args!(agent),
            )
        } else {
            self.db.all(
                "select id, from_task, text from messages where kind='owner_steer' and seen=0 and to_task=? order by id asc",
                args!(task_id),
            )
        };
        if rows.is_empty() {
            return None;
        }
        let mut ids = Vec::with_capacity(rows.len());
        let mut msgs = Vec::with_capacity(rows.len());
        let mut fus = Vec::with_capacity(rows.len());
        for r in &rows {
            let id = r["id"].as_i64().unwrap_or(0);
            if id > 0 { ids.push(id); }
            let txt = s(&r["text"]);
            if !txt.trim().is_empty() {
                msgs.push(txt.trim().to_string());
                fus.push(r["from_task"].as_i64().unwrap_or(0));
            }
        }
        for id in &ids {
            self.db.run("update messages set seen=1 where id=?", args!(*id));
        }
        if msgs.is_empty() {
            return None;
        }
        if agent > 0 {
            let batch_fu = uniform_followup_id(&fus);
            let valid_fu = if batch_fu > 0 { self.validate_fu_for_task(agent, task_id, batch_fu) } else { 0 };
            self.with_evidence_mut(agent, |ev| ev.pending_follows_up = valid_fu);
        }
        self.bump();
        Some(format!(
            "[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]\n{}\n[Acknowledge and address this live owner message right now before continuing or finishing your turn.]",
            msgs.join("\n\n")
        ))
    }

    /// Cleanly interrupts ONLY a busy native Project Lead's own turn (NEVER touching child subagents,
    /// which have distinct `agent_id`s, and NEVER marking tasks as red Error cards) and immediately
    /// respawns the Lead turn with all unseen `owner_steer` messages at the top. Marks ONLY those
    /// exact delivered `owner_steer` IDs `seen=1` AFTER `spawn_turn` executes.
    pub(crate) fn interrupt_lead_for_steer(self: &Arc<Self>, agent: i64, task_id: i64, trigger_steer_id: i64) -> bool {
        if !self.is_native_project_lead(agent, task_id) {
            return false;
        }
        let _lock = self.assignments.lock().unwrap();
        if trigger_steer_id > 0
            && self.db.get("select 1 from messages where id=? and kind='owner_steer' and seen=0", args!(trigger_steer_id)).is_none()
        {
            return false;
        }
        let rows = self.db.all(
            "select id, from_task, text from messages where kind='owner_steer' and seen=0 and (to_task=? or (? > 0 and to_agent=?)) order by id asc",
            args!(task_id, agent, agent),
        );
        if rows.is_empty() {
            return false;
        }
        let mut ids = Vec::with_capacity(rows.len());
        let mut texts = Vec::with_capacity(rows.len());
        let mut fus = Vec::with_capacity(rows.len());
        for r in &rows {
            let id = r["id"].as_i64().unwrap_or(0);
            if id > 0 { ids.push(id); }
            let txt = s(&r["text"]);
            if !txt.trim().is_empty() {
                texts.push(txt.trim().to_string());
                fus.push(r["from_task"].as_i64().unwrap_or(0));
            }
        }
        if texts.is_empty() {
            for id in &ids {
                self.db.run("update messages set seen=1 where id=?", args!(*id));
            }
            return false;
        }
        let ts = now();
        let root_tid = self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(agent))
            .and_then(|r| r["tid"].as_i64())
            .unwrap_or(0);
        let is_ck = self.db.get("select coalesce(mode,'') as m from tasks where id=?", args!(task_id))
            .is_some_and(|r| s(&r["m"]) == "checklist");
        // Fence the interrupted Lead turn so its trailing stdout/exit classifies as `superseded` ->
        // `interrupted` (zero red Error cards, zero child subagent impact).
        self.bump_runner_epoch(agent);
        if self.is_stub() {
            self.kill_running(agent);
        }
        self.last.lock().unwrap().remove(&agent);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        let batch_fu = uniform_followup_id(&fus);
        let valid_fu = if batch_fu > 0 { self.validate_fu_for_task(agent, if task_id > 0 { task_id } else { root_tid }, batch_fu) } else { 0 };
        self.with_evidence_mut(agent, |ev| {
            ev.gate_rejections = 0;
            ev.last_gate_tag.clear();
            ev.pending_follows_up = valid_fu;
        });
        self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
        self.log(agent, task_id, 0, "hive", "Interrupted Lead turn to deliver urgent owner message immediately (child subagents untouched).");
        let reminder = self.prepare_owner_redirect_reminder(agent, task_id, ts);
        let merged = texts.join("\n\n");
        let prompt = if is_ck && root_tid > 0 && root_tid != task_id {
            format!("[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]\nMessage from owner about task #{task_id}: {merged}{reminder}")
        } else {
            format!("[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]\nMessage from owner: {merged}{reminder}")
        };
        // On non-stub workers, `spawn_turn` atomically swaps `running[agent]` and terminates ONLY
        // the old Lead child process before launching the new turn.
        self.spawn_turn(agent, prompt);
        for id in &ids {
            self.db.run("update messages set seen=1 where id=?", args!(*id));
        }
        self.bump();
        true
    }

    fn schedule_lead_steer_watchdog(self: &Arc<Self>, agent: i64, task_id: i64, steer_id: i64) {
        if self.is_stub() || steer_id <= 0 || !self.is_native_project_lead(agent, task_id) {
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            // Give the Lead ~4.5s to consume `owner_steer` naturally on a Hive MCP tool call.
            for _ in 0..15 {
                std::thread::sleep(std::time::Duration::from_millis(300));
                if !me.is_agent_running(agent) {
                    return;
                }
                let still_unseen = me.db
                    .get("select 1 from messages where id=? and kind='owner_steer' and seen=0", args!(steer_id))
                    .is_some();
                if !still_unseen {
                    return;
                }
            }
            let _ = me.interrupt_lead_for_steer(agent, task_id, steer_id);
        });
    }

    pub fn send_queued_message_now(self: &Arc<Self>, task_id: i64, msg_id: i64) -> Result<Value, String> {
        let aid = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        let row = self.db.get(
            "select id, kind, from_task, text from messages where id=? and kind in ('queued_owner','owner_steer') and seen=0 and (to_task=? or (? > 0 and to_agent=?))",
            args!(msg_id, task_id, aid, aid),
        ).ok_or("Queued message not found.")?;
        let already_logged = s(&row["kind"]) == "owner_steer";
        // NEVER mark `seen=1` before verified delivery; bypass `is_dup_owner_msg` completely.
        let outcome = self.message_task_internal(
            task_id,
            0,
            &s(&row["text"]),
            "owner",
            row["from_task"].as_i64().unwrap_or(0),
            DispatchOpts {
                desktop_delivered: false,
                skip_dedup: true,
                existing_msg_ids: &[msg_id],
                send_now: true,
                skip_owner_log: already_logged,
                urgent_banner: true,
            },
        )?;
        Ok(json!({
            "ok": true,
            "queued": false,
            "steered": outcome == DispatchOutcome::Steered,
            "queued_messages": self.list_queued_messages(task_id)
        }))
    }

    pub fn send_owner_message(self: &Arc<Self>, task_id: i64, text: &str, follows_up_task_id: i64, desktop_delivered: bool, send_now: bool) -> Result<Value, String> {
        self.send_task_message(task_id, text, "owner", follows_up_task_id, desktop_delivered, send_now)
    }

    pub fn send_task_message(self: &Arc<Self>, task_id: i64, text: &str, from: &str, follows_up_task_id: i64, desktop_delivered: bool, send_now: bool) -> Result<Value, String> {
        let outcome = self.message_task_internal(
            task_id,
            0,
            text,
            from,
            follows_up_task_id,
            DispatchOpts {
                desktop_delivered,
                skip_dedup: false,
                existing_msg_ids: &[],
                send_now,
                skip_owner_log: false,
                urgent_banner: send_now,
            },
        )?;
        let delivery = if desktop_delivered {
            "desktop_ui"
        } else if outcome == DispatchOutcome::Steered {
            "steer"
        } else {
            "server"
        };
        Ok(json!({
            "ok": true,
            "queued": false,
            "steered": outcome == DispatchOutcome::Steered,
            "delivery": delivery,
            "queued_messages": self.list_queued_messages(task_id)
        }))
    }

    pub(super) fn drain_queued_messages(self: &Arc<Self>, agent: i64, task_id: i64) -> bool {
        if self.is_agent_running(agent) { return false; }
        // Never silently auto-resume an agent explicitly paused by the owner via `pause_task`
        // until a newer message arrives after the pause or the owner clicks Resume.
        if agent > 0
            && self.db.get("select status from agents where id=?", args!(agent)).is_some_and(|r| s(&r["status"]) == "idle")
        {
            let paused_at = self.db.get(
                "select max(at) as ma from log where (agent_id=?1 or task_id=?2) and who='hive' and text in ('Paused by owner.','Parked for later.')",
                args!(agent, task_id),
            ).and_then(|r| r["ma"].as_i64()).unwrap_or(0);
            if paused_at > 0
                && self.db.get(
                    "select 1 from messages where kind in ('owner_steer','queued_owner','queued_event') and seen=0 and at>?3 and (to_task=?1 or to_agent=?2) limit 1",
                    args!(task_id, agent, paused_at),
                ).is_none()
            {
                return false;
            }
        }
        let rows = self.db.all(
            "select id, kind, from_task, text from messages where kind in ('owner_steer','queued_owner','queued_event') and seen=0 and (to_task=? or (? > 0 and to_agent=?)) order by case kind when 'owner_steer' then 0 when 'queued_owner' then 1 else 2 end, id asc",
            args!(task_id, agent, agent),
        );
        if rows.is_empty() { return false; }
        let (mut steer_ids, mut queued_owner_ids, mut event_ids, mut empty_ids) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut steer_msgs, mut owner_msgs, mut event_msgs, mut owner_fus) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for r in &rows {
            let mid = r["id"].as_i64().unwrap_or(0);
            let txt = s(&r["text"]);
            let trimmed = txt.trim();
            if trimmed.is_empty() {
                if mid > 0 { empty_ids.push(mid); }
                continue;
            }
            match s(&r["kind"]).as_str() {
                "owner_steer" => {
                    if mid > 0 { steer_ids.push(mid); }
                    steer_msgs.push(trimmed.to_string());
                    owner_fus.push(r["from_task"].as_i64().unwrap_or(0));
                }
                "queued_owner" => {
                    if mid > 0 { queued_owner_ids.push(mid); }
                    owner_msgs.push(trimmed.to_string());
                    owner_fus.push(r["from_task"].as_i64().unwrap_or(0));
                }
                _ => {
                    if mid > 0 { event_ids.push(mid); }
                    event_msgs.push(trimmed.to_string());
                }
            }
        }
        for id in empty_ids {
            self.db.run("update messages set seen=1 where id=?", args!(id));
        }
        if steer_msgs.is_empty() && owner_msgs.is_empty() && event_msgs.is_empty() {
            self.bump();
            return false;
        }
        let mut deliver_ids = Vec::with_capacity(steer_ids.len() + queued_owner_ids.len() + event_ids.len());
        let res = if !steer_msgs.is_empty() || !owner_msgs.is_empty() {
            deliver_ids.extend_from_slice(&steer_ids);
            deliver_ids.extend_from_slice(&queued_owner_ids);
            deliver_ids.extend_from_slice(&event_ids);
            let mut combined = Vec::with_capacity(steer_msgs.len() + owner_msgs.len() + 1);
            combined.extend(steer_msgs.iter().cloned());
            combined.extend(owner_msgs.iter().cloned());
            if !event_msgs.is_empty() {
                combined.push(format!("[Queued internal updates]\n{}", event_msgs.join("\n")));
            }
            // `owner_steer` rows were already logged to `log` as `who='owner'` on arrival; log ONLY
            // `queued_owner` texts when mixed so chat history shows every owner message once.
            let skip_owner_log = if !steer_msgs.is_empty() && !owner_msgs.is_empty() {
                self.log(agent, task_id, 0, "owner", &owner_msgs.join("\n\n"));
                true
            } else {
                owner_msgs.is_empty()
            };
            self.message_task_internal(
                task_id,
                0,
                &combined.join("\n\n"),
                "owner",
                uniform_followup_id(&owner_fus),
                DispatchOpts {
                    desktop_delivered: false,
                    skip_dedup: true,
                    existing_msg_ids: &deliver_ids,
                    send_now: false,
                    skip_owner_log,
                    urgent_banner: !steer_msgs.is_empty(),
                },
            )
        } else {
            deliver_ids.extend_from_slice(&event_ids);
            self.message_task_internal(
                task_id,
                0,
                &event_msgs.join("\n\n"),
                "handoff",
                0,
                DispatchOpts {
                    desktop_delivered: false,
                    skip_dedup: true,
                    existing_msg_ids: &deliver_ids,
                    send_now: false,
                    skip_owner_log: false,
                    urgent_banner: false,
                },
            )
        };
        matches!(res, Ok(DispatchOutcome::Delivered))
    }

    pub fn message_task(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str) -> Result<(), String> {
        self.message_task_with_followup(task_id, request, text, from, 0)
    }

    pub fn message_task_with_followup(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64) -> Result<(), String> {
        self.message_task_with_delivery(task_id, request, text, from, follows_up_task_id, false)
    }

    pub fn message_task_with_delivery(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64, desktop_delivered: bool) -> Result<(), String> {
        self.message_task_internal(
            task_id,
            request,
            text,
            from,
            follows_up_task_id,
            DispatchOpts {
                desktop_delivered,
                skip_dedup: false,
                existing_msg_ids: &[],
                send_now: false,
                skip_owner_log: false,
                urgent_banner: false,
            },
        ).map(|_| ())
    }

    fn mark_delivered_msg_ids(&self, ids: &[i64]) {
        for &mid in ids {
            if mid > 0 {
                self.db.run("update messages set seen=1 where id=?", args!(mid));
            }
        }
    }

    fn message_task_internal(self: &Arc<Self>, mut task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64, opts: DispatchOpts<'_>) -> Result<DispatchOutcome, String> {
        let mut task = self.db.get("select * from tasks where id=?", args!(task_id)).ok_or(format!("there's no task #{task_id}"))?;
        if s(&task["status"]) == "dropped" && from != "owner" { return Ok(DispatchOutcome::Delivered); }
        let (mut req_id, mut agent_opt, mut redirected_from) = (task["request_id"].as_i64().unwrap_or(request), task["agent_id"].as_i64(), None);
        if from == "owner" && s(&task["status"]) == "dropped" && req_id > 0 {
            let pid = self.db.get("select cast(coalesce(json_extract(context,'$.parent_task_id'),0) as integer) as pid from requests where id=?", args!(req_id)).and_then(|r| r["pid"].as_i64()).unwrap_or(0);
            if pid > 0 && pid != task_id {
                if let Some(pt) = self.db.get("select * from tasks where id=? and status!='dropped'", args!(pid)) {
                    redirected_from = Some(task_id); task_id = pid; task = pt;
                    req_id = task["request_id"].as_i64().unwrap_or(request); agent_opt = task["agent_id"].as_i64();
                }
            }
        }
        // Deduplication applies ONLY to raw duplicate client HTTP posts — NEVER to `send_queued_message_now` or `drain_queued_messages`.
        if !opts.skip_dedup && from == "owner" && self.is_dup_owner_msg(task_id, text, "msg") { return Ok(DispatchOutcome::Deduped); }
        if let Some(old_tid) = redirected_from { self.log(agent_opt.unwrap_or(0), task_id, req_id, "hive", &format!("Routed owner message from dropped subagent #{old_tid} to parent Lead task #{task_id}.")); }
        let proj = s(&task["project"]);
        let follows_up_task_id = self.validate_follows_up_task_id(agent_opt.unwrap_or(0), req_id, &proj, follows_up_task_id);
        let mut explicit_fu = 0i64;
        if from == "owner" {
            self.reset_spin_breaker(task_id);
            explicit_fu = if follows_up_task_id > 0 { follows_up_task_id } else if text.starts_with("Clarification selected:") { 0 } else { self.validate_follows_up_task_id(agent_opt.unwrap_or(0), req_id, &proj, self.resolve_followup_task_id(req_id, agent_opt.unwrap_or(0), text)) };
            if explicit_fu > 0 && explicit_fu != task_id {
                if let Some(ft) = self.db.get("select * from tasks where id=?", args!(explicit_fu)) { let fa = ft["agent_id"].as_i64(); if fa == agent_opt || fa.is_none() || (req_id > 0 && ft["request_id"].as_i64() == Some(req_id)) { task_id = explicit_fu; task = ft; if fa.is_some() { agent_opt = fa; } self.reset_spin_breaker(task_id); } }
            }
        } else if let Some(reason) = self.is_spin_breaker_tripped(task_id) {
            self.trip_spin_breaker(agent_opt.unwrap_or(0), task_id, &reason);
            return Ok(DispatchOutcome::Deferred);
        }
        let dep_dropped = self.task_deps(&task).into_iter().any(|dep| self.db.get("select status from tasks where id=?", args!(dep)).is_some_and(|r| s(&r["status"]) == "dropped"));
        if dep_dropped && from == "owner" && text.starts_with("Clarification selected: Drop this task") {
            self.drop_task(task_id);
            self.mark_delivered_msg_ids(opts.existing_msg_ids);
            return Ok(DispatchOutcome::Delivered);
        }
        let Some(agent) = agent_opt.filter(|&a| a > 0) else {
            if !(from == "owner" && opts.skip_owner_log) {
                self.log(0, task_id, request, from, text);
            }
            let ts = now();
            if (from == "owner" && (dep_dropped || s(&task["status"]) == "done")) || matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "queued" | "waiting_on") {
                self.db.run(if dep_dropped { "update tasks set status='open', depends_on=0, depends_on_json='', why=null, need=null, progress=case when lower(coalesce(progress,'')) like 'waiting%' then '' else progress end, updated=? where id=?" } else { "update tasks set status='open', why=null, need=null, progress=case when lower(coalesce(progress,'')) like 'waiting%' then '' else progress end, updated=? where id=?" }, args!(ts, task_id));
            } else { self.db.run("update tasks set updated=? where id=?", args!(ts, task_id)); }
            if from == "owner" { self.db.run("update tasks set reviewed_at=0 where id=?", args!(task_id)); ops::resolve_open_clarifications(self, task_id, 0, "owner_reply"); }
            self.mark_delivered_msg_ids(opts.existing_msg_ids);
            self.bump();
            return Ok(DispatchOutcome::Delivered);
        };
        if dep_dropped && (from == "owner" || matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "done")) { self.db.run("update tasks set depends_on=0, depends_on_json='' where id=?", args!(task_id)); }
        let a = self.db.get("select * from agents where id=?", args!(agent)).ok_or("no such agent")?;
        let is_ext_agent = s(&a["role"]) == "external" || s(&a["kind"]) == "claude";
        // Active native worker live-steer path:
        // - Never mark `queued_owner` / `owner_steer` `seen=1` before verified delivery.
        // - Immediate owner sends (`queue: false` / `Send now`) become `kind='owner_steer'` (`seen=0`)
        //   and log immediately to `log` as `who='owner'`, piggybacking onto live MCP tool returns.
        // - For busy native Project Leads (NOT coding subagents), `Send now` interrupts ONLY the Lead's
        //   own turn immediately (child subagents untouched), while normal immediate sends give the
        //   Lead ~4.5s to consume via MCP tool before cleanly interrupting + respawning the Lead turn.
        if !is_ext_agent && !matches!(from, "orchestrator" | "hive") {
            let live_steer_id: Option<i64> = {
                let _lock = self.assignments.lock().unwrap();
                if self.is_agent_running(agent) {
                    let ts = now();
                    if from == "owner" {
                        if !opts.existing_msg_ids.is_empty() && !opts.send_now {
                            // Concurrent race while `drain_queued_messages` was draining existing
                            // unseen rows: leave them `seen=0` intact with zero duplication.
                            self.bump();
                            return Ok(DispatchOutcome::Deferred);
                        }
                        if !opts.skip_owner_log {
                            self.log(agent, task_id, request, from, text);
                        }
                        let sid = if opts.existing_msg_ids.len() == 1 && opts.existing_msg_ids[0] > 0 {
                            let mid = opts.existing_msg_ids[0];
                            self.db.run(
                                "update messages set kind='owner_steer', from_task=?, seen=0, at=? where id=?",
                                args!(explicit_fu, ts, mid),
                            );
                            mid
                        } else {
                            self.db.run(
                                "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,?,?,?,'owner_steer',1,?,0)",
                                args!(ts, explicit_fu, agent, task_id, text.trim()),
                            )
                        };
                        ops::resolve_open_clarifications(self, task_id, 0, "owner_reply");
                        self.bump();
                        Some(sid)
                    } else {
                        if opts.existing_msg_ids.is_empty() {
                            self.log(agent, task_id, request, from, text);
                            self.db.run(
                                "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_event',1,?,0)",
                                args!(ts, agent, task_id, format!("[{from}] {}", text.trim())),
                            );
                        }
                        self.bump();
                        return Ok(DispatchOutcome::Deferred);
                    }
                } else {
                    None
                }
            };
            if let Some(sid) = live_steer_id {
                if self.is_native_project_lead(agent, task_id) {
                    if opts.send_now {
                        let _ = self.interrupt_lead_for_steer(agent, task_id, sid);
                    } else {
                        self.schedule_lead_steer_watchdog(agent, task_id, sid);
                    }
                }
                return Ok(DispatchOutcome::Steered);
            }
        }
        if !(from == "owner" && opts.skip_owner_log) {
            self.log(agent, task_id, request, from, text);
        }
        let (was_needs, ts) = (s(&task["status"]) == "needs", now());
        let mode = s(&task["mode"]);
        let has_completed_deliverable = s(&task["status"]) == "done"
            || (task["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&task["outcome"]).trim().is_empty());
        let has_other_task = a["task_id"].as_i64().filter(|&n| n > 0).is_some_and(|n| n != task_id)
            || self.db.get("select 1 from tasks where agent_id=? and id!=? and status!='dropped' and coalesce(assignee,'agent')!='owner' and (status in ('working','open','needs','waiting_on') or id>?) limit 1", args!(agent, task_id, task_id)).is_some();
        let explicit_target_reopen = (follows_up_task_id > 0 && follows_up_task_id == task_id) || text.starts_with("Clarification selected:");
        let is_repeat_trigger = from == "hive" && text.starts_with("Time for this task's next run");
        let is_done_item = has_completed_deliverable
            && (mode == "checklist" || (!is_repeat_trigger && from != "owner") || (has_other_task && !explicit_target_reopen));
        if is_ext_agent {
            let was_idle = matches!(s(&a["status"]).as_str(), "idle" | "done");
            let has_unmet = s(&task["status"]) == "waiting_on" || !self.unresolved_deps(&self.task_deps(&task)).is_empty();
            self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
            if !has_unmet && !is_done_item {
                let sql = if was_needs { "update tasks set status='working', needs_kind='', why=null, need=null, progress='', completed_at=case when status='done' then 0 else completed_at end, view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status in ('needs','done','dropped','idle')" } else { "update tasks set status='working', needs_kind='', why=null, need=null, progress='', completed_at=case when status='done' then 0 else completed_at end, updated=? where id=? and status in ('needs','done','dropped','idle')" };
                self.db.run(sql, args!(ts, task_id));
            }
            if from == "owner" {
                self.with_evidence_mut(agent, |ev| ev.pending_follows_up = explicit_fu);
                if !is_done_item {
                    self.db.run("update tasks set reviewed_at=case when id=?1 then 0 else reviewed_at end, progress=case when status='working' then '' else progress end, updated=?2 where id=?1 or (agent_id=?3 and coalesce(mode,'worker') not in ('checklist','external') and status='working')", args!(task_id, ts, agent));
                }
                ops::resolve_open_clarifications(self, task_id, 0, "owner_reply");
            }
            if opts.desktop_delivered {
                self.mark_delivered_msg_ids(opts.existing_msg_ids);
                self.bump();
                return Ok(DispatchOutcome::Delivered);
            }
            let reminder = if from == "owner" { self.prepare_owner_redirect_reminder(agent, task_id, ts) } else { String::new() };
            let tz_note = if from == "owner" { self.owner_device_clock_line().map(|c| format!("\n[{c}]")).unwrap_or_default() } else { String::new() };
            let msg_text = format!("From {from} about task #{task_id}: {text}{reminder}{tz_note}");
            let msg_id = self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(ts, agent, task_id, &msg_text));
            self.mark_delivered_msg_ids(opts.existing_msg_ids);
            self.bump();
            #[cfg(not(test))]
            self.schedule_external_resume(&s(&a["name"]), task_id, msg_id, &msg_text, was_idle);
            #[cfg(test)]
            let _ = (msg_id, was_idle);
            return Ok(DispatchOutcome::Delivered);
        }
        if matches!(from, "handoff" | "scheduler") && was_needs {
            self.db.run("update tasks set updated=? where id=?", args!(ts, task_id));
            self.mark_delivered_msg_ids(opts.existing_msg_ids);
            self.bump();
            return Ok(DispatchOutcome::Delivered);
        }
        let (root_tid, is_ck) = (a["task_id"].as_i64().unwrap_or(0), s(&task["mode"]) == "checklist");
        if from == "owner" { ops::resolve_open_clarifications(self, task_id, 0, "owner_reply"); }
        if is_ck && root_tid > 0 && root_tid != task_id {
            // Never hijack an unrelated or stale session root task back to 'working';
            // only wake the agent row below while keeping the target checklist item active.
        } else if a["task_id"] != task["id"] {
            let busy = self.running.lock().unwrap().contains_key(&agent) || s(&a["status"]) == "working";
            if busy && !is_done_item {
                if !is_ck { self.db.run("update tasks set status='queued', updated=? where id=?", args!(ts, task_id)); }
                if opts.existing_msg_ids.is_empty() {
                    let (kind, fu, body) = if from == "owner" { ("owner_steer", explicit_fu, text.trim().to_string()) } else { ("queued_event", 0, format!("[{from}] {}", text.trim())) };
                    self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,?,?,?,?,1,?,0)", args!(ts, fu, agent, task_id, kind, body));
                }
                self.bump();
                return Ok(DispatchOutcome::Deferred);
            }
            if !is_done_item {
                self.db.run("update agents set task_id=?, updated=? where id=?", args!(task_id, ts, agent));
            }
        }
        let _lock = self.assignments.lock().unwrap();
        if !matches!(from, "orchestrator" | "hive") && self.is_agent_running(agent) {
            // Closed TOCTOU window: agent started running before we spawned a new turn.
            if from == "owner" {
                if was_needs && is_ck && !is_done_item {
                    self.db.run("update tasks set status='open', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='', view_rev=coalesce(view_rev,0)+1, updated=? where id=?", args!(ts, task_id));
                }
                let sid = if opts.existing_msg_ids.len() == 1 && opts.existing_msg_ids[0] > 0 {
                    let mid = opts.existing_msg_ids[0];
                    self.db.run("update messages set kind='owner_steer', from_task=?, seen=0, at=? where id=?", args!(explicit_fu, ts, mid));
                    mid
                } else if opts.existing_msg_ids.is_empty() {
                    self.db.run(
                        "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,?,?,?,'owner_steer',1,?,0)",
                        args!(ts, explicit_fu, agent, task_id, text.trim()),
                    )
                } else {
                    0
                };
                self.bump();
                drop(_lock);
                if sid > 0 && self.is_native_project_lead(agent, task_id) {
                    if opts.send_now {
                        let _ = self.interrupt_lead_for_steer(agent, task_id, sid);
                    } else {
                        self.schedule_lead_steer_watchdog(agent, task_id, sid);
                    }
                }
                return Ok(if sid > 0 { DispatchOutcome::Steered } else { DispatchOutcome::Deferred });
            } else if opts.existing_msg_ids.is_empty() {
                self.db.run(
                    "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_event',1,?,0)",
                    args!(ts, agent, task_id, format!("[{from}] {}", text.trim())),
                );
            }
            self.bump();
            return Ok(DispatchOutcome::Deferred);
        }
        if !is_done_item && (matches!(s(&task["status"]).as_str(), "idle" | "needs" | "done" | "dropped" | "queued" | "waiting_on" | "error" | "failed") || (is_ck && from == "hive-dependency" && s(&task["status"]) == "open" && !self.is_pure_lead_agent(agent))) {
            let next_st = if is_ck && self.is_pure_lead_agent(agent) && !self.has_active_checklist_subagent(task_id, ts) { "open" } else { "working" };
            if !(from == "hive-dependency" && next_st == s(&task["status"]) && !was_needs) {
                let sql = if was_needs { "update tasks set status=?, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='', completed_at=case when status='done' then 0 else completed_at end, view_rev=coalesce(view_rev,0)+1, updated=? where id=?" } else { "update tasks set status=?, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='', completed_at=case when status='done' then 0 else completed_at end, updated=? where id=?" };
                self.db.run(sql, args!(next_st, ts, task_id));
            }
        }
        if from == "owner" && !is_done_item {
            self.db.run("update tasks set reviewed_at=case when id=?1 then 0 else reviewed_at end, progress=case when status='working' then '' else progress end, updated=?2 where id=?1 or (agent_id=?3 and coalesce(mode,'worker') not in ('checklist','external') and status='working')", args!(task_id, ts, agent));
        }
        self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
        if !is_ck && self.is_subagent_task(agent, task_id) { self.activate_assigned_target_tasks(task_id, ts); }
        self.bump();
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.with_evidence_mut(agent, |ev| { ev.gate_rejections = 0; ev.last_gate_tag.clear(); ev.pending_follows_up = explicit_fu; });
        let reminder = if from == "owner" { self.prepare_owner_redirect_reminder(agent, task_id, ts) } else { String::new() };
        let hdr = if opts.urgent_banner && from == "owner" { "[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]\n" } else { "" };
        let prompt = if is_ck && root_tid > 0 && root_tid != task_id { format!("{hdr}Message from {from} about task #{task_id}: {text}{reminder}") } else { format!("{hdr}Message from {from}: {text}{reminder}") };
        self.spawn_turn(agent, prompt);
        // Verified delivery occurred (turn spawned) — only now mark these exact message IDs `seen=1`.
        self.mark_delivered_msg_ids(opts.existing_msg_ids);
        self.bump();
        Ok(DispatchOutcome::Delivered)
    }

    fn prepare_owner_redirect_reminder(&self, agent: i64, task_id: i64, _ts: i64) -> String {
        let rows = self.agent_checklist_rows(agent, task_id, true);
        if rows.is_empty() { return String::new(); }
        let mut items = Vec::with_capacity(rows.len());
        for r in rows {
            let (sid, sst) = (r["id"].as_i64().unwrap_or(0), s(&r["status"]));
            if sid <= 0 { continue; }
            // Never demote or stop active `working` tasks when a new owner prompt arrives.
            items.push(format!("#{sid} \"{}\" ({sst})", short(s(&r["title"]).trim(), 60)));
        }
        if items.is_empty() { String::new() } else { format!("\n\n[Active/interrupted session tasks — do NOT stop or silently abandon: {}; keep active tasks running, delegate via spawn_subagent, or explicitly complete/pause them]", items.join(", ")) }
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
            let mode = if want_resume && !is_external && (matches!(st.as_str(), "needs" | "queued" | "idle" | "error" | "failed") || (st == "working" && cfg_changed)) {
                self.db.run("update tasks set needs_is_error=0, needs_kind='', resume_at=0, why=NULL, need=NULL, progress='', status=?, updated=? where id=?", args!(if aid > 0 { "working" } else { "open" }, now(), tid));
                if aid > 0 { self.db.run("update agents set status='working', updated=? where id=?", args!(now(), aid)); 1u8 } else { 2u8 }
            } else { 0u8 };
            (aid, canon_prov, stored_m, effort, mode)
        };
        let lbl = crate::setup::label(canon_prov);
        if resume_mode > 0 {
            self.reset_spin_breaker(tid);
            if aid > 0 {
                if let Some(head_tid) = self.db.get("select task_id from agents where id=?", args!(aid)).and_then(|r| r["task_id"].as_i64()).filter(|&n| n > 0 && n != tid) {
                    self.reset_spin_breaker(head_tid);
                }
            }
        }
        if resume_mode == 1 {
            self.kill_running(aid);
            self.bump_runner_epoch(aid);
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
    pub fn owner_timezone_info(&self) -> Option<(String, i32, String)> {
        let raw = self.db.get("select data_json from objects where kind='hive_config' and scope='owner_tz' and status!='deleted' order by id desc limit 1", &[]).map(|r| s(&r["data_json"]))?;
        let v: Value = serde_json::from_str(&raw).ok()?;
        let off = v["owner_tz_offset_mins"].as_i64().and_then(|n| i32::try_from(n).ok()).filter(|n| (-720..=840).contains(n))?;
        let iana = s(&v["owner_tz_iana"]).trim().to_string();
        Some((iana.clone(), off, format_tz_label(&iana, off)))
    }
    pub(crate) fn sync_owner_timezone(&self, raw_iana: Option<&str>, raw_offset: Option<&str>) -> bool {
        let (ri, ro) = (raw_iana.map(str::trim).filter(|v| !v.is_empty()), raw_offset.map(str::trim).filter(|v| !v.is_empty()));
        if ri.is_none() && ro.is_none() { return false; }
        let iana = match ri { Some(v) => match validate_iana_tz(v) { Some(ok) => Some(ok), None => return false }, None => None };
        let off = match ro {
            Some(v) => match parse_tz_offset_mins(v) { Some(ok) => ok, None => return false },
            None => match iana.as_deref() { Some(t) if matches!(t.to_ascii_uppercase().as_str(), "UTC" | "GMT" | "ETC/UTC" | "ETC/GMT") => 0, _ => return false },
        };
        let ex = self.db.get("select id, data_json from objects where kind='hive_config' and scope='owner_tz' and status!='deleted' order by id desc limit 1", &[]);
        let prev = ex.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).and_then(|v| Some((s(&v["owner_tz_iana"]), i32::try_from(v["owner_tz_offset_mins"].as_i64()?).ok()?)));
        let next_iana = match iana { Some(tz) => tz, None => match &prev { Some((pi, po)) if *po == off => pi.clone(), _ => String::new() } };
        if prev.as_ref().is_some_and(|(pi, po)| *pi == next_iana && *po == off) { return false; }
        let (ts, data) = (now(), json!({"owner_tz_iana": next_iana, "owner_tz_offset_mins": off, "owner_tz_updated_at": now()}).to_string());
        if let Some(id) = ex.and_then(|r| r["id"].as_i64()).filter(|&n| n > 0) { self.db.run("update objects set data_json=?, updated=? where id=?", args!(data, ts, id)); }
        else { self.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_config','owner_tz','open','Owner Device Timezone',?,?,?)", args!(data, ts, ts)); }
        self.bump(); true
    }
    pub(crate) fn owner_device_clock_line(&self) -> Option<String> { let (iana, off, _) = self.owner_timezone_info()?; Some(format_owner_device_clock_at(&iana, off, now())) }
    pub(crate) fn has_active_schema_eval_rule(&self, fn_name: &str) -> bool {
        self.db.get("select 1 from rules where active=1 and lower(coalesce(verifier_kind,''))='schema_eval' and instr(coalesce(verifier_config,''), ?)>0 limit 1", args!(fn_name)).is_some()
            || self.db.all("select text from rules where active=1 and trim(coalesce(verifier_kind,''))=''", &[]).into_iter().any(|r| hive_protocol::rules::verifiers::compile_verifier_for_rule(&s(&r["text"])).is_some_and(|(k, c)| k == "schema_eval" && c["fn"].as_str() == Some(fn_name)))
    }
    pub(crate) fn check_raw_utc_rule(&self, text: &str) -> Result<(), String> {
        if text.trim().is_empty() { return Ok(()); }
        let tz = self.owner_timezone_info();
        let default_on = tz.as_ref().is_some_and(|(_, o, _)| *o != 0) && crate::db::settings_catalog::local_timezone_timestamps_enabled(self);
        if !default_on && !self.has_active_schema_eval_rule("check_raw_utc_timestamps") { return Ok(()); }
        let (lbl, off) = tz.as_ref().map_or((None, None), |(_, o, l)| (Some(l.as_str()), Some(*o)));
        hive_protocol::rules::verifiers::eval_schema_check("check_raw_utc_timestamps", text, lbl, off).map_or(Ok(()), Err)
    }
}

fn validate_iana_tz(raw: &str) -> Option<String> { let t = raw.trim(); (!t.is_empty() && t.len() <= 64 && !t.contains("..") && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'/' | b'+' | b'-' | b'.'))).then(|| t.to_string()) }
fn parse_tz_offset_mins(raw: &str) -> Option<i32> { raw.trim().parse::<i32>().ok().filter(|v| (-720..=840).contains(v)) }
fn format_utc_offset(off: i32) -> String { if off == 0 { "UTC".into() } else { let (sg, a) = (if off > 0 { '+' } else { '-' }, off.unsigned_abs()); if a % 60 == 0 { format!("UTC{sg}{}", a / 60) } else { format!("UTC{sg}{}:{:02}", a / 60, a % 60) } } }
fn format_tz_label(iana: &str, off: i32) -> String { let (o, tz) = (format_utc_offset(off), iana.trim()); if tz.is_empty() || tz.eq_ignore_ascii_case(&o) { o } else { format!("{tz} ({o})") } }
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468; let era = if z >= 0 { z } else { z - 146_096 } / 146_097; let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153; let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe as i64 + era * 400 + i64::from(m <= 2), m as u32, d as u32)
}
pub(crate) fn format_owner_device_clock_at(iana: &str, off: i32, now_ms: i64) -> String {
    let secs = now_ms.div_euclid(1000) + i64::from(off) * 60;
    let ((y, mo, d), sod) = (civil_from_days(secs.div_euclid(86_400)), secs.rem_euclid(86_400));
    let (hh, mm, o, tz) = (sod / 3600, (sod % 3600) / 60, format_utc_offset(off), iana.trim());
    if tz.is_empty() || tz.eq_ignore_ascii_case(&o) { format!("Owner device time: {y:04}-{mo:02}-{d:02} {hh:02}:{mm:02} {o}") } else { format!("Owner device time: {y:04}-{mo:02}-{d:02} {hh:02}:{mm:02} {o} ({tz})") }
}

fn uniform_followup_id(fus: &[i64]) -> i64 {
    let Some(&first) = fus.first() else { return 0; };
    if first > 0 && fus.iter().all(|&f| f == first) { first } else { 0 }
}

#[cfg(test)]
mod owner_tz_tests {
    use super::*;
    #[test]
    fn owner_timezone_sync_clock_injection_and_compiled_utc_gate_respect_d019_purity() {
        let dir = std::env::temp_dir().join(format!("hive-tz-test-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        assert_eq!((format_owner_device_clock_at("America/Chicago", -360, 1_798_547_400_000), format_owner_device_clock_at("America/Chicago", -360, 1_709_255_700_000), format_owner_device_clock_at("Asia/Kolkata", 330, 1_798_574_400_000)), ("Owner device time: 2026-12-29 06:30 UTC-6 (America/Chicago)".into(), "Owner device time: 2024-02-29 19:15 UTC-6 (America/Chicago)".into(), "Owner device time: 2026-12-30 01:30 UTC+5:30 (Asia/Kolkata)".into()));
        assert!(!hive.sync_owner_timezone(Some("America/Chicago; bad"), Some("-360")) && !hive.sync_owner_timezone(Some("America/Chicago"), Some("999")) && hive.owner_timezone_info().is_none() && hive.sync_owner_timezone(Some("America/Chicago"), Some("-360")));
        let (ver1, upd1) = (hive.state_ver(), hive.db.get("select updated from objects where kind='hive_config' and scope='owner_tz'", &[]).unwrap()["updated"].as_i64().unwrap());
        assert_eq!((hive.owner_timezone_info(), hive.sync_owner_timezone(Some("America/Chicago"), Some("-360")), hive.state_ver()), (Some(("America/Chicago".into(), -360, "America/Chicago (UTC-6)".into())), false, ver1));
        assert_eq!(hive.db.get("select updated from objects where kind='hive_config' and scope='owner_tz'", &[]).unwrap()["updated"].as_i64().unwrap(), upd1);
        let req = hive.db.run("insert into requests(text,node,context,status,at) values('Check status','mac','{}','done',1)", &[]);
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',1,1)", &[]);
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','Check status','Check status','working',?,'checklist',1,1)", args!(req, aid));
        let trow = hive.db.get("select * from tasks where id=?", args!(tid)).unwrap();
        let fup = hive.with_followup_rules(&trow, "", "Message from owner: What time did the run finish?");
        assert!(hive.instructions(&trow).contains("UTC-6 (America/Chicago)") && fup.contains("[Owner device time:") && crate::hive::gates::is_owner_followup_turn(&fup) && crate::hive::gates::extract_substantive_owner_prompt(&fup, true) == Some("What time did the run finish?".into()));
        // Default-on local-timezone enforcement when synced offset != 0 (no explicit rule needed).
        assert!(hive.check_raw_utc_rule("No change since 10:09 UTC.").unwrap_err().contains("America/Chicago (UTC-6)"));
        assert_eq!(hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": "No change since 10:09 UTC."})).unwrap_err().0, "raw utc timestamp");
        assert!(hive.check_deferred_work_tracked(aid, tid, "No change since 10:09 UTC.").unwrap_err().contains("America/Chicago (UTC-6)") && hive.prepare_pause_outcome(tid, "", "Last ping at 10:09 UTC.", "Retry?", false).unwrap_err().contains("America/Chicago (UTC-6)") && hive.check_raw_utc_rule("No change since 4:09 AM CST.").is_ok());
        // Settings opt-out disables default-on enforcement when no explicit compiled rule is active.
        crate::db::settings_catalog::set_local_timezone_timestamps(&hive, false).unwrap();
        assert!(hive.check_raw_utc_rule("No change since 10:09 UTC.").is_ok());
        // An explicit compiled rule still enforces even when the default setting is opted out.
        let r631 = "Never report timestamps, timelines, or ETAs in UTC; always display times in the local timezone of the device the owner is currently accessing from.";
        hive.db.run("insert into rules(text,quote,scope,active,at) values(?,?,?,1,1)", args!(r631, r631, ""));
        assert_eq!(hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": "No change since 10:09 UTC."})).unwrap_err().0, "raw utc timestamp");
        assert!(hive.check_raw_utc_rule("No change since 4:09 AM CST.").is_ok());
        crate::db::settings_catalog::set_local_timezone_timestamps(&hive, true).unwrap();
        assert!(hive.sync_owner_timezone(Some("Europe/London"), Some("0")) && hive.state_ver() > ver1 && hive.check_raw_utc_rule("No change since 10:09 UTC.").is_ok());
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod followup_thread_tests {
    use super::*;

    #[test]
    fn tasks_agent_thread_index_and_multihop_subversion_threads() {
        let hive = Hive::new(crate::db::Db::open(":memory:"), std::env::temp_dir(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let idx = hive.db.get("select name from sqlite_master where type='index' and name='tasks_agent_thread'", &[]);
        assert!(idx.is_some(), "tasks_agent_thread(agent_id, thread_root_id, id) index must exist");
        assert_eq!((uniform_followup_id(&[]), uniform_followup_id(&[10]), uniform_followup_id(&[10, 10]), uniform_followup_id(&[10, 0]), uniform_followup_id(&[10, 20])), (0, 10, 10, 0, 0));

        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','hive','idle',1,1)", &[]);
        let other_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','other','idle',1,1)", &[]);
        let root_id = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,at,updated) values(1,'hive','Calm Rail mockup v3','q','done',?,'checklist','Rendered dark sidebar layout cleanly',1,1)", args!(aid));
        let _other_root = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(2,'other','Other app v3','q','done',?,'checklist',1,1)", args!(other_aid));
        // Only explicit `> Follow up on “<Title>”` / `> Follow up on "<Title>"` matches; prose, blockquotes, and version tags return 0.
        assert_eq!(hive.resolve_followup_task_id(1, aid, "> Follow up on “Calm Rail mockup v3”\n\nPolish spacing"), root_id);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "> Follow up on \"Calm Rail mockup v3\"\n\nPolish spacing"), root_id);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "> Follow up on “Calm Rail mockup...”\n\nPolish"), root_id);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "v3.1 Float unread items\nowner quote"), 0);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "Can we follow up on Calm Rail mockup v3?"), 0);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "> Rendered dark sidebar layout cleanly\n\nMake another page"), 0);

        let hop1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,follows_up_id,thread_root_id,at,updated) values(1,'hive','v3.1 step','q','done',?,'checklist',?,0,2,2)", args!(aid, root_id));
        let hop2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,follows_up_id,thread_root_id,at,updated) values(1,'hive','v3.2 step','q','done',?,'checklist',?,?,3,3)", args!(aid, hop1, hop1));
        assert_eq!(hive.resolve_thread_root_id(0), 0);
        assert_eq!(hive.resolve_thread_root_id(root_id), root_id);
        assert_eq!(hive.resolve_thread_root_id(hop1), hop1, "1-hop follow-up on hop1 must group under hop1, not walk back to root_id");
        assert_eq!(hive.resolve_thread_root_id(hop2), hop2, "1-hop follow-up on hop2 must group strictly under hop2");
    }
}
