//! Vitals alert evaluation, pressure classification, DB contention backpressure, and brief formatting.

use super::{node_hw, BackpressureDecision, PressureLevel};
use crate::db::now;
use hive_protocol::short;
use serde_json::{json, Value};
use std::collections::VecDeque;

const BP_HARD_SCOPES: &[&str] = &["vm_disk", "vm_ram", "db_wal"];
const DB_BP_WINDOW_MS: i64 = 120_000;

pub fn parse_sleep_window_policy_with_tz(raw: &str, now_epoch_secs: i64, default_tz_offset_mins: i64) -> Value {
    let v: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    let en = v["better_sleep_enabled"].as_bool().or_else(|| v["enabled"].as_bool()).unwrap_or(false);
    let hr = |a: &str, b: &str, d: i64| v[a].as_i64().or_else(|| v[b].as_i64()).or_else(|| v[a].as_str().or_else(|| v[b].as_str()).and_then(|t| t.split(':').next()?.trim().parse().ok())).unwrap_or(d).rem_euclid(24);
    let (st, end, tz) = (hr("sleep_start_hour", "start_hour", 23), hr("sleep_end_hour", "end_hour", 7), v["tz_offset_mins"].as_i64().unwrap_or(default_tz_offset_mins));
    let lh = now_epoch_secs.saturating_add(tz.saturating_mul(60)).div_euclid(3600).rem_euclid(24);
    let active = en && st != end && if st > end { lh >= st || lh < end } else { lh >= st && lh < end };
    json!({"enabled": en, "in_sleep_window": active, "start_hour": st, "end_hour": end, "window": format!("{st:02}:00-{end:02}:00")})
}

pub fn parse_sleep_window_policy(raw: &str, now_epoch_secs: i64) -> Value {
    parse_sleep_window_policy_with_tz(raw, now_epoch_secs, 0)
}

pub fn record_spin_attempt(hist: &mut VecDeque<i64>, now_ms: i64, window_ms: i64, limit: usize) -> bool {
    let cut = now_ms.saturating_sub(window_ms);
    hist.retain(|&t| t >= cut);
    hist.push_back(now_ms);
    hist.len() > limit
}

fn push_a(a: &mut Vec<Value>, p: &mut PressureLevel, id: impl Into<String>, sev: &'static str, sc: impl Into<String>, sum: impl Into<String>, act: impl Into<String>) {
    if sev == "crit" { *p = PressureLevel::Crit; } else if sev == "warn" && *p == PressureLevel::Ok { *p = PressureLevel::Warn; }
    a.push(json!({"id": id.into(), "severity": sev, "scope": sc.into(), "summary": sum.into(), "action": act.into()}));
}

fn chk_hi(a: &mut Vec<Value>, p: &mut PressureLevel, v: Option<f64>, w: f64, c: f64, meta: (&str, &str, &str, &str, &str)) {
    let (id, sc, lbl, u, act) = meta;
    if let Some(x) = v {
        if x >= c { push_a(a, p, id, "crit", sc, format!("{lbl} critical: {x:.1}{u}"), act); }
        else if x >= w { push_a(a, p, id, "warn", sc, format!("{lbl} high: {x:.1}{u}"), act); }
    }
}

