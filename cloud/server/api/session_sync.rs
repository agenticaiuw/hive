//! Single-coordinator lease state machine (seamless continuation safe), `/api/inbox`, and two-way session transfer.

use crate::{args, db::now, hive::{CoordinatorMeta, Hive}, http::{Req, Res}, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

mod transfer;
mod transfer_helpers;
mod workspace;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_transfer;

pub(crate) use crate::hive::session_leases::{clear_lease_hard, continuity_prompt, LEASE_TTL_MS};
pub(crate) use transfer::{handle_transfer, transfer_to_hive};
pub(crate) use workspace::sync_workspace_to_cloud_vm;

pub(crate) fn annotate_task(row: &mut Value) {
    let ext = crate::api::is_external_session_row(row["agent_id"].as_i64().unwrap_or(0), &s(&row["agent_role"]), &s(&row["mode"]));
    row["can_transfer_to_hive"] = json!(ext);
    row["can_transfer_to_external"] = json!(!ext);
}

pub(crate) fn annotate_sessions(rows: &mut [Value]) {
    for r in rows { annotate_task(r); }
}

pub(crate) fn claim_inbox_lease(hive: &Hive, aid: i64, req: &Req, peek: bool) -> Result<String, String> {
    let (rt, primary, rk, prov, cont) = (req.q("runtime").trim(), req.q("primary") == "1", req.q("kind").trim().to_ascii_lowercase(), req.q("provider").trim(), req.q("continuation") == "1");
    if aid <= 0 || rt.is_empty() { return Ok(String::new()); }
    if hive.is_hive_managed_worker(aid) || hive.is_worker_running(aid) { return Err("hive:worker".into()); }
    let (session_bare, saved_thr) = hive.db.get("select coalesce(name,'') as name, coalesce(thread,'') as thread from agents where id=?", args!(aid)).map(|r| {
        let nm = s(&r["name"]); (nm.split_once(':').map(|(_, b)| b.trim().to_string()).unwrap_or_else(|| nm.trim().to_string()), s(&r["thread"]).trim().to_string())
    }).unwrap_or_default();
    let is_watcher = peek && rk.is_empty() && prov.is_empty() && !session_bare.is_empty() && rt == session_bare;
    let is_cont = cont || (!saved_thr.is_empty() && rt == saved_thr && !session_bare.is_empty() && rt != session_bare);
    let eff_kind = if !rk.is_empty() { rk.clone() } else if is_watcher { "watcher".into() } else if primary { "desktop".into() } else { "cli".into() };
    let (ts, mut persist_thr) = (now(), Option::<String>::None);
    let res = {
        let (mut leases, mut metas) = (hive.coordinator_leases.lock().unwrap(), hive.coordinator_meta.lock().unwrap());
        if leases.len() > 256 { leases.retain(|k, (_, _, seen)| { let ok = ts.saturating_sub(*seen) <= LEASE_TTL_MS; if !ok { metas.remove(k); } ok }); }
        let active = leases.get(&aid).filter(|(_, _, seen)| ts.saturating_sub(*seen) <= LEASE_TTL_MS).cloned();
        let take = |leases: &mut std::collections::HashMap<i64, (String, bool, i64)>, metas: &mut std::collections::HashMap<i64, CoordinatorMeta>, persist: &mut Option<String>, p: bool, wo: bool, keep_alias: bool| {
            leases.insert(aid, (rt.to_string(), p, ts));
            let mut aliases = HashSet::new();
            if (keep_alias || is_cont) && !session_bare.is_empty() { aliases.insert(session_bare.clone()); }
            metas.insert(aid, CoordinatorMeta { kind: eff_kind.clone(), watcher_only: wo, aliases });
            if p && is_cont && !session_bare.is_empty() && rt != session_bare && saved_thr != rt { *persist = Some(rt.to_string()); }
            Ok(rt.to_string())
        };
        if let Some((holder, hp, _)) = active {
            let (alias_hit, watcher_only) = metas.get(&aid).map(|m| (m.aliases.contains(rt), m.watcher_only)).unwrap_or((false, false));
            if holder == rt || alias_hit {
                leases.insert(aid, (holder.clone(), if !is_watcher && primary { true } else { hp }, ts));
                let meta = metas.entry(aid).or_default();
                if !is_watcher {
                    meta.watcher_only = false;
                    if !rk.is_empty() { meta.kind = rk; }
                    if is_cont && !session_bare.is_empty() { meta.aliases.insert(session_bare.clone()); }
                }
                Ok(holder)
            } else if is_watcher {
                leases.insert(aid, (holder.clone(), hp, ts));
                metas.entry(aid).or_default().aliases.insert(rt.to_string());
                Ok(holder)
            } else if (watcher_only && holder == session_bare && (primary || is_cont)) || (primary && (rk.is_empty() || rk == "desktop") && is_cont && holder == session_bare) {
                take(&mut leases, &mut metas, &mut persist_thr, primary, false, true)
            } else if hp || !primary { Err(holder) } else { take(&mut leases, &mut metas, &mut persist_thr, true, false, false) }
        } else { take(&mut leases, &mut metas, &mut persist_thr, primary, is_watcher, false) }
    };
    if let Some(thr) = persist_thr { hive.db.run("update agents set thread=?, updated=? where id=?", args!(thr, ts, aid)); }
    if let Err(holder) = res {
        if !primary {
            let requeue = { let mut wm = hive.last_cli_wake_msgs.lock().unwrap(); match wm.get(&aid) { Some((at, _)) if ts.saturating_sub(*at) <= 60_000 => wm.remove(&aid).map(|(_, ids)| ids), _ => None } };
            if let Some(ids) = requeue { for mid in ids { hive.db.run("update messages set seen=0 where id=? and seen=1", args!(mid)); } hive.bump(); hive.queue_mac_inbox_dirty_for_agent(aid); }
        }
        return Err(holder);
    }
    res
}

pub(crate) fn handle_inbox(hive: &Arc<Hive>, req: &Req) -> Res {
    let tid = req.q("task").parse::<i64>().unwrap_or(0);
    let aid = if tid > 0 { hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0) } else { ops::resolve_session_agent(hive, req.q("session")).map(|(a, _)| a).unwrap_or(0) };
    let (runtime, peek) = (req.q("runtime").trim(), req.q("peek") == "1" || req.q("consume") == "0");
    let inbox_tasks = || hive.db.all("select id,title,status,coalesce(assignee,'agent') as assignee from tasks where agent_id=? and status in ('open','working','idle','needs','waiting_on')", args!(aid));
    let fenced_res = |err: String| Res::json(&json!({"messages":[],"tasks":[],"coordinator_conflict":true,"active_coordinator":"hive:worker","ownership_transferred":true,"error":err}));
    if aid > 0 {
        if let Err(err) = hive.fence_external_agent(aid) {
            return fenced_res(err);
        }
    }
    let active_coord = if aid > 0 && !runtime.is_empty() { match claim_inbox_lease(hive, aid, req, peek) { Ok(h) => Some(h), Err(h) => return Res::json(&json!({"messages":[],"tasks":if h == "hive:worker" { vec![] } else { inbox_tasks() },"coordinator_conflict":true,"active_coordinator":h,"ownership_transferred":h == "hive:worker"})) } } else { None };
    let wait_secs = req.q("wait").parse::<u64>().unwrap_or(0).min(30);
    if aid > 0 { let (p, m, e) = (req.q("provider").trim(), req.q("model").trim(), req.q("effort").trim()); if !p.is_empty() || !m.is_empty() || !e.is_empty() { hive.sync_external_agent_meta(aid, p, m, e); } }
    enum PollWake { Rows(Vec<Value>), Fenced(String) }
    let fetch_unread = || {
        if let Err(err) = hive.fence_external_agent(aid) { return Some(PollWake::Fenced(err)); }
        let r = hive.db.all("select id,to_agent as agent_id,to_task as task_id,text,at,seen from messages where to_agent=? and kind='inbox' and seen=0 order by id", args!(aid));
        (!r.is_empty()).then_some(PollWake::Rows(r))
    };
    let rows = if aid > 0 && wait_secs > 0 {
        match hive.wait_until(wait_secs * 1000, fetch_unread) {
            Some(PollWake::Fenced(err)) => return fenced_res(err),
            Some(PollWake::Rows(r)) => r,
            None => {
                if let Err(err) = hive.fence_external_agent(aid) { return fenced_res(err); }
                Vec::new()
            }
        }
    } else if aid > 0 {
        match fetch_unread() {
            Some(PollWake::Fenced(err)) => return fenced_res(err),
            Some(PollWake::Rows(r)) => r,
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    if aid > 0 && wait_secs == 0 && !peek { if req.q("idle") == "1" && rows.is_empty() { hive.external_idle(aid); } else { hive.external_check_in(aid); } }
    if !peek && !rows.is_empty() { for r in &rows { if let Some(mid) = r["id"].as_i64() { hive.db.run("update messages set seen=1 where id=?", args!(mid)); } } hive.bump(); }
    let mut body = json!({"messages":rows,"tasks":inbox_tasks()});
    if let Some(holder) = active_coord { body["active_coordinator"] = json!(holder); }
    Res::json(&body)
}
