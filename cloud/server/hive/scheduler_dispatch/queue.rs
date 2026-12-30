use super::{followup::uniform_followup_id, DispatchOpts, DispatchOutcome};
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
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

    pub(in crate::hive) fn drain_queued_messages(self: &Arc<Self>, agent: i64, task_id: i64) -> bool {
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
}
