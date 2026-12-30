//! System Vitals: cross-host telemetry, pressure/alerting, backpressure, spin breaker, and closed-loop remediation.

use serde_json::Value;
use std::collections::{HashMap, VecDeque};

mod alerts;
mod collect;
mod mac_eligibility;
mod remediation;
#[cfg(test)]
mod tests;

pub use alerts::{
    backpressure_for_snapshot, backpressure_for_snapshot_with_project,
    evaluate_alerts_and_pressure, parse_sleep_window_policy, parse_sleep_window_policy_with_tz,
    recent_db_contention_summary, record_spin_attempt,
};
pub use mac_eligibility::{
    evaluate_mac_compute_eligibility, is_compute_heavy_hint, mac_compute_failover_reason,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PressureLevel { Ok, Warn, Crit }

impl PressureLevel {
    pub fn as_str(&self) -> &'static str {
        match self { Self::Ok => "ok", Self::Warn => "warn", Self::Crit => "crit" }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackpressureDecision { Allow, Defer { reason: String, retry_ms: i64 } }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacNodeInfo { pub id: String, pub name: String }

pub(super) struct NodeHw {
    pub(super) df: Option<f64>,
    pub(super) dt: Option<f64>,
    pub(super) ra: Option<f64>,
    pub(super) rt: Option<f64>,
    pub(super) rp: Option<f64>,
    pub(super) cores: u64,
    pub(super) l1: Option<f64>,
    pub(super) lpc: Option<f64>,
}

pub(super) fn r1(v: f64) -> f64 { (v * 10.0).round() / 10.0 }
pub(super) fn r2(v: f64) -> f64 { (v * 100.0).round() / 100.0 }

pub(super) fn node_hw(v: &Value) -> NodeHw {
    let (dt, ra, rt) = (v["disk"]["total_gb"].as_f64().or_else(|| v["disk_total_gb"].as_f64()), v["ram"]["avail_gb"].as_f64().or_else(|| v["ram_avail_gb"].as_f64()), v["ram"]["total_gb"].as_f64().or_else(|| v["ram_total_gb"].as_f64()));
    let df = v["disk"]["free_gb"].as_f64().or_else(|| v["disk_free_gb"].as_f64()).filter(|&g| !(g == 0.0 && dt == Some(0.0)));
    let rp = v["ram"]["used_pct"].as_f64().or_else(|| v["ram_used_pct"].as_f64()).or_else(|| match (ra, rt) { (Some(a), Some(t)) if t > 0.0 => Some(r1(((t - a) / t * 100.0).clamp(0.0, 100.0))), _ => None });
    let (cores, l1) = (v["cpu"]["cores"].as_u64().or_else(|| v["cpu_cores"].as_u64()).unwrap_or(0), v["cpu"]["load1"].as_f64().or_else(|| v["load1"].as_f64()));
    let lpc = v["cpu"]["load_per_cpu"].as_f64().or_else(|| match (l1, cores) { (Some(l), c) if c > 0 => Some(r2(l / c as f64)), _ => None });
    NodeHw { df, dt, ra, rt, rp, cores, l1, lpc }
}

#[derive(Default)]
pub struct VitalsCache {
    pub(super) snapshot: Value,
    pub(super) refreshed_at: i64,
    pub(super) slow_http: VecDeque<(i64, u64, String)>,
    pub(super) spin_history: HashMap<i64, VecDeque<i64>>,
    pub(super) tripped_spins: HashMap<i64, String>,
    pub(super) repo_cache: Value,
    pub(super) repo_refreshed_at: i64,
    pub(super) crit_since: HashMap<String, i64>,
    pub(super) last_remediation_at: HashMap<String, i64>,
    pub(super) last_db_prune_at: i64,
    pub(super) last_state_clean_at: i64,
    pub(super) last_disk_hygiene_at: i64,
}
