//! Rule overrides, exposure/ack counters, context telemetry, and usage attribution.

use super::scope::rule_is_noisy;
use crate::{
    args,
    db::{now, Db},
};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub fn override_rule(db: &Db, id: i64) -> Result<Value, String> {
    let row = db
        .get(
            "update rules set overrides=coalesce(overrides,0)+1 where id=? and active=1 returning id, coalesce(hits,0) as hits, coalesce(overrides,0) as overrides",
            args!(id),
        )
        .ok_or_else(|| format!("No active rule R{id}."))?;
    let (hits, overrides) = (row["hits"].as_i64().unwrap_or(0), row["overrides"].as_i64().unwrap_or(0));
    db.bump();
    Ok(json!({"ok": true, "id": id, "overrides": overrides, "noisy": rule_is_noisy(hits, overrides)}))
}

fn bump_rule_counters(db: &Db, ids: &[i64], sql: &str, extra: &[Value]) {
    let mut changed = false;
    for &id in ids.iter().filter(|&&i| i > 0) {
        let mut a = extra.to_vec();
        a.push(json!(id));
        db.run(sql, &a);
        changed = true;
    }
    if changed {
        db.bump();
    }
}

pub fn record_rule_exposures(db: &Db, ids: &[i64]) {
    bump_rule_counters(
        db,
        ids,
        "update rules set exposures=coalesce(exposures,0)+1, last_hit=? where id=?",
        args!(now()),
    );
}

pub fn record_rule_acks(db: &Db, ids: &[i64], passed: bool) {
    let ts = now();
    bump_rule_counters(
        db,
        ids,
        "update rules set acks=coalesce(acks,0)+?, hits=coalesce(hits,0)+1, fails=coalesce(fails,0)+?, last_ack=?, last_hit=? where id=?",
        args!(i64::from(passed), i64::from(!passed), ts, ts),
    );
}

pub fn record_rule_telemetry(db: &Db, ids: &[i64], passed: bool) {
    bump_rule_counters(
        db,
        ids,
        "update rules set hits=coalesce(hits,0)+1, exposures=coalesce(exposures,0)+1, fails=coalesce(fails,0)+?, last_hit=? where id=?",
        args!(i64::from(!passed), now()),
    );
}

#[allow(clippy::too_many_arguments)]
pub fn record_telemetry_event(
    db: &Db,
    task_id: i64,
    agent_id: i64,
    trigger: &str,
    kind: &str,
    rule_ids: &[i64],
    memory_ids: &[i64],
    note: &str,
) {
    if rule_ids.is_empty() && memory_ids.is_empty() && task_id <= 0 {
        return;
    }
    let k = match kind.trim() {
        "exposure" | "" => "shown",
        other => other,
    };
    db.log_row(
        agent_id,
        task_id,
        0,
        "context",
        &json!({"trigger": trigger, "kind": k, "rule_ids": rule_ids, "memory_ids": memory_ids, "note": short(note.trim(), 400)}).to_string(),
    );
}

pub fn record_context_inject(db: &Db, task_id: i64, agent_id: i64, trigger: &str, rule_ids: &[i64], note: &str) {
    record_telemetry_event(db, task_id, agent_id, trigger, "shown", rule_ids, &[], note);
}

