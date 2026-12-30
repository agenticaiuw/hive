use crate::config::{release, BUILD_TS, VERSION};
use std::io::Read;
use std::path::{Path, PathBuf};

pub(crate) use crate::updater_mac::*;

pub(crate) fn should_update(have: &str, want: &str) -> bool {
    !want.is_empty() && have != "dev" && want != "dev" && !want.starts_with(have) && !have.starts_with(want)
}

pub(crate) fn parse_http_date(raw: &str) -> Option<u64> {
    let toks: Vec<&str> = raw.split_whitespace().collect();
    if toks.len() < 5 { return None; }
    let d: i64 = toks[1].parse().ok()?;
    let m: i64 = match toks[2] { "Jan" => 1, "Feb" => 2, "Mar" => 3, "Apr" => 4, "May" => 5, "Jun" => 6, "Jul" => 7, "Aug" => 8, "Sep" => 9, "Oct" => 10, "Nov" => 11, "Dec" => 12, _ => return None };
    let mut y: i64 = toks[3].parse().ok()?;
    let mut t = toks[4].split(':');
    let (hh, mm, ss): (i64, i64, i64) = (t.next()?.parse().ok()?, t.next()?.parse().ok()?, t.next()?.parse().ok()?);
    if !(1..=31).contains(&d) || !(0..24).contains(&hh) || !(0..60).contains(&mm) || !(0..=60).contains(&ss) || y < 1970 { return None; }
    if m <= 2 { y -= 1; }
    let (era, yoe, mp) = (y.div_euclid(400), y.rem_euclid(400), m + if m > 2 { -3 } else { 9 });
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5 + d - 1 - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

pub(crate) fn should_update_from_release(have: &str, have_ts: u64, want: &str, rel_ts: u64) -> bool {
    should_update(have, want) && (have_ts == 0 || rel_ts > have_ts.saturating_add(120))
}

pub(crate) fn can_self_update_with(package: &str, have: &str, has_repo: bool) -> bool { !package.is_empty() && have != "dev" && !has_repo }
pub(crate) fn can_self_update(package: &str) -> bool { can_self_update_with(package, VERSION, std::env::var_os("HIVE_REPO").is_some()) }

pub(crate) fn check_update_cooldown(stamp: &Path, want: &str, now_s: u64) -> Result<(), String> {
    if let Ok(raw) = std::fs::read_to_string(stamp) {
        let mut it = raw.split_whitespace();
        let (ts, prev) = (it.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0), it.next().unwrap_or(""));
        if now_s < ts.saturating_add(600) || (prev == want && now_s < ts.saturating_add(86_400)) {
            return Err(format!("self-update cooldown active for {want} (last {prev} at {ts})"));
        }
    }
    let _ = std::fs::write(stamp, format!("{now_s} {want}"));
    Ok(())
}

pub fn latest_release_update() -> Option<String> {
    if VERSION == "dev" { return None; }
    let resp = release("version").ok()?;
    let rel_ts = resp.header("last-modified").and_then(parse_http_date)?;
    let want = resp.into_string().ok()?.trim().to_string();
    should_update_from_release(VERSION, BUILD_TS.parse::<u64>().unwrap_or(0), &want, rel_ts).then_some(want)
}

pub(crate) fn restart_self() { if let Ok(exe) = std::env::current_exe() { let _ = restart(exe); } }

pub fn download(package: &str, want: &str) -> Result<(), String> {
    if !can_self_update(package) || !should_update(VERSION, want) { return Err(format!("skipping self-update for {package:?} ({VERSION} -> {want})")); }
    let now_s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    check_update_cooldown(&std::env::temp_dir().join(format!("hive-self-update-{package}.stamp")), want, now_s)?;
    if package == "hive" {
        if let Some(a) = app() {
            if !is_installed_app_path(&a) || !a.exists() {
                return Err(format!("skipping app update outside Applications: {}", a.display()));
            }
            return download_app(&a, package, want);
        }
    }
    let name = match std::env::consts::OS {
        "macos" => format!("{package}-macos"),
        "windows" => format!("{package}-windows.exe"),
        "linux" => format!("{package}-linux-{}", std::env::consts::ARCH),
        os => return Err(format!("no downloads for {os}")),
    };
    let mut bytes = Vec::new();
    release(&name)?.into_reader().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = exe.with_extension(if cfg!(windows) { "new.exe" } else { "new" });
    std::fs::write(&new, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).ok();
    }
    let got = std::process::Command::new(&new)
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if got.is_empty() || !(got.starts_with(want) || want.starts_with(got.as_str())) {
        std::fs::remove_file(&new).ok();
        return Err(format!("build is {got:?}, not {want} yet"));
    }
    // The Windows window is its own file beside this one and never updates itself. It goes first, so a failed
    // download leaves this program on the old version to try again; the window shows the new build when next opened.
    #[cfg(windows)]
    for name in ["HiveIDE.exe", "HiveIDE-Windows.exe"] {
        let window = exe.with_file_name(name);
        if window.exists() {
            let fresh = window.with_extension("new.exe");
            let mut to = std::fs::File::create(&fresh).map_err(|e| e.to_string())?;
            std::io::copy(&mut release("HiveIDE-Windows.exe")?.into_reader(), &mut to).map_err(|e| e.to_string())?;
            drop(to);
            replace(&fresh, &window)?;
        }
    }
    replace(&new, &exe)?;
    restart(exe)
}

fn replace(new: &Path, exe: &Path) -> Result<(), String> {
    match std::fs::rename(new, exe) {
        // Windows can't overwrite a program that is running, but it can move it aside.
        Err(_) if cfg!(windows) => {
            let old = exe.with_extension("old.exe");
            std::fs::remove_file(&old).ok();
            std::fs::rename(exe, &old).and_then(|_| std::fs::rename(new, exe)).map_err(|e| e.to_string())
        }
        r => r.map_err(|e| e.to_string()),
    }
}

pub(crate) fn restart(exe: PathBuf) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        return Err(std::process::Command::new(exe).args(std::env::args().skip(1)).exec().to_string());
    }
    #[allow(unreachable_code)]
    {
        std::process::Command::new(exe).args(std::env::args().skip(1)).spawn().map_err(|e| e.to_string())?;
        std::process::exit(0)
    }
}
