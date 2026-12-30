use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

pub fn is_protected_path(path: &str) -> bool {
    let norm = crate::normalize_rel_path(path);
    let base = norm.rsplit('/').next().unwrap_or("");
    base.eq_ignore_ascii_case("SPECS.md") || base.eq_ignore_ascii_case("AGENTS.md")
}

fn git_subcommand(rest: &[String]) -> Option<(usize, &str)> {
    let mut j = 0usize;
    while j < rest.len() {
        let t = rest[j].to_ascii_lowercase();
        if matches!(t.as_str(), "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--config-env") { j += 2; continue; }
        if t.starts_with('-') { j += 1; continue; }
        return Some((j, rest[j].as_str()));
    }
    None
}

fn is_readonly_inspect_seg(base_head: &str, rest: &[String]) -> bool {
    if matches!(base_head, "grep" | "egrep" | "fgrep" | "rg" | "ag" | "ack" | "echo" | "printf" | "cat" | "head" | "tail" | "ls" | "stat" | "file" | "wc" | "which" | "type") {
        return true;
    }
    base_head == "git" && git_subcommand(rest).is_some_and(|(_, sub)| {
        matches!(sub.to_ascii_lowercase().as_str(), "grep" | "log" | "show" | "diff" | "status" | "blame" | "branch" | "rev-parse" | "ls-files" | "describe" | "shortlog")
    })
}

pub fn git_push_target(cmd: &str) -> Option<(bool, String)> {
    let mut temp_vars = HashSet::new();
    for seg in shell_segments(cmd) {
        let Some((head_low, rest)) = seg_head(&seg, &mut temp_vars) else { continue };
        let first = head_low.trim_start_matches('(');
        if first != "git" && !first.ends_with("/git") { continue; }
        let Some((j, sub)) = git_subcommand(rest) else { continue };
        if !sub.eq_ignore_ascii_case("push") { continue; }
        let push_args = &rest[j + 1..];
        if push_args.iter().any(|t| matches!(t.to_ascii_lowercase().as_str(), "-n" | "--dry-run")) { continue; }
        let force = push_args.iter().any(|t| {
            let l = t.to_ascii_lowercase();
            l == "--force" || l.starts_with("--force-") || (l.starts_with('-') && !l.starts_with("--") && l.contains('f'))
        });
        let target = push_args.iter().filter(|t| !t.starts_with('-')).take(2).map(String::as_str).collect::<Vec<_>>().join(" ");
        return Some((force, target));
    }
    None
}

