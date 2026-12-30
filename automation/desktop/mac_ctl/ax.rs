//! macOS Accessibility (AXUIElement) UI tree inspection, pressing, and value editing.
pub(super) use super::ax_auth::{
    click_use_password_button, confirm_field, find_password_field, measure_field,
    set_password_value,
};
#[cfg(test)]
pub(super) use super::ax_auth::is_use_password_label;
use crate::os::{self, AXIsProcessTrusted};
use crate::ui::{self, UiElem, MAX_ITEMS};
use std::{ffi::c_void, sync::Mutex};

pub(super) type CFTypeRef = *const c_void;
const K_UTF8: u32 = 0x0800_0100;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint { x: f64, y: f64 }
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize { width: f64, height: f64 }

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    pub(super) fn CFGetTypeID(cf: CFTypeRef) -> usize;
    pub(super) fn CFStringGetTypeID() -> usize;
    fn CFStringCreateWithBytes(alloc: CFTypeRef, b: *const u8, n: isize, enc: u32, ext: bool) -> CFTypeRef;
    pub(super) fn CFStringGetLength(s: CFTypeRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(n: isize, enc: u32) -> isize;
    fn CFStringGetCString(s: CFTypeRef, buf: *mut u8, max: isize, enc: u32) -> bool;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(arr: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(arr: CFTypeRef, i: isize) -> CFTypeRef;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(b: CFTypeRef) -> bool;
    pub(super) static kCFBooleanTrue: CFTypeRef;
    pub(super) fn CFNumberGetTypeID() -> usize;
    pub(super) fn CFNumberGetValue(num: CFTypeRef, kind: isize, ptr: *mut c_void) -> bool;
}
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    pub(super) fn AXUIElementCreateSystemWide() -> CFTypeRef;
    pub(super) fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    pub(super) fn AXUIElementGetPid(el: CFTypeRef, pid: *mut i32) -> i32;
    pub(super) fn AXUIElementSetMessagingTimeout(el: CFTypeRef, secs: f32) -> i32;
    fn AXUIElementCopyAttributeValue(el: CFTypeRef, attr: CFTypeRef, val: *mut CFTypeRef) -> i32;
    fn AXUIElementIsAttributeSettable(el: CFTypeRef, attr: CFTypeRef, ok: *mut bool) -> i32;
    pub(super) fn AXUIElementSetAttributeValue(el: CFTypeRef, attr: CFTypeRef, val: CFTypeRef) -> i32;
    fn AXUIElementCopyActionNames(el: CFTypeRef, names: *mut CFTypeRef) -> i32;
    pub(super) fn AXUIElementPerformAction(el: CFTypeRef, action: CFTypeRef) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(val: CFTypeRef, kind: u32, ptr: *mut c_void) -> bool;
}

pub(super) struct CfRef(CFTypeRef);
unsafe impl Send for CfRef {}
impl CfRef {
    pub(super) fn own(p: CFTypeRef) -> Option<Self> { (!p.is_null()).then_some(Self(p)) }
    fn retain(p: CFTypeRef) -> Option<Self> { (!p.is_null()).then(|| { unsafe { CFRetain(p) }; Self(p) }) }
    pub(super) fn ptr(&self) -> CFTypeRef { self.0 }
}
impl Drop for CfRef { fn drop(&mut self) { unsafe { CFRelease(self.0) }; } }

pub(super) fn cf_str(s: &str) -> Option<CfRef> {
    CfRef::own(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, K_UTF8, false) })
}

