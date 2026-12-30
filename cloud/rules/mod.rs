//! Deterministic rule matching, shell/path guards, anti-bloat & bug-fix test gates, and intent audit.

#[allow(unused_imports)]
use serde_json::{json, Value};
#[allow(unused_imports)]
use std::collections::{HashMap, HashSet};
#[allow(unused_imports)]
use std::path::Path;
#[allow(unused_imports)]
use std::process::Command;

pub(super) fn rule_when_obj(r: &Value) -> Option<serde_json::Map<String, Value>> {
    let raw = r["when_json"].as_str().unwrap_or("").trim();
    let w = if !raw.is_empty() { serde_json::from_str::<Value>(raw).unwrap_or(Value::Null) } else { r["when"].clone() };
    w.as_object().cloned()
}

pub fn format_rule_with_why(r: &Value) -> String {
    let text = crate::str_val(&r["text"]);
    let why = {
        let fm = crate::str_val(&r["failure_mode"]);
        if !fm.trim().is_empty() { fm } else { crate::str_val(&r["rationale"]) }
    };
    let src = {
        let sk = crate::str_val(&r["source_kind"]);
        let su = crate::str_val(&r["source_url"]);
        if sk.trim() == "external_reference" && !su.trim().is_empty() {
            format!(" [source: {}]", su.trim())
        } else {
            String::new()
        }
    };
    if why.trim().is_empty() {
        format!("- R{} {text}{src}", r["id"])
    } else {
        format!("- R{} {text}{src} (why: {})", r["id"], crate::short(why.trim(), 140))
    }
}

pub fn format_rules_organized(rows: &[Value]) -> String {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for r in rows {
        if !r["code"].is_null() && !crate::str_val(&r["code"]).trim().is_empty() { continue; }
        let sc = crate::str_val(&r["scope"]);
        let base = match sc.trim() { "" => "global".into(), v => v.to_string() };
        let ns = provenance::rule_namespace(r);
        let label = if ns.is_empty() { base } else { format!("{base} / {ns}") };
        let line = format_rule_with_why(r);
        if let Some((_, list)) = groups.iter_mut().find(|(k, _)| k == &label) { list.push(line); } else { groups.push((label, vec![line])); }
    }
    groups.into_iter().map(|(k, ls)| format!("[{k}]\n{}", ls.join("\n"))).collect::<Vec<_>>().join("\n")
}

fn glob_atom(glob: &str, path: &str) -> bool {
    let g: Vec<char> = glob.trim().replace('\\', "/").chars().collect();
    let p: Vec<char> = path.trim().replace('\\', "/").chars().collect();
    if g.is_empty() || (g.len() == 1 && g[0] == '*') { return true; }
    if p.is_empty() { return false; }
    let (mut gi, mut pi, mut star_g, mut star_p) = (0usize, 0usize, None, 0usize);
    while pi < p.len() {
        if gi < g.len() && (g[gi] == '?' || g[gi].eq_ignore_ascii_case(&p[pi])) {
            gi += 1; pi += 1;
        } else if gi < g.len() && g[gi] == '*' {
            while gi < g.len() && g[gi] == '*' { gi += 1; }
            star_g = Some(gi); star_p = pi;
        } else if let Some(sg) = star_g {
            star_p += 1; pi = star_p; gi = sg;
        } else { return false; }
    }
    while gi < g.len() && g[gi] == '*' { gi += 1; }
    gi == g.len()
}

fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0usize, 0usize);
    for (i, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            c if c == sep && depth == 0 => { out.push(&s[start..i]); start = i + c.len_utf8(); }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn find_balanced_brace(s: &str) -> Option<(usize, usize)> {
    let (mut open, mut depth) = (None, 0usize);
    for (i, ch) in s.char_indices() {
        if ch == '{' {
            if depth == 0 { open = Some(i); }
            depth += 1;
        } else if ch == '}' && depth > 0 {
            depth -= 1;
            if depth == 0 { return open.map(|l| (l, i)); }
        }
    }
    None
}

fn glob_matches_bounded(glob: &str, path: &str, budget: &mut usize) -> bool {
    if *budget == 0 { return false; }
    let g = glob.trim();
    if g.is_empty() || g == "*" { return true; }
    if path.trim().is_empty() { return false; }
    for pipe_part in split_top_level(g, '|') {
        for part in split_top_level(pipe_part, ',') {
            if *budget == 0 { return false; }
            let part = part.trim();
            if part.is_empty() { continue; }
            if let Some((l, r)) = find_balanced_brace(part) {
                let (pre, inner, suf) = (&part[..l], &part[l + 1..r], &part[r + 1..]);
                for opt in split_top_level(inner, ',') {
                    for alt in split_top_level(opt, '|') {
                        if *budget == 0 { return false; }
                        *budget -= 1;
                        if glob_matches_bounded(&format!("{pre}{}{suf}", alt.trim()), path, budget) { return true; }
                    }
                }
            } else if glob_atom(part, path) {
                return true;
            }
        }
    }
    false
}

pub fn glob_matches(glob: &str, path: &str) -> bool {
    let mut budget = 64usize;
    glob_matches_bounded(glob, path, &mut budget)
}

fn rule_glob_matches(glob: &str, folder: &str, rel: &str) -> bool {
    if glob_matches(glob, rel) { return true; }
    if let Some(stripped) = glob.strip_prefix("**/") {
        if glob_matches(stripped, rel) { return true; }
    }
    let abs = format!("{}/{}", folder.trim_end_matches(&['/', '\\'][..]), rel);
    glob_matches(glob, &abs)
}

fn norm_event_eq(rule_ev: &str, cur_ev: &str) -> bool {
    let (a, b) = (rule_ev.trim().to_ascii_lowercase(), cur_ev.trim().to_ascii_lowercase());
    if a == b || a == "*" { return true; }
    fn canon(x: &str) -> &str {
        match x {
            "task_start" | "session_start" => "session_start",
            "pre_tool" | "pretooluse" | "before_edit" | "before_tool" => "before_edit",
            "user_prompt" | "on_prompt" => "on_prompt",
            _ => x,
        }
    }
    canon(&a) == canon(&b)
}

fn words_of(s: &str) -> Vec<String> {
    s.to_ascii_lowercase().split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').filter(|w| !w.is_empty()).map(String::from).collect()
}

fn keyword_matches(prompt_low: &str, kw: &str) -> bool {
    let k = kw.trim().to_ascii_lowercase();
    if k.is_empty() || prompt_low.is_empty() { return false; }
    if k.contains(' ') { return prompt_low.contains(&k); }
    prompt_low.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').any(|w| w == k || (k.len() >= 5 && w.starts_with(&k)))
}

pub(super) fn is_jit_when(obj: &serde_json::Map<String, Value>) -> bool {
    let non_star = |k: &str| obj.get(k).and_then(Value::as_str).is_some_and(|v| !v.trim().is_empty() && v.trim() != "*");
    if non_star("path_glob") || non_star("tool_glob") || non_star("cmd_prefix") || non_star("domain") {
        return true;
    }
    obj.get("event").and_then(Value::as_str).is_some_and(|ev| {
        let parts: Vec<&str> = ev.split('|').map(str::trim).filter(|s| !s.is_empty()).collect();
        !parts.is_empty() && parts.iter().all(|e| matches!(e.to_ascii_lowercase().as_str(), "pre_tool" | "pretooluse" | "before_edit" | "before_tool" | "stop"))
    })
}

pub fn is_jit_rule(r: &Value) -> bool {
    rule_when_obj(r).as_ref().is_some_and(is_jit_when)
}

pub(super) fn when_obj_matches(obj: &serde_json::Map<String, Value>, event: &str, target_path: &str, prompt_low: &str) -> bool {
    if obj.get("workspace_only").and_then(Value::as_bool) == Some(true) && target_path.trim().is_empty() {
        return false;
    }
    if let Some(ev) = obj.get("event").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
        if !ev.split('|').any(|e| norm_event_eq(e, event)) { return false; }
    }
    if let Some(glob) = obj.get("path_glob").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
        if !glob_matches(glob, target_path) { return false; }
    }
    if let Some(kws) = obj.get("keywords").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        if prompt_low.is_empty() || !kws.iter().filter_map(Value::as_str).any(|k| keyword_matches(prompt_low, k)) {
            return false;
        }
    }
    true
}

pub fn when_matches(r: &Value, event: &str, target_path: &str, prompt_low: &str) -> bool {
    rule_when_obj(r).as_ref().is_none_or(|o| when_obj_matches(o, event, target_path, prompt_low))
}

pub fn is_edit_tool(tool_name: &str) -> bool {
    let low = tool_name.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "edit" | "write" | "multiedit" | "edit_file" | "write_file" | "write_to_file"
            | "replace_file_content" | "multi_replace_file_content" | "apply_patch"
            | "notebook_edit" | "mac_put_file" | "windows_put_file" | "put_file"
    )
}

