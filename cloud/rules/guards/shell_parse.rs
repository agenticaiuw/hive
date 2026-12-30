use super::paths::{has_parent_traversal, is_safe_temp_target};
use std::collections::{HashMap, HashSet};

pub(super) fn git_subcommand(rest: &[String]) -> Option<(usize, &str)> {
    let mut j = 0usize;
    while j < rest.len() {
        let t = rest[j].to_ascii_lowercase();
        if matches!(t.as_str(), "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--config-env") { j += 2; continue; }
        if t.starts_with('-') { j += 1; continue; }
        return Some((j, rest[j].as_str()));
    }
    None
}

pub(super) fn is_readonly_inspect_seg(base_head: &str, rest: &[String]) -> bool {
    if matches!(base_head, "grep" | "egrep" | "fgrep" | "rg" | "ag" | "ack" | "echo" | "printf" | "cat" | "head" | "tail" | "ls" | "stat" | "file" | "wc" | "which" | "type") {
        return true;
    }
    base_head == "git" && git_subcommand(rest).is_some_and(|(_, sub)| {
        matches!(sub.to_ascii_lowercase().as_str(), "grep" | "log" | "show" | "diff" | "status" | "blame" | "branch" | "rev-parse" | "ls-files" | "describe" | "shortlog")
    })
}

pub(super) fn shell_segments(cmd: &str) -> Vec<Vec<String>> {
    let joined = cmd.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut segs: Vec<Vec<String>> = Vec::new();
    let mut heredoc_end: Option<String> = None;
    for raw_line in joined.lines() {
        if let Some(delim) = heredoc_end.as_ref() {
            if raw_line.trim() == delim.as_str() {
                heredoc_end = None;
            }
            continue;
        }
        let mut cur_seg: Vec<String> = Vec::new();
        let mut tok = String::new();
        let mut quote: Option<char> = None;
        let mut chars = raw_line.chars().peekable();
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
                '\'' | '"' => { quote = Some(c); }
                '\\' => { if let Some(n) = chars.next() { tok.push(n); } }
                '#' if tok.is_empty() => break,
                ';' | '&' | '|' => {
                    if !tok.is_empty() { cur_seg.push(std::mem::take(&mut tok)); }
                    if matches!(c, '&' | '|') && chars.peek() == Some(&c) { chars.next(); }
                    if !cur_seg.is_empty() { segs.push(std::mem::take(&mut cur_seg)); }
                }
                '<' if chars.peek() == Some(&'<') => {
                    chars.next();
                    if chars.peek() == Some(&'<') {
                        chars.next();
                        if !tok.is_empty() { cur_seg.push(std::mem::take(&mut tok)); }
                        continue;
                    }
                    if !tok.is_empty() { cur_seg.push(std::mem::take(&mut tok)); }
                    if chars.peek() == Some(&'-') { chars.next(); }
                    while chars.peek().is_some_and(|x| x.is_whitespace()) { chars.next(); }
                    let mut delim = String::new();
                    while let Some(&x) = chars.peek() {
                        if x.is_whitespace() || matches!(x, ';' | '&' | '|' | ')') { break; }
                        chars.next();
                        if !matches!(x, '\'' | '"' | '\\') { delim.push(x); }
                    }
                    if !delim.is_empty() { heredoc_end = Some(delim); }
                }
                x if x.is_whitespace() => {
                    if !tok.is_empty() { cur_seg.push(std::mem::take(&mut tok)); }
                }
                _ => tok.push(c),
            }
        }
        if !tok.is_empty() { cur_seg.push(tok); }
        if !cur_seg.is_empty() { segs.push(cur_seg); }
    }
    segs
}

pub(super) fn parse_var_prefix(tok: &str) -> Option<(String, &str)> {
    if let Some(rest) = tok.strip_prefix("${") {
        let end = rest.find('}')?;
        let name = &rest[..end];
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Some((name.to_string(), &rest[end + 1..]));
        }
        return None;
    }
    let rest = tok.strip_prefix('$')?;
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
    if end == 0 { return None; }
    Some((rest[..end].to_string(), &rest[end..]))
}

pub(super) fn expand_simple_vars(raw: &str, vars: &HashMap<String, String>) -> String {
    let mut cur = raw.trim().trim_matches(&['"', '\''][..]).to_string();
    for _ in 0..3 {
        let Some((name, after)) = parse_var_prefix(&cur) else { break };
        let Some(val) = vars.get(&name) else { break };
        cur = format!("{val}{after}");
    }
    cur
}

