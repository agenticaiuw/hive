//! Native macOS T3-Code-style developer IDE for Hive — 100% Rust + AppKit (zero Electron, zero WebView).
//! Projects + native NSOpenPanel folder picker, project-grouped agent threads, Markdown + diff transcript,
//! Build/Plan/Effort composer, collapsible Git Changes + colorized Diff + Commit/Push/PR/Revert,
//! Files browser, integrated local/remote Terminal, and native Rules/Memory panels.
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSBezelStyle, NSButton, NSColor,
    NSEvent, NSEventType, NSFont, NSOpenPanel, NSPopUpButton, NSScrollView, NSSegmentedControl,
    NSTextAlignment, NSTextField, NSTextView, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSMutableAttributedString, NSObject, NSPoint, NSRange, NSRect,
    NSSize, NSString,
};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---- Shared app state (updated on background threads, rendered on main thread) ----

#[derive(Clone, Default)]
struct State {
    projects: Vec<Value>,
    tasks: Vec<Value>,
    agents: Vec<Value>,
    nodes: Vec<Value>,
    rules: Vec<Value>,
    memory: Value,
    planner_usage: Value,
    selected_project: String,
    selected_chat: Option<i64>, // None = Orchestrator
    sidebar_tab: usize,         // 0=Threads, 1=Rules, 2=Memory
    right_tab: usize,           // 0=Changes, 1=Files
    show_right: bool,
    show_term: bool,
    mode: String,               // "build" | "plan"
    effort: String,             // "default" | "fast" | "deep"
    log_rows: Vec<Value>,
    log_key: String,
    git_branch: String,
    git_changes: Vec<(String, String)>, // (code, path)
    selected_change: Option<String>,
    diff_text: String,
    files: Vec<String>,
    selected_file: Option<String>,
    file_preview: String,
    term_log: String,
    status_note: String,
    thread_ids: Vec<Option<i64>>, // button tag -> chat id
    change_paths: Vec<String>,    // button tag -> changed file path
    file_paths: Vec<String>,      // button tag -> file path
    rule_ids: Vec<i64>,           // button tag -> rule id
    side_sig: String,
    right_sig: String,
    diff_sig: String,
}

static STATE: std::sync::LazyLock<Arc<Mutex<State>>> = std::sync::LazyLock::new(|| {
    Arc::new(Mutex::new(State {
        show_right: true,
        show_term: false,
        mode: "build".into(),
        effort: "default".into(),
        ..Default::default()
    }))
});

fn r(x: f64, y: f64, w: f64, h: f64) -> NSRect { NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)) }
fn ns(s: &str) -> Retained<NSString> { NSString::from_str(s) }
fn rgb(r: f64, g: f64, b: f64) -> Retained<NSColor> { NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0) }
fn s(v: &Value) -> &str { v.as_str().unwrap_or("") }

fn set_bg(view: &NSView, color: &NSColor) {
    view.setWantsLayer(true);
    unsafe {
        let layer: *mut AnyObject = msg_send![view, layer];
        if !layer.is_null() {
            let cg: *const AnyObject = msg_send![color, CGColor];
            let _: () = msg_send![layer, setBackgroundColor: cg];
        }
    }
}

fn set_border(view: &NSView, color: &NSColor, width: f64, radius: f64) {
    view.setWantsLayer(true);
    unsafe {
        let layer: *mut AnyObject = msg_send![view, layer];
        if !layer.is_null() {
            let cg: *const AnyObject = msg_send![color, CGColor];
            let _: () = msg_send![layer, setBorderColor: cg];
            let _: () = msg_send![layer, setBorderWidth: width];
            let _: () = msg_send![layer, setCornerRadius: radius];
        }
    }
}

fn label(mtm: MainThreadMarker, text: &str, size: f64, bold: bool, color: &NSColor, frame: NSRect) -> Retained<NSTextField> {
    let f = NSTextField::labelWithString(&ns(text), mtm);
    f.setFrame(frame);
    let font = if bold { NSFont::boldSystemFontOfSize(size) } else { NSFont::systemFontOfSize(size) };
    f.setFont(Some(&font));
    f.setTextColor(Some(color));
    f.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    f
}

fn make_btn(mtm: MainThreadMarker, title: &str, frame: NSRect, target: &IdeActions, action: objc2::runtime::Sel, tag: isize) -> Retained<NSButton> {
    let b = unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) };
    b.setFrame(frame);
    b.setBezelStyle(NSBezelStyle::Push);
    b.setTag(tag);
    b
}

fn make_scroll_text(mtm: MainThreadMarker, frame: NSRect, editable: bool, mono: bool, bg: &NSColor) -> (Retained<NSScrollView>, Retained<NSTextView>) {
    let sv = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    sv.setHasVerticalScroller(true);
    sv.setDrawsBackground(true);
    sv.setBackgroundColor(bg);
    let tv = NSTextView::initWithFrame(NSTextView::alloc(mtm), r(0.0, 0.0, frame.size.width.max(100.0), frame.size.height.max(60.0)));
    tv.setEditable(editable);
    tv.setSelectable(true);
    tv.setRichText(!editable);
    tv.setDrawsBackground(true);
    tv.setBackgroundColor(bg);
    tv.setTextColor(Some(&rgb(0.92, 0.92, 0.94)));
    tv.setInsertionPointColor(Some(&rgb(0.96, 0.62, 0.05)));
    let font = if mono { NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0) } else { NSFont::systemFontOfSize(13.5) };
    tv.setFont(Some(&font));
    tv.setTextContainerInset(NSSize::new(10.0, 8.0));
    tv.setVerticallyResizable(true);
    tv.setHorizontallyResizable(false);
    tv.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    sv.setDocumentView(Some(&tv));
    (sv, tv)
}

fn make_scroll_list(mtm: MainThreadMarker, frame: NSRect, bg: &NSColor) -> (Retained<NSScrollView>, Retained<NSView>) {
    let sv = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    sv.setHasVerticalScroller(true);
    sv.setDrawsBackground(true);
    sv.setBackgroundColor(bg);
    let doc = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, frame.size.width.max(100.0), frame.size.height.max(100.0)));
    set_bg(&doc, bg);
    sv.setDocumentView(Some(&doc));
    (sv, doc)
}

// ---- Attributed text helpers (Markdown + syntax-colored diffs + terminal) ----

fn attr_chunk(text: &str, font: &NSFont, color: &NSColor, bg: Option<&NSColor>) -> Retained<NSAttributedString> {
    unsafe {
        let mut keys: Vec<&NSString> = vec![objc2_app_kit::NSFontAttributeName, objc2_app_kit::NSForegroundColorAttributeName];
        let mut vals: Vec<&AnyObject> = vec![&*(font as *const NSFont as *const AnyObject), &*(color as *const NSColor as *const AnyObject)];
        if let Some(bg) = bg {
            keys.push(objc2_app_kit::NSBackgroundColorAttributeName);
            vals.push(&*(bg as *const NSColor as *const AnyObject));
        }
        let dict = NSDictionary::from_slices(&keys, &vals);
        NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &ns(text), Some(&dict))
    }
}

fn append_str(out: &NSMutableAttributedString, text: &str, font: &NSFont, color: &NSColor, bg: Option<&NSColor>) {
    out.appendAttributedString(&attr_chunk(text, font, color, bg));
}

fn render_markdown(out: &NSMutableAttributedString, text: &str) {
    let body_f = NSFont::systemFontOfSize(13.5);
    let bold_f = NSFont::boldSystemFontOfSize(14.5);
    let mono_f = NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0);
    let fg = rgb(0.92, 0.92, 0.94);
    let head = rgb(0.98, 0.98, 1.0);
    let code_fg = rgb(0.95, 0.80, 0.45);
    let code_bg = rgb(0.11, 0.11, 0.14);
    let green = rgb(0.29, 0.87, 0.50);
    let red = rgb(0.97, 0.44, 0.44);
    let mut in_code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            let col = if line.starts_with('+') && !line.starts_with("+++") { &green }
                else if line.starts_with('-') && !line.starts_with("---") { &red } else { &code_fg };
            append_str(out, &format!("  {line}\n"), &mono_f, col, Some(&code_bg));
        } else if let Some(h) = line.strip_prefix("### ").or_else(|| line.strip_prefix("## ")).or_else(|| line.strip_prefix("# ")) {
            append_str(out, &format!("{h}\n"), &bold_f, &head, None);
        } else {
            append_str(out, &format!("{line}\n"), &body_f, &fg, None);
        }
    }
}

