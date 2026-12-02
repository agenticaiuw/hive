//! macOS Accessibility (AXUIElement) live UI-tree reader and element-level actuator.
//! Works in the background on any app by name (or the frontmost app) without moving the owner's cursor or requiring
//! mac_take_over, using only the Accessibility permission Hive already requests.
use crate::os::{self, AXIsProcessTrusted};
use crate::ui::{self, UiElem, MAX_ITEMS};
use std::ffi::c_void;
use std::sync::Mutex;

type CFTypeRef = *const c_void;
type AXUIElementRef = *const c_void;
type CFIndex = isize;
type CFTypeID = usize;
type AXError = i32;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT64_TYPE: CFIndex = 4;
const K_CF_NUMBER_FLOAT64_TYPE: CFIndex = 6;
const K_AX_VALUE_CGPOINT_TYPE: u32 = 1;
const K_AX_VALUE_CGSIZE_TYPE: u32 = 2;

const MAX_DEPTH: usize = 16;
const MAX_VISITED: usize = 1500;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFStringCreateWithBytes(
        alloc: CFTypeRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external: bool,
    ) -> CFTypeRef;
    fn CFStringGetLength(s: CFTypeRef) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: u32) -> CFIndex;
    fn CFStringGetCString(s: CFTypeRef, buf: *mut u8, buf_size: CFIndex, encoding: u32) -> bool;
    fn CFArrayGetTypeID() -> CFTypeID;
    fn CFArrayGetCount(arr: CFTypeRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(arr: CFTypeRef, idx: CFIndex) -> CFTypeRef;
    fn CFBooleanGetTypeID() -> CFTypeID;
    fn CFBooleanGetValue(b: CFTypeRef) -> bool;
    static kCFBooleanTrue: CFTypeRef;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFNumberGetValue(num: CFTypeRef, the_type: CFIndex, value_ptr: *mut c_void) -> bool;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> AXError;
    fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, timeout_in_seconds: f32) -> AXError;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementIsAttributeSettable(
        element: AXUIElementRef,
        attribute: CFTypeRef,
        settable: *mut bool,
    ) -> AXError;
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFTypeRef,
        value: CFTypeRef,
    ) -> AXError;
    fn AXUIElementCopyActionNames(element: AXUIElementRef, names: *mut CFTypeRef) -> AXError;
    fn AXUIElementPerformAction(element: AXUIElementRef, action: CFTypeRef) -> AXError;
    fn AXValueGetTypeID() -> CFTypeID;
    fn AXValueGetValue(value: CFTypeRef, the_type: u32, value_ptr: *mut c_void) -> bool;
}

/// Owned CoreFoundation / AXUIElement reference, released automatically on drop.
struct CfRef(CFTypeRef);

// AXUIElementRef and immutable CF values are safe to hold across threads behind a Mutex.
unsafe impl Send for CfRef {}

impl CfRef {
    fn own(ptr: CFTypeRef) -> Option<Self> {
        (!ptr.is_null()).then_some(Self(ptr))
    }

    fn retain(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            return None;
        }
        unsafe { CFRetain(ptr) };
        Some(Self(ptr))
    }

    fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfRef {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

fn cf_str(s: &str) -> Option<CfRef> {
    let p = unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            s.as_ptr(),
            s.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
            false,
        )
    };
    CfRef::own(p)
}

fn cf_to_string(v: CFTypeRef) -> Option<String> {
    if v.is_null() {
        return None;
    }
    unsafe {
        let tid = CFGetTypeID(v);
        if tid == CFStringGetTypeID() {
            let len = CFStringGetLength(v);
            let max = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
            if max <= 1 {
                return Some(String::new());
            }
            let mut buf = vec![0u8; max as usize];
            if CFStringGetCString(v, buf.as_mut_ptr(), max, K_CF_STRING_ENCODING_UTF8) {
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                return Some(String::from_utf8_lossy(&buf[..end]).into_owned());
            }
            return None;
        }
        if tid == CFBooleanGetTypeID() {
            return Some(if CFBooleanGetValue(v) { "true" } else { "false" }.into());
        }
        if tid == CFNumberGetTypeID() {
            let mut iv: i64 = 0;
            if CFNumberGetValue(v, K_CF_NUMBER_SINT64_TYPE, (&mut iv as *mut i64).cast()) {
                return Some(iv.to_string());
            }
            let mut fv: f64 = 0.0;
            if CFNumberGetValue(v, K_CF_NUMBER_FLOAT64_TYPE, (&mut fv as *mut f64).cast()) {
                return Some(format!("{fv:.2}"));
            }
        }
    }
    None
}