pub fn is_ui_file(path: &str) -> bool {
    let low = path.trim().to_ascii_lowercase();
    [".svelte", ".css", ".scss", ".html", ".htm", ".swift", ".tsx", ".jsx", ".vue", ".storyboard", ".xib"]
        .iter()
        .any(|ext| low.ends_with(ext))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectClass {
    ReadOnly,
    ReversibleLocal,
    WorkspaceWrite,
    SystemConfig,
    ExternalOutbound,
    IrreversibleDestructive,
}

impl EffectClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::ReversibleLocal => "reversible_local",
            Self::WorkspaceWrite => "workspace_write",
            Self::SystemConfig => "system_config",
            Self::ExternalOutbound => "external_outbound",
            Self::IrreversibleDestructive => "irreversible_destructive",
        }
    }
    pub fn requires_gate_always(self) -> bool {
        matches!(self, Self::ExternalOutbound | Self::IrreversibleDestructive)
    }
}

pub fn is_reversible_trash_cmd(cmd: &str) -> bool {
    let low = cmd.trim().to_ascii_lowercase();
    low.starts_with("trash ")
        || low.contains(" gio trash ")
        || low.starts_with("gio trash ")
        || low.contains("mv ") && low.contains("/.trash")
        || low.contains("trashitem(at:")
        || low.contains("hive-trash ")
}