fn build_transcript_attr(rows: &[Value]) -> Retained<NSAttributedString> {
    let out = NSMutableAttributedString::new();
    let meta_f = NSFont::boldSystemFontOfSize(11.5);
    let mono_f = NSFont::monospacedSystemFontOfSize_weight(11.5, 0.0);
    let amber = rgb(0.96, 0.62, 0.05);
    let blue = rgb(0.45, 0.72, 0.98);
    let muted = rgb(0.56, 0.56, 0.62);
    let green = rgb(0.29, 0.87, 0.50);
    let red = rgb(0.97, 0.44, 0.44);
    let tool_bg = rgb(0.10, 0.10, 0.13);

    for row in rows {
        let who = s(&row["who"]);
        let text = s(&row["text"]);
        if who == "tool-item" {
            if let Ok(item) = serde_json::from_str::<Value>(text) {
                let kind = s(&item["type"]);
                let failed = s(&item["status"]) == "failed" || item["exitCode"].as_i64().is_some_and(|c| c != 0);
                let title = match kind {
                    "commandExecution" => format!("▸ $ {}", s(&item["command"])),
                    "fileChange" => format!("▸ Updated {}", item["changes"].as_array().map(|a| a.iter().map(|c| s(&c["path"])).collect::<Vec<_>>().join(", ")).unwrap_or_default()),
                    _ => format!("▸ {} {}", s(&item["tool"]), item["arguments"]),
                };
                append_str(&out, &format!("{title}\n"), &mono_f, if failed { &red } else { &muted }, Some(&tool_bg));
                if kind == "fileChange" {
                    for c in item["changes"].as_array().into_iter().flatten() {
                        for dl in s(&c["diff"]).lines().take(24) {
                            let col = if dl.starts_with('+') { &green } else if dl.starts_with('-') { &red } else { &muted };
                            append_str(&out, &format!("  {dl}\n"), &mono_f, col, Some(&tool_bg));
                        }
                    }
                } else {
                    let body = item["aggregatedOutput"].as_str().or_else(|| item["output"].as_str()).unwrap_or("");
                    for ol in body.lines().take(6) {
                        append_str(&out, &format!("  {ol}\n"), &mono_f, &muted, Some(&tool_bg));
                    }
                }
                append_str(&out, "\n", &mono_f, &muted, None);
            }
            continue;
        }
        if who == "owner" || who.starts_with("owner via ") {
            append_str(&out, "YOU\n", &meta_f, &amber, None);
            render_markdown(&out, text);
            append_str(&out, "\n", &meta_f, &muted, None);
        } else if matches!(who, "agent" | "hive" | "done" | "needs you") {
            let tag = match who { "hive" => "ORCHESTRATOR", "done" => "DONE", "needs you" => "NEEDS YOU", _ => "AGENT" };
            append_str(&out, &format!("{tag}\n"), &meta_f, if who == "needs you" { &red } else { &blue }, None);
            render_markdown(&out, text);
            append_str(&out, "\n", &meta_f, &muted, None);
        } else if who != "orchestrator input" {
            let preview: String = text.lines().take(2).collect::<Vec<_>>().join(" ");
            append_str(&out, &format!("[{who}] {}\n\n", hive_protocol::short(&preview, 180)), &mono_f, &muted, None);
        }
    }
    if out.length() == 0 {
        append_str(&out, "Select a project folder above, choose Build or Plan mode, and tell Hive what to build.\n", &NSFont::systemFontOfSize(13.5), &muted, None);
    }
    Retained::into_super(out)
}

fn build_diff_attr(diff: &str) -> Retained<NSAttributedString> {
    let out = NSMutableAttributedString::new();
    let f = NSFont::monospacedSystemFontOfSize_weight(11.5, 0.0);
    let fb = NSFont::monospacedSystemFontOfSize_weight(11.5, 0.4);
    let green = rgb(0.29, 0.87, 0.50);
    let green_bg = rgb(0.08, 0.19, 0.11);
    let red = rgb(0.97, 0.44, 0.44);
    let red_bg = rgb(0.22, 0.09, 0.10);
    let blue = rgb(0.45, 0.72, 0.98);
    let fg = rgb(0.84, 0.84, 0.88);
    let white = rgb(0.98, 0.98, 1.0);
    for line in diff.lines() {
        if line.starts_with("diff --git") || line.starts_with("+++ ") || line.starts_with("--- ") {
            append_str(&out, &format!("{line}\n"), &fb, &white, None);
        } else if line.starts_with("@@") {
            append_str(&out, &format!("{line}\n"), &f, &blue, None);
        } else if line.starts_with('+') {
            append_str(&out, &format!("{line}\n"), &f, &green, Some(&green_bg));
        } else if line.starts_with('-') {
            append_str(&out, &format!("{line}\n"), &f, &red, Some(&red_bg));
        } else {
            append_str(&out, &format!("{line}\n"), &f, &fg, None);
        }
    }
    if out.length() == 0 {
        append_str(&out, "Working tree clean.\n", &f, &rgb(0.55, 0.55, 0.62), None);
    }
    Retained::into_super(out)
}

