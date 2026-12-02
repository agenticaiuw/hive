//! Native macOS T3-Code-style developer IDE — 100% Rust + AppKit (zero Electron, zero WebView).
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSAutoresizingMaskOptions,
    NSBackingStoreType, NSBezelStyle, NSButton, NSColor, NSEvent, NSEventModifierFlags,
    NSEventType, NSFont, NSLineBreakMode, NSOpenPanel, NSPopUpButton, NSScrollView,
    NSSegmentSwitchTracking, NSSegmentedControl, NSTextAlignment, NSTextField, NSTextView, NSView,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSDictionary, NSMutableAttributedString, NSObject, NSPoint,
    NSRange, NSRect, NSSize, NSString,
};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

#[derive(Clone, Default)]
struct ProviderStatus {
    id: &'static str,
    label: &'static str,
    signed_in: bool,
    detail: String,
}

#[derive(Clone)]
struct LocalThread {
    id: i64,
    provider: String,
    title: String,
    cwd: String,
    session_id: Option<String>,
    running: bool,
    log: Vec<Value>,
}

#[derive(Clone, Default)]
struct State {
    projects: Vec<Value>,
    tasks: Vec<Value>,
    nodes: Vec<Value>,
    rules: Vec<Value>,
    memory: Value,
    planner_usage: Value,
    selected_project: String,
    selected_chat: Option<i64>,
    provider: String,
    providers: Vec<ProviderStatus>,
    local_threads: Vec<LocalThread>,
    next_local_id: i64,
    sidebar_tab: usize,
    right_tab: usize,
    show_right: bool,
    show_term: bool,
    mode: String,
    effort: String,
    log_rows: Vec<Value>,
    log_key: String,
    git_branch: String,
    git_changes: Vec<(String, String)>,
    selected_change: Option<String>,
    diff_text: String,
    files: Vec<String>,
    selected_file: Option<String>,
    file_preview: String,
    term_log: String,
    status_note: String,
    thread_ids: Vec<Option<i64>>,
    change_paths: Vec<String>,
    file_paths: Vec<String>,
    rule_ids: Vec<i64>,
    side_sig: String,
    right_sig: String,
    diff_sig: String,
}
static STATE: LazyLock<Arc<Mutex<State>>> = LazyLock::new(|| {
    Arc::new(Mutex::new(State {
        show_right: true,
        provider: "hive".into(),
        next_local_id: -1,
        mode: "build".into(),
        effort: "default".into(),
        ..Default::default()
    }))
});

fn r(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}
fn rgb(r: f64, g: f64, b: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0)
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn style_layer(v: &NSView, bg: Option<&NSColor>, border: Option<(&NSColor, f64, f64)>) {
    v.setWantsLayer(true);
    unsafe {
        let l: *mut AnyObject = msg_send![v, layer];
        if l.is_null() {
            return;
        }
        if let Some(c) = bg {
            let cg: *const AnyObject = msg_send![c, CGColor];
            let _: () = msg_send![l, setBackgroundColor: cg];
        }
        if let Some((c, w, rad)) = border {
            let cg: *const AnyObject = msg_send![c, CGColor];
            let _: () = msg_send![l, setBorderColor: cg];
            let _: () = msg_send![l, setBorderWidth: w];
            let _: () = msg_send![l, setCornerRadius: rad];
        }
    }
}
fn label(
    mtm: MainThreadMarker,
    text: &str,
    size: f64,
    bold: bool,
    col: &NSColor,
    frame: NSRect,
) -> Retained<NSTextField> {
    let f = NSTextField::labelWithString(&ns(text), mtm);
    f.setFrame(frame);
    let font = if bold {
        NSFont::boldSystemFontOfSize(size)
    } else {
        NSFont::systemFontOfSize(size)
    };
    f.setFont(Some(&font));
    f.setTextColor(Some(col));
    f.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    f
}
fn btn(
    mtm: MainThreadMarker,
    title: &str,
    frame: NSRect,
    target: &IdeActions,
    action: Sel,
    tag: isize,
) -> Retained<NSButton> {
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm)
    };
    b.setFrame(frame);
    b.setBezelStyle(NSBezelStyle::Push);
    b.setTag(tag);
    b
}
fn scroll_text(
    mtm: MainThreadMarker,
    frame: NSRect,
    edit: bool,
    mono: bool,
    bg: &NSColor,
) -> (Retained<NSScrollView>, Retained<NSTextView>) {
    let sv = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    sv.setHasVerticalScroller(true);
    sv.setDrawsBackground(true);
    sv.setBackgroundColor(bg);
    let tv = NSTextView::initWithFrame(
        NSTextView::alloc(mtm),
        r(
            0.0,
            0.0,
            frame.size.width.max(100.0),
            frame.size.height.max(60.0),
        ),
    );
    tv.setEditable(edit);
    tv.setSelectable(true);
    tv.setRichText(!edit);
    tv.setDrawsBackground(true);
    tv.setBackgroundColor(bg);
    tv.setTextColor(Some(&rgb(0.92, 0.92, 0.94)));
    tv.setInsertionPointColor(Some(&rgb(0.96, 0.62, 0.05)));
    let font = if mono {
        NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0)
    } else {
        NSFont::systemFontOfSize(13.5)
    };
    tv.setFont(Some(&font));
    tv.setTextContainerInset(NSSize::new(10.0, 8.0));
    tv.setVerticallyResizable(true);
    tv.setHorizontallyResizable(false);
    tv.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    sv.setDocumentView(Some(&tv));
    (sv, tv)
}
fn scroll_list(
    mtm: MainThreadMarker,
    frame: NSRect,
    bg: &NSColor,
) -> (Retained<NSScrollView>, Retained<NSView>) {
    let sv = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    sv.setHasVerticalScroller(true);
    sv.setDrawsBackground(true);
    sv.setBackgroundColor(bg);
    let doc = NSView::initWithFrame(
        NSView::alloc(mtm),
        r(
            0.0,
            0.0,
            frame.size.width.max(100.0),
            frame.size.height.max(100.0),
        ),
    );
    style_layer(&doc, Some(bg), None);
    sv.setDocumentView(Some(&doc));
    (sv, doc)
}
fn attr(
    text: &str,
    font: &NSFont,
    col: &NSColor,
    bg: Option<&NSColor>,
) -> Retained<NSAttributedString> {
    unsafe {
        let mut ks = vec![
            objc2_app_kit::NSFontAttributeName,
            objc2_app_kit::NSForegroundColorAttributeName,
        ];
        let mut vs: Vec<&AnyObject> = vec![
            &*(font as *const NSFont as *const AnyObject),
            &*(col as *const NSColor as *const AnyObject),
        ];
        if let Some(bg) = bg {
            ks.push(objc2_app_kit::NSBackgroundColorAttributeName);
            vs.push(&*(bg as *const NSColor as *const AnyObject));
        }
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &ns(text),
            Some(&NSDictionary::from_slices(&ks, &vs)),
        )
    }
}
fn push(
    out: &NSMutableAttributedString,
    text: &str,
    font: &NSFont,
    col: &NSColor,
    bg: Option<&NSColor>,
) {
    out.appendAttributedString(&attr(text, font, col, bg));
}

fn render_md(out: &NSMutableAttributedString, text: &str) {
    let (bf, hf, mf) = (
        NSFont::systemFontOfSize(13.5),
        NSFont::boldSystemFontOfSize(14.5),
        NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0),
    );
    let (fg, head, code, cbg, grn, red) = (
        rgb(0.92, 0.92, 0.94),
        rgb(0.98, 0.98, 1.0),
        rgb(0.95, 0.80, 0.45),
        rgb(0.11, 0.11, 0.14),
        rgb(0.29, 0.87, 0.50),
        rgb(0.97, 0.44, 0.44),
    );
    let mut in_code = false;
    for l in text.lines() {
        if l.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            push(
                out,
                &format!("  {l}\n"),
                &mf,
                if l.starts_with('+') && !l.starts_with("+++") {
                    &grn
                } else if l.starts_with('-') && !l.starts_with("---") {
                    &red
                } else {
                    &code
                },
                Some(&cbg),
            );
        } else if let Some(h) = l
            .strip_prefix("### ")
            .or_else(|| l.strip_prefix("## "))
            .or_else(|| l.strip_prefix("# "))
        {
            push(out, &format!("{h}\n"), &hf, &head, None);
        } else {
            push(out, &format!("{l}\n"), &bf, &fg, None);
        }
    }
}

fn transcript_attr(rows: &[Value]) -> Retained<NSAttributedString> {
    let (out, meta, mono) = (
        NSMutableAttributedString::new(),
        NSFont::boldSystemFontOfSize(11.5),
        NSFont::monospacedSystemFontOfSize_weight(11.5, 0.0),
    );
    let (amb, blu, mutd, grn, red, tbg) = (
        rgb(0.96, 0.62, 0.05),
        rgb(0.45, 0.72, 0.98),
        rgb(0.56, 0.56, 0.62),
        rgb(0.29, 0.87, 0.50),
        rgb(0.97, 0.44, 0.44),
        rgb(0.10, 0.10, 0.13),
    );
    for row in rows {
        let (who, text) = (s(&row["who"]), s(&row["text"]));
        if who == "tool-item" {
            if let Ok(item) = serde_json::from_str::<Value>(text) {
                let (kind, failed) = (
                    s(&item["type"]),
                    s(&item["status"]) == "failed"
                        || item["exitCode"].as_i64().is_some_and(|c| c != 0),
                );
                let title = match kind {
                    "commandExecution" => format!("▸ $ {}", s(&item["command"])),
                    "fileChange" => format!(
                        "▸ Updated {}",
                        item["changes"]
                            .as_array()
                            .map(|a| a
                                .iter()
                                .map(|c| s(&c["path"]))
                                .collect::<Vec<_>>()
                                .join(", "))
                            .unwrap_or_default()
                    ),
                    _ => format!("▸ {} {}", s(&item["tool"]), item["arguments"]),
                };
                push(
                    &out,
                    &format!("{title}\n"),
                    &mono,
                    if failed { &red } else { &mutd },
                    Some(&tbg),
                );
                if kind == "fileChange" {
                    for c in item["changes"].as_array().into_iter().flatten() {
                        for dl in s(&c["diff"]).lines().take(24) {
                            push(
                                &out,
                                &format!("  {dl}\n"),
                                &mono,
                                if dl.starts_with('+') {
                                    &grn
                                } else if dl.starts_with('-') {
                                    &red
                                } else {
                                    &mutd
                                },
                                Some(&tbg),
                            );
                        }
                    }
                } else {
                    for ol in item["aggregatedOutput"]
                        .as_str()
                        .or_else(|| item["output"].as_str())
                        .unwrap_or("")
                        .lines()
                        .take(6)
                    {
                        push(&out, &format!("  {ol}\n"), &mono, &mutd, Some(&tbg));
                    }
                }
                push(&out, "\n", &mono, &mutd, None);
            }
            continue;
        }
        if who == "owner" || who.starts_with("owner via ") {
            push(&out, "YOU\n", &meta, &amb, None);
            render_md(&out, text);
            push(&out, "\n", &meta, &mutd, None);
        } else if matches!(who, "agent" | "hive" | "done" | "needs you") {
            let tag = match who {
                "hive" => "ORCHESTRATOR",
                "done" => "DONE",
                "needs you" => "NEEDS YOU",
                _ => "AGENT",
            };
            push(
                &out,
                &format!("{tag}\n"),
                &meta,
                if who == "needs you" { &red } else { &blu },
                None,
            );
            render_md(&out, text);
            push(&out, "\n", &meta, &mutd, None);
        } else if who != "orchestrator input" {
            push(
                &out,
                &format!(
                    "[{who}] {}\n\n",
                    hive_protocol::short(&text.lines().take(2).collect::<Vec<_>>().join(" "), 180)
                ),
                &mono,
                &mutd,
                None,
            );
        }
    }
    if out.length() == 0 {
        push(&out, "Select a project folder above, choose Build or Plan mode, and tell Hive what to build.\n", &NSFont::systemFontOfSize(13.5), &mutd, None);
    }
    Retained::into_super(out)
}