pub fn classify_tool_effect(tool: &str, args: &Value) -> EffectClass {
    match tool.trim().to_ascii_lowercase().as_str() {
        "read_file" | "list_dir" | "grep_search" | "find_by_name" | "search_web" | "get_rules" | "history" | "browser_read" | "browser_screenshot" | "browser_tabs" | "browser_devices" | "browser_verify" | "mac_screenshot" | "phone_screenshot" | "mac_get_file" | "page_code" => EffectClass::ReadOnly,
        "add_tasks" | "end_tasks" | "report_progress" | "memory" | "objects" | "add_rule" | "rule" | "ui" | "lock" | "handoff" | "rename_session" | "schedule_task" => EffectClass::ReversibleLocal,
        "edit_file" | "write_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" | "mac_put_file" => EffectClass::WorkspaceWrite,
        "type_password" => if args.get("card").is_some() || args.get("payment").is_some() { EffectClass::ExternalOutbound } else { EffectClass::SystemConfig },
        "mac_apple" => if { let a = args["action"].as_str().unwrap_or("").to_ascii_lowercase(); a.contains("delete") || a.contains("remove") } { EffectClass::SystemConfig } else { EffectClass::ReversibleLocal },
        "mac_shell" | "run_command" | "windows_shell" | "vm_shell" => {
            let cmd = args["command"].as_str().or_else(|| args["CommandLine"].as_str()).unwrap_or("");
            // @synthesis: preserve mandatory production-deploy gating while forwarding cwd for unspoofable staging-only wrangler --config inspection.
            let cwd = ["cwd", "folder", "workdir", "working_dir", "Cwd"].iter().find_map(|k| args[*k].as_str().map(str::trim).filter(|v| !v.is_empty()));
            if is_destructive_shell(cmd).is_some() || git_push_target(cmd).is_some_and(|(f, _)| f) {
                EffectClass::IrreversibleDestructive
            } else if is_production_deploy_shell_in(cmd, cwd).is_some() {
                EffectClass::ExternalOutbound
            } else if is_reversible_trash_cmd(cmd) {
                EffectClass::ReversibleLocal
            } else if git_push_target(cmd).is_some() || is_one_way_shell_in(cmd, cwd).is_some() {
                EffectClass::SystemConfig
            } else {
                EffectClass::WorkspaceWrite
            }
        }
        "browser_click" | "browser_js" => if ["publish", "send", "post", "submit payment", "place order", "purchase"].iter().any(|k| format!("{} {} {}", args["selector"].as_str().unwrap_or(""), args["text"].as_str().unwrap_or(""), args["code"].as_str().unwrap_or("")).to_ascii_lowercase().contains(k)) { EffectClass::ExternalOutbound } else { EffectClass::ReversibleLocal },
        _ => EffectClass::ReversibleLocal,
    }
}
pub fn rule_category(r: &Value, low: &str) -> &'static str {
    if let Some(c) = rule_when_obj(r).as_ref().and_then(|o| o.get("category")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        return match c { "ui" => "ui", "mac_control" => "mac_control", "comms" => "comms", "video" => "video", _ => "" };
    }
    let ns = provenance::rule_namespace(r);
    if ns == "design" || ns.starts_with("design/") { return "ui"; }
    if !r["scope"].as_str().unwrap_or("").trim().is_empty() { return ""; }
    if ["dark-mode", "dark mode", "middle-dot", "middle dot", "interpunct", "hig", "ellips", "overflow", "dropdown", "popover", "scrim", "backdrop", "keyboard shortcut", "viewport", "master-detail", "pointing-hand", "cursor: pointer", "pill/badge"].iter().any(|k| low.contains(k)) { return "ui"; }
    if ["mac computer control", "virtual display", "desktop control"].iter().any(|k| low.contains(k)) { return "mac_control"; }
    if ["video edit", "video export", "video render", "video clip", "ffmpeg", "framerate", "keyframe", "motion graphics", "audio sync", "timeline cut"].iter().any(|k| low.contains(k)) { return "video"; }
    if ["outbound email", "newsletter", "calendar", "reminder", "compose or rewrite", "never compose", "on my behalf", "behalf", "email or message", "announcement"].iter().any(|k| low.contains(k)) { return "comms"; }
    ""
}
fn has_word_or_phrase(hay: &str, needle: &str) -> bool {
    if hay.is_empty() || needle.is_empty() { return false; }
    if needle.contains(' ') || needle.contains('-') { return hay.contains(needle); }
    hay.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-').any(|w| w == needle)
}
pub fn category_matches(cat: &str, explicit: bool, target_path: &str, prompt_low: &str, tool_name: &str) -> bool {
    if cat.is_empty() { return true; }
    let has_ext = target_path.rsplit('/').next().is_some_and(|f| f.contains('.') && !f.starts_with('.'));
    if !explicit && cat != "ui" && prompt_low.is_empty() && tool_name.is_empty() && !has_ext { return true; }
    let tl = tool_name.to_ascii_lowercase();
    match cat {
        "ui" => {
            is_ui_file(target_path)
                || tl == "ui"
                || [
                    "ui", "ux", "html", "css", "scss", "svelte", "tsx", "jsx", "vue",
                    "swiftui", "frontend", "dashboard", "sidebar", "navbar", "modal",
                    "popover", "dropdown", "tooltip", "button", "layout", "stylesheet",
                    "widget", "mockup", "dark-mode", "dark mode", "tailwind",
                    "ui component", "web ui", "web page", "css styling",
                ]
                .iter()
                .any(|k| has_word_or_phrase(prompt_low, k))
        }
        "mac_control" => tl.starts_with("mac_") || tl == "device" || ["mac", "computer control", "screen", "virtual display", "desktop", "window", "click", "keyboard"].iter().any(|k| prompt_low.contains(k)),
        "video" => [".mp4", ".mov", ".mkv", ".webm", ".avi", ".m4v", ".wav", ".mp3", ".aac", ".flac"].iter().any(|e| target_path.to_ascii_lowercase().ends_with(e)) || ["video", "audio", "music", "ffmpeg", "ffprobe", "codec", "player", "framerate", "keyframe", "timeline", "clip", "render"].iter().any(|k| prompt_low.contains(k)),
        "comms" => tl.contains("email") || tl == "mac_apple" || ["email", "mail", "message", "announcement", "newsletter", "calendar", "reminder", "discord", "send", "reply", "otp", "post", "threads", "tweet", "social", "publish", "draft", "copy", "write", "outreach", "share", "viral", "launch", "caption", "bio", "reddit", "linkedin", "instagram", "slack", "line", "wechat", "x.com"].iter().any(|k| prompt_low.contains(k)),
        _ => true,
    }
}
pub fn match_jit_rules<'a>(rows: &'a [Value], target_path: &str, tool_name: &str, cmd: &str, domain: &str) -> Vec<&'a Value> {
    let (cmd_low, dom_low) = (cmd.trim().to_ascii_lowercase(), domain.trim().trim_start_matches("www.").to_ascii_lowercase());
    let segs: Vec<&str> = cmd_low.split([';', '\n', '&', '|']).map(str::trim_start).filter(|s| !s.is_empty()).collect();
    let (editing, tl, path_low) = (is_edit_tool(tool_name), tool_name.trim().to_ascii_lowercase(), target_path.trim().to_ascii_lowercase());
    let ui_ctx = (editing && is_ui_file(target_path)) || tl == "ui";
    let has_vid = |s: &str| ["video", "ffmpeg", "ffprobe", "mp4", "codec", "player", "framerate", "keyframe", "remotion"].iter().any(|k| s.contains(k))
        || s.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "frame" | "frames" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "wav" | "mp3" | "aac" | "flac" | "fps"));
    let video_ctx = [".mp4", ".mov", ".mkv", ".webm", ".avi", ".m4v", ".wav", ".mp3", ".aac", ".flac"].iter().any(|e| path_low.ends_with(e))
        || has_vid(&path_low) || has_vid(&tl) || has_vid(&cmd_low);
    let mut hits: Vec<(usize, i64, i64, &'a Value)> = rows.iter().filter_map(|r| {
        if r["noisy"].as_bool() == Some(true) || (!r["code"].is_null() && !crate::str_val(&r["code"]).trim().is_empty()) || !crate::str_val(&r["check_cmd"]).trim().is_empty() { return None; }
        let (txt_low, obj) = (crate::str_val(&r["text"]).to_ascii_lowercase(), rule_when_obj(r));
        let get = |k: &str| obj.as_ref().and_then(|o| o.get(k)).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != "*");
        let (pg, tg, cp, dm) = (get("path_glob"), get("tool_glob"), get("cmd_prefix"), get("domain"));
        let has_ev = obj.as_ref().and_then(|o| o.get("event")).and_then(Value::as_str).is_some_and(|ev| ev.split('|').any(|e| norm_event_eq(e, "before_edit")));
        let preds = usize::from(pg.is_some()) + usize::from(tg.is_some()) + usize::from(cp.is_some()) + usize::from(dm.is_some());
        if has_ev && preds == 0 && !editing { return None; }
        if preds == 0 && !has_ev {
            let cat = rule_category(r, &txt_low);
            return ((cat == "ui" && ui_ctx) || (cat == "mac_control" && (tl.starts_with("mac_") || tl == "device")) || (cat == "comms" && (tl.contains("email") || tl == "mac_apple")) || (cat == "video" && video_ctx)).then(|| (1, (r["utility"].as_f64().unwrap_or(0.3) * 1000.0) as i64, r["id"].as_i64().unwrap_or(0), r));
        }
        if let Some(g) = pg { if target_path.is_empty() || !glob_matches(g, target_path) { return None; } }
        if let Some(g) = tg { if tool_name.is_empty() || !glob_matches(g, tool_name) { return None; } }
        if let Some(p) = cp { if segs.is_empty() || !p.split('|').any(|pre| { let pl = pre.trim().to_ascii_lowercase(); !pl.is_empty() && segs.iter().any(|s| s.starts_with(&pl)) }) { return None; } }
        if let Some(d) = dm { if dom_low.is_empty() || !d.split('|').any(|h| { let h = h.trim().trim_start_matches("www.").to_ascii_lowercase(); !h.is_empty() && (dom_low == h || dom_low.ends_with(&format!(".{h}"))) }) { return None; } }
        Some((preds, (r["utility"].as_f64().unwrap_or(0.2) * 1000.0) as i64, r["id"].as_i64().unwrap_or(0), r))
    }).collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| b.2.cmp(&a.2)));
    hits.into_iter().take(6).map(|x| x.3).collect()
}