fn cf_to_string(v: CFTypeRef) -> Option<String> {
    if v.is_null() { return None; }
    unsafe {
        let tid = CFGetTypeID(v);
        if tid == CFStringGetTypeID() {
            let max = CFStringGetMaximumSizeForEncoding(CFStringGetLength(v), K_UTF8) + 1;
            if max <= 1 { return Some(String::new()); }
            let mut buf = vec![0u8; max as usize];
            if CFStringGetCString(v, buf.as_mut_ptr(), max, K_UTF8) {
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                return Some(String::from_utf8_lossy(&buf[..end]).into_owned());
            }
        } else if tid == CFBooleanGetTypeID() {
            return Some(if CFBooleanGetValue(v) { "true" } else { "false" }.into());
        } else if tid == CFNumberGetTypeID() {
            let (mut iv, mut fv) = (0i64, 0f64);
            if CFNumberGetValue(v, 4, (&mut iv as *mut i64).cast()) { return Some(iv.to_string()); }
            if CFNumberGetValue(v, 6, (&mut fv as *mut f64).cast()) { return Some(format!("{fv:.2}")); }
        }
    }
    None
}

pub(super) fn copy_attr(el: CFTypeRef, attr: &str) -> Option<CfRef> {
    let k = cf_str(attr)?;
    let mut o: CFTypeRef = std::ptr::null();
    (unsafe { AXUIElementCopyAttributeValue(el, k.ptr(), &mut o) } == 0).then(|| CfRef::own(o)).flatten()
}
pub(super) fn attr_str(el: CFTypeRef, attr: &str) -> String { copy_attr(el, attr).and_then(|v| cf_to_string(v.ptr())).unwrap_or_default() }
fn attr_bool(el: CFTypeRef, attr: &str, d: bool) -> bool {
    copy_attr(el, attr).and_then(|v| unsafe { (CFGetTypeID(v.ptr()) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(v.ptr())) }).unwrap_or(d)
}
fn ax_val<T: Default>(el: CFTypeRef, attr: &str, kind: u32) -> Option<T> {
    let v = copy_attr(el, attr)?;
    let mut out = T::default();
    unsafe { (CFGetTypeID(v.ptr()) == AXValueGetTypeID() && AXValueGetValue(v.ptr(), kind, (&mut out as *mut T).cast())).then_some(out) }
}
fn cf_array(arr: &CfRef) -> Vec<CFTypeRef> {
    unsafe { if CFGetTypeID(arr.ptr()) != CFArrayGetTypeID() { return vec![]; } (0..CFArrayGetCount(arr.ptr()).max(0)).map(|i| CFArrayGetValueAtIndex(arr.ptr(), i)).collect() }
}
fn attr_children(el: CFTypeRef, attr: &str) -> Vec<CfRef> { copy_attr(el, attr).map(|a| cf_array(&a).into_iter().filter_map(CfRef::retain).collect()).unwrap_or_default() }
fn action_names(el: CFTypeRef) -> Vec<String> {
    let mut o: CFTypeRef = std::ptr::null();
    if unsafe { AXUIElementCopyActionNames(el, &mut o) } != 0 { return vec![]; }
    CfRef::own(o).map(|a| cf_array(&a).into_iter().filter_map(cf_to_string).collect()).unwrap_or_default()
}
pub(super) fn is_settable(el: CFTypeRef, attr: &str) -> bool {
    let Some(k) = cf_str(attr) else { return false };
    let mut ok = false;
    unsafe { AXUIElementIsAttributeSettable(el, k.ptr(), &mut ok) == 0 && ok }
}
pub(super) fn normalize_role(ax: &str) -> String {
    match ax.strip_prefix("AX").unwrap_or(ax).to_lowercase().as_str() {
        "statictext" => "text".into(), "popupbutton" => "popup".into(), "radiobutton" => "radio".into(), "disclosuretriangle" => "disclosure".into(), r => r.into(),
    }
}
fn is_container_role(ax: &str) -> bool {
    ["Application", "Window", "Group", "ScrollArea", "SplitGroup", "LayoutArea", "WebArea", "List", "Table", "Outline", "Unknown", "GenericElement", "Section", "Toolbar", "Sheet", "Drawer", "Popover"].contains(&ax.strip_prefix("AX").unwrap_or(ax))
}
pub(super) fn is_text_role(ax: &str) -> bool {
    ["TextField", "TextArea", "SearchField", "ComboBox", "SecureTextField"].contains(&ax.strip_prefix("AX").unwrap_or(ax))
}