fn diff_attr(diff: &str) -> Retained<NSAttributedString> {
    let (out, f, fb) = (
        NSMutableAttributedString::new(),
        NSFont::monospacedSystemFontOfSize_weight(11.5, 0.0),
        NSFont::monospacedSystemFontOfSize_weight(11.5, 0.4),
    );
    let (grn, gbg, red, rbg, blu, fg, wht) = (
        rgb(0.29, 0.87, 0.50),
        rgb(0.08, 0.19, 0.11),
        rgb(0.97, 0.44, 0.44),
        rgb(0.22, 0.09, 0.10),
        rgb(0.45, 0.72, 0.98),
        rgb(0.84, 0.84, 0.88),
        rgb(0.98, 0.98, 1.0),
    );
    for l in diff.lines() {
        if l.starts_with("diff --git") || l.starts_with("+++ ") || l.starts_with("--- ") {
            push(&out, &format!("{l}\n"), &fb, &wht, None);
        } else if l.starts_with("@@") {
            push(&out, &format!("{l}\n"), &f, &blu, None);
        } else if l.starts_with('+') {
            push(&out, &format!("{l}\n"), &f, &grn, Some(&gbg));
        } else if l.starts_with('-') {
            push(&out, &format!("{l}\n"), &f, &red, Some(&rbg));
        } else {
            push(&out, &format!("{l}\n"), &f, &fg, None);
        }
    }
    if out.length() == 0 {
        push(
            &out,
            "Working tree clean.\n",
            &f,
            &rgb(0.55, 0.55, 0.62),
            None,
        );
    }
    Retained::into_super(out)
}

define_class!(
    #[unsafe(super(NSObject))] #[thread_kind = MainThreadOnly]
    struct IdeActions;
    impl IdeActions {
        #[unsafe(method(pickProject:))] fn pick_project(&self, p: &NSPopUpButton) {
            let idx = p.indexOfSelectedItem(); let mut st = STATE.lock().unwrap();
            st.selected_project = if idx == 0 { String::new() } else { st.projects.get((idx - 1) as usize).map(|x| s(&x["slug"]).into()).unwrap_or_default() };
            st.selected_change = None; st.selected_file = None; drop(st); refresh_ws_async(); render_all();
        }
        #[unsafe(method(addFolder:))] fn add_folder(&self, _: Option<&NSObject>) {
            let panel = NSOpenPanel::openPanel(MainThreadMarker::new().unwrap());
            panel.setCanChooseDirectories(true); panel.setCanChooseFiles(false); panel.setAllowsMultipleSelection(false); panel.setPrompt(Some(&ns("Add Project")));
            if panel.runModal() != 1 { return; }
            let Some(path) = panel.URL().and_then(|u| u.path()).map(|p| p.to_string()) else { return; };
            let name = Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("project").to_string();
            let (slug, node_id) = (name.to_lowercase().replace(' ', "-"), hive_protocol::stable_id(crate::os::KIND));
            std::thread::spawn(move || { if let Some(c) = crate::tailnet::load() { let _ = hive_protocol::call(&c, "POST", "/api/projects", Some(&json!({"slug":slug,"title":name,"path":path,"node":node_id,"default_nodes":[crate::os::KIND,"vm"]})), 15); STATE.lock().unwrap().selected_project = slug; } refresh_state_now(); refresh_ws_now(); DispatchQueue::main().exec_async(render_all); });
        }
        #[unsafe(method(pickMode:))] fn pick_mode(&self, p: &NSPopUpButton) { STATE.lock().unwrap().mode = if p.indexOfSelectedItem() == 1 { "plan" } else { "build" }.into(); render_all(); }
        #[unsafe(method(pickEffort:))] fn pick_effort(&self, p: &NSPopUpButton) { STATE.lock().unwrap().effort = match p.indexOfSelectedItem() { 1 => "fast", 2 => "deep", _ => "default" }.into(); render_all(); }
        #[unsafe(method(pickProvider:))] fn pick_provider(&self, p: &NSPopUpButton) {
            let prov = match p.indexOfSelectedItem() { 1 => "codex", 2 => "claude", 3 => "antigravity", _ => "hive" };
            let mut st = STATE.lock().unwrap();
            st.provider = prov.into();
            if prov != "hive" && st.selected_chat.is_none_or(|id| id > 0) {
                st.selected_chat = None;
                st.log_rows.clear();
                st.log_key.clear();
            } else if prov == "hive" && st.selected_chat.is_some_and(|id| id < 0) {
                st.selected_chat = None;
                st.log_key.clear();
            }
            drop(st);
            refresh_chat_async();
            render_all();
        }
        #[unsafe(method(useProvider:))] fn use_provider(&self, b: &NSButton) {
            let prov = match b.tag() { 1 => "codex", 2 => "claude", 3 => "antigravity", _ => "hive" };
            {
                let mut st = STATE.lock().unwrap();
                st.provider = prov.into();
                st.selected_chat = None;
                st.log_rows.clear();
                st.log_key.clear();
                st.sidebar_tab = 0;
            }
            IDE.with(|s| if let Some(u) = s.borrow().as_ref() {
                u.provider_pop.selectItemAtIndex(b.tag());
                u.side_seg.setSelectedSegment(0);
            });
            refresh_chat_async();
            layout_ide();
            render_all();
        }
        #[unsafe(method(loginProvider:))] fn login_provider_action(&self, b: &NSButton) {
            let prov = match b.tag() { 1 => "codex", 2 => "claude", 3 => "antigravity", _ => return };
            launch_provider_login(prov);
        }
        #[unsafe(method(connectAllHarnesses:))] fn connect_all_harnesses(&self, _: Option<&NSObject>) {
            set_status("Wiring Hive MCP & hooks for Codex, Claude Code, and Antigravity…");
            std::thread::spawn(|| {
                let msg = crate::connect::run("all").unwrap_or_else(|e| format!("Connect failed: {e}"));
                set_status(&hive_protocol::short(&msg.replace('\n', " · "), 110));
                refresh_providers_now();
                DispatchQueue::main().exec_async(render_all);
            });
        }
        #[unsafe(method(newThread:))] fn new_thread(&self, _: Option<&NSObject>) { { let mut st = STATE.lock().unwrap(); st.selected_chat = None; st.log_rows.clear(); st.log_key.clear(); } refresh_chat_async(); render_all(); }
        #[unsafe(method(toggleRight:))] fn toggle_right(&self, _: Option<&NSObject>) { { let mut st = STATE.lock().unwrap(); st.show_right = !st.show_right; } layout_ide(); if STATE.lock().unwrap().show_right { refresh_ws_async(); } }
        #[unsafe(method(toggleTerm:))] fn toggle_term(&self, _: Option<&NSObject>) { { let mut st = STATE.lock().unwrap(); st.show_term = !st.show_term; } layout_ide(); }
        #[unsafe(method(syncNow:))] fn sync_now(&self, _: Option<&NSObject>) { refresh_all_async(); }
        #[unsafe(method(switchSidebar:))] fn switch_sidebar(&self, seg: &NSSegmentedControl) { STATE.lock().unwrap().sidebar_tab = seg.selectedSegment().max(0) as usize; refresh_all_async(); render_all(); }
        #[unsafe(method(switchRightTab:))] fn switch_right_tab(&self, seg: &NSSegmentedControl) { STATE.lock().unwrap().right_tab = seg.selectedSegment().max(0) as usize; refresh_ws_async(); render_all(); }
        #[unsafe(method(selectThread:))] fn select_thread(&self, b: &NSButton) {
            let picked = STATE.lock().unwrap().thread_ids.get(b.tag() as usize).copied().flatten();
            {
                let mut st = STATE.lock().unwrap();
                st.selected_chat = picked;
                st.log_key.clear();
                match picked {
                    Some(id) if id < 0 => {
                        if let Some(lt) = st.local_threads.iter().find(|t| t.id == id).cloned() {
                            st.provider = lt.provider;
                            st.log_rows = lt.log;
                        }
                    }
                    _ => {
                        st.provider = "hive".into();
                    }
                }
            }
            refresh_chat_async();
            render_all();
        }
        #[unsafe(method(sendMessage:))] fn send_message(&self, _: Option<&NSObject>) { send_from_composer(); }
        #[unsafe(method(dropTask:))] fn drop_task(&self, _: Option<&NSObject>) { if let Some(tid) = STATE.lock().unwrap().selected_chat { std::thread::spawn(move || { if let Some(c) = crate::tailnet::load() { let _ = hive_protocol::call(&c, "POST", &format!("/api/tasks/{tid}/drop"), None, 15); } refresh_state_now(); DispatchQueue::main().exec_async(render_all); }); } }
        #[unsafe(method(insertFileRef:))] fn insert_file_ref(&self, _: Option<&NSObject>) { if let Some(p) = { let st = STATE.lock().unwrap(); st.selected_file.clone().or_else(|| st.selected_change.clone()) } { IDE.with(|s| if let Some(u) = s.borrow().as_ref() { let cur = u.composer.string().to_string(); u.composer.setString(&ns(&if cur.is_empty() { format!("@{p} ") } else { format!("{cur} @{p} ") })); }); } }
        #[unsafe(method(selectChange:))] fn select_change(&self, b: &NSButton) { let f = STATE.lock().unwrap().change_paths.get(b.tag() as usize).cloned(); STATE.lock().unwrap().selected_change = f; std::thread::spawn(|| { let f = STATE.lock().unwrap().selected_change.clone().unwrap_or_default(); if let Ok(v) = run_ws("diff", json!({"file":f})) { STATE.lock().unwrap().diff_text = s(&v["diff"]).into(); } DispatchQueue::main().exec_async(render_all); }); }
        #[unsafe(method(selectFile:))] fn select_file(&self, b: &NSButton) { let f = STATE.lock().unwrap().file_paths.get(b.tag() as usize).cloned(); STATE.lock().unwrap().selected_file = f; std::thread::spawn(|| { if let Some(f) = STATE.lock().unwrap().selected_file.clone() { if let Ok(v) = run_ws("read", json!({"file":f})) { STATE.lock().unwrap().file_preview = s(&v["content"]).into(); } DispatchQueue::main().exec_async(render_all); } }); }
        #[unsafe(method(gitCommit:))] fn git_commit(&self, _: Option<&NSObject>) { let msg = IDE.with(|s| s.borrow().as_ref().map(|u| u.commit_in.stringValue().to_string()).unwrap_or_default()); if msg.trim().is_empty() { set_status("Enter a commit message first."); return; } IDE.with(|s| if let Some(u) = s.borrow().as_ref() { u.commit_in.setStringValue(&ns("")); }); run_git("commit", json!({"message": msg.trim()})); }
        #[unsafe(method(gitPush:))] fn git_push(&self, _: Option<&NSObject>) { run_git("push", json!({})); }
        #[unsafe(method(gitPull:))] fn git_pull(&self, _: Option<&NSObject>) { run_git("pull", json!({})); }
        #[unsafe(method(gitPr:))] fn git_pr(&self, _: Option<&NSObject>) { run_git("pr", json!({})); }
        #[unsafe(method(gitRevert:))] fn git_revert(&self, _: Option<&NSObject>) { if let Some(f) = STATE.lock().unwrap().selected_change.clone() { run_git("revert", json!({"file": f})); } else { set_status("Select a changed file to revert."); } }
        #[unsafe(method(runTermCmd:))] fn run_term_cmd(&self, _: Option<&NSObject>) { let cmd = IDE.with(|s| s.borrow().as_ref().map(|u| u.term_in.stringValue().to_string()).unwrap_or_default()); if cmd.trim().is_empty() { return; } IDE.with(|s| if let Some(u) = s.borrow().as_ref() { u.term_in.setStringValue(&ns("")); }); run_term(cmd.trim().into()); }
        #[unsafe(method(clearTerm:))] fn clear_term(&self, _: Option<&NSObject>) { STATE.lock().unwrap().term_log.clear(); render_term(); }
        #[unsafe(method(addRuleBtn:))] fn add_rule_btn(&self, _: Option<&NSObject>) {
            let text = IDE.with(|s| s.borrow().as_ref().map(|u| u.side_in.stringValue().to_string()).unwrap_or_default()); if text.trim().is_empty() { return; }
            IDE.with(|s| if let Some(u) = s.borrow().as_ref() { u.side_in.setStringValue(&ns("")); });
            let (tab, proj) = { let st = STATE.lock().unwrap(); (st.sidebar_tab, st.selected_project.clone()) };
            std::thread::spawn(move || { if let Some(c) = crate::tailnet::load() { if tab == 2 { let sc = if proj.is_empty() { String::new() } else { format!("project:{proj}") }; let _ = hive_protocol::call(&c, "POST", "/api/rules", Some(&json!({"text":text.trim(),"scope":sc,"quote":text.trim()})), 15); } else if tab == 3 { let (k, v) = text.split_once(':').unwrap_or(("note", &text)); let _ = hive_protocol::call(&c, "POST", "/api/info", Some(&json!({"key":k.trim(),"value":v.trim()})), 15); } } refresh_all_async(); });
        }
        #[unsafe(method(deleteRule:))] fn delete_rule(&self, b: &NSButton) { if let Some(&rid) = STATE.lock().unwrap().rule_ids.get(b.tag() as usize) { std::thread::spawn(move || { if let Some(c) = crate::tailnet::load() { let _ = hive_protocol::call(&c, "DELETE", &format!("/api/rules/{rid}"), None, 15); } refresh_all_async(); }); } }
        #[unsafe(method(openWeb:))] fn open_web(&self, _: Option<&NSObject>) { let u = crate::tailnet::load().map(|c| c.server).unwrap_or_else(|| crate::local::SERVER.into()); std::thread::spawn(move || crate::open(&u)); }
        #[unsafe(method(windowDidResize:))] fn window_did_resize(&self, _: Option<&NSObject>) { layout_ide(); }
        #[unsafe(method(switchBranch:))] fn switch_branch(&self, _: Option<&NSObject>) {
            let mtm = MainThreadMarker::new().unwrap(); let a = NSAlert::new(mtm); a.setMessageText(&ns("Switch or create git branch")); a.setInformativeText(&ns("Prefix with '+' to create a new branch."));
            let inp = NSTextField::textFieldWithString(&ns(&STATE.lock().unwrap().git_branch), mtm); inp.setFrame(r(0.0, 0.0, 260.0, 24.0));
            a.setAccessoryView(Some(&inp)); a.addButtonWithTitle(&ns("Checkout")); a.addButtonWithTitle(&ns("Cancel"));
            if a.runModal() != NSAlertFirstButtonReturn { return; }
            let raw = inp.stringValue().to_string(); let (create, br) = match raw.trim().strip_prefix('+') { Some(b) => (true, b.trim()), None => (false, raw.trim()) };
            if !br.is_empty() { run_git("checkout", json!({"branch":br,"create":create})); }
        }
    }
);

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
    provider_pop: Retained<NSPopUpButton>,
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
thread_local! { static IDE: RefCell<Option<IdeUi>> = const { RefCell::new(None) }; static POLL: Cell<bool> = const { Cell::new(false) }; }

