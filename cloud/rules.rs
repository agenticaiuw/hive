//! Deterministic rule matching, shell/path guards, anti-bloat & bug-fix test gates, and intent audit.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

const RULE_TAG: &str = concat!("@hive-rule", ":R");

fn rule_when_obj(r: &Value) -> Option<serde_json::Map<String, Value>> {
    let raw = r["when_json"].as_str().unwrap_or("").trim();
    let w = if !raw.is_empty() { serde_json::from_str::<Value>(raw).unwrap_or(Value::Null) } else { r["when"].clone() };
    w.as_object().cloned()
}

pub fn format_rules_organized(rows: &[Value]) -> String {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for r in rows {
        if !r["code"].is_null() && !crate::str_val(&r["code"]).trim().is_empty() {
            continue;
        }
        let sc = crate::str_val(&r["scope"]);
        let label = match sc.trim() {
            "" => "global".into(),
            v => v.into(),
        };
        let line = format!("- R{} {}", r["id"], crate::str_val(&r["text"]));
        if let Some((_, list)) = groups.iter_mut().find(|(k, _)| k == &label) {
            list.push(line);
        } else {
            groups.push((label, vec![line]));
        }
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
    for part in split_top_level(g, '|') {
        if *budget == 0 { return false; }
        let part = part.trim();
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

pub fn is_jit_rule(r: &Value) -> bool {
    let Some(obj) = rule_when_obj(r) else { return false };
    let non_star = |k: &str| obj.get(k).and_then(Value::as_str).is_some_and(|v| !v.trim().is_empty() && v.trim() != "*");
    if non_star("path_glob") || non_star("tool_glob") || non_star("cmd_prefix") || non_star("domain") {
        return true;
    }
    obj.get("event").and_then(Value::as_str).is_some_and(|ev| {
        let parts: Vec<&str> = ev.split('|').map(str::trim).filter(|s| !s.is_empty()).collect();
        !parts.is_empty() && parts.iter().all(|e| matches!(e.to_ascii_lowercase().as_str(), "pre_tool" | "pretooluse" | "before_edit" | "before_tool" | "stop"))
    })
}

pub fn when_matches(r: &Value, event: &str, target_path: &str, prompt_low: &str) -> bool {
    let Some(obj) = rule_when_obj(r) else { return true };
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

pub fn match_jit_rules<'a>(rows: &'a [Value], target_path: &str, tool_name: &str, cmd: &str, domain: &str) -> Vec<&'a Value> {
    let (cmd_low, dom_low) = (cmd.trim().to_ascii_lowercase(), domain.trim().trim_start_matches("www.").to_ascii_lowercase());
    rows.iter().filter(|r| {
        if !r["code"].is_null() && !crate::str_val(&r["code"]).trim().is_empty() { return false; }
        if !crate::str_val(&r["check_cmd"]).trim().is_empty() { return false; }
        let Some(obj) = rule_when_obj(r) else { return false };
        let get = |k: &str| obj.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != "*");
        let (pg, tg, cp, dm) = (get("path_glob"), get("tool_glob"), get("cmd_prefix"), get("domain"));
        let has_ev = obj.get("event").and_then(Value::as_str).is_some_and(|ev| ev.split('|').any(|e| norm_event_eq(e, "before_edit")));
        if pg.is_none() && tg.is_none() && cp.is_none() && dm.is_none() && !has_ev { return false; }
        if let Some(g) = pg { if target_path.is_empty() || !glob_matches(g, target_path) { return false; } }
        if let Some(g) = tg { if tool_name.is_empty() || !glob_matches(g, tool_name) { return false; } }
        if let Some(p) = cp { if cmd_low.is_empty() || !p.split('|').any(|pre| !pre.trim().is_empty() && cmd_low.contains(&pre.trim().to_ascii_lowercase())) { return false; } }
        if let Some(d) = dm { if dom_low.is_empty() || !d.split('|').any(|h| { let h = h.trim().trim_start_matches("www.").to_ascii_lowercase(); !h.is_empty() && (dom_low == h || dom_low.ends_with(&format!(".{h}"))) }) { return false; } }
        true
    }).take(4).collect()
}

pub fn select_context_rules(rows: &[Value], event: &str, target_path: &str, prompt: &str, full: bool, max_chars: usize) -> (String, Vec<i64>) {
    const STOP: &[&str] = &[
        "about", "after", "again", "agent", "agents", "also", "always", "another", "back", "because", "been", "before",
        "being", "better", "build", "built", "change", "check", "code", "codebase", "could", "create", "current", "data",
        "delete", "doing", "done", "dont", "edit", "even", "every", "everything", "file", "files", "first", "from",
        "good", "have", "help", "here", "hive", "into", "issue", "just", "keep", "know", "like", "lines", "list",
        "local", "look", "make", "many", "maybe", "more", "most", "much", "must", "need", "needs", "never", "next",
        "only", "open", "other", "over", "owner", "page", "part", "please", "point", "problem", "project", "prompt",
        "prompts", "really", "remember", "remove", "right", "rule", "rules", "running", "same", "save", "saved",
        "send", "session", "should", "show", "since", "some", "something", "start", "still", "stop", "sure", "system",
        "take", "task", "tasks", "tell", "than", "that", "their", "them", "then", "there", "these", "they", "thing",
        "things", "think", "this", "those", "time", "today", "tool", "tools", "turn", "update", "used", "user", "using",
        "very", "want", "well", "were", "what", "when", "where", "which", "while", "will", "with", "work", "working",
        "would", "write", "your",
    ];
    let prompt_low = prompt.to_ascii_lowercase();
    let prose: Vec<&Value> = rows.iter().filter(|x| {
        (x["code"].is_null() || x["code"].as_str().is_some_and(str::is_empty))
            && x["check_cmd"].as_str().unwrap_or("").trim().is_empty()
            && x["noisy"].as_bool() != Some(true)
            && !is_jit_rule(x)
    }).collect();
    let jit_hidden = rows.iter().filter(|x| {
        (x["code"].is_null() || x["code"].as_str().is_some_and(str::is_empty))
            && x["check_cmd"].as_str().unwrap_or("").trim().is_empty()
            && is_jit_rule(x)
    }).count();
    let fmt = |r: &Value| {
        let sc = r["scope"].as_str().unwrap_or("").trim();
        if sc.is_empty() { format!("- R{} {}", r["id"], r["text"].as_str().unwrap_or("")) } else { format!("- R{} [{sc}] {}", r["id"], r["text"].as_str().unwrap_or("")) }
    };
    let rid = |r: &Value| r["id"].as_i64().unwrap_or(0);
    if !full {
        let pwords: Vec<String> = words_of(&prompt_low).into_iter().filter(|w| w.len() >= 4 && !STOP.contains(&w.as_str())).collect();
        let rule_words: Vec<(&Value, Vec<String>)> = prose.iter().copied()
            .filter(|r| when_matches(r, event, target_path, &prompt_low))
            .map(|r| {
                let hay = format!("{} {}", r["scope"].as_str().unwrap_or(""), r["text"].as_str().unwrap_or(""));
                let ws: Vec<String> = words_of(&hay).into_iter().filter(|w| w.len() >= 4 && !STOP.contains(&w.as_str())).collect();
                (r, ws)
            }).collect();
        let mut hits: Vec<(usize, i64, &Value)> = Vec::new();
        for (r, rws) in &rule_words {
            let explicit_kw = rule_when_obj(r).and_then(|o| o.get("keywords").and_then(Value::as_array).cloned()).is_some_and(|a| !a.is_empty());
            if explicit_kw {
                hits.push((100, rid(r), *r));
                continue;
            }
            let mut matched: Vec<&str> = Vec::new();
            for pw in &pwords {
                if !matched.contains(&pw.as_str()) && rws.iter().any(|rw| rw == pw || (pw.len() >= 6 && rw.len() >= 6 && (rw.starts_with(pw.as_str()) || pw.starts_with(rw.as_str())))) {
                    matched.push(pw.as_str());
                }
            }
            let rare_single = matched.len() == 1 && matched[0].len() >= 6 && rule_words.iter().filter(|(_, ws)| ws.iter().any(|w| w == matched[0])).count() <= 2;
            if matched.len() >= 2 || rare_single {
                hits.push((matched.len() * 10 + usize::from(rare_single), rid(r), *r));
            }
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let cap = max_chars.min(450);
        let (mut lines, mut ids, mut used) = (Vec::new(), Vec::new(), 0usize);
        for (_, id, r) in hits.into_iter().take(2) {
            let line = fmt(r);
            if used + line.len() + 1 > cap && !lines.is_empty() { break; }
            used += line.len() + 1;
            if id > 0 { ids.push(id); }
            lines.push(line);
        }
        return (lines.join("\n"), ids);
    }
    let standing: Vec<&Value> = prose.into_iter().filter(|r| when_matches(r, event, target_path, &prompt_low)).collect();
    let (mut scoped, mut global): (Vec<&Value>, Vec<&Value>) = standing.into_iter().partition(|r| !r["scope"].as_str().unwrap_or("").trim().is_empty());
    scoped.sort_by_key(|r| rid(r));
    global.sort_by_key(|r| rid(r));
    let (mut lines, mut ids, mut omitted) = (Vec::new(), Vec::new(), jit_hidden);
    let (sc_cap, gl_cap) = (max_chars * 3 / 5, max_chars - max_chars * 3 / 5);
    let mut pack = |items: Vec<&Value>, max_n: usize, cap: usize| {
        let (mut used, mut n) = (0usize, 0usize);
        for r in items {
            let line = fmt(r);
            if n >= max_n || (used + line.len() + 1 > cap && used > 0) { omitted += 1; continue; }
            used += line.len() + 1; n += 1;
            if rid(r) > 0 { ids.push(rid(r)); }
            lines.push(line);
        }
    };
    pack(scoped, 6, sc_cap);
    pack(global, 4, gl_cap);
    if omitted > 0 { lines.push(format!("(+{omitted} JIT/extra rules fire on matching files/tools or via get_rules)")); }
    (lines.join("\n"), ids)
}

pub fn is_protected_path(path: &str) -> bool {
    let norm = crate::normalize_rel_path(path);
    let base = norm.rsplit('/').next().unwrap_or("");
    base.eq_ignore_ascii_case("SPECS.md") || base.eq_ignore_ascii_case("AGENTS.md")
}

pub fn git_push_target(cmd: &str) -> Option<(bool, String)> {
    let joined = cmd.replace("\\\r\n", " ").replace("\\\n", " ");
    for seg in joined.split(&[';', '\n', '&', '|'][..]) {
        let raw_toks: Vec<&str> = seg.split_whitespace().map(|t| t.trim_matches(&['"', '\''][..])).filter(|t| !t.is_empty()).collect();
        let mut i = 0;
        while i < raw_toks.len() {
            let t = raw_toks[i].to_ascii_lowercase();
            if t == "sudo" || t == "env" || t.contains('=') { i += 1; continue; }
            break;
        }
        let Some(first) = raw_toks.get(i).map(|t| t.to_ascii_lowercase()) else { continue };
        if first != "git" && !first.ends_with("/git") { continue; }
        let mut j = i + 1;
        while j < raw_toks.len() {
            let t = raw_toks[j].to_ascii_lowercase();
            if matches!(t.as_str(), "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--config-env") { j += 2; continue; }
            if t.starts_with('-') { j += 1; continue; }
            break;
        }
        if !raw_toks.get(j).is_some_and(|t| t.eq_ignore_ascii_case("push")) { continue; }
        let rest = &raw_toks[j + 1..];
        if rest.iter().any(|t| matches!(t.to_ascii_lowercase().as_str(), "-n" | "--dry-run")) { continue; }
        let force = rest.iter().any(|t| {
            let l = t.to_ascii_lowercase();
            l == "--force" || l.starts_with("--force-") || (l.starts_with('-') && !l.starts_with("--") && l.contains('f'))
        });
        let target = rest.iter().filter(|t| !t.starts_with('-')).take(2).copied().collect::<Vec<_>>().join(" ");
        return Some((force, target));
    }
    None
}

pub fn is_destructive_shell(cmd: &str) -> Option<&'static str> {
    let joined = cmd.replace("\\\r\n", " ").replace("\\\n", " ");
    let norm = joined.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    for seg in joined.split(&[';', '\n', '&', '|'][..]) {
        let toks: Vec<String> = seg
            .split_whitespace()
            .map(|t| t.trim_matches(&['"', '\''][..]).to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        if let Some(rm_pos) = toks.iter().position(|t| t == "rm" || t.ends_with("/rm")) {
            let (mut has_r, mut has_f, mut dangerous_target, mut after_dd) = (false, false, false, false);
            for tok in &toks[rm_pos + 1..] {
                if !after_dd && tok == "--" { after_dd = true; continue; }
                if !after_dd && tok.starts_with('-') {
                    if tok == "--recursive" { has_r = true; }
                    else if tok == "--force" { has_f = true; }
                    else if !tok.starts_with("--") {
                        if tok.contains('r') { has_r = true; }
                        if tok.contains('f') { has_f = true; }
                    }
                    continue;
                }
                if tok == "/" || tok.starts_with('/') || tok == "~" || tok.starts_with("~/")
                    || tok == ".." || tok.starts_with("../") || tok == "$home" || tok.starts_with("$home/")
                {
                    dangerous_target = true;
                }
            }
            if has_r && has_f && dangerous_target { return Some("destructive rm -rf"); }
        }
    }
    if git_push_target(cmd).is_some_and(|(force, _)| force) { return Some("force git push"); }
    if norm.contains("drop table") || norm.contains("drop database") { return Some("destructive SQL drop"); }
    None
}

fn has_word(hay: &str, word: &str) -> bool {
    let bytes = hay.as_bytes();
    let mut off = 0;
    while let Some(i) = hay[off..].find(word) {
        let s = off + i;
        let e = s + word.len();
        let left_ok = s == 0 || !bytes[s - 1].is_ascii_alphanumeric();
        let right_ok = e == bytes.len() || !bytes[e].is_ascii_alphanumeric();
        if left_ok && right_ok { return true; }
        off = s + 1;
    }
    false
}

// @hive-rule:R4
pub fn is_one_way_shell(cmd: &str) -> Option<&'static str> {
    let joined = cmd.replace("\\\r\n", " ").replace("\\\n", " ");
    let norm = joined.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    for key in ["anthropic_api_key=", "openai_api_key=", "gemini_api_key=", "xai_api_key="] {
        if let Some(i) = norm.find(key) {
            let rest = norm[i + key.len()..].trim_start_matches(['"', '\'']);
            if !rest.is_empty() && !rest.starts_with([' ', ';', '"', '\'']) {
                return Some("paid LLM API key invocation (use CLI subscription login instead, or ask owner explicitly)");
            }
        }
    }
    let is_http_call = ["curl ", "wget ", "http ", "fetch(", "fetch (", "urllib", "requests."].iter().any(|k| norm.contains(k));
    if is_http_call && ["api.anthropic.com/v1", "api.openai.com/v1", "generativelanguage.googleapis.com", "api.x.ai/v1"].iter().any(|h| norm.contains(h)) {
        return Some("direct paid LLM HTTP API call (use CLI subscription login instead, or ask owner explicitly)");
    }
    if ["oci compute instance launch", "aws ec2 run-instances", "gcloud compute instances create"].iter().any(|k| norm.contains(k)) {
        return Some("paid cloud VM creation (requires explicit owner approval)");
    }
    let kills_hive = ((norm.contains("killall ") || norm.contains("pkill "))
        && (norm.contains("hiveide") || norm.contains(" hive") || norm.contains("/hive.app")))
        || (norm.contains("osascript") && norm.contains("quit") && norm.contains("hive"));
    let relaunches_hive = norm.contains("/applications/hive.app") && norm.contains("open ");
    if kills_hive && !relaunches_hive {
        return Some("killing Hive.app without an approved swap/relaunch (ask owner first, or swap + reopen /Applications/Hive.app in one flow)");
    }
    if norm.contains("/applications/hive.app")
        && ["cp ", "mv ", "ditto ", "rsync "].iter().any(|k| norm.contains(k))
        && !norm.contains("package.sh mac-install")
    {
        return Some("raw overwrite of /Applications/Hive.app (use `sh automation/desktop/package.sh mac-install` so notarization & Safari extension stay intact)");
    }
    let osa_send = norm.contains("osascript")
        && (norm.contains("messages") || norm.contains("mail"))
        && (has_word(&norm, "send") || norm.contains("make new outgoing message"));
    if osa_send || has_word(&norm, "sendmail") || has_word(&norm, "msmtp") || has_word(&norm, "mailx") {
        return Some("outbound email/message send (requires owner confirmation and must clearly attribute the agent, never impersonate the owner)");
    }
    None
}

pub fn is_verify_command(cmd: &str) -> bool {
    const VERIFY_CMDS: &[&str] = &[
        "cargo test", "cargo clippy", "swiftc", "chat.test.sh", "node --test", "npm test", "pytest",
        "go test", "dotnet test", "jest", "vitest", "privacy.test.mjs", "browser.test.cjs",
        "chat.test.cjs", "browser_verify", "browser_read", "browser_screenshot", "mac_screenshot",
        "lake build", "lake test", "lake env lean", "lean",
    ];
    cmd.split(&[';', '\n', '&', '|'][..]).any(|seg| {
        let s = seg.trim().to_ascii_lowercase();
        if s.is_empty() || s.starts_with("echo ") || s.starts_with("printf ") || s.starts_with('#') {
            return false;
        }
        VERIFY_CMDS.iter().any(|k| s == *k || s.starts_with(&format!("{k} ")) || s.contains(&format!("/{k}")) || s.starts_with(&format!("bash {k}")) || s.starts_with(&format!("sh {k}")))
            || ((s.starts_with("python3 ") || s.starts_with("python "))
                && (s.contains("-m unittest") || s.split_whitespace().any(|w| w.ends_with(".py") && (w.contains("test") || w.contains("check")))))
    })
}

pub fn run_check_cmd(cmd: &str, cwd: &Path, timeout_secs: u64) -> Result<(), String> {
    let mut c = if cfg!(windows) {
        let mut p = Command::new("cmd"); p.args(["/C", cmd]); p
    } else {
        let mut p = Command::new("sh"); p.args(["-c", cmd]); p
    };
    c.current_dir(cwd);
    let (ok, out, err) = crate::run_timed_cmd(c, timeout_secs).map_err(|e| format!("check_cmd {e}"))?;
    if ok { return Ok(()); }
    let msg = if !err.trim().is_empty() { err } else { out };
    Err(msg.trim().chars().take(400).collect())
}

fn is_skipped_rel(rel: &str) -> bool {
    let low = rel.to_ascii_lowercase();
    low.is_empty() || low.ends_with(".lock") || low.ends_with("-lock.json") || low.contains(".min.") || low.starts_with(".hive/")
}

pub fn is_source_file(rel: &str) -> bool {
    if is_skipped_rel(rel) {
        return false;
    }
    let low = rel.trim().to_ascii_lowercase();
    const EXTS: &[&str] = &[
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs",
        ".py", ".swift", ".cs", ".go", ".java", ".kt",
        ".c", ".cpp", ".h", ".hpp",
    ];
    EXTS.iter().any(|ext| low.ends_with(ext))
}

pub fn is_bugfix_message(msg: &str) -> bool {
    let low = msg.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    if let Some((head, _)) = low.split_once(':') {
        let kind = head.split('(').next().unwrap_or("").trim();
        if !head.contains(char::is_whitespace) && matches!(kind, "docs" | "test" | "style") {
            return false;
        }
    }
    const TOKENS: &[&str] = &[
        "fix", "fixes", "fixed", "bug", "bugfix", "regression",
        "crash", "panic", "deadlock", "race", "leak", "hotfix",
    ];
    low.split(|c: char| !c.is_alphanumeric()).any(|w| !w.is_empty() && TOKENS.contains(&w))
}

fn is_test_path(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    low.contains("test") || low.contains("spec") || low.contains("benches/")
}

fn has_test_marker(line: &str) -> bool {
    const MARKERS: &[&str] = &[
        "#[test]", "proptest!", "#[cfg(test)]", "def test_", "func Test",
        "test(", "it(", "describe(", "XCTAssert", "[Fact]", "[Theory]",
        "assert!", "assert_eq!", "assert_ne!", "prop_assert",
    ];
    MARKERS.iter().any(|&m| {
        let starts_alnum = m.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric);
        line.match_indices(m).any(|(idx, _)| {
            !starts_alnum
                || idx == 0
                || (!line.as_bytes()[idx - 1].is_ascii_alphanumeric() && line.as_bytes()[idx - 1] != b'_')
        })
    })
}