fn standing_prose(r: &Value) -> bool {
    (r["code"].is_null() || r["code"].as_str().is_some_and(str::is_empty))
        && r["check_cmd"].as_str().unwrap_or("").trim().is_empty()
        && r["noisy"] != true && !is_jit_rule(r)
}

fn is_neg_guardrail_low(low: &str) -> bool {
    !low.is_empty() && (low.split(|c: char| !c.is_ascii_alphabetic() && c != '\'').any(|w| matches!(w.trim_matches('\''), "never" | "don't" | "cannot" | "can't" | "strictly") || w.starts_with("forbid") || w.starts_with("prohibit"))
        || low.contains("do not ") || low.contains("must not ") || low.contains("only send ") || low.contains("without explicit") || low.contains("always confirm") || low.contains("always clearly attribute") || low.contains("must dismiss") || low.contains("must close") || low.contains("protect other users"))
}

pub fn infer_enforcement_mode(text: &str, raw_mode: &str) -> &'static str {
    match raw_mode.trim() {
        "negative_guardrail" => "negative_guardrail",
        "active_guidance" => "active_guidance",
        _ => if is_neg_guardrail_low(&text.trim().to_ascii_lowercase()) { "negative_guardrail" } else { "active_guidance" },
    }
}
pub fn is_negative_guardrail(r: &Value) -> bool {
    infer_enforcement_mode(r["text"].as_str().unwrap_or(""), r["enforcement_mode"].as_str().unwrap_or("")) == "negative_guardrail"
}
pub fn content_words(s: &str) -> Vec<String> {
    const STOP: &[&str] = &["the", "and", "for", "are", "but", "not", "you", "all", "can", "was", "one", "our", "out", "has", "his", "how", "its", "may", "now", "use", "way", "who", "any", "with", "that", "this", "from", "they", "will", "have", "been", "into", "your", "some", "them", "than", "then", "only", "also", "just", "like", "about", "through", "should", "would", "could"];
    let mut ws: Vec<String> = words_of(s).into_iter().filter(|w| w.len() >= 3 && !STOP.contains(&w.as_str())).collect();
    ws.sort(); ws.dedup(); ws
}
pub fn word_stem_eq(a: &str, b: &str) -> bool {
    a == b || { let (s, l) = if a.len() <= b.len() { (a, b) } else { (b, a) }; s.len() >= 4 && l.len() <= s.len() + 3 && l.starts_with(s) }
}
fn score_docs(docs: &[(&Value, Vec<String>)], pwords: &[String]) -> (Vec<f64>, f64) {
    let n = (docs.len().max(4)) as f64;
    let p_idfs: Vec<f64> = pwords.iter().map(|t| {
        let df = docs.iter().filter(|(_, ws)| ws.iter().any(|w| word_stem_eq(w, t))).count() as f64;
        (1.0 + (n - df + 0.5).max(0.5) / (df + 0.5)).ln()
    }).collect();
    let mut top = p_idfs.clone();
    top.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    (p_idfs, top.iter().take(6).sum::<f64>().max(1.0))
}