pub fn open() {
    let Some(mtm) = MainThreadMarker::new() else {
        DispatchQueue::main().exec_async(open);
        return;
    };
    if IDE.with(|s| {
        s.borrow()
            .as_ref()
            .map(|u| {
                u.win.makeKeyAndOrderFront(None);
                #[allow(deprecated)]
                NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
            })
            .is_some()
    }) {
        refresh_all_async();
        return;
    }
    let (w, h) = (1380.0, 860.0);
    let win = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            r(60.0, 40.0, w, h),
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    win.setTitle(&ns("Hive"));
    win.center();
    unsafe {
        win.setReleasedWhenClosed(false);
        if let Some(c) = AnyClass::get(c"NSAppearance") {
            let d: *mut AnyObject = msg_send![c, appearanceNamed: &*ns("NSAppearanceNameDarkAqua")];
            if !d.is_null() {
                let _: () = msg_send![&*win, setAppearance: d];
            }
        }
    }
    let root = win.contentView().expect("root");
    style_layer(&root, Some(&rgb(0.067, 0.067, 0.082)), None);
    let actions: Retained<IdeActions> = unsafe { msg_send![IdeActions::alloc(mtm), init] };
    unsafe {
        let _: () = msg_send![&*win, setDelegate: &*actions];
    }
    let popup = |fr: NSRect, items: &[&str], act: Sel| {
        let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), fr, false);
        for it in items {
            p.addItemWithTitle(&ns(it));
        }
        unsafe {
            p.setTarget(Some(&actions));
            p.setAction(Some(act));
        }
        p
    };
    let seg = |ls: &[&str], act: Sel| {
        let c = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &NSArray::from_retained_slice(&ls.iter().map(|l| ns(l)).collect::<Vec<_>>()),
                NSSegmentSwitchTracking::SelectOne,
                Some(&actions),
                Some(act),
                mtm,
            )
        };
        c.setSelectedSegment(0);
        c
    };
    let top_bar = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, h - 46.0, w, 46.0));
    style_layer(&top_bar, Some(&rgb(0.095, 0.095, 0.112)), None);
    let (
        brand,
        proj_pop,
        add_btn,
        branch_btn,
        mode_pop,
        effort_pop,
        new_btn,
        nodes_lbl,
        right_btn,
        term_btn,
        sync_btn,
    ) = (
        label(
            mtm,
            "Hive",
            16.0,
            true,
            &rgb(0.96, 0.62, 0.05),
            r(14.0, 12.0, 46.0, 22.0),
        ),
        popup(
            r(64.0, 9.0, 170.0, 28.0),
            &["All Projects"],
            sel!(pickProject:),
        ),
        btn(
            mtm,
            "+ Folder",
            r(238.0, 9.0, 82.0, 28.0),
            &actions,
            sel!(addFolder:),
            0,
        ),
        btn(
            mtm,
            "⎇ —",
            r(324.0, 9.0, 154.0, 28.0),
            &actions,
            sel!(switchBranch:),
            0,
        ),
        popup(
            r(484.0, 9.0, 86.0, 28.0),
            &["Build", "Plan"],
            sel!(pickMode:),
        ),
        popup(
            r(574.0, 9.0, 92.0, 28.0),
            &["Default", "Fast", "Deep"],
            sel!(pickEffort:),
        ),
        btn(
            mtm,
            "+ Thread",
            r(672.0, 9.0, 84.0, 28.0),
            &actions,
            sel!(newThread:),
            0,
        ),
        label(
            mtm,
            "Connecting…",
            11.5,
            false,
            &rgb(0.60, 0.60, 0.66),
            r(766.0, 13.0, 320.0, 20.0),
        ),
        btn(
            mtm,
            "Changes",
            r(w - 244.0, 9.0, 82.0, 28.0),
            &actions,
            sel!(toggleRight:),
            0,
        ),
        btn(
            mtm,
            "Terminal",
            r(w - 158.0, 9.0, 82.0, 28.0),
            &actions,
            sel!(toggleTerm:),
            0,
        ),
        btn(
            mtm,
            "↻",
            r(w - 70.0, 9.0, 54.0, 28.0),
            &actions,
            sel!(syncNow:),
            0,
        ),
    );
    for v in [
        &*brand as &NSView,
        &proj_pop,
        &add_btn,
        &branch_btn,
        &mode_pop,
        &effort_pop,
        &new_btn,
        &nodes_lbl,
        &right_btn,
        &term_btn,
        &sync_btn,
    ] {
        top_bar.addSubview(v);
    }
    let sidebar = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, 264.0, h - 46.0));
    style_layer(&sidebar, Some(&rgb(0.082, 0.082, 0.098)), None);
    let (side_seg, side_in, side_add, (side_scroll, side_doc)) = (
        seg(
            &["Threads", "Accounts", "Rules", "Memory"],
            sel!(switchSidebar:),
        ),
        NSTextField::textFieldWithString(&ns(""), mtm),
        btn(
            mtm,
            "+",
            r(0.0, 0.0, 34.0, 26.0),
            &actions,
            sel!(addRuleBtn:),
            0,
        ),
        scroll_list(mtm, r(0.0, 0.0, 264.0, 600.0), &rgb(0.082, 0.082, 0.098)),
    );
    side_in.setPlaceholderString(Some(&ns("New rule or key: value…")));
    for v in [&*side_seg as &NSView, &side_in, &side_add, &side_scroll] {
        sidebar.addSubview(v);
    }
    let center = NSView::initWithFrame(NSView::alloc(mtm), r(264.0, 0.0, 756.0, h - 46.0));
    style_layer(&center, Some(&rgb(0.067, 0.067, 0.082)), None);
    let chat_hdr = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, 756.0, 40.0));
    style_layer(&chat_hdr, Some(&rgb(0.082, 0.082, 0.098)), None);
    let (chat_title, chat_meta, drop_btn, web_btn) = (
        label(
            mtm,
            "Orchestrator",
            14.0,
            true,
            &rgb(0.96, 0.96, 0.98),
            r(14.0, 10.0, 380.0, 20.0),
        ),
        label(
            mtm,
            "",
            11.5,
            false,
            &rgb(0.58, 0.58, 0.65),
            r(400.0, 11.0, 200.0, 18.0),
        ),
        btn(
            mtm,
            "Drop",
            r(610.0, 6.0, 62.0, 28.0),
            &actions,
            sel!(dropTask:),
            0,
        ),
        btn(
            mtm,
            "Web",
            r(678.0, 6.0, 62.0, 28.0),
            &actions,
            sel!(openWeb:),
            0,
        ),
    );
    for v in [&*chat_title as &NSView, &chat_meta, &drop_btn, &web_btn] {
        chat_hdr.addSubview(v);
    }
    let (chat_scroll, chat_tv) = scroll_text(
        mtm,
        r(0.0, 0.0, 756.0, 500.0),
        false,
        false,
        &rgb(0.067, 0.067, 0.082),
    );
    let comp_box = NSView::initWithFrame(NSView::alloc(mtm), r(12.0, 10.0, 732.0, 112.0));
    style_layer(
        &comp_box,
        Some(&rgb(0.10, 0.10, 0.125)),
        Some((&rgb(0.20, 0.20, 0.25), 1.0, 12.0)),
    );
    let ((comp_scroll, composer), provider_pop, at_btn, status_lbl, send_btn) = (
        scroll_text(
            mtm,
            r(6.0, 38.0, 720.0, 68.0),
            true,
            false,
            &rgb(0.10, 0.10, 0.125),
        ),
        popup(
            r(8.0, 6.0, 148.0, 26.0),
            &["Hive", "Codex", "Claude Code", "Antigravity"],
            sel!(pickProvider:),
        ),
        btn(
            mtm,
            "@ File",
            r(162.0, 6.0, 66.0, 26.0),
            &actions,
            sel!(insertFileRef:),
            0,
        ),
        label(
            mtm,
            "Enter sends · Shift+Enter newline · ⌘D diff · ⌘J terminal",
            11.5,
            false,
            &rgb(0.55, 0.55, 0.62),
            r(234.0, 9.0, 390.0, 18.0),
        ),
        btn(
            mtm,
            "Send ↵",
            r(636.0, 6.0, 86.0, 26.0),
            &actions,
            sel!(sendMessage:),
            0,
        ),
    );
    for v in [
        &*comp_scroll as &NSView,
        &provider_pop,
        &at_btn,
        &status_lbl,
        &send_btn,
    ] {
        comp_box.addSubview(v);
    }
    let term_box = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, 756.0, 210.0));
    style_layer(
        &term_box,
        Some(&rgb(0.050, 0.050, 0.062)),
        Some((&rgb(0.18, 0.18, 0.22), 1.0, 0.0)),
    );
    let (term_lbl, term_clear, (term_scroll, term_tv), term_in) = (
        label(
            mtm,
            "TERMINAL",
            11.5,
            true,
            &rgb(0.96, 0.62, 0.05),
            r(10.0, 184.0, 560.0, 18.0),
        ),
        btn(
            mtm,
            "Clear",
            r(680.0, 180.0, 64.0, 24.0),
            &actions,
            sel!(clearTerm:),
            0,
        ),
        scroll_text(
            mtm,
            r(0.0, 34.0, 756.0, 144.0),
            false,
            true,
            &rgb(0.050, 0.050, 0.062),
        ),
        NSTextField::textFieldWithString(&ns(""), mtm),
    );
    term_in.setPlaceholderString(Some(&ns("$ Run shell command in active project folder…")));
    term_in.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0)));
    unsafe {
        term_in.setTarget(Some(&actions));
        term_in.setAction(Some(sel!(runTermCmd:)));
    }
    for v in [&*term_lbl as &NSView, &term_clear, &term_scroll, &term_in] {
        term_box.addSubview(v);
    }
    for v in [&*chat_hdr as &NSView, &chat_scroll, &comp_box, &term_box] {
        center.addSubview(v);
    }
    let right_box = NSView::initWithFrame(NSView::alloc(mtm), r(w - 360.0, 0.0, 360.0, h - 46.0));
    style_layer(&right_box, Some(&rgb(0.082, 0.082, 0.098)), None);
    let (right_seg, git_bar, commit_in, commit_btn, push_btn, pull_btn, pr_btn, revert_btn) = (
        seg(&["Changes", "Files"], sel!(switchRightTab:)),
        NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, 360.0, 68.0)),
        NSTextField::textFieldWithString(&ns(""), mtm),
        btn(
            mtm,
            "Commit",
            r(0.0, 0.0, 72.0, 26.0),
            &actions,
            sel!(gitCommit:),
            0,
        ),
        btn(
            mtm,
            "Push",
            r(0.0, 0.0, 58.0, 26.0),
            &actions,
            sel!(gitPush:),
            0,
        ),
        btn(
            mtm,
            "Pull",
            r(0.0, 0.0, 54.0, 26.0),
            &actions,
            sel!(gitPull:),
            0,
        ),
        btn(
            mtm,
            "Draft PR",
            r(0.0, 0.0, 76.0, 26.0),
            &actions,
            sel!(gitPr:),
            0,
        ),
        btn(
            mtm,
            "Revert",
            r(0.0, 0.0, 66.0, 26.0),
            &actions,
            sel!(gitRevert:),
            0,
        ),
    );
    commit_in.setPlaceholderString(Some(&ns("Commit message…")));
    for v in [
        &*commit_in as &NSView,
        &commit_btn,
        &push_btn,
        &pull_btn,
        &pr_btn,
        &revert_btn,
    ] {
        git_bar.addSubview(v);
    }
    let ((right_list_scroll, right_list_doc), (diff_scroll, diff_tv)) = (
        scroll_list(mtm, r(0.0, 0.0, 360.0, 180.0), &rgb(0.075, 0.075, 0.090)),
        scroll_text(
            mtm,
            r(0.0, 0.0, 360.0, 400.0),
            false,
            true,
            &rgb(0.060, 0.060, 0.074),
        ),
    );
    for v in [
        &*right_seg as &NSView,
        &git_bar,
        &right_list_scroll,
        &diff_scroll,
    ] {
        right_box.addSubview(v);
    }
    for v in [&*top_bar as &NSView, &sidebar, &center, &right_box] {
        root.addSubview(v);
    }
    win.makeKeyAndOrderFront(None);
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    IDE.with(|s| {
        *s.borrow_mut() = Some(IdeUi {
            win,
            actions,
            top_bar,
            proj_pop,
            branch_btn,
            nodes_lbl,
            right_btn,
            term_btn,
            sync_btn,
            sidebar,
            side_seg,
            side_in,
            side_add,
            side_scroll,
            side_doc,
            center,
            chat_hdr,
            chat_title,
            chat_meta,
            drop_btn,
            web_btn,
            chat_scroll,
            chat_tv,
            comp_box,
            comp_scroll,
            composer,
            provider_pop,
            at_btn,
            status_lbl,
            send_btn,
            term_box,
            term_lbl,
            term_clear,
            term_scroll,
            term_tv,
            term_in,
            right_box,
            right_seg,
            git_bar,
            commit_in,
            commit_btn,
            push_btn,
            pull_btn,
            pr_btn,
            revert_btn,
            right_list_scroll,
            right_list_doc,
            diff_scroll,
            diff_tv,
        })
    });
    layout_ide();
    if !POLL.replace(true) {
        std::thread::spawn(|| {
            refresh_providers_now();
            DispatchQueue::main().exec_async(render_all);
        });
        std::thread::spawn(|| loop {
            refresh_state_now();
            refresh_chat_now();
            DispatchQueue::main().exec_async(|| {
                layout_ide();
                render_all();
            });
            std::thread::sleep(Duration::from_millis(2500));
        });
        refresh_ws_async();
    }
    refresh_all_async();
}