fn eval_quota(a: &mut Vec<Value>, p: &mut PressureLevel, name: &str, e: &Value) {
    if e["available"] == false || e["connected"] == false || e["usable"] == false { return; }
    let mut chk = |bid: &str, lbl: &str, exp: bool, rem: Option<f64>, agy_3p_only: bool| {
        if exp { push_a(a, p, format!("quota_expired_{bid}"), "warn", "quotas", format!("Provider auth expired ({lbl})"), format!("Reconnect {name} or switch provider.")); }
        if let Some(r) = rem {
            if agy_3p_only {
                if r <= 5.0 { push_a(a, p, format!("quota_{bid}"), "warn", "quotas", format!("3P quota exhausted: {lbl} ({r:.0}% left)"), "Use native Gemini models on antigravity until 3P reset."); }
                else if r <= 15.0 { push_a(a, p, format!("quota_{bid}"), "warn", "quotas", format!("3P quota low: {lbl} ({r:.0}% left)"), "Prefer native Gemini models on antigravity."); }
            } else if r <= 5.0 { push_a(a, p, format!("quota_{bid}"), "crit", "quotas", format!("Quota critical: {lbl} ({r:.0}% left)"), format!("Fail over off {name} until reset.")); }
            else if r <= 15.0 { push_a(a, p, format!("quota_{bid}"), "warn", "quotas", format!("Quota low: {lbl} ({r:.0}% left)"), format!("Prefer alternate provider off {name}.")); }
        }
    };
    if e["expired"] == true { chk(name, name, true, None, false); }
    if let Some(bs) = e["buckets"].as_array() {
        let is_agy = name.eq_ignore_ascii_case("antigravity");
        let agy_has_healthy_gem = is_agy && bs.iter().any(|b| b["disabled"] != true && !crate::hive::model_routing::is_third_party_quota_bucket(b) && b["remaining_pct"].as_f64().is_some_and(|r| r > 15.0));
        for b in bs.iter().filter(|b| b["disabled"] != true) {
            let (bid, lbl) = (b["id"].as_str().or_else(|| b["label"].as_str()).unwrap_or(name), b["label"].as_str().or_else(|| b["id"].as_str()).unwrap_or(name));
            let tp_only = agy_has_healthy_gem && crate::hive::model_routing::is_third_party_quota_bucket(b);
            chk(bid, lbl, b["expired"] == true, b["remaining_pct"].as_f64(), tp_only);
        }
    } else {
        chk(name, name, false, e["remaining_pct"].as_f64(), false);
    }
}

