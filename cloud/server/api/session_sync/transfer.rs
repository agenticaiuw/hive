//! Two-way session transfer between external harnesses and Hive-native Cloud workers.

use super::transfer_helpers::{
    cascade_subagents_to_hive_cloud, counts, extract_uuid, handoff_summary, new_uuid_v4,
    norm_harness, preserve_session_title, resolve_target, session_meta,
};
use super::workspace::{patch_requests, sync_workspace_to_cloud_vm};
use super::{clear_lease_hard, continuity_prompt};
use crate::{args, db::now, hive::Hive, http::Res};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) fn handle_transfer(hive: &Arc<Hive>, raw_id: &str, b: &Value) -> Res {
    let dir = s(&b["target"]).trim().to_ascii_lowercase();
    let dir = if !dir.is_empty() { dir } else { s(&b["direction"]).trim().to_ascii_lowercase() };
    let res = match dir.as_str() {
        "hive" | "to_hive" => transfer_to_hive(hive, raw_id, b),
        "external" | "to_external" => transfer_to_external(hive, raw_id, b),
        _ => Err("Target must be `hive` or `external`.".into()),
    };
    match res {
        Ok(v) => Res::json(&v),
        Err(e) => Res::err(if e == "Session not found." { 404 } else { 400 }, &e),
    }
}