// ---- Actions Objective-C receiver ----

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct IdeActions;
    impl IdeActions {
        #[unsafe(method(pickProject:))]
        fn pick_project(&self, sender: &NSPopUpButton) {
            let idx = sender.indexOfSelectedItem();
            let slug = {
                let mut st = STATE.lock().unwrap();
                let slug = if idx == 0 { String::new() } else { st.projects.get((idx - 1) as usize).map(|p| s(&p["slug"]).to_string()).unwrap_or_default() };
                st.selected_project = slug.clone();
                st.selected_change = None;
                st.selected_file = None;
                slug
            };
            let _ = slug;
            refresh_workspace_async();
            render_all();
        }
        #[unsafe(method(addFolder:))]
        fn add_folder(&self, _sender: Option<&NSObject>) {
            let mtm = MainThreadMarker::new().unwrap();
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setCanChooseDirectories(true);
            panel.setCanChooseFiles(false);
            panel.setAllowsMultipleSelection(false);
            panel.setPrompt(Some(&ns("Add Project")));
            if panel.runModal() != 1 { return; }
            let Some(url) = panel.URL() else { return };
            let Some(path) = url.path().map(|p| p.to_string()) else { return };
            let slug = Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("project").to_lowercase().replace(' ', "-");
            let title = Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or(&slug).to_string();
            let node_id = hive_protocol::stable_id(crate::os::KIND);
            std::thread::spawn(move || {
                if let Some(c) = crate::tailnet::load() {
                    let _ = hive_protocol::call(&c, "POST", "/api/projects", Some(&json!({
                        "slug": slug, "title": title, "path": path, "node": node_id, "default_nodes": [crate::os::KIND, "vm"]
                    })), 15);
                    STATE.lock().unwrap().selected_project = slug;
                }
                refresh_state_now();
                refresh_workspace_now();
                DispatchQueue::main().exec_async(render_all);
            });
        }
        #[unsafe(method(pickMode:))]
        fn pick_mode(&self, sender: &NSPopUpButton) {
            STATE.lock().unwrap().mode = if sender.indexOfSelectedItem() == 1 { "plan".into() } else { "build".into() };
            render_all();
        }
        #[unsafe(method(pickEffort:))]
        fn pick_effort(&self, sender: &NSPopUpButton) {
            STATE.lock().unwrap().effort = match sender.indexOfSelectedItem() { 1 => "fast", 2 => "deep", _ => "default" }.into();
            render_all();
        }
        #[unsafe(method(newThread:))]
        fn new_thread(&self, _sender: Option<&NSObject>) {
            {
                let mut st = STATE.lock().unwrap();
                st.selected_chat = None;
                st.log_key.clear();
            }
            refresh_chat_async();
            render_all();
        }
        #[unsafe(method(toggleRight:))]
        fn toggle_right(&self, _sender: Option<&NSObject>) {
            { let mut st = STATE.lock().unwrap(); st.show_right = !st.show_right; }
            layout_ide();
            if STATE.lock().unwrap().show_right { refresh_workspace_async(); }
        }
        #[unsafe(method(toggleTerm:))]
        fn toggle_term(&self, _sender: Option<&NSObject>) {
            { let mut st = STATE.lock().unwrap(); st.show_term = !st.show_term; }
            layout_ide();
        }
        #[unsafe(method(syncNow:))]
        fn sync_now(&self, _sender: Option<&NSObject>) {
            refresh_all_async();
        }
        #[unsafe(method(switchSidebar:))]
        fn switch_sidebar(&self, sender: &NSSegmentedControl) {
            STATE.lock().unwrap().sidebar_tab = sender.selectedSegment().max(0) as usize;
            refresh_all_async();
            render_all();
        }
        #[unsafe(method(switchRightTab:))]
        fn switch_right_tab(&self, sender: &NSSegmentedControl) {
            STATE.lock().unwrap().right_tab = sender.selectedSegment().max(0) as usize;
            refresh_workspace_async();
            render_all();
        }
        #[unsafe(method(selectThread:))]
        fn select_thread(&self, sender: &NSButton) {
            let tag = sender.tag() as usize;
            let picked = STATE.lock().unwrap().thread_ids.get(tag).copied().flatten();
            {
                let mut st = STATE.lock().unwrap();
                st.selected_chat = picked;
                st.log_key.clear();
            }
            refresh_chat_async();
            render_all();
        }
        #[unsafe(method(sendMessage:))]
        fn send_message(&self, _sender: Option<&NSObject>) { send_from_composer(); }
        #[unsafe(method(dropTask:))]
        fn drop_task(&self, _sender: Option<&NSObject>) {
            let Some(tid) = STATE.lock().unwrap().selected_chat else { return };
            std::thread::spawn(move || {
                if let Some(c) = crate::tailnet::load() {
                    let _ = hive_protocol::call(&c, "POST", &format!("/api/tasks/{tid}/drop"), None, 15);
                }
                refresh_state_now();
                DispatchQueue::main().exec_async(render_all);
            });
        }
        #[unsafe(method(insertFileRef:))]
        fn insert_file_ref(&self, _sender: Option<&NSObject>) {
            let path = {
                let st = STATE.lock().unwrap();
                st.selected_file.clone().or_else(|| st.selected_change.clone())
            };
            if let Some(p) = path {
                IDE.with(|slot| if let Some(ui) = slot.borrow().as_ref() {
                    let cur = ui.composer.string().to_string();
                    let next = if cur.is_empty() { format!("@{p} ") } else { format!("{cur} @{p} ") };
                    ui.composer.setString(&ns(&next));
                });
            }
        }
        #[unsafe(method(selectChange:))]
        fn select_change(&self, sender: &NSButton) {
            let tag = sender.tag() as usize;
            let file = STATE.lock().unwrap().change_paths.get(tag).cloned();
            STATE.lock().unwrap().selected_change = file;
            refresh_diff_async();
        }
        #[unsafe(method(selectFile:))]
        fn select_file(&self, sender: &NSButton) {
            let tag = sender.tag() as usize;
            let file = STATE.lock().unwrap().file_paths.get(tag).cloned();
            STATE.lock().unwrap().selected_file = file;
            refresh_file_preview_async();
        }
        #[unsafe(method(gitCommit:))]
        fn git_commit(&self, _sender: Option<&NSObject>) {
            let msg = IDE.with(|s| s.borrow().as_ref().map(|u| u.commit_in.stringValue().to_string()).unwrap_or_default());
            if msg.trim().is_empty() { set_status("Enter a commit message first."); return; }
            IDE.with(|s| if let Some(u) = s.borrow().as_ref() { u.commit_in.setStringValue(&ns("")); });
            run_git_op("commit", json!({ "message": msg.trim() }));
        }
        #[unsafe(method(gitPush:))]
        fn git_push(&self, _sender: Option<&NSObject>) { run_git_op("push", json!({})); }
        #[unsafe(method(gitPull:))]
        fn git_pull(&self, _sender: Option<&NSObject>) { run_git_op("pull", json!({})); }
        #[unsafe(method(gitPr:))]
        fn git_pr(&self, _sender: Option<&NSObject>) { run_git_op("pr", json!({})); }
        #[unsafe(method(gitRevert:))]
        fn git_revert(&self, _sender: Option<&NSObject>) {
            let Some(f) = STATE.lock().unwrap().selected_change.clone() else { set_status("Select a changed file to revert."); return; };
            run_git_op("revert", json!({ "file": f }));
        }
        #[unsafe(method(runTermCmd:))]
        fn run_term_cmd(&self, _sender: Option<&NSObject>) {
            let cmd = IDE.with(|s| s.borrow().as_ref().map(|u| u.term_in.stringValue().to_string()).unwrap_or_default());
            if cmd.trim().is_empty() { return; }
            IDE.with(|s| if let Some(u) = s.borrow().as_ref() { u.term_in.setStringValue(&ns("")); });
            run_terminal_command(cmd.trim().to_string());
        }
        #[unsafe(method(clearTerm:))]
        fn clear_term(&self, _sender: Option<&NSObject>) {
            STATE.lock().unwrap().term_log.clear();
            render_terminal();
        }
        #[unsafe(method(addRuleBtn:))]
        fn add_rule_btn(&self, _sender: Option<&NSObject>) {
            let text = IDE.with(|s| s.borrow().as_ref().map(|u| u.side_in.stringValue().to_string()).unwrap_or_default());
            if text.trim().is_empty() { return; }
            IDE.with(|s| if let Some(u) = s.borrow().as_ref() { u.side_in.setStringValue(&ns("")); });
            let (tab, proj) = { let st = STATE.lock().unwrap(); (st.sidebar_tab, st.selected_project.clone()) };
            std::thread::spawn(move || {
                if let Some(c) = crate::tailnet::load() {
                    if tab == 1 {
                        let scope = if proj.is_empty() { String::new() } else { format!("project:{proj}") };
                        let _ = hive_protocol::call(&c, "POST", "/api/rules", Some(&json!({ "text": text.trim(), "scope": scope, "quote": text.trim() })), 15);
                    } else if tab == 2 {
                        let mut parts = text.splitn(2, ':');
                        let k = parts.next().unwrap_or("note").trim();
                        let v = parts.next().unwrap_or(text.trim()).trim();
                        let _ = hive_protocol::call(&c, "POST", "/api/info", Some(&json!({ "key": k, "value": v })), 15);
                    }
                }
                refresh_all_async();
            });
        }
        #[unsafe(method(deleteRule:))]
        fn delete_rule(&self, sender: &NSButton) {
            let tag = sender.tag() as usize;
            let Some(&rid) = STATE.lock().unwrap().rule_ids.get(tag) else { return };
            std::thread::spawn(move || {
                if let Some(c) = crate::tailnet::load() {
                    let _ = hive_protocol::call(&c, "DELETE", &format!("/api/rules/{rid}"), None, 15);
                }
                refresh_all_async();
            });
        }
        #[unsafe(method(openWeb:))]
        fn open_web(&self, _sender: Option<&NSObject>) {
            let url = crate::tailnet::load().map(|c| c.server).unwrap_or_else(|| crate::local::SERVER.into());
            std::thread::spawn(move || crate::open(&url));
        }
        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _note: Option<&NSObject>) { layout_ide(); }
        #[unsafe(method(switchBranch:))]
        fn switch_branch(&self, _sender: Option<&NSObject>) {
            let mtm = MainThreadMarker::new().unwrap();
            let alert = objc2_app_kit::NSAlert::new(mtm);
            alert.setMessageText(&ns("Switch or create git branch"));
            alert.setInformativeText(&ns("Enter an existing branch name, or prefix with '+' to create a new branch (e.g. +feat/ui)."));
            let input = NSTextField::textFieldWithString(&ns(&STATE.lock().unwrap().git_branch), mtm);
            input.setFrame(r(0.0, 0.0, 260.0, 24.0));
            alert.setAccessoryView(Some(&input));
            alert.addButtonWithTitle(&ns("Checkout"));
            alert.addButtonWithTitle(&ns("Cancel"));
            if alert.runModal() != objc2_app_kit::NSAlertFirstButtonReturn { return; }
            let raw = input.stringValue().to_string();
            let (create, branch) = match raw.trim().strip_prefix('+') { Some(b) => (true, b.trim()), None => (false, raw.trim()) };
            if !branch.is_empty() { run_git_op("checkout", json!({ "branch": branch, "create": create })); }
        }
    }
);

// ---- Native Window Widgets ----

struct IdeUi {
    win: Retained<NSWindow>,
    actions: Retained<IdeActions>,
    top_bar: Retained<NSView>,
    proj_pop: Retained<NSPopUpButton>,
    branch_btn: Retained<NSButton>,
    nodes_lbl: Retained<NSTextField>,
    right_btn: Retained<NSButton>,
    term_btn: Retained<NSButton>,
    sync_btn: Retained<NSButton>,
    sidebar: Retained<NSView>,
    side_seg: Retained<NSSegmentedControl>,
    side_in: Retained<NSTextField>,
    side_add: Retained<NSButton>,
    side_scroll: Retained<NSScrollView>,
    side_doc: Retained<NSView>,
    center: Retained<NSView>,
    chat_hdr: Retained<NSView>,
    chat_title: Retained<NSTextField>,
    chat_meta: Retained<NSTextField>,
    drop_btn: Retained<NSButton>,
    web_btn: Retained<NSButton>,
    chat_scroll: Retained<NSScrollView>,
    chat_tv: Retained<NSTextView>,
    comp_box: Retained<NSView>,
    comp_scroll: Retained<NSScrollView>,
    composer: Retained<NSTextView>,
    at_btn: Retained<NSButton>,
    status_lbl: Retained<NSTextField>,
    send_btn: Retained<NSButton>,
    term_box: Retained<NSView>,
    term_lbl: Retained<NSTextField>,
    term_clear: Retained<NSButton>,
    term_scroll: Retained<NSScrollView>,
    term_tv: Retained<NSTextView>,
    term_in: Retained<NSTextField>,
    right_box: Retained<NSView>,
    right_seg: Retained<NSSegmentedControl>,
    git_bar: Retained<NSView>,
    commit_in: Retained<NSTextField>,
    commit_btn: Retained<NSButton>,
    push_btn: Retained<NSButton>,
    pull_btn: Retained<NSButton>,
    pr_btn: Retained<NSButton>,
    revert_btn: Retained<NSButton>,
    right_list_scroll: Retained<NSScrollView>,
    right_list_doc: Retained<NSView>,
    diff_scroll: Retained<NSScrollView>,
    diff_tv: Retained<NSTextView>,
}

