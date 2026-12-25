//! Process-group lifecycle guards, timed command execution, and safe orphaned headless-browser reaping.
#[cfg(unix)] use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
#[cfg(unix)] use std::time::SystemTime;

const SENTINELS: &[&str] = &["Local State", "DevToolsActivePort", "SingletonLock", "SingletonCookie", "SingletonSocket", "First Run", "Default/Preferences", "Default/Cache"];
#[cfg(unix)] extern "C" { fn kill(pid: i32, sig: i32) -> i32; fn getpgrp() -> i32; }
#[cfg(unix)] const SIGTERM: i32 = 15;
#[cfg(unix)] const SIGKILL: i32 = 9;

pub fn configure_process_group(cmd: &mut Command) { #[cfg(unix)] { use std::os::unix::process::CommandExt; cmd.process_group(0); } #[cfg(not(unix))] { let _ = cmd; } }
#[cfg(unix)] fn pg_alive(pg: i32) -> bool { pg > 1 && (unsafe { kill(-pg, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1)) }
#[cfg(unix)] fn pid_alive(p: i32) -> bool { p > 1 && (unsafe { kill(p, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1)) }
#[cfg(unix)] fn sig_pg(pg: i32, sig: i32) { if pg > 1 { unsafe { let _ = kill(-pg, sig); let _ = kill(pg, sig); } } }

pub fn kill_process_tree(child: &mut Child, grace: Duration) {
    let pid = child.id();
    #[cfg(unix)] {
        let pg = pid as i32;
        if pg > 1 {
            sig_pg(pg, SIGTERM); let end = Instant::now() + grace;
            while Instant::now() < end { if child.try_wait().ok().flatten().is_some() && !pg_alive(pg) { return; } std::thread::sleep(Duration::from_millis(25)); }
            if pg_alive(pg) || child.try_wait().ok().flatten().is_none() { sig_pg(pg, SIGKILL); let _ = child.kill(); }
        } else { let _ = child.kill(); }
        let _ = child.wait();
    }
    #[cfg(windows)] { let _ = grace; use std::os::windows::process::CommandExt; let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x0800_0000).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status(); let _ = child.kill(); let _ = child.wait(); }
    #[cfg(not(any(unix, windows)))] { let _ = (pid, grace); let _ = child.kill(); let _ = child.wait(); }
}

