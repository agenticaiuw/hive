use crate::config::release;
use crate::updater::restart;
use std::io::Read;
use std::path::{Path, PathBuf};

pub(crate) fn is_installed_app_path(app: &Path) -> bool {
    app.file_name().is_some_and(|n| n == "Hive.app") && app.parent().is_some_and(|p| p == Path::new("/Applications") || p.ends_with("Applications"))
}

pub(crate) fn app() -> Option<PathBuf> {
    cfg!(target_os = "macos").then(|| std::env::current_exe().ok()?.ancestors().find(|d| d.extension().is_some_and(|x| x == "app")).map(PathBuf::from)).flatten()
}

pub(crate) fn atomic_swap_bundle(new: &Path, app: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        extern "C" { fn renamex_np(from: *const std::ffi::c_char, to: *const std::ffi::c_char, flags: u32) -> i32; }
        if let (Ok(a), Ok(b)) = (CString::new(new.as_os_str().as_encoded_bytes()), CString::new(app.as_os_str().as_encoded_bytes())) {
            if unsafe { renamex_np(a.as_ptr(), b.as_ptr(), 0x0000_0002) } == 0 { return Ok(()); }
        }
    }
    let old = app.with_extension("old");
    std::fs::remove_dir_all(&old).ok();
    std::fs::rename(app, &old).and_then(|_| std::fs::rename(new, app)).map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(&old).ok();
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AppUpdateAction {
    StagePending,
    SwapAndRestart,
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn choose_app_update_action(hive_ide_running: bool) -> AppUpdateAction {
    if hive_ide_running { AppUpdateAction::StagePending } else { AppUpdateAction::SwapAndRestart }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn is_notarized_and_stapled_result(spctl_ok: bool, stapler_ok: bool) -> bool {
    spctl_ok && stapler_ok
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn stale_safari_plugin_paths(pluginkit_output: &str, expected_appex: &Path) -> Vec<String> {
    let want = expected_appex.to_string_lossy();
    let mut out = Vec::new();
    for raw in pluginkit_output.lines() {
        let line = raw.trim();
        let path = line
            .rsplit_once('\t')
            .map(|(_, p)| p.trim())
            .or_else(|| line.rfind(" /").map(|i| line[i + 1..].trim()))
            .unwrap_or("");
        if path.starts_with('/') && path.ends_with(".appex") && path != want.as_ref() && !out.iter().any(|x| x == path) {
            out.push(path.to_string());
        }
    }
    out
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn stage_pending_app_bundle(new_app: &Path, pending_dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(pending_dir).map_err(|e| e.to_string())?;
    let tmp = pending_dir.join(format!(".Hive.app.tmp.{}", std::process::id()));
    let dest = pending_dir.join("Hive.app");
    std::fs::remove_dir_all(&tmp).ok();
    #[cfg(target_os = "macos")]
    {
        let ok = std::process::Command::new("/usr/bin/ditto")
            .args(["--noqtn"])
            .arg(new_app)
            .arg(&tmp)
            .status()
            .map_err(|e| e.to_string())?
            .success();
        if !ok {
            std::fs::remove_dir_all(&tmp).ok();
            return Err("failed to stage Hive.app into pending-update".into());
        }
    }
    #[cfg(not(target_os = "macos"))]
    std::fs::rename(new_app, &tmp).map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(&dest).ok();
    std::fs::rename(&tmp, &dest).map_err(|e| {
        std::fs::remove_dir_all(&tmp).ok();
        e.to_string()
    })?;
    Ok(dest)
}

#[cfg(target_os = "macos")]
fn is_hive_ide_running() -> bool {
    std::process::Command::new("/usr/bin/pgrep")
        .args(["-x", "HiveIDE"])
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(target_os = "macos")]
fn pending_update_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/hive/pending-update")
}

pub(crate) fn download_app(app: &Path, package: &str, want: &str) -> Result<(), String> {
    let mut bytes = Vec::new();
    release("Hive-Mac.zip")?.into_reader().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let dir = app.with_extension("update");
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Hive-Mac.zip"), bytes).map_err(|e| e.to_string())?;
    let new = dir.join("Hive.app");
    let ok = std::process::Command::new("ditto").args(["-x", "-k"]).arg(dir.join("Hive-Mac.zip")).arg(&dir).status().map_err(|e| e.to_string())?.success();
    let got = std::process::Command::new(new.join("Contents/MacOS").join(package)).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if !ok || got.is_empty() || !(got.starts_with(want) || want.starts_with(got.as_str())) {
        std::fs::remove_dir_all(&dir).ok();
        return Err(format!("build is {got:?}, not {want} yet"));
    }
    #[cfg(target_os = "macos")]
    {
        let spctl_ok = std::process::Command::new("/usr/sbin/spctl").args(["-a", "-t", "exec", "-vv"]).arg(&new).status().is_ok_and(|s| s.success());
        let stapler_ok = spctl_ok && std::process::Command::new("/usr/bin/xcrun").args(["stapler", "validate"]).arg(&new).status().is_ok_and(|s| s.success());
        if !is_notarized_and_stapled_result(spctl_ok, stapler_ok) {
            std::fs::remove_dir_all(&dir).ok();
            return Err("refusing unnotarized or unstapled Hive.app update".into());
        }
        // Never overwrite /Applications/Hive.app while HiveIDE is actively running; stage pending instead.
        if choose_app_update_action(is_hive_ide_running()) == AppUpdateAction::StagePending {
            let res = stage_pending_app_bundle(&new, &pending_update_dir());
            std::fs::remove_dir_all(&dir).ok();
            return res.map(|_| ());
        }
    }
    atomic_swap_bundle(&new, app)?;
    #[cfg(target_os = "macos")]
    {
        let lsreg = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
        let stale_new = app.with_extension("app.new");
        let _ = std::process::Command::new("/usr/bin/pluginkit").arg("-r").arg(new.join("Contents/PlugIns/Safari.appex")).status();
        let _ = std::process::Command::new(lsreg).arg("-u").arg(&new).status();
        if stale_new.exists() {
            let _ = std::process::Command::new("/usr/bin/pluginkit").arg("-r").arg(stale_new.join("Contents/PlugIns/Safari.appex")).status();
            let _ = std::process::Command::new(lsreg).arg("-u").arg(&stale_new).status();
            std::fs::remove_dir_all(&stale_new).ok();
        }
        std::fs::remove_dir_all(&dir).ok();
        let _ = std::process::Command::new(lsreg).arg("-f").arg(app).status();
        let appex = app.join("Contents/PlugIns/Safari.appex");
        if let Ok(out) = std::process::Command::new("/usr/bin/pluginkit").args(["-m", "-v", "-i", "app.hive.mac.safari"]).output() {
            for stale in stale_safari_plugin_paths(&String::from_utf8_lossy(&out.stdout), &appex) {
                let _ = std::process::Command::new("/usr/bin/pluginkit").args(["-r", &stale]).status();
            }
        }
        if appex.is_dir() {
            let _ = std::process::Command::new("/usr/bin/pluginkit").arg("-a").arg(&appex).status();
            let _ = std::process::Command::new("/usr/bin/pluginkit").args(["-e", "use", "-i", "app.hive.mac.safari"]).status();
        }
        if let Ok(uid_out) = std::process::Command::new("id").arg("-u").output() {
            let uid = String::from_utf8_lossy(&uid_out.stdout).trim().to_string();
            if !uid.is_empty() { let _ = std::process::Command::new("launchctl").args(["kickstart", "-k", &format!("gui/{uid}/app.hive.server")]).status(); }
        }
    }
    #[cfg(not(target_os = "macos"))]
    std::fs::remove_dir_all(&dir).ok();
    restart(app.join("Contents/MacOS").join(package))
}
