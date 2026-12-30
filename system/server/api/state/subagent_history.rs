use super::cache::{NEED_CAP, WHY_CAP};
use super::subagents::{
    agy_brain_dirs, agy_subagents_in, agy_transcript_file, claude_subagents_in, codex_subagents_in,
    is_generic_sub_summary, is_temp_sub_id, norm_sub_prompt, should_replace_prompt,
    task_session_kind_thread, transcript_subagents_for,
};
use crate::api::{s, task_device_label};
use crate::{args, db::now, hive::{quotas::codex_homes, Hive}, http::Res, ops};
use serde_json::{json, Value};

fn subagent_status_rank(v: &Value) -> u8 {
    let (st, nk) = (s(&v["status"]).trim().to_ascii_lowercase(), s(&v["needs_kind"]).trim().to_ascii_lowercase());
    if st == "needs" && (nk == "owner" || v["human_required"] == true) { return 0; }
    match st.as_str() {
        "working" | "running" | "active" | "in_progress" | "inprogress" => 1,
        "needs" | "waiting_on" | "open" | "queued" => 2,
        _ => 3,
    }
}

pub(super) fn sort_subagents(list: &mut [Value]) {
    list.sort_by(|a, b| subagent_status_rank(a).cmp(&subagent_status_rank(b)).then_with(|| b["updated"].as_i64().unwrap_or(0).cmp(&a["updated"].as_i64().unwrap_or(0))).then_with(|| s(&a["id"]).cmp(&s(&b["id"]))));
}

pub(super) fn upsert_subagent(list: &mut Vec<Value>, idx: &mut std::collections::HashMap<String, usize>, e: Value, call_id: &str, protect_child: bool) {
    let k = s(&e["id"]); if k.is_empty() { return; }
    let (ep, e_tid, e_aid) = (norm_sub_prompt(&s(&e["prompt"])), e["task_id"].as_i64().unwrap_or(0), e["agent_id"].as_i64().unwrap_or(0));
    let hit = idx.get(&k).copied().or_else(|| (!call_id.is_empty()).then(|| idx.get(call_id).copied()).flatten())
        .or_else(|| (e_tid > 0).then(|| list.iter().position(|x| x["task_id"].as_i64() == Some(e_tid))).flatten())
        .or_else(|| (!protect_child && e_aid > 0).then(|| list.iter().position(|x| x["agent_id"].as_i64() == Some(e_aid))).flatten())
        .or_else(|| (ep.len() >= 16).then(|| list.iter().position(|x| (!protect_child || x["kind"] == "inner") && (is_temp_sub_id(&s(&x["id"])) || is_temp_sub_id(&k)) && norm_sub_prompt(&s(&x["prompt"])) == ep)).flatten());
    if let Some(i) = hit {
        if protect_child && list[i]["kind"] == "child_task" && e["kind"] != "child_task" {
            for f in ["model", "effort"] { if s(&list[i][f]).is_empty() && !s(&e[f]).is_empty() { list[i][f] = e[f].clone(); } }
            return;
        }
        if !is_temp_sub_id(&k) && is_temp_sub_id(&s(&list[i]["id"])) { list[i]["id"] = json!(k.clone()); }
        idx.insert(k, i); if !call_id.is_empty() { idx.insert(call_id.into(), i); }
        let (nn, cn, generic_n) = (s(&e["name"]), s(&list[i]["name"]), |n: &str| n.is_empty() || n == "Subagent" || n.starts_with("Subagent "));
        if !generic_n(&nn) && generic_n(&cn) { list[i]["name"] = json!(nn.clone()); if list[i].get("title").is_some() { list[i]["title"] = json!(nn); } }
        let (ns_st, cur_st, new_up, cur_up) = (s(&e["status"]), s(&list[i]["status"]), e["updated"].as_i64().unwrap_or(0), list[i]["updated"].as_i64().unwrap_or(0));
        if !ns_st.is_empty() && (ns_st != "working" || !matches!(cur_st.as_str(), "done" | "error") || new_up > cur_up + 2_000) { list[i]["status"] = json!(ns_st.clone()); if protect_child && list[i]["kind"] == "inner" { list[i]["needs_is_error"] = json!(ns_st == "error"); } }
        for f in ["model", "effort", "needs_kind", "why", "need", "project", "device"] { if !s(&e[f]).is_empty() && (s(&list[i][f]).is_empty() || matches!(f, "model" | "effort" | "needs_kind" | "why" | "need")) { list[i][f] = e[f].clone(); } }
        if list[i]["parent_task_id"].as_i64().unwrap_or(0) <= 0 && e["parent_task_id"].as_i64().unwrap_or(0) > 0 { list[i]["parent_task_id"] = e["parent_task_id"].clone(); }
        if e["needs_is_error"] == true { list[i]["needs_is_error"] = json!(true); }
        if e["human_required"] == true { list[i]["human_required"] = json!(true); }
        let (na, ns) = (s(&e["activity"]), s(&e["summary"]));
        if !is_generic_sub_summary(&na) { list[i]["activity"] = json!(na); }
        if !is_generic_sub_summary(&ns) { list[i]["summary"] = json!(ns); } else if is_generic_sub_summary(&s(&list[i]["summary"])) && !is_generic_sub_summary(&s(&list[i]["activity"])) { list[i]["summary"] = list[i]["activity"].clone(); }
        if should_replace_prompt(&s(&list[i]["prompt"]), &s(&e["prompt"])) { list[i]["prompt"] = e["prompt"].clone(); }
        if e["has_history"] == true { list[i]["has_history"] = json!(true); }
        if let Some(first) = e["target_task_ids"].as_array().and_then(|a| a.iter().find(|v| v.as_i64().is_some_and(|n| n > 0))) { if list[i]["target_task_ids"].as_array().is_none_or(Vec::is_empty) { list[i]["target_task_ids"] = json!([first]); } }
        for tk in ["started_at", "at"] { let (nv, cv) = (e[tk].as_i64().unwrap_or(0), list[i][tk].as_i64().unwrap_or(0)); if nv > 0 && (cv <= 0 || nv < cv) { list[i][tk] = json!(nv); } }
        if new_up > cur_up { list[i]["updated"] = e["updated"].clone(); }
    } else { let i = list.len(); idx.insert(k, i); if !call_id.is_empty() { idx.insert(call_id.into(), i); } list.push(e); }
}

