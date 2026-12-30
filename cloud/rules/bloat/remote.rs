//! Remote shell mutation detection, touched-path extraction, and remote git probe helpers.

use super::budget::git_commit_target;
use super::checkpoint::{parse_git_status_porcelain, repo_relative_path, RepoCheckpointHealth};

fn is_tmp_or_dev_path(p: &str) -> bool {
    let s = p.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`'));
    s.is_empty() || matches!(s, "/dev/null" | "/dev/stderr" | "/dev/stdout" | "/tmp" | "/var/tmp" | "/private/tmp") || s.starts_with("/tmp/") || s.starts_with("/var/tmp/") || s.starts_with("/private/tmp/")
}

fn shell_redirect_targets(cmd: &str) -> Vec<String> {
    let (mut out, mut q, mut esc, chars, mut i) = (Vec::new(), None::<char>, false, cmd.chars().collect::<Vec<_>>(), 0);
    while i < chars.len() {
        let c = chars[i];
        if esc { esc = false; i += 1; continue; }
        if let Some(qc) = q { if c == '\\' && qc == '"' { esc = true; } else if c == qc { q = None; } i += 1; continue; }
        if c == '\\' { esc = true; i += 1; continue; }
        if c == '\'' || c == '"' { q = Some(c); i += 1; continue; }
        if c == '>' {
            i += 1; if i < chars.len() && chars[i] == '>' { i += 1; }
            if i < chars.len() && chars[i] == '&' { i += 1; while i < chars.len() && chars[i].is_ascii_digit() { i += 1; } continue; }
            while i < chars.len() && chars[i].is_whitespace() { i += 1; }
            let (mut tok, mut tq) = (String::new(), None::<char>);
            while i < chars.len() {
                let ch = chars[i];
                if let Some(qc) = tq { if ch == qc { tq = None; } else { tok.push(ch); } i += 1; continue; }
                if ch == '\'' || ch == '"' { tq = Some(ch); i += 1; continue; }
                if ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | ')' | '<' | '>') { break; }
                tok.push(ch); i += 1;
            }
            if !tok.is_empty() { out.push(tok); }
            continue;
        }
        i += 1;
    }
    out
}

pub fn is_remote_shell_mutating(cmd: &str) -> bool {
    let t = cmd.trim();
    if t.is_empty() || git_commit_target(t, "").is_some() { return false; }
    if shell_redirect_targets(t).iter().any(|dst| !is_tmp_or_dev_path(dst)) { return true; }
    let low = t.to_ascii_lowercase();
    for seg in low.split([';', '\n', '|']).flat_map(|s| s.split("&&")) {
        let mut toks = seg.split_whitespace().peekable();
        while toks.peek().is_some_and(|w| *w == "sudo" || *w == "env" || (w.contains('=') && !w.starts_with('-'))) { toks.next(); }
        let Some(b) = toks.next().map(|w| w.rsplit('/').next().unwrap_or(w)) else { continue };
        if matches!(b, "tee" | "cp" | "mv" | "rm" | "mkdir" | "touch" | "patch" | "apply_patch" | "install" | "chmod" | "ln" | "rsync") || (matches!(b, "sed" | "perl") && seg.contains(" -i")) { return true; }
        if b == "git" {
            let mut sub = "";
            while let Some(a) = toks.next() { if matches!(a, "-c" | "-C" | "--git-dir" | "--work-tree") { toks.next(); } else if !a.starts_with('-') { sub = a; break; } }
            if matches!(sub, "apply" | "merge" | "rebase" | "cherry-pick" | "am" | "revert" | "rm" | "mv" | "checkout" | "restore" | "reset" | "stash") { return true; }
        }
        if matches!(b, "python" | "python3" | "node" | "ruby") {
            let body = if seg.contains("<<") { low.as_str() } else { seg };
            if ["write_text", "write_bytes", "writefilesync", "fs.write", ".write(", ".writelines(", "json.dump("].iter().any(|k| body.contains(k))
                || (body.contains("open(") && ["'w", "\"w", "'a", "\"a", "'x", "\"x", "r+", "w+", "a+", "mode="].iter().any(|k| body.contains(k)))
            { return true; }
        }
    }
    false
}

fn clean_remote_dir(raw: &str) -> Option<String> {
    let s = raw.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`')).trim_end_matches('/');
    (!s.is_empty() && s != "/" && s != "." && !is_tmp_or_dev_path(s)).then(|| s.to_string())
}

