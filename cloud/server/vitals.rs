//! System Vitals: cross-host telemetry, pressure/alerting, backpressure, spin breaker, and closed-loop remediation.
use crate::{args, db::{now, Db}, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet, VecDeque}, path::{Path, PathBuf}, process::{Command, Stdio}, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PressureLevel { Ok, Warn, Crit }
impl PressureLevel { pub fn as_str(&self) -> &'static str { match self { Self::Ok => "ok", Self::Warn => "warn", Self::Crit => "crit" } } }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackpressureDecision { Allow, Defer { reason: String, retry_ms: i64 } }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacNodeInfo { pub id: String, pub name: String }
struct NodeHw { df: Option<f64>, dt: Option<f64>, ra: Option<f64>, rt: Option<f64>, rp: Option<f64>, cores: u64, l1: Option<f64>, lpc: Option<f64> }
fn node_hw(v: &Value) -> NodeHw {
    let (dt, ra, rt) = (v["disk"]["total_gb"].as_f64().or_else(|| v["disk_total_gb"].as_f64()), v["ram"]["avail_gb"].as_f64().or_else(|| v["ram_avail_gb"].as_f64()), v["ram"]["total_gb"].as_f64().or_else(|| v["ram_total_gb"].as_f64()));
    let df = v["disk"]["free_gb"].as_f64().or_else(|| v["disk_free_gb"].as_f64()).filter(|&g| !(g == 0.0 && dt == Some(0.0)));
    let rp = v["ram"]["used_pct"].as_f64().or_else(|| v["ram_used_pct"].as_f64()).or_else(|| match (ra, rt) { (Some(a), Some(t)) if t > 0.0 => Some(r1(((t - a) / t * 100.0).clamp(0.0, 100.0))), _ => None });
    let (cores, l1) = (v["cpu"]["cores"].as_u64().or_else(|| v["cpu_cores"].as_u64()).unwrap_or(0), v["cpu"]["load1"].as_f64().or_else(|| v["load1"].as_f64()));
    let lpc = v["cpu"]["load_per_cpu"].as_f64().or_else(|| match (l1, cores) { (Some(l), c) if c > 0 => Some(r2(l / c as f64)), _ => None });
    NodeHw { df, dt, ra, rt, rp, cores, l1, lpc }
}
#[derive(Default)]
pub struct VitalsCache {
    snapshot: Value, refreshed_at: i64, slow_http: VecDeque<(i64, u64, String)>, spin_history: HashMap<i64, VecDeque<i64>>, tripped_spins: HashMap<i64, String>,
    repo_cache: Value, repo_refreshed_at: i64, crit_since: HashMap<String, i64>, last_remediation_at: HashMap<String, i64>, last_db_prune_at: i64, last_state_clean_at: i64, last_disk_hygiene_at: i64,
}
const BP_HARD_SCOPES: &[&str] = &["vm_disk", "vm_ram", "db_wal"];
const DB_BP_WINDOW_MS: i64 = 120_000;
fn r1(v: f64) -> f64 { (v * 10.0).round() / 10.0 }
fn r2(v: f64) -> f64 { (v * 100.0).round() / 100.0 }
fn cmd_out(prog: &str, args: &[&str], dir: Option<&Path>, secs: u64) -> Option<String> {
    let mut c = Command::new(prog); c.args(args).stdin(Stdio::null()); if let Some(d) = dir { c.current_dir(d); }
    hive_protocol::run_timed_cmd(c, secs).ok().filter(|(ok, _, _)| *ok).map(|(_, out, _)| out)
}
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
    let cut = now_ms.saturating_sub(window_ms); hist.retain(|&t| t >= cut); hist.push_back(now_ms); hist.len() > limit
}
fn push_a(a: &mut Vec<Value>, p: &mut PressureLevel, id: impl Into<String>, sev: &'static str, sc: impl Into<String>, sum: impl Into<String>, act: impl Into<String>) {
    if sev == "crit" { *p = PressureLevel::Crit; } else if sev == "warn" && *p == PressureLevel::Ok { *p = PressureLevel::Warn; }
    a.push(json!({"id": id.into(), "severity": sev, "scope": sc.into(), "summary": sum.into(), "action": act.into()}));
}
fn chk_hi(a: &mut Vec<Value>, p: &mut PressureLevel, v: Option<f64>, w: f64, c: f64, meta: (&str, &str, &str, &str, &str)) {
    let (id, sc, lbl, u, act) = meta;
    if let Some(x) = v { if x >= c { push_a(a, p, id, "crit", sc, format!("{lbl} critical: {x:.1}{u}"), act); } else if x >= w { push_a(a, p, id, "warn", sc, format!("{lbl} high: {x:.1}{u}"), act); } }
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
    } else { chk(name, name, false, e["remaining_pct"].as_f64(), false); }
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
    a.sort_by_key(|x| if x["severity"] == "crit" { 0u8 } else { 1u8 }); (a, p)
}
/// Evaluates active, sustained DB latency contention within the last 2 minutes (separate from
/// 15-minute max alerting so a single transient write lock never freezes dispatch for 15 minutes).
pub fn recent_db_contention_summary(snap: &Value) -> Option<String> {
    let ss = &snap["db"]["slow_sql"];
    if !ss.is_object() { return None; }
    let now_ms = snap["collected_at"].as_i64().filter(|&t| t > 0).unwrap_or_else(now);
    let cut = now_ms.saturating_sub(DB_BP_WINDOW_MS);
    let (mut cnt_2m, mut crit_2m, mut max_2m) = (0usize, 0usize, 0u64);
    let mut saw_ts = false;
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
    if crit_2m >= 2 {
        Some(format!("DB slow SQL sustained contention: {crit_2m} critical queries in 2m (max {max_2m}ms)"))
    } else if cnt_2m >= 3 && max_2m >= 3000 {
        Some(format!("DB slow SQL sustained contention: {cnt_2m} slow queries in 2m (max {max_2m}ms)"))
    } else {
        None
    }
}
pub fn backpressure_for_snapshot_with_project(snap: &Value, is_owner_interactive: bool, project_active_subagents: Option<usize>) -> BackpressureDecision {
    if is_owner_interactive { return BackpressureDecision::Allow; }
    let owned;
    let alerts = match snap["alerts"].as_array() { Some(a) => a.as_slice(), None => { owned = evaluate_alerts_and_pressure(snap).0; owned.as_slice() } };
    let defer_soft = project_active_subagents != Some(0);
    let mut hits: Vec<String> = alerts.iter().filter(|a| a["severity"] == "crit" && a["scope"].as_str().is_some_and(|sc| BP_HARD_SCOPES.contains(&sc))).map(|a| a["summary"].as_str().filter(|x| !x.is_empty()).unwrap_or_else(|| a["id"].as_str().unwrap_or("vitals")).into()).collect();
    // Hard resource stops (disk/RAM/WAL) always defer; sustained DB latency contention defers busy projects
    // without starving quiet 0-active projects. VM CPU load stays visible in alerts without freezing API-bound LLM spawns.
    if defer_soft { if let Some(db_hit) = recent_db_contention_summary(snap) { hits.push(db_hit); } }
    if hits.is_empty() { BackpressureDecision::Allow } else { BackpressureDecision::Defer { reason: format!("System backpressure (crit): {}", short(&hits.join("; "), 200)), retry_ms: 60_000 } }
}
pub fn backpressure_for_snapshot(snap: &Value, is_owner_interactive: bool) -> BackpressureDecision {
    backpressure_for_snapshot_with_project(snap, is_owner_interactive, None)
}
const SLEEP_HEARTBEAT_GRACE_MS: i64 = 45_000;
const SLEEP_VITALS_GRACE_MS: i64 = 30_000;

