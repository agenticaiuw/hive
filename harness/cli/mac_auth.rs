use super::{app_name_for_pid, ax, handed, press, target_for, type_into, AXIsProcessTrusted, Target};
use crate::common::pause;
use objc2::runtime::AnyObject;
use objc2_foundation::NSString;
use std::process::Command;

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn IsSecureEventInputEnabled() -> bool;
}

pub fn virtual_hid_installed() -> bool {
    std::path::Path::new("/Library/Application Support/org.pqrs/Karabiner-DriverKit-VirtualHIDDevice").exists()
}

pub(super) fn is_system_auth_proc(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    ["securityagent", "authenticationservices", "localauthentication", "coreservicesuiagent", "amsengagement"]
        .iter()
        .any(|k| l.contains(k))
}

pub(super) fn auth_agent_pids() -> Vec<i32> {
    let mut pids = Vec::new();
    unsafe {
        let ws: *mut AnyObject = objc2::msg_send![objc2::class!(NSWorkspace), sharedWorkspace];
        if ws.is_null() { return pids; }
        let apps: *mut AnyObject = objc2::msg_send![ws, runningApplications];
        if apps.is_null() { return pids; }
        let n: usize = objc2::msg_send![apps, count];
        for i in 0..n {
            let app: *mut AnyObject = objc2::msg_send![apps, objectAtIndex: i];
            if app.is_null() { continue; }
            let bid: *mut NSString = objc2::msg_send![app, bundleIdentifier];
            let name: *mut NSString = objc2::msg_send![app, localizedName];
            let s_bid = if bid.is_null() { String::new() } else { (*bid).to_string() };
            let s_name = if name.is_null() { String::new() } else { (*name).to_string() };
            if is_system_auth_proc(&s_bid) || is_system_auth_proc(&s_name) {
                let pid: i32 = objc2::msg_send![app, processIdentifier];
                if pid > 0 && !pids.contains(&pid) { pids.push(pid); }
            }
        }
    }
    pids
}

pub(super) fn check_bg_password_target(bg_pid: Option<i32>, focused_pid: Option<i32>, focused_proc: &str, secure_input: bool) -> Result<(), String> {
    let Some(bp) = bg_pid else { return Ok(()); };
    if let Some(fp) = focused_pid.filter(|&p| p > 0 && p != bp) {
        let who = if focused_proc.trim().is_empty() { "an out-of-process macOS dialog" } else { focused_proc.trim() };
        return Err(format!("Focused password dialog belongs to {who} (pid {fp}), not the background app window (pid {bp}). Call mac_take_over(why, minutes) so Hive can type directly into the dialog."));
    }
    if is_system_auth_proc(focused_proc) || (secure_input && focused_pid.is_none()) {
        return Err("macOS Secure Event Input / system auth dialog is active and cannot receive background per-app typing. Call mac_take_over(why, minutes) to type directly into the dialog.".into());
    }
    Ok(())
}

pub(super) fn verify_password_entry(before_len: Option<usize>, after_len: Option<usize>, target_is_mac: bool, secure_input: bool) -> Result<&'static str, String> {
    if after_len == Some(0) {
        return Err(if target_is_mac {
            if secure_input {
                if virtual_hid_installed() {
                    "Password field is still empty after typing — macOS Secure Event Input blocked CGEventPost (Karabiner VirtualHIDDevice is detected on this Mac; enable rootd/VirtualHID bridge for hardware-level entry, or type/Touch ID now)."
                } else {
                    "Password field is still empty after typing — macOS Secure Event Input blocked automated entry on this protected dialog. Keep the dialog open and pause with end_turn(done=false) so the owner can type or use Touch ID."
                }
            } else {
                "Password field is still empty after typing (field did not accept keyboard input — click the Password field first or verify focus)."
            }
        } else {
            "Password field in background window is still empty (background per-app typing did not reach this sheet). Call mac_take_over(why, minutes) to type directly into the dialog."
        }.into());
    }
    if after_len.is_some_and(|n| n > before_len.unwrap_or(0)) { return Ok("Verified password entry."); }
    if secure_input && !target_is_mac {
        return Err("macOS Secure Event Input is active in background app mode; call mac_take_over(why, minutes) to type directly into this password prompt.".into());
    }
    Ok("Typed password.")
}