pub fn evaluate_alerts_and_pressure(snap: &Value) -> (Vec<Value>, PressureLevel) {
    let (mut a, mut p) = (Vec::new(), PressureLevel::Ok);
    let (disk, ram) = (&snap["vm"]["disk"], &snap["vm"]["ram"]);
    let ((df, du), (ra, ru)) = ((disk["free_gb"].as_f64(), disk["used_pct"].as_f64()), (ram["avail_mb"].as_f64(), ram["used_pct"].as_f64()));
    if df.is_some_and(|g| g < 12.0) || du.is_some_and(|u| u >= 88.0) { push_a(&mut a, &mut p, "vm_disk", "crit", "vm_disk", format!("VM disk critical: {:.1}GB free ({:.0}%)", df.unwrap_or(0.0), du.unwrap_or(0.0)), "Run disk hygiene and defer builds."); }
    else if df.is_some_and(|g| g < 20.0) || du.is_some_and(|u| u >= 80.0) { push_a(&mut a, &mut p, "vm_disk", "warn", "vm_disk", format!("VM disk low: {:.1}GB free ({:.0}%)", df.unwrap_or(0.0), du.unwrap_or(0.0)), "Prune caches and stale agy-home dirs."); }
    if ra.is_some_and(|m| m < 1024.0) || ru.is_some_and(|u| u >= 92.0) { push_a(&mut a, &mut p, "vm_ram", "crit", "vm_ram", format!("VM RAM critical: {:.0}MB avail ({:.0}%)", ra.unwrap_or(0.0), ru.unwrap_or(0.0)), "Defer background workers and check heavy jobs."); }
    else if ra.is_some_and(|m| m < 2048.0) || ru.is_some_and(|u| u >= 85.0) { push_a(&mut a, &mut p, "vm_ram", "warn", "vm_ram", format!("VM RAM tight: {:.0}MB avail ({:.0}%)", ra.unwrap_or(0.0), ru.unwrap_or(0.0)), "Limit concurrent heavy jobs."); }
    for (v, w, c, id, sc, lbl, u, act) in [
        (disk["inode_used_pct"].as_f64(), 80.0, 90.0, "vm_inodes", "vm_disk", "VM inodes", "%", "Clean stale temp files."),
        (snap["vm"]["cpu"]["load_per_cpu"].as_f64(), 1.5, 2.5, "vm_cpu", "vm_cpu", "VM CPU load/cpu", "", "Defer parallel builds."),
        (snap["db"]["wal_mb"].as_f64(), 40.0, 100.0, "db_wal", "db_wal", "DB WAL", "MB", "Checkpoint WAL and prune ephemeral tables."),
        (snap["db"]["freelist_mb"].as_f64(), 80.0, 200.0, "db_freelist", "db", "DB freelist", "MB", "Run prune_ephemeral to reclaim pages."),
        (snap["db"]["slow_sql"]["max_ms_15m"].as_f64(), 1500.0, 5000.0, "db_slow_sql", "db_latency", "DB slow SQL 15m max", "ms", "Inspect slow queries and lock contention."),
        (snap["http"]["slow_http"]["max_ms_15m"].as_f64(), 2500.0, 8000.0, "http_slow", "http_latency", "HTTP slow 15m max", "ms", "Inspect slow HTTP handler and load."),
        (snap["egress"]["used_pct"].as_f64(), 80.0, 92.0, "vm_egress", "vm_egress", "VM egress", "%", "Avoid large outbound transfers."),
    ] { chk_hi(&mut a, &mut p, v, w, c, (id, sc, lbl, u, act)); }
    for n in snap["nodes"].as_array().into_iter().flatten().filter(|n| n["seen_age_s"].as_i64().is_none_or(|x| x <= 600) && n["stale"] != true) {
        let (kind, key) = (n["kind"].as_str().filter(|x| !x.is_empty()).unwrap_or("node"), n["id"].as_str().filter(|x| !x.is_empty()).or_else(|| n["kind"].as_str()).unwrap_or("node"));
        let (name, hw) = (n["name"].as_str().filter(|x| !x.is_empty()).unwrap_or(kind), node_hw(n));
        if let Some(g) = hw.df {
            if g < 15.0 { push_a(&mut a, &mut p, format!("node_{key}_disk"), "crit", format!("node:{kind}"), format!("{name} disk critical: {g:.1}GB free"), format!("Clean caches and temp build files on {name} first instead of moving sessions to Cloud VM.")); }
            else if g < 30.0 { push_a(&mut a, &mut p, format!("node_{key}_disk"), "warn", format!("node:{kind}"), format!("{name} disk low: {g:.1}GB free"), format!("Prune stale caches on {name} and avoid large downloads.")); }
        }
        chk_hi(&mut a, &mut p, hw.rp, 85.0, 92.0, (&format!("node_{key}_ram"), &format!("node:{kind}"), &format!("{name} RAM"), "%", "Offload heavy jobs to VM."));
        if let Some(l) = hw.lpc.filter(|&l| l >= 2.5) { push_a(&mut a, &mut p, format!("node_{key}_cpu"), "warn", format!("node:{kind}"), format!("{name} CPU high: {l:.2}/cpu"), format!("Shift background work off {name}.")); }
    }
    if let Some(pm) = snap["quotas"]["providers"].as_object() { for (k, v) in pm { eval_quota(&mut a, &mut p, k, v); } }
    else if let Some(arr) = snap["quotas"].as_array() { for (i, v) in arr.iter().enumerate() { eval_quota(&mut a, &mut p, v["provider"].as_str().or_else(|| v["name"].as_str()).unwrap_or(&format!("p{i}")), v); } }
    else if let Some(m) = snap["quotas"].as_object() { for (k, v) in m.iter().filter(|(k, v)| k.as_str() != "updated_at" && v.is_object()) { eval_quota(&mut a, &mut p, k, v); } }
    if let Some(age) = snap["approvals"]["oldest_age_mins"].as_f64().filter(|&x| x >= 15.0) { push_a(&mut a, &mut p, "pending_approvals", "warn", "approvals", format!("{} pending approval(s), oldest {age:.0}m", snap["approvals"]["pending"].as_u64().unwrap_or(1)), "Surface pending approval to owner."); }
    let behind = snap["repo"]["behind_main"].as_i64().unwrap_or(0);
    if behind > 0 || snap["repo"]["bin_stale"] == true { push_a(&mut a, &mut p, "repo_skew", "warn", "repo", format!("Repo/deploy skew (behind_main={behind}, bin_stale={})", snap["repo"]["bin_stale"] == true), "Sync main and rebuild/restart when idle."); }
    if snap["ci"]["status"].as_str() == Some("failure") { push_a(&mut a, &mut p, "ci_failure", "warn", "ci", "Latest CI run failed", "Inspect failing CI workflow."); }
    if snap["compute_quota"]["low_quota"] == true { push_a(&mut a, &mut p, "compute_quota", "warn", "compute_quota", "Compute quota low", "Conserve remote compute runtime and disconnect idle sessions."); }
    if snap["sleep_window"]["in_sleep_window"] == true { push_a(&mut a, &mut p, "sleep_window", "warn", "sleep_window", format!("Sleep window active ({})", snap["sleep_window"]["window"].as_str().unwrap_or("active")), "Defer non-urgent owner pings until sleep window ends."); }
    let drift = snap["subagent_parity"]["drift_agents"].as_i64().unwrap_or(0);
    if drift > 0 {
        let (ex, ms) = (snap["subagent_parity"]["excess_working"].as_i64().unwrap_or(0), snap["subagent_parity"]["missing_working"].as_i64().unwrap_or(0));
        let detail = match (ex > 0, ms > 0) {
            (true, true) => format!("{ex} excess and {ms} missing In-progress checklist task(s)"),
            (false, true) => format!("{ms} missing In-progress checklist task(s) for active working subagent(s)"),
            _ => format!("{} excess In-progress checklist task(s)", if ex > 0 { ex } else { drift }),
        };
        push_a(&mut a, &mut p, "subagent_parity_drift", "warn", "parity", format!("Subagent parity drift: {drift} session(s) have {detail}"), "Reconcile statuses to enforce 1:1 subagent/In-progress parity.");
    }
    a.sort_by_key(|x| if x["severity"] == "crit" { 0u8 } else { 1u8 });
    (a, p)
}