pub(in crate::api) fn task_subagents(hive: &Hive, task: Option<&Value>, log: &[Value], nodes: &[Value]) -> Vec<Value> {
    let (tid, device) = (task.and_then(|t| t["id"].as_i64()).unwrap_or(0), task.map(|t| task_device_label(t, nodes)).unwrap_or_default());
    let (mut list, mut idx): (Vec<Value>, std::collections::HashMap<String, usize>) = (vec![], Default::default());
    let mut upsert = |e: Value, call_id: &str| upsert_subagent(&mut list, &mut idx, e, call_id, false);
    let (parent_thread, parent_active) = (task.map(|t| task_session_kind_thread(t).1).unwrap_or_default(), task.is_some_and(|t| !matches!(s(&t["status"]).as_str(), "done" | "dropped")));
    for r in log.iter().filter(|r| s(&r["who"]) == "subagent") {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let k = if s(&v["id"]).is_empty() { format!("s-{}", r["id"]) } else { s(&v["id"]) };
        if !parent_thread.is_empty() && k == parent_thread { continue; }
        let (at, raw_st, src_tid) = (r["at"].as_i64().unwrap_or(0), if s(&v["status"]).is_empty() { "working".into() } else { s(&v["status"]) }, r["task_id"].as_i64().unwrap_or(0));
        let st = if raw_st == "working" && (!parent_active || (at > 0 && now() - at >= 120_000)) { "done".into() } else { raw_st };
        let clean_sum = if is_generic_sub_summary(&s(&v["summary"])) { String::new() } else { s(&v["summary"]) };
        let mut t_ids = Hive::parse_depends_on(&v["target_task_ids"]);
        for n in Hive::parse_depends_on(&v["target_tasks"]).into_iter().chain(v["backing_task_id"].as_i64().filter(|&n| n > 0)) { if !t_ids.contains(&n) { t_ids.push(n); } }
        if t_ids.is_empty() && src_tid > 0 && src_tid != tid { t_ids.push(src_tid); }
        t_ids.truncate(1);
        upsert(json!({"id":k,"kind":"inner","task_id":0,"source_task_id":src_tid,"target_task_ids":t_ids,"name":if s(&v["name"]).is_empty() {"Subagent".into()} else {s(&v["name"])},"status":st,"model":s(&v["model"]),"effort":s(&v["effort"]),"has_history":true,"prompt":s(&v["prompt"]),"summary":clean_sum,"activity":clean_sum,"device":device,"started_at":at,"at":at,"updated":at}), &s(&v["call_id"]));
    }
    if let Some(t) = task {
        let ((kind, thread), working) = (task_session_kind_thread(t), s(&t["status"]) == "working");
        for (sub, _) in transcript_subagents_for(hive, &kind, &thread, &s(&t["provider"]), &device, working) { upsert(sub, ""); }
        let (aname, t_aid) = (s(&t["agent_name"]), t["agent_id"].as_i64().unwrap_or(0));
        for ch in hive.db.all("select t.id,t.agent_id,t.title,t.quote,t.nodes,t.project,coalesce(t.mode,'worker') as mode,case when t.status='working' and coalesce(t.agent_id,0)>0 and coalesce(a.status,'')!='working' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and coalesce(t.agent_id,0)>0 and coalesce(a.status,'')!='working' then 'idle' else t.status end as status,coalesce(t.needs_is_error,0) as needs_is_error,coalesce(t.needs_kind,'') as needs_kind,coalesce(t.why,'') as why,coalesce(t.need,'') as need,t.progress,t.outcome,coalesce(t.at,0) as at,coalesce(t.started_at,0) as started_at,t.updated,t.request_id,coalesce(r.context,'') as req_ctx,coalesce(a.role,'') as agent_role,coalesce(a.name,'') as agent_name,coalesce(nullif(a.model,''),nullif(t.model,''),'') as model,coalesce(nullif(a.effort,''),nullif(t.effort,''),'') as effort from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id!=?1 and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.mode,'worker')!='checklist' and (coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0)=?1 or (?3>0 and coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in (select pt.id from tasks pt where pt.agent_id=?3)) or (?2!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=?2)) order by t.updated desc limit 40", args!(tid, aname, t_aid)) {
            let (cid, caid, is_err) = (ch["id"].as_i64().unwrap_or(0), ch["agent_id"].as_i64().unwrap_or(0), ops::is_needs_error_row(&ch));
            let has_apr = ops::has_pending_approval(hive, caid, cid);
            let nk = if has_apr { "owner" } else { ops::row_needs_kind(&ch, true) };
            let human_req = s(&ch["status"]) == "needs" && (has_apr || nk == "owner");
            let ctx_v: Value = serde_json::from_str(&s(&ch["req_ctx"])).unwrap_or(Value::Null);
            let mut target_task_ids = if let Some(bt) = ctx_v["backing_task_id"].as_i64().filter(|&n| n > 0) { vec![bt] } else { Hive::parse_depends_on(&ctx_v["target_tasks"]).into_iter().take(1).collect() };
            target_task_ids.truncate(1);
            let sr = hive.db.get("select text from log where task_id=? and who in ('agent','done','needs you','hive') and text not like '%{\"%' order by id desc limit 1", args!(cid)).map(|r| s(&r["text"])).filter(|x| !x.trim().is_empty())
                .unwrap_or_else(|| { for k in ["outcome", "why", "progress", "need"] { let v = s(&ch[k]); if !v.trim().is_empty() { return v; } } String::new() });
            upsert(json!({"id":format!("task-{cid}"),"kind":"child_task","task_id":cid,"agent_id":caid,"target_task_ids":target_task_ids,"name":s(&ch["title"]),"status":if is_err { "error".into() } else { s(&ch["status"]) },"needs_is_error":is_err,"needs_kind":nk,"has_pending_approval":has_apr,"human_required":human_req,"why":hive_protocol::short(s(&ch["why"]).trim(), WHY_CAP),"need":hive_protocol::short(ops::summary_text(&s(&ch["need"])), NEED_CAP),"model":s(&ch["model"]),"effort":s(&ch["effort"]),"has_history":true,"prompt":s(&ch["quote"]),"summary":ops::summary_text(&sr),"activity":ops::summary_text(&sr),"device":task_device_label(&ch,nodes),"started_at":ch["started_at"].as_i64().unwrap_or(0),"at":ch["at"].as_i64().unwrap_or(0),"updated":ch["updated"].as_i64().unwrap_or(0)}), "");
        }
        for sec in crate::hive::project_lead::project_secondary_subagents(hive, t, nodes) { upsert(sec, ""); }
    }
    for item in &mut list { if !item["target_task_ids"].is_array() { let cid = item["task_id"].as_i64().unwrap_or(0); item["target_task_ids"] = json!(if cid > 0 { hive.assigned_target_tasks(cid) } else { Vec::new() }); } }
    sort_subagents(&mut list);
    let mut claimed_targets: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for item in &mut list {
        if let Some(t) = item["target_task_ids"].as_array().and_then(|a| a.first()).and_then(Value::as_i64).filter(|&n| n > 0) {
            if !claimed_targets.insert(t) { item["target_task_ids"] = json!([]); }
        }
    }
    list
}