fn shell_segments(cmd: &str) -> Vec<Vec<String>> {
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

fn has_parent_traversal(path: &str) -> bool { path.split(['/', '\\']).any(|seg| seg == "..") }
fn has_concrete_subpath(rest: &str) -> bool {
    let t = rest.trim_matches('/');
    !t.is_empty() && !t.contains(['{', '}']) && !t.split('/').any(|s| s.starts_with("..") || s.starts_with(".*") || s.starts_with(".?"))
        && t.split('/').find(|s| !s.is_empty() && *s != ".").is_some_and(|f| !f.starts_with(['*', '?', '[']) && f.chars().any(|c| c.is_ascii_alphanumeric()))
}
fn home_relative_subpath(t: &str) -> Option<&str> {
    if let Some(r) = t.strip_prefix("~/") { return (!r.contains('$')).then_some(r); }
    parse_var_prefix(t).filter(|(v, a)| v.eq_ignore_ascii_case("HOME") && !a.contains('$')).and_then(|(_, a)| a.strip_prefix('/'))
}
fn is_regenerable_dir_name(seg: &str) -> bool {
    if seg.is_empty() || seg.contains(['*', '?', '[', ']', '{', '}']) { return false; }
    matches!(
        seg,
        "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | ".pytype" | ".hypothesis"
            | ".tox" | ".nox" | ".eggs" | "htmlcov"
            | "target" | "node_modules" | ".next" | ".nuxt" | ".output" | ".svelte-kit" | ".vite"
            | ".turbo" | ".parcel-cache" | ".astro" | ".vercel" | ".wrangler" | ".webpack"
            | ".rollup.cache" | ".eslintcache" | ".stylelintcache" | ".angular" | ".expo"
            | ".docusaurus" | ".storybook-static" | ".build" | "dist" | "coverage" | ".nyc_output"
            | "deriveddata" | ".gradle" | ".dart_tool" | "pods"
            | "zig-cache" | ".zig-cache" | "zig-out" | ".sass-cache"
    ) || (seg.len() > 9 && (seg.ends_with(".egg-info") || seg.ends_with(".dist-info")) && seg.as_bytes()[0].is_ascii_alphanumeric())
      || (seg.len() > 5 && seg.ends_with(".dsym") && seg.as_bytes()[0].is_ascii_alphanumeric())
      || (seg.len() > 12 && seg.starts_with("cmake-build-") && seg[12..].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
}
fn is_regenerable_file_name(seg: &str) -> bool {
    if seg.is_empty() || seg.contains(['*', '?', '[', ']', '{', '}']) { return false; }
    seg == ".ds_store"
        || (seg.len() > 4 && (seg.ends_with(".pyc") || seg.ends_with(".pyo")) && seg.as_bytes()[0].is_ascii_alphanumeric())
        || (seg.len() > 12 && seg.ends_with(".tsbuildinfo") && seg.as_bytes()[0].is_ascii_alphanumeric())
}
fn is_home_dot_cache(segs: &[&str], home_rel: bool) -> bool {
    if home_rel { return segs.first() == Some(&".cache"); }
    (segs.len() == 3 && matches!(segs[0], "users" | "home") && segs[2] == ".cache")
        || (segs.len() == 2 && segs[0] == "root" && segs[1] == ".cache")
}
fn is_regenerable_path(low: &str, home_rel: bool) -> bool {
    let tr = low.trim_end_matches('/');
    let rel = tr.strip_prefix("./").unwrap_or(tr);
    if rel.is_empty() || rel.contains(['{', '}']) { return false; }
    let segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
    if segs.is_empty() { return false; }
    let has_glob = |s: &str| s.contains(['*', '?', '[', ']']);
    let last = *segs.last().unwrap();
    let parents_clean = segs[..segs.len() - 1].iter().all(|s| !has_glob(s));
    if parents_clean && (is_regenerable_dir_name(last) || is_regenerable_file_name(last)) {
        return true;
    }
    if parents_clean && last == ".cache" && !is_home_dot_cache(&segs, home_rel) && !low.contains("huggingface") && !low.contains("codex-runtimes") {
        return true;
    }
    for i in 0..segs.len().saturating_sub(1) {
        if has_glob(segs[i]) { break; }
        if segs[i] == "scratch" || is_regenerable_dir_name(segs[i]) {
            let rest = segs[i + 1..].join("/");
            if has_concrete_subpath(&rest) { return true; }
        }
    }
    false
}

fn parse_var_prefix(tok: &str) -> Option<(String, &str)> {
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

// Allow deleting temporary, scratch, and regenerable build/cache paths without approval.
fn is_safe_temp_target(raw: &str, temp_vars: &HashSet<String>) -> bool {
    let t = raw.trim().trim_matches(&['"', '\''][..]);
    if t.is_empty() || has_parent_traversal(t) || t.contains("$(") || t.contains('`') { return false; }
    if let Some(sub) = home_relative_subpath(t) {
        if sub.contains(['{', '}']) { return false; }
        let (low, tr) = (sub.to_ascii_lowercase(), sub.to_ascii_lowercase().trim_end_matches('/').to_string());
        return tr == ".config/hive/pending-update" || low.strip_prefix(".config/hive/pending-update/").is_some_and(has_concrete_subpath)
            || matches!(tr.as_str(), ".npm/_npx" | ".npm/_cacache" | ".npm/_logs")
            || [".npm/_npx/", ".npm/_cacache/", ".npm/_logs/"].iter().any(|p| low.strip_prefix(p).is_some_and(has_concrete_subpath))
            || low.strip_prefix("library/caches/").is_some_and(has_concrete_subpath)
            || low.strip_prefix("library/developer/xcode/deriveddata/").is_some_and(has_concrete_subpath)
            || is_regenerable_path(&low, true);
    }
    if let Some((var, after)) = parse_var_prefix(t) {
        if after.contains('$') || after.contains(['{', '}']) { return false; }
        if var.eq_ignore_ascii_case("TMPDIR") { return after.starts_with('/') && has_concrete_subpath(after); }
        if !temp_vars.contains(&var) { return false; }
        if after.is_empty() { return true; }
        if after.starts_with('/') { return has_concrete_subpath(after); }
        if after.starts_with(['-', '.', '_']) {
            let (suf, rest) = after.split_once('/').map_or((after, ""), |(s, r)| (s, r));
            let suf_ok = !suf.is_empty() && suf.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'));
            return suf_ok && (rest.is_empty() || has_concrete_subpath(rest));
        }
        return false;
    }
    if t.contains('$') || t.starts_with('~') || t.contains(['{', '}']) { return false; }
    let low = t.to_ascii_lowercase();
    let tr = low.trim_end_matches('/');
    ["/tmp/", "/private/tmp/", "/var/tmp/"].iter().any(|r| low.strip_prefix(r).is_some_and(has_concrete_subpath))
        || ["/var/folders/", "/private/var/folders/"].iter().any(|r| low.strip_prefix(r).is_some_and(|rest| rest.find("/t/").or_else(|| rest.find("/c/")).is_some_and(|p| has_concrete_subpath(&rest[p + 3..]))))
        || tr.ends_with("/.config/hive/pending-update") || low.find("/.config/hive/pending-update/").is_some_and(|p| has_concrete_subpath(&low[p + 30..]))
        || ["/.npm/_npx", "/.npm/_cacache", "/.npm/_logs"].iter().any(|p| tr.ends_with(p) || low.find(&format!("{p}/")).is_some_and(|i| has_concrete_subpath(&low[i + p.len() + 1..])))
        || low.find("/library/caches/").is_some_and(|p| has_concrete_subpath(&low[p + 16..]))
        || low.find("/library/developer/xcode/deriveddata/").is_some_and(|p| has_concrete_subpath(&low[p + 37..]))
        || is_regenerable_path(&low, false)
        || (low.contains("smoke") && tr.ends_with(".app"))
}

fn expand_simple_vars(raw: &str, vars: &HashMap<String, String>) -> String {
    let mut cur = raw.trim().trim_matches(&['"', '\''][..]).to_string();
    for _ in 0..3 {
        let Some((name, after)) = parse_var_prefix(&cur) else { break };
        let Some(val) = vars.get(&name) else { break };
        cur = format!("{val}{after}");
    }
    cur
}

fn join_shell_path(base: &str, rel: &str) -> String {
    let b = base.trim_end_matches('/');
    let r = rel.trim_start_matches("./").trim_end_matches('/');
    if b.is_empty() { r.to_string() } else if r.is_empty() { b.to_string() } else { format!("{b}/{r}") }
}

fn resolve_concrete_path(raw: &str, cur_cwd: Option<&str>, vars: &HashMap<String, String>) -> Option<String> {
    let exp = expand_simple_vars(raw, vars);
    if exp.is_empty() || has_parent_traversal(&exp) || exp.contains("$(") || exp.contains('`') || exp.contains(['*', '?', '[', ']', '{', '}']) { return None; }
    if exp.starts_with('/') { return Some(exp); }
    if let Some(sub) = home_relative_subpath(&exp) {
        let h = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok()?;
        let h = h.trim_end_matches(&['/', '\\'][..]);
        return (!h.is_empty() && has_concrete_subpath(sub)).then(|| format!("{h}/{sub}"));
    }
    if exp.starts_with(['~', '$']) || exp.contains('$') || !has_concrete_subpath(&exp) { return None; }
    let base = cur_cwd?;
    let joined = join_shell_path(base, &exp);
    if let Some(sub) = home_relative_subpath(&joined) {
        let h = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok()?;
        let h = h.trim_end_matches(&['/', '\\'][..]);
        return (!h.is_empty() && has_concrete_subpath(sub)).then(|| format!("{h}/{sub}"));
    }
    (!joined.contains('$') && !joined.starts_with('~')).then_some(joined)
}

fn parse_env_assign(tok: &str) -> Option<(&str, &str)> {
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

fn seg_head_with_vars<'a>(seg: &'a [String], temp_vars: &mut HashSet<String>, vars: &mut HashMap<String, String>) -> Option<(String, &'a [String])> {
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

fn seg_head<'a>(seg: &'a [String], temp_vars: &mut HashSet<String>) -> Option<(String, &'a [String])> {
    let mut vars = HashMap::new();
    seg_head_with_vars(seg, temp_vars, &mut vars)
}

fn parse_rm_args<'a>(rest: &'a [String], temp_vars: &HashSet<String>) -> (bool, bool, Vec<&'a str>) {
    let (mut has_r, mut has_f, mut after_dd, mut skip_next, mut non_temp) = (false, false, false, false, Vec::new());
    for tok in rest {
        if skip_next { skip_next = false; continue; }
        if matches!(tok.as_str(), ">" | ">>" | "1>" | "1>>" | "2>" | "2>>" | "&>" | "&>>" | "<") { skip_next = true; continue; }
        if tok.starts_with("2>") || tok.starts_with("1>") || tok.starts_with("&>") || tok.starts_with('>') || tok.starts_with('<') { continue; }
        let low = tok.to_ascii_lowercase();
        if !after_dd && low == "--" { after_dd = true; continue; }
        if !after_dd && low.starts_with('-') {
            if low == "--recursive" { has_r = true; }
            else if low == "--force" { has_f = true; }
            else if !low.starts_with("--") { has_r |= low.contains('r'); has_f |= low.contains('f'); }
            continue;
        }
        if !tok.trim().is_empty() && !is_safe_temp_target(tok.trim(), temp_vars) { non_temp.push(tok.as_str()); }
    }
    (has_r, has_f, non_temp)
}

fn update_cwd(cur_cwd: &mut Option<String>, rest: &[String], vars: &HashMap<String, String>, temp_vars: &HashSet<String>) {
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

fn collect_redirect_targets(seg: &[String], seg_idx: usize, cur_cwd: Option<&str>, vars: &HashMap<String, String>, out: &mut Vec<(usize, String)>) {
    let mut i = 0usize;
    while i < seg.len() {
        let t = seg[i].as_str();
        let cand = if matches!(t, ">" | ">>" | "1>" | "1>>") {
            i += 1;
            seg.get(i).map(String::as_str)
        } else if let Some(r) = t.strip_prefix("1>>").or_else(|| t.strip_prefix("1>")).or_else(|| t.strip_prefix(">>")).or_else(|| t.strip_prefix('>')) {
            (!r.is_empty() && !r.starts_with('&')).then_some(r)
        } else {
            None
        };
        if let Some(c) = cand {
            if let Some(res) = resolve_concrete_path(c, cur_cwd, vars) { out.push((seg_idx, res)); }
        }
        i += 1;
    }
}

pub struct ShellPathAnalysis {
    pub rm_targets: Vec<(usize, String, Option<String>)>,
    pub created_targets: Vec<(usize, String)>,
}

pub fn analyze_shell_paths(cmd: &str, initial_cwd: Option<&str>) -> ShellPathAnalysis {
    let mut temp_vars = HashSet::new();
    let mut vars = HashMap::new();
    let mut cur_cwd = initial_cwd.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let (mut rm_targets, mut created_targets) = (Vec::new(), Vec::new());
    for (seg_idx, seg) in shell_segments(cmd).into_iter().enumerate() {
        let Some((head_low, rest)) = seg_head_with_vars(&seg, &mut temp_vars, &mut vars) else { continue };
        collect_redirect_targets(&seg, seg_idx, cur_cwd.as_deref(), &vars, &mut created_targets);
        if head_low == "cd" {
            update_cwd(&mut cur_cwd, rest, &vars, &temp_vars);
            continue;
        }
        if head_low == "mkdir" || head_low.ends_with("/mkdir") || head_low == "touch" || head_low.ends_with("/touch") {
            let is_mkdir = head_low == "mkdir" || head_low.ends_with("/mkdir");
            let (mut after_dd, mut skip_next) = (false, false);
            for tok in rest {
                if skip_next { skip_next = false; continue; }
                if matches!(tok.as_str(), ">" | ">>" | "1>" | "1>>" | "2>" | "2>>" | "&>" | "&>>" | "<") { skip_next = true; continue; }
                if tok.starts_with("2>") || tok.starts_with("1>") || tok.starts_with("&>") || tok.starts_with('>') || tok.starts_with('<') { continue; }
                if !after_dd && tok == "--" { after_dd = true; continue; }
                if !after_dd && tok.starts_with('-') {
                    if (is_mkdir && tok == "-m") || (!is_mkdir && matches!(tok.as_str(), "-t" | "-d" | "-r")) { skip_next = true; }
                    continue;
                }
                if let Some(res) = resolve_concrete_path(tok, cur_cwd.as_deref(), &vars) {
                    created_targets.push((seg_idx, res));
                }
            }
            continue;
        }
        if head_low != "rm" && !head_low.ends_with("/rm") { continue; }
        let (has_r, has_f, non_temp) = parse_rm_args(rest, &temp_vars);
        if !(has_r && has_f) { continue; }
        for tok in non_temp {
            let exp = expand_simple_vars(tok, &vars);
            if exp != tok && is_safe_temp_target(&exp, &temp_vars) { continue; }
            if !exp.starts_with(['/', '~', '$']) && !exp.contains('$') && !has_parent_traversal(&exp) && has_concrete_subpath(&exp) {
                if let Some(cwd) = cur_cwd.as_deref() {
                    let joined = join_shell_path(cwd, &exp);
                    if is_safe_temp_target(&joined, &temp_vars) { continue; }
                }
            }
            let resolved = resolve_concrete_path(tok, cur_cwd.as_deref(), &vars);
            rm_targets.push((seg_idx, tok.to_string(), resolved));
        }
    }
    ShellPathAnalysis { rm_targets, created_targets }
}

pub fn destructive_rm_targets(cmd: &str) -> Vec<String> {
    analyze_shell_paths(cmd, None).rm_targets.into_iter().map(|(_, raw, _)| raw).collect()
}

pub fn is_hive_restart_shell(cmd: &str) -> Option<&'static str> {
    for seg in shell_segments(cmd) {
        let mut approve_restart = false;
        let mut idx = 0usize;
        while idx < seg.len() {
            if let Some((k, v)) = parse_env_assign(&seg[idx]) {
                if k == "HIVE_APPROVE_RESTART" && v == "1" {
                    approve_restart = true;
                }
                idx += 1;
                continue;
            }
            break;
        }
        while idx < seg.len() && matches!(seg[idx].to_ascii_lowercase().as_str(), "sudo" | "env" | "command" | "nohup") {
            idx += 1;
        }
        let Some(head) = seg.get(idx) else { continue };
        let head_low = head.to_ascii_lowercase();
        let rest: Vec<String> = seg[idx + 1..].iter().map(|t| t.to_ascii_lowercase()).collect();
        if matches!(head_low.as_str(), "sh" | "bash" | "zsh" | "/bin/sh" | "/bin/bash" | "/bin/zsh")
            || head_low.ends_with("/package.sh")
            || head_low == "package.sh"
        {
            let is_pkg = head_low.ends_with("package.sh") || rest.iter().any(|t| t.ends_with("package.sh"));
            let is_mac_install = rest.iter().any(|t| t == "mac-install");
            let if_closed = rest.iter().any(|t| t == "--if-closed");
            if is_pkg && is_mac_install && (!if_closed || approve_restart) {
                return Some("Restart and reinstall Hive.app on your Mac (approve only when ready for Hive to relaunch)");
            }
        }
        if head_low == "open" || head_low == "/usr/bin/open" {
            let targets_hive = rest.iter().any(|t| t.contains("hive.app"));
            if targets_hive && rest.iter().any(|t| t == "--replace") {
                return Some("Restart and replace running Hive.app on your Mac");
            }
        }
        if matches!(head_low.as_str(), "killall" | "pkill" | "/usr/bin/killall" | "/usr/bin/pkill")
            && rest.iter().any(|t| t.contains("hiveide") || t == "hive" || t.contains("hive.app"))
        {
            return Some("Quit or restart Hive.app on your Mac");
        }
        if (head_low == "osascript" || head_low == "/usr/bin/osascript")
            && rest.iter().any(|t| t.contains("quit") && t.contains("hive"))
        {
            return Some("Quit Hive.app on your Mac");
        }
    }
    None
}

pub fn classify_ui_publish_action(label: &str, role: &str, context: &str) -> Option<String> {
    let clean = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let low = clean.to_ascii_lowercase();
    if low.is_empty() || low.len() > 80 {
        return None;
    }
    let role_low = role.trim().to_ascii_lowercase();
    if matches!(role_low.as_str(), "tab" | "menuitemradio" | "checkbox" | "radio" | "switch" | "combobox" | "option" | "treeitem") {
        return None;
    }
    const IGNORE_EXACT: &[&str] = &[
        "published", "draft", "drafts", "save", "save draft", "save as draft", "saved",
        "sent", "posts", "messages", "inbox", "next", "back", "continue", "cancel",
        "close", "done", "ok", "preview", "edit", "settings", "search", "filter",
        "download", "upload", "reload", "refresh", "send feedback", "publish settings",
        "publish date", "publish options", "post settings",
    ];
    if IGNORE_EXACT.contains(&low.as_str())
        || low.starts_with("save draft")
        || low.starts_with("save as draft")
        || low.contains("send feedback")
        || low.contains("resend code")
        || low.contains("send code")
        || low.contains("send verification")
    {
        return None;
    }
    let is_link = matches!(role_low.as_str(), "a" | "link");
    let matched_action: Option<&str> = if matches!(
        low.as_str(),
        "publish" | "publish now" | "publish all" | "publish episode" | "publish post" | "publish article"
            | "publish video" | "publish changes" | "publish site" | "publish release"
            | "publish & notify" | "schedule & publish" | "go live"
    ) || (!is_link && low.starts_with("publish ") && !low.contains("setting") && !low.contains("date") && !low.contains("filter")) {
        Some("Publish")
    } else if !is_link && (matches!(
        low.as_str(),
        "post" | "post now" | "post all" | "post reply" | "post comment" | "post update" | "tweet" | "repost"
            | "send announcement" | "send" | "send now" | "send all" | "send to all" | "send to everyone"
            | "send to members" | "send email" | "send message" | "send newsletter" | "send broadcast"
            | "send campaign" | "send blast" | "send reply" | "send invite" | "reply all" | "broadcast"
            | "notify all" | "notify everyone" | "notify members" | "confirm & send" | "confirm and send"
            | "send & notify" | "send message to all" | "email everyone" | "email all" | "email members"
            | "email club" | "email subscribers" | "announce" | "announce event" | "announce to all"
            | "announce to everyone"
    ) || ((low.starts_with("send ") || low.starts_with("post ") || low.starts_with("email ") || low.starts_with("announce "))
        && !low.contains("setting") && !low.contains("option") && !low.contains("history")
        && !low.contains("draft") && !low.contains("preview") && !low.contains("filter")
        && !low.contains("test") && !low.contains("template") && !low.contains("address")
        && !low.contains("preference") && !low.contains("inbox"))) {
        Some("Send or post")
    } else if matches!(
        low.as_str(),
        "place order" | "pay now" | "complete purchase" | "confirm purchase" | "confirm & pay" | "buy now"
    ) {
        Some("Complete purchase")
    } else if matches!(
        low.as_str(),
        "delete permanently" | "delete account" | "delete episode" | "delete channel"
            | "delete repository" | "remove permanently" | "unpublish"
    ) {
        Some("Delete or unpublish")
    } else {
        None
    };
    let verb = matched_action?;
    Some(super::outbound::title_for_ui_action(verb, &clean, context))
}

pub fn classify_browser_js_publish(code: &str, context: &str) -> Option<String> {
    let low = code.to_ascii_lowercase();
    let outbound_endpoint = [
        "publishepisode", "/publish", "publish_episode", "/announce", "?/announce", "/announcement",
        "/send-announcement", "/newsletter", "/broadcast", "/mail/send", "/emails", "?/send",
        "?/notify", "?/email", "?/publish", "?/broadcast", "?/blast",
        "sendmessage", "createtweet", "posttweet", "sendemail", "submitorder",
        "resend.com", "sendgrid.com", "mailgun.net", "postmarkapp.com",
        "discord.com/api/webhooks", "slack.com/api/chat.postmessage",
    ].iter().any(|k| low.contains(k));
    let has_mutation_verb = [
        "'post'", "\"post\"", "`post`", "'put'", "\"put\"", "`put`", "'delete'", "\"delete\"", "`delete`",
        "axios.post", "sendbeacon(", ".submit(", ".requestsubmit(",
    ].iter().any(|k| low.contains(k));
    let has_mutation_fetch = (low.contains("fetch(") || low.contains("fetch (") || low.contains("xmlhttprequest")
        || low.contains("axios.post") || low.contains("sendbeacon(") || low.contains(".submit(") || low.contains(".requestsubmit("))
        && has_mutation_verb
        && outbound_endpoint;
    let has_publish_click = low.contains(".click()")
        && [
            "'publish'", "\"publish\"", "'publish now'", "\"publish now\"", "'post all'", "\"post all\"",
            "'send'", "\"send\"", "'send now'", "\"send now\"", "'send email'", "\"send email\"",
            "'send announcement'", "\"send announcement\"", "'send newsletter'", "\"send newsletter\"",
            "'send to all'", "\"send to all\"", "'broadcast'", "\"broadcast\"", "'notify all'", "\"notify all\"",
            "'announce'", "\"announce\"", "'confirm & send'", "\"confirm & send\"",
            "'email everyone'", "\"email everyone\"", "'email all'", "\"email all\"",
        ]
            .iter()
            .any(|k| low.contains(k));
    if has_mutation_fetch || has_publish_click {
        return Some(super::outbound::title_for_js_action(code, context));
    }
    None
}

pub fn has_sql_drop(cmd: &str) -> (bool, bool) {
    let (mut table, mut db, mut temp_vars) = (false, false, HashSet::new());
    for seg in shell_segments(cmd) {
        let Some((head_low, rest)) = seg_head(&seg, &mut temp_vars) else { continue };
        let base = head_low.trim_start_matches('(').rsplit('/').next().unwrap_or(head_low.as_str());
        if is_readonly_inspect_seg(base, rest) { continue; }
        let line = seg.join(" ").to_ascii_lowercase();
        if line.contains("drop table") { table = true; }
        if line.contains("drop database") { db = true; }
    }
    (table, db)
}

pub fn is_destructive_shell(cmd: &str) -> Option<&'static str> {
    if !destructive_rm_targets(cmd).is_empty() {
        return Some("destructive rm -rf");
    }
    if git_push_target(cmd).is_some_and(|(force, _)| force) { return Some("force git push"); }
    let (dt, dd) = has_sql_drop(cmd);
    if dt || dd { return Some("destructive SQL drop"); }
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

fn cmd_base_name(tok: &str) -> String {
    let t = tok.trim_matches(&['(', ')'][..]).to_ascii_lowercase();
    let b = t.rsplit(&['/', '\\'][..]).next().unwrap_or(t.as_str());
    let b = b.strip_suffix(".exe").or_else(|| b.strip_suffix(".cmd")).or_else(|| b.strip_suffix(".bat")).unwrap_or(b);
    b.split_once('@').filter(|(p, v)| !p.is_empty() && !v.is_empty()).map_or(b, |(p, _)| p).to_string()
}
fn strip_shell_redirects(rest: &[String]) -> Vec<String> {
    let (mut out, mut skip) = (Vec::with_capacity(rest.len()), false);
    for tok in rest {
        if skip { skip = false; continue; }
        if matches!(tok.as_str(), ">" | ">>" | "1>" | "1>>" | "2>" | "2>>" | "&>" | "&>>" | "<") { skip = true; continue; }
        if tok.starts_with("2>") || tok.starts_with("1>") || tok.starts_with("&>") || tok.starts_with(['>', '<']) { continue; }
        out.push(tok.clone());
    }
    if let Some(last) = out.last_mut() { *last = last.trim_end_matches(')').to_string(); }
    out
}
pub(super) fn is_non_prod_name(val: &str) -> bool {
    let raw = val.trim().trim_matches(&['"', '\''][..]).to_ascii_lowercase();
    let v = raw.strip_suffix(".workers.dev").or_else(|| raw.strip_suffix(".pages.dev")).unwrap_or(&raw);
    !v.is_empty() && v.split(|c: char| !c.is_ascii_alphanumeric()).any(|p| matches!(p, "staging"|"stage"|"stg"|"preview"|"dev"|"development"|"canary"|"test"|"testing"|"local"|"sandbox"|"qa"))
}
pub(super) fn flag_value<'a>(args: &'a [String], names: &[&str]) -> Option<&'a str> {
    let (mut found, mut i) = (None, 0usize);
    while i < args.len() && args[i] != "--" {
        let (a, low) = (args[i].as_str(), args[i].to_ascii_lowercase());
        for &n in names {
            if low == n { if let Some(v) = args.get(i + 1) { found = Some(v.as_str()); i += 1; } break; }
            if low.strip_prefix(n).is_some_and(|r| r.starts_with('=')) { found = Some(&a[n.len() + 1..]); break; }
        }
        i += 1;
    }
    found
}
pub(super) fn has_flag(args: &[String], names: &[&str]) -> bool {
    args.iter().take_while(|a| a.as_str() != "--").any(|a| { let l = a.to_ascii_lowercase(); names.iter().any(|n| l == *n) })
}
fn is_dry_run_args(args: &[String]) -> bool { has_flag(args, &["--dry-run", "--dry-run=true", "--dry-run=1"]) }
fn next_pos_idx(args: &[String], mut i: usize, val_flags: &[&str], dd: &mut bool) -> Option<usize> {
    while i < args.len() {
        let a = args[i].as_str();
        if !*dd && a == "--" { *dd = true; i += 1; continue; }
        if !*dd && a.starts_with('-') { let l = a.to_ascii_lowercase(); i += if !l.contains('=') && val_flags.iter().any(|f| l == *f) { 2 } else { 1 }; continue; }
        return Some(i);
    }
    None
}
fn skip_flags_to_cmd(args: &[String], val_flags: &[&str]) -> Option<usize> { let mut dd = false; next_pos_idx(args, 0, val_flags, &mut dd) }
fn positional_args<'a>(args: &'a [String], val_flags: &[&str]) -> Vec<&'a str> {
    let (mut out, mut i, mut dd) = (Vec::new(), 0usize, false);
    while let Some(p) = next_pos_idx(args, i, val_flags, &mut dd) { out.push(args[p].as_str()); i = p + 1; }
    out
}
fn is_prod_deploy_script(script: &str) -> bool {
    let low = script.trim().to_ascii_lowercase();
    if low.is_empty() || low.contains(['/', '\\', '.']) { return false; }
    let parts: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()).collect();
    parts.contains(&"deploy") && !is_non_prod_name(&low) && !parts.iter().any(|p| matches!(*p, "dry"|"check"|"status"|"list"|"verify"|"plan"|"build"))
}
fn script_args_exempt(args: &[String]) -> bool {
    let flat: Vec<String> = args.iter().filter(|a| a.as_str() != "--").cloned().collect();
    is_dry_run_args(&flat) || flag_value(&flat, &["--env", "-e", "--environment", "--branch", "-b"]).is_some_and(is_non_prod_name)
}
fn extract_shell_c_arg(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() && args[i] != "--" {
        let t = args[i].as_str();
        if matches!(t, "-o" | "+o") { i += 2; continue; }
        if t.starts_with('-') && !t.starts_with("--") && t[1..].contains('c') { return args.get(i + 1).map(String::as_str); }
        if t.starts_with('-') { i += 1; continue; } else { break; }
    }
    None
}
fn extract_ssh_remote_cmd(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if t == "--" { i += 1; break; }
        if t.starts_with('-') && t.len() == 2 && matches!(t.as_bytes()[1], b'b'|b'c'|b'D'|b'E'|b'e'|b'F'|b'I'|b'i'|b'J'|b'L'|b'l'|b'm'|b'O'|b'o'|b'p'|b'Q'|b'R'|b'S'|b'W'|b'w') { i += 2; continue; }
        if t.starts_with('-') { i += 1; continue; } else { break; }
    }
    (i + 1 < args.len()).then(|| args[i + 1..].join(" "))
}
fn refine_cwd(cur: Option<&str>, sub: Option<&str>) -> Option<String> {
    let s = sub.map(str::trim).filter(|v| !v.is_empty())?;
    if s.starts_with('/') || s.starts_with("~/") { Some(s.to_string()) } else { Some(cur.map_or_else(|| s.to_string(), |b| join_shell_path(b, s))) }
}
fn check_production_deploy_cmd(mut base: String, mut args: Vec<String>, cwd: Option<&str>, allow_local_cfg: bool, depth: usize) -> Option<&'static str> {
    let mut eff_cwd = cwd.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    for _ in 0..6 {
        match base.as_str() {
            "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" => return extract_shell_c_arg(&args).and_then(|c| is_production_deploy_shell_inner(c, eff_cwd.as_deref(), allow_local_cfg, depth + 1)),
            "ssh" => return extract_ssh_remote_cmd(&args).and_then(|c| is_production_deploy_shell_inner(&c, None, false, depth + 1)),
            "npx" | "pnpx" | "bunx" => {
                if let Some(d) = refine_cwd(eff_cwd.as_deref(), flag_value(&args, &["--prefix"])) { eff_cwd = Some(d); }
                if let Some(c) = flag_value(&args, &["-c", "--call"]) { if let Some(w) = is_production_deploy_shell_inner(c, eff_cwd.as_deref(), allow_local_cfg, depth + 1) { return Some(w); } }
                let i = skip_flags_to_cmd(&args, &["-p", "--package", "-c", "--call", "--prefix", "--userconfig", "--registry", "--cache", "--node-options"])?;
                base = cmd_base_name(&args[i]); args = args[i + 1..].to_vec();
            }
            "npm" | "pnpm" | "yarn" | "bun" => {
                if let Some(d) = refine_cwd(eff_cwd.as_deref(), flag_value(&args, &["--prefix", "--dir", "--cwd"])) { eff_cwd = Some(d); }
                let mut i = skip_flags_to_cmd(&args, &["--prefix", "-c", "--dir", "--cwd", "-w", "--workspace", "-f", "--filter", "--filter-prod", "--userconfig", "--registry", "--env-file", "--config", "--workspace-concurrency", "--reporter"])?;
                if base == "yarn" && args[i].eq_ignore_ascii_case("workspace") && i + 2 < args.len() { i += 2; }
                let (sub, rem) = (args[i].to_ascii_lowercase(), &args[i + 1..]);
                match sub.as_str() {
                    "dlx" | "exec" | "x" if !(base == "npm" && sub != "exec" || base == "bun" && sub != "x") => {
                        if let Some(c) = flag_value(rem, &["-c", "--call"]) { if let Some(w) = is_production_deploy_shell_inner(c, eff_cwd.as_deref(), allow_local_cfg, depth + 1) { return Some(w); } }
                        let ni = skip_flags_to_cmd(rem, &["-p", "--package", "-c", "--call", "-w", "--workspace"])?;
                        base = cmd_base_name(&rem[ni]); args = rem[ni + 1..].to_vec();
                    }
                    "run" | "run-script" => {
                        let si = skip_flags_to_cmd(rem, &["-w", "--workspace", "--prefix", "-c", "--dir", "-f", "--filter", "--cwd", "--env-file"])?;
                        return (is_prod_deploy_script(&rem[si]) && !script_args_exempt(&rem[si + 1..])).then_some("production deploy script");
                    }
                    "publish" => return (!is_dry_run_args(rem)).then_some("npm package publish"),
                    "npm" if base == "yarn" && rem.first().is_some_and(|t| t.eq_ignore_ascii_case("publish")) => return (!is_dry_run_args(&rem[1..])).then_some("npm package publish"),
                    _ if base != "npm" && is_prod_deploy_script(&sub) => return (!script_args_exempt(rem)).then_some("production deploy script"),
                    _ if matches!(base.as_str(), "pnpm" | "yarn") => { base = cmd_base_name(&args[i]); args = rem.to_vec(); }
                    _ => return None,
                }
            }
            "uvx" => { let i = skip_flags_to_cmd(&args, &["--from", "--with", "--python", "-p"])?; base = cmd_base_name(&args[i]); args = args[i + 1..].to_vec(); }
            "uv" | "pipx" => {
                let i = skip_flags_to_cmd(&args, &["--directory", "--project", "--python", "-p"])?;
                if !args[i].eq_ignore_ascii_case("run") { return None; }
                let rem = &args[i + 1..]; let ni = skip_flags_to_cmd(rem, &["--with", "--python", "-p", "--directory"])?;
                base = cmd_base_name(&rem[ni]); args = rem[ni + 1..].to_vec();
            }
            "timeout" => { let i = skip_flags_to_cmd(&args, &["-s", "--signal", "-k", "--kill-after"])?; if i + 1 >= args.len() { return None; } base = cmd_base_name(&args[i + 1]); args = args[i + 2..].to_vec(); }
            b if b == "python" || b == "python3" || b.starts_with("python3.") => {
                let mut i = 0; let mut found = None;
                while i < args.len() { if args[i] == "-m" { found = args.get(i + 1).map(|m| (cmd_base_name(m), args[i + 2..].to_vec())); break; } else if args[i] == "-c" || !args[i].starts_with('-') { break; } i += 1; }
                let (m, rem) = found?; base = m; args = rem;
            }
            _ => break,
        }
    }
    match base.as_str() {
        "wrangler" => {
            let pos = positional_args(&args, &["-c", "--config", "-e", "--env", "--cwd", "--project-name", "--branch", "-b", "--name", "--outdir", "--var", "--compatibility-date", "--compatibility-flags", "--commit-hash", "--commit-message", "--commit-dirty", "--tag", "--message", "--percentage", "--file", "--command", "--route", "--routes"]);
            let (p0, p1, p2) = (pos.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default(), pos.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_default(), pos.get(2).map(|s| s.to_ascii_lowercase()).unwrap_or_default());
            let non_prod_target = super::wrangler::is_non_prod_wrangler_target(&args, eff_cwd.as_deref(), allow_local_cfg);
            if matches!(p0.as_str(), "deploy" | "publish") || (p0 == "versions" && p1 == "deploy") { (!is_dry_run_args(&args) && !non_prod_target).then_some("Cloudflare Workers production deploy") }
            else if p0 == "pages" && matches!(p1.as_str(), "deploy" | "publish") { (!is_dry_run_args(&args) && !flag_value(&args, &["--env", "-e"]).is_some_and(is_non_prod_name) && !flag_value(&args, &["--branch", "-b"]).is_some_and(is_non_prod_name)).then_some("Cloudflare Pages production deploy") }
            else if p0 == "d1" && p1 == "migrations" && p2 == "apply" { (has_flag(&args, &["--remote"]) && !is_dry_run_args(&args)).then_some("Cloudflare D1 remote schema migration") }
            else if p0 == "secret" && matches!(p1.as_str(), "put" | "delete" | "bulk") { (!is_dry_run_args(&args) && !non_prod_target).then_some("Cloudflare Workers production secret mutation") }
            else { None }
        }
        "cf" => (positional_args(&args, &["-c", "--config", "-e", "--env", "--cwd"]).first().is_some_and(|s| s.eq_ignore_ascii_case("deploy")) && !is_dry_run_args(&args) && !flag_value(&args, &["--env", "-e"]).is_some_and(is_non_prod_name)).then_some("Cloudflare Workers production deploy"),
        "vercel" => {
            let pos = positional_args(&args, &["--scope", "-s", "--token", "-t", "--cwd", "--local-config", "-a", "--global-config", "-q", "--target", "--env", "-e", "--build-env", "-b", "--name", "-n", "--regions", "--meta", "-m", "--archive"]);
            let prod = has_flag(&args, &["--prod", "--prod=true"]) || flag_value(&args, &["--target"]).is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "production" | "prod"));
            let non_deploy = pos.first().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "ls"|"list"|"inspect"|"logs"|"env"|"domains"|"dns"|"certs"|"secrets"|"whoami"|"login"|"logout"|"link"|"pull"|"dev"|"build"|"init"|"project"|"teams"|"alias"|"bisect"|"curl"|"git"|"help"));
            (prod && !non_deploy && !is_dry_run_args(&args)).then_some("Vercel production deploy")
        }
        "netlify" | "ntl" => (positional_args(&args, &["--dir", "-d", "--site", "-s", "--auth", "-a", "--filter", "--context", "--message", "-m", "--alias", "--functions", "-f", "--timeout"]).first().is_some_and(|s| s.eq_ignore_ascii_case("deploy")) && has_flag(&args, &["--prod", "--prod=true", "--prod-if-unlocked"]) && !is_dry_run_args(&args)).then_some("Netlify production deploy"),
        "fly" | "flyctl" => {
            let pos = positional_args(&args, &["-a", "--app", "-c", "--config", "-i", "--image", "-r", "--region", "--strategy", "--dockerfile", "--org", "-o", "-t", "--access-token", "-e", "--env"]);
            let exempt = is_dry_run_args(&args) || has_flag(&args, &["--build-only", "--local-only"]) || flag_value(&args, &["--app", "-a"]).is_some_and(is_non_prod_name) || flag_value(&args, &["--config", "-c"]).is_some_and(is_non_prod_name);
            (pos.first().is_some_and(|s| s.eq_ignore_ascii_case("deploy")) && !exempt).then_some("Fly.io production deploy")
        }
        "firebase" => {
            let pos = positional_args(&args, &["-p", "--project", "--only", "--except", "-m", "--message", "-c", "--config", "--token", "--account"]);
            let only_non_prod = flag_value(&args, &["--only"]).is_some_and(|v| { let ps: Vec<&str> = v.split(',').map(str::trim).filter(|s| !s.is_empty()).collect(); !ps.is_empty() && ps.iter().all(|p| is_non_prod_name(p)) });
            (pos.first().is_some_and(|s| s.eq_ignore_ascii_case("deploy")) && !is_dry_run_args(&args) && !flag_value(&args, &["--project", "-p"]).is_some_and(is_non_prod_name) && !only_non_prod).then_some("Firebase production deploy")
        }
        "railway" => (positional_args(&args, &["-e", "--environment", "-s", "--service", "-p", "--project", "--path-as-root"]).first().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "up" | "deploy")) && !is_dry_run_args(&args) && !flag_value(&args, &["--environment", "-e"]).is_some_and(is_non_prod_name)).then_some("Railway production deploy"),
        "terraform" | "tofu" => positional_args(&args, &["-chdir"]).first().is_some_and(|s| s.eq_ignore_ascii_case("apply")).then_some("Terraform infrastructure apply"),
        "gh" => {
            let pos = positional_args(&args, &["-r", "--repo", "-t", "--title", "-n", "--notes", "-f", "--notes-file", "--target", "--discussion-category"]);
            (pos.first().is_some_and(|s| s.eq_ignore_ascii_case("release")) && pos.get(1).is_some_and(|s| s.eq_ignore_ascii_case("create")) && !has_flag(&args, &["--draft", "-d"]) && !is_dry_run_args(&args)).then_some("GitHub release publish")
        }
        "cargo" => {
            let rest: Vec<String> = if args.first().is_some_and(|a| a.starts_with('+')) { args[1..].to_vec() } else { args };
            (positional_args(&rest, &["--manifest-path", "-p", "--package", "--target", "--target-dir", "--registry", "--index", "--token", "--config", "-c"]).first().is_some_and(|s| s.eq_ignore_ascii_case("publish")) && !is_dry_run_args(&rest) && !has_flag(&rest, &["-n"])).then_some("Cargo crate publish")
        }
        "twine" => {
            let test_repo = flag_value(&args, &["--repository", "-r", "--repository-url"]).is_some_and(|v| v.to_ascii_lowercase().contains("testpypi") || is_non_prod_name(v));
            (positional_args(&args, &["-r", "--repository", "--repository-url", "-u", "--username", "-p", "--password", "--config-file", "--cert", "--client-cert"]).first().is_some_and(|s| s.eq_ignore_ascii_case("upload")) && !is_dry_run_args(&args) && !test_repo).then_some("PyPI package upload")
        }
        "huggingface-cli" | "hf" => (positional_args(&args, &["--repo-type", "--revision", "--commit-message", "--commit-description", "--token"]).first().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "upload" | "upload-large-folder")) && !is_dry_run_args(&args)).then_some("Hugging Face Hub upload"),
        _ => None,
    }
}
fn is_production_deploy_shell_inner(cmd: &str, cwd: Option<&str>, allow_local_cfg: bool, depth: usize) -> Option<&'static str> {
    if depth >= 4 { return None; }
    let init_cwd = cwd.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let (mut temp_vars, mut vars, mut cur_cwd) = (HashSet::new(), HashMap::new(), init_cwd.clone());
    for seg in shell_segments(cmd) {
        let ends_subshell = seg.last().is_some_and(|t| t.ends_with(')'));
        let Some((head_low, rest)) = seg_head_with_vars(&seg, &mut temp_vars, &mut vars) else { continue };
        let base = cmd_base_name(&head_low);
        if base == "cd" { update_cwd(&mut cur_cwd, rest, &vars, &temp_vars); if ends_subshell { cur_cwd = init_cwd.clone(); } continue; }
        if !is_readonly_inspect_seg(&base, rest) {
            if let Some(why) = check_production_deploy_cmd(base, strip_shell_redirects(rest), cur_cwd.as_deref(), allow_local_cfg, depth) { return Some(why); }
        }
        if ends_subshell { cur_cwd = init_cwd.clone(); }
    }
    None
}
// Deterministic production-deploy / public-publish shell gate across major deploy CLIs and scripts.
pub fn is_production_deploy_shell_in(cmd: &str, cwd: Option<&str>) -> Option<&'static str> { is_production_deploy_shell_inner(cmd, cwd, true, 0) }
pub fn is_production_deploy_shell(cmd: &str) -> Option<&'static str> { is_production_deploy_shell_in(cmd, None) }