/// Evaluates active, sustained DB latency contention within the last 2 minutes (separate from
/// 15-minute max alerting so a single transient write lock never freezes dispatch for 15 minutes).
pub fn recent_db_contention_summary(snap: &Value) -> Option<String> {
    let ss = &snap["db"]["slow_sql"];
    if !ss.is_object() { return None; }
    let now_ms = snap["collected_at"].as_i64().filter(|&t| t > 0).unwrap_or_else(now);
    let cut = now_ms.saturating_sub(DB_BP_WINDOW_MS);
    let (mut cnt_2m, mut crit_2m, mut max_2m, mut saw_ts) = (0usize, 0usize, 0u64, false);
    if let Some(arr) = ss["recent"].as_array() {
        for ev in arr {
            let Some(at) = ev["at"].as_i64().filter(|&t| t > 0) else { continue };
            saw_ts = true;
            let ms = ev["ms"].as_u64().or_else(|| ev["ms"].as_f64().map(|v| v.max(0.0).round() as u64)).unwrap_or(0);
            if at >= cut && ms >= 1500 {
                cnt_2m += 1;
                max_2m = max_2m.max(ms);
                if ms >= 5000 { crit_2m += 1; }
            }
        }
    }
    if !saw_ts || ss["count_2m"].is_number() || ss["count_crit_2m"].is_number() || ss["max_ms_2m"].is_number() {
        cnt_2m = cnt_2m.max(ss["count_2m"].as_u64().unwrap_or(0) as usize);
        crit_2m = crit_2m.max(ss["count_crit_2m"].as_u64().unwrap_or(0) as usize);
        max_2m = max_2m.max(ss["max_ms_2m"].as_u64().or_else(|| ss["max_ms_2m"].as_f64().map(|v| v.max(0.0).round() as u64)).unwrap_or(0));
    }
    if crit_2m >= 2 { Some(format!("DB slow SQL sustained contention: {crit_2m} critical queries in 2m (max {max_2m}ms)")) }
    else if cnt_2m >= 3 && max_2m >= 3000 { Some(format!("DB slow SQL sustained contention: {cnt_2m} slow queries in 2m (max {max_2m}ms)")) }
    else { None }
}

pub fn backpressure_for_snapshot_with_project(snap: &Value, is_owner_interactive: bool, project_active_subagents: Option<usize>) -> BackpressureDecision {
    if is_owner_interactive { return BackpressureDecision::Allow; }
    let owned;
    let alerts = match snap["alerts"].as_array() { Some(a) => a.as_slice(), None => { owned = evaluate_alerts_and_pressure(snap).0; owned.as_slice() } };
    let defer_soft = project_active_subagents != Some(0);
    let mut hits: Vec<String> = alerts.iter().filter(|a| a["severity"] == "crit" && a["scope"].as_str().is_some_and(|sc| BP_HARD_SCOPES.contains(&sc))).map(|a| a["summary"].as_str().filter(|x| !x.is_empty()).unwrap_or_else(|| a["id"].as_str().unwrap_or("vitals")).into()).collect();
    if defer_soft { if let Some(db_hit) = recent_db_contention_summary(snap) { hits.push(db_hit); } }
    if hits.is_empty() { BackpressureDecision::Allow } else { BackpressureDecision::Defer { reason: format!("System backpressure (crit): {}", short(&hits.join("; "), 200)), retry_ms: 60_000 } }
}

