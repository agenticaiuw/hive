//! Source/test file classification, text loading, suppression-hack detection, and git numstat helpers.

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

pub const RULE_TAG: &str = concat!("@hive-rule", ":R");

pub fn is_skipped_rel(rel: &str) -> bool {
    let low = rel.trim().trim_matches('"').to_ascii_lowercase();
    low.is_empty() || low.ends_with(".lock") || low.ends_with("-lock.json") || low.contains(".min.") || low.starts_with(".hive/")
}

pub fn is_schema_or_migration_file(rel: &str) -> bool {
    let raw = rel.trim().trim_matches('"').replace('\\', "/");
    let low = raw.to_ascii_lowercase();
    let mut parts = low.split('/').filter(|s| !s.is_empty());
    let Some(fname) = parts.next_back() else { return false };
    let dirs: Vec<&str> = parts.collect();
    if fname == "schema.toml" || (fname == "spec.toml" && dirs.contains(&"d1")) { return true; }
    let Some(stem) = fname.strip_suffix(".sql") else { return false };
    dirs.iter().any(|&d| matches!(d, "migrations" | "migration" | "d1"))
        || fname == "schema.sql" || fname.ends_with(".schema.sql")
        || stem.ends_with("_schema") || stem.ends_with("-schema")
        || stem.starts_with("schema_") || stem.starts_with("schema-")
}

pub fn is_source_file(rel: &str) -> bool {
    if is_skipped_rel(rel) || is_schema_or_migration_file(rel) { return false; }
    let low = rel.trim().trim_matches('"').to_ascii_lowercase();
    [".rs", ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".py", ".swift", ".cs", ".go",
     ".java", ".kt", ".c", ".cc", ".cpp", ".h", ".hpp", ".m", ".mm", ".sh", ".bash", ".zsh", ".ps1",
     ".html", ".css", ".scss", ".less", ".vue", ".svelte", ".rb", ".zig", ".dart", ".lua", ".php", ".sql"]
        .iter().any(|e| low.ends_with(e))
}

pub fn is_test_source_file(rel: &str) -> bool {
    let raw = rel.trim().trim_matches('"').replace('\\', "/");
    let low = raw.to_ascii_lowercase();
    let mut parts = low.split('/').filter(|s| !s.is_empty());
    let Some(fname) = parts.next_back() else { return false };
    if parts.any(|s| matches!(s, "test" | "tests" | "__tests__" | "__mocks__" | "spec" | "specs")) || fname.contains(".test.") || fname.contains(".spec.") { return true; }
    let stem = fname.rsplit_once('.').map_or(fname, |(s, _)| s);
    if matches!(stem, "test" | "tests" | "spec" | "specs") || stem.starts_with("test_") || stem.starts_with("tests_") || ["_test", "_tests", "-test", "-tests", "_spec", "-spec"].iter().any(|s| stem.ends_with(s)) { return true; }
    let orig = raw.rsplit('/').next().unwrap_or(&raw);
    let os = orig.rsplit_once('.').map_or(orig, |(s, _)| s);
    ["Tests", "Test", "Specs", "Spec"].iter().any(|s| os.ends_with(s))
}

pub fn read_text_file(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 512 * 1024 { return None; }
    let bytes = std::fs::read(path).ok()?;
    (!bytes.iter().take(1024).any(|&b| b == 0)).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

pub fn tracked_text_files(folder: &str) -> Vec<(String, String)> {
    if folder.trim().is_empty() || !Path::new(folder).is_dir() { return vec![]; }
    let Some(o) = Command::new("git").args(["-C", folder, "ls-files", "-z"]).output().ok().filter(|o| o.status.success()) else { return vec![] };
    o.stdout.split(|&b| b == 0).filter_map(|raw| {
        let rel = String::from_utf8_lossy(raw).into_owned();
        (!is_skipped_rel(&rel)).then(|| read_text_file(&Path::new(folder).join(&rel)).map(|t| (rel, t))).flatten()
    }).collect()
}

fn has_dead_code_allow(line: &str) -> bool {
    let code = line.trim_start().split("//").next().unwrap_or("");
    code.contains("#[") && code.contains("allow(") && code.contains(concat!("dead_", "code"))
}

pub(super) fn suppression_hack_kind(rel: &str, line: &str) -> Option<&'static str> {
    let low = rel.trim().to_ascii_lowercase();
    if low.ends_with(".rs") { has_dead_code_allow(line).then_some("dead-code suppression attribute") }
    else if [".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".html", ".vue", ".svelte"].iter().any(|e| low.ends_with(e)) {
        [concat!("eslint", "-disable"), concat!("@ts", "-ignore"), concat!("@ts", "-nocheck")].iter().any(|p| line.contains(p)).then_some("lint/type suppression comment")
    } else if low.ends_with(".py") && (line.contains(concat!("# type:", " ignore")) || line.contains(concat!("# ", "noqa"))) {
        Some("lint/type suppression comment")
    } else { None }
}