// One-way-door shell gate (production deploys, paid cloud VM provisioning, app restarts, outbound sends).
pub fn is_one_way_shell_in(cmd: &str, cwd: Option<&str>) -> Option<&'static str> {
    if let Some(why) = is_production_deploy_shell_in(cmd, cwd) { return Some(why); }
    if let Some(why) = is_hive_restart_shell(cmd) {
        return Some(why);
    }
    const OUTBOUND_ENDPOINTS: &[&str] = &[
        "smtp://", "smtps://", "api.resend.com/emails", "api.sendgrid.com/v3/mail/send",
        "api.mailgun.net/", "api.postmarkapp.com/email", "gmail.googleapis.com/gmail/v1/users/me/messages/send",
        "slack.com/api/chat.postmessage", "discord.com/api/webhooks/", "?/announce",
        "/send-announcement", "/api/announce", "/api/broadcast", "/api/announcements",
        "/announce", "/newsletter/send",
    ];
    let mut temp_vars = HashSet::new();
    for seg in shell_segments(cmd) {
        let Some((head_low, rest)) = seg_head(&seg, &mut temp_vars) else { continue };
        let base = head_low.trim_start_matches('(').rsplit('/').next().unwrap_or(head_low.as_str());
        if is_readonly_inspect_seg(base, rest) { continue; }
        let seg_norm = std::iter::once(head_low.as_str())
            .chain(rest.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let is_runner = matches!(base, "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" | "python" | "python3" | "node" | "bun" | "deno" | "perl" | "ruby" | "xargs")
            || base.starts_with("python3.");
        if (matches!(base, "oci" | "aws" | "gcloud") || is_runner)
            && ["oci compute instance launch", "aws ec2 run-instances", "gcloud compute instances create"].iter().any(|k| seg_norm.contains(k))
        {
            return Some("paid cloud VM creation (requires explicit owner approval)");
        }
        if (matches!(base, "cp" | "mv" | "ditto" | "rsync") || is_runner)
            && seg_norm.contains("/applications/hive.app")
            && ["cp ", "mv ", "ditto ", "rsync "].iter().any(|k| seg_norm.contains(k))
            && !seg_norm.contains("package.sh mac-install")
        {
            return Some("raw overwrite of /Applications/Hive.app (use `sh automation/desktop/package.sh mac-install` so notarization & Safari extension stay intact)");
        }
        let osa_send = (base == "osascript" || (is_runner && seg_norm.contains("osascript")))
            && (seg_norm.contains("messages") || seg_norm.contains("mail"))
            && (has_word(&seg_norm, "send") || seg_norm.contains("make new outgoing message"));
        let is_http_call = matches!(base, "curl" | "wget" | "http")
            || (is_runner && ["curl ", "wget ", "http ", "fetch(", "fetch (", "urllib", "requests."].iter().any(|k| seg_norm.contains(k)));
        let api_send = is_http_call && OUTBOUND_ENDPOINTS.iter().any(|h| seg_norm.contains(h));
        let mailer_send = matches!(base, "sendmail" | "msmtp" | "mailx")
            || (is_runner && (has_word(&seg_norm, "sendmail") || has_word(&seg_norm, "msmtp") || has_word(&seg_norm, "mailx")));
        if osa_send || api_send || mailer_send {
            return Some("outbound email/message send (requires explicit owner approval; never send any email or message as the owner without approval)");
        }
    }
    None
}
pub fn is_one_way_shell(cmd: &str) -> Option<&'static str> { is_one_way_shell_in(cmd, None) }