fn copy_attr(el: AXUIElementRef, attr: &str) -> Option<CfRef> {
    let key = cf_str(attr)?;
    let mut out: CFTypeRef = std::ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(el, key.as_ptr(), &mut out) };
    if err == 0 {
        CfRef::own(out)
    } else {
        None
    }
}

fn attr_string(el: AXUIElementRef, attr: &str) -> String {
    copy_attr(el, attr)
        .and_then(|v| cf_to_string(v.as_ptr()))
        .unwrap_or_default()
}

fn attr_bool(el: AXUIElementRef, attr: &str, default: bool) -> bool {
    copy_attr(el, attr)
        .and_then(|v| unsafe {
            (CFGetTypeID(v.as_ptr()) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(v.as_ptr()))
        })
        .unwrap_or(default)
}

fn attr_point(el: AXUIElementRef, attr: &str) -> Option<CGPoint> {
    let v = copy_attr(el, attr)?;
    let mut pt = CGPoint::default();
    let ok = unsafe {
        CFGetTypeID(v.as_ptr()) == AXValueGetTypeID()
            && AXValueGetValue(
                v.as_ptr(),
                K_AX_VALUE_CGPOINT_TYPE,
                (&mut pt as *mut CGPoint).cast(),
            )
    };
    ok.then_some(pt)
}

fn attr_size(el: AXUIElementRef, attr: &str) -> Option<CGSize> {
    let v = copy_attr(el, attr)?;
    let mut sz = CGSize::default();
    let ok = unsafe {
        CFGetTypeID(v.as_ptr()) == AXValueGetTypeID()
            && AXValueGetValue(
                v.as_ptr(),
                K_AX_VALUE_CGSIZE_TYPE,
                (&mut sz as *mut CGSize).cast(),
            )
    };
    ok.then_some(sz)
}

fn attr_children(el: AXUIElementRef, attr: &str) -> Vec<CfRef> {
    let Some(arr) = copy_attr(el, attr) else {
        return Vec::new();
    };
    unsafe {
        if CFGetTypeID(arr.as_ptr()) != CFArrayGetTypeID() {
            return Vec::new();
        }
        let n = CFArrayGetCount(arr.as_ptr()).max(0) as usize;
        let mut out = Vec::with_capacity(n.min(256));
        for i in 0..n {
            if let Some(item) = CfRef::retain(CFArrayGetValueAtIndex(arr.as_ptr(), i as CFIndex)) {
                out.push(item);
            }
        }
        out
    }
}

fn action_names(el: AXUIElementRef) -> Vec<String> {
    let mut out: CFTypeRef = std::ptr::null();
    let err = unsafe { AXUIElementCopyActionNames(el, &mut out) };
    let Some(arr) = (err == 0).then(|| CfRef::own(out)).flatten() else {
        return Vec::new();
    };
    unsafe {
        if CFGetTypeID(arr.as_ptr()) != CFArrayGetTypeID() {
            return Vec::new();
        }
        let n = CFArrayGetCount(arr.as_ptr()).max(0) as usize;
        let mut names = Vec::with_capacity(n);
        for i in 0..n {
            if let Some(s) = cf_to_string(CFArrayGetValueAtIndex(arr.as_ptr(), i as CFIndex)) {
                names.push(s);
            }
        }
        names
    }
}

fn is_settable(el: AXUIElementRef, attr: &str) -> bool {
    let Some(key) = cf_str(attr) else {
        return false;
    };
    let mut ok = false;
    unsafe { AXUIElementIsAttributeSettable(el, key.as_ptr(), &mut ok) == 0 && ok }
}

