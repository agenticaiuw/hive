//! Deterministic background macOS GUI window & focus-steal guard.
//! Shared by Hive server (`mac_shell`/`mac_apple`), external harness `PreToolUse`, and the Mac node.

use serde_json::Value;
use std::path::Path;

const GUIDANCE: &str = "background agents must not pop visible windows or steal screen focus on the owner's Mac without an active `mac_take_over` lock. Use pure headless tests (`bash automation/desktop/chat.test.sh`, `swift test`, `cargo test`), `swiftc -parse-as-library -typecheck`, VM Xvfb `:99` headless browser testing, or background hidden `open -g -j` instead (or request `mac_take_over` if foreground UI control is truly required).";

fn block_msg(reason: &str) -> String {
    format!("Blocked background macOS window launch ({reason}): {GUIDANCE}")
}

struct ShellSeg {
    toks: Vec<String>,
    heredoc: String,
    piped_from_prev: bool,
}

fn parse_shell_cmds(cmd: &str) -> Vec<ShellSeg> {
    let mut segs: Vec<ShellSeg> = Vec::new();
    let mut heredoc_end: Option<(String, usize)> = None;
    let mut next_piped = false;
    let mut raw_lines = cmd.lines().peekable();
    while let Some(raw_line) = raw_lines.next() {
        if let Some((ref delim, seg_idx)) = heredoc_end {
            if raw_line.trim() == delim.as_str() {
                heredoc_end = None;
            } else if let Some(seg) = segs.get_mut(seg_idx) {
                seg.heredoc.push_str(raw_line);
                seg.heredoc.push('\n');
            }
            continue;
        }
        let mut line = raw_line.trim_end_matches('\r').to_string();
        while line.ends_with('\\') && !line.ends_with("\\\\") {
            line.pop();
            if let Some(cont) = raw_lines.next() {
                line.push(' ');
                line.push_str(cont.trim_end_matches('\r'));
            } else {
                break;
            }
        }
        let mut cur: Vec<String> = Vec::new();
        let mut tok = String::new();
        let mut quote: Option<char> = None;
        let mut cur_heredoc = String::new();
        let mut pending_delim: Option<String> = None;
        let mut pending_herestring = false;
        let mut chars = line.chars().peekable();
        let flush_tok = |tok: &mut String, cur: &mut Vec<String>, cur_hd: &mut String, hs: &mut bool| {
            if tok.is_empty() { return; }
            let t = std::mem::take(tok);
            if *hs {
                *hs = false;
                if !cur_hd.is_empty() { cur_hd.push('\n'); }
                cur_hd.push_str(&t);
            } else {
                cur.push(t);
            }
        };
        while let Some(c) = chars.next() {
            if let Some(q) = quote {
                if c == '\\' && q == '"' {
                    if let Some(n) = chars.next() { tok.push(n); }
                } else if c == q {
                    quote = None;
                } else {
                    tok.push(c);
                }
                continue;
            }
            match c {
                '\'' | '"' => quote = Some(c),
                '\\' => { if let Some(n) = chars.next() { tok.push(n); } }
                '#' if tok.is_empty() => break,
                ';' | '&' | '|' => {
                    flush_tok(&mut tok, &mut cur, &mut cur_heredoc, &mut pending_herestring);
                    let doubled = matches!(c, '&' | '|') && chars.peek() == Some(&c);
                    if doubled { chars.next(); }
                    if !cur.is_empty() {
                        let idx = segs.len();
                        segs.push(ShellSeg { toks: std::mem::take(&mut cur), heredoc: std::mem::take(&mut cur_heredoc), piped_from_prev: next_piped });
                        if let Some(d) = pending_delim.take() { heredoc_end = Some((d, idx)); }
                    }
                    next_piped = c == '|' && !doubled;
                }
                '<' if chars.peek() == Some(&'<') => {
                    chars.next();
                    flush_tok(&mut tok, &mut cur, &mut cur_heredoc, &mut pending_herestring);
                    if chars.peek() == Some(&'<') {
                        chars.next();
                        pending_herestring = true;
                        continue;
                    }
                    if chars.peek() == Some(&'-') { chars.next(); }
                    while chars.peek().is_some_and(|x| x.is_whitespace()) { chars.next(); }
                    let mut delim = String::new();
                    while let Some(&x) = chars.peek() {
                        if x.is_whitespace() || matches!(x, ';' | '&' | '|' | ')') { break; }
                        chars.next();
                        if !matches!(x, '\'' | '"' | '\\') { delim.push(x); }
                    }
                    if !delim.is_empty() { pending_delim = Some(delim); }
                }
                x if x.is_whitespace() => flush_tok(&mut tok, &mut cur, &mut cur_heredoc, &mut pending_herestring),
                _ => tok.push(c),
            }
        }
        flush_tok(&mut tok, &mut cur, &mut cur_heredoc, &mut pending_herestring);
        if !cur.is_empty() {
            let idx = segs.len();
            segs.push(ShellSeg { toks: cur, heredoc: cur_heredoc, piped_from_prev: next_piped });
            if let Some(d) = pending_delim.take() { heredoc_end = Some((d, idx)); }
        }
        next_piped = false;
    }
    segs
}