thread_local! {
    static IDE: RefCell<Option<IdeUi>> = const { RefCell::new(None) };
    static POLL_STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn open() {
    let Some(mtm) = MainThreadMarker::new() else { DispatchQueue::main().exec_async(open); return; };
    let exists = IDE.with(|slot| {
        if let Some(ui) = slot.borrow().as_ref() {
            ui.win.makeKeyAndOrderFront(None);
            #[allow(deprecated)]
            NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
            true
        } else { false }
    });
    if exists { refresh_all_async(); return; }

    let (w, h) = (1380.0, 860.0);
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
    let win = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), r(60.0, 40.0, w, h), style, NSBackingStoreType::Buffered, false) };
    win.setTitle(&ns("Hive"));
    win.center();
    unsafe {
        win.setReleasedWhenClosed(false);
        if let Some(ap_cls) = AnyClass::get(c"NSAppearance") {
            let dark: *mut AnyObject = msg_send![ap_cls, appearanceNamed: &*ns("NSAppearanceNameDarkAqua")];
            if !dark.is_null() { let _: () = msg_send![&*win, setAppearance: dark]; }
        }
    }
    let root = win.contentView().expect("window content view");
    set_bg(&root, &rgb(0.067, 0.067, 0.082));

    let actions: Retained<IdeActions> = unsafe { msg_send![IdeActions::alloc(mtm), init] };
    unsafe { let _: () = msg_send![&*win, setDelegate: &*actions]; }

    // Top bar
    let top_bar = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, h - 46.0, w, 46.0));
    set_bg(&top_bar, &rgb(0.095, 0.095, 0.112));
    let brand = label(mtm, "Hive", 16.0, true, &rgb(0.96, 0.62, 0.05), r(14.0, 12.0, 46.0, 22.0));
    let proj_pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), r(64.0, 9.0, 170.0, 28.0), false);
    unsafe { proj_pop.setTarget(Some(&actions)); proj_pop.setAction(Some(sel!(pickProject:))); }
    proj_pop.addItemWithTitle(&ns("All Projects"));
    let add_btn = make_btn(mtm, "+ Folder", r(238.0, 9.0, 82.0, 28.0), &actions, sel!(addFolder:), 0);
    let branch_btn = make_btn(mtm, "⎇ —", r(324.0, 9.0, 154.0, 28.0), &actions, sel!(switchBranch:), 0);
    let mode_pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), r(484.0, 9.0, 86.0, 28.0), false);
    mode_pop.addItemWithTitle(&ns("Build"));
    mode_pop.addItemWithTitle(&ns("Plan"));
    unsafe { mode_pop.setTarget(Some(&actions)); mode_pop.setAction(Some(sel!(pickMode:))); }
    let effort_pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), r(574.0, 9.0, 92.0, 28.0), false);
    effort_pop.addItemWithTitle(&ns("Default"));
    effort_pop.addItemWithTitle(&ns("Fast"));
    effort_pop.addItemWithTitle(&ns("Deep"));
    unsafe { effort_pop.setTarget(Some(&actions)); effort_pop.setAction(Some(sel!(pickEffort:))); }
    let new_btn = make_btn(mtm, "+ Thread", r(672.0, 9.0, 84.0, 28.0), &actions, sel!(newThread:), 0);
    let nodes_lbl = label(mtm, "Connecting…", 11.5, false, &rgb(0.60, 0.60, 0.66), r(766.0, 13.0, 320.0, 20.0));
    let right_btn = make_btn(mtm, "Changes", r(w - 244.0, 9.0, 82.0, 28.0), &actions, sel!(toggleRight:), 0);
    let term_btn = make_btn(mtm, "Terminal", r(w - 158.0, 9.0, 82.0, 28.0), &actions, sel!(toggleTerm:), 0);
    let sync_btn = make_btn(mtm, "↻", r(w - 70.0, 9.0, 54.0, 28.0), &actions, sel!(syncNow:), 0);
    for v in [&*brand as &NSView, &proj_pop, &add_btn, &branch_btn, &mode_pop, &effort_pop, &new_btn, &nodes_lbl, &right_btn, &term_btn, &sync_btn] {
        top_bar.addSubview(v);
    }

    // Left sidebar
    let sidebar = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, 264.0, h - 46.0));
    set_bg(&sidebar, &rgb(0.082, 0.082, 0.098));
    let side_seg = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &objc2_foundation::NSArray::from_retained_slice(&[ns("Threads"), ns("Rules"), ns("Memory")]),
            objc2_app_kit::NSSegmentSwitchTracking::SelectOne, Some(&actions), Some(sel!(switchSidebar:)), mtm,
        )
    };
    side_seg.setSelectedSegment(0);
    let side_in = NSTextField::textFieldWithString(&ns(""), mtm);
    side_in.setPlaceholderString(Some(&ns("New rule or key: value…")));
    let side_add = make_btn(mtm, "+", r(0.0, 0.0, 34.0, 26.0), &actions, sel!(addRuleBtn:), 0);
    let (side_scroll, side_doc) = make_scroll_list(mtm, r(0.0, 0.0, 264.0, 600.0), &rgb(0.082, 0.082, 0.098));
    for v in [&*side_seg as &NSView, &side_in, &side_add, &side_scroll] { sidebar.addSubview(v); }

    // Center workspace
    let center = NSView::initWithFrame(NSView::alloc(mtm), r(264.0, 0.0, 756.0, h - 46.0));
    set_bg(&center, &rgb(0.067, 0.067, 0.082));
    let chat_hdr = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, 756.0, 40.0));
    set_bg(&chat_hdr, &rgb(0.082, 0.082, 0.098));
    let chat_title = label(mtm, "Orchestrator", 14.0, true, &rgb(0.96, 0.96, 0.98), r(14.0, 10.0, 380.0, 20.0));
    let chat_meta = label(mtm, "", 11.5, false, &rgb(0.58, 0.58, 0.65), r(400.0, 11.0, 200.0, 18.0));
    let drop_btn = make_btn(mtm, "Drop", r(610.0, 6.0, 62.0, 28.0), &actions, sel!(dropTask:), 0);
    let web_btn = make_btn(mtm, "Web", r(678.0, 6.0, 62.0, 28.0), &actions, sel!(openWeb:), 0);
    for v in [&*chat_title as &NSView, &chat_meta, &drop_btn, &web_btn] { chat_hdr.addSubview(v); }

    let (chat_scroll, chat_tv) = make_scroll_text(mtm, r(0.0, 0.0, 756.0, 500.0), false, false, &rgb(0.067, 0.067, 0.082));

    let comp_box = NSView::initWithFrame(NSView::alloc(mtm), r(12.0, 10.0, 732.0, 112.0));
    set_bg(&comp_box, &rgb(0.10, 0.10, 0.125));
    set_border(&comp_box, &rgb(0.20, 0.20, 0.25), 1.0, 12.0);
    let (comp_scroll, composer) = make_scroll_text(mtm, r(6.0, 38.0, 720.0, 68.0), true, false, &rgb(0.10, 0.10, 0.125));
    let at_btn = make_btn(mtm, "@ File", r(8.0, 6.0, 68.0, 26.0), &actions, sel!(insertFileRef:), 0);
    let status_lbl = label(mtm, "Enter sends · Shift+Enter newline · ⌘D diff · ⌘J terminal", 11.5, false, &rgb(0.55, 0.55, 0.62), r(84.0, 9.0, 540.0, 18.0));
    let send_btn = make_btn(mtm, "Send ↵", r(636.0, 6.0, 86.0, 26.0), &actions, sel!(sendMessage:), 0);
    for v in [&*comp_scroll as &NSView, &at_btn, &status_lbl, &send_btn] { comp_box.addSubview(v); }

    // Terminal drawer
    let term_box = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, 756.0, 210.0));
    set_bg(&term_box, &rgb(0.050, 0.050, 0.062));
    set_border(&term_box, &rgb(0.18, 0.18, 0.22), 1.0, 0.0);
    let term_lbl = label(mtm, "TERMINAL", 11.5, true, &rgb(0.96, 0.62, 0.05), r(10.0, 184.0, 560.0, 18.0));
    let term_clear = make_btn(mtm, "Clear", r(680.0, 180.0, 64.0, 24.0), &actions, sel!(clearTerm:), 0);
    let (term_scroll, term_tv) = make_scroll_text(mtm, r(0.0, 34.0, 756.0, 144.0), false, true, &rgb(0.050, 0.050, 0.062));
    let term_in = NSTextField::textFieldWithString(&ns(""), mtm);
    term_in.setPlaceholderString(Some(&ns("$ Run shell command in active project folder (Enter)…")));
    term_in.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0)));
    unsafe { term_in.setTarget(Some(&actions)); term_in.setAction(Some(sel!(runTermCmd:))); }
    for v in [&*term_lbl as &NSView, &term_clear, &term_scroll, &term_in] { term_box.addSubview(v); }

    for v in [&*chat_hdr as &NSView, &chat_scroll, &comp_box, &term_box] { center.addSubview(v); }

    // Right inspector (Git Changes + Files)
    let right_box = NSView::initWithFrame(NSView::alloc(mtm), r(w - 360.0, 0.0, 360.0, h - 46.0));
    set_bg(&right_box, &rgb(0.082, 0.082, 0.098));
    let right_seg = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &objc2_foundation::NSArray::from_retained_slice(&[ns("Changes"), ns("Files")]),
            objc2_app_kit::NSSegmentSwitchTracking::SelectOne, Some(&actions), Some(sel!(switchRightTab:)), mtm,
        )
    };
    right_seg.setSelectedSegment(0);
    let git_bar = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, 360.0, 68.0));
    let commit_in = NSTextField::textFieldWithString(&ns(""), mtm);
    commit_in.setPlaceholderString(Some(&ns("Commit message…")));
    let commit_btn = make_btn(mtm, "Commit", r(0.0, 0.0, 72.0, 26.0), &actions, sel!(gitCommit:), 0);
    let push_btn = make_btn(mtm, "Push", r(0.0, 0.0, 58.0, 26.0), &actions, sel!(gitPush:), 0);
    let pull_btn = make_btn(mtm, "Pull", r(0.0, 0.0, 54.0, 26.0), &actions, sel!(gitPull:), 0);
    let pr_btn = make_btn(mtm, "Draft PR", r(0.0, 0.0, 76.0, 26.0), &actions, sel!(gitPr:), 0);
    let revert_btn = make_btn(mtm, "Revert", r(0.0, 0.0, 66.0, 26.0), &actions, sel!(gitRevert:), 0);
    for v in [&*commit_in as &NSView, &commit_btn, &push_btn, &pull_btn, &pr_btn, &revert_btn] { git_bar.addSubview(v); }
    let (right_list_scroll, right_list_doc) = make_scroll_list(mtm, r(0.0, 0.0, 360.0, 180.0), &rgb(0.075, 0.075, 0.090));
    let (diff_scroll, diff_tv) = make_scroll_text(mtm, r(0.0, 0.0, 360.0, 400.0), false, true, &rgb(0.060, 0.060, 0.074));
    for v in [&*right_seg as &NSView, &git_bar, &right_list_scroll, &diff_scroll] { right_box.addSubview(v); }

    for v in [&*top_bar as &NSView, &sidebar, &center, &right_box] { root.addSubview(v); }

    let ui = IdeUi {
        win, actions, top_bar, proj_pop, branch_btn, nodes_lbl,
        right_btn, term_btn, sync_btn, sidebar, side_seg, side_in, side_add, side_scroll, side_doc,
        center, chat_hdr, chat_title, chat_meta, drop_btn, web_btn, chat_scroll, chat_tv, comp_box,
        comp_scroll, composer, at_btn, status_lbl, send_btn, term_box, term_lbl, term_clear, term_scroll,
        term_tv, term_in, right_box, right_seg, git_bar, commit_in, commit_btn, push_btn, pull_btn,
        pr_btn, revert_btn, right_list_scroll, right_list_doc, diff_scroll, diff_tv,
    };
    ui.win.makeKeyAndOrderFront(None);
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    IDE.with(|slot| *slot.borrow_mut() = Some(ui));
    layout_ide();

    // Auto-layout on window resize via lightweight notification + 2.5s live poller
    if !POLL_STARTED.replace(true) {
        std::thread::spawn(|| loop {
            refresh_state_now();
            refresh_chat_now();
            DispatchQueue::main().exec_async(|| { layout_ide(); render_all(); });
            std::thread::sleep(Duration::from_millis(2500));
        });
        refresh_workspace_async();
    }
    refresh_all_async();
}