fn slice_cursor(rows: &mut Vec<Value>, after: i64) -> (i64, bool) {
    if after > 0 { rows.retain(|r| r["id"].as_i64().unwrap_or(0) > after); }
    let more = rows.len() > 4000; if more { rows.truncate(4000); }
    (rows.iter().filter_map(|r| r["id"].as_i64()).max().unwrap_or(after).max(after), more)
}

#[cfg(test)]
pub(in crate::api) fn subagent_history(hive: &Hive, tid: i64, sub_id: &str) -> Res {
    subagent_history_since(hive, tid, sub_id, 0)
}

pub(in crate::api) fn subagent_history_since(hive: &Hive, tid: i64, sub_id: &str, raw_after: i64) -> Res {
    match subagent_history_value(hive, tid, sub_id, raw_after) {
        Ok(v) => Res::json(&v),
        Err(res) => res,
    }
}

fn subagent_history_value(hive: &Hive, tid: i64, sub_id: &str, raw_after: i64) -> Result<Value, Res> {
    let after = raw_after.max(0);
    if sub_id.is_empty() || sub_id.contains(['/', '\\']) || sub_id.contains("..") { return Err(Res::err(400, "Invalid subagent ID.")); }
    let Some(task) = hive.db.get("select t.*, coalesce(a.kind,'') as agent_kind, coalesce(a.name,'') as agent_name, coalesce(a.thread,'') as agent_thread from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid)) else { return Err(Res::err(404, "No such task.")); };
    if let Some(said) = sub_id.strip_prefix("agent-").and_then(|n| n.parse::<i64>().ok()) {
        let name = hive.db.get("select coalesce(nullif(trim(session_title),''), coalesce((select title from tasks where agent_id=?1 and status!='dropped' order by id asc limit 1),'')) as name from agents where id=?1", args!(said)).map(|r| s(&r["name"])).unwrap_or_default();
        let mut rows = crate::hive::project_lead::agent_subagent_logs(hive, said);
        let (cursor, has_more) = slice_cursor(&mut rows, after);
        return Ok(json!({"id":sub_id,"agent_id":said,"subagent":{"id":sub_id,"kind":"project_subagent","agent_id":said,"name":name},"log":rows,"cursor":cursor,"has_more":has_more}));
    }
    if let Some(cid) = sub_id.strip_prefix("task-").or_else(|| sub_id.strip_prefix("task:")).and_then(|n| n.parse::<i64>().ok()) {
        let parent_aid = task["agent_id"].as_i64().unwrap_or(0);
        let ct = hive.db.get("select t.id, t.agent_id, t.title, t.quote, t.at, t.updated, t.status, coalesce(t.needs_is_error,0) as needs_is_error, coalesce(t.needs_kind,'') as needs_kind, coalesce(t.why,'') as why, coalesce(t.need,'') as need, coalesce(t.outcome,'') as outcome, coalesce(a.status,'') as agent_status, coalesce(r.text,'') as req_text from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?", args!(cid));
        let caid = ct.as_ref().and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        let mut rows = if caid > 0 && caid != parent_aid {
            hive.db.all("select * from log where (task_id=?1 or agent_id=?2 or task_id in (select id from tasks where agent_id=?2 and coalesce(assignee,'agent')!='owner')) and id>?3 and who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor') order by id limit 4001", args!(cid, caid, after))
        } else {
            hive.db.all("select * from log where task_id=?1 and id>?2 and who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor') order by id limit 4001", args!(cid, after))
        };
        let (cursor, has_more) = slice_cursor(&mut rows, after);
        for r in &mut rows { hive_protocol::compact_log_row(r); }
        let mut sub_meta = json!({"id":sub_id,"kind":"child_task","task_id":cid,"agent_id":caid});
        if let Some(ct) = ct {
            let p = if s(&ct["req_text"]).len() > s(&ct["quote"]).len() { s(&ct["req_text"]) } else { s(&ct["quote"]) };
            if after == 0 && !rows.iter().any(|r| s(&r["who"]) == "owner") && !p.trim().is_empty() { rows.insert(0, json!({"id": 0, "at": ct["at"], "task_id": cid, "who": "owner", "text": p})); }
            if after == 0 && !rows.iter().any(|r| matches!(s(&r["who"]).as_str(), "agent" | "done" | "needs you" | "hive")) {
                let (w, n, o) = (s(&ct["why"]), s(&ct["need"]), s(&ct["outcome"]));
                let msg = if !w.trim().is_empty() && !n.trim().is_empty() { format!("{} Needs: {}", w.trim(), n.trim()) } else if !o.trim().is_empty() { o } else if !w.trim().is_empty() { w } else { n };
                if !msg.trim().is_empty() { let nid = rows.last().and_then(|r| r["id"].as_i64()).unwrap_or(0) + 1; rows.push(json!({"id": nid, "at": ct["updated"].as_i64().or_else(|| ct["at"].as_i64()).unwrap_or_else(now), "task_id": cid, "who": if !s(&ct["why"]).trim().is_empty() { "needs you" } else { "agent" }, "text": msg.trim()})); }
            }
            let (is_err, has_apr) = (ops::is_needs_error_row(&ct), ops::has_pending_approval(hive, caid, cid));
            let nk = if has_apr { "owner" } else { ops::row_needs_kind(&ct, true) };
            let raw_st = if s(&ct["status"]) == "working" && caid > 0 && s(&ct["agent_status"]) != "working" { "idle".to_string() } else { s(&ct["status"]) };
            sub_meta = json!({"id":sub_id,"kind":"child_task","task_id":cid,"agent_id":caid,"name":s(&ct["title"]),"status":if is_err { "error".into() } else { raw_st.clone() },"needs_is_error":is_err,"needs_kind":nk,"has_pending_approval":has_apr,"human_required":raw_st == "needs" && (has_apr || nk == "owner"),"why":s(&ct["why"]),"need":s(&ct["need"]),"prompt":p,"summary":ops::summary_text(&s(&ct["outcome"]))});
        }
        return Ok(json!({"id":sub_id,"task_id":cid,"agent_id":caid,"subagent":sub_meta,"log":rows,"cursor":cursor,"has_more":has_more}));
    }
    let ((kind, thread), working, aid) = (task_session_kind_thread(&task), s(&task["status"]) == "working", task["agent_id"].as_i64().unwrap_or(0));
    let sub_logs = hive.db.all("select * from log where who='subagent' and (task_id=?1 or (?2>0 and task_id in (select id from tasks where agent_id=?2))) order by id limit 500", args!(tid, aid));
    let (mut aliases, mut hint_prompt, mut hint_name, mut db_summaries, mut db_status) = (std::collections::HashSet::from([sub_id.to_string()]), String::new(), String::new(), Vec::<String>::new(), String::new());
    let parsed_logs: Vec<(String, Value)> = sub_logs.iter().filter_map(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok().map(|v| (format!("s-{}", r["id"]), v))).collect();
    for _ in 0..2 {
        for (sid, v) in &parsed_logs {
            let (vid, cid, vp) = (s(&v["id"]), s(&v["call_id"]), norm_sub_prompt(&s(&v["prompt"])));
            if aliases.contains(&vid) || (!cid.is_empty() && aliases.contains(&cid)) || aliases.contains(sid) || (vp.len() >= 16 && !hint_prompt.is_empty() && norm_sub_prompt(&hint_prompt) == vp && (is_temp_sub_id(&vid) || is_temp_sub_id(sub_id))) {
                if !vid.is_empty() { aliases.insert(vid); }
                if !cid.is_empty() { aliases.insert(cid); }
                if should_replace_prompt(&hint_prompt, &s(&v["prompt"])) { hint_prompt = s(&v["prompt"]); }
                if hint_name.is_empty() && !s(&v["name"]).is_empty() && s(&v["name"]) != "Subagent" { hint_name = s(&v["name"]); }
            }
        }
    }
    for (sid, v) in &parsed_logs {
        if aliases.contains(&s(&v["id"])) || (!s(&v["call_id"]).is_empty() && aliases.contains(&s(&v["call_id"]))) || aliases.contains(sid) {
            if !s(&v["status"]).is_empty() { db_status = s(&v["status"]); }
            let sum = s(&v["summary"]).trim().to_string();
            if !is_generic_sub_summary(&sum) && db_summaries.last().map(String::as_str) != Some(sum.as_str()) { db_summaries.push(sum); }
        }
    }
    let hint_np = norm_sub_prompt(&hint_prompt);
    let parse_rows = |k: &str, rp: &std::path::Path, prompt: &str| -> (Vec<Value>, i64, bool) {
        let mut rows = hive_protocol::parse_transcript_file(k, rp, tid, after);
        let (cursor, has_more) = slice_cursor(&mut rows, after);
        for r in &mut rows { hive_protocol::compact_log_row(r); }
        if after == 0 && !rows.iter().any(|r| s(&r["who"]) == "owner") && !prompt.trim().is_empty() { rows.insert(0, json!({"id": 0, "task_id": tid, "who": "owner", "text": prompt})); }
        if after == 0 && !rows.iter().any(|r| matches!(s(&r["who"]).as_str(), "worker" | "agent")) { if let Some(last) = db_summaries.last() { let nid = rows.last().and_then(|r| r["id"].as_i64()).unwrap_or(0) + 1; rows.push(json!({"id": nid, "task_id": tid, "who": "agent", "text": last})); } }
        (rows, cursor, has_more)
    };
    let parse_match = |k: &str, items: Vec<(Value, std::path::PathBuf)>| -> Option<Value> {
        let found = items.iter().find(|(sub, rp)| aliases.contains(&s(&sub["id"])) && rp.is_file())
            .or_else(|| (hint_np.len() >= 16).then(|| items.iter().find(|(sub, rp)| rp.is_file() && norm_sub_prompt(&s(&sub["prompt"])) == hint_np)).flatten())
            .or_else(|| (!hint_name.is_empty()).then(|| { let m: Vec<_> = items.iter().filter(|(sub, rp)| rp.is_file() && s(&sub["name"]) == hint_name).collect(); (m.len() == 1).then(|| m[0]) }).flatten());
        found.map(|(sub, rp)| { let bp = if should_replace_prompt(&hint_prompt, &s(&sub["prompt"])) { s(&sub["prompt"]) } else { hint_prompt.clone() }; let (rows, cursor, has_more) = parse_rows(k, rp, &bp); json!({"id":sub_id,"resolved_id":s(&sub["id"]),"subagent":sub,"log":rows,"cursor":cursor,"has_more":has_more}) })
    };
    if !thread.is_empty() {
        for d in codex_homes(hive) { if let Some(val) = parse_match("codex", codex_subagents_in(&d, &thread, "", working)) { return Ok(val); } }
        if let Ok(h) = std::env::var("HOME") { if let Some(val) = parse_match("claude", claude_subagents_in(std::path::Path::new(&h), &thread, "", working)) { return Ok(val); } }
        if let Some(val) = parse_match("antigravity", agy_subagents_in(hive, &thread, "", working)) { return Ok(val); }
    }
    let agy_dirs = agy_brain_dirs(hive);
    let mut homes: Vec<_> = std::env::var("HOME").ok().map(std::path::PathBuf::from).into_iter().collect();
    for ent in std::fs::read_dir(&hive.state).into_iter().flatten().flatten() { if ent.file_name().to_str().is_some_and(|n| n.starts_with("agy-home-")) { homes.push(ent.path()); } }
    let dedup_homes = |sub: &str| -> Vec<std::path::PathBuf> { let (mut out, mut seen) = (Vec::new(), std::collections::HashSet::new()); for h in &homes { if let Ok(c) = std::fs::canonicalize(h.join(sub)) { if c.is_dir() && seen.insert(c) { out.push(h.clone()); } } } out };
    let (claude_homes, codex_homes_fb) = (dedup_homes(".claude/projects"), dedup_homes(".codex/sessions"));
    let pref = if kind == "claude" { ["claude", "antigravity", "codex"] } else if kind == "codex" { ["codex", "antigravity", "claude"] } else { ["antigravity", "claude", "codex"] };
    for cid in aliases.iter().filter(|id| !is_temp_sub_id(id) && !id.starts_with("s-")) {
        for k in pref {
            if k == "antigravity" { if let Some(rp) = agy_dirs.iter().map(|d| agy_transcript_file(d, cid)).find(|p| p.is_file()) { let (rows, cursor, has_more) = parse_rows("antigravity", &rp, &hint_prompt); return Ok(json!({"id":sub_id,"resolved_id":cid,"subagent":{"id":cid,"name":hint_name,"status":db_status,"prompt":hint_prompt},"log":rows,"cursor":cursor,"has_more":has_more})); } }
            else { for h in if k == "claude" { &claude_homes } else { &codex_homes_fb } { if let Some((tk, rp)) = hive_protocol::find_local_transcript(h, &format!("{k}:{cid}")) { let (rows, cursor, has_more) = parse_rows(tk, &rp, &hint_prompt); return Ok(json!({"id":sub_id,"resolved_id":cid,"subagent":{"id":cid,"name":hint_name,"status":db_status,"prompt":hint_prompt},"log":rows,"cursor":cursor,"has_more":has_more})); } } }
        }
    }
    let mut rows = vec![];
    if !hint_prompt.trim().is_empty() { rows.push(json!({"id": 1, "who": "owner", "text": hint_prompt})); }
    for sum in db_summaries { rows.push(json!({"id": rows.len() + 1, "who": "agent", "text": sum})); }
    let (cursor, has_more) = slice_cursor(&mut rows, after);
    Ok(json!({"id":sub_id,"subagent":{"id":sub_id,"name":hint_name,"status":db_status,"prompt":hint_prompt},"log":rows,"cursor":cursor,"has_more":has_more}))
}

/// `GET /api/subagents/:sub_id?after=<cursor>` — resolves a subagent directly without `:tid`.
pub(in crate::api) fn direct_subagent_history(hive: &Hive, raw_sub_id: &str, raw_after: i64) -> Res {
    let (sub_id, after) = (raw_sub_id.trim(), raw_after.max(0));
    if sub_id.is_empty() || sub_id.contains(['/', '\\']) || sub_id.contains("..") { return Res::err(400, "Invalid subagent ID."); }
    if let Some(cid) = sub_id.strip_prefix("task-").or_else(|| sub_id.strip_prefix("task:")).or(Some(sub_id)).and_then(|n| n.parse::<i64>().ok()).filter(|&n| n > 0) {
        let Some(row) = hive.db.get("select t.id, coalesce(t.project,'') as project, coalesce(nullif(t.model,''),nullif(a.model,''),'') as model, coalesce(nullif(t.effort,''),nullif(a.effort,''),'') as effort, coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0),cast(json_extract(r.context,'$.monitor_task') as integer),0) as parent_task_id from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?", args!(cid)) else { return Res::err(404, "No such subagent."); };
        let (parent_tid, mut project) = (row["parent_task_id"].as_i64().unwrap_or(0), s(&row["project"]));
        let lookup_tid = (parent_tid > 0).then(|| hive.db.get("select id, coalesce(project,'') as project from tasks where id=?", args!(parent_tid))).flatten().map(|pt| { if project.trim().is_empty() { project = s(&pt["project"]); } parent_tid }).unwrap_or(cid);
        let canon = if sub_id.starts_with("task-") || sub_id.starts_with("task:") { sub_id.to_string() } else { format!("task-{cid}") };
        let mut val = match subagent_history_value(hive, lookup_tid, &canon, after) { Ok(v) => v, Err(r) => return r };
        val["id"] = json!(sub_id); val["task_id"] = json!(cid); val["parent_task_id"] = json!(parent_tid); val["project"] = json!(project);
        if let Some(sm) = val["subagent"].as_object_mut() {
            for k in ["model", "effort"] { if sm.get(k).and_then(Value::as_str).unwrap_or("").is_empty() { sm.insert(k.into(), json!(s(&row[k]))); } }
        }
        return Res::json(&val);
    }
    if let Some(said) = sub_id.strip_prefix("agent-").and_then(|n| n.parse::<i64>().ok()).filter(|&n| n > 0) {
        let Some(ag) = hive.db.get("select id, coalesce(nullif(trim(session_title),''),coalesce((select title from tasks where agent_id=?1 and status!='dropped' order by id asc limit 1),'')) as name, coalesce(status,'') as status, coalesce(model,'') as model, coalesce(effort,'') as effort from agents where id=?1", args!(said)) else { return Res::err(404, "No such subagent."); };
        let lt = hive.db.get("select t.id, coalesce(t.project,'') as project, coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0),cast(json_extract(r.context,'$.monitor_task') as integer),0) as parent_task_id from tasks t left join requests r on r.id=t.request_id where t.agent_id=? order by t.id desc limit 1", args!(said));
        let (tid, parent_tid) = (lt.as_ref().and_then(|t| t["id"].as_i64()).unwrap_or(0), lt.as_ref().and_then(|t| t["parent_task_id"].as_i64()).unwrap_or(0));
        let project = lt.as_ref().map(|t| s(&t["project"])).filter(|p| !p.trim().is_empty()).or_else(|| hive.db.get("select slug from projects where lead_agent_id=? limit 1", args!(said)).map(|r| s(&r["slug"]))).unwrap_or_default();
        let mut rows = crate::hive::project_lead::agent_subagent_logs(hive, said);
        let (cursor, has_more) = slice_cursor(&mut rows, after);
        return Res::json(&json!({"id": sub_id, "task_id": tid, "parent_task_id": parent_tid, "agent_id": said, "project": project, "subagent": {"id": sub_id, "kind": "project_subagent", "agent_id": said, "task_id": tid, "name": s(&ag["name"]), "status": s(&ag["status"]), "model": s(&ag["model"]), "effort": s(&ag["effort"])}, "log": rows, "cursor": cursor, "has_more": has_more}));
    }
    let log_hit = if let Some(lid) = sub_id.strip_prefix("s-").and_then(|n| n.parse::<i64>().ok()).filter(|&n| n > 0) {
        hive.db.get("select task_id, agent_id from log where id=? and who='subagent'", args!(lid))
    } else {
        hive.db.all("select task_id, agent_id, text from log where who='subagent' and instr(text, ?1) > 0 order by id desc limit 20", args!(sub_id))
            .into_iter().find(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok().is_some_and(|v| s(&v["id"]) == sub_id || s(&v["call_id"]) == sub_id))
    };
    let Some(hit) = log_hit else { return Res::err(404, "No such subagent."); };
    let tid = hit["task_id"].as_i64().filter(|&n| n > 0).or_else(|| { let aid = hit["agent_id"].as_i64().unwrap_or(0); (aid > 0).then(|| hive.db.get("select id from tasks where agent_id=? order by id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64())).flatten() }).unwrap_or(0);
    let Some(task_row) = (tid > 0).then(|| hive.db.get("select coalesce(project,'') as project from tasks where id=?", args!(tid))).flatten() else { return Res::err(404, "No such subagent."); };
    let mut val = match subagent_history_value(hive, tid, sub_id, after) { Ok(v) => v, Err(r) => return r };
    val["task_id"] = json!(tid); val["parent_task_id"] = json!(tid); val["project"] = json!(s(&task_row["project"]));
    Res::json(&val)
}