fn read_text_file(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 512 * 1024 { return None; }
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(1024).any(|&b| b == 0) { return None; }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn tracked_text_files(folder: &str) -> Vec<(String, String)> {
    if folder.trim().is_empty() || !Path::new(folder).is_dir() { return vec![]; }
    let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "-z"]).output() else { return vec![] };
    if !o.status.success() { return vec![]; }
    let mut out = Vec::new();
    for raw in o.stdout.split(|&b| b == 0) {
        let rel = String::from_utf8_lossy(raw).into_owned();
        if is_skipped_rel(&rel) { continue; }
        if let Some(txt) = read_text_file(&Path::new(folder).join(&rel)) {
            out.push((rel, txt));
        }
    }
    out
}

fn has_dead_code_allow(line: &str) -> bool {
    let code = line.trim_start().split("//").next().unwrap_or("");
    code.contains("#[") && code.contains("allow(") && code.contains(concat!("dead_", "code"))
}

fn suppression_hack_kind(rel: &str, line: &str) -> Option<&'static str> {
    let low = rel.trim().to_ascii_lowercase();
    if low.ends_with(".rs") {
        if has_dead_code_allow(line) { return Some("dead-code suppression attribute"); }
    } else if [".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".html", ".vue", ".svelte"].iter().any(|e| low.ends_with(e)) {
        if [concat!("eslint", "-disable"), concat!("@ts", "-ignore"), concat!("@ts", "-nocheck")].iter().any(|p| line.contains(p)) {
            return Some("lint/type suppression comment");
        }
    } else if low.ends_with(".py") && (line.contains(concat!("# type:", " ignore")) || line.contains(concat!("# ", "noqa"))) {
        return Some("lint/type suppression comment");
    }
    None
}