/// Handle IDE keyboard shortcuts (Enter to send in composer, ⌘D diff, ⌘J terminal, ⌘R refresh).
pub fn handle_key(e: &NSEvent) -> bool {
    if e.r#type() != NSEventType::KeyDown { return false; }
    let flags = e.modifierFlags();
    let cmd = flags.contains(objc2_app_kit::NSEventModifierFlags::Command);
    let shift = flags.contains(objc2_app_kit::NSEventModifierFlags::Shift);
    let ide_key = IDE.with(|s| s.borrow().as_ref().is_some_and(|u| u.win.isVisible() && u.win.isKeyWindow()));
    if !ide_key { return false; }
    if cmd {
        match e.keyCode() {
            2 => { { let mut st = STATE.lock().unwrap(); st.show_right = !st.show_right; } layout_ide(); return true; } // ⌘D
            38 => { { let mut st = STATE.lock().unwrap(); st.show_term = !st.show_term; } layout_ide(); return true; } // ⌘J
            15 => { refresh_all_async(); return true; } // ⌘R
            45 => { { let mut st = STATE.lock().unwrap(); st.selected_chat = None; st.log_key.clear(); } refresh_chat_async(); render_all(); return true; } // ⌘N
            _ => {}
        }
    }
    if (e.keyCode() == 36 || e.keyCode() == 76) && !shift && !cmd {
        let in_comp = IDE.with(|s| s.borrow().as_ref().is_some_and(|u| {
            u.win.firstResponder().is_some_and(|fr| std::ptr::eq(Retained::as_ptr(&fr).cast::<AnyObject>(), Retained::as_ptr(&u.composer).cast::<AnyObject>()))
        }));
        if in_comp { send_from_composer(); return true; }
    }
    false
}