fn is_env_assign(tok: &str) -> bool {
    let Some((k, _)) = tok.split_once('=') else { return false };
    !k.is_empty()
        && k.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn strip_wrappers(toks: &[String]) -> Option<(String, &[String])> {
    let mut i = 0;
    while i < toks.len() && (matches!(toks[i].as_str(), "export" | "local") || is_env_assign(&toks[i])) {
        i += 1;
    }
    while i < toks.len() && matches!(toks[i].to_ascii_lowercase().as_str(), "sudo" | "env" | "command" | "nohup" | "nice" | "time") {
        i += 1;
        while i < toks.len() && (toks[i].starts_with('-') || is_env_assign(&toks[i])) { i += 1; }
    }
    toks.get(i).map(|h| (h.to_ascii_lowercase(), &toks[i + 1..]))
}

fn has_word(hay: &str, word: &str) -> bool {
    let bytes = hay.as_bytes();
    let mut off = 0;
    while let Some(i) = hay[off..].find(word) {
        let (s, e) = (off + i, off + i + word.len());
        let left = s == 0 || !(bytes[s - 1].is_ascii_alphanumeric() || bytes[s - 1] == b'_');
        let right = e == bytes.len() || !(bytes[e].is_ascii_alphanumeric() || bytes[e] == b'_');
        if left && right { return true; }
        off = s + 1;
    }
    false
}

fn is_temp_path(p: &str) -> bool {
    let t = p.trim().trim_matches(&['"', '\''][..]);
    let low = t.to_ascii_lowercase();
    low.starts_with("/tmp/")
        || low.starts_with("/private/tmp/")
        || low.starts_with("/var/tmp/")
        || low.starts_with("$tmpdir/")
        || low.starts_with("${tmpdir}/")
}

fn redirect_targets(toks: &[String]) -> Vec<&str> {
    let (mut out, mut i) = (Vec::new(), 0);
    while i < toks.len() {
        let t = toks[i].as_str();
        if matches!(t, ">" | ">>" | "1>" | "1>>") {
            if let Some(next) = toks.get(i + 1) { out.push(next.as_str()); }
            i += 2;
            continue;
        }
        if let Some(r) = t.strip_prefix("1>>").or_else(|| t.strip_prefix("1>")).or_else(|| t.strip_prefix(">>")).or_else(|| t.strip_prefix('>')) {
            if !r.is_empty() && !r.starts_with('&') { out.push(r); }
        }
        i += 1;
    }
    out
}

fn has_swift_objc_gui_window_payload(src: &str) -> Option<&'static str> {
    let creates = ["NSWindow", "NSPanel", "NSAlert", "NSWindowController"].iter().any(|k| src.contains(k));
    if !creates { return None; }
    let shows = [
        "orderFront", "orderBack", "makeKeyAndOrderFront",
        "NSApp.activate", "NSApplication.shared.activate", "activate(ignoringOtherApps",
        "NSApplication.shared.run(", "NSApp.run(", "[NSApp run]",
        "app.run(", "application.run(", "runModal",
        "setActivationPolicy(.regular)", "NSApplicationActivationPolicyRegular",
    ].iter().any(|k| src.contains(k))
        || (src.contains("NSApplication.shared") && src.contains(".run("));
    shows.then_some("ad-hoc AppKit GUI window script (NSWindow/NSPanel/NSAlert + window show/run)")
}