pub struct ProcessGroupGuard { child: Option<Child>, #[cfg(unix)] pgid: u32, grace: Duration, cleanup_dirs: Vec<PathBuf>, kill_on_drop: bool }
impl ProcessGroupGuard {
    pub fn spawn(mut cmd: Command) -> std::io::Result<Self> { configure_process_group(&mut cmd); let child = cmd.spawn()?; #[cfg(unix)] let pgid = child.id(); Ok(Self { child: Some(child), #[cfg(unix)] pgid, grace: Duration::from_millis(1000), cleanup_dirs: Vec::new(), kill_on_drop: true }) }
    pub fn with_grace(mut self, g: Duration) -> Self { self.grace = g; self }
    pub fn with_cleanup_dir(mut self, d: impl Into<PathBuf>) -> Self { self.cleanup_dirs.push(d.into()); self }
    pub fn child_mut(&mut self) -> Option<&mut Child> { self.child.as_mut() }
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> { match self.child.as_mut() { Some(c) => { let s = c.try_wait()?; if s.is_some() { self.child = None; } Ok(s) } None => Ok(None) } }
    pub fn disarm_process(&mut self) { self.kill_on_drop = false; }
    pub fn terminate_now(&mut self) {
        self.kill_on_drop = false;
        if let Some(mut c) = self.child.take() { kill_process_tree(&mut c, self.grace); }
        else { #[cfg(unix)] { let pg = self.pgid as i32; if pg > 1 && pg_alive(pg) { sig_pg(pg, SIGTERM); let end = Instant::now() + self.grace; while Instant::now() < end && pg_alive(pg) { std::thread::sleep(Duration::from_millis(25)); } if pg_alive(pg) { sig_pg(pg, SIGKILL); } } } }
        for d in self.cleanup_dirs.drain(..) { let _ = std::fs::remove_dir_all(&d); }
    }
}
impl Drop for ProcessGroupGuard { fn drop(&mut self) { if self.kill_on_drop || self.child.is_some() { self.terminate_now(); } else { for d in self.cleanup_dirs.drain(..) { let _ = std::fs::remove_dir_all(&d); } } } }

fn run_timed_inner(mut cmd: Command, timeout_secs: u64, kill_on_exit: bool) -> Result<(bool, String, String), String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut guard = ProcessGroupGuard::spawn(cmd).map_err(|e| format!("spawn failed: {e}"))?;
    let (mut op, mut ep) = (guard.child_mut().and_then(|c| c.stdout.take()), guard.child_mut().and_then(|c| c.stderr.take()));
    let ((otx, orx), (etx, erx)) = (mpsc::channel(), mpsc::channel());
    std::thread::spawn(move || { let mut b = Vec::new(); if let Some(mut r) = op.take() { let _ = r.read_to_end(&mut b); } let _ = otx.send(b); });
    std::thread::spawn(move || { let mut b = Vec::new(); if let Some(mut r) = ep.take() { let _ = r.read_to_end(&mut b); } let _ = etx.send(b); });
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let st = loop { match guard.try_wait() { Ok(Some(st)) => break st, Ok(None) if Instant::now() >= deadline => { guard.terminate_now(); return Err(format!("timed out after {timeout_secs}s")); } Ok(None) => std::thread::sleep(Duration::from_millis(25)), Err(e) => { guard.terminate_now(); return Err(e.to_string()); } } };
    if kill_on_exit { guard.terminate_now(); } else { guard.disarm_process(); }
    Ok((st.success(), String::from_utf8_lossy(&orx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()).into_owned(), String::from_utf8_lossy(&erx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()).into_owned()))
}
pub fn run_timed_cmd(cmd: Command, timeout_secs: u64) -> Result<(bool, String, String), String> { run_timed_inner(cmd, timeout_secs, false) }
pub fn run_timed_cmd_strict(cmd: Command, timeout_secs: u64) -> Result<(bool, String, String), String> { run_timed_inner(cmd, timeout_secs, true) }

#[derive(Debug, Clone, PartialEq, Eq)] pub struct ProcRow { pub pid: i32, pub ppid: i32, pub pgid: i32, pub elapsed_secs: u64, pub args: String }
#[derive(Debug, Clone, Default, PartialEq, Eq)] pub struct ReapReport { pub matched_pids: Vec<i32>, pub killed_pids: Vec<i32>, pub removed_dirs: Vec<PathBuf> }
pub fn parse_ps_etime(raw: &str) -> Option<u64> {
    let s = raw.trim(); if s.is_empty() { return None; }
    let (d, r) = match s.split_once('-') { Some((a, b)) => (a.parse::<u64>().ok()?, b), None => (0, s) };
    let p: Vec<u64> = r.split(':').map(|x| x.parse::<u64>().ok()).collect::<Option<_>>()?;
    Some(d * 86_400 + match p.as_slice() { [s] => *s, [m, s] => m * 60 + s, [h, m, s] => h * 3600 + m * 60 + s, _ => return None })
}
pub fn extract_user_data_dir(args: &str) -> Option<String> {
    let (b, flag, mut pos) = (args.as_bytes(), "--user-data-dir", 0usize);
    let rest = loop { let i = args[pos..].find(flag)? + pos; let a = i + flag.len(); if i == 0 || b[i - 1].is_ascii_whitespace() { if b.get(a) == Some(&b'=') { break &args[a + 1..]; } else if b.get(a).is_some_and(u8::is_ascii_whitespace) { break args[a..].trim_start(); } } pos = a; };
    if let Some(q) = rest.chars().next().filter(|&c| c == '"' || c == '\'') { let v = rest[1..].split(q).next().unwrap_or(&rest[1..]).trim(); return (!v.is_empty()).then(|| v.into()); }
    let (rb, mut i, mut end) = (rest.as_bytes(), 0usize, rest.len());
    while i < rb.len() { if rb[i].is_ascii_whitespace() { let mut j = i; while j < rb.len() && rb[j].is_ascii_whitespace() { j += 1; } let t = &rest[j..]; if t.starts_with("--") || (t.starts_with('-') && t.as_bytes().get(1).is_some_and(u8::is_ascii_alphabetic)) || ["about:", "http://", "https://", "file://", "data:"].iter().any(|p| t.starts_with(p)) { end = i; break; } i = j; } else { i += 1; } }
    let v = rest[..end].trim(); (!v.is_empty()).then(|| v.into())
}
fn norm_path(raw: &str) -> String { let s = raw.trim().replace('\\', "/"); let s = s.trim_end_matches('/'); s.strip_prefix("/private/tmp").filter(|r| r.is_empty() || r.starts_with('/')).map_or_else(|| s.into(), |r| format!("/tmp{r}")) }
pub fn is_hive_orphaned_headless_proc(p: &ProcRow, my_pid: i32, home: &str, tmps: &[&str], min_elapsed_secs: u64) -> bool {
    if p.ppid != 1 || p.pid <= 1 || p.pid == my_pid || (min_elapsed_secs > 0 && p.elapsed_secs < min_elapsed_secs) { return false; }
    let low = p.args.to_ascii_lowercase();
    if low.contains("safari.app") || low.contains("/safari ") || low.ends_with("/safari") || low.contains("firefox") { return false; }
    let is_chrom = ["google chrome", "brave browser", "chromium", "chrome-headless-shell", "headless_shell"].iter().any(|k| low.contains(k)) || matches!(low.split_whitespace().next().unwrap_or("").rsplit('/').next().unwrap_or(""), "chrome" | "google-chrome" | "google-chrome-stable" | "google-chrome-beta" | "google-chrome-unstable");
    let Some(dir) = is_chrom.then(|| extract_user_data_dir(&p.args)).flatten().filter(|d| !d.contains("..") && !d.contains('\0')) else { return false };
    let (nd, nh) = (norm_path(&dir), norm_path(home).to_ascii_lowercase());
    let in_tmp = tmps.iter().any(|r| { let nr = norm_path(r); !nr.is_empty() && nd.strip_prefix(&format!("{nr}/")).is_some_and(|rel| rel.split('/').next().unwrap_or("").strip_prefix("hive-").is_some_and(|t| !t.is_empty())) });
    let parts: Vec<String> = nd.split('/').filter(|s| !s.is_empty()).map(|s| s.to_ascii_lowercase()).collect();
    let app_hl = parts.iter().any(|s| matches!(s.as_str(), "chrome-headless" | "chromium-headless" | "brave-browser-headless")) && (nh.is_empty() || nd.to_ascii_lowercase().starts_with(&format!("{nh}/")) || parts.iter().any(|s| s == "application support"));
    (in_tmp || app_hl) && (low.contains("chrome-headless-shell") || low.contains("headless_shell") || low.split_whitespace().any(|t| matches!(t, "--headless" | "--headless=new" | "--headless=old")) || (in_tmp && p.args.split_whitespace().any(|t| t.starts_with("--type="))))
}
pub fn is_chromium_profile_dir(path: &Path) -> bool { std::fs::symlink_metadata(path).ok().is_some_and(|m| m.is_dir() && !m.file_type().is_symlink()) && SENTINELS.iter().any(|r| path.join(r).exists()) }
#[cfg(unix)] fn list_unix_procs() -> Vec<ProcRow> {
    Command::new("ps").args(["-axo", "pid=,ppid=,pgid=,etime=,args="]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| { let t = l.trim(); let mut it = t.split_whitespace(); let (p, pp, pg, et) = (it.next()?, it.next()?, it.next()?, it.next()?); let (pid, ppid, pgid, elapsed_secs) = (p.parse().ok()?, pp.parse().ok()?, pg.parse().ok()?, parse_ps_etime(et)?); let mut rem = t; for tok in [p, pp, pg, et] { rem = rem[rem.find(tok)? + tok.len()..].trim_start(); } (!rem.is_empty()).then(|| ProcRow { pid, ppid, pgid, elapsed_secs, args: rem.into() }) }).collect()).unwrap_or_default()
}
pub fn reap_orphaned_headless_browsers(min_elapsed_secs: u64, min_profile_age_secs: u64) -> ReapReport {
    #[cfg(not(unix))] { let _ = (min_elapsed_secs, min_profile_age_secs); ReapReport::default() }
    #[cfg(unix)] {
        let (home, sys_tmp) = (std::env::var("HOME").unwrap_or_default(), std::env::temp_dir().to_string_lossy().into_owned());
        let tmps: Vec<&str> = ["/tmp", "/private/tmp", sys_tmp.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
        let (my_pid, my_pgid, procs) = (std::process::id() as i32, unsafe { getpgrp() }, list_unix_procs());
        let matched: Vec<&ProcRow> = procs.iter().filter(|p| is_hive_orphaned_headless_proc(p, my_pid, &home, &tmps, min_elapsed_secs)).collect();
        let mut kids: HashMap<i32, Vec<i32>> = HashMap::new(); for p in &procs { kids.entry(p.ppid).or_default().push(p.pid); }
        let mut seen: HashSet<i32> = matched.iter().map(|p| p.pid).collect();
        let (mut q, mut targets) = (seen.iter().copied().collect::<VecDeque<_>>(), seen.iter().copied().collect::<Vec<_>>());
        while let Some(c) = q.pop_front() { for &k in kids.get(&c).into_iter().flatten() { if k > 1 && seen.insert(k) { targets.push(k); q.push_back(k); } } }
        let reaped: HashSet<String> = matched.iter().filter_map(|p| extract_user_data_dir(&p.args).map(|d| norm_path(&d))).collect();
        let mut killed = Vec::new();
        if !targets.is_empty() {
            let pgs: HashSet<i32> = matched.iter().filter(|p| p.pgid == p.pid && p.pgid > 1 && p.pgid != my_pgid).map(|p| p.pgid).collect();
            for &pg in &pgs { sig_pg(pg, SIGTERM); } for &pid in &targets { if pid != my_pid && unsafe { kill(pid, SIGTERM) } == 0 { killed.push(pid); } }
            let end = Instant::now() + Duration::from_millis(400); while Instant::now() < end && targets.iter().any(|&p| p != my_pid && pid_alive(p)) { std::thread::sleep(Duration::from_millis(25)); }
            for &pg in &pgs { if pg_alive(pg) { sig_pg(pg, SIGKILL); } } for &pid in &targets { if pid != my_pid && pid_alive(pid) { unsafe { let _ = kill(pid, SIGKILL); } } }
        }
        let active: HashSet<String> = list_unix_procs().iter().filter_map(|p| extract_user_data_dir(&p.args).map(|d| norm_path(&d))).collect();
        let mut cands: Vec<PathBuf> = Vec::new();
        for r in &tmps { if let Ok(rd) = std::fs::read_dir(r) { for e in rd.flatten() { if e.file_name().to_string_lossy().strip_prefix("hive-").is_some_and(|t| !t.is_empty()) { cands.push(e.path()); } } } }
        if !home.is_empty() { for rel in ["Library/Application Support/Google/Chrome-headless", "Library/Application Support/Chromium-headless", "Library/Application Support/BraveSoftware/Brave-Browser-headless"] { let p = PathBuf::from(&home).join(rel); if p.exists() { cands.push(p); } } }
        let (now, min_age, mut seen_d, mut removed_dirs) = (SystemTime::now(), Duration::from_secs(min_profile_age_secs), HashSet::new(), Vec::new());
        for dir in cands {
            let nd = norm_path(&dir.to_string_lossy()); if !seen_d.insert(nd.clone()) || active.contains(&nd) || !is_chromium_profile_dir(&dir) { continue; }
            let stale = std::fs::symlink_metadata(&dir).ok().and_then(|m| m.modified().ok()).and_then(|t| now.duration_since(t).ok()).is_some_and(|a| a >= min_age);
            if (reaped.contains(&nd) || min_profile_age_secs == 0 || stale) && std::fs::remove_dir_all(&dir).is_ok() { removed_dirs.push(dir); }
        }
        ReapReport { matched_pids: targets, killed_pids: killed, removed_dirs }
    }
}
pub fn start_orphan_browser_reaper() { #[cfg(unix)] std::thread::spawn(|| { std::thread::sleep(Duration::from_secs(10)); loop { let r = reap_orphaned_headless_browsers(60, 300); if !r.killed_pids.is_empty() || !r.removed_dirs.is_empty() { eprintln!("hive reaper: cleaned {} orphaned headless browser process(es), {} stale profile dir(s)", r.killed_pids.len(), r.removed_dirs.len()); } std::thread::sleep(Duration::from_secs(900)); } }); }
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn orphan_matcher_and_profile_detector_protect_user_browsers() {
        assert_eq!((parse_ps_etime("45"), parse_ps_etime("03:12"), parse_ps_etime("2-14:05:10")), (Some(45), Some(192), Some(223_510)));
        let (home, tmps, mk) = ("/Users/you", ["/tmp", "/private/tmp"], |ppid, el, args: &str| ProcRow { pid: 5001, ppid, pgid: 5001, elapsed_secs: el, args: args.into() });
        for ok in ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/hive-focus-e2e-1 about:blank", "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser --headless=new --user-data-dir=/private/tmp/hive-v5-test-2 about:blank", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless --user-data-dir=/Users/you/Library/Application Support/Google/Chrome-headless --disable-gpu", "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer) --type=renderer --user-data-dir=/tmp/hive-audit-abc"] { assert!(is_hive_orphaned_headless_proc(&mk(1, 600, ok), 9999, home, &tmps, 60), "expected match: {ok}"); }
        for (ppid, el, bad) in [(1, 3600, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"), (1, 3600, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --user-data-dir=/Users/you/Library/Application Support/Google/Chrome"), (1, 3600, "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser --user-data-dir=/Users/you/Library/Application Support/BraveSoftware/Brave-Browser"), (1, 3600, "/Applications/Safari.app/Contents/MacOS/Safari --headless --user-data-dir=/tmp/hive-fake"), (4242, 600, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/hive-ui-verify-4242 about:blank"), (1, 10, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/hive-ui-verify-1 about:blank"), (1, 3600, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/playwright-1 about:blank"), (1, 3600, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/hive-x/../real")] { assert!(!is_hive_orphaned_headless_proc(&mk(ppid, el, bad), 9999, home, &tmps, 60), "MUST NOT match: {bad}"); }
        let base = std::env::temp_dir().join(format!("hive-prof-det-{}", std::process::id())); let _ = std::fs::remove_dir_all(&base);
        let (prof, non) = (base.join("hive-b1"), base.join("hive-generated-mac-apps"));
        std::fs::create_dir_all(prof.join("Default")).unwrap(); std::fs::write(prof.join("Local State"), "{}").unwrap();
        std::fs::create_dir_all(&non).unwrap(); std::fs::write(non.join("a.swift"), "").unwrap();
        assert!(is_chromium_profile_dir(&prof) && !is_chromium_profile_dir(&non)); let _ = std::fs::remove_dir_all(&base);
    }
    #[cfg(unix)] #[test] fn process_group_timeout_drop_and_strict_kill_entire_tree_and_temp_dir() {
        let base = std::env::temp_dir().join(format!("hive-pg-test-{}", std::process::id())); let _ = std::fs::remove_dir_all(&base); std::fs::create_dir_all(&base).unwrap();
        let (p1, p2, p3, prof) = (base.join("g1.pid"), base.join("g2.pid"), base.join("g3.pid"), base.join("hive-prof"));
        let mut c1 = Command::new("sh"); c1.args(["-c", &format!("sleep 30 & echo $! > \"{}\"; wait", p1.display())]);
        assert!(run_timed_cmd(c1, 1).unwrap_err().contains("timed out") && !pid_alive(std::fs::read_to_string(&p1).unwrap().trim().parse().unwrap()));
        std::fs::create_dir_all(&prof).unwrap();
        let mut c2 = Command::new("sh"); c2.args(["-c", &format!("sleep 30 & echo $! > \"{}\"; wait", p2.display())]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        { let _g = ProcessGroupGuard::spawn(c2).unwrap().with_grace(Duration::from_millis(300)).with_cleanup_dir(&prof); for _ in 0..80 { if p2.exists() { break; } std::thread::sleep(Duration::from_millis(25)); } assert!(p2.exists() && prof.exists()); }
        assert!(!pid_alive(std::fs::read_to_string(&p2).unwrap().trim().parse().unwrap()) && !prof.exists());
        let mut c3 = Command::new("sh"); c3.args(["-c", &format!("sleep 30 </dev/null >/dev/null 2>&1 & echo $! > \"{}\"", p3.display())]);
        assert!(run_timed_cmd_strict(c3, 5).unwrap().0 && !pid_alive(std::fs::read_to_string(&p3).unwrap().trim().parse().unwrap()));
        let _ = std::fs::remove_dir_all(&base);
    }
}
