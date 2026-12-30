//! macOS host telemetry (disk, RAM, CPU load, battery, clamshell, heavy compiler/browser jobs).
use super::control::now_ms;
use serde_json::{json, Value};
use std::process::Command;

#[repr(C)]
struct StatVfs {
    f_bsize: std::ffi::c_ulong,
    f_frsize: std::ffi::c_ulong,
    f_blocks: u32,
    f_bfree: u32,
    f_bavail: u32,
    f_files: u32,
    f_ffree: u32,
    f_favail: u32,
    f_fsid: std::ffi::c_ulong,
    f_flag: std::ffi::c_ulong,
    f_namemax: std::ffi::c_ulong,
}
extern "C" {
    fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> i32;
}

fn r1(v: f64) -> f64 { (v * 10.0).round() / 10.0 }

fn vitals_cmd(prog: &str, args: &[&str]) -> String {
    let mut c = Command::new(prog);
    c.args(args);
    hive_protocol::run_timed_cmd(c, 2).ok().filter(|(ok, _, _)| *ok).map(|(_, out, _)| out).unwrap_or_default()
}

fn disk_vitals_at(path: &str) -> Option<(f64, f64, f64, f64)> {
    let cpath = std::ffi::CString::new(path).ok()?;
    let mut st = std::mem::MaybeUninit::<StatVfs>::zeroed();
    if unsafe { statvfs(cpath.as_ptr(), st.as_mut_ptr()) } != 0 { return None; }
    let st = unsafe { st.assume_init() };
    let unit = (if st.f_frsize > 0 { st.f_frsize } else { st.f_bsize }) as f64;
    let (tot, free) = ((st.f_blocks as f64 * unit) / 1_073_741_824.0, (st.f_bavail as f64 * unit) / 1_073_741_824.0);
    let used = if tot > 0.0 { ((tot - free) / tot * 100.0).clamp(0.0, 100.0) } else { 0.0 };
    let ino = if st.f_files > 0 { (st.f_files.saturating_sub(st.f_ffree) as f64 / st.f_files as f64 * 100.0).clamp(0.0, 100.0) } else { 0.0 };
    Some((r1(free), r1(tot), r1(used), r1(ino)))
}

pub(super) fn parse_sysctl_vitals(out: &str) -> (u32, f64, f64) {
    let mut ls = out.lines().map(str::trim).filter(|l| !l.is_empty());
    let cores = ls.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let mem = ls.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let l1 = ls.next().and_then(|l| l.trim_matches(|c| matches!(c, '{' | '}' | ' ')).split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0);
    (cores, r1(mem as f64 / 1_073_741_824.0), (l1 * 100.0).round() / 100.0)
}

pub(super) fn parse_vm_stat_avail_gb(out: &str, ram_total_gb: f64) -> f64 {
    let pg = out.lines().next().and_then(|l| l.split("page size of ").nth(1)?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(16_384);
    let pages: u64 = out.lines().map(str::trim).filter(|t| ["Pages free:", "Pages inactive:", "Pages speculative:"].iter().any(|p| t.starts_with(p)))
        .filter_map(|t| t.split_once(':')?.1.trim().trim_end_matches('.').parse::<u64>().ok()).sum();
    let gb = (pages as f64 * pg as f64) / 1_073_741_824.0;
    r1(if ram_total_gb > 0.0 { gb.min(ram_total_gb) } else { gb })
}

pub(super) fn parse_pmset_batt(out: &str) -> (Option<u8>, String) {
    (
        out.split_whitespace().find_map(|t| t.trim_end_matches(';').strip_suffix('%')?.parse::<u8>().ok().filter(|&p| p <= 100)),
        out.lines().next().and_then(|l| l.split('\'').nth(1)).map(str::trim).unwrap_or("").into(),
    )
}

pub(super) fn parse_clamshell_closed(out: &str) -> Option<bool> {
    out.lines().find(|l| l.contains("\"AppleClamshellState\"")).and_then(|l| l.split_once('=')).and_then(|(_, v)| match v.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" => Some(true),
        "no" | "false" => Some(false),
        _ => None,
    })
}

pub(super) fn parse_heavy_jobs(out: &str) -> (Value, u32) {
    let mut c = [0u32; 7];
    for line in out.lines() {
        let n = line.trim().rsplit('/').next().unwrap_or("").to_ascii_lowercase();
        let idx = if n == "cargo" { Some(0) } else if n == "rustc" { Some(1) } else if n == "swiftc" { Some(2) } else if n == "swift-frontend" { Some(3) } else if n == "chromium" || n.starts_with("chromium ") { Some(4) } else if n == "chrome" || n == "google chrome" || n.starts_with("google chrome ") { Some(5) } else if n == "python" || n.starts_with("python3") { Some(6) } else { None };
        if let Some(i) = idx { c[i] += 1; }
    }
    (json!({"cargo":c[0],"rustc":c[1],"swiftc":c[2],"swift_frontend":c[3],"chromium":c[4],"chrome":c[5],"python":c[6]}), c.iter().sum())
}

pub fn collect_mac_vitals() -> Value {
    let (disk_free_gb, disk_total_gb, disk_used_pct, inode_pct) = disk_vitals_at("/").unwrap_or((0.0, 0.0, 0.0, 0.0));
    let (cpu_cores, ram_total_gb, load1) = parse_sysctl_vitals(&vitals_cmd("/usr/sbin/sysctl", &["-n", "hw.ncpu", "hw.memsize", "vm.loadavg"]));
    let ram_avail_gb = parse_vm_stat_avail_gb(&vitals_cmd("/usr/bin/vm_stat", &[]), ram_total_gb);
    let (battery_pct, power_source) = parse_pmset_batt(&vitals_cmd("/usr/bin/pmset", &["-g", "batt"]));
    let clamshell_closed = parse_clamshell_closed(&vitals_cmd("/usr/sbin/ioreg", &["-r", "-k", "AppleClamshellState", "-d", "4"]));
    let (heavy_jobs, heavy_jobs_total) = parse_heavy_jobs(&vitals_cmd("/bin/ps", &["-eo", "comm="]));
    json!({"collected_at":now_ms(),"disk_free_gb":disk_free_gb,"disk_total_gb":disk_total_gb,"disk_used_pct":disk_used_pct,"inode_pct":inode_pct,"ram_avail_gb":ram_avail_gb,"ram_total_gb":ram_total_gb,"cpu_cores":cpu_cores,"load1":load1,"battery_pct":battery_pct,"power_source":power_source,"clamshell_closed":clamshell_closed,"heavy_jobs":heavy_jobs,"heavy_jobs_total":heavy_jobs_total})
}