fn has_python_gui_window_payload(src: &str) -> Option<&'static str> {
    let imports_appkit = ["AppKit", "Cocoa", "PyObjC"].iter().any(|k| src.contains(k));
    if imports_appkit {
        if let Some(why) = has_swift_objc_gui_window_payload(src) { return Some(why); }
        if (src.contains("NSWindow") || src.contains("NSPanel") || src.contains("NSAlert"))
            && (src.contains("orderFront") || src.contains("orderBack") || src.contains("makeKeyAndOrderFront") || src.contains("activateIgnoringOtherApps") || src.contains(".run("))
        {
            return Some("Python AppKit GUI window script");
        }
    }
    if (src.contains("tkinter") || src.contains("Tkinter")) && (src.contains("Tk(") || src.contains("mainloop(")) {
        return Some("Python tkinter GUI window script");
    }
    if (src.contains("QApplication") || src.contains("QMainWindow")) && (src.contains(".show(") || src.contains(".exec")) {
        return Some("Python Qt GUI window script");
    }
    if src.contains("webview.create_window") && src.contains("webview.start") {
        return Some("Python pywebview GUI window script");
    }
    None
}

fn has_headless_false(src: &str) -> bool {
    let low = src.to_ascii_lowercase();
    let bytes = low.as_bytes();
    let mut off = 0;
    while let Some(i) = low[off..].find("headless") {
        let s = off + i;
        let left_ok = s == 0 || !(bytes[s - 1].is_ascii_alphanumeric() || bytes[s - 1] == b'_');
        let mut p = s + "headless".len();
        if left_ok {
            while p < bytes.len() && bytes[p].is_ascii_whitespace() { p += 1; }
            if p < bytes.len() && matches!(bytes[p], b':' | b'=') {
                p += 1;
                while p < bytes.len() && bytes[p].is_ascii_whitespace() { p += 1; }
                if low[p..].starts_with("false") {
                    let end = p + 5;
                    if end == bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                        return true;
                    }
                }
            }
        }
        off = s + 1;
    }
    false
}

/// Inspects an AppleScript / JXA body for foreground activation, window creation, or System Events UI input.
pub fn check_osascript_body(body: &str) -> Option<&'static str> {
    let low = body.to_ascii_lowercase();
    if low.trim().is_empty() { return None; }
    let norm = low.split_whitespace().collect::<Vec<_>>().join(" ");
    if has_word(&norm, "to activate") || norm.contains(".activate()") {
        return Some("osascript foreground activation (`activate`)");
    }
    for line in low.lines() {
        let code = line.split("--").next().unwrap_or("");
        for clause in code.split(';') {
            if clause.trim() == "activate" {
                return Some("osascript foreground activation (`activate`)");
            }
        }
    }
    if (norm.contains("set frontmost") && norm.contains("to true")) || norm.contains("frontmost = true") {
        return Some("osascript foreground focus (`set frontmost to true`)");
    }
    if norm.contains("set visible") && norm.contains("to true") {
        return Some("osascript showing app/window (`set visible to true`)");
    }
    if ["make new window", "make new document", "make new browser window", "display dialog", "display alert", "choose file", "choose folder", "choose from list"]
        .iter()
        .any(|p| norm.contains(p))
    {
        return Some("osascript creating visible window or modal dialog");
    }
    let creates_apple_item = (norm.contains("calendar") && (norm.contains("make new event") || norm.contains(".event(")))
        || (norm.contains("reminders") && (norm.contains("make new reminder") || norm.contains(".reminder(")));
    if creates_apple_item && !norm.contains("[hive]") {
        return Some("raw osascript Calendar/Reminders creation missing `[Hive]` prefix — use `mac_apple` (`create_event`/`create_reminder`) instead");
    }
    if norm.contains("system events")
        && (has_word(&norm, "keystroke")
            || norm.contains("key code")
            || has_word(&norm, "click")
            || norm.contains("axpress")
            || norm.contains("axraise")
            || (norm.contains("set focused") && norm.contains("to true")))
    {
        return Some("osascript System Events foreground keystroke/click");
    }
    None
}

