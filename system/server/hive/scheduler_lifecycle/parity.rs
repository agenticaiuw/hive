use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::collections::HashSet;

impl Hive {
    pub(crate) fn is_pure_lead_agent(&self, aid: i64) -> bool {
        aid > 0 && self.db.get("select coalesce(role,'') as role, coalesce(kind,'') as kind from agents where id=?", args!(aid)).is_some_and(|a| {
            let r = s(&a["role"]);
            r.eq_ignore_ascii_case("lead") || r.eq_ignore_ascii_case("project_lead")
                || (!matches!(r.as_str(), "external" | "subagent") && s(&a["kind"]) != "claude" && self.db.get("select 1 from projects where lead_agent_id=? limit 1", args!(aid)).is_some())
        })
    }

    pub(crate) fn checklist_working_cap(&self, aid: i64) -> usize {
        if aid <= 0 { return 0; }
        let subs = self.active_subagents_for_agent(aid).max(0) as usize;
        if subs > 0 { subs } else if self.is_pure_lead_agent(aid) { 0 } else { usize::from(self.is_agent_running(aid) || self.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working")) }
    }

    pub(crate) fn live_subagent_for_target_task(&self, target_tid: i64, exclude_sub_tid: i64, match_parent: bool) -> Option<Value> {
        if target_tid <= 0 { return None; }
        self.db.all("select t.id, t.title, t.status, coalesce(t.agent_id,0) as agent_id, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(r.context,'') as ctx from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.id!=?1 and t.id!=?2 and t.status in ('open','working') and coalesce(t.mode,'worker')!='checklist' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working') and (cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1 or instr(coalesce(r.context,''), '\"target_tasks\"')>0 or (?3=1 and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1)) order by case t.status when 'working' then 0 else 1 end, t.id desc", args!(target_tid, exclude_sub_tid, i64::from(match_parent)))
            .into_iter().find(|row| (s(&row["status"]) != "open" || self.unresolved_deps(&self.task_deps(row)).is_empty()) && {
                let ctx: Value = serde_json::from_str(&s(&row["ctx"])).unwrap_or(Value::Null);
                let bt = ctx["backing_task_id"].as_i64().unwrap_or(0);
                let tts = Self::parse_depends_on(&ctx["target_tasks"]);
                let primary = if bt > 0 { Some(bt) } else { tts.first().copied() };
                match primary {
                    Some(p) => p == target_tid,
                    None => match_parent && ctx["parent_task_id"].as_i64() == Some(target_tid),
                }
            })
    }

    pub(crate) fn has_other_active_checklist_subagent(&self, task_id: i64, exclude_sub_tid: i64, ts: i64) -> bool {
        task_id > 0 && (self.has_active_task_subagent(task_id, ts) || self.live_subagent_for_target_task(task_id, exclude_sub_tid, true).is_some())
    }

    pub(crate) fn has_active_checklist_subagent(&self, task_id: i64, ts: i64) -> bool { self.has_other_active_checklist_subagent(task_id, 0, ts) }

    pub(crate) fn has_active_or_pending_subagent_for_target(&self, task_id: i64) -> bool {
        if task_id <= 0 { return false; }
        if self.live_subagent_for_target_task(task_id, 0, true).is_some() { return true; }
        let needle = task_id.to_string();
        self.db.all(
            "select t.id, coalesce(r.context,'') as ctx from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and (cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1 or cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1 or instr(coalesce(json_extract(r.context,'$.target_tasks'),''),?2)>0)",
            args!(task_id, needle),
        ).into_iter().any(|r| {
            let ctx: Value = serde_json::from_str(&s(&r["ctx"])).unwrap_or(Value::Null);
            ctx["backing_task_id"].as_i64() == Some(task_id) || ctx["parent_task_id"].as_i64() == Some(task_id) || Self::parse_depends_on(&ctx["target_tasks"]).contains(&task_id)
        })
    }

    pub(crate) fn activate_assigned_target_tasks(&self, subagent_tid: i64, ts: i64) {
        if let Some(ttid) = self.assigned_target_tasks(subagent_tid).into_iter().next() {
            self.db.run("update tasks set status='working', started_at=case when coalesce(started_at,0)=0 then ?1 else started_at end, phase_changed_at=case when status!='working' then ?1 else phase_changed_at end, updated=?1 where id=?2 and status in ('open','queued','idle','waiting_on')", args!(ts, ttid));
        }
    }

    pub(crate) fn demote_assigned_target_tasks(&self, subagent_tid: i64, ts: i64) -> Vec<i64> {
        let mut out = Vec::new();
        for ttid in self.raw_assigned_target_tasks(subagent_tid) {
            let Some(tr) = self.db.get("select status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(ttid)) else { continue };
            let tst = s(&tr["status"]);
            if matches!(tst.as_str(), "done" | "dropped") { continue; }
            let deps_clear = self.unresolved_deps(&self.task_deps(&tr)).is_empty();
            if !self.has_other_active_checklist_subagent(ttid, subagent_tid, ts) {
                if tst == "working" { self.db.run("update tasks set status=?, updated=? where id=? and status='working'", args!(if deps_clear { "open" } else { "waiting_on" }, ts, ttid)); }
                else if tst == "waiting_on" && deps_clear { self.db.run("update tasks set status='open', progress=case when lower(coalesce(progress,'')) like 'waiting%' then '' else progress end, updated=? where id=? and status='waiting_on'", args!(ts, ttid)); }
            }
            out.push(ttid);
        }
        out
    }

    pub(crate) fn has_registered_followup(&self, _agent: i64, tid: i64, outcome: &str) -> bool {
        if self.db.get("select 1 from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status!='dropped' and (t.follows_up_id=?1 or t.depends_on=?1 or instr(coalesce(t.depends_on_json,''),?2)>0 or cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1) limit 1", args!(tid, tid.to_string())).is_some() { return true; }
        let mut scan = outcome;
        while let Some(pos) = scan.find("hive://task/") {
            let after = &scan[pos + 12..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.parse::<i64>().is_ok_and(|cid| cid > 0 && cid != tid && self.db.get("select 1 from tasks where id=? and status!='dropped' limit 1", args!(cid)).is_some()) { return true; }
            scan = &after[digits.len()..];
        }
        let (b, mut i) = (outcome.as_bytes(), 0);
        while i < b.len() {
            if b[i] == b'#' {
                let mut j = i + 1; while j < b.len() && b[j].is_ascii_digit() { j += 1; }
                if (i == 0 || !b[i - 1].is_ascii_alphanumeric()) && (j == b.len() || !b[j].is_ascii_alphanumeric()) && j > i + 1 && outcome[i + 1..j].parse::<i64>().is_ok_and(|cid| cid > 0 && cid != tid && self.db.get("select 1 from tasks where id=? and status!='dropped' limit 1", args!(cid)).is_some()) { return true; }
                i = j;
            } else { i += 1; }
        }
        false
    }

    pub(crate) fn active_subagent_owner_key(&self, task_id: i64, ts: i64) -> Option<String> {
        if task_id <= 0 { return None; }
        if let Some(sub) = self.live_subagent_for_target_task(task_id, 0, true) {
            return Some(format!("task:{}", sub["id"].as_i64().unwrap_or(0)));
        }
        for r in self.db.all("select at, text from log where task_id=? and who='subagent' order by id desc limit 32", args!(task_id)) {
            let at = r["at"].as_i64().unwrap_or(0);
            if at <= 0 || ts.saturating_sub(at) >= 120_000 { continue; }
            let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            let st = s(&v["status"]).to_ascii_lowercase();
            if !st.is_empty() && !matches!(st.as_str(), "working" | "running" | "in_progress") { continue; }
            let key = s(&v["id"]);
            if !key.is_empty() { return Some(format!("inner:{key}")); }
        }
        None
    }

    pub(crate) fn active_subagent_summary_for_session(&self, aid: i64, ts: i64, extra_ids: &[String]) -> (usize, HashSet<i64>) {
        if aid <= 0 { return (0, HashSet::new()); }
        let db_ids: HashSet<i64> = self.db.all("select t.id from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working') and (coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in (select id from tasks where agent_id=?1) or (coalesce((select name from agents where id=?1),'')!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=(select name from agents where id=?1)))", args!(aid)).into_iter().filter_map(|r| r["id"].as_i64()).filter(|&n| n > 0).collect();
        let live = self.is_agent_running(aid) || self.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working");
        let mut subs: Vec<(Vec<String>, String, String, i64)> = Vec::new();
        for r in self.db.all("select at, text from log where who='subagent' and (agent_id=?1 or task_id in (select id from tasks where agent_id=?1)) order by id desc limit 256", args!(aid)).into_iter().rev() {
            let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            let (id, cid, at, np) = (s(&v["id"]), s(&v["call_id"]), r["at"].as_i64().unwrap_or(0), s(&v["prompt"]).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(64).collect::<String>());
            let st = { let raw = s(&v["status"]); if raw.is_empty() { "working".into() } else { raw.to_ascii_lowercase() } };
            if let Some((ks, p, cur_st, cur_at)) = subs.iter_mut().find(|(ks, p, _, _)| (!id.is_empty() && ks.contains(&id)) || (!cid.is_empty() && ks.contains(&cid)) || (np.len() >= 16 && *p == np)) {
                for k in [id, cid] { if !k.is_empty() && !ks.contains(&k) { ks.push(k); } }
                if np.len() > p.len() { *p = np; } *cur_st = st; *cur_at = (*cur_at).max(at);
            } else { subs.push(([id, cid].into_iter().filter(|k| !k.is_empty()).collect(), np, st, at)); }
        }
        let mut inner: HashSet<String> = HashSet::new();
        for (ks, _, st, at) in subs {
            if !matches!(st.as_str(), "working" | "running" | "in_progress") || at <= 0 || ts.saturating_sub(at) >= 120_000 { continue; }
            if let Some(c) = ks.iter().find_map(|k| k.strip_prefix("task-").or_else(|| k.strip_prefix("task:")).and_then(|n| n.parse::<i64>().ok())) {
                if !db_ids.contains(&c) && self.db.get("select 1 from tasks t left join agents a on a.id=t.agent_id where t.id=? and t.status='working' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working')", args!(c)).is_some() { inner.insert(format!("task-{c}")); }
            } else if live { if let Some(k) = ks.into_iter().next() { inner.insert(k); } }
        }
        for tid in extra_ids {
            if tid.strip_prefix("task-").or_else(|| tid.strip_prefix("task:")).and_then(|n| n.parse::<i64>().ok()).is_some_and(|c| db_ids.contains(&c)) { continue; }
            inner.insert(tid.clone());
        }
        (db_ids.len() + inner.len(), db_ids)
    }

    pub(crate) fn session_parity_cap(&self, aid: i64, is_ext: bool, aw: bool, extra_ids: &[String]) -> (usize, bool, bool) {
        let (active_subs, db_ids) = self.active_subagent_summary_for_session(aid, now(), extra_ids);
        let (pure_lead, no_db) = (self.is_pure_lead_agent(aid), db_ids.is_empty());
        let allow_non_sub = !is_ext && !pure_lead && no_db;
        let cap = if allow_non_sub && active_subs > 0 { usize::from(aw) + active_subs } else if active_subs > 0 { active_subs } else if pure_lead { 0 } else if aw { 1 } else { 0 };
        (cap, allow_non_sub, no_db)
    }

    pub(crate) fn reconcile_subagent_task_parity(&self) -> bool {
        let ts = now();
        let promoted = self.promote_active_subagent_checklists(ts);
        let rows = self.db.all("select t.id, t.agent_id, coalesce(t.mode,'worker') as mode, coalesce(a.kind,'') as a_kind, coalesce(a.role,'') as a_role, coalesce(a.status,'') as a_status, coalesce(a.task_id,0) as a_task_id, coalesce(t.at,0) as at, coalesce(t.started_at,0) as started_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.phase_changed_at,0) as phase_changed_at, coalesce(t.updated,0) as updated, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce((select max(at) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge')), 0) as last_log_at, coalesce((select count(*) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge')), 0) as work_logs from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status='working' and coalesce(t.mode,'worker') in ('checklist','external') and coalesce(t.assignee,'agent')!='owner' and coalesce(t.agent_id,0)>0 and not (coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='') and coalesce(a.role,'')!='subagent' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=0", &[]);
        if rows.is_empty() { return promoted; }
        let mut by_agent: std::collections::HashMap<i64, Vec<(bool, Option<String>, i64, i64, Value)>> = std::collections::HashMap::new();
        for r in rows {
            let (tid, aid, la) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), r["last_log_at"].as_i64().unwrap_or(0));
            let ok = self.active_subagent_owner_key(tid, ts);
            by_agent.entry(aid).or_default().push((ok.is_some(), ok, la, la.max(r["updated"].as_i64().unwrap_or(0)).max(r["started_at"].as_i64().unwrap_or(0)), r));
        }
        let mut demoted = false;
        for (aid, mut items) in by_agent {
            let has_any_ck = items.iter().any(|(_, _, _, _, r)| s(&r["mode"]) == "checklist") || self.db.get("select 1 from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and status!='dropped' limit 1", args!(aid)).is_some();
            let (is_ext, a_tid, aw) = (items.first().is_some_and(|(_, _, _, _, r)| s(&r["a_role"]) == "external" || s(&r["a_kind"]) == "claude" || s(&r["mode"]) == "external"), items.first().and_then(|(_, _, _, _, r)| r["a_task_id"].as_i64()).unwrap_or(0), self.is_agent_running(aid) || items.first().is_some_and(|(_, _, _, _, r)| s(&r["a_status"]) == "working"));
            let (cap, allow_non_sub, no_db) = self.session_parity_cap(aid, is_ext, aw, &[]);
            if aw && a_tid > 0 && (has_any_ck || no_db) { items.retain(|(_, _, _, _, r)| !(r["id"].as_i64() == Some(a_tid) && s(&r["mode"]) == "external")); }
            items.sort_by_key(|(b, _, la, act, r)| std::cmp::Reverse((*b, *la, *act, r["id"].as_i64().unwrap_or(0))));
            let (mut kept, mut non_sub_kept, mut seen) = (0usize, 0usize, HashSet::<String>::new());
            for (_, ok, _, _, r) in items {
                let tid = r["id"].as_i64().unwrap_or(0);
                if ok.as_ref().is_some_and(|k| !seen.insert(k.clone())) || (ok.is_none() && allow_non_sub && non_sub_kept >= 1) || kept >= cap {
                    let row_deps = self.task_deps(&r);
                    if self.unresolved_deps(&row_deps).is_empty() { self.demote_working_row_to_open(&r, ts); } else { self.db.run("update tasks set status='waiting_on', updated=? where id=? and status='working'", args!(ts, tid)); }
                    demoted = true;
                } else { kept += 1; if ok.is_none() { non_sub_kept += 1; } }
            }
        }
        promoted || demoted
    }
}