fn is_stale_sleep_flag(n: &Value) -> bool {
    let power_at = n["power_at"].as_i64().unwrap_or(0);
    if power_at <= 0 || n["online"].as_bool() != Some(true) || n["stale"] == true || n["clamshell_closed"].as_bool() == Some(true) {
        return false;
    }
    if n["seen_age_s"].as_i64().is_some_and(|a| a > 90) {
        return false;
    }
    let seen = n["seen"].as_i64().unwrap_or(0);
    let vitals_at = n["vitals_collected_at"].as_i64().unwrap_or(0);
    (vitals_at > 0 && vitals_at >= power_at.saturating_add(SLEEP_VITALS_GRACE_MS))
        || (seen > 0 && seen >= power_at.saturating_add(SLEEP_HEARTBEAT_GRACE_MS))
}

fn mac_gate_reason(n: &Value, hw: &NodeHw, failover: bool) -> Option<(u8, String)> {
    let power = n["power"].as_str().map(|p| p.trim().to_ascii_lowercase()).unwrap_or_default();
    if power == "sleeping" && !is_stale_sleep_flag(n) { return Some((1, "Mac is sleeping".into())); }
    if n["online"].as_bool() != Some(true) || n["stale"] == true || power == "offline" { return Some((0, "No online Mac node".into())); }
    if let Some(age) = n["seen_age_s"].as_i64().filter(|&a| a > 90) { return Some((0, format!("No online Mac node (last seen {age}s ago)"))); }
    if n["clamshell_closed"].as_bool() == Some(true) { return Some((2, "Mac clamshell closed".into())); }
    let ((batt_min, disk_min), ps) = (if failover { (20, 15.0) } else { (30, 20.0) }, n["power_source"].as_str().map(str::trim).unwrap_or(""));
    let batt = n["battery_pct"].as_u64().or_else(|| n["battery_pct"].as_f64().filter(|v| v.is_finite() && *v >= 0.0).map(|v| v.round().clamp(0.0, 100.0) as u64));
    if !matches!(ps.to_ascii_lowercase().as_str(), "ac power" | "ac") {
        if let Some(pct) = batt.filter(|&p| p < batt_min) { return Some((3, format!("Mac on low battery ({pct}%)"))); }
        if !failover && batt.is_none() && !ps.is_empty() { return Some((3, format!("Mac on {ps} with unknown battery"))); }
    }
    if let Some(g) = hw.df.filter(|&g| g < disk_min) { return Some((4, format!("Mac disk free low ({g:.1}GB < {disk_min:.0}GB)"))); }
    if failover { return None; }
    if let Some(a) = hw.ra { if a < 4.0 { return Some((5, format!("Mac RAM low ({a:.1}GB avail < 4GB)"))); } }
    else if let Some(u) = hw.rp.filter(|&u| u >= 85.0) { return Some((5, format!("Mac RAM high ({u:.0}% >= 85%)"))); }
    if let Some(l) = hw.lpc.filter(|&l| l >= 1.5) { return Some((6, format!("Mac CPU load high ({l:.2}/cpu >= 1.5)"))); }
    n["heavy_jobs_total"].as_u64().filter(|&j| j >= 4).map(|j| (6, format!("Mac busy ({j} heavy jobs >= 4)")))
}
pub fn evaluate_mac_compute_eligibility(nodes_vitals: &[Value]) -> Result<MacNodeInfo, String> {
    let (mut ok, mut rej) = (Vec::new(), None::<(u8, String)>);
    for n in nodes_vitals.iter().filter(|n| n["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("mac"))) {
        let hw = node_hw(n);
        if let Some(r) = mac_gate_reason(n, &hw, false) { if rej.as_ref().is_none_or(|c| r.0 > c.0) { rej = Some(r); } continue; }
        let id = n["id"].as_str().map(str::trim).filter(|x| !x.is_empty()).unwrap_or("mac").to_string();
        let name = n["name"].as_str().map(str::trim).filter(|x| !x.is_empty()).unwrap_or(&id).to_string();
        ok.push((MacNodeInfo { id, name }, hw.df, hw.lpc.unwrap_or(0.0), n["heavy_jobs_total"].as_u64().unwrap_or(0)));
    }
    if ok.is_empty() { return Err(rej.map(|(_, r)| r).unwrap_or_else(|| "No online Mac node".into())); }
    ok.sort_by(|a, b| b.1.is_some().cmp(&a.1.is_some()).then_with(|| b.1.unwrap_or(0.0).total_cmp(&a.1.unwrap_or(0.0))).then_with(|| a.2.total_cmp(&b.2)).then_with(|| a.3.cmp(&b.3)).then_with(|| a.0.id.cmp(&b.0.id)));
    Ok(ok.swap_remove(0).0)
}
pub fn mac_compute_failover_reason(nodes_vitals: &[Value]) -> Option<String> {
    let (mut saw, mut rej): (bool, Option<(u8, String)>) = (false, None);
    for n in nodes_vitals.iter().filter(|n| n["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("mac"))) {
        saw = true;
        match mac_gate_reason(n, &node_hw(n), true) { None => return None, Some(r) if rej.as_ref().is_none_or(|c| r.0 > c.0) => rej = Some(r), Some(_) => {} }
    }
    if !saw { Some("No online Mac node".into()) } else { rej.map(|(_, r)| r) }
}
fn has_token(hay: &str, needle: &str) -> bool {
    let (hb, nb, w) = (hay.as_bytes(), needle.as_bytes(), |b: u8| b.is_ascii_alphanumeric() || b == b'_');
    hay.match_indices(needle).any(|(p, _)| (p == 0 || !w(hb[p - 1])) && (p + nb.len() == hb.len() || !w(hb[p + nb.len()])))
}
pub fn is_compute_heavy_hint(title: &str, prompt: &str, verify_cmd: &str) -> bool {
    const MARKERS: &[&str] = &["cargo", "rustc", "swiftc", "swift build", "swift test", "swift package", "xcodebuild", "npm run build", "npm test", "npm run test", "pnpm build", "pnpm run build", "yarn build", "bun run build", "pytest", "package.sh", "cmake", "gradle", "gradlew", "bazel", "docker build", "docker compose build", "go build", "go test", "mvn package", "mvn test", "mvn compile", "mvn install", "makefile"];
    const MAKE_TARGETS: &[&str] = &["run make", "execute make", "make all", "make build", "make test", "make check", "make clean", "make release", "make install", "make dist", "make bench", "make lint", "make dmg", "make app"];
    if verify_cmd.to_ascii_lowercase().split([';', '|', '&', '\n']).any(|seg| seg.split_whitespace().map(|t| t.trim_matches(|c| matches!(c, '(' | ')' | '\'' | '"'))).find(|t| !t.is_empty() && (!t.contains('=') || t.starts_with('-')) && !matches!(t.rsplit('/').next().unwrap_or(t), "env" | "sudo" | "time" | "nice" | "nohup" | "exec")).is_some_and(|t| matches!(t.rsplit('/').next().unwrap_or(t), "make" | "gmake"))) { return true; }
    [verify_cmd, title, prompt].into_iter().enumerate().any(|(i, raw)| {
        let t = raw.split_whitespace().map(str::to_ascii_lowercase).collect::<Vec<_>>().join(" ");
        !t.is_empty() && (MARKERS.iter().any(|m| has_token(&t, m)) || (i > 0 && (t == "make" || t == "gmake" || t.contains("`make`") || t.contains("`make ") || MAKE_TARGETS.iter().any(|p| has_token(&t, p)) || ["make -j", "make -c", "make -f"].iter().any(|f| t.match_indices(f).any(|(p, _)| p == 0 || !(t.as_bytes()[p - 1].is_ascii_alphanumeric() || t.as_bytes()[p - 1] == b'_'))))))
    })
}
fn format_vitals_brief(snap: &Value, p: PressureLevel, alerts: &[Value]) -> String {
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
    let out = format!("[System Vitals | {}]", parts.join(" | ")); if out.chars().count() > 400 { format!("{}…]", out.chars().take(398).collect::<String>()) } else { out }
}
fn probe_vm(hive: &Hive) -> Value {
    let aw = hive.running.lock().unwrap().len().max(hive.db.get("select count(*) as n from agents where status='working'", &[]).and_then(|r| r["n"].as_u64()).unwrap_or(0) as usize);
    if hive.is_stub() { return json!({"disk": {}, "ram": {}, "cpu": {}, "heavy_jobs": [], "agy_home_count": 0, "active_workers": aw}); }
    let tgt = if hive.state.exists() { hive.state.to_string_lossy().into_owned() } else { "/".into() };
    let mut disk = cmd_out("df", &["-kP", &tgt], None, 2).and_then(|o| { let c: Vec<&str> = o.lines().rev().find(|l| !l.trim().is_empty())?.split_whitespace().collect(); let (tk, ak) = (c.get(1)?.parse::<f64>().ok()?, c.get(3)?.parse::<f64>().ok()?); let up = c.get(4)?.trim_end_matches('%').parse::<f64>().unwrap_or_else(|_| if tk > 0.0 { ((tk - ak) / tk * 100.0).clamp(0.0, 100.0) } else { 0.0 }); Some(json!({"free_gb": r1(ak / 1_048_576.0), "total_gb": r1(tk / 1_048_576.0), "used_pct": r1(up)})) }).unwrap_or_else(|| json!({}));
    if let Some(pct) = cmd_out("df", &[if cfg!(target_os = "macos") { "-i" } else { "-iP" }, &tgt], None, 2).and_then(|o| o.lines().rev().find(|l| !l.trim().is_empty())?.split_whitespace().rev().find(|t| t.ends_with('%'))?.trim_end_matches('%').parse::<f64>().ok()) { disk["inode_used_pct"] = json!(r1(pct)); }
    let ram = if let Ok(mi) = std::fs::read_to_string("/proc/meminfo") {
        let kb = |k: &str| mi.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok());
        let (t, av) = (kb("MemTotal:").unwrap_or(0.0), kb("MemAvailable:").unwrap_or_else(|| kb("MemFree:").unwrap_or(0.0) + kb("Buffers:").unwrap_or(0.0) + kb("Cached:").unwrap_or(0.0)));
        if t > 0.0 { json!({"total_mb": (t / 1024.0).round() as u64, "avail_mb": (av / 1024.0).round() as u64, "used_pct": r1(((t - av) / t * 100.0).clamp(0.0, 100.0))}) } else { json!({}) }
    } else if let Some(tb) = cmd_out("/usr/sbin/sysctl", &["-n", "hw.memsize"], None, 2).and_then(|o| o.trim().parse::<u64>().ok()).filter(|&b| b > 0) {
        let (tmb, vm) = (tb as f64 / 1_048_576.0, cmd_out("/usr/bin/vm_stat", &[], None, 2).unwrap_or_default());
        let pg = vm.lines().next().and_then(|l| l.split("page size of ").nth(1)?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(16_384);
        let pgs: u64 = vm.lines().map(str::trim).filter(|t| ["Pages free:", "Pages inactive:", "Pages speculative:"].iter().any(|p| t.starts_with(p))).filter_map(|t| t.split_once(':')?.1.trim().trim_end_matches('.').parse::<u64>().ok()).sum();
        let amb = ((pgs as f64 * pg as f64) / 1_048_576.0).min(tmb);
        json!({"total_mb": tmb.round() as u64, "avail_mb": amb.round() as u64, "used_pct": r1(((tmb - amb) / tmb * 100.0).clamp(0.0, 100.0))})
    } else { json!({}) };
    let cores = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1).max(1);
    let l1 = std::fs::read_to_string("/proc/loadavg").ok().and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()).or_else(|| cmd_out("/usr/sbin/sysctl", &["-n", "vm.loadavg"], None, 2).and_then(|o| o.trim().trim_matches(|c| matches!(c, '{' | '}' | ' ')).split_whitespace().next()?.parse::<f64>().ok()));
    let mut jobs: Vec<(f64, Value)> = cmd_out("ps", &["-eo", "pid,pcpu,pmem,comm"], None, 2).unwrap_or_default().lines().skip(1).filter_map(|l| { let mut it = l.split_whitespace(); let (pid, pc, pm, cmd) = (it.next()?.parse::<u32>().ok()?, it.next()?.parse::<f64>().ok()?, it.next()?.parse::<f64>().ok()?, it.next()?.rsplit('/').next()?); (pc >= 5.0 || pm >= 3.0).then(|| (pc + pm, json!({"pid": pid, "cpu_pct": r1(pc), "mem_pct": r1(pm), "cmd": short(cmd, 48)}))) }).collect();
    jobs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let agy = std::fs::read_dir(&hive.state).into_iter().flatten().flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("agy-home-") && n != "agy-home-pool")).count();
    json!({"disk": disk, "ram": ram, "cpu": match l1 { Some(v) => json!({"cores": cores, "load1": r2(v), "load_per_cpu": r2(v / cores as f64)}), None => json!({"cores": cores}) }, "heavy_jobs": jobs.into_iter().take(5).map(|(_, v)| v).collect::<Vec<_>>(), "agy_home_count": agy, "active_workers": aw, "warm_pool": hive.warm_pool.stats()})
}
fn node_vitals_entry(r: &Value, ts: i64) -> Option<Value> {
    let meta = serde_json::from_str::<Value>(&s(&r["meta"])).ok()?;
    let mv = Value::Object(meta["vitals"].as_object()?.clone());
    let (seen, hw, power) = (r["seen"].as_i64().unwrap_or(0), node_hw(&mv), meta["power"].as_str().or_else(|| mv["power"].as_str()));
    Some(json!({"id": r["id"], "kind": r["kind"], "name": r["name"], "seen": seen, "seen_age_s": (ts - seen).max(0) / 1000, "online": crate::hive::node_online(r), "power": power, "power_at": meta["power_at"], "vitals_collected_at": mv["collected_at"], "disk": {"free_gb": hw.df, "total_gb": hw.dt, "used_pct": mv["disk"]["used_pct"].as_f64().or_else(|| mv["disk_used_pct"].as_f64()), "inode_used_pct": mv["disk"]["inode_used_pct"].as_f64().or_else(|| mv["inode_pct"].as_f64())}, "ram": {"avail_gb": hw.ra, "total_gb": hw.rt, "used_pct": hw.rp}, "cpu": {"cores": hw.cores, "load1": hw.l1, "load_per_cpu": hw.lpc}, "battery_pct": mv["battery_pct"], "power_source": mv["power_source"], "clamshell_closed": mv["clamshell_closed"], "heavy_jobs": mv["heavy_jobs"], "heavy_jobs_total": mv["heavy_jobs_total"]}))
}
fn collect_nodes_vitals(db: &Db, ts: i64) -> Vec<Value> {
    db.all("select id, kind, coalesce(display_name, name) as name, seen, meta from nodes order by seen desc limit 16", &[]).into_iter().filter_map(|r| node_vitals_entry(&r, ts)).collect()
}
fn read_egress_and_sleep(hive: &Hive, is_stub: bool, now_sec: i64) -> (Value, Value) {
    let default_tz = hive.owner_timezone_info().map(|(_, off, _)| i64::from(off)).unwrap_or(0);
    let mut egress = json!({});
    if !is_stub {
        let mut ep: Vec<PathBuf> = std::env::var("HIVE_EGRESS_STATE_PATH").ok().into_iter().flat_map(|v| v.split(':').map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).collect::<Vec<_>>()).collect();
        ep.push(hive.state.join("egress-state.json"));
        if let Some(mut v) = ep.into_iter().find_map(|p| std::fs::read_to_string(p).ok().and_then(|r| serde_json::from_str::<Value>(&r).ok()).filter(Value::is_object)) {
            if v["used_pct"].as_f64().is_none() { if let (Some(u), Some(c)) = (v["used_gb"].as_f64().or_else(|| v["egress_gb"].as_f64()).or_else(|| v["egress_bytes"].as_f64().map(|b| b / 1_073_741_824.0)), v["cap_gb"].as_f64().or_else(|| v["limit_gb"].as_f64()).or_else(|| v["cap_bytes"].as_f64().map(|b| b / 1_073_741_824.0))) { if c > 0.0 { v["used_pct"] = json!(r1((u / c * 100.0).clamp(0.0, 100.0))); } } }
            egress = v;
        }
        let mut sp: Vec<PathBuf> = std::env::var("HIVE_SLEEP_POLICY_PATH").ok().filter(|v| !v.is_empty()).map(PathBuf::from).into_iter().collect();
        if let Ok(h) = std::env::var("HOME") { if !h.is_empty() { sp.push(PathBuf::from(h).join(".config/hive/sleep-policy.json")); } }
        if let Some(raw) = sp.into_iter().find_map(|p| std::fs::read_to_string(p).ok()) { return (egress, parse_sleep_window_policy_with_tz(&raw, now_sec, default_tz)); }
    }
    let sleep = hive.db.get("select data_json from objects where status not in ('deleted','archived') and (kind='sleep_policy' or scope='sleep_policy' or lower(scope) like '%sleep%') order by updated desc, id desc limit 1", &[]).map(|r| parse_sleep_window_policy_with_tz(&s(&r["data_json"]), now_sec, default_tz)).unwrap_or_else(|| json!({"enabled": false, "in_sleep_window": false}));
    (egress, sleep)
}
fn collect_repo_and_ci(hive: &Hive, ts: i64) -> (Value, Value) {
    let Some(repo) = hive.repo.as_deref().filter(|_| !hive.is_stub()) else { return (json!({}), json!({})); };
    { let g = hive.vitals.lock().unwrap(); if g.repo_refreshed_at > 0 && ts - g.repo_refreshed_at < 300_000 && g.repo_cache.is_object() { return (g.repo_cache["repo"].clone(), g.repo_cache["ci"].clone()); } }
    let (head, behind, dirty) = (crate::vm::head_sha(repo), cmd_out("git", &["rev-list", "--count", "HEAD..origin/main"], Some(repo), 3).and_then(|o| o.trim().parse::<i64>().ok()).unwrap_or(0), cmd_out("git", &["status", "--porcelain", "-uno"], Some(repo), 3).is_some_and(|o| !o.trim().is_empty()));
    let (tmt, emt) = (std::fs::metadata(repo.join("target/release/hive-server")).and_then(|m| m.modified()).ok(), std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()));
    let (hsec, bsec) = (cmd_out("git", &["log", "-1", "--format=%ct"], Some(repo), 3).and_then(|o| o.trim().parse::<u64>().ok()), tmt.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()));
    let bin_stale = match (tmt, emt) { (Some(t), Some(e)) if t > e => true, _ => matches!((hsec, bsec), (Some(h), Some(b)) if h > b + 60) };
    let ci = cmd_out("gh", &["run", "list", "--limit", "1", "--json", "conclusion,status,name,headSha"], Some(repo), 4).and_then(|o| serde_json::from_str::<Value>(&o).ok()).and_then(|v| v.as_array()?.first().cloned()).map(|r| { let c = s(&r["conclusion"]).to_ascii_lowercase(); json!({"status": if !c.is_empty() { c } else { s(&r["status"]).to_ascii_lowercase() }, "name": r["name"], "head_sha": r["headSha"]}) }).unwrap_or_else(|| json!({}));
    let mut g = hive.vitals.lock().unwrap(); g.repo_cache = json!({"repo": {"head": head, "behind_main": behind, "dirty": dirty, "bin_stale": bin_stale}, "ci": ci}); g.repo_refreshed_at = ts;
    (g.repo_cache["repo"].clone(), g.repo_cache["ci"].clone())
}
impl Hive {
    pub fn record_slow_http(&self, ms: u64, label: &str) { if let Ok(mut g) = self.vitals.lock() { if g.slow_http.len() >= 64 { g.slow_http.pop_front(); } g.slow_http.push_back((now(), ms, short(label, 120))); } }
    pub fn collect_vitals(&self) -> Value {
        let ts = now(); let fmb = |f: &str| std::fs::metadata(self.state.join(f)).map(|m| r2(m.len() as f64 / 1_048_576.0)).unwrap_or(0.0);
        let (pc, ps, fc) = self.db.get("select (select page_count from pragma_page_count) as pc, (select page_size from pragma_page_size) as ps, (select freelist_count from pragma_freelist_count) as fc", &[]).map(|r| (r["pc"].as_i64().unwrap_or(0), r["ps"].as_i64().unwrap_or(4096), r["fc"].as_i64().unwrap_or(0))).unwrap_or((0, 4096, 0));
        let (cut, mut hc, mut hmax, mut hrec) = (ts.saturating_sub(900_000), 0usize, 0u64, Vec::new());
        if let Ok(g) = self.vitals.lock() { for (at, ms, lbl) in g.slow_http.iter().rev().filter(|(at, _, _)| *at >= cut) { hc += 1; hmax = hmax.max(*ms); if hrec.len() < 12 { hrec.push(json!({"at": at, "ms": ms, "label": lbl})); } } }
        let apr = self.db.get("select count(*) as n, min(at) as oldest from approvals where status='pending'", &[]).unwrap_or_else(|| json!({}));
        let (pend, oldest_m) = (apr["n"].as_u64().unwrap_or(0), if apr["n"].as_u64().unwrap_or(0) > 0 { apr["oldest"].as_i64().filter(|&a| a > 0).map(|a| r1((ts - a).max(0) as f64 / 60_000.0)).unwrap_or(0.0) } else { 0.0 });
        let qrows = self.db.all("select id, title, status, data_json from objects where status not in ('deleted','archived') and (lower(kind) in ('compute_quota','gpu_quota') or lower(scope) like 'compute_quota%' or lower(scope) like 'gpu_quota%') order by updated desc limit 8", &[]);
        let compute_quota = if qrows.is_empty() { json!({}) } else { let (mut low, mut items) = (false, Vec::new()); for r in qrows { let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(Value::Null); let rem = d["remaining_units"].as_f64().or_else(|| d["remaining_pct"].as_f64()).or_else(|| d["compute_units"].as_f64()); if d["low_quota"] == true || rem.is_some_and(|c| c < 15.0) { low = true; } items.push(json!({"id": r["id"], "title": r["title"], "status": r["status"], "remaining": rem, "provider": d["provider"], "resource": d["resource"].as_str().or_else(|| d["gpu"].as_str())})); } json!({"low_quota": low, "items": items}) };
        let ((egress, sleep_window), (repo, ci)) = (read_egress_and_sleep(self, self.is_stub(), ts / 1000), collect_repo_and_ci(self, ts));
        let (drift_agents, excess_working, missing_working) = self.vitals_subagent_parity_counts();
        let mut snap = json!({"collected_at": ts, "vm": probe_vm(self), "db": {"db_mb": fmb("hive.db"), "wal_mb": fmb("hive.db-wal"), "shm_mb": fmb("hive.db-shm"), "page_count": pc, "freelist_pages": fc, "freelist_mb": r2((fc.max(0) as f64 * ps.max(0) as f64) / 1_048_576.0), "slow_sql": self.db.slow_sql_stats()}, "http": {"slow_http": {"count_15m": hc, "max_ms_15m": hmax, "recent": hrec}}, "nodes": collect_nodes_vitals(&self.db, ts), "quotas": crate::hive::quotas::provider_quotas(self, false), "approvals": {"pending": pend, "oldest_age_mins": oldest_m}, "egress": egress, "sleep_window": sleep_window, "compute_quota": compute_quota, "repo": repo, "ci": ci, "subagent_parity": {"drift_agents": drift_agents, "excess_working": excess_working, "missing_working": missing_working}});
        let (alerts, pressure) = evaluate_alerts_and_pressure(&snap);
        snap["brief"] = json!(format_vitals_brief(&snap, pressure, &alerts)); snap["pressure"] = json!(pressure.as_str()); snap["alerts"] = json!(alerts); snap
    }
    pub fn refresh_vitals(&self) -> Value { let snap = self.collect_vitals(); let mut g = self.vitals.lock().unwrap(); g.snapshot = snap.clone(); g.refreshed_at = now(); snap }
    pub fn vitals_snapshot(&self, refresh: bool) -> Value { if !refresh { let g = self.vitals.lock().unwrap(); if g.refreshed_at > 0 && now() - g.refreshed_at < 20_000 && g.snapshot.is_object() { return g.snapshot.clone(); } } self.refresh_vitals() }
    pub fn vitals_brief_line(&self) -> String { let snap = self.vitals_snapshot(false); snap["brief"].as_str().filter(|b| !b.is_empty()).map(String::from).unwrap_or_else(|| { let (a, p) = evaluate_alerts_and_pressure(&snap); format_vitals_brief(&snap, p, &a) }) }
    pub fn vitals_alerts(&self) -> Value { match self.vitals_snapshot(false)["alerts"].clone() { Value::Array(a) => Value::Array(a), _ => json!([]) } }
    pub fn vitals_alerts_only_brief(&self) -> String {
        let snap = self.vitals_snapshot(false); let alerts = snap["alerts"].as_array().cloned().unwrap_or_default(); if alerts.is_empty() { return String::new(); }
        let items: Vec<String> = alerts.iter().take(6).map(|a| { let (sv, sm, ac) = (a["severity"].as_str().unwrap_or("warn").to_ascii_uppercase(), a["summary"].as_str().unwrap_or(""), a["action"].as_str().unwrap_or("")); if ac.is_empty() { format!("[{sv}] {sm}") } else { format!("[{sv}] {sm} -> {ac}") } }).collect();
        format!("[SYSTEM VITALS ALERT (pressure={}): {}]", snap["pressure"].as_str().unwrap_or("warn"), short(&items.join(" | "), 600))
    }
    pub(crate) fn project_active_subagents(&self, project: &str) -> Option<usize> {
        let canon = crate::hive::project_lead::canonical_project_slug(self, project);
        if canon.is_empty() { return None; }
        let (c, title, path) = crate::hive::project_lead::project_aliases(self, &canon);
        let n = self.db.get(
            "select count(*) as n from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and (coalesce(a.role,'')='subagent' or cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)>0) and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working') and (lower(trim(coalesce(t.project,'')))=lower(?1) or (?2!='' and lower(trim(coalesce(t.project,'')))=lower(?2)) or (?3!='' and lower(rtrim(trim(coalesce(t.project,'')),'/'))=lower(?3)))",
            args!(c.as_str(), title.as_str(), path.as_str()),
        ).and_then(|r| r["n"].as_u64()).unwrap_or(0) as usize;
        Some(n)
    }
    pub fn backpressure_decision(&self, is_owner_interactive: bool) -> BackpressureDecision {
        if is_owner_interactive || self.is_stub() { BackpressureDecision::Allow } else { backpressure_for_snapshot(&self.vitals_snapshot(false), false) }
    }
    pub fn backpressure_decision_for_project(&self, is_owner_interactive: bool, project: &str) -> BackpressureDecision {
        if is_owner_interactive || self.is_stub() { return BackpressureDecision::Allow; }
        let snap = self.vitals_snapshot(false);
        let active = self.project_active_subagents(project);
        backpressure_for_snapshot_with_project(&snap, false, active)
    }
    fn mac_nodes_for_compute(&self) -> Vec<Value> {
        let (ts, snap) = (now(), self.vitals_snapshot(false));
        let mut nodes: Vec<Value> = snap["nodes"].as_array().cloned().unwrap_or_default().into_iter().filter(|n| n["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("mac"))).collect();
        let mut by_id: HashMap<String, usize> = nodes.iter().enumerate().map(|(i, n)| (s(&n["id"]), i)).collect();
        for r in self.db.all("select id, kind, coalesce(display_name, name) as name, seen, meta from nodes where lower(kind)='mac' order by seen desc limit 16", &[]) {
            let (id, seen, meta) = (s(&r["id"]), r["seen"].as_i64().unwrap_or(0), serde_json::from_str::<Value>(&s(&r["meta"])).unwrap_or(Value::Null));
            let (power, age, online) = (meta["power"].as_str().or_else(|| meta["vitals"]["power"].as_str()), (ts - seen).max(0) / 1000, crate::hive::node_online(&r));
            if let Some(&idx) = by_id.get(&id) {
                nodes[idx]["power"] = power.map(|p| json!(p)).unwrap_or(Value::Null);
                nodes[idx]["power_at"] = meta["power_at"].clone();
                nodes[idx]["seen"] = json!(seen);
                nodes[idx]["vitals_collected_at"] = meta["vitals"]["collected_at"].clone();
                nodes[idx]["online"] = json!(online);
                nodes[idx]["seen_age_s"] = json!(age);
            } else {
                by_id.insert(id, nodes.len());
                nodes.push(node_vitals_entry(&r, ts).unwrap_or_else(|| json!({"id": r["id"], "kind": r["kind"], "name": r["name"], "seen": seen, "seen_age_s": age, "online": online, "power": power, "power_at": meta["power_at"], "vitals_collected_at": meta["vitals"]["collected_at"], "clamshell_closed": meta["vitals"]["clamshell_closed"]})));
            }
        }
        nodes
    }
    pub fn mac_compute_eligible(&self) -> Result<MacNodeInfo, String> { evaluate_mac_compute_eligibility(&self.mac_nodes_for_compute()) }
    pub fn mac_failover_reason(&self) -> Option<String> { mac_compute_failover_reason(&self.mac_nodes_for_compute()) }
    /// Restores unstarted (`agent_id=0`) tasks that were auto-failed-over from Mac to VM once Mac is awake & eligible again.
    pub(crate) fn restore_mac_tasks_on_wake(self: &Arc<Self>) -> Vec<i64> {
        let rows = self.db.all(
            "select t.id, r.context from tasks t join requests r on r.id=t.request_id \
             where t.status in ('waiting_on','queued','open') and coalesce(t.agent_id,0)=0 \
               and coalesce(t.mode,'worker')!='checklist' and instr(coalesce(r.context,''), 'failover_from')>0 order by t.id",
            &[],
        );
        if rows.is_empty() || self.mac_compute_eligible().is_err() { return Vec::new(); }
        let mut restored = Vec::new();
        for r in rows {
            let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(Value::Null);
            if s(&ctx["failover_from"]).eq_ignore_ascii_case("mac") && s(&ctx["execution_target"]).eq_ignore_ascii_case("vm") {
                let tid = r["id"].as_i64().unwrap_or(0);
                if tid > 0 && self.handoff_task_node(tid, "mac", "Mac is awake — restored unstarted task to Mac").is_ok() {
                    restored.push(tid);
                }
            }
        }
        restored
    }
    pub fn is_spin_breaker_tripped(&self, task_id: i64) -> Option<String> {
        if task_id <= 0 { return None; }
        self.vitals.lock().unwrap().tripped_spins.get(&task_id).cloned()
    }
    fn spin_breaker_limit(&self, task_id: i64) -> usize {
        let is_lead = self.db.get(
            "select 1 from projects p join tasks t on t.id=?1 where p.lead_task_id=t.id or (coalesce(p.lead_agent_id,0)>0 and p.lead_agent_id=coalesce(t.agent_id,0)) limit 1",
            args!(task_id),
        ).is_some() || self.session_subagent_pool_counts(task_id).total_running() > 0;
        if is_lead { 24 } else { 12 }
    }
    pub fn check_spin_breaker(&self, task_id: i64) -> Result<(), String> {
        if task_id <= 0 { return Ok(()); }
        let limit = self.spin_breaker_limit(task_id);
        let (mut g, ts) = (self.vitals.lock().unwrap(), now());
        if let Some(r) = g.tripped_spins.get(&task_id) { return Err(r.clone()); }
        if g.spin_history.len() > 256 { g.spin_history.retain(|_, q| q.back().is_some_and(|&t| ts - t <= 600_000)); }
        if record_spin_attempt(g.spin_history.entry(task_id).or_default(), ts, 600_000, limit) {
            let r = "Paused automatically: too many rapid automated turns within 10 minutes.".to_string();
            g.tripped_spins.insert(task_id, r.clone());
            return Err(r);
        }
        Ok(())
    }
    pub fn reset_spin_breaker(&self, task_id: i64) { let mut g = self.vitals.lock().unwrap(); g.spin_history.remove(&task_id); g.tripped_spins.remove(&task_id); }
    pub fn trip_spin_breaker(self: &Arc<Self>, agent: i64, task_id: i64, reason: &str) {
        let (ts, why) = (now(), if reason.trim().is_empty() { "Paused automatically: too many rapid automated turns within 10 minutes." } else { reason.trim() });
        if task_id > 0 { self.vitals.lock().unwrap().tripped_spins.insert(task_id, why.into()); self.db.run("update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need='Inspect spin loop or reply to reset circuit breaker.', progress=?, updated=? where id=? and status not in ('done','dropped')", args!(why, format!("Paused by spin breaker: {}", short(why, 120)), ts, task_id)); }
        if agent > 0 { self.bump_runner_epoch(agent); self.kill_running(agent); self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent)); }
        if task_id > 0 && self.is_subagent_task(agent, task_id) {
            self.demote_assigned_target_tasks(task_id, ts);
            let need = "Inspect spin loop, reconfigure, or drop subagent.";
            if self.assignments.try_lock().is_ok() {
                self.notify_parent_subagent_paused(task_id, "error", why, need);
            } else {
                let (me, why_s) = (self.clone(), why.to_string());
                std::thread::spawn(move || me.notify_parent_subagent_paused(task_id, "error", &why_s, need));
            }
        }
        self.log(agent, task_id, 0, "hive", &format!("Spin breaker tripped: {why}")); self.bump();
    }
    pub fn maybe_run_closed_loop_remediation(self: &Arc<Self>) {
        let (snap, ts) = (self.vitals_snapshot(false), now());
        if snap["subagent_parity"]["drift_agents"].as_i64().unwrap_or(0) > 0 {
            self.reconcile_statuses();
            self.demote_stale_working_tasks();
            self.log(0, 0, 0, "hive", "Vitals auto-remediation reconciled subagent parity drift.");
        }
        if self.is_stub() { return; }
        let (wal, fl, fg, ah) = (snap["db"]["wal_mb"].as_f64().unwrap_or(0.0), snap["db"]["freelist_mb"].as_f64().unwrap_or(0.0), snap["vm"]["disk"]["free_gb"].as_f64(), snap["vm"]["agy_home_count"].as_u64().unwrap_or(0));
        let (dp, dc, dh) = { let mut g = self.vitals.lock().unwrap(); let p = (wal >= 40.0 || fl >= 80.0) && ts - g.last_db_prune_at >= 300_000; if p { g.last_db_prune_at = ts; } let c = (fg.is_some_and(|v| v < 20.0) || ah >= 10) && ts - g.last_state_clean_at >= 300_000; if c { g.last_state_clean_at = ts; } let h = fg.is_some_and(|v| v < 18.0) && Path::new("/usr/local/sbin/hive-disk-hygiene.sh").exists() && ts - g.last_disk_hygiene_at >= 600_000; if h { g.last_disk_hygiene_at = ts; } (p, c, h) };
        if dp { let (c, l) = self.db.prune_ephemeral(); self.log(0, 0, 0, "hive", &format!("Vitals auto-remediation pruned DB (calls={c}, logs={l}).")); }
        if dc { let n = self.cleanup_ephemeral_state_dir(); if n > 0 { self.log(0, 0, 0, "hive", &format!("Vitals auto-remediation cleaned {n} stale state entries.")); } }
        if dh { std::thread::spawn(|| { let _ = Command::new("/usr/local/sbin/hive-disk-hygiene.sh").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status(); }); }
        let crits: Vec<(String, String, String, String)> = snap["alerts"].as_array().into_iter().flatten().filter(|a| a["severity"] == "crit").map(|a| (s(&a["id"]), s(&a["scope"]), s(&a["summary"]), s(&a["action"]))).filter(|(id, _, _, _)| !id.is_empty()).collect();
        let active: HashSet<String> = crits.iter().map(|(id, _, _, _)| id.clone()).collect();
        let ready: Vec<_> = { let mut g = self.vitals.lock().unwrap(); g.crit_since.retain(|k, _| active.contains(k)); crits.into_iter().filter(|(id, _, _, _)| { let since = *g.crit_since.entry(id.clone()).or_insert(ts); ts - since >= 120_000 && g.last_remediation_at.get(id).copied().unwrap_or(0) <= ts - 6 * 3_600_000 }).collect() };
        for (id, scope, summary, action) in ready {
            let (title, pfx) = (format!("Auto-remediate: {}", short(&summary, 64)), format!("Auto-remediate: {}%", summary.split([':', '(']).next().unwrap_or(&summary).trim()));
            if self.db.get("select 1 from tasks where status not in ('done','dropped') and (title=? or title like ?) limit 1", args!(title.clone(), pfx)).is_some() || !self.bg_budget_ok("vitals-remediation", 3) { continue; }
            self.vitals.lock().unwrap().last_remediation_at.insert(id.clone(), ts);
            let prompt = format!("Autonomous System Vitals remediation for persistent critical alert `{id}` (scope `{scope}`).\nAlert: {summary}\nAction: {action}\nCall `inspect(kind=\"vitals\")`, diagnose root cause, apply safe reversible remediation, verify recovery, and report evidence.");
            if let Ok(st) = self.start_direct_session(&json!({"title": title, "project": "hive", "node": "vitals", "prompt": prompt})) { self.log(0, st["id"].as_i64().unwrap_or(0), 0, "vitals-remediation", &format!("Dispatched remediation for {id}: {summary}")); break; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_latency_backpressure_ignores_stale_15m_spike_defers_sustained_recent_and_recovers() {
        let t0: i64 = 1_800_000_000_000;
        // (a) Single 10-minute-old 12s slow SQL spike keeps 15m crit alert visible, but NEVER defers dispatch.
        let stale_spike = json!({
            "collected_at": t0,
            "db": {
                "slow_sql": {
                    "count_15m": 1,
                    "max_ms_15m": 12_400,
                    "count_2m": 0,
                    "count_crit_2m": 0,
                    "max_ms_2m": 0,
                    "recent": [{"at": t0 - 600_000, "ms": 12_400, "sql": "write: update tasks ..."}]
                }
            }
        });
        let (alerts, pressure) = evaluate_alerts_and_pressure(&stale_spike);
        assert_eq!(pressure, PressureLevel::Crit, "15m max alert visibility must remain crit");
        assert!(alerts.iter().any(|a| a["id"] == "db_slow_sql" && a["severity"] == "crit"));
        assert_eq!(recent_db_contention_summary(&stale_spike), None);
        assert_eq!(backpressure_for_snapshot(&stale_spike, false), BackpressureDecision::Allow);
        assert_eq!(backpressure_for_snapshot_with_project(&stale_spike, false, Some(2)), BackpressureDecision::Allow);

        // Single transient recent lock (1 spike 15s ago) also does not latch global starvation.
        let single_recent = json!({
            "collected_at": t0,
            "db": {
                "slow_sql": {
                    "count_15m": 1,
                    "max_ms_15m": 11_000,
                    "recent": [{"at": t0 - 15_000, "ms": 11_000, "sql": "write: pragma wal_checkpoint"}]
                }
            }
        });
        assert_eq!(backpressure_for_snapshot(&single_recent, false), BackpressureDecision::Allow);

        // (b) Active sustained contention in the last 60s (2+ crit queries OR 3+ slow queries >=3s) defers cleanly.
        let sustained_crit = json!({
            "collected_at": t0,
            "db": {
                "slow_sql": {
                    "count_15m": 2,
                    "max_ms_15m": 6_400,
                    "recent": [
                        {"at": t0 - 10_000, "ms": 6_400, "sql": "write: insert into log"},
                        {"at": t0 - 45_000, "ms": 5_300, "sql": "write: update tasks"}
                    ]
                }
            }
        });
        assert!(matches!(
            backpressure_for_snapshot(&sustained_crit, false),
            BackpressureDecision::Defer { ref reason, retry_ms: 60_000 } if reason.contains("DB slow SQL sustained contention")
        ));
        assert!(matches!(
            backpressure_for_snapshot_with_project(&sustained_crit, false, Some(1)),
            BackpressureDecision::Defer { .. }
        ));
        // Quiet project with 0 running subagents is NOT starved by DB latency contention alone.
        assert_eq!(backpressure_for_snapshot_with_project(&sustained_crit, false, Some(0)), BackpressureDecision::Allow);
        // Owner-interactive turns are always allowed.
        assert_eq!(backpressure_for_snapshot(&sustained_crit, true), BackpressureDecision::Allow);

        let sustained_burst = json!({
            "collected_at": t0,
            "db": {
                "slow_sql": {
                    "count_15m": 3,
                    "max_ms_15m": 3_400,
                    "recent": [
                        {"at": t0 - 5_000, "ms": 3_400, "sql": "select ..."},
                        {"at": t0 - 25_000, "ms": 2_100, "sql": "select ..."},
                        {"at": t0 - 50_000, "ms": 1_900, "sql": "select ..."}
                    ]
                }
            }
        });
        assert!(matches!(backpressure_for_snapshot(&sustained_burst, false), BackpressureDecision::Defer { .. }));

        // Hard stops (OOM / disk-full / WAL bloat) ALWAYS defer even when project has 0 active subagents.
        for hard in [
            json!({"vm": {"ram": {"avail_mb": 512.0, "used_pct": 95.0}}}),
            json!({"vm": {"disk": {"free_gb": 8.0, "used_pct": 92.0}}}),
            json!({"db": {"wal_mb": 120.0}}),
        ] {
            assert!(matches!(backpressure_for_snapshot_with_project(&hard, false, Some(0)), BackpressureDecision::Defer { .. }), "hard stop must defer 0-active project: {hard}");
        }
        // Transient vm_cpu spikes stay visible in alerts without freezing API-bound LLM subagents across projects.
        let cpu_crit = json!({"vm": {"cpu": {"load_per_cpu": 3.6}}});
        assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, Some(0)), BackpressureDecision::Allow);
        assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, Some(1)), BackpressureDecision::Allow);
        assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, None), BackpressureDecision::Allow);

        // (c) Immediate recovery as soon as the 2-minute window clears (even while 15m max is still critical!).
        let recovered = json!({
            "collected_at": t0 + 130_000,
            "db": {
                "slow_sql": {
                    "count_15m": 2,
                    "max_ms_15m": 6_400,
                    "recent": [
                        {"at": t0 - 10_000, "ms": 6_400, "sql": "write: insert into log"},
                        {"at": t0 - 45_000, "ms": 5_300, "sql": "write: update tasks"}
                    ]
                }
            }
        });
        assert_eq!(evaluate_alerts_and_pressure(&recovered).1, PressureLevel::Crit);
        assert_eq!(backpressure_for_snapshot(&recovered, false), BackpressureDecision::Allow);
    }

    #[test]
    fn project_active_subagents_prevents_db_latency_starvation_while_keeping_hard_stops() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let ts = now();
        let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
        let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Lead','vm','{\"project\":\"alpha\"}','direct',?)", args!(ts));
        let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','Alpha Lead','Lead','[\"vm\"]','normal','working',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
        assert_eq!((hive.project_active_subagents("alpha"), hive.project_active_subagents("beta")), (Some(0), Some(0)));
        let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub1','working',?,?)", args!(ts, ts));
        let sub_req = hive.db.run("insert into requests(text,node,context,status,at) values('Sub1','vm',?,'direct',?)", args!(json!({"project": "alpha", "parent_task_id": lead_root}).to_string(), ts));
        let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','Sub1','Sub1','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sub_req, sub_aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));
        assert_eq!((hive.project_active_subagents("alpha"), hive.project_active_subagents("beta")), (Some(1), Some(0)));
        let db_contention = json!({"collected_at": ts, "db": {"slow_sql": {"max_ms_15m": 6200, "count_2m": 2, "count_crit_2m": 2, "max_ms_2m": 6200}}});
        assert!(matches!(backpressure_for_snapshot_with_project(&db_contention, false, hive.project_active_subagents("alpha")), BackpressureDecision::Defer { .. }));
        assert_eq!(backpressure_for_snapshot_with_project(&db_contention, false, hive.project_active_subagents("beta")), BackpressureDecision::Allow);
        let oom = json!({"vm": {"ram": {"avail_mb": 512.0, "used_pct": 95.0}}});
        assert!(matches!(backpressure_for_snapshot_with_project(&oom, false, hive.project_active_subagents("beta")), BackpressureDecision::Defer { .. }));
        let cpu_crit = json!({"vm": {"cpu": {"load_per_cpu": 3.8}}});
        assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, hive.project_active_subagents("alpha")), BackpressureDecision::Allow);
        assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, hive.project_active_subagents("beta")), BackpressureDecision::Allow);
    }

    #[test]
    fn spawn_subagent_backpressure_sets_resume_at_and_never_fakes_slot_saturation() {
        let dir = std::env::temp_dir().join(format!("hive-bp-spawn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: "/usr/bin/true".into(), env: vec![] }, "dev".into(), String::new());
        let ts = now();
        let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','lead','Quiet Lead','working',?,?)", args!(ts, ts));
        let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Quiet Lead','vm','{\"project\":\"quiet-app\"}','direct',?)", args!(ts));
        let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'quiet-app','Quiet Lead','Lead','[\"vm\"]','normal','working',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
        let ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'quiet-app','Ship independent track','Ship independent track','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(lead_req, lead_aid, ts, ts));
        // Inject a critical vm_ram snapshot into the fresh vitals cache so backpressure triggers with 0/3 active writers.
        let mut oom_snap = json!({"collected_at": ts, "vm": {"ram": {"avail_mb": 512.0, "used_pct": 95.0}}});
        let (alerts, pressure) = evaluate_alerts_and_pressure(&oom_snap);
        oom_snap["alerts"] = json!(alerts);
        oom_snap["pressure"] = json!(pressure.as_str());
        {
            let mut g = hive.vitals.lock().unwrap();
            g.snapshot = oom_snap;
            g.refreshed_at = ts;
        }
        let (ok, raw, _) = hive.run_tool("spawn_subagent", &json!({
            "title": "Independent Worker",
            "prompt": "Execute independent feature cleanly.",
            "provider": "codex",
            "model": "gpt-6.1-sol",
            "effort": "low",
            "target_tasks": [ck],
            "writes": ["src/feature.rs"]
        }), lead_aid, lead_root);
        assert!(ok, "spawn_subagent failed: {raw}");
        let resp: Value = serde_json::from_str(&raw).unwrap();
        let sub_id = resp["task_id"].as_i64().unwrap();
        let note = s(&resp["note"]);
        assert_eq!(s(&resp["status"]), "queued");
        assert!(note.contains("backpressure") && note.contains("0/3") && !note.contains("3/3 active writer"), "note={note}");
        let row = hive.db.get("select status, progress, coalesce(resume_at,0) as resume_at from tasks where id=?", args!(sub_id)).unwrap();
        let (st_db, prog_db, resume_at) = (s(&row["status"]), s(&row["progress"]), row["resume_at"].as_i64().unwrap_or(0));
        assert_eq!(st_db, "queued");
        assert!(prog_db.starts_with("[backpressure]") && !prog_db.contains("3/3 active writer"), "progress={prog_db}");
        assert!(resume_at > ts, "backpressure deferral must set future resume_at (ts={ts}, resume_at={resume_at})");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
