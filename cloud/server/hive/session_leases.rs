//! Single-coordinator lease state helpers and seamless continuation prompt builder.
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub(crate) const LEASE_TTL_MS: i64 = 180_000;

pub(crate) fn clear_lease_hard(hive: &Hive, aid: i64) {
    if aid > 0 {
        hive.external_active.lock().unwrap().remove(&aid);
        hive.coordinator_leases.lock().unwrap().remove(&aid);
        hive.coordinator_meta.lock().unwrap().remove(&aid);
        hive.external_wake_inflight.lock().unwrap().remove(&aid);
        hive.last_cli_wake_msgs.lock().unwrap().remove(&aid);
        hive.sent_ids.lock().unwrap().remove(&format!("ext_sweep:{aid}"));
    }
}

pub(crate) fn clear_external_active(hive: &Hive, aid: i64) {
    if aid <= 0 {
        return;
    }
    let ts = now();
    hive.external_active.lock().unwrap().remove(&aid);
    let mut g = hive.coordinator_leases.lock().unwrap();
    match g.get_mut(&aid) {
        Some((_, true, seen)) => {
            *seen = (*seen).min(ts.saturating_sub(165_000));
        }
        Some((_, false, _)) => {
            g.remove(&aid);
            hive.coordinator_meta.lock().unwrap().remove(&aid);
        }
        None => {
            hive.coordinator_meta.lock().unwrap().remove(&aid);
        }
    }
}

pub(crate) fn active_coordinator(hive: &Hive, aid: i64) -> Option<(String, bool)> {
    if aid <= 0 {
        return None;
    }
    let (ts, mut g) = (now(), hive.coordinator_leases.lock().unwrap());
    match g.get(&aid) {
        Some((rt, p, seen)) if ts.saturating_sub(*seen) <= LEASE_TTL_MS => Some((rt.clone(), *p)),
        Some(_) => {
            g.remove(&aid);
            hive.coordinator_meta.lock().unwrap().remove(&aid);
            None
        }
        None => None,
    }
}

pub(crate) fn attach_coordinator_lease(hive: &Hive, row: &mut Value, aid: i64) {
    if let Some((coord, primary)) = active_coordinator(hive, aid) {
        row["active_coordinator"] = json!(coord);
        row["coordinator_primary"] = json!(primary);
        if let Some(k) = hive.coordinator_meta.lock().unwrap().get(&aid).map(|m| m.kind.clone()).filter(|k| !k.is_empty()) {
            row["coordinator_kind"] = json!(k);
        }
    }
}

pub(crate) fn annotate_session_coordinators(hive: &Hive, rows: &mut [Value]) {
    if hive.coordinator_leases.lock().unwrap().is_empty() {
        return;
    }
    for r in rows {
        let aid = r["agent_id"]
            .as_i64()
            .filter(|&a| a > 0)
            .or_else(|| ops::resolve_session_agent(hive, &s(&r["agent_name"])).map(|(a, _)| a))
            .unwrap_or(0);
        attach_coordinator_lease(hive, r, aid);
    }
}

pub(crate) fn annotate_inspect_coordinator(hive: &Hive, mut v: Value) -> Value {
    if hive.coordinator_leases.lock().unwrap().is_empty() {
        return v;
    }
    if let Some(aid) = v["task"]["agent_id"].as_i64().filter(|&a| a > 0) {
        attach_coordinator_lease(hive, &mut v["task"], aid);
    }
    if let Some(aid) = v["worker"]["id"].as_i64().filter(|&a| a > 0) {
        attach_coordinator_lease(hive, &mut v["worker"], aid);
    }
    if let Some(ws) = v["workers"].as_array_mut() {
        for w in ws {
            if let Some(aid) = w["id"].as_i64().filter(|&a| a > 0) {
                attach_coordinator_lease(hive, w, aid);
            }
        }
    }
    v
}

pub(crate) fn continuity_prompt(hive: &Hive, agent_id: i64, sid: &str, folder: &str, msgs: &[String]) -> String {
    let (f_in, f_arg) = if folder.is_empty() {
        (String::new(), String::new())
    } else {
        (format!(" in folder \"{folder}\""), format!(", folder=\"{folder}\""))
    };
    let mut out = format!("[Hive Seamless Continuation] Continuing Hive session \"{sid}\"{f_in}. Always pass session=\"{sid}\"{f_arg} to every hive_hive MCP tool (add_tasks, end_tasks, ui, ask_owner, task_status) so all updates stay in this exact session.\n");
    let recent = if agent_id > 0 {
        hive.db.all(
            "select id, status, title, substr(coalesce(nullif(outcome,''),nullif(need,''),progress,''),1,160) as note from tasks where agent_id=? and status!='dropped' and coalesce(quote,'')!='Imported session' order by id desc limit 8",
            args!(agent_id),
        )
    } else {
        Vec::new()
    };
    if !recent.is_empty() {
        out += "\nRecent Hive tasks in this session:\n";
        for r in recent.iter().rev() {
            let n = s(&r["note"]).replace('\n', " ");
            out += &format!(
                "- #{} [{}] {}{}\n",
                r["id"],
                s(&r["status"]),
                s(&r["title"]),
                if n.trim().is_empty() { String::new() } else { format!(" — {}", short(n.trim(), 140)) }
            );
        }
    }
    if msgs.is_empty() {
        out
    } else {
        format!("{out}\nNew owner message(s) from Hive to address right now:\n{}\n", msgs.join("\n"))
    }
}
