//! Command-level background macOS GUI window and `mac_apple` foregrounding guard entrypoints.

use super::detectors::{
    check_open_segment, check_osascript_body, has_headless_false, has_python_gui_window_payload,
    has_swift_objc_gui_window_payload,
};
use super::parse::{
    collect_flag_values, is_readonly_head, is_temp_path, parse_shell_cmds, read_small_file,
    redirect_targets, strip_wrappers,
};
use serde_json::Value;

const GUIDANCE: &str = "background agents must not pop visible windows or steal screen focus on the owner's Mac without an active `mac_take_over` lock. Use pure headless tests (`bash automation/desktop/chat.test.sh`, `swift test`, `cargo test`), `swiftc -parse-as-library -typecheck`, VM Xvfb `:99` headless browser testing, or background hidden `open -g -j` instead (or request `mac_take_over` if foreground UI control is truly required).";

fn block_msg(reason: &str) -> String {
    format!("Blocked background macOS window launch ({reason}): {GUIDANCE}")
}

fn check_cmd_inner(cmd: &str, read_local_files: bool, depth: u8) -> Option<String> {
    if cmd.trim().is_empty() || depth > 3 { return None; }
    if super::super::guards::is_hive_restart_shell(cmd).is_some() { return None; }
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