fn layout_ide() {
    let (show_right, show_term) = { let st = STATE.lock().unwrap(); (st.show_right, st.show_term) };
    IDE.with(|slot| {
        let b = slot.borrow();
        let Some(u) = b.as_ref() else { return };
        let Some(root) = u.win.contentView() else { return };
        let bounds = root.bounds();
        let (w, h) = (bounds.size.width.max(760.0), bounds.size.height.max(520.0));
        let top_h = 46.0;
        let body_h = h - top_h;
        let side_w = 264.0;
        let right_w = if show_right { 360.0 } else { 0.0 };
        let center_w = (w - side_w - right_w).max(320.0);

        // Top bar
        u.top_bar.setFrame(r(0.0, body_h, w, top_h));
        u.nodes_lbl.setFrame(r(766.0, 13.0, (w - 1020.0).max(80.0), 20.0));
        u.right_btn.setFrame(r(w - 244.0, 9.0, 82.0, 28.0));
        u.term_btn.setFrame(r(w - 158.0, 9.0, 82.0, 28.0));
        u.sync_btn.setFrame(r(w - 70.0, 9.0, 54.0, 28.0));

        // Sidebar
        u.sidebar.setFrame(r(0.0, 0.0, side_w, body_h));
        u.side_seg.setFrame(r(8.0, body_h - 34.0, side_w - 16.0, 26.0));
        let show_in = STATE.lock().unwrap().sidebar_tab != 0;
        u.side_in.setHidden(!show_in);
        u.side_add.setHidden(!show_in);
        let list_h = if show_in {
            u.side_in.setFrame(r(8.0, body_h - 68.0, side_w - 54.0, 26.0));
            u.side_add.setFrame(r(side_w - 42.0, body_h - 68.0, 34.0, 26.0));
            body_h - 76.0
        } else { body_h - 42.0 };
        u.side_scroll.setFrame(r(0.0, 0.0, side_w, list_h.max(60.0)));

        // Center
        u.center.setFrame(r(side_w, 0.0, center_w, body_h));
        let term_h = if show_term { 210.0 } else { 0.0 };
        u.term_box.setHidden(!show_term);
        if show_term {
            u.term_box.setFrame(r(0.0, 0.0, center_w, term_h));
            u.term_lbl.setFrame(r(10.0, term_h - 26.0, (center_w - 90.0).max(100.0), 18.0));
            u.term_clear.setFrame(r(center_w - 74.0, term_h - 30.0, 64.0, 24.0));
            u.term_scroll.setFrame(r(0.0, 34.0, center_w, term_h - 66.0));
            u.term_in.setFrame(r(8.0, 5.0, center_w - 16.0, 24.0));
        }
        let comp_h = 112.0;
        u.comp_box.setFrame(r(12.0, term_h + 10.0, center_w - 24.0, comp_h));
        let cw = center_w - 24.0;
        u.comp_scroll.setFrame(r(6.0, 38.0, cw - 12.0, 68.0));
        u.at_btn.setFrame(r(8.0, 6.0, 68.0, 26.0));
        u.status_lbl.setFrame(r(82.0, 9.0, (cw - 180.0).max(60.0), 18.0));
        u.send_btn.setFrame(r(cw - 94.0, 6.0, 86.0, 26.0));

        let hdr_h = 40.0;
        u.chat_hdr.setFrame(r(0.0, body_h - hdr_h, center_w, hdr_h));
        u.chat_title.setFrame(r(14.0, 10.0, (center_w - 310.0).max(120.0), 20.0));
        u.chat_meta.setFrame(r((center_w - 290.0).max(140.0), 11.0, 150.0, 18.0));
        u.drop_btn.setFrame(r(center_w - 134.0, 6.0, 62.0, 28.0));
        u.web_btn.setFrame(r(center_w - 68.0, 6.0, 58.0, 28.0));
        let chat_y = term_h + comp_h + 20.0;
        u.chat_scroll.setFrame(r(0.0, chat_y, center_w, (body_h - hdr_h - chat_y).max(80.0)));

        // Right inspector
        u.right_box.setHidden(!show_right);
        if show_right {
            u.right_box.setFrame(r(side_w + center_w, 0.0, right_w, body_h));
            u.right_seg.setFrame(r(8.0, body_h - 34.0, right_w - 16.0, 26.0));
            let is_git = STATE.lock().unwrap().right_tab == 0;
            u.git_bar.setHidden(!is_git);
            let top_used = if is_git {
                u.git_bar.setFrame(r(0.0, body_h - 106.0, right_w, 68.0));
                u.commit_in.setFrame(r(8.0, 38.0, right_w - 92.0, 26.0));
                u.commit_btn.setFrame(r(right_w - 80.0, 38.0, 72.0, 26.0));
                u.push_btn.setFrame(r(8.0, 6.0, 60.0, 26.0));
                u.pull_btn.setFrame(r(72.0, 6.0, 56.0, 26.0));
                u.pr_btn.setFrame(r(132.0, 6.0, 80.0, 26.0));
                u.revert_btn.setFrame(r(216.0, 6.0, 68.0, 26.0));
                110.0
            } else { 42.0 };
            let list_h = ((body_h - top_used) * 0.36).clamp(110.0, 220.0);
            u.right_list_scroll.setFrame(r(0.0, body_h - top_used - list_h, right_w, list_h));
            u.diff_scroll.setFrame(r(0.0, 0.0, right_w, (body_h - top_used - list_h - 2.0).max(80.0)));
        }
    });
}

// ---- Rendering state into AppKit views (main thread) ----

fn clear_subviews(v: &NSView) {
    let subs = v.subviews();
    for i in (0..subs.count()).rev() { subs.objectAtIndex(i).removeFromSuperview(); }
}

fn render_all() {
    let Some(mtm) = MainThreadMarker::new() else { DispatchQueue::main().exec_async(render_all); return; };
    let snap = STATE.lock().unwrap().clone();
    IDE.with(|slot| {
        let b = slot.borrow();
        let Some(u) = b.as_ref() else { return };

        // Projects popup
        let titles: Vec<String> = std::iter::once("All Projects".into())
            .chain(snap.projects.iter().map(|p| {
                let t = s(&p["title"]);
                let sl = s(&p["slug"]);
                if t.is_empty() { sl.to_string() } else { t.to_string() }
            })).collect();
        if u.proj_pop.numberOfItems() as usize != titles.len() {
            u.proj_pop.removeAllItems();
            for t in &titles { u.proj_pop.addItemWithTitle(&ns(t)); }
        }
        let sel_idx = if snap.selected_project.is_empty() { 0 } else {
            snap.projects.iter().position(|p| s(&p["slug"]) == snap.selected_project).map(|i| i + 1).unwrap_or(0)
        };
        if (sel_idx as isize) < u.proj_pop.numberOfItems() { u.proj_pop.selectItemAtIndex(sel_idx as isize); }

        // Branch & nodes
        let br = if snap.git_branch.is_empty() { "⎇ —".into() } else { format!("⎇ {} ({})", snap.git_branch, snap.git_changes.len()) };
        u.branch_btn.setTitle(&ns(&br));
        let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        let online: Vec<String> = snap.nodes.iter().filter(|n| now_ms - n["seen"].as_i64().unwrap_or(0) < 90_000)
            .map(|n| format!("● {}", s(&n["name"]))).collect();
        u.nodes_lbl.setStringValue(&ns(&if online.is_empty() { "● Server".into() } else { format!("● Server  {}", online.join("  ")) }));

        // Chat header
        if let Some(tid) = snap.selected_chat {
            let t = snap.tasks.iter().find(|t| t["id"].as_i64() == Some(tid));
            let title = t.map(|t| format!("#{tid} · {} [{}]", s(&t["title"]), s(&t["status"]))).unwrap_or_else(|| format!("Task #{tid}"));
            u.chat_title.setStringValue(&ns(&title));
            u.drop_btn.setHidden(t.is_some_and(|t| matches!(s(&t["status"]), "done" | "dropped")));
            u.chat_meta.setStringValue(&ns(t.map(|t| s(&t["project"])).unwrap_or("")));
        } else {
            u.chat_title.setStringValue(&ns("Orchestrator · pinned"));
            u.drop_btn.setHidden(true);
            let tot = snap.planner_usage["total"].as_i64().unwrap_or(0);
            u.chat_meta.setStringValue(&ns(&if tot > 0 { format!("{}k tokens", tot / 1000) } else { String::new() }));
        }
        if !snap.status_note.is_empty() { u.status_lbl.setStringValue(&ns(&snap.status_note)); }

        // Sidebar content (skip rebuild when unchanged to prevent scroll/click flicker)
        let w = 248.0;
        let mut items: Vec<(String, Option<isize>, objc2::runtime::Sel, bool, bool)> = Vec::new();
        let mut thread_ids: Vec<Option<i64>> = Vec::new();
        let mut rule_ids: Vec<i64> = Vec::new();
        if snap.sidebar_tab == 0 {
            thread_ids.push(None);
            items.push(("★ Orchestrator".into(), Some(0), sel!(selectThread:), snap.selected_chat.is_none(), false));
            let filtered: Vec<&Value> = snap.tasks.iter().filter(|t| {
                snap.selected_project.is_empty() || s(&t["project"]) == snap.selected_project
            }).take(45).collect();
            for t in filtered {
                let id = t["id"].as_i64().unwrap_or(0);
                let dot = match s(&t["status"]) { "needs" => "🔴", "working" | "open" => "🟡", "done" => "○", _ => "·" };
                let proj = s(&t["project"]);
                let tag_str = if proj.is_empty() { String::new() } else { format!("[{proj}] ") };
                let idx = thread_ids.len() as isize;
                thread_ids.push(Some(id));
                items.push((format!("{dot} {tag_str}{}", hive_protocol::short(s(&t["title"]), 28)), Some(idx), sel!(selectThread:), snap.selected_chat == Some(id), false));
            }
        } else if snap.sidebar_tab == 1 {
            for r_item in &snap.rules {
                let rid = r_item["id"].as_i64().unwrap_or(0);
                let sc = s(&r_item["scope"]);
                let sc_lbl = if sc.is_empty() { "global" } else { sc };
                let idx = rule_ids.len() as isize;
                rule_ids.push(rid);
                items.push((format!("R{rid} ({sc_lbl}): {}  [×]", hive_protocol::short(s(&r_item["text"]), 30)), Some(idx), sel!(deleteRule:), false, false));
            }
        } else {
            for section in ["profile", "contacts", "playbooks"] {
                if let Some(arr) = snap.memory[section].as_array() {
                    items.push((section.to_uppercase(), None, sel!(syncNow:), false, true));
                    for row in arr.iter().take(20) {
                        let k = s(&row["key"]);
                        let v = s(&row["value"]);
                        items.push((format!("{k}: {}", hive_protocol::short(v, 30)), None, sel!(syncNow:), false, false));
                    }
                }
            }
        }
        let side_sig: String = items.iter().map(|(t, _, _, sel, _)| format!("{t}|{sel}\n")).collect();
        if side_sig != snap.side_sig {
            clear_subviews(&u.side_doc);
            {
                let mut st = STATE.lock().unwrap();
                st.thread_ids = thread_ids;
                st.rule_ids = rule_ids;
                st.side_sig = side_sig;
            }
            let row_h = 30.0;
            let total_h = (items.len() as f64 * row_h + 12.0).max(u.side_scroll.bounds().size.height);
            u.side_doc.setFrame(r(0.0, 0.0, w, total_h));
            for (i, (title, tag, action, selected, is_hdr)) in items.iter().enumerate() {
                let y = total_h - (i as f64 + 1.0) * row_h - 4.0;
                if *is_hdr || tag.is_none() {
                    let lbl = label(mtm, title, if *is_hdr { 11.0 } else { 12.0 }, *is_hdr, &rgb(0.62, 0.62, 0.70), r(10.0, y + 4.0, w - 16.0, 22.0));
                    u.side_doc.addSubview(&lbl);
                } else {
                    let btn = make_btn(mtm, title, r(6.0, y + 1.0, w - 10.0, 27.0), &u.actions, *action, tag.unwrap());
                    btn.setAlignment(NSTextAlignment::Left);
                    btn.setBordered(false);
                    if *selected {
                        set_bg(&btn, &rgb(0.18, 0.16, 0.12));
                        set_border(&btn, &rgb(0.96, 0.62, 0.05), 1.0, 6.0);
                    }
                    u.side_doc.addSubview(&btn);
                }
            }
        }

        // Chat transcript (only update when changed; preserve scroll when scrolled up)
        let attr = build_transcript_attr(&snap.log_rows);
        if let Some(storage) = unsafe { u.chat_tv.textStorage() } {
            let cur_len = storage.length();
            let new_len = attr.length();
            if cur_len != new_len || snap.log_key.is_empty() {
                let clip = u.chat_scroll.contentView().bounds();
                let doc_h = u.chat_tv.bounds().size.height;
                let near_bottom = doc_h <= clip.size.height + 40.0 || (clip.origin.y + clip.size.height) >= doc_h - 60.0;
                storage.setAttributedString(&attr);
                if near_bottom || snap.log_key.is_empty() {
                    u.chat_tv.scrollRangeToVisible(NSRange::new(new_len, 0));
                }
            }
        }

        // Right inspector list + diff/preview (skip rebuild when unchanged)
        let rw = 344.0;
        let (rows, action, sel_path): (Vec<(String, String)>, objc2::runtime::Sel, Option<&String>) = if snap.right_tab == 0 {
            (snap.git_changes.iter().map(|(c, p)| (format!("{c:>2}  {p}"), p.clone())).collect(), sel!(selectChange:), snap.selected_change.as_ref())
        } else {
            (snap.files.iter().take(120).map(|p| (format!("📄 {p}"), p.clone())).collect(), sel!(selectFile:), snap.selected_file.as_ref())
        };
        let right_sig: String = format!("{}|{:?}|{}", snap.right_tab, sel_path, rows.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join("\n"));
        if right_sig != snap.right_sig {
            clear_subviews(&u.right_list_doc);
            {
                let mut st = STATE.lock().unwrap();
                if snap.right_tab == 0 { st.change_paths = rows.iter().map(|x| x.1.clone()).collect(); }
                else { st.file_paths = rows.iter().map(|x| x.1.clone()).collect(); }
                st.right_sig = right_sig;
            }
            let rtotal = (rows.len() as f64 * 26.0 + 10.0).max(u.right_list_scroll.bounds().size.height);
            u.right_list_doc.setFrame(r(0.0, 0.0, rw, rtotal));
            for (i, (lbl, path)) in rows.iter().enumerate() {
                let y = rtotal - (i as f64 + 1.0) * 26.0 - 4.0;
                let btn = make_btn(mtm, lbl, r(6.0, y, rw - 10.0, 24.0), &u.actions, action, i as isize);
                btn.setAlignment(NSTextAlignment::Left);
                btn.setBordered(false);
                if sel_path.is_some_and(|sp| sp == path) { set_bg(&btn, &rgb(0.16, 0.16, 0.22)); }
                u.right_list_doc.addSubview(&btn);
            }
        }
        let diff_sig = format!("{}|{}|{}", snap.right_tab, snap.diff_text.len(), snap.file_preview.len());
        if diff_sig != snap.diff_sig {
            STATE.lock().unwrap().diff_sig = diff_sig;
            if let Some(storage) = unsafe { u.diff_tv.textStorage() } {
                let content = if snap.right_tab == 0 { build_diff_attr(&snap.diff_text) } else {
                    let txt = if snap.file_preview.is_empty() { "Click a file above to inspect it." } else { &snap.file_preview };
                    attr_chunk(txt, &NSFont::monospacedSystemFontOfSize_weight(11.5, 0.0), &rgb(0.88, 0.88, 0.92), None)
                };
                storage.setAttributedString(&content);
            }
        }

        // Terminal header + log
        let cwd = active_cwd(&snap);
        u.term_lbl.setStringValue(&ns(&format!("TERMINAL · {cwd}")));
        render_terminal_inner(u, &snap.term_log);
    });
}