pub fn backpressure_for_snapshot(snap: &Value, is_owner_interactive: bool) -> BackpressureDecision {
    backpressure_for_snapshot_with_project(snap, is_owner_interactive, None)
}

pub(super) fn format_vitals_brief(snap: &Value, p: PressureLevel, alerts: &[Value]) -> String {
    let mut parts = vec![format!("pressure={}", p.as_str())];
    if let Some(g) = snap["vm"]["disk"]["free_gb"].as_f64() { parts.push(format!("VM disk {g:.1}GB free ({:.0}%)", snap["vm"]["disk"]["used_pct"].as_f64().unwrap_or(0.0))); }
    if let Some(mb) = snap["vm"]["ram"]["avail_mb"].as_f64() { let u = snap["vm"]["ram"]["used_pct"].as_f64().unwrap_or(0.0); parts.push(if mb >= 1024.0 { format!("RAM {:.1}GB avail ({u:.0}%)", mb / 1024.0) } else { format!("RAM {mb:.0}MB avail ({u:.0}%)") }); }
    if let Some(l1) = snap["vm"]["cpu"]["load1"].as_f64() { parts.push(format!("load {l1:.2}/{}c", snap["vm"]["cpu"]["cores"].as_u64().unwrap_or(1))); }
    parts.push(format!("DB {:.1}MB (WAL {:.1}MB)", snap["db"]["db_mb"].as_f64().unwrap_or(0.0), snap["db"]["wal_mb"].as_f64().unwrap_or(0.0)));
    if let Some(n) = snap["nodes"].as_array().and_then(|a| a.iter().find(|n| n["seen_age_s"].as_i64().is_none_or(|x| x <= 600))) { if let Some(g) = n["disk"]["free_gb"].as_f64() { parts.push(format!("{} {g:.0}GB free{}", n["kind"].as_str().unwrap_or("node"), n["ram"]["used_pct"].as_f64().map(|u| format!(", {u:.0}% RAM")).unwrap_or_default())); } }
    if let Some(pm) = snap["quotas"]["providers"].as_object() {
        let mut qs: Vec<String> = Vec::new();
        for (k, v) in pm.iter().filter(|(_, v)| v["available"] != false) {
            if k.eq_ignore_ascii_case("antigravity") {
                if let Some(bs) = v["buckets"].as_array() {
                    let active: Vec<&Value> = bs.iter().filter(|x| x["disabled"] != true).collect();
                    let gem_min = active.iter().filter(|x| !crate::hive::model_routing::is_third_party_quota_bucket(x)).filter_map(|x| x["remaining_pct"].as_f64()).reduce(f64::min);
                    let tp_min = active.iter().filter(|x| crate::hive::model_routing::is_third_party_quota_bucket(x)).filter_map(|x| x["remaining_pct"].as_f64()).reduce(f64::min);
                    if let Some(r) = gem_min { qs.push(format!("agy:{r:.0}%")); }
                    if let Some(r) = tp_min { qs.push(format!("agy-3p:{r:.0}%")); }
                    if gem_min.is_some() || tp_min.is_some() { continue; }
                }
            }
            if let Some(r) = v["buckets"].as_array().and_then(|b| b.iter().filter(|x| x["disabled"] != true).filter_map(|x| x["remaining_pct"].as_f64()).reduce(f64::min)).or_else(|| v["remaining_pct"].as_f64()) {
                qs.push(format!("{}:{r:.0}%", if k == "antigravity" { "agy" } else { k.as_str() }));
            }
        }
        if !qs.is_empty() { parts.push(format!("Quotas {}", qs.join(" "))); }
    }
    if snap["sleep_window"]["in_sleep_window"] == true { parts.push(format!("Sleep {}", snap["sleep_window"]["window"].as_str().unwrap_or("active"))); }
    if !alerts.is_empty() { parts.push(format!("Alerts: {}", alerts.iter().take(2).filter_map(|a| a["summary"].as_str()).collect::<Vec<_>>().join("; "))); }
    let out = format!("[System Vitals | {}]", parts.join(" | "));
    if out.chars().count() > 400 { format!("{}…]", out.chars().take(398).collect::<String>()) } else { out }
}