fn scan_diff_added_lines(folder: &str, diff_args: &[&str], mut pred: impl FnMut(&str, &str) -> bool) -> Option<String> {
    let o = Command::new("git").args(["-C", folder, "diff", "-U0"]).args(diff_args).output().ok()?;
    if !o.status.success() { return None; }
    let mut cur = String::new();
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        if let Some(p) = line.strip_prefix("+++ b/") {
            cur = p.to_string();
        } else if line.starts_with("+++ ") {
            cur.clear();
        } else if let Some(added) = line.strip_prefix('+').filter(|_| !line.starts_with("+++ ")) {
            if !cur.is_empty() && !is_skipped_rel(&cur) && pred(&cur, added) {
                return Some(cur);
            }
        }
    }
    None
}

fn diff_suppression_file(folder: &str, diff_args: &[&str]) -> Option<(String, &'static str)> {
    let mut hit = None;
    let file = scan_diff_added_lines(folder, diff_args, |rel, line| {
        if let Some(kind) = suppression_hack_kind(rel, line) {
            hit = Some(kind);
            true
        } else {
            false
        }
    })?;
    hit.map(|kind| (file, kind))
}

pub fn bugfix_test_gate(folder: &str, commit_msg: &str, staged_only: bool, base_ref: &str) -> Option<String> {
    if folder.trim().is_empty() || !Path::new(folder).is_dir() || !is_bugfix_message(commit_msg) {
        return None;
    }
    let changed_files: Vec<String> = if staged_only {
        Command::new("git").args(["-C", folder, "diff", "--cached", "--name-only"]).output().ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
            .unwrap_or_default()
    } else {
        diff_files_from(folder, base_ref)
    };
    if !changed_files.iter().any(|f| is_source_file(f)) { return None; }
    if changed_files.iter().any(|f| is_test_path(f)) { return None; }
    let has_diff_test = if staged_only {
        scan_diff_added_lines(folder, &["--cached"], |rel, line| is_source_file(rel) && has_test_marker(line)).is_some()
    } else {
        let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() };
        let ref_ok = !ref_arg.starts_with('-')
            && Command::new("git").args(["-C", folder, "rev-parse", "--verify", "-q", ref_arg]).status().is_ok_and(|s| s.success());
        let diff_hit = if ref_ok {
            scan_diff_added_lines(folder, &[ref_arg], |rel, line| is_source_file(rel) && has_test_marker(line)).is_some()
        } else {
            scan_diff_added_lines(folder, &["--cached"], |rel, line| is_source_file(rel) && has_test_marker(line)).is_some()
                || scan_diff_added_lines(folder, &[], |rel, line| is_source_file(rel) && has_test_marker(line)).is_some()
        };
        diff_hit || Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output().ok().is_some_and(|o| {
            String::from_utf8_lossy(&o.stdout).lines().map(str::trim).take(200).any(|rel| {
                is_source_file(rel) && read_text_file(&Path::new(folder).join(rel)).is_some_and(|txt| txt.lines().any(has_test_marker))
            })
        })
    };
    if has_diff_test { return None; }
    Some("Blocked by Hive bug-fix test gate: bug-fix changes to source code must include a regression or property test proving the bug cannot return. Add a focused test (prefer a property/invariant test) and re-run verification.".into())
}

fn git_numstat_source(folder: &str, args: &[&str]) -> Option<(usize, usize)> {
    let o = Command::new("git").arg("-C").arg(folder).args(args).output().ok()?;
    if !o.status.success() { return None; }
    let (mut add, mut del) = (0usize, 0usize);
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        let mut cols = line.split('\t');
        let (Some(a), Some(d), Some(path)) = (cols.next(), cols.next(), cols.next()) else { continue };
        if is_skipped_rel(path) { continue; }
        add += a.parse::<usize>().unwrap_or(0);
        del += d.parse::<usize>().unwrap_or(0);
    }
    Some((add, del))
}

fn is_established_repo(folder: &str) -> bool {
    let Ok(o) = Command::new("git").args(["-C", folder, "rev-list", "--count", "HEAD"]).output() else { return false };
    o.status.success() && String::from_utf8_lossy(&o.stdout).trim().parse::<usize>().unwrap_or(0) >= 3
}

fn is_over_budget(added: usize, deleted: usize, established: bool) -> bool {
    if established { added > 250 && added > deleted.saturating_mul(3) } else { added > 350 && added > deleted.saturating_mul(4) }
}

pub fn bloat_report_staged(folder: &str) -> Option<String> {
    if folder.trim().is_empty() { return None; }
    if let Some((file, kind)) = diff_suppression_file(folder, &["--cached"]) {
        return Some(format!("Anti-bloat guard: staged diff in `{file}` introduces a {kind}. Fix or delete unused items instead of suppressing warnings."));
    }
    let (added, deleted) = git_numstat_source(folder, &["diff", "--cached", "--numstat"]).unwrap_or((0, 0));
    if is_over_budget(added, deleted, is_established_repo(folder)) {
        return Some(format!("Anti-bloat guard: +{added} / -{deleted} staged source lines. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests before committing."));
    }
    None
}

pub fn bloat_report_from(folder: &str, base_ref: &str, incoming_net: usize, target_file: &str) -> Option<String> {
    if folder.trim().is_empty() { return None; }
    // Hard monolith ceiling: refuse adding net lines to any source file that would exceed 1,500 LOC.
    if incoming_net > 0 && !target_file.trim().is_empty() && !is_skipped_rel(target_file) && !target_file.to_ascii_lowercase().ends_with(".md") {
        let p = if Path::new(target_file).is_absolute() { PathBuf::from(target_file) } else { Path::new(folder).join(target_file) };
        if let Some(txt) = read_text_file(&p) {
            let cur = txt.lines().count();
            if cur + incoming_net > 1500 {
                return Some(format!("Anti-bloat guard: `{target_file}` would grow to {} lines (limit 1,500). Split along a natural module seam or delete code first.", cur + incoming_net));
            }
        }
    }
    let has_head = git_numstat_source(folder, &["diff", "HEAD", "--numstat"]);
    let (mut added, deleted) = has_head
        .or_else(|| git_numstat_source(folder, &["diff", "--cached", "--numstat"]))
        .unwrap_or((0, 0));
    let mut sup_hit = diff_suppression_file(folder, if has_head.is_some() { &["HEAD"] } else { &["--cached"] });
    let mut untracked_lines = 0usize;
    let mut biggest: Option<(String, usize)> = None;
    if let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() {
        for rel in String::from_utf8_lossy(&o.stdout).lines().take(200) {
            if is_skipped_rel(rel) { continue; }
            let Some(txt) = read_text_file(&Path::new(folder).join(rel)) else { continue };
            let lines = txt.lines().count();
            untracked_lines += lines;
            if biggest.as_ref().is_none_or(|(_, n)| lines > *n) { biggest = Some((rel.into(), lines)); }
            if sup_hit.is_none() {
                if let Some(kind) = txt.lines().find_map(|l| suppression_hack_kind(rel, l)) {
                    sup_hit = Some((rel.into(), kind));
                }
            }
        }
    }
    let br = base_ref.trim();
    if sup_hit.is_none() && !br.is_empty() && !br.starts_with('-') {
        sup_hit = diff_suppression_file(folder, &[br]);
    }
    added += untracked_lines + incoming_net;
    if let Some((file, kind)) = sup_hit {
        return Some(format!("Anti-bloat guard: `{file}` introduces a {kind}. Fix or delete unused items instead of suppressing warnings."));
    }
    let established = is_established_repo(folder);
    if is_over_budget(added, deleted, established) {
        let extra = biggest.filter(|(_, n)| *n > 200).map(|(f, n)| format!(" (largest new file `{f}`: {n} lines)")).unwrap_or_default();
        return Some(format!("Anti-bloat guard: +{added} / -{deleted} uncommitted source lines{extra}. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests."));
    }
    if !br.is_empty() && !br.starts_with('-') {
        if let Some((b_add, b_del)) = git_numstat_source(folder, &["diff", br, "--numstat"]) {
            let tot_add = b_add + untracked_lines + incoming_net;
            if is_over_budget(tot_add, b_del, established) {
                return Some(format!("Anti-bloat guard: cumulative session delta since {br} is +{tot_add} / -{b_del} source lines (splitting commits does not reset the budget). Delete/consolidate code before adding more."));
            }
        }
    }
    None
}

pub fn bloat_report(folder: &str) -> Option<String> {
    bloat_report_from(folder, "", 0, "")
}

