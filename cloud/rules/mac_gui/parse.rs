//! Shell command segmentation, wrapper stripping, and small script reading helpers for macOS GUI guards.

use std::path::Path;

pub(super) struct ShellSeg {
    pub(super) toks: Vec<String>,
    pub(super) heredoc: String,
    pub(super) piped_from_prev: bool,
}

pub(super) fn parse_shell_cmds(cmd: &str) -> Vec<ShellSeg> {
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

pub(super) fn strip_wrappers(toks: &[String]) -> Option<(String, &[String])> {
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

pub(super) fn has_word(hay: &str, word: &str) -> bool {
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

pub(super) fn is_temp_path(p: &str) -> bool {
    let t = p.trim().trim_matches(&['"', '\''][..]);
    let low = t.to_ascii_lowercase();
    low.starts_with("/tmp/")
        || low.starts_with("/private/tmp/")
        || low.starts_with("/var/tmp/")
        || low.starts_with("$tmpdir/")
        || low.starts_with("${tmpdir}/")
}

pub(super) fn redirect_targets(toks: &[String]) -> Vec<&str> {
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

pub(super) fn is_readonly_head(base: &str) -> bool {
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

pub(super) fn read_small_file(path: &str) -> Option<String> {
    let p = Path::new(path.trim().trim_matches(&['"', '\''][..]));
    let meta = std::fs::metadata(p).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 { return None; }
    std::fs::read_to_string(p).ok()
}

pub(super) fn collect_flag_values(rest: &[String], flag: &str) -> String {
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