fn repo_root_from_path(raw: &str, fb: Option<&str>) -> Option<String> {
    let p = raw.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`'));
    if p.is_empty() || is_tmp_or_dev_path(p) { return None; }
    if let Some(f) = fb { if repo_relative_path(f, p).is_some() { return Some(f.to_string()); } }
    if let Some(rest) = p.strip_prefix("/Users/") { let mut s = rest.split('/').filter(|x| !x.is_empty()); if let (Some(u), Some(r)) = (s.next(), s.next()) { return Some(format!("/Users/{u}/{r}")); } }
    p.strip_prefix("~/").and_then(|rest| rest.split('/').find(|x| !x.is_empty())).map(|r| format!("~/{r}"))
}

pub fn extract_remote_repo_folder(path_or_cmd: &str, fallback_folder: &str) -> Option<String> {
    let trimmed = path_or_cmd.trim();
    if trimmed.is_empty() { return None; }
    let (fb, mut prev_cd, mut prev_c) = (clean_remote_dir(fallback_folder), false, false);
    for raw in trimmed.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|')) {
        let tok = raw.trim_matches(|c| matches!(c, '"' | '\''));
        if tok.is_empty() { continue; }
        if prev_cd { prev_cd = false; if !tok.starts_with('-') { if let Some(d) = clean_remote_dir(tok) { return Some(d); } } continue; }
        if prev_c { prev_c = false; if let Some(d) = clean_remote_dir(tok) { return Some(d); } continue; }
        if tok == "cd" { prev_cd = true; } else if tok == "-C" { prev_c = true; } else if let Some(r) = tok.strip_prefix("-C").filter(|r| r.starts_with('/') || r.starts_with('~')) { if let Some(d) = clean_remote_dir(r) { return Some(d); } }
    }
    if !trimmed.chars().any(char::is_whitespace) {
        if let Some(d) = repo_root_from_path(trimmed, fb.as_deref()) { return Some(d); }
        return (!(is_tmp_or_dev_path(trimmed) || trimmed.starts_with('/') || trimmed.starts_with("~/"))).then_some(fb).flatten();
    }
    for dst in shell_redirect_targets(trimmed) { if let Some(d) = repo_root_from_path(&dst, fb.as_deref()) { return Some(d); } }
    for raw in trimmed.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | ',' | '=')) {
        let tok = raw.trim_matches(|c| matches!(c, '"' | '\'' | '`'));
        if (tok.starts_with('/') || tok.starts_with("~/")) && !is_tmp_or_dev_path(tok) { if let Some(d) = repo_root_from_path(tok, fb.as_deref()) { return Some(d); } }
    }
    None
}

pub fn extract_remote_shell_touched_paths(cmd: &str, repo_folder: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |p: String| { if !p.is_empty() && !out.contains(&p) { out.push(p); } };
    for dst in shell_redirect_targets(cmd) { if !is_tmp_or_dev_path(&dst) && repo_relative_path(repo_folder, &dst).is_some() { push(dst); } }
    for raw in cmd.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | ',' | '=')) {
        let tok = raw.trim_matches(|c| matches!(c, '"' | '\'' | '`'));
        if (tok.starts_with('/') || tok.starts_with("~/")) && !is_tmp_or_dev_path(tok) && repo_relative_path(repo_folder, tok).is_some_and(|r| !r.is_empty()) { push(tok.to_string()); }
    }
    out
}

pub fn remote_repo_probe_command(folder: &str) -> String {
    let esc = folder.trim().replace('\'', "'\\''");
    format!("d='{esc}'; git -C \"$d\" rev-parse --is-inside-work-tree >/dev/null 2>&1 || {{ printf 'HIVE_NOT_GIT\\n'; exit 0; }}; st=$(git -C \"$d\" status --porcelain 2>/dev/null); df=$(printf '%s\\n' \"$st\" | awk 'NF{{c++}} END{{print c+0}}'); dl=$(git -C \"$d\" diff HEAD --numstat 2>/dev/null | awk '$1 ~ /^[0-9]+$/ {{s+=$1+$2}} END {{print s+0}}'); lc=$(git -C \"$d\" log -1 --format=%ct 2>/dev/null || echo 0); ah=$(git -C \"$d\" rev-list --count @{{u}}..HEAD 2>/dev/null || echo 0); pu=$(if [ \"${{ah:-0}}\" -gt 0 ]; then git -C \"$d\" rev-list --reverse --format=%ct @{{u}}..HEAD 2>/dev/null | awk '/^[0-9]+$/ {{print; exit}}'; else echo 0; fi); printf 'HIVE_GIT %s %s %s %s %s %s\\n' \"$df\" \"${{dl:-0}}\" \"${{lc:-0}}\" \"${{ah:-0}}\" \"${{pu:-0}}\" \"$(date +%s)\"; if [ -n \"$st\" ]; then printf '%s\\n' \"$st\" | head -n 64 | sed 's/^/HIVE_STATUS:/'; fi")
}

pub fn parse_remote_repo_probe(output: &str) -> Option<RepoCheckpointHealth> {
    let cols: Vec<&str> = output.lines().find(|l| l.trim_start().starts_with("HIVE_GIT "))?.split_whitespace().collect();
    if cols.len() < 7 { return None; }
    let (df, dl, lc, ah, pu, now_s): (usize, usize, u64, usize, u64, u64) = (cols[1].parse().ok()?, cols[2].parse().ok()?, cols[3].parse().ok()?, cols[4].parse().ok()?, cols[5].parse().ok()?, cols[6].parse().ok()?);
    let status_raw = output.lines().filter_map(|l| l.trim_start().strip_prefix("HIVE_STATUS:")).collect::<Vec<_>>().join("\n");
    let dirty_entries = parse_git_status_porcelain(&status_raw);
    let dirty_files = if dirty_entries.is_empty() { df } else { df.max(dirty_entries.len()) };
    Some(RepoCheckpointHealth { dirty_files, dirty_lines: dl, secs_since_last_commit: (lc > 0).then(|| now_s.saturating_sub(lc)), commits_ahead: ah, secs_since_last_push: (ah > 0 && pu > 0).then(|| now_s.saturating_sub(pu)), dirty_entries })
}