// An explicit pin survives ranking and missing citations, never scope, trigger, or domain-category checks.
pub fn workspace_pins<'a>(rows: &'a [Value], target_path: &str, event: &str, prompt: &str) -> Vec<&'a Value> {
    if target_path.trim().is_empty() { return Vec::new(); }
    let pl = prompt.to_ascii_lowercase();
    rows.iter().filter(|r| {
        let (w, low) = (rule_when_obj(r), r["text"].as_str().unwrap_or("").to_ascii_lowercase());
        w.as_ref().is_some_and(|o| o.get("pin_workspace") == Some(&Value::Bool(true))) && standing_prose(r) && when_matches(r, event, target_path, &pl) && category_matches(rule_category(r, &low), w.as_ref().and_then(|o| o.get("category")).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()), target_path, &pl, "")
    }).collect()
}

pub(super) fn consequence_weight_low(low: &str, raw_mode: &str) -> f64 {
    let is_neg = match raw_mode.trim() { "negative_guardrail" => true, "active_guidance" => false, _ => is_neg_guardrail_low(low) };
    let extra = if ["approval", "confirm", "never send", "never publish", "never write", "never compose", "delete", "privacy", "restart"].iter().any(|k| low.contains(k)) { 0.55 } else { 0.0 };
    (if is_neg { 1.45 } else { 0.45 }) + extra
}