fn check_open_segment(rest: &[String]) -> Option<&'static str> {
    let (mut has_bg, mut has_hide, mut has_help, mut has_target, mut skip_val) = (false, false, false, false, false);
    for tok in rest {
        if skip_val { skip_val = false; continue; }
        if tok == "--args" { break; }
        if tok == "--" { has_target = true; break; }
        if tok == "--help" { has_help = true; continue; }
        if tok == "--background" { has_bg = true; continue; }
        if tok == "--hide" { has_hide = true; continue; }
        if tok == "--reveal" { has_target = true; continue; }
        if matches!(tok.as_str(), "--env" | "--stdin" | "--stdout" | "--stderr") { skip_val = true; continue; }
        if tok.starts_with('-') && !tok.starts_with("--") && tok.len() > 1 {
            let flags = &tok[1..];
            if flags.contains('g') { has_bg = true; }
            if flags.contains('j') { has_hide = true; }
            if flags.chars().any(|c| matches!(c, 'a' | 'b' | 'e' | 't' | 'f' | 'R')) { has_target = true; }
            if flags.ends_with('a') || flags.ends_with('b') || flags.ends_with('h') || flags.ends_with('o') { skip_val = true; }
            continue;
        }
        if !tok.starts_with('-') && !tok.trim().is_empty() { has_target = true; }
    }
    if has_help || !has_target || (has_bg && has_hide) { None }
    else { Some("foreground macOS `open` command without `-g -j`") }
}

fn is_readonly_head(base: &str) -> bool {
    matches!(
        base,
        "rg" | "grep" | "egrep" | "fgrep" | "git" | "gh" | "ps" | "lsof" | "log"
            | "codesign" | "plutil" | "defaults" | "ls" | "find" | "head" | "tail" | "wc"
            | "stat" | "file" | "which" | "type" | "echo" | "printf" | "sed" | "awk"
            | "diff" | "cut" | "sort" | "uniq" | "tr" | "jq" | "mdls" | "otool" | "nm"
            | "strings" | "spctl" | "xattr" | "xcode-select" | "sw_vers" | "uname"
            | "whoami" | "id" | "env" | "printenv" | "pwd" | "cd" | "true" | "false"
            | "test" | "["
    )
}

fn read_small_file(path: &str) -> Option<String> {
    let p = Path::new(path.trim().trim_matches(&['"', '\''][..]));
    let meta = std::fs::metadata(p).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 { return None; }
    std::fs::read_to_string(p).ok()
}

