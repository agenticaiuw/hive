//! Task context querying and bounded log-window helpers for task detail views.
use crate::{
    api::auth::s,
    args,
    hive::Hive,
    http::Res,
    ops,
};
use serde_json::{json, Value};

fn safe_ctx_row(v: &Value) -> bool {
    let bad = |x: &str| matches!(x.trim().to_ascii_lowercase().as_str(), "vault" | "credential" | "credentials" | "secret" | "secrets" | "token" | "tokens" | "password");
    if bad(&s(&v["tier"])) || bad(&s(&v["kind"])) { return false; }
    let (k, t, raw) = (s(&v["key"]), s(&v["title"]), v.to_string());
    let low_k = k.to_ascii_lowercase();
    !low_k.contains("vault") && !low_k.contains("credential") && !crate::memory::looks_like_secret(&k, &raw) && !crate::memory::looks_like_secret(&t, &raw)
}

pub(super) fn task_context(hive: &Hive, tid: i64, q: &str, limit: i64) -> Res {
    let Some(task) = hive.db.get("select id, project, request_id from tasks where id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    let (q, lim) = (q.trim(), limit.clamp(1, 20));
    let folder = hive.db.get("select json_extract(context,'$.folder') as f from requests where id=?", args!(task["request_id"].as_i64().unwrap_or(0))).map(|r| s(&r["f"])).unwrap_or_default();
    let contacts: Vec<Value> = if !q.is_empty() {
        crate::memory::search(&hive.db, q, "contact", lim).into_iter().filter(safe_ctx_row).collect()
    } else {
        hive.db.all("select id, key as name, title as relationship, value as notes, meta from memory where tier='contact' and coalesce(archived_at,0)=0 order by updated desc limit ?", args!(lim))
            .into_iter().map(|r| { let m: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or(json!({})); json!({"id":r["id"],"name":r["name"],"relationship":r["relationship"],"notes":r["notes"],"email":m["email"],"phone":m["phone"],"org":m["org"]}) })
            .filter(safe_ctx_row).collect()
    };
    let memory: Vec<Value> = if !q.is_empty() {
        crate::memory::search(&hive.db, q, "", lim * 2).into_iter().filter(|r| s(&r["tier"]) != "contact" && safe_ctx_row(r)).take(lim as usize).collect()
    } else {
        hive.db.all("select id, tier, key, title, value from memory where tier in ('profile','playbook') and key!='chat.selection' and coalesce(archived_at,0)=0 order by updated desc limit ?", args!(lim))
            .into_iter().filter(safe_ctx_row).collect()
    };
    let terms: Vec<String> = q.split_whitespace().map(|w| w.to_ascii_lowercase()).filter(|w| !w.is_empty()).collect();
    let rules: Vec<Value> = ops::rules_for(hive, &[], "", "", &folder, &s(&task["project"])).into_iter()
        .filter(|r| { let hay = format!("{} {}", s(&r["text"]), s(&r["scope"])).to_ascii_lowercase(); terms.is_empty() || terms.iter().any(|w| hay.contains(w)) })
        .filter(safe_ctx_row).take(lim as usize).map(|r| json!({"id":r["id"],"text":r["text"],"scope":r["scope"]})).collect();
    Res::json(&json!({"task_id":tid,"query":q,"contacts":contacts,"memory":memory,"rules":rules}))
}

const HIDDEN_LOG_WHO_SQL: &str = "who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor','context')";
const CONV_LOG_WHO_SQL: &str = "(who in ('owner','agent','progress','done','needs you','handoff','hive') or who like 'owner%')";

fn is_conv_log_who(who: &str) -> bool {
    matches!(who, "owner" | "agent" | "progress" | "done" | "needs you" | "handoff" | "hive") || who.starts_with("owner")
}

fn merge_log_rows_asc(raw: Vec<Value>, conv: Vec<Value>) -> Vec<Value> {
    let mut seen = std::collections::HashSet::with_capacity(raw.len() + conv.len());
    let mut merged = Vec::with_capacity(raw.len() + conv.len());
    for row in raw.into_iter().chain(conv) {
        let rid = row["id"].as_i64().unwrap_or(0);
        if rid <= 0 || seen.insert(rid) { merged.push(row); }
    }
    merged.sort_by_key(|r| r["id"].as_i64().unwrap_or(0));
    merged
}

pub(super) fn trim_local_log_window(lr: Vec<Value>, lim: i64, after: i64, all: bool) -> (Vec<Value>, bool) {
    let cap = lim as usize;
    if all || after > 0 || lr.len() <= cap { return (lr, false); }
    let tail_start = lr.len() - cap;
    let conv_cap = (lim.min(60)) as usize;
    let mut keep_idx: Vec<usize> = (0..tail_start).rev().filter(|&i| is_conv_log_who(&s(&lr[i]["who"]))).take(conv_cap).collect();
    keep_idx.reverse();
    let mut out = Vec::with_capacity(keep_idx.len() + cap);
    for i in keep_idx { out.push(lr[i].clone()); }
    out.extend(lr.into_iter().skip(tail_start));
    (out, true)
}

pub(in crate::api) fn fetch_task_log_window(hive: &Hive, is_sess: bool, aid: i64, tid: i64, (after, before, around, all, lim): (i64, i64, i64, bool, i64)) -> (Vec<Value>, bool) {
    let (mut task_ids, mut req_ids) = (Vec::<i64>::new(), Vec::<i64>::new());
    if is_sess && aid > 0 {
        for r in hive.db.all("select id, coalesce(request_id,0) as request_id from tasks where agent_id=?", args!(aid)) {
            if let Some(t) = r["id"].as_i64().filter(|&n| n > 0) { task_ids.push(t); }
            if let Some(rq) = r["request_id"].as_i64().filter(|&n| n > 0 && !req_ids.contains(&n)) { req_ids.push(rq); }
        }
    } else if tid > 0 {
        task_ids.push(tid);
        if let Some(rq) = hive.db.get("select coalesce(request_id,0) as request_id from tasks where id=?", args!(tid)).and_then(|r| r["request_id"].as_i64()).filter(|&n| n > 0) { req_ids.push(rq); }
    }
    let join = |ids: &[i64]| ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let (task_in, req_in, use_agent) = (join(&task_ids), join(&req_ids), is_sess && aid > 0);
    let b2_extra = if use_agent { format!(" and coalesce(agent_id,0)!={aid}") } else { String::new() };
    let fetch_branches = |id_op: &str, bound: Option<i64>, who_sql: &str, desc: bool, take: i64| -> Vec<Value> {
        let (ord, id_c) = (if desc { "desc" } else { "asc" }, bound.map(|b| format!(" and id{id_op}{b}")).unwrap_or_default());
        let (mut acc, mut seen) = (Vec::new(), std::collections::HashSet::new());
        let mut push = |sql: String, a: &[Value]| for row in hive.db.all(&sql, a) {
            let rid = row["id"].as_i64().unwrap_or(0);
            if rid <= 0 || seen.insert(rid) { acc.push(row); }
        };
        if use_agent { push(format!("select * from log where agent_id=?1{id_c} and {who_sql} order by id {ord} limit ?2"), args!(aid, take)); }
        if !task_in.is_empty() { push(format!("select * from log where task_id in ({task_in}){id_c}{b2_extra} and {who_sql} order by id {ord} limit ?1"), args!(take)); }
        if !req_in.is_empty() { push(format!("select * from log where request_id in ({req_in}) and +task_id=0{id_c} and who like 'owner%' order by id {ord} limit ?1"), args!(take)); }
        if desc { acc.sort_by_key(|r| std::cmp::Reverse(r["id"].as_i64().unwrap_or(0))); } else { acc.sort_by_key(|r| r["id"].as_i64().unwrap_or(0)); }
        acc.truncate(take as usize);
        acc
    };
    let older_exists = |min_id: i64| min_id > 0 && (
        (use_agent && hive.db.get(&format!("select 1 from log where agent_id=?1 and id<?2 and {HIDDEN_LOG_WHO_SQL} limit 1"), args!(aid, min_id)).is_some())
        || (!task_in.is_empty() && hive.db.get(&format!("select 1 from log where task_id in ({task_in}) and id<?1{b2_extra} and {HIDDEN_LOG_WHO_SQL} limit 1"), args!(min_id)).is_some())
        || (!req_in.is_empty() && hive.db.get(&format!("select 1 from log where request_id in ({req_in}) and +task_id=0 and id<?1 and who like 'owner%' limit 1"), args!(min_id)).is_some())
    );
    let conv_lim = lim.min(60);
    if around > 0 {
        let half = (lim / 2).max(30);
        let mut pre = fetch_branches("<=", Some(around), HIDDEN_LOG_WHO_SQL, true, half + 1);
        let has_older = pre.len() > half as usize;
        if has_older { pre.truncate(half as usize); }
        pre.reverse();
        pre.extend(fetch_branches(">", Some(around), HIDDEN_LOG_WHO_SQL, false, half));
        (pre, has_older)
    } else if before > 0 {
        let rows = merge_log_rows_asc(fetch_branches("<", Some(before), HIDDEN_LOG_WHO_SQL, true, lim), fetch_branches("<", Some(before), CONV_LOG_WHO_SQL, true, conv_lim));
        let has_older = rows.first().and_then(|r| r["id"].as_i64()).is_some_and(older_exists);
        (rows, has_older)
    } else if after == 0 && !all {
        let rows = merge_log_rows_asc(fetch_branches("", None, HIDDEN_LOG_WHO_SQL, true, lim), fetch_branches("", None, CONV_LOG_WHO_SQL, true, conv_lim));
        let has_older = rows.first().and_then(|r| r["id"].as_i64()).is_some_and(older_exists);
        (rows, has_older)
    } else {
        let rows = fetch_branches(">", Some(after), HIDDEN_LOG_WHO_SQL, false, lim + 1);
        if !all && rows.len() > lim as usize {
            (merge_log_rows_asc(fetch_branches(">", Some(after), HIDDEN_LOG_WHO_SQL, true, lim), fetch_branches(">", Some(after), CONV_LOG_WHO_SQL, true, conv_lim)), false)
        } else {
            (rows, false)
        }
    }
}