pub(super) struct CachedElem { pub(super) el: CfRef, pub(super) elem: UiElem, ax_actions: Vec<String> }
struct UiCache { target: Option<os::AppTarget>, elems: Vec<CachedElem> }
static CACHE: Mutex<UiCache> = Mutex::new(UiCache { target: None, elems: Vec::new() });

fn walk(el: &CfRef, depth: usize, visited: &mut usize, out: &mut Vec<CachedElem>) {
    if depth > 28 || *visited >= 3000 || out.len() >= MAX_ITEMS { return; }
    *visited += 1;
    let (raw_role, subrole) = (attr_str(el.ptr(), "AXRole"), attr_str(el.ptr(), "AXSubrole"));
    if let (Some(pt), Some(sz)) = (ax_val::<CGPoint>(el.ptr(), "AXPosition", 1), ax_val::<CGSize>(el.ptr(), "AXSize", 2)) {
        if sz.width >= 1.0 && sz.height >= 1.0 {
            let label = ui::clean_text(&["AXTitle", "AXDescription", "AXPlaceholderValue"].iter().map(|a| attr_str(el.ptr(), a)).find(|s| !s.is_empty()).unwrap_or_default(), 80);
            let value = if ui::is_sensitive_role(&raw_role, &subrole) { String::new() } else { ui::clean_text(&attr_str(el.ptr(), "AXValue"), 80) };
            let ax_actions = action_names(el.ptr());
            let (pressable, settable) = (
                ax_actions.iter().any(|a| matches!(a.as_str(), "AXPress" | "AXConfirm" | "AXOpen" | "AXShowMenu")),
                is_text_role(&raw_role) && is_settable(el.ptr(), "AXValue"),
            );
            if if is_container_role(&raw_role) { pressable && (!label.is_empty() || !value.is_empty()) } else { pressable || settable || !label.is_empty() || !value.is_empty() } {
                let mut actions = Vec::new();
                if pressable { actions.push("press".into()); }
                if settable { actions.push("set_value".into()); }
                if let Some(kept) = CfRef::retain(el.ptr()) {
                    out.push(CachedElem { el: kept, elem: UiElem { role: normalize_role(&raw_role), label, value, x: pt.x, y: pt.y, w: sz.width, h: sz.height, enabled: attr_bool(el.ptr(), "AXEnabled", true), actions }, ax_actions });
                }
            }
        }
    }
    let mut ch = attr_children(el.ptr(), "AXVisibleChildren");
    if ch.is_empty() { ch = attr_children(el.ptr(), "AXChildren"); }
    for c in &ch { if *visited >= 3000 || out.len() >= MAX_ITEMS { break; } walk(c, depth + 1, visited, out); }
}

pub(super) fn collect_from_app(app_el: &CfRef) -> Vec<CachedElem> {
    let root = copy_attr(app_el.ptr(), "AXFocusedWindow")
        .or_else(|| attr_children(app_el.ptr(), "AXWindows").into_iter().next())
        .or_else(|| CfRef::retain(app_el.ptr()));
    let (mut visited, mut out) = (0, Vec::new());
    if let Some(r) = root { walk(&r, 0, &mut visited, &mut out); }
    out
}

fn require_trusted() -> Result<(), String> {
    if unsafe { AXIsProcessTrusted() } { Ok(()) } else { Err("Enable Hive in System Settings > Accessibility.".into()) }
}

pub(super) fn cached(index: usize) -> Result<(CfRef, UiElem, Vec<String>, Option<os::AppTarget>), String> {
    let c = CACHE.lock().unwrap();
    let e = c.elems.get(index).ok_or_else(|| format!("No cached UI element [{index}]. Call read first."))?;
    Ok((CfRef::retain(e.el.ptr()).ok_or("invalid UI handle")?, e.elem.clone(), e.ax_actions.clone(), c.target))
}