pub(crate) fn transfer_to_hive(hive: &Arc<Hive>, raw_id: &str, b: &Value) -> Result<Value, String> {
    let ((mut aid, mut tid), ts) = (resolve_target(hive, raw_id, b)?, now());
    let (folder, proj, orig_ext) = session_meta(hive, aid, tid, &s(&b["folder"]));
    let explicit_edit_dev = {
        let raw = s(&b["edit_on_device"]).trim().to_ascii_lowercase();
        if !raw.is_empty() {
            raw
        } else if b["edit_on_device"].as_bool() == Some(true) {
            hive.db.all("select kind from nodes where kind in ('mac','windows') order by seen desc limit 1", &[])
                .first().map(|r| s(&r["kind"])).unwrap_or_default()
        } else {
            String::new()
        }
    };
    let (name, wk, prov, mdl, eff, summary, tc, lc, subagents_moved, rp, edit_dev) = {
        let _lock = hive.assignments.lock().unwrap();
        let cur = (aid > 0).then(|| hive.db.get("select * from agents where id=?", args!(aid))).flatten();
        if let Some(ref a) = cur {
            if s(&a["role"]) != "external" && s(&a["kind"]) != "claude" {
                let eng = hive.resolve_engine(&s(&b["provider"])).or_else(|_| hive.resolve_engine(""));
                let (c_prov, c_wk) = eng.as_ref().map(|e| (Hive::engine_id(e).to_string(), Hive::worker_kind_for(e).to_string())).unwrap_or_else(|_| (hive.engine_name().to_string(), s(&a["kind"])));
                clear_lease_hard(hive, aid);
                hive.db.run("update messages set seen=1 where to_agent=? and kind='inbox' and seen=0", args!(aid));
                hive.db.run("update tasks set mode='direct' where agent_id=? and mode='external'", args!(aid));
                hive.db.run("update tasks set status='idle', needs_is_error=0, needs_kind='', why=null, need=null, progress='', updated=? where agent_id=? and status='needs' and coalesce(needs_is_error,0)=1 and coalesce(why,'') like 'Saved your reply in Hive%'", args!(ts, aid));
                if !proj.is_empty() {
                    hive.db.run("update projects set node='vm', default_nodes='[\"vm\"]', updated=? where lower(slug)=lower(?)", args!(ts, proj.clone()));
                }
                patch_requests(hive, aid, tid, "", &[("execution_target", json!("vm")), ("edit_on_device", json!(explicit_edit_dev.clone()))]);
                let moved = cascade_subagents_to_hive_cloud(hive, aid, tid, (&c_wk, &c_prov, &s(&a["model"]), &s(&a["effort"])), &explicit_edit_dev, ts);
                let ws_sync = if explicit_edit_dev.is_empty() {
                    sync_workspace_to_cloud_vm(hive, aid, tid, &proj, &folder)
                } else {
                    json!({"status": "skipped", "reason": "edit_on_device", "warnings": []})
                };
                let eff_folder = { let vp = s(&ws_sync["vm_path"]); if !vp.is_empty() { vp } else { folder.clone() } };
                let warnings = ws_sync["warnings"].as_array().cloned().unwrap_or_default();
                let (tc, lc) = counts(hive, aid, tid);
                let mut msg = if moved > 0 {
                    format!("Session is already managed by Hive, and {moved} subagent(s) moved to Cloud.")
                } else if s(&ws_sync["status"]) == "synced" {
                    format!("Workspace mirrored to Cloud VM (`{eff_folder}`).")
                } else {
                    "Session is already managed by Hive.".into()
                };
                if let Some(first_w) = warnings.first().and_then(Value::as_str) { msg.push(' '); msg.push_str(first_w); }
                hive.bump();
                return Ok(json!({"ok":true,"already":true,"target":"hive","agent_id":aid,"task_id":tid,"name":s(&a["name"]),"role":s(&a["role"]),"kind":s(&a["kind"]),"folder":eff_folder,"project":proj,"tasks_preserved":tc,"logs_preserved":lc,"subagents_moved":moved,"workspace_sync":ws_sync,"warnings":warnings,"message":msg,"can_transfer_to_hive":false,"can_transfer_to_external":true}));
            }
        }
        if tid <= 0 && aid > 0 { tid = hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by case status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64()).unwrap_or(0); }
        let trow = (tid > 0).then(|| hive.db.get("select * from tasks where id=?", args!(tid))).flatten();
        let eng = hive.resolve_engine(&{ let p = s(&b["provider"]); if !p.trim().is_empty() { p } else { trow.as_ref().map(|t| s(&t["provider"])).unwrap_or_default() } }).or_else(|_| hive.resolve_engine(""))?;
        let (prov, wk) = (Hive::engine_id(&eng).to_string(), Hive::worker_kind_for(&eng).to_string());
        let (res_m, eff) = hive.resolve_worker_selection(&eng, &{ let m = s(&b["model"]); if !m.trim().is_empty() { m } else { cur.as_ref().map(|a| s(&a["model"])).unwrap_or_default() } }, &{ let e = s(&b["effort"]); if !e.trim().is_empty() { e } else { cur.as_ref().map(|a| s(&a["effort"])).unwrap_or_default() } }).or_else(|_| hive.resolve_worker_selection(&eng, "", ""))?;
        let mdl = crate::hive::model_family(&eng, &res_m).to_string();
        let name = if let Some(ref a) = cur { s(&a["name"]) } else {
            let nm = trow.as_ref().map(|t| short(&s(&t["title"]), 60)).filter(|x| !x.is_empty()).unwrap_or_else(|| format!("session-{tid}"));
            aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated,model,effort) values(?,?,'worker',?,'idle',?,?,?,?)", args!(tid, wk.clone(), nm.clone(), ts, ts, mdl.clone(), eff.clone()));
            if tid > 0 { hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid)); } nm
        };
        hive.kill_running(aid);
        clear_lease_hard(hive, aid);
        let epoch = hive.bump_runner_epoch(aid);
        let mut pending = Vec::new();
        for r in hive.db.all("select id, text from messages where to_agent=? and kind='inbox' and seen=0 order by id asc", args!(aid)) { if let Some(mid) = r["id"].as_i64() { hive.db.run("update messages set seen=1 where id=?", args!(mid)); } let t = s(&r["text"]); if !t.trim().is_empty() { pending.push(t); } }
        hive.db.run("update tasks set status='idle', needs_is_error=0, needs_kind='', why=null, need=null, progress='', updated=? where agent_id=? and status='needs' and coalesce(needs_is_error,0)=1 and coalesce(why,'') like 'Saved your reply in Hive%'", args!(ts, aid));
        let from_lbl = name.split_once(':').map(|(p, _)| p).filter(|p| !p.is_empty()).unwrap_or("external harness");
        let summary = handoff_summary(hive, aid, tid, &format!("Transferred from {from_lbl} -> Hive ({prov}) | session={name} | project={proj} | folder={folder}"), &pending);
        let (up, want) = (s(&b["prompt"]).trim().to_string(), b["resume"] == true || !s(&b["prompt"]).trim().is_empty() || !pending.is_empty());
        let ag_st = if want { "working" } else if hive.db.get("select 1 from tasks where agent_id=? and status in ('open','working','idle','needs','queued','waiting_on') limit 1", args!(aid)).is_some() { "idle" } else { "done" };
        preserve_session_title(hive, aid, tid, &proj, ts);
        hive.db.run("update agents set role='worker', kind=?, model=?, effort=?, thread=NULL, tools='', task_id=case when ?>0 then ? else task_id end, status=?, updated=? where id=?", args!(wk.clone(), mdl.clone(), eff.clone(), tid, tid, ag_st, ts, aid));
        let mut nodes = trow.as_ref().map(|t| crate::hive::list(&t["nodes"])).unwrap_or_default(); if !nodes.iter().any(|n| n == "vm") { nodes.insert(0, "vm".into()); }
        let edit_dev = explicit_edit_dev;
        if !edit_dev.is_empty() && !nodes.iter().any(|n| n == &edit_dev) { nodes.push(edit_dev.clone()); }
        if !folder.is_empty() && hive.repo.as_deref().is_some_and(|r| crate::db::folder_matches(&folder, &r.to_string_lossy())) && !nodes.iter().any(|n| n == "hive") { nodes.push("hive".into()); }
        let nj = json!(nodes).to_string();
        if tid > 0 {
            hive.db.run("update tasks set mode=case when coalesce(mode,'') in ('','external','worker') then 'direct' else mode end, provider=?, model=case when trim(coalesce(model,''))='' or status!='done' then ? else model end, effort=case when trim(coalesce(effort,''))='' or status!='done' then ? else effort end, nodes=? where id=?", args!(prov.clone(), mdl.clone(), eff.clone(), nj.clone(), tid));
            hive.db.run("update tasks set mode='checklist', provider=case when status!='done' then ? else provider end, nodes=? where agent_id=? and id!=? and coalesce(mode,'')='external'", args!(prov.clone(), nj, aid, tid));
            if want { hive.db.run("update tasks set status='working', needs_kind='', why=null, need=null, progress='Transferred to Hive — resuming…', updated=? where id=? and status!='dropped' and not (status='done' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='')", args!(ts, tid)); } else { hive.db.run("update tasks set status='idle', updated=? where agent_id=? and status='working' and not (coalesce(mode,'worker') in ('checklist','external') and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='')", args!(ts, aid)); }
        }
        hive.db.run("update tasks set mode='direct' where agent_id=? and mode='external'", args!(aid));
        let orig = if !orig_ext.is_empty() { orig_ext } else if name.contains(':') { name.clone() } else { String::new() };
        let mut patch = vec![("folder", json!(folder.clone())), ("project", json!(proj.clone())), ("execution_target", json!("vm")), ("edit_on_device", json!(edit_dev.clone())), ("transferred_to", json!("hive")), ("transferred_at", json!(ts))];
        if !orig.is_empty() { patch.push(("original_external_agent", json!(orig))); }
        patch_requests(hive, aid, tid, "", &patch);
        if !proj.is_empty() {
            hive.db.run("update projects set node='vm', default_nodes='[\"vm\"]', updated=? where lower(slug)=lower(?)", args!(ts, proj.clone()));
        }
        let subagents_moved = cascade_subagents_to_hive_cloud(hive, aid, tid, (&wk, &prov, &mdl, &eff), &edit_dev, ts);
        if tid > 0 { hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'handoff',1,?,1)", args!(ts, aid, tid, &summary)); }
        let sub_note = if subagents_moved > 0 { format!(" {subagents_moved} subagent(s) also moved to Cloud.") } else { String::new() };
        hive.log(aid, tid, 0, "hive", &format!("Transferred session from {from_lbl} into Hive-native worker ({prov} · {mdl}); external runners fenced (epoch {epoch}). All tasks, logs, and history preserved.{sub_note}"));
        hive.log(aid, tid, 0, "handoff", &summary);
        let (tc, lc) = counts(hive, aid, tid);
        let rp = if !up.is_empty() { Some(up) } else if !pending.is_empty() { Some(format!("Continue this transferred session and address pending owner message(s):\n{}", pending.join("\n"))) } else if b["resume"] == true { Some("Session transferred cleanly into Hive. Review the handoff context and continue open tasks.".into()) } else { None };
        (name, wk, prov, mdl, eff, summary, tc, lc, subagents_moved, rp, edit_dev)
    };
    let ws_sync = if edit_dev.is_empty() {
        sync_workspace_to_cloud_vm(hive, aid, tid, &proj, &folder)
    } else {
        json!({"status": "skipped", "reason": "edit_on_device", "warnings": []})
    };
    let eff_folder = { let vp = s(&ws_sync["vm_path"]); if !vp.is_empty() { vp } else { folder.clone() } };
    let warnings = ws_sync["warnings"].as_array().cloned().unwrap_or_default();
    let resumed = if let Some(prompt) = rp { hive.trigger_worker_turn(aid, prompt); true } else { false };
    hive.bump();
    let sync_note = if s(&ws_sync["status"]) == "synced" { format!(" Workspace synced to `{eff_folder}`.") } else { String::new() };
    let mut msg = if subagents_moved > 0 {
        format!("Transferred session into Hive ({prov}) — {tc} task(s) & history preserved, and {subagents_moved} subagent(s) moved to Cloud.{sync_note}")
    } else {
        format!("Transferred session into Hive ({prov}) — {tc} task(s) & history preserved.{sync_note}")
    };
    if let Some(first_w) = warnings.first().and_then(Value::as_str) { msg.push(' '); msg.push_str(first_w); }
    Ok(json!({"ok":true,"already":false,"target":"hive","agent_id":aid,"task_id":tid,"name":name,"role":"worker","kind":wk,"provider":prov,"model":mdl,"effort":eff,"folder":eff_folder,"project":proj,"tasks_preserved":tc,"logs_preserved":lc,"subagents_moved":subagents_moved,"workspace_sync":ws_sync,"warnings":warnings,"handoff_summary":summary,"resumed":resumed,"message":msg,"can_transfer_to_hive":false,"can_transfer_to_external":true}))
}