pub(super) fn join_shell_path(base: &str, rel: &str) -> String {
    let b = base.trim_end_matches('/');
    let r = rel.trim_start_matches("./").trim_end_matches('/');
    if b.is_empty() { r.to_string() } else if r.is_empty() { b.to_string() } else { format!("{b}/{r}") }
}

pub(super) fn parse_env_assign(tok: &str) -> Option<(&str, &str)> {
    let (k, v) = tok.split_once('=')?;
    if !k.is_empty()
        && k.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        Some((k, v))
    } else {
        None
    }
}

fn is_mktemp_value(val: &str) -> bool {
    let low = val.trim().trim_matches(&['"', '\''][..]).to_ascii_lowercase();
    low.starts_with("$(mktemp") || low.starts_with("`mktemp") || low.starts_with("$(/usr/bin/mktemp")
}

pub(super) fn seg_head_with_vars<'a>(seg: &'a [String], temp_vars: &mut HashSet<String>, vars: &mut HashMap<String, String>) -> Option<(String, &'a [String])> {
    let mut idx = 0usize;
    while idx < seg.len() {
        if seg[idx] == "export" || seg[idx] == "local" { idx += 1; continue; }
        if let Some((k, v)) = parse_env_assign(&seg[idx]) {
            if is_mktemp_value(v) {
                temp_vars.insert(k.to_string());
                vars.remove(k);
            } else {
                let exp = expand_simple_vars(v, vars);
                if is_safe_temp_target(&exp, temp_vars) { temp_vars.insert(k.to_string()); } else { temp_vars.remove(k); }
                if !exp.contains("$(") && !exp.contains('`') { vars.insert(k.to_string(), exp); } else { vars.remove(k); }
            }
            idx += 1; continue;
        }
        break;
    }
    while idx < seg.len() {
        let w = seg[idx].to_ascii_lowercase();
        if !matches!(w.as_str(), "sudo" | "env" | "command" | "nohup" | "nice" | "time") { break; }
        idx += 1;
        while idx < seg.len() {
            let t = seg[idx].as_str();
            if (w == "env" && matches!(t, "-u" | "-C")) || (w == "sudo" && matches!(t, "-u" | "-g")) || (w == "nice" && t == "-n") { idx += 2; }
            else if t.starts_with('-') || parse_env_assign(t).is_some() { idx += 1; } else { break; }
        }
    }
    seg.get(idx).map(|h| (h.to_ascii_lowercase(), &seg[idx + 1..]))
}

pub(super) fn seg_head<'a>(seg: &'a [String], temp_vars: &mut HashSet<String>) -> Option<(String, &'a [String])> {
    let mut vars = HashMap::new();
    seg_head_with_vars(seg, temp_vars, &mut vars)
}

pub(super) fn update_cwd(cur_cwd: &mut Option<String>, rest: &[String], vars: &HashMap<String, String>, temp_vars: &HashSet<String>) {
    let mut after_dd = false;
    let mut arg: Option<&str> = None;
    for tok in rest {
        if !after_dd && tok == "--" { after_dd = true; continue; }
        if !after_dd && tok.starts_with('-') && tok != "-" { continue; }
        arg = Some(tok.as_str());
        break;
    }
    let Some(raw) = arg.filter(|a| !a.is_empty() && *a != "-") else { *cur_cwd = None; return; };
    let exp = expand_simple_vars(raw, vars);
    if has_parent_traversal(&exp) || exp.contains("$(") || exp.contains('`') || exp.contains(['*', '?', '[', ']', '{', '}']) {
        *cur_cwd = None;
        return;
    }
    if exp.starts_with('/') || exp.starts_with("~/") || exp == "~"
        || parse_var_prefix(&exp).is_some_and(|(v, _)| v.eq_ignore_ascii_case("HOME") || v.eq_ignore_ascii_case("TMPDIR") || temp_vars.contains(&v))
    {
        *cur_cwd = Some(exp);
    } else if !exp.contains('$') {
        if let Some(base) = cur_cwd.as_deref() { *cur_cwd = Some(join_shell_path(base, &exp)); }
    } else {
        *cur_cwd = None;
    }
}

pub(super) fn has_word(hay: &str, word: &str) -> bool {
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