fn extract_rule_tags(line: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find(RULE_TAG) {
        rest = &rest[i + RULE_TAG.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let boundary_ok = !rest.as_bytes().get(digits.len()).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
        if !digits.is_empty() && boundary_ok {
            if let Some(id) = digits.parse::<i64>().ok().filter(|&n| n > 0) {
                out.push(id);
            }
            rest = &rest[digits.len()..];
        }
    }
    out
}

pub fn extract_rule_citations(text: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = match (rest.find("[R"), rest.find("[r")) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    } {
        rest = &rest[i + 2..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && rest[digits.len()..].starts_with(']') {
            if let Some(id) = digits.parse::<i64>().ok().filter(|&n| n > 0) {
                if !out.contains(&id) { out.push(id); }
            }
            rest = &rest[digits.len() + 1..];
        }
    }
    out
}

fn scan_tracked(files: &[(String, String)], folder: &str, rules: &[Value]) -> (HashMap<i64, Vec<Value>>, Vec<Value>) {
    let mut refs_map: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut orphans = Vec::new();
    let active_ids: HashSet<i64> = rules.iter()
        .filter(|r| r["active"].as_i64().unwrap_or(1) != 0)
        .filter_map(|r| r["id"].as_i64().filter(|&id| id > 0))
        .collect();
    let inactive_ids: HashSet<i64> = rules.iter()
        .filter(|r| r["active"].as_i64() == Some(0))
        .filter_map(|r| r["id"].as_i64().filter(|&id| id > 0))
        .collect();
    let glob_rules: Vec<(i64, String)> = rules.iter()
        .filter(|r| r["active"].as_i64().unwrap_or(1) != 0)
        .filter_map(|r| {
            let id = r["id"].as_i64().filter(|&n| n > 0)?;
            let g = rule_when_obj(r)?.get("path_glob").and_then(Value::as_str).map(str::trim).filter(|g| !g.is_empty() && *g != "*")?.to_string();
            Some((id, g))
        })
        .collect();
    let mut glob_counts: HashMap<i64, usize> = HashMap::new();
    for (rel, txt) in files {
        if txt.contains(RULE_TAG) {
            for (idx, line) in txt.lines().enumerate() {
                for rid in extract_rule_tags(line) {
                    if active_ids.contains(&rid) {
                        refs_map.entry(rid).or_default().push(json!({"path": rel, "line": idx + 1, "kind": "tag"}));
                    } else {
                        let reason = if inactive_ids.contains(&rid) { "inactive rule" } else { "missing rule" };
                        orphans.push(json!({"rule_id": rid, "path": rel, "line": idx + 1, "reason": reason}));
                    }
                }
            }
        }
        for (rid, glob) in &glob_rules {
            let cnt = glob_counts.entry(*rid).or_insert(0);
            if *cnt < 8 && rule_glob_matches(glob, folder, rel) {
                refs_map.entry(*rid).or_default().push(json!({"path": rel, "line": 0, "kind": "glob"}));
                *cnt += 1;
            }
        }
    }
    (refs_map, orphans)
}

pub fn scan_rule_refs(folder: &str, rules: &[Value]) -> (HashMap<i64, Vec<Value>>, Vec<Value>) {
    let files = tracked_text_files(folder);
    scan_tracked(&files, folder, rules)
}

fn has_stale_marker(line: &str) -> bool {
    line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|w| matches!(w, "TODO" | "FIXME"))
}

pub fn intent_audit(folder: &str, rules: &[Value]) -> Vec<Value> {
    let files = tracked_text_files(folder);
    let (_, orphans) = scan_tracked(&files, folder, rules);
    let mut findings: Vec<Value> = orphans.into_iter().map(|o| {
        let rid = o["rule_id"].as_i64().unwrap_or(0);
        let reason = crate::str_val(&o["reason"]);
        json!({
            "kind": "orphan_rule_tag",
            "severity": "warn",
            "path": o["path"],
            "line": o["line"],
            "rule_id": rid,
            "reason": reason,
            "detail": format!("Dangling {RULE_TAG}{rid} tag ({reason})"),
        })
    }).collect();
    for (rel, txt) in &files {
        let loc = txt.lines().count();
        if loc > 2000 {
            findings.push(json!({
                "kind": "monolith",
                "severity": "info",
                "path": rel,
                "line": 0,
                "loc": loc,
                "detail": format!("Large file ({loc} LOC > 2000) — review for modular split"),
            }));
        }
        let is_spec = Path::new(rel).file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("SPECS.md") || n.eq_ignore_ascii_case("README.md"));
        for (idx, line) in txt.lines().enumerate() {
            if let Some(kind) = suppression_hack_kind(rel, line) {
                findings.push(json!({
                    "kind": "suppression_hack",
                    "severity": "warn",
                    "path": rel,
                    "line": idx + 1,
                    "detail": format!("Found {kind}; fix or delete unused code instead of suppressing"),
                }));
            }
            if is_spec && has_stale_marker(line) {
                findings.push(json!({
                    "kind": "stale_todo",
                    "severity": "info",
                    "path": rel,
                    "line": idx + 1,
                    "detail": format!("Stale marker in {rel}: {}", crate::short(line.trim(), 140)),
                }));
            }
        }
    }
    findings
}

const CODE_EXTS: &[&str] = &["rs", "swift", "cs", "ts", "tsx", "js", "jsx", "mjs", "svelte", "vue", "py", "go", "lean", "sql", "html", "css", "c", "cpp", "h", "java", "kt"];
const PROP_CUES: &[&str] = &["proptest!", "fast-check", "fast_check", "from hypothesis", "import hypothesis", "quickcheck!", "fscheck", "jqwik", "PROP_SEED"];

pub fn audit_plan(folder: &str, rules: &[Value]) -> Value {
    let files = tracked_text_files(folder);
    let findings = intent_audit(folder, rules);
    let (mut code_files, mut total_loc, mut test_files, mut has_prop) = (0usize, 0usize, 0usize, false);
    let (mut hotspots, mut style_spots): (Vec<(String, usize)>, Vec<(String, usize)>) = (Vec::new(), Vec::new());
    let mut dirs: std::collections::BTreeMap<String, (usize, usize)> = std::collections::BTreeMap::new();
    for (rel, txt) in &files {
        let low = rel.to_ascii_lowercase();
        let ext = Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let is_code = CODE_EXTS.contains(&ext.as_str());
        let is_test = low.contains("test") || low.contains("spec.") || low.contains(".spec.");
        if is_code {
            let loc = txt.lines().count();
            code_files += 1;
            total_loc += loc;
            let top = rel.split('/').next().filter(|s| rel.contains('/') && !s.is_empty()).unwrap_or("(root)").to_string();
            let e = dirs.entry(top).or_default();
            e.0 += 1;
            e.1 += loc;
            let is_fixture = low.contains("/fixtures/") || low.contains("/generated/") || low.contains("/migrations/");
            if is_test { test_files += 1; } else if loc > 400 && !is_fixture {
                if ext == "css" || ext == "sql" || ext == "html" { style_spots.push((rel.clone(), loc)); } else { hotspots.push((rel.clone(), loc)); }
            }
            if !has_prop && PROP_CUES.iter().any(|c| txt.contains(c)) { has_prop = true; }
        } else if is_test {
            test_files += 1;
        }
    }
    hotspots.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    style_spots.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if hotspots.len() < 5 { hotspots.extend(style_spots.into_iter().take(5 - hotspots.len())); }
    hotspots.truncate(5);
    let mut dir_list: Vec<(String, usize, usize)> = dirs.into_iter().map(|(d, (f, l))| (d, f, l)).collect();
    dir_list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    dir_list.truncate(6);
    let git_commits = Command::new("git").args(["-C", folder, "rev-list", "--count", "HEAD"]).output()
        .ok().filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<usize>().ok()).unwrap_or(0);
    let name = Path::new(folder).file_name().and_then(|n| n.to_str()).filter(|s| !s.is_empty()).unwrap_or("project").to_string();
    let spot_lbl = if hotspots.is_empty() { "No files over 400 LOC; scan for unused modules & duplicate helpers".into() }
        else { format!("Top hotspots: {}", hotspots.iter().take(3).map(|(p, l)| format!("{p} ({l} LOC)")).collect::<Vec<_>>().join(", ")) };
    let prop_lbl = format!(
        "{git_commits} git commits, {test_files} test file{}, {}",
        if test_files == 1 { "" } else { "s" },
        if has_prop { "property tests detected — expand invariants for uncovered bug classes" } else { "0 property-test suites — add randomized/state-machine invariant tests" }
    );
    let clean_lbl = if findings.is_empty() { "No dangling rule tags or suppression hacks detected".into() }
        else { format!("{} static finding{} (dangling rule tags, suppression hacks, or stale markers)", findings.len(), if findings.len() == 1 { "" } else { "s" }) };
    json!({
        "folder": folder, "name": name, "code_files": code_files, "total_loc": total_loc,
        "test_files": test_files, "has_property_tests": has_prop, "git_commits": git_commits,
        "dirs": dir_list.iter().map(|(d, f, l)| json!({"dir": d, "files": f, "loc": l})).collect::<Vec<_>>(),
        "hotspots": hotspots.iter().map(|(p, l)| json!({"path": p, "loc": l})).collect::<Vec<_>>(),
        "findings_total": findings.len(),
        "findings": findings.into_iter().take(40).collect::<Vec<_>>(),
        "steps": [
            {"id": "security_invariants", "title": "Verify authorization, input validation & state invariants", "detail": "Review every backend & frontend handler for missing access checks, unescaped HTML rendering, unparameterized queries, untrusted URL/path handling, and broken state invariants (file:line repros)", "enabled": true},
            {"id": "property_tests", "title": "Mine git history & add randomized property tests", "detail": prop_lbl, "enabled": true},
            {"id": "perf_bottlenecks", "title": "Find hot-path performance & query bottlenecks", "detail": "Hunt N+1 loops, serial await waterfalls, unbounded scans, missing indexes, and heavy allocations across backend & frontend", "enabled": true},
            {"id": "dead_code", "title": "Purge AI slop, dead code, bloat & duplicate logic", "detail": spot_lbl, "enabled": true},
            {"id": "intent_cleanup", "title": "Clean suppressions, dangling rule tags & stale markers", "detail": clean_lbl, "enabled": true},
            {"id": "workspace", "title": "Publish interactive Audit Workspace", "detail": "Live defect catalog, property-test invariant coverage, perf fixes, and net LOC removed", "enabled": true},
        ]
    })
}