fn transfer_to_external(hive: &Arc<Hive>, raw_id: &str, b: &Value) -> Result<Value, String> {
    let ((mut aid, mut tid), ts) = (resolve_target(hive, raw_id, b)?, now());
    let (folder, proj, orig_ext) = session_meta(hive, aid, tid, &s(&b["folder"]));
    let (cur, trow) = ((aid > 0).then(|| hive.db.get("select * from agents where id=?", args!(aid))).flatten(), (tid > 0).then(|| hive.db.get("select * from tasks where id=?", args!(tid))).flatten());
    let raw_h = s(&b["harness"]);
    let harness = if !raw_h.trim().is_empty() { norm_harness(&raw_h).ok_or_else(|| format!("Unsupported harness '{}'. Use `antigravity`, `claude`, or `codex`.", raw_h.trim()))? } else { cur.as_ref().and_then(|a| s(&a["name"]).split_once(':').and_then(|(p, _)| norm_harness(p))).or_else(|| trow.as_ref().and_then(|t| norm_harness(&s(&t["provider"])))).unwrap_or("antigravity") };
    let (sid, ext_name, summary, tc, lc) = {
        let _lock = hive.assignments.lock().unwrap();
        if aid > 0 { hive.kill_running(aid); hive.bump_runner_epoch(aid); clear_lease_hard(hive, aid); }
        let sid = extract_uuid(&cur.as_ref().map(|a| s(&a["name"])).unwrap_or_default(), &orig_ext).unwrap_or_else(new_uuid_v4);
        let ext_name = format!("{harness}:{sid}");
        if aid <= 0 { aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'claude','external',?,'idle',?,?)", args!(tid, ext_name.clone(), ts, ts)); if tid > 0 { hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid)); } }
        else { if tid <= 0 { tid = hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64()).unwrap_or(0); } preserve_session_title(hive, aid, tid, &proj, ts); hive.db.run("update agents set role='external', kind='claude', name=?, thread=NULL, status='idle', task_id=case when ?>0 then ? else task_id end, updated=? where id=?", args!(ext_name.clone(), tid, tid, ts, aid)); }
        hive.db.run("update tasks set mode=case when coalesce(mode,'worker') in ('worker','direct','') then 'external' else mode end, provider=case when status!='done' then ? else provider end, status=case when status='working' then 'idle' else status end, updated=case when status='working' then ? else updated end where agent_id=?", args!(harness, ts, aid));
        patch_requests(hive, aid, tid, &ext_name, &[("folder", json!(folder.clone())), ("project", json!(proj.clone())), ("execution_target", json!("mac")), ("transferred_to", json!("external")), ("transferred_harness", json!(harness)), ("transferred_at", json!(ts)), ("original_external_agent", json!(ext_name.clone()))]);
        if !proj.is_empty() { hive.db.run("update projects set node='mac', default_nodes='[\"mac\"]', updated=? where lower(slug)=lower(?)", args!(ts, proj.clone())); }
        let summary = handoff_summary(hive, aid, tid, &format!("Transferred from Hive worker -> {harness} | session={ext_name} | project={proj} | folder={folder}"), &[]);
        hive.log(aid, tid, 0, "hive", &format!("Transferred session from Hive worker to external harness ({harness}, session {sid}). All tasks, logs, and history stay in sync."));
        let (tc, lc) = counts(hive, aid, tid);
        (sid, ext_name, summary, tc, lc)
    };
    if aid > 0 { hive.release_all(aid); }
    let resume_prompt = format!("{}\n{summary}", continuity_prompt(hive, aid, &sid, &folder, &[]));
    let cli_bin = match harness { "antigravity" => "agy", "claude" => "claude", "codex" => "codex", other => other };
    let cli_command = format!("{}HIVE_SESSION_OVERRIDE={} {cli_bin}", if folder.is_empty() { String::new() } else { format!("cd {} && ", Hive::shell_quote(&folder)) }, Hive::shell_quote(&ext_name));
    hive.bump();
    Ok(json!({"ok":true,"target":"external","harness":harness,"agent_id":aid,"task_id":tid,"session":sid,"name":ext_name,"role":"external","folder":folder,"project":proj,"tasks_preserved":tc,"logs_preserved":lc,"handoff_summary":summary,"resume_prompt":resume_prompt,"cli_command":cli_command,"wait_inbox_command":format!("hive wait-inbox {sid} --timeout 1200"),"message":format!("Transferred session to {harness} — resume command ready."),"can_transfer_to_hive":true,"can_transfer_to_external":false}))
}
