//! Mac node compute eligibility, sleep/battery/disk/CPU gates, failover reasons, and heavy-build detection.

use super::{node_hw, MacNodeInfo, NodeHw};
use serde_json::Value;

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
        if let Some(r) = mac_gate_reason(n, &hw, false) {
            if rej.as_ref().is_none_or(|c| r.0 > c.0) { rej = Some(r); }
            continue;
        }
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
        match mac_gate_reason(n, &node_hw(n), true) {
            None => return None,
            Some(r) if rej.as_ref().is_none_or(|c| r.0 > c.0) => rej = Some(r),
            Some(_) => {}
        }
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
    if verify_cmd.to_ascii_lowercase().split([';', '|', '&', '\n']).any(|seg| seg.split_whitespace().map(|t| t.trim_matches(|c| matches!(c, '(' | ')' | '\'' | '"'))).find(|t| !t.is_empty() && (!t.contains('=') || t.starts_with('-')) && !matches!(t.rsplit('/').next().unwrap_or(t), "env" | "sudo" | "time" | "nice" | "nohup" | "exec")).is_some_and(|t| matches!(t.rsplit('/').next().unwrap_or(t), "make" | "gmake"))) {
        return true;
    }
    [verify_cmd, title, prompt].into_iter().enumerate().any(|(i, raw)| {
        let t = raw.split_whitespace().map(str::to_ascii_lowercase).collect::<Vec<_>>().join(" ");
        !t.is_empty() && (MARKERS.iter().any(|m| has_token(&t, m)) || (i > 0 && (t == "make" || t == "gmake" || t.contains("`make`") || t.contains("`make ") || MAKE_TARGETS.iter().any(|p| has_token(&t, p)) || ["make -j", "make -c", "make -f"].iter().any(|f| t.match_indices(f).any(|(p, _)| p == 0 || !(t.as_bytes()[p - 1].is_ascii_alphanumeric() || t.as_bytes()[p - 1] == b'_'))))))
    })
}