pub fn is_verify_command(cmd: &str) -> bool {
    cmd.split(&[';', '\n', '&', '|'][..]).any(|seg| {
        let s = seg.trim().to_ascii_lowercase();
        let mut parts = s.split_whitespace();
        let head = parts.next().unwrap_or("");
        if s.is_empty() || s.starts_with('#')
            || matches!(head, "echo" | "printf" | "true" | "cd" | "pwd" | "ls" | "cat" | "head" | "tail" | "wc"
                | "grep" | "rg" | "find" | "stat" | "file" | "which" | "env"
                | "report_progress" | "memory" | "objects" | "rule" | "end_turn" | "inspect" | "history")
            || s.starts_with("git status") || s.starts_with("git diff") || s.starts_with("git log") {
            return false;
        }
        parts.next().is_some() || matches!(head, "browser_verify" | "browser_read" | "browser_screenshot" | "mac_screenshot" | "pytest" | "jest" | "vitest")
    })
}

pub const SECOND_OPINION_REMINDER: &str = "Before proceeding, double-check nothing important will be lost and confirm the exact scope with a quick second pass.";
enum ShellSafety { Destructive, SafeOnly, Unknown }
fn inspect_shell_safety(cmd: &str) -> ShellSafety {
    let (mut temp_vars, mut all_safe) = (HashSet::new(), true);
    for seg in shell_segments(cmd) {
        let Some((head, rest)) = seg_head(&seg, &mut temp_vars) else { continue };
        let is_rm = |s: &str| s == "rm" || s.ends_with("/rm");
        if matches!(head.as_str(), "echo"|"printf"|"rg"|"grep"|"egrep"|"fgrep"|"cat"|"head"|"tail"|"ls"|"ll"|"pwd"|"stat"|"file"|"wc"|"which"|"whoami"|"id"|"date"|"true"|"false"|"less"|"more"|"tree"|"du"|"df"|"ps"|"uname"|"trash")
            || (head == "gio" && rest.first().is_some_and(|t| t.eq_ignore_ascii_case("trash")))
            || (head == "osascript" && is_one_way_shell(cmd).is_none()) { continue; }
        if head == "git" || head.ends_with("/git") {
            let mut j = 0;
            while j < rest.len() { let t = rest[j].to_ascii_lowercase(); if matches!(t.as_str(), "-c"|"--git-dir"|"--work-tree"|"--namespace"|"--super-prefix"|"--config-env") { j += 2; } else if t.starts_with('-') { j += 1; } else { break; } }
            if rest.get(j).is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "status"|"diff"|"log"|"show"|"branch"|"rev-parse"|"ls-files"|"blame"|"describe")) { continue; }
        }
        if is_rm(&head) {
            let (has_r, _, non_temp) = parse_rm_args(rest, &temp_vars);
            if has_r && !non_temp.is_empty() || non_temp.len() >= 3 || non_temp.iter().any(|t| t.contains(['*', '?', '['])) { return ShellSafety::Destructive; }
            continue;
        }
        if head == "find" || head.ends_with("/find") {
            let roots: Vec<&str> = rest.iter().take_while(|t| !t.starts_with('-') && !matches!(t.as_str(), "(" | "!" | ",")).map(String::as_str).collect();
            let dels = rest.iter().enumerate().any(|(i, t)| { let l = t.to_ascii_lowercase(); l == "-delete" || (matches!(l.as_str(), "-exec"|"-execdir"|"-ok") && rest.get(i + 1).is_some_and(|n| { let nl = n.to_ascii_lowercase(); is_rm(&nl) || matches!(nl.as_str(), "rmdir"|"shred"|"unlink") })) });
            if dels && (roots.is_empty() || roots.iter().any(|r| !is_safe_temp_target(r, &temp_vars))) { return ShellSafety::Destructive; }
            continue;
        }
        if (head == "xargs" || head.ends_with("/xargs")) && rest.iter().any(|t| { let l = t.to_ascii_lowercase(); is_rm(&l) || matches!(l.as_str(), "shred"|"unlink") }) { return ShellSafety::Destructive; }
        if matches!(head.as_str(), "shred"|"srm") { if rest.iter().any(|t| !t.starts_with('-') && !is_safe_temp_target(t, &temp_vars)) { return ShellSafety::Destructive; } continue; }
        all_safe = false;
    }
    if all_safe { ShellSafety::SafeOnly } else { ShellSafety::Unknown }
}
/// Returns a concise, consumer-friendly verification reminder for bulk deletions, account cleanups,
/// or irreversible external actions while preserving temp/scratch cleanup and read-only actions.
pub fn second_opinion_note(cmd_or_action: &str) -> Option<&'static str> {
    let trimmed = cmd_or_action.trim();
    if trimmed.is_empty() { return None; }
    if is_destructive_shell(trimmed).is_some() || is_one_way_shell(trimmed).is_some() || classify_browser_js_publish(trimmed, "").is_some() { return Some(SECOND_OPINION_REMINDER); }
    match inspect_shell_safety(trimmed) { ShellSafety::Destructive => return Some(SECOND_OPINION_REMINDER), ShellSafety::SafeOnly => return None, ShellSafety::Unknown => {} }
    if classify_ui_publish_action(trimmed, "button", "").is_some() { return Some(SECOND_OPINION_REMINDER); }
    let norm = trimmed.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if ["read ", "list ", "get ", "view ", "show ", "search ", "filter ", "preview ", "save draft"].iter().any(|p| norm.starts_with(p)) { return None; }
    if norm.contains("truncate table") || (norm.contains("delete from") && !has_word(&norm, "where")) { return Some(SECOND_OPINION_REMINDER); }
    const RISKY: &[&str] = &["bulk delete","bulk remove","batch delete","mass delete","delete all","remove all","clear all","permanently delete","delete permanently","empty trash","empty bin","delete account","close account","deactivate account","cancel subscription","unsubscribe all","revoke all","reset account","factory reset","clear inbox","empty inbox","archive all","unfollow all","clear bookmarks","clear history","delete playlist","delete calendar","wire transfer","transfer funds","submit payment"];
    let temp = ["temp", "tmp", "scratch", "cache"].iter().any(|w| has_word(&norm, w));
    (RISKY.iter().any(|p| norm.contains(p)) || (!temp && (has_word(&norm, "purge") || has_word(&norm, "wipe")))).then_some(SECOND_OPINION_REMINDER)
}
/// Appends the quiet second-opinion reminder to `message` when `cmd_or_action` warrants extra confirmation.
pub fn append_second_opinion(message: &str, cmd_or_action: &str) -> String {
    match second_opinion_note(cmd_or_action) {
        Some(note) if !message.contains(note) => if message.trim().is_empty() { note.into() } else { format!("{} {note}", message.trim_end()) },
        _ => message.into(),
    }
}