fn normalize_role(ax_role: &str) -> String {
    let r = ax_role.strip_prefix("AX").unwrap_or(ax_role).to_lowercase();
    match r.as_str() {
        "statictext" => "text".into(),
        "popupbutton" => "popup".into(),
        "radiobutton" => "radio".into(),
        "disclosuretriangle" => "disclosure".into(),
        _ => r,
    }
}

fn is_container_role(ax_role: &str) -> bool {
    matches!(
        ax_role,
        "AXApplication"
            | "AXWindow"
            | "AXGroup"
            | "AXScrollArea"
            | "AXSplitGroup"
            | "AXLayoutArea"
            | "AXWebArea"
            | "AXList"
            | "AXTable"
            | "AXOutline"
            | "AXUnknown"
            | "AXGenericElement"
            | "AXSection"
            | "AXToolbar"
            | "AXSheet"
            | "AXDrawer"
            | "AXPopover"
    )
}

fn is_text_role(ax_role: &str) -> bool {
    matches!(
        ax_role,
        "AXTextField" | "AXTextArea" | "AXSearchField" | "AXComboBox" | "AXSecureTextField"
    )
}

struct CachedElem {
    el: CfRef,
    elem: UiElem,
    ax_actions: Vec<String>,
}

struct UiCache {
    target: Option<os::AppTarget>,
    elems: Vec<CachedElem>,
}

static CACHE: Mutex<UiCache> = Mutex::new(UiCache {
    target: None,
    elems: Vec::new(),
});

fn walk(
    el: &CfRef,
    depth: usize,
    visited: &mut usize,
    out: &mut Vec<CachedElem>,
) {
    if depth > MAX_DEPTH || *visited >= MAX_VISITED || out.len() >= MAX_ITEMS {
        return;
    }
    *visited += 1;

    let raw_role = attr_string(el.as_ptr(), "AXRole");
    let subrole = attr_string(el.as_ptr(), "AXSubrole");
    let sensitive = ui::is_sensitive_role(&raw_role, &subrole);

    if let (Some(pt), Some(sz)) = (
        attr_point(el.as_ptr(), "AXPosition"),
        attr_size(el.as_ptr(), "AXSize"),
    ) {
        if sz.width >= 1.0 && sz.height >= 1.0 {
            let title = attr_string(el.as_ptr(), "AXTitle");
            let desc = attr_string(el.as_ptr(), "AXDescription");
            let placeholder = attr_string(el.as_ptr(), "AXPlaceholderValue");
            let raw_label = if !title.is_empty() {
                title
            } else if !desc.is_empty() {
                desc
            } else {
                placeholder
            };
            let label = ui::clean_text(&raw_label, 80);

            // Never read AXValue from password / secure fields.
            let value = if sensitive {
                String::new()
            } else {
                ui::clean_text(&attr_string(el.as_ptr(), "AXValue"), 80)
            };

            let ax_actions = action_names(el.as_ptr());
            let pressable = ax_actions
                .iter()
                .any(|a| matches!(a.as_str(), "AXPress" | "AXConfirm" | "AXOpen" | "AXShowMenu"));
            let settable = is_text_role(&raw_role) && is_settable(el.as_ptr(), "AXValue");

            let keep = if is_container_role(&raw_role) {
                pressable && (!label.is_empty() || !value.is_empty())
            } else {
                pressable || settable || !label.is_empty() || !value.is_empty()
            };

            if keep {
                let mut actions = Vec::new();
                if pressable {
                    actions.push("press".into());
                }
                if settable {
                    actions.push("set_value".into());
                }
                let enabled = attr_bool(el.as_ptr(), "AXEnabled", true);
                if let Some(kept) = CfRef::retain(el.as_ptr()) {
                    out.push(CachedElem {
                        el: kept,
                        elem: UiElem {
                            role: normalize_role(&raw_role),
                            label,
                            value,
                            x: pt.x,
                            y: pt.y,
                            w: sz.width,
                            h: sz.height,
                            enabled,
                            actions,
                        },
                        ax_actions,
                    });
                }
            }
        }
    }

    // Prefer visible children when available (avoids walking thousands of off-screen rows in Mail/Finder/tables).
    let mut children = attr_children(el.as_ptr(), "AXVisibleChildren");
    if children.is_empty() {
        children = attr_children(el.as_ptr(), "AXChildren");
    }
    for child in &children {
        if *visited >= MAX_VISITED || out.len() >= MAX_ITEMS {
            break;
        }
        walk(child, depth + 1, visited, out);
    }
}