pub fn read_ui(app: &str, query: &str) -> Result<String, String> {
    require_trusted()?;
    let (app_el, header, target) = if app.trim().is_empty() {
        let sys = CfRef::own(unsafe { AXUIElementCreateSystemWide() }).ok_or("couldn't create macOS Accessibility handle")?;
        let focused = copy_attr(sys.ptr(), "AXFocusedApplication").ok_or("macOS reported no focused app")?;
        let mut pid = 0i32;
        unsafe { AXUIElementGetPid(focused.ptr(), &mut pid) };
        let title = attr_str(focused.ptr(), "AXTitle");
        (focused, if title.is_empty() { format!("Frontmost app (pid {pid})") } else { format!("App: {title} (pid {pid})") }, None)
    } else {
        let (t, desc) = os::find_app_target(app)?;
        (CfRef::own(unsafe { AXUIElementCreateApplication(t.pid) }).ok_or_else(|| format!("couldn't open Accessibility handle for {app}"))?, format!("App: {desc} (pid {})", t.pid), Some(t))
    };
    unsafe { AXUIElementSetMessagingTimeout(app_el.ptr(), 1.0) };
    let mut found = collect_from_app(&app_el);
    if found.len() < 5 {
        if let Some(k) = cf_str("AXEnhancedUserInterface") {
            if unsafe { AXUIElementSetAttributeValue(app_el.ptr(), k.ptr(), kCFBooleanTrue) } == 0 {
                let r = collect_from_app(&app_el);
                if r.len() > found.len() { found = r; }
            }
        }
    }
    let summary: Vec<UiElem> = found.iter().map(|c| c.elem.clone()).collect();
    let text = ui::format_tree(&header, &summary, query);
    *CACHE.lock().unwrap() = UiCache { target, elems: found };
    Ok(text)
}

pub fn press_ui(index: usize) -> Result<String, String> {
    require_trusted()?;
    let (el, elem, ax_actions, target) = cached(index)?;
    unsafe { AXUIElementSetMessagingTimeout(el.ptr(), 1.5) };
    let mut tries: Vec<&str> = ["AXPress", "AXConfirm", "AXOpen", "AXShowMenu"].into_iter().filter(|a| ax_actions.iter().any(|h| h == a)).collect();
    if tries.is_empty() { tries.push("AXPress"); }
    for act in tries {
        if let Some(k) = cf_str(act) {
            if unsafe { AXUIElementPerformAction(el.ptr(), k.ptr()) } == 0 {
                return Ok(format!("Pressed [{index}] {} {:?} via {act}.", elem.role, elem.label));
            }
        }
    }
    let (cx, cy) = elem.center();
    if os::click_screen_fallback(target, cx, cy).is_ok() {
        return Ok(format!("Clicked [{index}] {} {:?} at ({cx:.0}, {cy:.0}).", elem.role, elem.label));
    }
    Err(format!("Element [{index}] {} {:?} at ({cx:.0}, {cy:.0}) did not accept AXPress.", elem.role, elem.label))
}

pub fn set_value_ui(index: usize, text: &str) -> Result<String, String> {
    require_trusted()?;
    let (el, elem, _, target) = cached(index)?;
    unsafe { AXUIElementSetMessagingTimeout(el.ptr(), 1.5) };
    if let Some(k) = cf_str("AXFocused") { unsafe { AXUIElementSetAttributeValue(el.ptr(), k.ptr(), kCFBooleanTrue) }; }
    if let (Some(k), Some(v)) = (cf_str("AXValue"), cf_str(text)) {
        if unsafe { AXUIElementSetAttributeValue(el.ptr(), k.ptr(), v.ptr()) } == 0 {
            return Ok(format!("Set value on [{index}] {} {:?}.", elem.role, elem.label));
        }
    }
    let (cx, cy) = elem.center();
    if os::click_screen_fallback(target, cx, cy).is_ok() {
        crate::common::pause(60);
        if os::type_text_fallback(target, text).is_ok() {
            return Ok(format!("Focused and typed into [{index}] {} {:?}.", elem.role, elem.label));
        }
    }
    Err(format!("Element [{index}] {} {:?} at ({cx:.0}, {cy:.0}) does not allow setting AXValue directly.", elem.role, elem.label))
}