pub fn handle_key(e: &NSEvent) -> bool {
    if e.r#type() != NSEventType::KeyDown
        || !IDE.with(|s| {
            s.borrow()
                .as_ref()
                .is_some_and(|u| u.win.isVisible() && u.win.isKeyWindow())
        })
    {
        return false;
    }
    let (cmd, shift) = (
        e.modifierFlags().contains(NSEventModifierFlags::Command),
        e.modifierFlags().contains(NSEventModifierFlags::Shift),
    );
    if cmd {
        match e.keyCode() {
            2 => {
                {
                    let mut st = STATE.lock().unwrap();
                    st.show_right = !st.show_right;
                }
                layout_ide();
                return true;
            }
            38 => {
                {
                    let mut st = STATE.lock().unwrap();
                    st.show_term = !st.show_term;
                }
                layout_ide();
                return true;
            }
            15 => {
                refresh_all_async();
                return true;
            }
            45 => {
                {
                    let mut st = STATE.lock().unwrap();
                    st.selected_chat = None;
                    st.log_key.clear();
                }
                refresh_chat_async();
                render_all();
                return true;
            }
            _ => {}
        }
    }
    if (e.keyCode() == 36 || e.keyCode() == 76)
        && !shift
        && !cmd
        && IDE.with(|s| {
            s.borrow().as_ref().is_some_and(|u| {
                u.win.firstResponder().is_some_and(|fr| {
                    std::ptr::eq(
                        Retained::as_ptr(&fr).cast::<AnyObject>(),
                        Retained::as_ptr(&u.composer).cast::<AnyObject>(),
                    )
                })
            })
        })
    {
        send_from_composer();
        return true;
    }
    false
}