fn collect_from_app(app_el: &CfRef) -> Vec<CachedElem> {
    let mut roots = Vec::new();
    if let Some(focused) = copy_attr(app_el.as_ptr(), "AXFocusedWindow") {
        roots.push(focused);
    } else {
        let wins = attr_children(app_el.as_ptr(), "AXWindows");
        if let Some(first) = wins.into_iter().next() {
            roots.push(first);
        }
    }
    if roots.is_empty() {
        if let Some(r) = CfRef::retain(app_el.as_ptr()) {
            roots.push(r);
        }
    }
    let mut visited = 0usize;
    let mut out = Vec::new();
    for root in &roots {
        walk(root, 0, &mut visited, &mut out);
    }
    out
}

pub fn read_ui(app: &str, query: &str) -> Result<String, String> {
    if !unsafe { AXIsProcessTrusted() } {
        return Err("macOS isn't letting Hive read app UI yet: the owner turns on Hive in System Settings > Privacy & Security > Accessibility.".into());
    }

    let (app_el, header, target) = if app.trim().is_empty() {
        let sys = CfRef::own(unsafe { AXUIElementCreateSystemWide() })
            .ok_or("couldn't create macOS Accessibility handle")?;
        let focused = copy_attr(sys.as_ptr(), "AXFocusedApplication")
            .ok_or("macOS reported no focused app")?;
        let mut pid: i32 = 0;
        unsafe { AXUIElementGetPid(focused.as_ptr(), &mut pid) };
        let title = attr_string(focused.as_ptr(), "AXTitle");
        let name = if title.is_empty() {
            format!("Frontmost app (pid {pid})")
        } else {
            format!("App: {title} (pid {pid})")
        };
        (focused, name, None)
    } else {
        let (t, desc) = os::find_app_target(app)?;
        let app_el = CfRef::own(unsafe { AXUIElementCreateApplication(t.pid) })
            .ok_or_else(|| format!("couldn't open Accessibility handle for {app}"))?;
        (app_el, format!("App: {desc} (pid {})", t.pid), Some(t))
    };

    unsafe { AXUIElementSetMessagingTimeout(app_el.as_ptr(), 1.0) };

    let mut found = collect_from_app(&app_el);
    // Electron/Chromium apps often hide their AX tree until AXEnhancedUserInterface is enabled.
    if found.len() < 5 {
        if let Some(key) = cf_str("AXEnhancedUserInterface") {
            let err = unsafe { AXUIElementSetAttributeValue(app_el.as_ptr(), key.as_ptr(), kCFBooleanTrue) };
            if err == 0 {
                let retry = collect_from_app(&app_el);
                if retry.len() > found.len() {
                    found = retry;
                }
            }
        }
    }

    let summary_elems: Vec<UiElem> = found.iter().map(|c| c.elem.clone()).collect();
    let text = ui::format_tree(&header, &summary_elems, query);
    *CACHE.lock().unwrap() = UiCache {
        target,
        elems: found,
    };
    Ok(text)
}