/// Authoritative multi-track codebase audit prompt (single source of truth across Mac, Windows, and Web).
pub fn audit_session_prompt(plan: &Value) -> String {
    let name = plan["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("project");
    let (cf, loc, tf, gc) = (plan["code_files"].as_u64().unwrap_or(0), plan["total_loc"].as_u64().unwrap_or(0), plan["test_files"].as_u64().unwrap_or(0), plan["git_commits"].as_u64().unwrap_or(0));
    let prop = if plan["has_property_tests"].as_bool().unwrap_or(false) { "present" } else { "MISSING (0 suites)" };
    let spots: Vec<String> = plan["hotspots"].as_array().into_iter().flatten().take(5).filter_map(|h| Some(format!("{} ({} LOC)", h["path"].as_str()?, h["loc"].as_u64()?))).collect();
    let dirs: Vec<String> = plan["dirs"].as_array().into_iter().flatten().take(6).filter_map(|d| Some(format!("{} ({} files, {} LOC)", d["dir"].as_str()?, d["files"].as_u64()?, d["loc"].as_u64()?))).collect();
    let enabled: Vec<&str> = plan["steps"].as_array().into_iter().flatten().filter(|s| s["enabled"].as_bool().unwrap_or(true)).filter_map(|s| s["id"].as_str()).collect();
    let has = |id: &str| enabled.is_empty() || enabled.contains(&id);
    let mut tracks = Vec::new();
    if has("security_invariants") {
        tracks.push("1) Correctness, Access-Control & Implicit-Invariant Reviewer — review EVERY backend & frontend handler in this repository for missing authorization/session checks, unescaped HTML rendering, unparameterized database queries, unvalidated URLs or file paths, and broken state-machine/data-integrity invariants. Report concrete file:line repros only.");
    }
    if has("property_tests") {
        tracks.push("2) Git-History Regression & Randomized Property-Test Designer — mine git log for recurring bug classes, cross-check existing tests, and design REAL seeded randomized property/invariant/state-machine tests (proptest / fast-check / deterministic seeded PRNG with PROP_SEED generating hundreds of random test cases per invariant — NEVER 1-5 static examples).");
    }
    if has("perf_bottlenecks") {
        tracks.push("3) Hot-Path Performance & Query Bottleneck Reviewer — locate N+1 DB/API loops, serial await waterfalls, unbounded queries/scans, missing indexes, and heavy hot-path allocations with exact file:line & expected speedup.");
    }
    if has("dead_code") || has("intent_cleanup") {
        tracks.push("4) Dead Code, AI Slop & Bloat Deletion Reviewer — measure baseline LOC per top-level directory, grep-verify unused files/routes/exports/CSS/helpers/suppressions, and list duplicated logic to collapse for major net-negative LOC.");
    }
    let hot = if spots.is_empty() { String::new() } else { format!("; code hotspots: {}", spots.join(", ")) };
    let subs = if dirs.is_empty() { String::new() } else { format!("\nSubsystems to cover: {}.", dirs.join(", ")) };
    format!(
        "Audit codebase: {name}\nFirst-party repository quality & formal-verification audit.\nBaseline: {cf} code files, {loc} LOC, {gc} git commits, {tf} test files, property tests: {prop}{hot}.{subs}\n\nPhase 1 — Parallel Deep Review (MANDATORY): Immediately spawn parallel subagents using the SAME model and reasoning effort — one per enabled track below — covering ALL subsystems above (never skip backend or frontend):\n{}\n\nPhase 2 — Fix, Property-Test & Delete (2 full passes):\n- Fix EVERY code-verified correctness, authorization, input-validation, and data-integrity defect (replace fragile regex/ad-hoc checks with proper parsers/state machines).\n- Add REAL seeded randomized property-based / state-machine test suites (`proptest` for Rust, `fast-check` or zero-dep seeded PRNG with `PROP_SEED` for TS/JS/Python), then run fresh random seeds (`PROP_SEED=$RANDOM`) to uncover and fix ADDITIONAL edge-case bugs.\n- Delete verified dead code, obsolete generators/styles, unused exports, and duplicated helpers (report real net LOC delta per directory).\n- Verify with full build, typecheck, unit + randomized property tests, and real runtime/browser checks.\n\nPhase 3 — Local Branch Only & Audit Workspace:\n- Keep all commits on a dedicated local audit branch (leave main/production and unrelated dirty edits untouched). NEVER run `git push` without explicit owner approval.\n- Publish & refresh the live interactive Audit Workspace showing every defect class & file:line fix, random seed & property-test coverage, perf wins, and net LOC removed.",
        tracks.join("\n")
    )
}

fn norm_slug_key(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Canonicalize a rule scope to prefer `folder:<canonical_path>` over fragmented `project:<slug>` or symlink paths.
pub fn canonical_scope_with_projects(raw: &str, projects: &[(String, String)], aliases: &[(String, String)]) -> Result<String, String> {
    let sc = raw.trim();
    if sc.is_empty() { return Ok(String::new()); }
    if !["project:", "node:", "site:", "app:", "folder:"].iter().any(|p| sc.starts_with(p)) {
        return Err("scope is project:<slug>, node:<kind>, site:<host>, app:<name>, folder:<path>, or empty".into());
    }
    if let Some(p) = sc.strip_prefix("project:") {
        let slug = p.trim().to_ascii_lowercase();
        let key = norm_slug_key(&slug);
        if !key.is_empty() {
            for (pslug, ppath) in projects {
                let cp = ppath.trim().trim_end_matches(&['/', '\\'][..]);
                if cp.is_empty() { continue; }
                let base = Path::new(cp).file_name().and_then(|n| n.to_str()).unwrap_or("");
                if norm_slug_key(pslug) == key || norm_slug_key(base) == key {
                    return Ok(format!("folder:{}", crate::canonical_folder(cp)));
                }
            }
        }
        return Ok(format!("project:{slug}"));
    }
    if let Some(f) = sc.strip_prefix("folder:") {
        let mut p = f.trim().trim_end_matches(&['/', '\\'][..]).to_string();
        for (old, new) in aliases {
            let o = old.trim().trim_end_matches(&['/', '\\'][..]);
            let n = new.trim().trim_end_matches(&['/', '\\'][..]);
            if !o.is_empty() && !n.is_empty() && (p == o || p.strip_prefix(o).is_some_and(|r| r.starts_with('/') || r.starts_with('\\'))) {
                p = format!("{n}{}", &p[o.len()..]);
                break;
            }
        }
        let canon = crate::canonical_folder(&p);
        return Ok(format!("folder:{}", if canon.is_empty() { p } else { canon }));
    }
    Ok(sc.into())
}

fn html_esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

/// Immediate interactive Audit Workspace HTML rendered from a scanned `audit_plan`.
pub fn render_audit_workspace_html(plan: &Value) -> String {
    let (name, cf, loc, tf, gc, fd) = (plan["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("project"), plan["code_files"].as_u64().unwrap_or(0), plan["total_loc"].as_u64().unwrap_or(0), plan["test_files"].as_u64().unwrap_or(0), plan["git_commits"].as_u64().unwrap_or(0), plan["findings_total"].as_u64().unwrap_or(0));
    let prop = if plan["has_property_tests"].as_bool().unwrap_or(false) { "Present" } else { "Missing" };
    let spots: Vec<Value> = plan["hotspots"].as_array().cloned().unwrap_or_default().into_iter().take(6).collect();
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_default().into_iter().filter(|st| st["enabled"].as_bool().unwrap_or(true)).collect();
    let init = serde_json::to_string(&json!({"hotspots": spots, "steps": steps})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b>{cf}</b><small>Code files</small></div><div class="hive-kpi"><b>{loc}</b><small>Total LOC</small></div><div class="hive-kpi"><b>{tf}</b><small>Tests ({prop} prop)</small></div><div class="hive-kpi"><b>{gc}</b><small>Git commits</small></div><div class="hive-kpi"><b>{fd}</b><small>Static findings</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Hotspots — {title}</strong><button class="btn" id="ar" type="button">Refresh</button></div><div id="ac"></div><div id="as" class="hive-matrix" style="margin-top:12px"></div></div><div class="hive-inspector" id="ai"><strong>Audit scan ready</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Click any hotspot or step to focus the agent. Updates live as bugs are fixed.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('ai'),S=(t,d,a)=>{{I.innerHTML=`<strong>${{E(t)}}</strong><p style="font-size:12.5px;color:var(--muted);margin:8px 0 12px">${{E(d)}}</p><button class="btn primary" id="ag" type="button">Prioritize now</button>`;I.querySelector('#ag').onclick=()=>window.hive?.action?.(a);}};
if(P.hotspots.length&&window.hive?.viz?.chart)window.hive.viz.chart(document.getElementById('ac'),{{type:'bar',data:P.hotspots.map(h=>({{label:h.path.split('/').pop(),value:h.loc,full:h.path}})),onSelect:d=>S(d.full,`${{d.value}} LOC hotspot`,{{kind:'prioritize_hotspot',path:d.full,prompt:`Prioritize auditing and pruning ${{d.full}} (${{d.value}} LOC) and update the Audit Workspace.`}})}});
else{{document.getElementById('ac').innerHTML=P.hotspots.length?P.hotspots.map(h=>`<button class="btn" style="margin:3px" data-p="${{E(h.path)}}">${{E(h.path)}} · ${{h.loc}}</button>`).join(''):'<p style="color:var(--muted);font-size:12.5px">No files over 400 LOC.</p>';document.getElementById('ac').onclick=e=>{{const b=e.target.closest('button[data-p]');if(b)S(b.dataset.p,'Hotspot',{{kind:'prioritize_hotspot',path:b.dataset.p,prompt:`Prioritize auditing ${{b.dataset.p}} and update the Audit Workspace.`}});}};}}
const el=document.getElementById('as');el.innerHTML=P.steps.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}</span><small style="color:var(--honey)">Queued</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.steps[+b.dataset.i];S(s.title,s.detail,{{kind:'prioritize_step',step:s.id,prompt:`Prioritize audit step "${{s.title}}" and update the Audit Workspace.`}});}};
document.getElementById('ar').onclick=()=>window.hive?.action?.({{kind:'refresh_audit',prompt:'Update the Audit Workspace now with latest bug classes found, invariant/property-test coverage, and net LOC removed.'}});</script>"#,
        title = html_esc(name)
    )
}

/// Default 4-track plan for the one-click "Learn About Me" Personal Knowledge Audit.
pub fn personal_audit_plan() -> Value {
    json!({
        "title": "Learn About Me — Personal Knowledge Audit",
        "depth": "standard",
        "steps": [
            {"id": "browser_platforms", "title": "Explore browser & saved platforms", "detail": "Sign into saved websites via the encrypted vault and read open tabs, bookmarks, and active platforms (strictly read-only)", "enabled": true},
            {"id": "people_calendar", "title": "Inspect apps, messages, contacts & calendar", "detail": "Read Mail, Contacts, Calendar, Reminders, and open messaging/desktop apps (LINE, Messages, Discord, Slack) to map key people & commitments", "enabled": true},
            {"id": "local_workspace", "title": "Scan local projects, repos & notes", "detail": "Inspect active folders, git history, writing voice, tools, and Hive notes to map current goals and craft", "enabled": true},
            {"id": "knowledge_synthesis", "title": "Synthesize personal knowledge base", "detail": "Distill durable facts, contacts, and site playbooks into Memory with full source origins + live Profile Workspace", "enabled": true}
        ]
    })
}

/// Authoritative "Learn About Me" Personal Knowledge Audit prompt (single source of truth across Mac, Windows, and Web).
pub fn personal_audit_prompt(plan: &Value) -> String {
    let enabled: Vec<&str> = plan["steps"].as_array().into_iter().flatten()
        .filter(|s| s["enabled"].as_bool().unwrap_or(true))
        .filter_map(|s| s["id"].as_str()).collect();
    let has = |id: &str| enabled.is_empty() || enabled.contains(&id);
    let mut tracks = Vec::new();
    if has("browser_platforms") {
        tracks.push("1) Browser & Saved Platforms Explorer — call `type_password(kind=\"list\")` first to see every saved website/account, check `browser_devices` & `browser_tabs`, and actively open & sign into key saved websites (`browser_open`, `browser_read`, `browser_type` + `type_password(kind=\"login\", site=..., username=..., tool=\"browser_type\", args='{\"tab\":T,\"i\":N,\"enter\":true}')` for GitHub, email/webmail, Canvas/school, LinkedIn, Notion/Docs, X/Instagram/Discord web, cloud dashboards). If the browser extension is offline, inspect open Safari/Chrome windows directly via `mac_screenshot`/`mac_input` (or `phone_*` if iPhone is online). STRICTLY READ-ONLY (never post, send, comment, like, purchase, or modify settings).");
    }
    if has("people_calendar") {
        tracks.push("2) Personal Apps, Messaging, Contacts & Calendar Explorer — actively open and inspect the owner's REAL communication & life apps to build a complete picture of their relationships, daily rhythm, and commitments: call `mac_input(action=\"list_apps\")`, use `mac_apple` (Calendar & Reminders), AND actively open/read desktop apps in the background via `mac_input(action=\"open\"|\"read\", app=...)` + `mac_screenshot(app=...)` across **LINE**, **Messages**, **Mail**, **Contacts**, **Notes**, **Discord**, and **Slack** (plus `phone_*` if iPhone is online). NEVER give up after a shell/TCC error on `~/Library/...` — open and read the live app window directly! Strictly read-only: NEVER send a message, react, delete, or alter chats.");
    }
    if has("local_workspace") {
        tracks.push("3) Local Workspace, Repos & Notes Analyst — inspect the owner's local home/project directories, recent git history, tools/stack, Hive notes, and existing `memory`/`objects` to map active projects, goals, strengths, and communication style.");
    }
    if has("knowledge_synthesis") {
        tracks.push("4) Knowledge Base Synthesizer — deduplicate and persist durable owner facts (`memory(action=\"save_profile\", source=..., context=...)`), key contacts (`memory(action=\"save_contact\", source=..., context=...)`), verified site navigation/login playbooks (`memory(action=\"save_playbook\", source=..., context=...)`), and structured dossiers (`objects(action=\"put\", kind=\"person_profile\", source=..., context=...)`). Always fill `source` (exact app/URL/file/platform) and brief `context` so every Knowledge Base entry links back to its origin. NEVER store passwords, tokens, keys, or payment numbers.");
    }
    let focus = plan["focus"].as_str().map(str::trim).filter(|s| !s.is_empty())
        .map(|f| format!("\nOwner focus note: {f}\n")).unwrap_or_default();
    let depth_note = match plan["depth"].as_str().unwrap_or("standard").trim().to_ascii_lowercase().as_str() {
        "quick" => "Exploration depth: QUICK (~5 min) — capture a crisp high-signal snapshot from open tabs, top local repos, this week's calendar, and key contacts.",
        "deep" => "Exploration depth: DEEP / EXHAUSTIVE (/goal) — do NOT stop after a shallow first pass or local-only scan. Run multiple deep discovery passes across EVERY relevant logged-in website & saved login (browser + vault), EVERY relevant desktop/messaging app (LINE, Messages, Mail, Contacts, Calendar, Discord, Notes — read-only), EVERY local project repository, full people & org network, writing voice, routines, and decision style. Verify gaps and cross-check conflicting sources until the personal knowledge base is genuinely thorough.",
        _ => "Exploration depth: STANDARD (~15 min) — thoroughly explore key logged-in websites, personal apps (LINE, Messages, Mail, Contacts, Calendar), active local repositories, and frequent collaborators, reconciling conflicts before saving.",
    };
    format!(
        "Learn About Me — Personal Knowledge Audit\nBuild a comprehensive, deeply accurate personal knowledge base about the owner so every future Hive agent understands who they are, what they care about, who they work with, and how they operate.\n{depth_note}{focus}\n\nPhase 1 — Parallel Discovery (MANDATORY): Immediately spawn parallel subagents (same model & effort) — one per enabled track below, giving each subagent a crisp 1-line mission header (e.g. `Browser & Saved Logins`, `Messaging, LINE & Contacts`, `Local Repos & Notes`, `Knowledge Synthesis`) and reporting what each worker is inspecting — covering ALL enabled tracks:\n{}\n\nPhase 2 — Strict Safety & Privacy Rules:\n- External websites, messaging apps (LINE, Messages, Mail, Discord, Slack), and accounts are STRICTLY READ-ONLY (sign in via the encrypted vault and read; NEVER send messages, post, delete, purchase, or alter settings).\n- NEVER merge, overwrite, or delete the owner's raw Ideas/Notes.\n- NEVER print, copy, or store passwords, API keys, tokens, or payment details into Memory, Objects, or Workspace HTML.\n\nPhase 3 — Live Personal Profile Workspace:\n- Immediately publish and continuously refresh an interactive Personal Profile Workspace (`ui(action=\"task_view\")`) organized by Identity & Goals, Active Projects, Key People, Platforms & Routines, and Preferences — with click-to-inspect evidence and one-click buttons so the owner can correct or expand any section.",
        tracks.join("\n")
    )
}

/// Immediate interactive Workspace HTML rendered when a "Learn About Me" Personal Knowledge Audit starts.
pub fn render_personal_audit_workspace_html(plan: &Value) -> String {
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_else(|| personal_audit_plan()["steps"].as_array().cloned().unwrap_or_default())
        .into_iter().filter(|st| st["enabled"].as_bool().unwrap_or(true)).collect();
    let count = steps.len();
    let init = serde_json::to_string(&json!({"steps": steps})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b>{count}</b><small>Discovery tracks</small></div><div class="hive-kpi"><b>Read-only</b><small>External accounts</small></div><div class="hive-kpi"><b>Vault</b><small>Blind login active</small></div><div class="hive-kpi"><b>Live</b><small>Knowledge sync</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Personal Knowledge Audit</strong><button class="btn" id="pr" type="button">Refresh profile</button></div><div id="ps" class="hive-matrix"></div></div><div class="hive-inspector" id="pi"><strong>Learning about you</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Click any discovery track to steer or focus the agents. Durable facts, people, and routines will populate here live.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('pi'),el=document.getElementById('ps');
el.innerHTML=P.steps.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}</span><small style="color:var(--honey)">Active</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.steps[+b.dataset.i];I.innerHTML=`<strong>${{E(s.title)}}</strong><p style="font-size:12.5px;color:var(--muted);margin:8px 0 12px">${{E(s.detail)}}</p><button class="btn primary" id="pg" type="button">Focus this track</button>`;I.querySelector('#pg').onclick=()=>window.hive?.action?.({{kind:'focus_track',track:s.id,prompt:`Prioritize personal discovery track "${{s.title}}" and refresh the Personal Profile Workspace.`}});}};
document.getElementById('pr').onclick=()=>window.hive?.action?.({{kind:'refresh_profile',prompt:'Refresh the Personal Profile Workspace now with all discovered profile facts, projects, people, and routines.'}});</script>"#
    )
}