fn layout_ide() {
    let (show_right, show_term, side_tab, right_tab) = {
        let st = STATE.lock().unwrap();
        (st.show_right, st.show_term, st.sidebar_tab, st.right_tab)
    };
    IDE.with(|s| {
        let b = s.borrow();
        let Some(u) = b.as_ref() else {
            return;
        };
        let Some(root) = u.win.contentView() else {
            return;
        };
        let (w, h) = (
            root.bounds().size.width.max(760.0),
            root.bounds().size.height.max(520.0),
        );
        let (top_h, side_w, right_w) = (46.0, 264.0, if show_right { 360.0 } else { 0.0 });
        let (body_h, center_w) = (h - top_h, (w - side_w - right_w).max(320.0));
        u.top_bar.setFrame(r(0.0, body_h, w, top_h));
        u.nodes_lbl
            .setFrame(r(766.0, 13.0, (w - 1020.0).max(80.0), 20.0));
        u.right_btn.setFrame(r(w - 244.0, 9.0, 82.0, 28.0));
        u.term_btn.setFrame(r(w - 158.0, 9.0, 82.0, 28.0));
        u.sync_btn.setFrame(r(w - 70.0, 9.0, 54.0, 28.0));
        u.sidebar.setFrame(r(0.0, 0.0, side_w, body_h));
        u.side_seg
            .setFrame(r(8.0, body_h - 34.0, side_w - 16.0, 26.0));
        let show_in = side_tab == 2 || side_tab == 3;
        u.side_in.setHidden(!show_in);
        u.side_add.setHidden(!show_in);
        if show_in {
            u.side_in
                .setFrame(r(8.0, body_h - 68.0, side_w - 54.0, 26.0));
            u.side_add
                .setFrame(r(side_w - 42.0, body_h - 68.0, 34.0, 26.0));
        }
        u.side_scroll.setFrame(r(
            0.0,
            0.0,
            side_w,
            (body_h - if show_in { 76.0 } else { 42.0 }).max(60.0),
        ));
        u.center.setFrame(r(side_w, 0.0, center_w, body_h));
        let term_h = if show_term { 210.0 } else { 0.0 };
        u.term_box.setHidden(!show_term);
        if show_term {
            u.term_box.setFrame(r(0.0, 0.0, center_w, term_h));
            u.term_lbl
                .setFrame(r(10.0, term_h - 26.0, (center_w - 90.0).max(100.0), 18.0));
            u.term_clear
                .setFrame(r(center_w - 74.0, term_h - 30.0, 64.0, 24.0));
            u.term_scroll
                .setFrame(r(0.0, 34.0, center_w, term_h - 66.0));
            u.term_in.setFrame(r(8.0, 5.0, center_w - 16.0, 24.0));
        }
        let (comp_h, cw, hdr_h) = (112.0, center_w - 24.0, 40.0);
        u.comp_box.setFrame(r(12.0, term_h + 10.0, cw, comp_h));
        u.comp_scroll.setFrame(r(6.0, 38.0, cw - 12.0, 68.0));
        u.provider_pop.setFrame(r(8.0, 6.0, 152.0, 26.0));
        u.at_btn.setFrame(r(166.0, 6.0, 66.0, 26.0));
        u.status_lbl
            .setFrame(r(238.0, 9.0, (cw - 338.0).max(60.0), 18.0));
        u.send_btn.setFrame(r(cw - 94.0, 6.0, 86.0, 26.0));
        u.chat_hdr.setFrame(r(0.0, body_h - hdr_h, center_w, hdr_h));
        u.chat_title
            .setFrame(r(14.0, 10.0, (center_w - 310.0).max(120.0), 20.0));
        u.chat_meta
            .setFrame(r((center_w - 290.0).max(140.0), 11.0, 150.0, 18.0));
        u.drop_btn.setFrame(r(center_w - 134.0, 6.0, 62.0, 28.0));
        u.web_btn.setFrame(r(center_w - 68.0, 6.0, 58.0, 28.0));
        let cy = term_h + comp_h + 20.0;
        u.chat_scroll
            .setFrame(r(0.0, cy, center_w, (body_h - hdr_h - cy).max(80.0)));
        u.right_box.setHidden(!show_right);
        if show_right {
            u.right_box
                .setFrame(r(side_w + center_w, 0.0, right_w, body_h));
            u.right_seg
                .setFrame(r(8.0, body_h - 34.0, right_w - 16.0, 26.0));
            let is_git = right_tab == 0;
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
            } else {
                42.0
            };
            let lh = ((body_h - top_used) * 0.36).clamp(110.0, 220.0);
            u.right_list_scroll
                .setFrame(r(0.0, body_h - top_used - lh, right_w, lh));
            u.diff_scroll.setFrame(r(
                0.0,
                0.0,
                right_w,
                (body_h - top_used - lh - 2.0).max(80.0),
            ));
        }
    });
}

fn clear_subs(v: &NSView) {
    let subs = v.subviews();
    for i in (0..subs.count()).rev() {
        subs.objectAtIndex(i).removeFromSuperview();
    }
}

