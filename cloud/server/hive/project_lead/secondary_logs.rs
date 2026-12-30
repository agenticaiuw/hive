//! Chronological log loading for `agent-<aid>` secondary project subagents.
use super::dedupe::first_nonempty;
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

/// Loads full chronological logs for an `agent-<aid>` secondary project subagent.
pub fn agent_subagent_logs(hive: &Hive, aid: i64) -> Vec<Value> {
    let mut rows = hive.db.all(
        "select * from log where (agent_id=?1 or task_id in (select id from tasks where agent_id=?1 and coalesce(assignee,'agent')!='owner')) and who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor') order by id limit 4000",
        args!(aid),
    );
    let proj_dir = hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id asc limit 1", args!(aid))
        .and_then(|t| { let f = hive.task_folder(t["id"].as_i64().unwrap_or(0)); let p = std::path::PathBuf::from(f); p.is_dir().then_some(p) });
    let mut git_cache = std::collections::HashMap::new();
    for r in &mut rows {
        hive_protocol::compact_log_row(r);
        crate::hive::catchup_view::enrich_step_edit_fields(proj_dir.as_deref(), r, &mut git_cache);
    }
    if !rows.iter().any(|r| s(&r["who"]) == "owner") {
        if let Some(ft) = hive.db.get(
            "select id, quote, at from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status!='dropped' order by id asc limit 1",
            args!(aid),
        ) {
            let p = s(&ft["quote"]);
            if !p.trim().is_empty() {
                rows.insert(
                    0,
                    json!({"id": 0, "at": ft["at"], "task_id": ft["id"], "who": "owner", "text": p}),
                );
            }
        }
    }
    if !rows
        .iter()
        .any(|r| matches!(s(&r["who"]).as_str(), "agent" | "done" | "needs you" | "hive"))
    {
        if let Some(lt) = hive.db.get(
            "select id, updated, at, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(outcome,'') as outcome from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status!='dropped' order by updated desc, id desc limit 1",
            args!(aid),
        ) {
            let (out_s, why_s, need_s) = (s(&lt["outcome"]), s(&lt["why"]), s(&lt["need"]));
            let msg = if !why_s.trim().is_empty() && !need_s.trim().is_empty() {
                format!("{} Needs: {}", why_s.trim(), need_s.trim())
            } else {
                first_nonempty(&[&out_s, &why_s, &need_s]).trim().to_string()
            };
            if !msg.is_empty() {
                let nid = rows.last().and_then(|r| r["id"].as_i64()).unwrap_or(0) + 1;
                rows.push(json!({
                    "id": nid,
                    "at": lt["updated"].as_i64().or_else(|| lt["at"].as_i64()).unwrap_or_else(now),
                    "task_id": lt["id"],
                    "who": if !why_s.trim().is_empty() { "needs you" } else { "agent" },
                    "text": msg,
                }));
            }
        }
    }
    rows
}
