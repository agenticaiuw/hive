use super::shell_parse::{expand_simple_vars, join_shell_path, parse_var_prefix, seg_head_with_vars, shell_segments, update_cwd};
use std::collections::{HashMap, HashSet};

pub fn is_protected_path(path: &str) -> bool {
    let norm = hive_protocol::normalize_rel_path(path);
    let base = norm.rsplit('/').next().unwrap_or("");
    base.eq_ignore_ascii_case("SPECS.md") || base.eq_ignore_ascii_case("AGENTS.md")
}

pub(super) fn has_parent_traversal(path: &str) -> bool { path.split(['/', '\\']).any(|seg| seg == "..") }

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

// Allow deleting temporary, scratch, and regenerable build/cache paths without approval.
pub(super) fn is_safe_temp_target(raw: &str, temp_vars: &HashSet<String>) -> bool {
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

pub(super) fn parse_rm_args<'a>(rest: &'a [String], temp_vars: &HashSet<String>) -> (bool, bool, Vec<&'a str>) {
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
