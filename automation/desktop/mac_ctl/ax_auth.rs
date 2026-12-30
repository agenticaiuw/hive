//! Accessibility password-field discovery and verification helpers for macOS authentication dialogs.
use super::auth;
use super::ax::{
    attr_str, cached, cf_str, collect_from_app, copy_attr, is_settable, is_text_role,
    kCFBooleanTrue, normalize_role, AXUIElementCreateApplication, AXUIElementCreateSystemWide,
    AXUIElementGetPid, AXUIElementPerformAction, AXUIElementSetAttributeValue,
    AXUIElementSetMessagingTimeout, CFGetTypeID, CFNumberGetTypeID, CFNumberGetValue,
    CFStringGetLength, CFStringGetTypeID, CFTypeRef, CfRef,
};
use crate::os::{self, AXIsProcessTrusted};
use crate::ui;

pub struct PasswordField {
    el: CfRef,
    pub pid: i32,
    pub label: String,
    pub settable: bool,
    pub before_len: Option<usize>,
}

fn value_len(el: CFTypeRef) -> Option<usize> {
    if let Some(v) = copy_attr(el, "AXNumberOfCharacters") {
        let mut iv = 0i64;
        if unsafe { CFGetTypeID(v.ptr()) == CFNumberGetTypeID() && CFNumberGetValue(v.ptr(), 4, (&mut iv as *mut i64).cast()) } {
            return Some(iv.max(0) as usize);
        }
    }
    let (r, sr) = (attr_str(el, "AXRole"), attr_str(el, "AXSubrole"));
    if ui::is_sensitive_role(&r, &sr) { return None; }
    copy_attr(el, "AXValue").and_then(|v| unsafe {
        (CFGetTypeID(v.ptr()) == CFStringGetTypeID()).then(|| CFStringGetLength(v.ptr()).max(0) as usize)
    })
}

fn field_from_el(el: CfRef) -> PasswordField {
    let mut pid = 0i32;
    unsafe { AXUIElementGetPid(el.ptr(), &mut pid) };
    let role = attr_str(el.ptr(), "AXRole");
    let label = ["AXTitle", "AXDescription", "AXPlaceholderValue"]
        .iter()
        .map(|a| attr_str(el.ptr(), a))
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| normalize_role(&role));
    let settable = is_text_role(&role) && is_settable(el.ptr(), "AXValue");
    PasswordField { before_len: value_len(el.ptr()), el, pid, label, settable }
}

fn find_in_pid(pid: i32) -> Option<PasswordField> {
    let app_el = CfRef::own(unsafe { AXUIElementCreateApplication(pid) })?;
    unsafe { AXUIElementSetMessagingTimeout(app_el.ptr(), 0.8) };
    if let Some(f) = copy_attr(app_el.ptr(), "AXFocusedUIElement").map(field_from_el) {
        if f.settable || f.label.to_ascii_lowercase().contains("password") { return Some(f); }
    }
    collect_from_app(&app_el)
        .into_iter()
        .find(|c| {
            let (r, sr) = (attr_str(c.el.ptr(), "AXRole"), attr_str(c.el.ptr(), "AXSubrole"));
            ui::is_sensitive_role(&r, &sr) || (is_text_role(&r) && c.elem.label.to_ascii_lowercase().contains("password"))
        })
        .map(|c| field_from_el(c.el))
}

pub fn find_password_field(app: &str, index: Option<usize>) -> Option<PasswordField> {
    if !unsafe { AXIsProcessTrusted() } { return None; }
    if let Some(i) = index { return cached(i).ok().map(|(el, _, _, _)| field_from_el(el)); }
    if !app.trim().is_empty() {
        if let Ok((t, _)) = os::find_app_target(app) {
            if let Some(f) = find_in_pid(t.pid) { return Some(f); }
        }
    }
    if let Some(f) = CfRef::own(unsafe { AXUIElementCreateSystemWide() })
        .and_then(|s| copy_attr(s.ptr(), "AXFocusedUIElement"))
        .map(field_from_el)
    {
        return Some(f);
    }
    auth::auth_agent_pids().into_iter().find_map(find_in_pid)
}

pub fn set_password_value(pf: &PasswordField, secret: &str) -> Result<Option<usize>, String> {
    unsafe { AXUIElementSetMessagingTimeout(pf.el.ptr(), 1.5) };
    if let Some(k) = cf_str("AXFocused") { unsafe { AXUIElementSetAttributeValue(pf.el.ptr(), k.ptr(), kCFBooleanTrue) }; }
    let (Some(k), Some(v)) = (cf_str("AXValue"), cf_str(secret)) else { return Err("AXValue unavailable.".into()); };
    if unsafe { AXUIElementSetAttributeValue(pf.el.ptr(), k.ptr(), v.ptr()) } != 0 { return Err("AXValue rejected password.".into()); }
    crate::common::pause(50);
    Ok(value_len(pf.el.ptr()))
}

pub fn confirm_field(pf: &PasswordField) -> bool {
    cf_str("AXConfirm").is_some_and(|k| unsafe { AXUIElementPerformAction(pf.el.ptr(), k.ptr()) == 0 })
}

pub fn measure_field(pf: &PasswordField) -> Option<usize> { value_len(pf.el.ptr()) }

pub fn is_use_password_label(label: &str) -> bool {
    let l = label.trim().trim_end_matches(['.', '…']).trim().to_ascii_lowercase();
    l == "use password" || l == "enter password"
}

pub fn click_use_password_button() -> bool {
    if !unsafe { AXIsProcessTrusted() } { return false; }
    let mut apps: Vec<CfRef> = CfRef::own(unsafe { AXUIElementCreateSystemWide() })
        .and_then(|s| copy_attr(s.ptr(), "AXFocusedApplication"))
        .into_iter()
        .collect();
    for pid in auth::auth_agent_pids() {
        if let Some(a) = CfRef::own(unsafe { AXUIElementCreateApplication(pid) }) { apps.push(a); }
    }
    for app_el in apps {
        unsafe { AXUIElementSetMessagingTimeout(app_el.ptr(), 0.8) };
        for c in collect_from_app(&app_el) {
            if c.elem.role == "button" && c.elem.enabled && is_use_password_label(&c.elem.label) {
                if cf_str("AXPress").is_some_and(|k| unsafe { AXUIElementPerformAction(c.el.ptr(), k.ptr()) == 0 }) {
                    return true;
                }
                let (cx, cy) = c.elem.center();
                if os::click_screen_fallback(None, cx, cy).is_ok() { return true; }
            }
        }
    }
    false
}