pub fn norm_scope_rel(norm_f: &str, canon_f: &str, raw: &str) -> String {
    let strip = |p: &str| [canon_f, norm_f].into_iter().filter(|b| !b.is_empty()).find_map(|b| p.strip_prefix(b).and_then(|r| r.strip_prefix('/')).map(String::from));
    let n = hive_protocol::normalize_rel_path(raw);
    if let Some(r) = strip(&n) { return r; }
    let p = Path::new(raw.trim());
    if p.is_absolute() {
        let canon = std::fs::canonicalize(p).ok().or_else(|| Some(std::fs::canonicalize(p.parent()?).ok()?.join(p.file_name()?)));
        if let Some(r) = canon.as_deref().and_then(|c| c.to_str()).map(hive_protocol::normalize_rel_path).and_then(|c| strip(&c)) { return r; }
    }
    n.trim_start_matches('/').into()
}

pub(super) fn in_scope(scope: Option<&HashSet<String>>, rel: &str) -> bool {
    scope.is_none_or(|s| s.contains(&hive_protocol::normalize_rel_path(rel)))
}

fn scan_diff_added_lines(folder: &str, diff_args: &[&str], scope: Option<&HashSet<String>>, mut pred: impl FnMut(&str, &str) -> bool) -> Option<String> {
    let o = Command::new("git").args(["-C", folder, "diff", "-U0"]).args(diff_args).output().ok().filter(|o| o.status.success())?;
    let mut cur = String::new();
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        if let Some(p) = line.strip_prefix("+++ b/") { cur = p.to_string(); }
        else if line.starts_with("+++ ") { cur.clear(); }
        else if let Some(added) = line.strip_prefix('+').filter(|_| !line.starts_with("+++ ")) {
            if !cur.is_empty() && !is_skipped_rel(&cur) && in_scope(scope, &cur) && pred(&cur, added) { return Some(cur); }
        }
    }
    None
}

pub(super) fn diff_suppression_file(folder: &str, diff_args: &[&str], scope: Option<&HashSet<String>>) -> Option<(String, &'static str)> {
    let mut hit = None;
    let file = scan_diff_added_lines(folder, diff_args, scope, |rel, line| { hit = suppression_hack_kind(rel, line); hit.is_some() })?;
    hit.map(|kind| (file, kind))
}

pub(super) fn numstat_target_path(raw: &str) -> String {
    let s = raw.trim().trim_matches('"');
    if let (Some(l), Some(r)) = (s.find('{'), s.rfind('}')) {
        if l < r { if let Some((_, dst)) = s[l + 1..r].split_once(" => ") { return format!("{}{}{}", &s[..l], dst.trim(), &s[r + 1..]).replace("//", "/").trim_start_matches('/').into(); } }
    }
    s.split_once(" => ").map_or_else(|| s.into(), |(_, dst)| dst.trim().trim_matches('"').into())
}

pub(super) fn git_numstat_rows(folder: &str, args: &[&str], scope: Option<&HashSet<String>>) -> Option<Vec<(usize, usize, String)>> {
    let o = Command::new("git").arg("-C").arg(folder).args(args).output().ok()?;
    if !(o.status.success() || args.contains(&"--no-index") && o.status.code() == Some(1)) { return None; }
    let mut rows = Vec::new();
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        let mut cols = line.split('\t');
        let (Some(a), Some(d), Some(raw_path)) = (cols.next(), cols.next(), cols.next()) else { continue };
        let path = numstat_target_path(raw_path);
        if !is_source_file(&path) || !in_scope(scope, &path) { continue; }
        rows.push((a.parse().unwrap_or(0), d.parse().unwrap_or(0), path));
    }
    Some(rows)
}

pub(super) fn git_numstat_source(folder: &str, args: &[&str], scope: Option<&HashSet<String>>) -> Option<(usize, usize)> {
    git_numstat_rows(folder, args, scope).map(|rs| rs.into_iter().fold((0, 0), |(sa, sd), (a, d, _)| (sa + a, sd + d)))
}

pub(super) fn is_established_repo(folder: &str) -> bool {
    Command::new("git").args(["-C", folder, "rev-list", "--count", "HEAD"]).output().ok()
        .is_some_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim().parse::<usize>().unwrap_or(0) >= 3)
}

pub fn is_over_budget(added: usize, deleted: usize, established: bool) -> bool {
    if added.saturating_sub(deleted) > 1500 { return true; }
    if established { added > 300 && added > deleted.saturating_mul(3) } else { added > 350 && added > deleted.saturating_mul(4) }
}

pub(super) fn prod_totals(rows: &[(usize, usize, String)]) -> (usize, usize) {
    rows.iter().filter(|(_, _, p)| !is_test_source_file(p)).fold((0, 0), |(sa, sd), (a, d, _)| (sa + a, sd + d))
}

pub(super) fn git_added_file_set(folder: &str, args: &[&str], scope: Option<&HashSet<String>>) -> HashSet<String> {
    Command::new("git").arg("-C").arg(folder).args(args).output().ok().filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(|l| hive_protocol::normalize_rel_path(l.trim().trim_matches('"'))).filter(|p| !p.is_empty() && is_source_file(p) && in_scope(scope, p)).collect()).unwrap_or_default()
}