fn render_terminal() {
    let txt = STATE.lock().unwrap().term_log.clone();
    IDE.with(|s| if let Some(u) = s.borrow().as_ref() { render_terminal_inner(u, &txt); });
}

fn render_terminal_inner(u: &IdeUi, txt: &str) {
    if let Some(storage) = unsafe { u.term_tv.textStorage() } {
        let a = attr_chunk(txt, &NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0), &rgb(0.86, 0.92, 0.86), None);
        if storage.length() != a.length() {
            storage.setAttributedString(&a);
            u.term_tv.scrollRangeToVisible(NSRange::new(a.length(), 0));
        }
    }
}

fn set_status(msg: &str) {
    STATE.lock().unwrap().status_note = msg.into();
    DispatchQueue::main().exec_async(render_all);
}

// ---- Background data & workspace operations ----

fn active_cwd(st: &State) -> String {
    if let Some(p) = st.projects.iter().find(|p| s(&p["slug"]) == st.selected_project) {
        let path = s(&p["path"]);
        if !path.is_empty() { return path.to_string(); }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let default_hive = format!("{home}/hive");
    if Path::new(&default_hive).is_dir() { default_hive } else { home }
}

fn active_node(st: &State) -> String {
    st.projects.iter().find(|p| s(&p["slug"]) == st.selected_project).map(|p| s(&p["node"]).to_string()).unwrap_or_default()
}

fn run_local_or_remote(action: &str, mut body: Value) -> Result<Value, String> {
    let (proj, cwd, node) = {
        let st = STATE.lock().unwrap();
        (st.selected_project.clone(), active_cwd(&st), active_node(&st))
    };
    let this_mac = hive_protocol::stable_id(crate::os::KIND);
    let is_local = (node.is_empty() || node == this_mac || node == "mac") && Path::new(&cwd).is_dir();
    if is_local {
        let sh = |cmd: &str| -> Result<String, String> {
            let out = Command::new("/bin/sh").args(["-lc", cmd]).current_dir(&cwd).output().map_err(|e| e.to_string())?;
            let txt = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            if out.status.success() { Ok(txt) } else { Err(txt) }
        };
        match action {
            "status" => {
                let raw = sh("git status --porcelain=v1 -b 2>&1 || true")?;
                let mut branch = String::new();
                let mut changes = Vec::new();
                for l in raw.lines() {
                    if let Some(b) = l.strip_prefix("## ") { branch = b.split("...").next().unwrap_or(b).trim().into(); }
                    else if l.len() >= 4 { changes.push(json!({ "code": l[..2].trim(), "path": l[3..].trim() })); }
                }
                return Ok(json!({ "branch": branch, "changes": changes }));
            }
            "diff" => {
                let f = s(&body["file"]);
                let cmd = if f.is_empty() { "git diff --no-color | head -c 120000".into() } else {
                    let q = format!("'{}'", f.replace('\'', "'\\''"));
                    format!("d=$(git diff --no-color HEAD -- {q} 2>/dev/null); [ -n \"$d\" ] && printf '%s' \"$d\" || sed -n '1,300p' {q} 2>/dev/null | sed 's/^/+ /'")
                };
                return Ok(json!({ "diff": sh(&cmd).unwrap_or_default() }));
            }
            "files" => {
                let raw = sh("(git ls-files --cached --others --exclude-standard 2>/dev/null || find . -maxdepth 3 -not -path '*/.*' -not -path './target/*' | sed 's|^./||') | head -n 400")?;
                return Ok(json!({ "files": raw.lines().filter(|l| !l.is_empty()).collect::<Vec<_>>() }));
            }
            "read" => {
                let f = s(&body["file"]);
                let txt = std::fs::read_to_string(Path::new(&cwd).join(f)).map_err(|e| e.to_string())?;
                return Ok(json!({ "content": txt.chars().take(60_000).collect::<String>() }));
            }
            "exec" => {
                let cmd = s(&body["command"]);
                return match sh(cmd) { Ok(o) => Ok(json!({ "ok": true, "output": o })), Err(o) => Ok(json!({ "ok": false, "output": o })) };
            }
            "git" => {
                let op = s(&body["op"]);
                let q = |x: &str| format!("'{}'", x.replace('\'', "'\\''"));
                let cmd = match op {
                    "commit" => format!("git add -A && git commit -m {}", q(s(&body["message"]))),
                    "push" => "git push".into(),
                    "pull" => "git pull --rebase".into(),
                    "pr" => "gh pr create --draft --fill".into(),
                    "revert" => format!("git checkout -- {} 2>/dev/null || rm -f {}", q(s(&body["file"])), q(s(&body["file"]))),
                    _ => return Err(format!("Unknown git op {op}")),
                };
                return Ok(json!({ "ok": true, "output": sh(&cmd)? }));
            }
            _ => {}
        }
    }
    let c = crate::tailnet::load().ok_or("Not connected to Hive Server.")?;
    body["action"] = json!(action);
    body["project"] = json!(proj);
    body["path"] = json!(cwd);
    body["node"] = json!(node);
    let (code, v) = hive_protocol::call(&c, "POST", "/api/workspace", Some(&body), 60)?;
    if code == 200 { Ok(v) } else { Err(v["error"].as_str().unwrap_or("workspace error").into()) }
}

fn send_from_composer() {
    let text = IDE.with(|s| s.borrow().as_ref().map(|u| {
        let t = u.composer.string().to_string();
        u.composer.setString(&ns(""));
        t
    }).unwrap_or_default());
    let text = text.trim().to_string();
    if text.is_empty() { return; }
    let (chat_id, proj, cwd, mode, effort) = {
        let st = STATE.lock().unwrap();
        (st.selected_chat, st.selected_project.clone(), active_cwd(&st), st.mode.clone(), st.effort.clone())
    };
    set_status("Sending…");
    std::thread::spawn(move || {
        let Some(c) = crate::tailnet::load() else { set_status("Not connected to Hive."); return; };
        let prefixed = if mode == "plan" { format!("[PLAN MODE: outline a concise step-by-step plan and wait before editing]\n{text}") } else { text };
        let res = if let Some(tid) = chat_id {
            hive_protocol::call(&c, "POST", &format!("/api/tasks/{tid}/message"), Some(&json!({ "text": prefixed })), 30)
        } else {
            hive_protocol::call(&c, "POST", "/api/requests?wait=1", Some(&json!({
                "text": prefixed, "node": crate::os::KIND,
                "context": { "project": proj, "folder": cwd, "mode": mode, "effort": effort }
            })), 170)
        };
        match res {
            Ok((200, _)) => set_status("Sent"),
            Ok((code, v)) => set_status(&format!("Error {code}: {}", s(&v["error"]))),
            Err(e) => set_status(&format!("Send failed: {e}")),
        }
        refresh_state_now();
        refresh_chat_now();
        DispatchQueue::main().exec_async(render_all);
    });
}

fn refresh_state_now() {
    let Some(c) = crate::tailnet::load() else { return };
    if let Ok((200, v)) = hive_protocol::call(&c, "GET", "/api/state?view=dashboard", None, 10) {
        let mut st = STATE.lock().unwrap();
        st.projects = v["projects"].as_array().cloned().unwrap_or_default();
        st.tasks = v["tasks"].as_array().cloned().unwrap_or_default();
        st.agents = v["agents"].as_array().cloned().unwrap_or_default();
        st.nodes = v["nodes"].as_array().cloned().unwrap_or_default();
        st.planner_usage = v["planner_usage"].clone();
    }
    let tab = STATE.lock().unwrap().sidebar_tab;
    if tab == 1 {
        if let Ok((200, v)) = hive_protocol::call(&c, "GET", "/api/rules", None, 10) {
            STATE.lock().unwrap().rules = v.as_array().cloned().unwrap_or_default();
        }
    } else if tab == 2 {
        if let Ok((200, v)) = hive_protocol::call(&c, "GET", "/api/memory", None, 10) {
            STATE.lock().unwrap().memory = v;
        }
    }
}

fn refresh_chat_now() {
    let Some(c) = crate::tailnet::load() else { return };
    let sel = STATE.lock().unwrap().selected_chat;
    let rows = if let Some(tid) = sel {
        hive_protocol::call(&c, "GET", &format!("/api/tasks/{tid}?session=1&after=0"), None, 10)
            .ok().and_then(|(_, v)| v["log"].as_array().cloned()).unwrap_or_default()
    } else {
        hive_protocol::call(&c, "GET", "/api/orchestrator?page=recent", None, 10)
            .ok().and_then(|(_, v)| v.as_array().cloned()).unwrap_or_default()
    };
    let mut st = STATE.lock().unwrap();
    if st.selected_chat == sel {
        st.log_rows = rows;
        st.log_key = format!("{sel:?}");
    }
}

fn refresh_workspace_now() {
    if let Ok(v) = run_local_or_remote("status", json!({})) {
        let mut st = STATE.lock().unwrap();
        st.git_branch = s(&v["branch"]).into();
        st.git_changes = v["changes"].as_array().into_iter().flatten()
            .map(|c| (s(&c["code"]).into(), s(&c["path"]).into())).collect();
    }
    if STATE.lock().unwrap().right_tab == 0 {
        let file = STATE.lock().unwrap().selected_change.clone().unwrap_or_default();
        if let Ok(v) = run_local_or_remote("diff", json!({ "file": file })) {
            STATE.lock().unwrap().diff_text = s(&v["diff"]).into();
        }
    } else if let Ok(v) = run_local_or_remote("files", json!({})) {
        STATE.lock().unwrap().files = v["files"].as_array().into_iter().flatten().map(|x| s(x).into()).collect();
    }
}

fn refresh_all_async() {
    std::thread::spawn(|| {
        refresh_state_now();
        refresh_chat_now();
        refresh_workspace_now();
        DispatchQueue::main().exec_async(|| { layout_ide(); render_all(); });
    });
}
fn refresh_chat_async() { std::thread::spawn(|| { refresh_chat_now(); DispatchQueue::main().exec_async(render_all); }); }
fn refresh_workspace_async() { std::thread::spawn(|| { refresh_workspace_now(); DispatchQueue::main().exec_async(render_all); }); }
fn refresh_diff_async() {
    std::thread::spawn(|| {
        let file = STATE.lock().unwrap().selected_change.clone().unwrap_or_default();
        if let Ok(v) = run_local_or_remote("diff", json!({ "file": file })) { STATE.lock().unwrap().diff_text = s(&v["diff"]).into(); }
        DispatchQueue::main().exec_async(render_all);
    });
}
fn refresh_file_preview_async() {
    std::thread::spawn(|| {
        let Some(file) = STATE.lock().unwrap().selected_file.clone() else { return };
        if let Ok(v) = run_local_or_remote("read", json!({ "file": file })) { STATE.lock().unwrap().file_preview = s(&v["content"]).into(); }
        DispatchQueue::main().exec_async(render_all);
    });
}
fn run_git_op(op: &str, mut body: Value) {
    let op = op.to_string();
    set_status(&format!("git {op}…"));
    std::thread::spawn(move || {
        body["op"] = json!(op);
        match run_local_or_remote("git", body) {
            Ok(v) => set_status(&format!("git {op} ok: {}", hive_protocol::short(s(&v["output"]).trim(), 80))),
            Err(e) => set_status(&format!("git {op} failed: {}", hive_protocol::short(&e, 90))),
        }
        refresh_workspace_now();
        DispatchQueue::main().exec_async(render_all);
    });
}
fn run_terminal_command(cmd: String) {
    {
        let mut st = STATE.lock().unwrap();
        st.term_log.push_str(&format!("$ {cmd}\n"));
    }
    render_terminal();
    std::thread::spawn(move || {
        let out = match run_local_or_remote("exec", json!({ "command": cmd })) {
            Ok(v) => s(&v["output"]).to_string(),
            Err(e) => format!("error: {e}\n"),
        };
        {
            let mut st = STATE.lock().unwrap();
            st.term_log.push_str(&out);
            if !out.ends_with('\n') { st.term_log.push('\n'); }
            if st.term_log.len() > 80_000 { let cut = st.term_log.len() - 60_000; st.term_log.drain(..cut); }
        }
        refresh_workspace_now();
        DispatchQueue::main().exec_async(render_all);
    });
}