pub fn diff_files_from(folder: &str, base_ref: &str) -> Vec<String> {
    let mut files = Vec::new();
    let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() };
    let out = Command::new("git").args(["-C", folder, "diff", "--name-only", ref_arg]).output()
        .ok().filter(|o| o.status.success());
    if let Some(o) = out {
        for l in String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
            if !files.iter().any(|x| x == l) { files.push(l.to_string()); }
        }
    } else {
        for sub in [["diff", "--cached", "--name-only"].as_slice(), ["diff", "--name-only"].as_slice()] {
            if let Ok(o) = Command::new("git").arg("-C").arg(folder).args(sub).output() {
                for l in String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
                    if !files.iter().any(|x| x == l) { files.push(l.to_string()); }
                }
            }
        }
    }
    if let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() {
        for l in String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
            if !files.iter().any(|x| x == l) { files.push(l.to_string()); }
        }
    }
    files
}

pub fn diff_risk_tier_from(folder: &str, base_ref: &str) -> (u8, String, Vec<String>) {
    let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() };
    let Ok(o) = Command::new("git").args(["-C", folder, "diff", ref_arg, "--numstat"]).output() else { return (0, String::new(), vec![]); };
    let (mut added, mut deleted, mut files, mut sensitive) = (0usize, 0usize, Vec::new(), false);
    let is_sens = |f: &str| {
        let low = f.to_ascii_lowercase();
        is_protected_path(f) || ["db.rs", "ops.rs", "p2p", "auth", "cred", "vm.rs", "migration", ".github/workflows"].iter().any(|k| low.contains(k))
    };
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        let mut cols = line.split('\t');
        let a = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
        let d = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
        let Some(f) = cols.next().filter(|s| !s.is_empty()) else { continue };
        added += a; deleted += d;
        if is_sens(f) { sensitive = true; }
        files.push(f.to_string());
    }
    if let Ok(u) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() {
        for f in String::from_utf8_lossy(&u.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
            if files.iter().any(|x| x == f) { continue; }
            let lines = std::fs::read_to_string(Path::new(folder).join(f)).map(|s| s.lines().count()).unwrap_or(0);
            added += lines;
            if is_sens(f) { sensitive = true; }
            files.push(f.to_string());
        }
    }
    if files.is_empty() { return (0, String::new(), files); }
    let stat = format!("+{} -{} across {} file{}", added, deleted, files.len(), if files.len() == 1 { "" } else { "s" });
    let tier = if sensitive || (added + deleted > 250 && files.len() >= 5) { 2 } else if added + deleted <= 80 && files.len() <= 3 && files.iter().all(|f| f.ends_with(".md") || f.ends_with(".txt")) { 0 } else { 1 };
    (tier, stat, files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn mk_git_temp(tag: &str) -> PathBuf {
        let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("hive-rules-{tag}-{}-{n}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let st = Command::new("git").args(["-C", &root.to_string_lossy(), "init", "-q"]).status().unwrap();
        assert!(st.success());
        root
    }

    fn git_cmd(root: &Path, args: &[&str]) {
        let st = Command::new("git").arg("-C").arg(root).args(args).status().unwrap();
        assert!(st.success(), "git {args:?} failed");
    }

    #[test]
    fn bloat_guard_allows_clean_modular_files_and_blocks_staged_or_suppressed_bloat() {
        let root = mk_git_temp("bloat");
        std::fs::write(root.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
        git_cmd(&root, &["add", "."]);
        git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

        std::fs::write(root.join("src/module.rs"), "pub fn x() {}\n".repeat(310)).unwrap();
        assert!(bloat_report(&root.to_string_lossy()).is_none());

        std::fs::write(root.join("src/module.rs"), "pub fn x() {}\n".repeat(360)).unwrap();
        git_cmd(&root, &["add", "src/module.rs"]);
        assert!(bloat_report_staged(&root.to_string_lossy()).is_some());
        assert!(bloat_report(&root.to_string_lossy()).is_some());

        std::fs::write(root.join("src/module.rs"), format!("{}\npub fn dead() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap();
        git_cmd(&root, &["add", "src/module.rs"]);
        assert!(bloat_report_staged(&root.to_string_lossy()).unwrap().contains("dead-code suppression"));
        assert!(bloat_report(&root.to_string_lossy()).unwrap().contains("dead-code suppression"));

        std::fs::write(root.join("src/module.rs"), "pub fn clean() {}\n").unwrap();
        git_cmd(&root, &["add", "src/module.rs"]);
        for (rel, body) in [
            ("src/ui.ts", format!("// {}\nexport const x = 1;\n", concat!("@ts", "-ignore"))),
            ("src/all.tsx", format!("// {}\nexport const y = 2;\n", concat!("@ts", "-nocheck"))),
            ("src/app.js", format!("// {}\nconsole.log(1);\n", concat!("eslint", "-disable-next-line"))),
            ("src/mod_a.py", format!("x = 1  {}\n", concat!("# type:", " ignore"))),
            ("src/mod_b.py", format!("y = 2  {}\n", concat!("# ", "noqa"))),
        ] {
            std::fs::write(root.join(rel), &body).unwrap();
            assert!(bloat_report(&root.to_string_lossy()).is_some(), "untracked {rel} must block");
            git_cmd(&root, &["add", rel]);
            assert!(bloat_report_staged(&root.to_string_lossy()).is_some(), "staged {rel} must block");
            git_cmd(&root, &["reset", "-q", "--", rel]);
            std::fs::remove_file(root.join(rel)).unwrap();
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn scans_rule_refs_orphans_globs_citations_and_intent_audit() {
        let root = mk_git_temp("scan");
        for i in 0..10 {
            let tag = if i == 0 { format!("// {}R1 keep fast\n// {}R99 old\n", concat!("@hive-rule", ":"), concat!("@hive-rule", ":")) } else { String::new() };
            std::fs::write(root.join(format!("src/f{i}.rs")), format!("{tag}pub fn f{i}() {{}}\n")).unwrap();
        }
        std::fs::write(root.join("src/hack.rs"), format!("{}\nfn unused() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap();
        std::fs::write(root.join("src/app.js"), format!("// {}\nconsole.log(1);\n", concat!("eslint", "-disable-next-line"))).unwrap();
        std::fs::write(root.join("src/huge.txt"), "line\n".repeat(2005)).unwrap();
        std::fs::write(root.join("README.md"), "# Demo\nTODO: remove stale note\n").unwrap();
        git_cmd(&root, &["add", "."]);
        git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

        let rules = vec![
            json!({"id": 1, "active": 1, "scope": "", "text": "Keep fast", "when_json": "{\"path_glob\":\"src/*.rs\"}"}),
            json!({"id": 99, "active": 0, "scope": "", "text": "Old rule"}),
        ];
        let (refs_map, orphans) = scan_rule_refs(&root.to_string_lossy(), &rules);
        let r1_refs = refs_map.get(&1).unwrap();
        assert_eq!(r1_refs.iter().filter(|x| x["kind"] == "tag").count(), 1);
        assert_eq!(r1_refs.iter().filter(|x| x["kind"] == "glob").count(), 8, "glob hits capped at 8");
        assert_eq!(orphans.len(), 1);
        assert_eq!((orphans[0]["rule_id"].as_i64(), orphans[0]["reason"].as_str()), (Some(99), Some("inactive rule")));

        let findings = intent_audit(&root.to_string_lossy(), &rules);
        let kinds: Vec<&str> = findings.iter().filter_map(|f| f["kind"].as_str()).collect();
        assert!(kinds.contains(&"orphan_rule_tag") && kinds.contains(&"suppression_hack") && kinds.contains(&"monolith") && kinds.contains(&"stale_todo"), "got: {findings:?}");
        assert!(findings.iter().any(|f| f["kind"] == "orphan_rule_tag" && f["rule_id"] == 99 && f["reason"] == "inactive rule"));
        assert_eq!(findings.iter().filter(|f| f["kind"] == "suppression_hack").count(), 2);
        assert_eq!(extract_rule_citations("Applied [R1] and verified [R42] ([R1] again) and [r7][R9]"), vec![1, 42, 7, 9]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn precision_globs_jit_triggers_stopword_filtering_and_one_way_guards() {
        assert!(glob_matches("**/*.{html,css,tsx,jsx,swift,cs}", "product-design/web/index.html"));
        assert!(glob_matches("**/*.{html,css,tsx,jsx,swift,cs}", "automation/desktop/mac/Pages.swift"));
        assert!(!glob_matches("**/*.{html,css,tsx,jsx,swift,cs}", "cloud/server/db.rs"));
        assert!(glob_matches("*Pages.swift|*index.html|*HiveIDE.cs", "automation/desktop/mac/Pages.swift"));
        assert!(!glob_matches("*Pages.swift|*index.html|*HiveIDE.cs", "automation/desktop/mac/VoiceEngine.swift"));

        let rules = vec![
            json!({"id":1,"scope":"","text":"Always use CLI subscription logins"}),
            json!({"id":2,"scope":"","text":"Pointing hand cursor","when_json":r#"{"path_glob":"**/*.{html,css,swift}"}"#}),
            json!({"id":3,"scope":"","text":"Use Opus 5.5 for UI design","when_json":r#"{"event":"on_prompt|session_start","keywords":["ui","design"]}"#}),
            json!({"id":4,"scope":"","text":"Attribute agent on outreach emails","when_json":r#"{"tool_glob":"*send_email*|*reply*"}"#}),
            json!({"id":5,"scope":"","text":"Block reels on instagram","when_json":r#"{"domain":"instagram.com|tiktok.com"}"#}),
            json!({"id":6,"scope":"","text":"Build exactly what owner said (hey hive wake word)"}),
        ];
        let (s_out, s_ids) = select_context_rules(&rules, "session_start", "/repo", "", true, 900);
        assert!(s_ids.contains(&1) && !s_ids.contains(&2) && !s_ids.contains(&3) && !s_ids.contains(&4) && !s_ids.contains(&5));
        assert!(s_out.contains("JIT/extra rules"));

        let (_, junk_ids) = select_context_rules(&rules, "on_prompt", "/repo", "what is this hive task rule?", false, 400);
        assert!(junk_ids.is_empty(), "generic prompt falsely matched rules: {junk_ids:?}");

        let (_, ui_ids) = select_context_rules(&rules, "on_prompt", "/repo", "redesign the UI layout", false, 400);
        assert_eq!(ui_ids, vec![3]);

        assert_eq!(match_jit_rules(&rules, "web/index.html", "edit_file", "", "").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![2]);
        assert_eq!(match_jit_rules(&rules, "", "send_email", "", "").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![4]);
        assert_eq!(match_jit_rules(&rules, "", "browser_open", "", "www.instagram.com").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![5]);

        assert!(is_one_way_shell("killall HiveIDE").is_some());
        assert!(is_one_way_shell("killall HiveIDE && open -g -a /Applications/Hive.app --args --background").is_none());
        assert!(is_one_way_shell("cp -R target/Hive.app /Applications/Hive.app").is_some());
        assert!(is_one_way_shell("sh automation/desktop/package.sh mac-install target/Hive.app /Applications/Hive.app").is_none());
        assert!(is_one_way_shell("osascript -e 'tell application \"Mail\" to send msg'").is_some());
        assert!(is_one_way_shell("osascript -e 'tell application \"Mail\" to get sender of every message of inbox'").is_none());
        assert!(is_one_way_shell("osascript -e 'tell application \"Messages\" to send \"hi\" to buddy \"Bob\"'").is_some());
        assert_eq!(git_push_target("git -C /repo -c credential.helper= push origin audit/foo"), Some((false, "origin audit/foo".into())));
        assert_eq!(git_push_target("git push --force origin main"), Some((true, "origin main".into())));
        assert_eq!(git_push_target("git push --dry-run origin main"), None);
        assert_eq!(git_push_target("echo 'git push origin main'"), None);
    }

    #[test]
    fn bugfix_test_gate_blocks_untested_fixes_and_allows_tested_or_non_fix() {
        let root = mk_git_temp("bugfix");
        std::fs::write(root.join("src/calc.rs"), "pub fn add(a: i32, b: i32) -> i32 { a + b }\n").unwrap();
        git_cmd(&root, &["add", "."]);
        git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

        assert!(!is_bugfix_message("docs: fix typo in README"));
        assert!(!is_bugfix_message("test: fix flaky helper"));
        assert!(!is_bugfix_message("style: fix spacing"));
        assert!(!is_bugfix_message("add prefix trie debug view"));
        assert!(is_bugfix_message("fix: prevent overflow crash"));

        std::fs::write(root.join("src/calc.rs"), "pub fn add(a: i32, b: i32) -> i32 { a.saturating_add(b) }\n").unwrap();
        let folder = root.to_string_lossy().into_owned();
        assert!(bugfix_test_gate(&folder, "fix overflow crash", false, "HEAD").unwrap().contains("bug-fix test gate"));
        assert!(bugfix_test_gate(&folder, "docs: fix typo", false, "HEAD").is_none());
        assert!(bugfix_test_gate(&folder, "refactor helper", false, "HEAD").is_none());
        git_cmd(&root, &["add", "src/calc.rs"]);
        assert!(bugfix_test_gate(&folder, "fix overflow crash", true, "HEAD").is_some());

        std::fs::write(
            root.join("src/calc.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a.saturating_add(b) }\n#[test]\nfn reg() { assert_eq!(add(1, 2), 3); }\n",
        ).unwrap();
        assert!(bugfix_test_gate(&folder, "fix overflow crash", false, "HEAD").is_none());
        git_cmd(&root, &["add", "src/calc.rs"]);
        assert!(bugfix_test_gate(&folder, "fix overflow crash", true, "HEAD").is_none());

        std::fs::write(root.join("src/calc.rs"), "pub fn add(a: i32, b: i32) -> i32 { a.saturating_add(b) }\n").unwrap();
        git_cmd(&root, &["add", "src/calc.rs"]);
        assert!(bugfix_test_gate(&folder, "fix overflow crash", true, "HEAD").is_some());
        std::fs::write(root.join("src/calc.test.js"), "test('ok', () => {});\n").unwrap();
        assert!(bugfix_test_gate(&folder, "fix overflow crash", false, "HEAD").is_none());
        git_cmd(&root, &["add", "src/calc.test.js"]);
        assert!(bugfix_test_gate(&folder, "fix overflow crash", true, "HEAD").is_none());
        git_cmd(&root, &["reset", "-q", "--", "src/calc.test.js"]);
        std::fs::remove_file(root.join("src/calc.test.js")).unwrap();
        std::fs::write(root.join("src/test_calc.py"), "def test_add():\n    assert True\n").unwrap();
        assert!(bugfix_test_gate(&folder, "hotfix race", false, "HEAD").is_none());

        git_cmd(&root, &["reset", "-q", "--hard", "HEAD"]);
        std::fs::remove_file(root.join("src/test_calc.py")).unwrap();
        std::fs::write(root.join("README.md"), "fixed doc link\n").unwrap();
        assert!(bugfix_test_gate(&folder, "fix broken link", false, "HEAD").is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn perf_rules_hot_paths_within_budget() {
        let mut rules = Vec::with_capacity(200);
        for i in 1..=200i64 {
            let when_json = match i % 4 {
                0 => r#"{"path_glob":"**/*.{rs,ts,swift}"}"#,
                1 => r#"{"tool_glob":"*shell*|*edit*"}"#,
                2 => r#"{"event":"on_prompt|session_start","keywords":["latency","security"]}"#,
                _ => "",
            };
            rules.push(json!({
                "id": i,
                "scope": if i % 3 == 0 { "project:hive" } else { "" },
                "text": format!("Deterministic engineering guardrail #{i} for security and latency"),
                "when_json": when_json,
            }));
        }
        let t_sel = Instant::now();
        let (_, ids) = select_context_rules(&rules, "session_start", "cloud/rules.rs", "improve latency security", true, 900);
        let d_sel = t_sel.elapsed();
        assert!(!ids.is_empty());
        assert!(d_sel < Duration::from_millis(15), "select_context_rules took {d_sel:?}");

        let t_jit = Instant::now();
        let jit = match_jit_rules(&rules, "cloud/rules.rs", "edit_file", "cargo test", "");
        let d_jit = t_jit.elapsed();
        assert!(!jit.is_empty());
        assert!(d_jit < Duration::from_millis(10), "match_jit_rules took {d_jit:?}");

        let bad_glob = "{a,b}".repeat(20);
        let t_glob = Instant::now();
        assert!(!glob_matches(&bad_glob, "z"));
        let d_glob = t_glob.elapsed();
        assert!(d_glob < Duration::from_millis(5), "glob_matches took {d_glob:?}");
        eprintln!("PERF rules: select_context_rules={d_sel:?} match_jit_rules={d_jit:?} glob_matches={d_glob:?}");
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn prop_path_lock_and_protected_invariants(
            segs in prop::collection::vec(prop_oneof![
                Just("".to_string()), Just(".".to_string()), Just("..".to_string()),
                Just("cloud".to_string()), Just("server".to_string()), Just("file ".to_string()),
                Just("SPECS.md".to_string()), Just("specs.MD".to_string()),
                Just("AGENTS.md".to_string()), Just("agents.Md".to_string()),
                "[a-zA-Z0-9_ -]{1,8}",
            ], 0..8),
            prefix in prop_oneof![Just(""), Just("file "), Just("  file  "), Just("./"), Just("/"), Just("//"), Just("\\")],
            sep in prop_oneof![Just("/"), Just("//"), Just("\\"), Just("/./")],
            prot in prop_oneof![Just("SPECS.md"), Just("specs.md"), Just("SpEcS.Md"), Just("AGENTS.md"), Just("agents.md"), Just("Agents.MD")],
            tail in prop_oneof![Just(""), Just("/"), Just("/.")],
        ) {
            let raw = format!("{prefix}{}", segs.join(sep));
            let n1 = crate::normalize_rel_path(&raw);
            let n2 = crate::normalize_rel_path(&n1);
            prop_assert_eq!(&n1, &n2, "not idempotent for raw={:?}", raw);
            prop_assert!(!n1.contains("//"), "double slash in {n1:?}");
            prop_assert!(!n1.split('/').any(|s| s == ".."), "parent traversal in {n1:?}");

            let nested_prot = format!("{prefix}{}/{prot}{tail}", segs.join(sep));
            prop_assert!(is_protected_path(&nested_prot), "missed protected path: {nested_prot:?}");
            let flat_prot = format!("{prefix}{prot}{tail}");
            prop_assert!(is_protected_path(&flat_prot), "missed flat protected path: {flat_prot:?}");
        }

        #[test]
        fn prop_shell_guards_never_panic_and_block_evasions(
            arb in ".*",
            prefix in prop_oneof![Just(""), Just("  "), Just("\t"), Just("sudo "), Just("env   "), Just("sudo\t")],
            ws in prop_oneof![Just(" "), Just("   "), Just("\t"), Just(" \\\n ")],
            key_val in "[a-zA-Z0-9_-]{4,12}",
        ) {
            let _ = is_destructive_shell(&arb);
            let _ = is_one_way_shell(&arb);

            for bad_destr in [
                format!("{prefix}rm{ws}-rf{ws}/"),
                format!("{prefix}rm{ws}-fr{ws}~"),
                format!("{prefix}rm{ws}-r{ws}-f{ws}.."),
                format!("{prefix}git{ws}push{ws}--force"),
                format!("{prefix}git{ws}push{ws}origin{ws}main{ws}-f"),
                format!("{prefix}DROP{ws}TABLE{ws}tasks"),
            ] {
                prop_assert!(is_destructive_shell(&bad_destr).is_some(), "missed destructive: {bad_destr:?}");
            }

            for bad_owd in [
                format!("{prefix}ANTHROPIC_API_KEY={key_val}{ws}claude"),
                format!("{prefix}curl{ws}https://api.anthropic.com/v1/messages"),
                format!("{prefix}oci{ws}compute{ws}instance{ws}launch"),
                format!("{prefix}killall{ws}HiveIDE"),
                format!("{prefix}sendmail{ws}user@example.com"),
            ] {
                prop_assert!(is_one_way_shell(&bad_owd).is_some(), "missed one-way: {bad_owd:?}");
            }

            let safe_swap = format!("{prefix}killall{ws}HiveIDE{ws}&&{ws}open -g -a /Applications/Hive.app --args --background");
            prop_assert!(is_one_way_shell(&safe_swap).is_none(), "blocked atomic swap: {safe_swap:?}");
        }
    }

    #[test]
    fn audit_plan_reports_metrics_hotspots_and_property_test_gap() {
        let dir = std::env::temp_dir().join(format!("hive-audit-plan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let big = (0..450).map(|i| format!("pub fn f{i}() -> i32 {{ {i} }}\n")).collect::<String>();
        std::fs::write(dir.join("src/big.rs"), big).unwrap();
        std::fs::write(dir.join("src/app_test.rs"), "fn unit() {}\n").unwrap();
        std::fs::write(dir.join("src/styles.css"), (0..600).map(|i| format!(".c{i}{{color:red}}\n")).collect::<String>()).unwrap();
        std::fs::write(dir.join("courses.jsonl"), "{\"desc\":\"testing a scientific hypothesis\"}\n").unwrap();
        let _ = Command::new("git").args(["-C", &dir.to_string_lossy(), "init", "-q"]).status();
        let _ = Command::new("git").args(["-C", &dir.to_string_lossy(), "add", "."]).status();
        let _ = Command::new("git").args(["-C", &dir.to_string_lossy(), "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]).status();
        let plan = audit_plan(&dir.to_string_lossy(), &[]);
        assert_eq!(plan["code_files"].as_u64(), Some(3));
        assert_eq!(plan["test_files"].as_u64(), Some(1));
        assert_eq!(plan["has_property_tests"].as_bool(), Some(false));
        assert_eq!(plan["git_commits"].as_u64(), Some(1));
        assert_eq!(plan["hotspots"][0]["path"].as_str(), Some("src/big.rs"));
        assert_eq!(plan["dirs"][0]["dir"].as_str(), Some("src"));
        assert_eq!(plan["steps"].as_array().map(Vec::len), Some(6));
        let p = audit_session_prompt(&plan);
        assert!(p.contains("Correctness, Access-Control & Implicit-Invariant Reviewer") && p.contains("PROP_SEED") && p.contains("Hot-Path Performance") && p.contains("Subsystems to cover: src") && p.contains("NEVER run `git push`"));
        let pa = personal_audit_plan();
        let pap = personal_audit_prompt(&pa);
        assert!(pap.contains("type_password(kind=\"list\")") && pap.contains("STRICTLY READ-ONLY") && render_personal_audit_workspace_html(&pa).contains("Personal Knowledge Audit"));
        let projs = vec![("hive".into(), "/Users/you/hive".into()), ("omni_codec".into(), "/Users/you/omni_codec".into())];
        let aliases = vec![("/Users/you/image_compression".into(), "/Users/you/omni_codec".into())];
        assert_eq!(canonical_scope_with_projects("project:hive", &projs, &aliases).unwrap(), "folder:/Users/you/hive");
        assert_eq!(canonical_scope_with_projects("project:omnicodec", &projs, &aliases).unwrap(), "folder:/Users/you/omni_codec");
        assert_eq!(canonical_scope_with_projects("folder:/Users/you/image_compression/sub/", &projs, &aliases).unwrap(), "folder:/Users/you/omni_codec/sub");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