fn render_all() {
    let Some(mtm) = MainThreadMarker::new() else {
        DispatchQueue::main().exec_async(render_all);
        return;
    };
    let snap = STATE.lock().unwrap().clone();
    IDE.with(|slot| {
        let b = slot.borrow();
        let Some(u) = b.as_ref() else {
            return;
        };
        let titles: Vec<String> = std::iter::once("All Projects".into())
            .chain(snap.projects.iter().map(|p| {
                if s(&p["title"]).is_empty() {
                    s(&p["slug"]).into()
                } else {
                    s(&p["title"]).into()
                }
            }))
            .collect();
        if u.proj_pop.numberOfItems() as usize != titles.len() {
            u.proj_pop.removeAllItems();
            for t in &titles {
                u.proj_pop.addItemWithTitle(&ns(t));
            }
        }
        let idx = if snap.selected_project.is_empty() {
            0
        } else {
            snap.projects
                .iter()
                .position(|p| s(&p["slug"]) == snap.selected_project)
                .map(|i| i + 1)
                .unwrap_or(0)
        };
        if (idx as isize) < u.proj_pop.numberOfItems() {
            u.proj_pop.selectItemAtIndex(idx as isize);
        }
        u.branch_btn.setTitle(&ns(&if snap.git_branch.is_empty() {
            "⎇ —".into()
        } else {
            format!("⎇ {} ({})", snap.git_branch, snap.git_changes.len())
        }));
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let online: Vec<String> = snap
            .nodes
            .iter()
            .filter(|n| now_ms - n["seen"].as_i64().unwrap_or(0) < 90_000)
            .map(|n| format!("● {}", s(&n["name"])))
            .collect();
        u.nodes_lbl.setStringValue(&ns(&if online.is_empty() {
            "● Server".into()
        } else {
            format!("● Server  {}", online.join("  "))
        }));
        if let Some(tid) = snap.selected_chat {
            if tid < 0 {
                let lt = snap.local_threads.iter().find(|t| t.id == tid);
                let pname = lt.map(|t| provider_label(&t.provider)).unwrap_or("Local");
                let status = if lt.is_some_and(|t| t.running) {
                    "running…"
                } else {
                    "ready"
                };
                u.chat_title.setStringValue(&ns(&lt
                    .map(|t| format!("{pname} · {} [{status}]", t.title))
                    .unwrap_or_else(|| format!("{pname} Thread"))));
                u.drop_btn.setHidden(true);
                u.chat_meta
                    .setStringValue(&ns(lt.map(|t| t.cwd.as_str()).unwrap_or("")));
            } else {
                let t = snap.tasks.iter().find(|t| t["id"].as_i64() == Some(tid));
                u.chat_title.setStringValue(&ns(&t
                    .map(|t| format!("#{tid} · {} [{}]", s(&t["title"]), s(&t["status"])))
                    .unwrap_or_else(|| format!("Task #{tid}"))));
                u.drop_btn
                    .setHidden(t.is_some_and(|t| matches!(s(&t["status"]), "done" | "dropped")));
                u.chat_meta
                    .setStringValue(&ns(t.map(|t| s(&t["project"])).unwrap_or("")));
            }
        } else if snap.provider != "hive" {
            let pname = provider_label(&snap.provider);
            let pinfo = snap.providers.iter().find(|p| p.id == snap.provider);
            let badge = match pinfo {
                Some(p) if p.signed_in => format!("● Signed in ({})", p.detail),
                Some(p) => format!("○ {}", p.detail),
                None => "Checking…".into(),
            };
            u.chat_title
                .setStringValue(&ns(&format!("{pname} · New local thread")));
            u.drop_btn.setHidden(true);
            u.chat_meta.setStringValue(&ns(&badge));
        } else {
            u.chat_title.setStringValue(&ns("Orchestrator · pinned"));
            u.drop_btn.setHidden(true);
            let tot = snap.planner_usage["total"].as_i64().unwrap_or(0);
            u.chat_meta.setStringValue(&ns(&if tot > 0 {
                format!("{}k tokens", tot / 1000)
            } else {
                String::new()
            }));
        }
        let pidx = match snap.provider.as_str() {
            "codex" => 1,
            "claude" => 2,
            "antigravity" => 3,
            _ => 0,
        };
        if u.provider_pop.indexOfSelectedItem() != pidx {
            u.provider_pop.selectItemAtIndex(pidx);
        }
        if !snap.status_note.is_empty() {
            u.status_lbl.setStringValue(&ns(&snap.status_note));
        } else if !snap.providers.is_empty() {
            let summary: Vec<String> = snap
                .providers
                .iter()
                .map(|p| format!("{} {}", p.label, if p.signed_in { "✓" } else { "○" }))
                .collect();
            u.status_lbl.setStringValue(&ns(&summary.join("  ·  ")));
        }
        let (mut items, mut thread_ids, mut rule_ids) = (
            Vec::<(String, Option<isize>, Sel, bool, bool)>::new(),
            Vec::new(),
            Vec::new(),
        );
        if snap.sidebar_tab == 0 {
            thread_ids.push(None);
            items.push((
                "★ Orchestrator".into(),
                Some(0),
                sel!(selectThread:),
                snap.selected_chat.is_none() && snap.provider == "hive",
                false,
            ));
            if !snap.local_threads.is_empty() {
                items.push(("LOCAL THREADS".into(), None, sel!(syncNow:), false, true));
                for lt in &snap.local_threads {
                    let tag = thread_ids.len() as isize;
                    thread_ids.push(Some(lt.id));
                    let dot = if lt.running { "🟡" } else { "🟢" };
                    items.push((
                        format!(
                            "{dot} [{}] {}",
                            provider_short(&lt.provider),
                            hive_protocol::short(&lt.title, 22)
                        ),
                        Some(tag),
                        sel!(selectThread:),
                        snap.selected_chat == Some(lt.id),
                        false,
                    ));
                }
            }
            for t in snap
                .tasks
                .iter()
                .filter(|t| {
                    snap.selected_project.is_empty() || s(&t["project"]) == snap.selected_project
                })
                .take(45)
            {
                let (id, dot, p) = (
                    t["id"].as_i64().unwrap_or(0),
                    match s(&t["status"]) {
                        "needs" => "🔴",
                        "working" | "open" => "🟡",
                        "done" => "○",
                        _ => "·",
                    },
                    s(&t["project"]),
                );
                let tag = thread_ids.len() as isize;
                thread_ids.push(Some(id));
                items.push((
                    format!(
                        "{dot} {}{}",
                        if p.is_empty() {
                            String::new()
                        } else {
                            format!("[{p}] ")
                        },
                        hive_protocol::short(s(&t["title"]), 28)
                    ),
                    Some(tag),
                    sel!(selectThread:),
                    snap.selected_chat == Some(id),
                    false,
                ));
            }
        } else if snap.sidebar_tab == 1 {
            items.push(("PROVIDERS".into(), None, sel!(syncNow:), false, true));
            items.push((
                "🟢 Hive Orchestrator · Use".into(),
                Some(0),
                sel!(useProvider:),
                snap.provider == "hive",
                false,
            ));
            for (tag, id, name) in [
                (1isize, "codex", "Codex"),
                (2, "claude", "Claude Code"),
                (3, "antigravity", "Antigravity"),
            ] {
                let p = snap.providers.iter().find(|x| x.id == id);
                let (dot, detail) = match p {
                    Some(x) if x.signed_in => ("🟢", x.detail.as_str()),
                    Some(x) => ("🔴", x.detail.as_str()),
                    None => ("⚪", "checking…"),
                };
                items.push((
                    format!("{dot} {name} — {}", hive_protocol::short(detail, 22)),
                    Some(tag),
                    sel!(useProvider:),
                    snap.provider == id,
                    false,
                ));
                let act_lbl = if p.is_some_and(|x| x.signed_in) {
                    format!("   ↻ Re-sign in to {name}")
                } else {
                    format!("   → Sign in to {name}")
                };
                items.push((act_lbl, Some(tag), sel!(loginProvider:), false, false));
            }
            items.push(("SHARED HARNESS".into(), None, sel!(syncNow:), false, true));
            items.push((
                "⚡ Wire MCP + Hooks (All)".into(),
                Some(0),
                sel!(connectAllHarnesses:),
                false,
                false,
            ));
        } else if snap.sidebar_tab == 2 {
            for r_it in &snap.rules {
                let (rid, sc, idx) = (
                    r_it["id"].as_i64().unwrap_or(0),
                    match s(&r_it["scope"]) {
                        "" => "global",
                        x => x,
                    },
                    rule_ids.len() as isize,
                );
                rule_ids.push(rid);
                items.push((
                    format!(
                        "R{rid} ({sc}): {}  [×]",
                        hive_protocol::short(s(&r_it["text"]), 30)
                    ),
                    Some(idx),
                    sel!(deleteRule:),
                    false,
                    false,
                ));
            }
        } else {
            for sec in ["profile", "contacts", "playbooks"] {
                if let Some(arr) = snap.memory[sec].as_array() {
                    items.push((sec.to_uppercase(), None, sel!(syncNow:), false, true));
                    for row in arr.iter().take(20) {
                        items.push((
                            format!(
                                "{}: {}",
                                s(&row["key"]),
                                hive_protocol::short(s(&row["value"]), 30)
                            ),
                            None,
                            sel!(syncNow:),
                            false,
                            false,
                        ));
                    }
                }
            }
        }
        let side_sig: String = items
            .iter()
            .map(|(t, _, _, sel, _)| format!("{t}|{sel}\n"))
            .collect();
        if side_sig != snap.side_sig {
            clear_subs(&u.side_doc);
            {
                let mut st = STATE.lock().unwrap();
                st.thread_ids = thread_ids;
                st.rule_ids = rule_ids;
                st.side_sig = side_sig;
            }
            let th = (items.len() as f64 * 30.0 + 12.0).max(u.side_scroll.bounds().size.height);
            u.side_doc.setFrame(r(0.0, 0.0, 248.0, th));
            for (i, (title, tag, action, selected, hdr)) in items.iter().enumerate() {
                let y = th - (i as f64 + 1.0) * 30.0 - 4.0;
                if *hdr || tag.is_none() {
                    u.side_doc.addSubview(&label(
                        mtm,
                        title,
                        if *hdr { 11.0 } else { 12.0 },
                        *hdr,
                        &rgb(0.62, 0.62, 0.70),
                        r(10.0, y + 4.0, 232.0, 22.0),
                    ));
                } else {
                    let b = btn(
                        mtm,
                        title,
                        r(6.0, y + 1.0, 238.0, 27.0),
                        &u.actions,
                        *action,
                        tag.unwrap(),
                    );
                    b.setAlignment(NSTextAlignment::Left);
                    b.setBordered(false);
                    if *selected {
                        style_layer(
                            &b,
                            Some(&rgb(0.18, 0.16, 0.12)),
                            Some((&rgb(0.96, 0.62, 0.05), 1.0, 6.0)),
                        );
                    }
                    u.side_doc.addSubview(&b);
                }
            }
        }
        let ta = transcript_attr(&snap.log_rows);
        if let Some(st) = unsafe { u.chat_tv.textStorage() } {
            if st.length() != ta.length() || snap.log_key.is_empty() {
                let (clip, dh) = (
                    u.chat_scroll.contentView().bounds(),
                    u.chat_tv.bounds().size.height,
                );
                let near = dh <= clip.size.height + 40.0
                    || (clip.origin.y + clip.size.height) >= dh - 60.0;
                st.setAttributedString(&ta);
                if near || snap.log_key.is_empty() {
                    u.chat_tv.scrollRangeToVisible(NSRange::new(ta.length(), 0));
                }
            }
        }
        let (rows, act, sel_p): (Vec<(String, String)>, Sel, Option<&String>) =
            if snap.right_tab == 0 {
                (
                    snap.git_changes
                        .iter()
                        .map(|(c, p)| (format!("{c:>2}  {p}"), p.clone()))
                        .collect(),
                    sel!(selectChange:),
                    snap.selected_change.as_ref(),
                )
            } else {
                (
                    snap.files
                        .iter()
                        .take(120)
                        .map(|p| (format!("📄 {p}"), p.clone()))
                        .collect(),
                    sel!(selectFile:),
                    snap.selected_file.as_ref(),
                )
            };
        let rsig = format!(
            "{}|{:?}|{}",
            snap.right_tab,
            sel_p,
            rows.iter()
                .map(|x| x.0.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
        if rsig != snap.right_sig {
            clear_subs(&u.right_list_doc);
            {
                let mut st = STATE.lock().unwrap();
                if snap.right_tab == 0 {
                    st.change_paths = rows.iter().map(|x| x.1.clone()).collect();
                } else {
                    st.file_paths = rows.iter().map(|x| x.1.clone()).collect();
                }
                st.right_sig = rsig;
            }
            let rt =
                (rows.len() as f64 * 26.0 + 10.0).max(u.right_list_scroll.bounds().size.height);
            u.right_list_doc.setFrame(r(0.0, 0.0, 344.0, rt));
            for (i, (lbl, p)) in rows.iter().enumerate() {
                let b = btn(
                    mtm,
                    lbl,
                    r(6.0, rt - (i as f64 + 1.0) * 26.0 - 4.0, 334.0, 24.0),
                    &u.actions,
                    act,
                    i as isize,
                );
                b.setAlignment(NSTextAlignment::Left);
                b.setBordered(false);
                if sel_p.is_some_and(|sp| sp == p) {
                    style_layer(&b, Some(&rgb(0.16, 0.16, 0.22)), None);
                }
                u.right_list_doc.addSubview(&b);
            }
        }
        let dsig = format!(
            "{}|{}|{}",
            snap.right_tab,
            snap.diff_text.len(),
            snap.file_preview.len()
        );
        if dsig != snap.diff_sig {
            STATE.lock().unwrap().diff_sig = dsig;
            if let Some(st) = unsafe { u.diff_tv.textStorage() } {
                let c = if snap.right_tab == 0 {
                    diff_attr(&snap.diff_text)
                } else {
                    attr(
                        if snap.file_preview.is_empty() {
                            "Click a file above to inspect it."
                        } else {
                            &snap.file_preview
                        },
                        &NSFont::monospacedSystemFontOfSize_weight(11.5, 0.0),
                        &rgb(0.88, 0.88, 0.92),
                        None,
                    )
                };
                st.setAttributedString(&c);
            }
        }
        u.term_lbl
            .setStringValue(&ns(&format!("TERMINAL · {}", active_cwd(&snap))));
        render_term_inner(u, &snap.term_log);
    });
}

fn render_term() {
    let t = STATE.lock().unwrap().term_log.clone();
    IDE.with(|s| {
        if let Some(u) = s.borrow().as_ref() {
            render_term_inner(u, &t);
        }
    });
}
fn render_term_inner(u: &IdeUi, txt: &str) {
    if let Some(st) = unsafe { u.term_tv.textStorage() } {
        let a = attr(
            txt,
            &NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0),
            &rgb(0.86, 0.92, 0.86),
            None,
        );
        if st.length() != a.length() {
            st.setAttributedString(&a);
            u.term_tv.scrollRangeToVisible(NSRange::new(a.length(), 0));
        }
    }
}
fn set_status(msg: &str) {
    STATE.lock().unwrap().status_note = msg.into();
    DispatchQueue::main().exec_async(render_all);
}
fn active_cwd(st: &State) -> String {
    if let Some(p) = st
        .projects
        .iter()
        .find(|p| s(&p["slug"]) == st.selected_project)
        .map(|p| s(&p["path"]))
        .filter(|p| !p.is_empty())
    {
        return p.into();
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    if Path::new(&format!("{home}/hive")).is_dir() {
        format!("{home}/hive")
    } else {
        home
    }
}

fn run_ws(action: &str, mut body: Value) -> Result<Value, String> {
    let (proj, cwd, node) = {
        let st = STATE.lock().unwrap();
        (
            st.selected_project.clone(),
            active_cwd(&st),
            st.projects
                .iter()
                .find(|p| s(&p["slug"]) == st.selected_project)
                .map(|p| s(&p["node"]).to_string())
                .unwrap_or_default(),
        )
    };
    if (node.is_empty() || node == hive_protocol::stable_id(crate::os::KIND) || node == "mac")
        && Path::new(&cwd).is_dir()
    {
        let sh = |cmd: &str| -> Result<String, String> {
            let o = Command::new("/bin/sh")
                .args(["-lc", cmd])
                .current_dir(&cwd)
                .output()
                .map_err(|e| e.to_string())?;
            let t = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            if o.status.success() {
                Ok(t)
            } else {
                Err(t)
            }
        };
        let q = |x: &str| format!("'{}'", x.replace('\'', "'\\''"));
        match action {
            "status" => {
                let (mut br, mut ch) = (String::new(), Vec::new());
                for l in sh("git status --porcelain=v1 -b 2>&1 || true")?.lines() {
                    if let Some(b) = l.strip_prefix("## ") {
                        br = b.split("...").next().unwrap_or(b).trim().into();
                    } else if l.len() >= 4 {
                        ch.push(json!({"code":l[..2].trim(),"path":l[3..].trim()}));
                    }
                }
                return Ok(json!({"branch":br,"changes":ch}));
            }
            "diff" => {
                let f = s(&body["file"]);
                return Ok(
                    json!({"diff": sh(&if f.is_empty() { "git diff --no-color | head -c 120000".into() } else { format!("d=$(git diff --no-color HEAD -- {0} 2>/dev/null); [ -n \"$d\" ] && printf '%s' \"$d\" || sed -n '1,300p' {0} 2>/dev/null | sed 's/^/+ /'", q(f)) }).unwrap_or_default()}),
                );
            }
            "files" => {
                return Ok(
                    json!({"files": sh("(git ls-files --cached --others --exclude-standard 2>/dev/null || find . -maxdepth 3 -not -path '*/.*' -not -path './target/*' | sed 's|^./||') | head -n 400")?.lines().filter(|l| !l.is_empty()).collect::<Vec<_>>()}),
                )
            }
            "read" => {
                return Ok(
                    json!({"content": std::fs::read_to_string(Path::new(&cwd).join(s(&body["file"]))).map_err(|e| e.to_string())?.chars().take(60_000).collect::<String>()}),
                )
            }
            "exec" => {
                return Ok(match sh(s(&body["command"])) {
                    Ok(o) => json!({"ok":true,"output":o}),
                    Err(o) => json!({"ok":false,"output":o}),
                })
            }
            "git" => {
                let cmd = match s(&body["op"]) {
                    "commit" => format!("git add -A && git commit -m {}", q(s(&body["message"]))),
                    "push" => "git push".into(),
                    "pull" => "git pull --rebase".into(),
                    "pr" => "gh pr create --draft --fill".into(),
                    "revert" => format!(
                        "git checkout -- {0} 2>/dev/null || rm -f {0}",
                        q(s(&body["file"]))
                    ),
                    "checkout" => format!(
                        "git checkout {}{}",
                        if body["create"] == true { "-b " } else { "" },
                        q(s(&body["branch"]))
                    ),
                    op => return Err(format!("Unknown git op {op}")),
                };
                return Ok(json!({"ok":true,"output":sh(&cmd)?}));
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
    if code == 200 {
        Ok(v)
    } else {
        Err(v["error"].as_str().unwrap_or("workspace error").into())
    }
}

fn provider_label(id: &str) -> &'static str {
    match id {
        "codex" => "Codex",
        "claude" => "Claude Code",
        "antigravity" => "Antigravity",
        _ => "Hive",
    }
}

fn provider_short(id: &str) -> &'static str {
    match id {
        "codex" => "Codex",
        "claude" => "Claude",
        "antigravity" => "AGY",
        _ => "Hive",
    }
}

fn login_shell_path() -> String {
    let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    if let Ok(o) = Command::new(&sh).args(["-lc", "echo \"$PATH\""]).output() {
        let p = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if !p.is_empty() {
            return p;
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin")
}

fn find_cli(name: &str, path_env: &str) -> Option<String> {
    for dir in path_env.split(':').filter(|d| !d.is_empty()) {
        let cand = Path::new(dir).join(name);
        if cand.is_file() {
            return Some(cand.to_string_lossy().into_owned());
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    for p in [
        format!("{home}/.local/bin/{name}"),
        format!("/opt/homebrew/bin/{name}"),
        format!("/usr/local/bin/{name}"),
        format!("{home}/.claude/local/{name}"),
    ] {
        if Path::new(&p).is_file() {
            return Some(p);
        }
    }
    None
}

fn refresh_providers_now() {
    let path_env = login_shell_path();
    let home = std::env::var("HOME").unwrap_or_default();

    let codex_bin = find_cli("codex", &path_env);
    let codex_home = std::env::var("CODEX_HOME").unwrap_or_else(|_| format!("{home}/.codex"));
    let codex_in = codex_bin.is_some() && Path::new(&codex_home).join("auth.json").is_file();
    let codex_detail = if codex_in {
        "Signed in".into()
    } else if codex_bin.is_some() {
        "Click to sign in".into()
    } else {
        "Not installed".into()
    };

    let claude_bin = find_cli("claude", &path_env);
    let (claude_in, claude_detail) = if let Some(ref bin) = claude_bin {
        let out = Command::new(bin)
            .args(["auth", "status", "--json"])
            .env("PATH", &path_env)
            .output()
            .ok();
        let parsed = out
            .as_ref()
            .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok());
        if parsed.as_ref().is_some_and(|v| v["loggedIn"] == true) {
            let plan = parsed
                .as_ref()
                .and_then(|v| v["subscriptionType"].as_str())
                .unwrap_or("signed in");
            (true, format!("Signed in ({plan})"))
        } else {
            (false, "Click to sign in".into())
        }
    } else {
        (false, "Not installed".into())
    };

    let agy_bin = find_cli("agy", &path_env);
    let (agy_in, agy_detail) = if let Some(ref bin) = agy_bin {
        let ver = Command::new(bin)
            .arg("--version")
            .env("PATH", &path_env)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let has_state = Path::new(&home)
            .join(".gemini/antigravity/antigravity_state.pbtxt")
            .exists()
            || Path::new(&home)
                .join(".gemini/antigravity/conversations")
                .is_dir();
        if has_state {
            (
                true,
                if ver.is_empty() {
                    "Signed in".into()
                } else {
                    format!("Signed in ({ver})")
                },
            )
        } else {
            (false, "Click to sign in".into())
        }
    } else {
        (false, "Not installed".into())
    };

    STATE.lock().unwrap().providers = vec![
        ProviderStatus {
            id: "codex",
            label: "Codex",
            signed_in: codex_in,
            detail: codex_detail,
        },
        ProviderStatus {
            id: "claude",
            label: "Claude Code",
            signed_in: claude_in,
            detail: claude_detail,
        },
        ProviderStatus {
            id: "antigravity",
            label: "Antigravity",
            signed_in: agy_in,
            detail: agy_detail,
        },
    ];
}

fn launch_provider_login(prov: &str) {
    let cmd = match prov {
        "codex" => "codex login",
        "claude" => "claude auth login",
        "antigravity" => "agy",
        _ => return,
    };
    set_status(&format!(
        "Opening Terminal to sign in to {}…",
        provider_label(prov)
    ));
    let script = format!("tell application \"Terminal\"\nactivate\ndo script \"{cmd}\"\nend tell");
    std::thread::spawn(move || {
        let _ = Command::new("osascript").args(["-e", &script]).status();
        for _ in 0..12 {
            std::thread::sleep(Duration::from_secs(3));
            refresh_providers_now();
            DispatchQueue::main().exec_async(render_all);
        }
    });
}

fn push_local_log(tid: i64, who: &str, text: String) {
    let mut st = STATE.lock().unwrap();
    let updated = if let Some(lt) = st.local_threads.iter_mut().find(|t| t.id == tid) {
        lt.log.push(json!({"who": who, "text": text}));
        Some(lt.log.clone())
    } else {
        None
    };
    if let Some(rows) = updated {
        if st.selected_chat == Some(tid) {
            st.log_rows = rows;
        }
    }
}

fn append_local_agent_delta(tid: i64, delta: &str) {
    let mut st = STATE.lock().unwrap();
    let updated = if let Some(lt) = st.local_threads.iter_mut().find(|t| t.id == tid) {
        if let Some(last) = lt.log.last_mut().filter(|r| r["who"] == "agent") {
            let cur = s(&last["text"]).to_string();
            last["text"] = json!(format!("{cur}{delta}"));
        } else {
            lt.log.push(json!({"who": "agent", "text": delta}));
        }
        Some(lt.log.clone())
    } else {
        None
    };
    if let Some(rows) = updated {
        if st.selected_chat == Some(tid) {
            st.log_rows = rows;
        }
    }
}

fn run_local_provider_turn(
    tid: i64,
    prov: String,
    cwd: String,
    mode: String,
    effort: String,
    prompt: String,
) {
    let path_env = login_shell_path();
    let bin_name = match prov.as_str() {
        "codex" => "codex",
        "claude" => "claude",
        "antigravity" => "agy",
        _ => return,
    };
    let Some(bin) = find_cli(bin_name, &path_env) else {
        push_local_log(
            tid,
            "needs you",
            format!(
                "{} CLI (`{bin_name}`) not found in PATH.",
                provider_label(&prov)
            ),
        );
        if let Some(lt) = STATE
            .lock()
            .unwrap()
            .local_threads
            .iter_mut()
            .find(|t| t.id == tid)
        {
            lt.running = false;
        }
        set_status(&format!("{bin_name} not installed"));
        return;
    };
    let session_id = STATE
        .lock()
        .unwrap()
        .local_threads
        .iter()
        .find(|t| t.id == tid)
        .and_then(|t| t.session_id.clone());

    let mut cmd = Command::new(&bin);
    cmd.env("PATH", &path_env)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    match prov.as_str() {
        "codex" => {
            if let Some(sid) = session_id {
                cmd.args(["exec", "resume", &sid, "--json", &prompt]);
            } else {
                cmd.args(["exec", "--json", "--skip-git-repo-check", "--cd", &cwd]);
                if mode == "plan" {
                    cmd.args(["-s", "read-only"]);
                } else {
                    cmd.arg("--dangerously-bypass-approvals-and-sandbox");
                }
                cmd.arg(&prompt);
            }
        }
        "claude" => {
            cmd.args(["-p", &prompt, "--output-format", "stream-json", "--verbose"]);
            if mode == "plan" {
                cmd.args(["--permission-mode", "plan"]);
            } else {
                cmd.args([
                    "--permission-mode",
                    "bypassPermissions",
                    "--dangerously-skip-permissions",
                ]);
            }
            if let Some(sid) = session_id {
                cmd.args(["--resume", &sid]);
            }
        }
        "antigravity" => {
            cmd.args(["--output-format", "stream-json"]);
            if mode == "plan" {
                cmd.args(["--mode", "plan"]);
            } else {
                cmd.args(["--mode", "auto", "--dangerously-skip-permissions"]);
            }
            match effort.as_str() {
                "fast" => {
                    cmd.args(["--effort", "low"]);
                }
                "deep" => {
                    cmd.args(["--effort", "high"]);
                }
                _ => {}
            }
            if let Some(sid) = session_id {
                cmd.args(["--conversation", &sid]);
            }
            cmd.args(["--print", &prompt]);
        }
        _ => {}
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            push_local_log(
                tid,
                "needs you",
                format!("Failed to start {}: {e}", provider_label(&prov)),
            );
            if let Some(lt) = STATE
                .lock()
                .unwrap()
                .local_threads
                .iter_mut()
                .find(|t| t.id == tid)
            {
                lt.running = false;
            }
            set_status("Provider launch failed");
            return;
        }
    };

    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let err_handle = std::thread::spawn(move || {
        BufReader::new(stderr)
            .lines()
            .map_while(Result::ok)
            .collect::<Vec<_>>()
            .join("\n")
    });

    let mut saw_text = false;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            if !line.trim().is_empty() {
                push_local_log(tid, "agent", line);
                saw_text = true;
                DispatchQueue::main().exec_async(render_all);
            }
            continue;
        };
        match prov.as_str() {
            "codex" => {
                if v["type"] == "thread.started" {
                    if let Some(sid) = v["thread_id"].as_str() {
                        if let Some(lt) = STATE
                            .lock()
                            .unwrap()
                            .local_threads
                            .iter_mut()
                            .find(|t| t.id == tid)
                        {
                            lt.session_id = Some(sid.into());
                        }
                    }
                } else if v["type"] == "item.completed" {
                    let it = &v["item"];
                    match s(&it["type"]) {
                        "agent_message" => {
                            let t = s(&it["text"]).to_string();
                            if !t.is_empty() {
                                push_local_log(tid, "agent", t);
                                saw_text = true;
                                DispatchQueue::main().exec_async(render_all);
                            }
                        }
                        "command_execution" | "file_change" => {
                            push_local_log(tid, "tool-item", it.to_string());
                            DispatchQueue::main().exec_async(render_all);
                        }
                        _ => {}
                    }
                }
            }
            "claude" => {
                if v["type"] == "system" && v["subtype"] == "init" {
                    if let Some(sid) = v["session_id"].as_str() {
                        if let Some(lt) = STATE
                            .lock()
                            .unwrap()
                            .local_threads
                            .iter_mut()
                            .find(|t| t.id == tid)
                        {
                            lt.session_id = Some(sid.into());
                        }
                    }
                } else if v["type"] == "assistant" {
                    for b in v["message"]["content"].as_array().into_iter().flatten() {
                        if b["type"] == "text" {
                            let t = s(&b["text"]).to_string();
                            if !t.trim().is_empty() {
                                push_local_log(tid, "agent", t);
                                saw_text = true;
                                DispatchQueue::main().exec_async(render_all);
                            }
                        } else if b["type"] == "tool_use" {
                            push_local_log(
                                tid,
                                "tool",
                                format!(
                                    "{} {}",
                                    s(&b["name"]),
                                    hive_protocol::short(&b["input"].to_string(), 140)
                                ),
                            );
                            DispatchQueue::main().exec_async(render_all);
                        }
                    }
                } else if v["type"] == "result" && v["is_error"] == true {
                    push_local_log(tid, "needs you", s(&v["result"]).to_string());
                    saw_text = true;
                    DispatchQueue::main().exec_async(render_all);
                }
            }
            "antigravity" => {
                if let Some(cid) = v["conversation_id"]
                    .as_str()
                    .or_else(|| v["result"]["conversation_id"].as_str())
                {
                    if let Some(lt) = STATE
                        .lock()
                        .unwrap()
                        .local_threads
                        .iter_mut()
                        .find(|t| t.id == tid)
                    {
                        lt.session_id = Some(cid.into());
                    }
                }
                if v["event"] == "step_update" {
                    let su = &v["step_update"];
                    if let Some(delta) = su["text_delta"].as_str().filter(|d| !d.is_empty()) {
                        append_local_agent_delta(tid, delta);
                        saw_text = true;
                        DispatchQueue::main().exec_async(render_all);
                    } else if let Some(st) = su["step_type"].as_str() {
                        if st != "user_input" && st != "agent_response" && su["state"] == "DONE" {
                            push_local_log(tid, "tool", format!("Antigravity step: {st}"));
                            DispatchQueue::main().exec_async(render_all);
                        }
                    }
                } else if v["event"] == "result" && !saw_text {
                    let resp = s(&v["result"]["response"]).to_string();
                    if !resp.trim().is_empty() {
                        push_local_log(tid, "agent", resp);
                        saw_text = true;
                        DispatchQueue::main().exec_async(render_all);
                    }
                }
            }
            _ => {}
        }
    }

    let ok = child.wait().is_ok_and(|s| s.success());
    let err_out = err_handle.join().unwrap_or_default();
    if !ok && !saw_text {
        let msg = if err_out.trim().is_empty() {
            format!(
                "{} exited with an error. Check Accounts tab to sign in.",
                provider_label(&prov)
            )
        } else {
            err_out.trim().to_string()
        };
        push_local_log(tid, "needs you", msg);
    }
    if let Some(lt) = STATE
        .lock()
        .unwrap()
        .local_threads
        .iter_mut()
        .find(|t| t.id == tid)
    {
        lt.running = false;
    }
    set_status(&format!("{} ready", provider_label(&prov)));
    refresh_ws_now();
    DispatchQueue::main().exec_async(render_all);
}

fn send_from_composer() {
    let text = IDE
        .with(|s| {
            s.borrow()
                .as_ref()
                .map(|u| {
                    let t = u.composer.string().to_string();
                    u.composer.setString(&ns(""));
                    t
                })
                .unwrap_or_default()
        })
        .trim()
        .to_string();
    if text.is_empty() {
        return;
    }
    let (chat, proj, cwd, mode, effort, prov) = {
        let st = STATE.lock().unwrap();
        (
            st.selected_chat,
            st.selected_project.clone(),
            active_cwd(&st),
            st.mode.clone(),
            st.effort.clone(),
            st.provider.clone(),
        )
    };
    if prov != "hive" || chat.is_some_and(|id| id < 0) {
        let (tid, active_prov, thread_cwd) = {
            let mut st = STATE.lock().unwrap();
            if let Some(id) = chat.filter(|&id| id < 0) {
                let found = if let Some(lt) = st.local_threads.iter_mut().find(|t| t.id == id) {
                    lt.running = true;
                    lt.log.push(json!({"who": "owner", "text": text}));
                    Some((id, lt.provider.clone(), lt.cwd.clone(), lt.log.clone()))
                } else {
                    None
                };
                if let Some((id, p, c, rows)) = found {
                    st.log_rows = rows;
                    (id, p, c)
                } else {
                    (id, prov.clone(), cwd.clone())
                }
            } else {
                let id = st.next_local_id;
                st.next_local_id -= 1;
                let lt = LocalThread {
                    id,
                    provider: prov.clone(),
                    title: hive_protocol::short(&text, 36),
                    cwd: cwd.clone(),
                    session_id: None,
                    running: true,
                    log: vec![json!({"who": "owner", "text": text})],
                };
                st.log_rows = lt.log.clone();
                st.local_threads.insert(0, lt);
                st.selected_chat = Some(id);
                st.log_key = format!("local:{id}");
                (id, prov.clone(), cwd.clone())
            }
        };
        set_status(&format!("Running {}…", provider_label(&active_prov)));
        DispatchQueue::main().exec_async(render_all);
        std::thread::spawn(move || {
            run_local_provider_turn(tid, active_prov, thread_cwd, mode, effort, text);
        });
        return;
    }
    set_status("Sending…");
    std::thread::spawn(move || {
        let Some(c) = crate::tailnet::load() else {
            set_status("Not connected to Hive.");
            return;
        };
        let body_txt = if mode == "plan" {
            format!(
                "[PLAN MODE: outline a concise step-by-step plan and wait before editing]\n{text}"
            )
        } else {
            text
        };
        let res = if let Some(tid) = chat {
            hive_protocol::call(
                &c,
                "POST",
                &format!("/api/tasks/{tid}/message"),
                Some(&json!({"text":body_txt})),
                30,
            )
        } else {
            hive_protocol::call(
                &c,
                "POST",
                "/api/requests?wait=1",
                Some(
                    &json!({"text":body_txt,"node":crate::os::KIND,"context":{"project":proj,"folder":cwd,"mode":mode,"effort":effort}}),
                ),
                170,
            )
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
    let Some(c) = crate::tailnet::load() else {
        return;
    };
    if let Ok((200, v)) = hive_protocol::call(&c, "GET", "/api/state?view=dashboard", None, 10) {
        let mut st = STATE.lock().unwrap();
        st.projects = v["projects"].as_array().cloned().unwrap_or_default();
        st.tasks = v["tasks"].as_array().cloned().unwrap_or_default();
        st.nodes = v["nodes"].as_array().cloned().unwrap_or_default();
        st.planner_usage = v["planner_usage"].clone();
    }
    match STATE.lock().unwrap().sidebar_tab {
        1 => refresh_providers_now(),
        2 => {
            if let Ok((200, v)) = hive_protocol::call(&c, "GET", "/api/rules", None, 10) {
                STATE.lock().unwrap().rules = v.as_array().cloned().unwrap_or_default();
            }
        }
        3 => {
            if let Ok((200, v)) = hive_protocol::call(&c, "GET", "/api/memory", None, 10) {
                STATE.lock().unwrap().memory = v;
            }
        }
        _ => {}
    }
}
fn refresh_chat_now() {
    let (sel, prov) = {
        let st = STATE.lock().unwrap();
        (st.selected_chat, st.provider.clone())
    };
    if let Some(tid) = sel.filter(|&id| id < 0) {
        let mut st = STATE.lock().unwrap();
        if let Some(lt) = st.local_threads.iter().find(|t| t.id == tid).cloned() {
            st.log_rows = lt.log;
            st.log_key = format!("local:{tid}");
        }
        return;
    }
    if sel.is_none() && prov != "hive" {
        return;
    }
    let Some(c) = crate::tailnet::load() else {
        return;
    };
    let rows = if let Some(tid) = sel {
        hive_protocol::call(
            &c,
            "GET",
            &format!("/api/tasks/{tid}?session=1&after=0"),
            None,
            10,
        )
        .ok()
        .and_then(|(_, v)| v["log"].as_array().cloned())
        .unwrap_or_default()
    } else {
        hive_protocol::call(&c, "GET", "/api/orchestrator?page=recent", None, 10)
            .ok()
            .and_then(|(_, v)| v.as_array().cloned())
            .unwrap_or_default()
    };
    let mut st = STATE.lock().unwrap();
    if st.selected_chat == sel && st.provider == prov {
        st.log_rows = rows;
        st.log_key = format!("{sel:?}");
    }
}
fn refresh_ws_now() {
    if let Ok(v) = run_ws("status", json!({})) {
        let mut st = STATE.lock().unwrap();
        st.git_branch = s(&v["branch"]).into();
        st.git_changes = v["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| (s(&c["code"]).into(), s(&c["path"]).into()))
            .collect();
    }
    if STATE.lock().unwrap().right_tab == 0 {
        let f = STATE
            .lock()
            .unwrap()
            .selected_change
            .clone()
            .unwrap_or_default();
        if let Ok(v) = run_ws("diff", json!({"file":f})) {
            STATE.lock().unwrap().diff_text = s(&v["diff"]).into();
        }
    } else if let Ok(v) = run_ws("files", json!({})) {
        STATE.lock().unwrap().files = v["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| s(x).into())
            .collect();
    }
}
fn refresh_all_async() {
    std::thread::spawn(|| {
        refresh_providers_now();
        refresh_state_now();
        refresh_chat_now();
        refresh_ws_now();
        DispatchQueue::main().exec_async(|| {
            layout_ide();
            render_all();
        });
    });
}
fn refresh_chat_async() {
    std::thread::spawn(|| {
        refresh_chat_now();
        DispatchQueue::main().exec_async(render_all);
    });
}
fn refresh_ws_async() {
    std::thread::spawn(|| {
        refresh_ws_now();
        DispatchQueue::main().exec_async(render_all);
    });
}
fn run_git(op: &str, mut body: Value) {
    let op = op.to_string();
    set_status(&format!("git {op}…"));
    std::thread::spawn(move || {
        body["op"] = json!(op);
        match run_ws("git", body) {
            Ok(v) => set_status(&format!(
                "git {op} ok: {}",
                hive_protocol::short(s(&v["output"]).trim(), 80)
            )),
            Err(e) => set_status(&format!(
                "git {op} failed: {}",
                hive_protocol::short(&e, 90)
            )),
        }
        refresh_ws_now();
        DispatchQueue::main().exec_async(render_all);
    });
}
fn run_term(cmd: String) {
    STATE
        .lock()
        .unwrap()
        .term_log
        .push_str(&format!("$ {cmd}\n"));
    render_term();
    std::thread::spawn(move || {
        let out = match run_ws("exec", json!({"command":cmd})) {
            Ok(v) => s(&v["output"]).into(),
            Err(e) => format!("error: {e}\n"),
        };
        {
            let mut st = STATE.lock().unwrap();
            st.term_log.push_str(&out);
            if !out.ends_with('\n') {
                st.term_log.push('\n');
            }
            if st.term_log.len() > 80_000 {
                let cut = st.term_log.len() - 60_000;
                st.term_log.drain(..cut);
            }
        }
        refresh_ws_now();
        DispatchQueue::main().exec_async(render_all);
    });
}