pub fn type_password(secret: &str, app: &str, index: Option<usize>, enter: bool) -> Result<String, String> {
    if !unsafe { AXIsProcessTrusted() } {
        return Err("macOS isn't letting Hive control this Mac yet: enable Hive in System Settings > Privacy & Security > Accessibility.".into());
    }
    if secret.is_empty() { return Err("Saved credential is empty.".into()); }
    let has_mac = handed();
    let pf = ax::find_password_field(app, index);
    if let Some(ref f) = pf {
        if f.settable && (index.is_some() || !has_mac) {
            if let Ok(after) = ax::set_password_value(f, secret) {
                if after.is_some_and(|n| n > f.before_len.unwrap_or(0)) || after.is_none() {
                    if enter && !ax::confirm_field(f) {
                        if has_mac { let _ = press(Target::Mac, 36, 0); }
                        else if let Ok(t) = target_for(app) { let _ = press(t, 36, 0); }
                    }
                    return Ok(format!("Entered password into {:?} via Accessibility{}", f.label, if enter { " and submitted." } else { "." }));
                }
            }
        }
    }
    let t = if has_mac {
        Target::Mac
    } else {
        let bg = target_for(app)?;
        let bg_pid = match bg { Target::App(a) => Some(a.pid), Target::Mac => None };
        let fpid = pf.as_ref().map(|p| p.pid).filter(|&p| p > 0);
        let fproc = fpid.map(app_name_for_pid).unwrap_or_default();
        check_bg_password_target(bg_pid, fpid, &fproc, unsafe { IsSecureEventInputEnabled() })?;
        bg
    };
    let before = pf.as_ref().and_then(|p| p.before_len);
    type_into(t, secret)?;
    pause(60);
    let after = pf.as_ref().and_then(ax::measure_field).or_else(|| ax::find_password_field(app, index).and_then(|p| p.before_len));
    let msg = verify_password_entry(before, after, matches!(t, Target::Mac), unsafe { IsSecureEventInputEnabled() })?;
    if enter { press(t, 36, 0)?; return Ok(format!("{msg} Pressed Return.")); }
    Ok(msg.into())
}

pub fn authenticate(app: &str, index: Option<usize>, enter: bool) -> Result<String, String> {
    let switched = if index.is_none() && ax::click_use_password_button() { pause(350); true } else { false };
    let mut secret = read_device_credential("mac")?;
    let res = std::str::from_utf8(&secret)
        .map_err(|_| "Saved Mac credential isn't UTF-8.".to_string())
        .and_then(|s| type_password(s, app, index, enter))
        .map(|m| if switched { format!("Clicked 'Use Password...' and {m}") } else { m });
    for b in &mut secret { unsafe { std::ptr::write_volatile(b, 0); } }
    res
}

fn read_device_credential(acc_name: &str) -> Result<Vec<u8>, String> {
    let saved = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", "local.personal-agent.authentication", "-a", acc_name, "-w"])
        .output()
        .map_err(|e| format!("Saved credential unavailable: {e}"))?;
    if !saved.status.success() { return Err("Saved credential unavailable in macOS Keychain.".into()); }
    let mut b = saved.stdout;
    if b.last() == Some(&b'\n') { b.pop(); }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_verification_catches_out_of_process_sheets_and_empty_fields() {
        let mismatch = check_bg_password_target(Some(18071), Some(20442), "AuthenticationServicesAgent", false).unwrap_err();
        assert!(mismatch.contains("mac_take_over") && mismatch.contains("20442"));
        let sec = check_bg_password_target(Some(18246), None, "", true).unwrap_err();
        assert!(sec.contains("Secure Event Input") && sec.contains("mac_take_over"));
        assert!(check_bg_password_target(Some(18071), Some(18071), "App Store", false).is_ok());
        assert!(check_bg_password_target(None, Some(20442), "SecurityAgent", true).is_ok());
        let blocked = verify_password_entry(Some(0), Some(0), true, true).unwrap_err();
        assert!(blocked.contains("still empty") && blocked.contains("Secure Event Input"));
        let bg_empty = verify_password_entry(Some(0), Some(0), false, false).unwrap_err();
        assert!(bg_empty.contains("still empty") && bg_empty.contains("mac_take_over"));
        assert_eq!(verify_password_entry(Some(0), Some(14), true, true).unwrap(), "Verified password entry.");
        assert_eq!(verify_password_entry(None, None, true, true).unwrap(), "Typed password.");
        assert!(verify_password_entry(None, None, false, true).unwrap_err().contains("mac_take_over"));
        assert!(ax::is_use_password_label("Use Password...") && ax::is_use_password_label("Use Password…") && !ax::is_use_password_label("Forgot Password"));
    }
}