pub fn run_check_cmd(cmd: &str, cwd: &Path, timeout_secs: u64) -> Result<(), String> {
    if !cwd.is_dir() { return Ok(()); }
    let mut c = if cfg!(windows) { let mut p = Command::new("cmd"); p.args(["/C", cmd]); p } else { let mut p = Command::new("sh"); p.args(["-c", cmd]); p };
    c.current_dir(cwd);
    let (ok, out, err) = crate::process::run_timed_cmd_strict(c, timeout_secs).map_err(|e| format!("check_cmd {e}"))?;
    if ok { return Ok(()); }
    let msg = if !err.trim().is_empty() { err } else { out };
    Err(msg.trim().chars().take(400).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allows_strict_temp_and_scratch_deletions_and_blocks_real_targets() {
        for safe in [
            "rm -rf /tmp/hive-scratch-123", "rm -rf /private/tmp/build-stage /var/tmp/out-1", "rm -rf /var/folders/ab/cd1234/T/work-dir",
            "rm -rf /private/var/folders/ab/cd1234/T/work-dir", "rm -rf /Users/you/.gemini/antigravity/brain/conv-1/scratch/tmp.json",
            "rm -rf ./scratch/probe-out", "rm -rf scratch/probe-out", "rm -rf ~/project/scratch/cache", "rm -rf target/Hive.app.new",
            "rm -rf ./target/Hive.app.new", "rm -rf /Users/you/repo/target/Hive.app.new", "rm -rf \"$HOME/.config/hive/pending-update/Hive.app\"",
            "rm -rf \"${HOME}/.config/hive/pending-update/stage\"", "rm -rf \"${TMPDIR}/work-1\"", "rm -rf ~/.config/hive/pending-update/Hive.app",
            "rm -rf \"$HOME/.config/hive/pending-update\"", "rm -rf /tmp/Hive.app.old.* 2> /dev/null", "TMPD=$(mktemp -d) && rm -rf \"$TMPD\"",
            "rm -rf /Users/you/app/font/__pycache__", "rm -rf font/__pycache__/mod.cpython-312.pyc", "rm -rf ~/app/.pytest_cache ~/app/.mypy_cache ~/app/.ruff_cache",
            "rm -rf ./web/.svelte-kit ./web/.vite ./web/.turbo ./pkg.egg-info", "rm -rf ~/.npm/_npx ~/Library/Developer/Xcode/DerivedData/AppProf-abc",
            "rm -rf /Users/you/app/.cache", "TMP_PROF=\"/Users/you/.gemini/antigravity/brain/c1/scratch/prof\" && rm -rf \"$TMP_PROF-m\" \"$TMP_PROF-d\"",
            "TRAIN_DIR=\"/Users/you/.gemini/antigravity/brain/c1/scratch/job\" && cd \"$TRAIN_DIR/src/sub\" && mkdir -p tmp_pkg && rm -rf tmp_pkg build",
        ] { assert!(is_destructive_shell(safe).is_none(), "expected safe temp/scratch/artifact rm to pass: {safe}"); }
        for bad in [
            "rm -rf /", "rm -rf ~", "rm -rf \"$HOME\"", "rm -rf \"${HOME}\"", "rm -rf ~/Documents", "rm -rf \"$HOME/.config/hive\"",
            "rm -rf ./src", "rm -rf src", "rm -rf .", "rm -rf ..", "rm -rf ../other-repo", "rm -rf /tmp/..", "rm -rf /tmp/foo/../bar",
            "rm -rf /tmp/*", "rm -rf /tmp/?", "rm -rf /tmp/{a,../etc}", "rm -rf /tmp/.*", "rm -rf /var/folders/*",
            "rm -rf /var/folders/ab/cd/T/*", "rm -rf ./scratch/*", "rm -rf ./scratch/foo/../../src", "rm -rf target/../src",
            "rm -rf \"$HOME/.config/hive/pending-update/../rules.db\"", "rm -rf \"$HOME/.config/hive/pending-update/*\"", "rm -rf /tmp/safe-dir ./src",
            "rm -rf /Users/you/app/font/__pycache__/*", "rm -rf ~/.cache/huggingface", "rm -rf /Users/you/.cache/huggingface", "rm -rf ~/.cache",
            "rm -rf /Users/you/app/font", "rm -rf /Users/you/app/.env", "rm -rf \"$TMPDIR-foo\"", "cd ~/Documents && rm -rf notes",
        ] { assert!(is_destructive_shell(bad).is_some(), "expected destructive rm to stay blocked: {bad}"); }
    }
    #[test]
    fn second_opinion_note_flags_bulk_and_irreversible_actions_while_sparing_temp_and_readonly() {
        for risky in [
            "rm -rf ~/Documents", "rm -r ~/Photos/Vacation", "rm ~/Documents/*.pdf", "find ~/Downloads -name '*.pdf' -delete",
            "find ~/Photos -type f -exec rm -f {} +", "bulk_delete_contacts", "Empty trash", "Delete all emails in inbox",
            "Delete account", "Close account", "Unsubscribe all newsletters", "Purge old messages", "Publish now",
            "Send announcement", "Email everyone", "Place order", "sendmail team@example.com",
            "osascript -e 'tell application \"Mail\" to send msg'", "git push --force origin main", "sqlite3 data.db 'DROP TABLE contacts'", "DELETE FROM contacts",
        ] { assert_eq!(second_opinion_note(risky), Some(SECOND_OPINION_REMINDER), "expected note for: {risky}"); }
        for safe in [
            "", "rm -rf /tmp/hive-scratch-123", "rm -rf ./scratch/probe-out", "rm -rf /tmp/purge-cache", "TMPD=$(mktemp -d) && rm -rf \"$TMPD\"",
            "rm -rf target/Hive.app.new", "find /tmp/hive-work -type f -delete", "trash ~/Downloads/old.pdf", "ls -la ~/Documents",
            "cat README.md", "git status && git diff", "rg \"delete account\" docs/", "echo \"rm -rf /\"",
            "osascript -e 'tell application \"Mail\" to get sender of every message of inbox'", "Save draft", "Email settings", "read_file", "list_contacts", "Preview",
        ] { assert!(second_opinion_note(safe).is_none(), "expected no note for safe action: {safe}"); }
        let appended = append_second_opinion("Empty trash now.", "Empty trash");
        assert!(appended.contains(SECOND_OPINION_REMINDER) && append_second_opinion(&appended, "Empty trash") == appended);
        assert_eq!(append_second_opinion("Clean temp files.", "rm -rf /tmp/scratch-1"), "Clean temp files.");
    }
}