pub fn select_context_rules(rows: &[Value], event: &str, target_path: &str, prompt: &str, full: bool, max_chars: usize) -> (String, Vec<i64>) {
    if full { let m = compiler::compile_taste_manifesto(rows, event, target_path, prompt, max_chars); return (m.text, m.rule_ids); }
    let (prompt_low, rid) = (prompt.to_ascii_lowercase(), |r: &Value| r["id"].as_i64().unwrap_or(0));
    let (pwords, fmt) = (content_words(&prompt_low), |r: &Value| { let sc = r["scope"].as_str().unwrap_or("").trim(); if sc.is_empty() { format!("- R{} {}", r["id"], r["text"].as_str().unwrap_or("")) } else { format!("- R{} [{sc}] {}", r["id"], r["text"].as_str().unwrap_or("")) } });
    let docs: Vec<(&Value, bool, Vec<String>)> = rows.iter().filter_map(|r| {
        if !((r["code"].is_null() || r["code"].as_str().is_some_and(str::is_empty)) && r["check_cmd"].as_str().unwrap_or("").trim().is_empty()) || r["noisy"] == true { return None; }
        let w = rule_when_obj(r);
        if w.as_ref().is_some_and(is_jit_when) || !w.as_ref().is_none_or(|o| when_obj_matches(o, event, target_path, &prompt_low)) { return None; }
        let has_kw = w.as_ref().and_then(|o| o.get("keywords").and_then(Value::as_array)).is_some_and(|a| !a.is_empty());
        Some((r, has_kw, content_words(&format!("{} {}", r["scope"].as_str().unwrap_or(""), r["text"].as_str().unwrap_or("")))))
    }).collect();
    let score_in: Vec<(&Value, Vec<String>)> = docs.iter().map(|(r, _, ws)| (*r, ws.clone())).collect();
    let ((p_idfs, cm), mut hits) = (score_docs(&score_in, &pwords), Vec::<(i64, i64, &Value, Vec<String>)>::new());
    for (r, has_kw, rws) in docs {
        if has_kw { hits.push((10_000, rid(r), r, rws)); continue; }
        let (mut score, mut m_cnt) = (0.0f64, 0usize);
        for (pw, idf_v) in pwords.iter().zip(&p_idfs) { if rws.iter().any(|rw| word_stem_eq(rw, pw)) { score += *idf_v; m_cnt += 1; } }
        let low = r["text"].as_str().unwrap_or("").to_ascii_lowercase();
        let (rel, cw) = (((score / cm).min(1.0) * (score / (score + 4.5))).sqrt(), consequence_weight_low(&low, r["enforcement_mode"].as_str().unwrap_or("")));
        let cat = rule_category(r, &low);
        let cat_neg = !cat.is_empty() && cw >= 1.4 && category_matches(cat, true, target_path, &prompt_low, "");
        if (m_cnt >= 2 && rel >= 0.38) || (cw >= 1.4 && ((m_cnt >= 2 && rel >= 0.25) || (m_cnt >= 1 && rel >= 0.10))) || cat_neg {
            hits.push(((((if cat_neg { rel.max(0.42) } else { rel }) * (1.0 + 0.45 * cw)) * 1000.0) as i64, rid(r), r, rws));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let (kept_idx, _) = compiler::deduplicate_prose_indices(&hits.iter().map(|(_, _, r, ws)| (*r, ws.clone())).collect::<Vec<_>>());
    let (cap, mut lines, mut ids, mut used) = (max_chars.min(2000), Vec::new(), Vec::new(), 0usize);
    for idx in kept_idx.into_iter().take(6) {
        let (_, id, r, _) = &hits[idx]; let line = fmt(r);
        if used + line.len() + 1 > cap && !lines.is_empty() { break; }
        used += line.len() + 1; if *id > 0 { ids.push(*id); } lines.push(line);
    }
    (lines.join("\n"), ids)
}


/// Shared `bug_class`, `not_a_bug_class_reason`, and `project_lineage` schema augmentation
/// used identically by both native Hive (`cloud/server/hive/tools.rs`) and `hive connect`
/// external MCP (`automation/desktop/harness/mcp.rs`).
pub fn augment_bug_class_schemas(tools: &mut [Value]) {
    let bc = json!({
        "type": "object",
        "description": "Systemic bug-class record (`objects(kind='bug_class')`) — mechanically enforced on bug-fix `end_tasks(done=true)` with code/diff edits unless `not_a_bug_class_reason` is given. Requires non-trivial `title` + `invariant` + `category` + (`detection_pattern` or `population_audit_cmd` or `upstream_source`) + (`prevention_guard` or `check_cmd`). Supports literal/wildcard patterns (`*`, `|`, optional `(?i)`); global entries auto-sweep sibling projects across native and connected agents.",
        "properties": {
            "title": {"type": "string", "description": "Bug-class name"},
            "invariant": {"type": "string", "description": "General invariant preventing recurrence (>= 16 chars, >= 3 words)"},
            "category": {"type": "string", "enum": ["code_pattern", "upstream_generator", "shared_ui_surface", "algorithmic_rule", "data_or_model_eval"], "description": "Problem-class category"},
            "upstream_source": {"type": "string", "description": "Upstream generator, template, script, or pipeline path/identifier"},
            "population_audit_cmd": {"type": "string", "description": "Read-only command to audit the full affected population/siblings"},
            "affected_count": {"type": "integer", "description": "Count of affected items/instances found during population audit"},
            "detection_pattern": {"type": "string", "description": "Concrete literal/wildcard pattern (`*`, `|`, optional `(?i)`) to scan sibling projects"},
            "stack_layers": {"type": "array", "items": {"type": "string"}},
            "sibling_sweep": {"oneOf": [{"type": "string"}, {"items": {"type": "string"}, "type": "array"}]},
            "prevention_guard": {"type": "string", "description": "Regression test, static guard, or check_cmd"},
            "check_cmd": {"type": "string", "description": "Optional verification command"},
            "applies_globally": {"type": "boolean"}
        },
        "required": ["title", "invariant"]
    });
    let no_bc = json!({
        "type": "string",
        "description": "Explicit concrete reason (>= 12 chars, >= 3 words) why a bug-fix edit is genuinely one-off/environmental rather than a reusable bug class (bypasses the bug_class gate only when concrete)."
    });
    for t in tools.iter_mut() {
        let Some(d) = t["description"].as_str().map(String::from) else { continue };
        if t["name"] == "end_tasks" {
            if !d.contains("bug_class") {
                t["description"] = json!(format!(
                    "{d} On bug-fix tasks with code edits, `bug_class` ({{title, invariant, category, detection_pattern|population_audit_cmd|upstream_source, prevention_guard|check_cmd, applies_globally?}}) or concrete `not_a_bug_class_reason` is mechanically enforced so Hive deduplicates, sweeps sibling projects, and surfaces invariants to future agents."
                ));
            }
            if let Some(p) = t["inputSchema"]["properties"].as_object_mut() {
                p.insert("bug_class".into(), bc.clone());
                p.insert("not_a_bug_class_reason".into(), no_bc.clone());
                if let Some(ip) = p.get_mut("tasks").and_then(|v| v["items"]["properties"].as_object_mut()) {
                    ip.insert("bug_class".into(), bc.clone());
                    ip.insert("not_a_bug_class_reason".into(), no_bc.clone());
                }
            }
        } else if t["name"] == "objects" && !d.contains("bug_class") {
            t["description"] = json!(format!(
                "{d} Built-in `kind='bug_class'` records reusable bug-class invariants (code patterns, upstream generators, shared UI surfaces, algorithmic rules, data/model evals) and auto-sweeps sibling projects when global with `detection_pattern`; `kind='project_lineage'` maps generated surfaces to upstream generators and sibling surfaces ({{surface, upstream_generator, sibling_surfaces?, audit_cmd?}})."
            ));
        }
    }
}

mod guards;
mod bloat;
mod outbound;
mod wrangler;
pub mod compiler;
pub mod copy_verifiers;
pub mod dry_run;
pub mod mac_gui;
pub mod outcome_verifiers;
pub mod provenance;
pub mod rationale;
pub mod secret_guard;
pub mod verifiers;
pub use bloat::*;
pub use compiler::*;
pub use dry_run::*;
pub use guards::*;
pub use mac_gui::*;
pub use outbound::*;
pub use provenance::*;
pub use secret_guard::{check_diff_for_secrets, check_text_for_secrets};

#[path = "../audit.rs"]
mod audit;
pub use audit::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod jit_regression_tests {
    use super::*;
    #[test]
    fn browser_tool_glob_and_video_category_fire_in_jit_matching() {
        let rows = vec![
            json!({"id": 310, "scope": "", "text": "Use real Safari/Chrome session first", "when_json": r#"{"tool_glob":"*browser*"}"#}),
            json!({"id": 311, "scope": "", "text": "Keep video edits aligned to audio sync markers and verify keyframe cuts"}),
            json!({"id": 312, "scope": "", "text": "Inspect rendered frames before shipping video exports", "when_json": r#"{"category":"video"}"#}),
        ];
        let ids = |p: &str, t: &str, c: &str| match_jit_rules(&rows, p, t, c, "").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>();
        for bt in ["browser_open", "browser_click", "browser_js", "browser_screenshot"] { assert_eq!(ids("", bt, ""), vec![310]); }
        assert!(ids("src/app.rs", "edit_file", "").is_empty() && ids("CoreServices.framework/foo", "read_file", "").is_empty() && ids("src/iframe.html", "edit_file", "").is_empty());
        for (p, t, c) in [("out/demo.mp4", "write_file", ""), ("", "run_command", "ffmpeg -i in.mov out.mp4"), ("src/video_player.rs", "edit_file", ""), ("scripts/codec.py", "edit_file", ""), ("tools/extract_frame.py", "edit_file", ""), ("", "video_render", "")] {
            let got = ids(p, t, c); assert!(got.contains(&311) && got.contains(&312), "missed ({p},{t},{c}): {got:?}");
        }
    }
}