pub fn telemetry_usage(db: &Db, kind: &str, id: i64) -> Value {
    let want_mem = kind.trim().eq_ignore_ascii_case("memory");
    let field = if want_mem { "memory_ids" } else { "rule_ids" };
    let mut events = Vec::new();
    if id > 0 {
        let tbl = if want_mem { "memory" } else { "rules" };
        let (mut ids, mut frontier) = (vec![id], vec![id]);
        while !frontier.is_empty() && ids.len() < 16 {
            let mut next = Vec::new();
            for cur in frontier {
                for r in db.all(&format!("select id from {tbl} where superseded_by=?"), args!(cur)) {
                    let prev = r["id"].as_i64().unwrap_or(0);
                    if prev > 0 && !ids.contains(&prev) {
                        ids.push(prev);
                        next.push(prev);
                    }
                }
            }
            frontier = next;
        }
        let lc = ids.iter().map(|i| format!("instr(l.text,'{i}')>0")).collect::<Vec<_>>().join(" or ");
        let mut dedup: std::collections::HashSet<(i64, String, String, String)> = std::collections::HashSet::new();
        for r in db.all(&format!("select l.id as log_id, l.at, l.task_id, l.text, coalesce(t.title,'') as title, coalesce(t.project,'') as project from log l left join tasks t on t.id=l.task_id where l.who in ('context','influence') and ({lc}) order by l.id desc limit 200"), &[]) {
            let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            let inf = v["influences"].as_array().or_else(|| v["items"].as_array()).and_then(|arr| arr.iter().find(|x| x["id"].as_i64().is_some_and(|n| ids.contains(&n)) && x["kind"].as_str().unwrap_or("rule").eq_ignore_ascii_case(if want_mem { "memory" } else { "rule" })));
            if inf.is_none() && !v[field].as_array().is_some_and(|arr| arr.iter().any(|x| x.as_i64().is_some_and(|n| ids.contains(&n)))) {
                continue;
            }
            let (trig, raw_k, tid) = (s(&v["trigger"]), s(&v["kind"]), r["task_id"].as_i64().unwrap_or(0));
            let ek = match raw_k.as_str() {
                "influenced" | "influence" => "ack",
                "exposure" | "" => if inf.is_some() { "ack" } else if trig.starts_with("check") { "check" } else { "shown" },
                other => other,
            };
            let (da, ch) = (inf.map(|x| s(&x["default_action"])).unwrap_or_default(), inf.map(|x| s(&x["changed_to"])).unwrap_or_default());
            if !dedup.insert((tid, ek.into(), da.to_ascii_lowercase(), ch.to_ascii_lowercase())) {
                continue;
            }
            events.push(json!({"log_id": r["log_id"].as_i64().unwrap_or(0), "at": r["at"], "task_id": tid, "session_title": s(&r["title"]), "project": s(&r["project"]), "trigger": trig, "kind": ek, "note": s(&v["note"]), "default_action": da, "changed_to": ch}));
            if events.len() >= 30 { break; }
        }
        if !want_mem && events.len() < 30 {
            let mut seen: std::collections::HashSet<(i64, String)> =
                events.iter().map(|e| (e["task_id"].as_i64().unwrap_or(0), s(&e["kind"]))).collect();
            let hc = ids
                .iter()
                .map(|i| format!("instr(l.text,'[R{i}]')>0 or instr(l.text,'- R{i} ')>0"))
                .collect::<Vec<_>>()
                .join(" or ");
            for r in db.all(&format!("select l.id as log_id, l.at, l.task_id, l.who, l.text, coalesce(t.title,'') as title, coalesce(t.project,'') as project from log l left join tasks t on t.id=l.task_id where l.id > (select coalesce(max(id),0) - 10000 from log) and l.who in ('session input','orchestrator input','model','agent','hive') and ({hc}) order by l.id desc limit 120"), &[]) {
                let (txt, tid, who) = (s(&r["text"]), r["task_id"].as_i64().unwrap_or(0), s(&r["who"]));
                let is_ack = ids.iter().any(|i| txt.contains(&format!("[R{i}]")));
                let is_shown = ids.iter().any(|i| txt.contains(&format!("- R{i} ")));
                if !is_ack && !is_shown { continue; }
                let ek = if is_ack && who != "session input" && who != "orchestrator input" { "ack" } else { "shown" };
                if !seen.insert((tid, ek.into())) { continue; }
                events.push(json!({"log_id": r["log_id"].as_i64().unwrap_or(0), "at": r["at"], "task_id": tid, "session_title": s(&r["title"]), "project": s(&r["project"]), "trigger": if ek == "ack" { "citation" } else { who.as_str() }, "kind": ek, "note": if ek == "ack" { short(&txt, 220) } else { String::new() }, "default_action": "", "changed_to": ""}));
                if events.len() >= 30 { break; }
            }
        }
    }
    json!({"kind": if want_mem { "memory" } else { "rule" }, "id": id, "events": events})
}
