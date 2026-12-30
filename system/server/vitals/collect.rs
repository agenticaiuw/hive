//! Cross-host VM/node telemetry collection, snapshot caching, and Hive vitals query methods.

use super::alerts::{
    backpressure_for_snapshot, backpressure_for_snapshot_with_project, evaluate_alerts_and_pressure,
    format_vitals_brief, parse_sleep_window_policy_with_tz,
};
use super::mac_eligibility::{evaluate_mac_compute_eligibility, mac_compute_failover_reason};
use super::{node_hw, r1, r2, BackpressureDecision, MacNodeInfo};
use crate::{args, db::{now, Db}, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}, process::{Command, Stdio}};

fn cmd_out(prog: &str, args: &[&str], dir: Option<&Path>, secs: u64) -> Option<String> {
    let mut c = Command::new(prog);
    c.args(args).stdin(Stdio::null());
    if let Some(d) = dir { c.current_dir(d); }
    hive_protocol::run_timed_cmd(c, secs).ok().filter(|(ok, _, _)| *ok).map(|(_, out, _)| out)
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
    let mut g = hive.vitals.lock().unwrap();
    g.repo_cache = json!({"repo": {"head": head, "behind_main": behind, "dirty": dirty, "bin_stale": bin_stale}, "ci": ci});
    g.repo_refreshed_at = ts;
    (g.repo_cache["repo"].clone(), g.repo_cache["ci"].clone())
}

impl Hive {
    pub fn record_slow_http(&self, ms: u64, label: &str) {
        if let Ok(mut g) = self.vitals.lock() {
            if g.slow_http.len() >= 64 { g.slow_http.pop_front(); }
            g.slow_http.push_back((now(), ms, short(label, 120)));
        }
    }

    pub fn collect_vitals(&self) -> Value {
        let ts = now();
        let fmb = |f: &str| std::fs::metadata(self.state.join(f)).map(|m| r2(m.len() as f64 / 1_048_576.0)).unwrap_or(0.0);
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
        snap["brief"] = json!(format_vitals_brief(&snap, pressure, &alerts));
        snap["pressure"] = json!(pressure.as_str());
        snap["alerts"] = json!(alerts);
        snap
    }

    pub fn refresh_vitals(&self) -> Value {
        let snap = self.collect_vitals();
        let mut g = self.vitals.lock().unwrap();
        g.snapshot = snap.clone();
        g.refreshed_at = now();
        snap
    }

    pub fn vitals_snapshot(&self, refresh: bool) -> Value {
        if !refresh {
            let g = self.vitals.lock().unwrap();
            if g.refreshed_at > 0 && now() - g.refreshed_at < 20_000 && g.snapshot.is_object() { return g.snapshot.clone(); }
        }
        self.refresh_vitals()
    }

    pub fn vitals_brief_line(&self) -> String {
        let snap = self.vitals_snapshot(false);
        snap["brief"].as_str().filter(|b| !b.is_empty()).map(String::from).unwrap_or_else(|| { let (a, p) = evaluate_alerts_and_pressure(&snap); format_vitals_brief(&snap, p, &a) })
    }

    pub fn vitals_alerts(&self) -> Value {
        match self.vitals_snapshot(false)["alerts"].clone() { Value::Array(a) => Value::Array(a), _ => json!([]) }
    }

    pub fn vitals_alerts_only_brief(&self) -> String {
        let snap = self.vitals_snapshot(false);
        let alerts = snap["alerts"].as_array().cloned().unwrap_or_default();
        if alerts.is_empty() { return String::new(); }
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
}