pub fn press_ui(index: usize) -> Result<String, String> {
    if !unsafe { AXIsProcessTrusted() } {
        return Err("macOS isn't letting Hive control this Mac yet: the owner turns on Hive in System Settings > Privacy & Security > Accessibility.".into());
    }
    let (el, elem, ax_actions, target) = {
        let cache = CACHE.lock().unwrap();
        let Some(entry) = cache.elems.get(index) else {
            return Err(format!(
                "No cached UI element [{index}] ({} cached). Call mac_input(action=\"read\") first.",
                cache.elems.len()
            ));
        };
        let retained = CfRef::retain(entry.el.as_ptr())
            .ok_or("cached UI element handle is invalid")?;
        (retained, entry.elem.clone(), entry.ax_actions.clone(), cache.target)
    };

    unsafe { AXUIElementSetMessagingTimeout(el.as_ptr(), 1.5) };

    let preferred = ["AXPress", "AXConfirm", "AXOpen", "AXShowMenu"];
    let mut try_actions: Vec<&str> = preferred
        .iter()
        .copied()
        .filter(|a| ax_actions.iter().any(|have| have == a))
        .collect();
    if try_actions.is_empty() {
        try_actions.push("AXPress");
    }

    for act in try_actions {
        if let Some(key) = cf_str(act) {
            if unsafe { AXUIElementPerformAction(el.as_ptr(), key.as_ptr()) } == 0 {
                return Ok(format!(
                    "Pressed [{index}] {} {:?} via {act}.",
                    elem.role, elem.label
                ));
            }
        }
    }

    // Fallback: click element center via background app window or handed-over Mac pointer.
    let (cx, cy) = elem.center();
    if os::click_screen_fallback(target, cx, cy).is_ok() {
        return Ok(format!(
            "Clicked [{index}] {} {:?} at ({cx:.0}, {cy:.0}).",
            elem.role, elem.label
        ));
    }
    Err(format!(
        "Element [{index}] {} {:?} at ({cx:.0}, {cy:.0}) did not accept AXPress. Re-read the UI tree or click its coordinates.",
        elem.role, elem.label
    ))
}

pub fn set_value_ui(index: usize, text: &str) -> Result<String, String> {
    if !unsafe { AXIsProcessTrusted() } {
        return Err("macOS isn't letting Hive control this Mac yet: the owner turns on Hive in System Settings > Privacy & Security > Accessibility.".into());
    }
    let (el, elem, target) = {
        let cache = CACHE.lock().unwrap();
        let Some(entry) = cache.elems.get(index) else {
            return Err(format!(
                "No cached UI element [{index}] ({} cached). Call mac_input(action=\"read\") first.",
                cache.elems.len()
            ));
        };
        let retained = CfRef::retain(entry.el.as_ptr())
            .ok_or("cached UI element handle is invalid")?;
        (retained, entry.elem.clone(), cache.target)
    };

    unsafe { AXUIElementSetMessagingTimeout(el.as_ptr(), 1.5) };
    if let Some(focused_key) = cf_str("AXFocused") {
        unsafe { AXUIElementSetAttributeValue(el.as_ptr(), focused_key.as_ptr(), kCFBooleanTrue) };
    }
    if let (Some(val_key), Some(val_str)) = (cf_str("AXValue"), cf_str(text)) {
        if unsafe { AXUIElementSetAttributeValue(el.as_ptr(), val_key.as_ptr(), val_str.as_ptr()) } == 0 {
            return Ok(format!(
                "Set value on [{index}] {} {:?}.",
                elem.role, elem.label
            ));
        }
    }

    // Fallback: focus by clicking center and typing text.
    let (cx, cy) = elem.center();
    if os::click_screen_fallback(target, cx, cy).is_ok() {
        crate::common::pause(60);
        if os::type_text_fallback(target, text).is_ok() {
            return Ok(format!(
                "Focused and typed into [{index}] {} {:?}.",
                elem.role, elem.label
            ));
        }
    }
    Err(format!(
        "Element [{index}] {} {:?} at ({cx:.0}, {cy:.0}) does not allow setting AXValue directly.",
        elem.role, elem.label
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_ax_roles() {
        assert_eq!(normalize_role("AXButton"), "button");
        assert_eq!(normalize_role("AXStaticText"), "text");
        assert_eq!(normalize_role("AXPopUpButton"), "popup");
        assert_eq!(normalize_role("AXTextField"), "textfield");
        assert!(is_container_role("AXGroup"));
        assert!(!is_container_role("AXButton"));
    }

    #[test]
    fn roundtrips_cf_strings() {
        let s = cf_str("Hello Hive 🐝").unwrap();
        assert_eq!(cf_to_string(s.as_ptr()).as_deref(), Some("Hello Hive 🐝"));
    }
}