fn collect_flag_values(rest: &[String], flag: &str) -> String {
    let (mut out, mut i) = (String::new(), 0);
    while i < rest.len() {
        if rest[i] == flag {
            if let Some(v) = rest.get(i + 1) {
                if !out.is_empty() { out.push('\n'); }
                out.push_str(v);
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn check_cmd_inner(cmd: &str, read_local_files: bool, depth: u8) -> Option<String> {
    if cmd.trim().is_empty() || depth > 3 { return None; }
    if super::guards::is_hive_restart_shell(cmd).is_some() { return None; }
    let segs = parse_shell_cmds(cmd);
    if segs.is_empty() { return None; }

    let has_exec_binary = segs.iter().any(|s| {
        strip_wrappers(&s.toks).is_some_and(|(h, _)| {
            is_temp_path(&h) || h.starts_with("./")
        })
    });
    let mut all_heredocs = String::new();
    for s in &segs {
        if !s.heredoc.is_empty() {
            all_heredocs.push_str(&s.heredoc);
            all_heredocs.push('\n');
        }
    }

    for (idx, seg) in segs.iter().enumerate() {
        let Some((head_low, rest)) = strip_wrappers(&seg.toks) else { continue };
        let base = head_low.rsplit('/').next().unwrap_or(&head_low);

        // Unwrap `sh -c '...'`, `bash -lc '...'`, `zsh -c '...'`.
        if matches!(base, "sh" | "bash" | "zsh") {
            let mut i = 0;
            while i < rest.len() {
                let t = rest[i].as_str();
                let is_c = t == "-c" || (t.starts_with('-') && !t.starts_with("--") && t.len() > 1 && t[1..].chars().all(|c| matches!(c, 'l' | 'e' | 'u' | 'x' | 'c')) && t.contains('c'));
                if is_c {
                    if let Some(inner) = rest.get(i + 1) {
                        if let Some(err) = check_cmd_inner(inner, read_local_files, depth + 1) { return Some(err); }
                    }
                    break;
                }
                if !t.starts_with('-') { break; }
                i += 1;
            }
        }

        // Category (b): foreground `open` and `qlmanage -p`.
        if base == "open" {
            if let Some(why) = check_open_segment(rest) { return Some(block_msg(why)); }
            continue;
        }
        if base == "qlmanage" && rest.iter().any(|t| t == "-p") {
            return Some(block_msg("Quick Look preview window (`qlmanage -p`)"));
        }

        // Category (c): `osascript` foreground / window / System Events.
        if base == "osascript" {
            let mut body = collect_flag_values(rest, "-e");
            if !seg.heredoc.is_empty() { body.push('\n'); body.push_str(&seg.heredoc); }
            if seg.piped_from_prev && idx > 0 {
                if let Some((ph, prest)) = strip_wrappers(&segs[idx - 1].toks) {
                    let pbase = ph.rsplit('/').next().unwrap_or(&ph);
                    if matches!(pbase, "echo" | "printf") {
                        for a in prest.iter().filter(|a| !a.starts_with('-')) { body.push('\n'); body.push_str(a); }
                    } else if pbase == "cat" && !segs[idx - 1].heredoc.is_empty() {
                        body.push('\n'); body.push_str(&segs[idx - 1].heredoc);
                    }
                }
            }
            if read_local_files {
                let mut skip = false;
                for tok in rest {
                    if skip { skip = false; continue; }
                    if matches!(tok.as_str(), "-e" | "-l" | "-s") { skip = true; continue; }
                    if !tok.starts_with('-') {
                        if let Some(fc) = read_small_file(tok) { body.push('\n'); body.push_str(&fc); }
                    }
                }
            }
            if let Some(why) = check_osascript_body(&body) { return Some(block_msg(why)); }
            continue;
        }

        // Writing an ad-hoc GUI script or headed browser script directly into /tmp/ via heredoc/redirect.
        let redirs = redirect_targets(&seg.toks);
        let writes_temp = redirs.iter().any(|t| is_temp_path(t))
            || (base == "tee" && rest.iter().any(|t| is_temp_path(t)));
        if writes_temp {
            let mut payload = seg.heredoc.clone();
            if matches!(base, "echo" | "printf") {
                for a in rest.iter().filter(|a| !a.starts_with('-') && !a.starts_with('>')) {
                    payload.push('\n'); payload.push_str(a);
                }
            }
            if let Some(why) = has_swift_objc_gui_window_payload(&payload).or_else(|| has_python_gui_window_payload(&payload)) {
                return Some(block_msg(why));
            }
            if has_headless_false(&payload) {
                return Some(block_msg("headed browser script (`headless: false` / `headless=False`)"));
            }
        }

        if is_readonly_head(base) || (base == "cat" && !writes_temp && seg.heredoc.is_empty()) {
            continue;
        }

        // Category (d): headed browser flags/runners (`--headed`, `cypress open`, `headless: false` / `headless=False`).
        if rest.iter().any(|t| t == "--headed") {
            return Some(block_msg("headed browser launch (`--headed`)"));
        }
        if (base == "cypress" && rest.first().map(String::as_str) == Some("open"))
            || (matches!(base, "npx" | "pnpm" | "yarn" | "bunx")
                && rest.windows(2).any(|w| w[0] == "cypress" && w[1] == "open"))
        {
            return Some(block_msg("headed browser runner (`cypress open`)"));
        }

        // Category (a): Swift / ObjC / Python GUI script execution & headed browser inline config.
        let is_swift_typecheck = base == "swiftc"
            && rest.iter().any(|t| matches!(t.as_str(), "-typecheck" | "-fsyntax-only" | "-parse" | "-dump-ast"));
        let is_compile_only = is_swift_typecheck
            || (base == "swiftc" && rest.iter().any(|t| matches!(t.as_str(), "-c" | "-emit-object")))
            || (matches!(base, "clang" | "cc" | "gcc" | "g++") && rest.iter().any(|t| matches!(t.as_str(), "-c" | "-fsyntax-only" | "-E")));
        let is_swift_pkg_cmd = base == "swift"
            && rest.first().is_some_and(|t| matches!(t.as_str(), "test" | "build" | "package" | "--version" | "-version" | "--help"));

        if (base == "swift" && !is_swift_pkg_cmd)
            || ((base == "swiftc" || matches!(base, "clang" | "cc" | "gcc" | "g++")) && !is_compile_only)
        {
            let compiles_temp = rest.iter().any(|t| is_temp_path(t));
            let runs_code = base == "swift" || has_exec_binary || compiles_temp;
            if runs_code {
                let mut src = collect_flag_values(rest, "-e");
                if !all_heredocs.is_empty() { src.push('\n'); src.push_str(&all_heredocs); }
                if read_local_files {
                    for tok in rest {
                        let tl = tok.to_ascii_lowercase();
                        if !tok.starts_with('-') && (tl.ends_with(".swift") || tl.ends_with(".m") || tl.ends_with(".mm")) {
                            if let Some(fc) = read_small_file(tok) { src.push('\n'); src.push_str(&fc); }
                        }
                    }
                }
                if let Some(why) = has_swift_objc_gui_window_payload(&src) {
                    return Some(block_msg(why));
                }
            }
        }

        if matches!(base, "python" | "python3") {
            let mut src = collect_flag_values(rest, "-c");
            if !seg.heredoc.is_empty() { src.push('\n'); src.push_str(&seg.heredoc); }
            if read_local_files {
                for tok in rest {
                    if !tok.starts_with('-') && tok.to_ascii_lowercase().ends_with(".py") {
                        if let Some(fc) = read_small_file(tok) { src.push('\n'); src.push_str(&fc); }
                    }
                }
            }
            if let Some(why) = has_python_gui_window_payload(&src) {
                return Some(block_msg(why));
            }
            if src.contains("/tmp/") && has_swift_objc_gui_window_payload(&src).is_some() {
                return Some(block_msg("Python writing ad-hoc AppKit GUI window script to /tmp"));
            }
            if has_headless_false(&src) {
                return Some(block_msg("headed browser launch (`headless=False`)"));
            }
        }

        if matches!(base, "node" | "npx" | "bun" | "deno" | "tsx" | "ts-node" | "playwright" | "pytest") {
            let mut src = collect_flag_values(rest, "-e");
            let eval2 = collect_flag_values(rest, "--eval");
            if !eval2.is_empty() { src.push('\n'); src.push_str(&eval2); }
            if !seg.heredoc.is_empty() { src.push('\n'); src.push_str(&seg.heredoc); }
            if read_local_files {
                for tok in rest {
                    let tl = tok.to_ascii_lowercase();
                    if !tok.starts_with('-') && (tl.ends_with(".js") || tl.ends_with(".mjs") || tl.ends_with(".cjs") || tl.ends_with(".ts")) {
                        if let Some(fc) = read_small_file(tok) { src.push('\n'); src.push_str(&fc); }
                    }
                }
            }
            if has_headless_false(&src) {
                return Some(block_msg("headed browser launch (`headless: false`)"));
            }
        }
    }
    None
}

/// Server-side / remote guard for `mac_shell` commands (does not touch local filesystem).
pub fn check_mac_background_window_cmd(cmd: &str) -> Option<String> {
    check_cmd_inner(cmd, false, 0)
}

/// Local macOS guard for `PreToolUse` harness and the Mac node (also inspects local script files on disk).
pub fn check_mac_background_window_cmd_local(cmd: &str) -> Option<String> {
    check_cmd_inner(cmd, true, 0)
}

/// Guard for `mac_apple` arguments — allows all headless EventKit actions while blocking any AppleScript/osascript foregrounding.
pub fn check_mac_apple_foreground(args: &Value) -> Option<String> {
    let act = args["action"].as_str().unwrap_or("").trim().to_ascii_lowercase();
    for k in ["script", "applescript", "code", "command"] {
        if let Some(s) = args[k].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(why) = check_osascript_body(s) {
                return Some(block_msg(why));
            }
        }
    }
    if act == "activate" {
        return Some(block_msg("mac_apple foreground activation"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn blocks_repro_swift_open_osascript_and_headed_browser_launches() {
        let repro = r#"cat << 'EOF' > /tmp/wk_repro2.swift
import AppKit
import WebKit
let app = NSApplication.shared
let win = NSWindow(contentRect: NSRect(x: -2000, y: -2000, width: 640, height: 480), styleMask: [.titled], backing: .buffered, defer: false)
win.orderBack(nil)
app.run()
EOF
swiftc /tmp/wk_repro2.swift -framework AppKit -framework WebKit -o /tmp/wk_repro2 && /tmp/wk_repro2"#;
        for bad in [
            repro,
            "cat <<'EOF' > /tmp/repro.swift\nimport AppKit\nlet w = NSWindow()\nw.makeKeyAndOrderFront(nil)\nNSApplication.shared.run()\nEOF",
            "swift -e 'import AppKit; let w = NSWindow(); w.makeKeyAndOrderFront(nil); NSApplication.shared.run()'",
            "swift -e 'import AppKit; let a = NSAlert(); a.runModal()'",
            "python3 -c 'import AppKit; w = AppKit.NSWindow.alloc(); w.orderFrontRegardless(); AppKit.NSApp.run()'",
            "python3 -c 'import tkinter as tk; tk.Tk().mainloop()'",
            "open -a Safari",
            "open -g -a Safari",
            "open https://example.com",
            "open /tmp/demo.mp4",
            "open /tmp/page.html",
            "open /tmp/shot.png",
            "open /Applications/Notes.app",
            "bash -c 'open -a Safari'",
            "env FOO=1 open -a Safari",
            "qlmanage -p /tmp/shot.png",
            "osascript -e 'tell application \"Safari\" to activate'",
            "osascript -e 'tell application \"System Events\" to set frontmost of process \"Safari\" to true'",
            "osascript -e 'tell application \"Safari\" to make new window'",
            "osascript -e 'tell application \"System Events\" to keystroke \"k\" using command down'",
            "osascript -e 'tell application \"Calendar\" to tell calendar \"Work\" to make new event with properties {summary:\"Standup\"}'",
            "osascript -e 'tell application \"Reminders\" to make new reminder with properties {name:\"Buy milk\"}'",
            "echo 'tell application \"Safari\" to activate' | osascript",
            "osascript <<< 'tell application \"Mail\" to activate'",
            "npx playwright test --headed",
            "node -e 'chromium.launch({ headless: false })'",
            "python3 -c 'p.chromium.launch(headless=False)'",
            "npx cypress open",
        ] {
            let err = check_mac_background_window_cmd(bad);
            assert!(err.as_ref().is_some_and(|e| e.starts_with("Blocked background macOS window launch")), "expected block for: {bad}\ngot: {err:?}");
        }
        assert!(check_mac_apple_foreground(&json!({"action": "osascript", "script": "tell application \"Safari\" to activate"})).is_some());
        assert!(check_mac_apple_foreground(&json!({"action": "run_script", "applescript": "tell application \"System Events\" to keystroke \"a\""})).is_some());
    }

    #[test]
    fn allows_legitimate_background_mac_shell_and_eventkit_work() {
        for safe in [
            "git status && git diff",
            "git commit -m 'Block open -a Safari and NSWindow orderBack'",
            "rg \"NSWindow\" automation/desktop/mac/",
            "grep -rn 'makeKeyAndOrderFront' automation/desktop/mac/",
            "ps aux | grep Hive",
            "lsof -i :8790",
            "log show --last 5m --predicate 'process == \"HiveIDE\"'",
            "codesign -dv --verbose=4 /Applications/Hive.app",
            "plutil -lint Info.plist",
            "defaults read com.apple.dock",
            "swiftc -parse-as-library -typecheck automation/desktop/mac/*.swift",
            "swiftc -parse-as-library -target arm64-apple-macos13 -typecheck cloud/server/ServerApp.swift",
            "bash automation/desktop/chat.test.sh",
            "bash automation/desktop/chat_static.test.sh",
            "swift test",
            "swift build",
            "cargo test --workspace",
            "cargo clippy --workspace --all-targets -- -D dead_code",
            "node --test automation/browser/chat.test.cjs",
            "gh run list --limit 5",
            "osascript -e 'tell application \"Mail\" to get sender of every message of inbox'",
            "osascript -e 'tell application \"Calendar\" to get summary of events of calendar \"Work\"'",
            "osascript -e 'tell application \"Calendar\" to tell calendar \"Work\" to make new event with properties {summary:\"[Hive] Standup\"}'",
            "osascript -e 'tell application \"Reminders\" to make new reminder with properties {name:\"[Hive] Buy milk\"}'",
            "osascript -e 'tell application \"Notes\" to get name of every note'",
            "osascript -e 'tell application \"System Events\" to get name of first application process whose frontmost is true'",
            "open -g -j -a MyHelper",
            "open -gj /Applications/Helper.app",
            "open --background --hide -a Helper",
            "open -g -n /Applications/Hive.app --args --replace --background",
            "npx playwright test",
            "node -e 'chromium.launch({ headless: true })'",
            "python3 -c 'p.chromium.launch(headless=True)'",
            "python3 -c \"s = open('automation/desktop/mac/HiveIDE.swift').read(); assert 'NSWindow' in s and 'makeKeyAndOrderFront' in s\"",
            "cat <<'EOF' > automation/desktop/mac/NewPanel.swift\nimport AppKit\nfinal class NewPanel: NSPanel { func show() { makeKeyAndOrderFront(nil) } }\nEOF",
        ] {
            let err = check_mac_background_window_cmd(safe);
            assert!(err.is_none(), "false positive on safe command: {safe}\ngot: {err:?}");
        }
        assert!(check_mac_apple_foreground(&json!({"action": "list_reminders"})).is_none());
        assert!(check_mac_apple_foreground(&json!({"action": "create_event", "title": "Activate gym pass", "start": "2026-12-29T10:00:00Z", "end": "2026-12-29T11:00:00Z"})).is_none());
    }

    #[test]
    fn local_mode_inspects_existing_temp_swift_script_on_disk() {
        let p = std::env::temp_dir().join(format!("hive-wk-repro-{}.swift", std::process::id()));
        std::fs::write(&p, "import AppKit\nlet win = NSWindow()\nwin.orderBack(nil)\napp.run()\n").unwrap();
        let cmd = format!("swift '{}'", p.display());
        assert!(check_mac_background_window_cmd_local(&cmd).is_some());
        let ok_p = std::env::temp_dir().join(format!("hive-headless-{}.swift", std::process::id()));
        std::fs::write(&ok_p, "import Foundation\nprint(\"ok\")\n").unwrap();
        assert!(check_mac_background_window_cmd_local(&format!("swift '{}'", ok_p.display())).is_none());
        let _ = std::fs::remove_file(p);
        let _ = std::fs::remove_file(ok_p);
    }
}
