//! Public anti-bloat guard entrypoints for staged commits and scoped workspace diffs.

use super::budget::{
    all_small_new_modules, committed_slice_bloat, git_merge_in_progress, monolith_growth_file,
    oversized_growing_file, scan_untracked, UntrackedScan,
};
use super::files::{
    diff_suppression_file, git_added_file_set, git_numstat_rows, is_established_repo,
    is_over_budget, is_source_file, is_test_source_file, norm_scope_rel, prod_totals,
    read_text_file,
};
use super::waiver::{staged_diff_fingerprint, verify_bloat_waiver_approval};
use std::collections::HashSet;
use std::path::Path;

pub fn bloat_report_staged_with_resolver(folder: &str, now_ms: u64, mut fetch_approval: impl FnMut() -> Option<Result<(String, serde_json::Value), String>>) -> Option<String> {
    if folder.trim().is_empty() { return None; }
    if let Some((file, kind)) = diff_suppression_file(folder, &["--cached"], None) { return Some(format!("Anti-bloat guard: staged diff in `{file}` introduces a {kind}. Fix or delete unused items instead of suppressing warnings.")); }
    if let Some((file, loc)) = oversized_growing_file(folder, &["diff", "--cached", "--numstat"], None) { return Some(format!("Anti-bloat guard: `{file}` grew to {loc} lines (limit 1,500). Split along a natural module seam or delete dead code before committing.")); }
    let Some(rows) = git_numstat_rows(folder, &["diff", "--cached", "--numstat"], None) else { return Some("Anti-bloat guard: cannot read the Git index. Check git status before committing.".into()); };
    if git_merge_in_progress(folder) { return None; }
    if let Some((file, prior, net)) = monolith_growth_file(folder, &rows, &[]) { return Some(format!("Anti-bloat guard: existing large file `{file}` ({prior} lines > 1,000) grew by +{net} net staged production lines (limit 80). Split along a natural module seam or delete dead code before committing.")); }
    let (added, deleted) = prod_totals(&rows);
    let added_set = git_added_file_set(folder, &["diff", "--cached", "--diff-filter=A", "--name-only"], None);
    if is_over_budget(added, deleted, is_established_repo(folder)) && !all_small_new_modules(folder, &rows, &added_set, &[], &[], added.saturating_sub(deleted), true) {
        if let Some(res) = fetch_approval() {
            let err = match res {
                Ok((aid, apr)) => match verify_bloat_waiver_approval(&apr, Some(&aid), folder, staged_diff_fingerprint(folder).as_deref(), now_ms) { Ok(()) => return None, Err(w) => format!("`{aid}` rejected: {w}") },
                Err(w) => format!("rejected: {w}"),
            };
            return Some(format!("Anti-bloat guard: +{added} / -{deleted} staged source lines (HIVE_BLOAT_APPROVAL {err}). Consolidate/split or request a valid `bloat_waiver` approval from the owner and commit with `HIVE_BLOAT_APPROVAL=<approval_id>`."));
        }
        return Some(format!("Anti-bloat guard: +{added} / -{deleted} staged source lines. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests before committing — or for a legitimately owner-approved multi-file feature port, request a `bloat_waiver` approval from the owner and commit with `HIVE_BLOAT_APPROVAL=<approval_id>`."));
    }
    None
}

pub fn bloat_report_staged_with_waiver(folder: &str, expected_id: Option<&str>, approval: Option<&serde_json::Value>, now_ms: u64) -> Option<String> {
    bloat_report_staged_with_resolver(folder, now_ms, || approval.map(|v| Ok((expected_id.or_else(|| v["id"].as_str()).unwrap_or("").to_string(), v.clone()))))
}

pub fn bloat_report_staged(folder: &str) -> Option<String> {
    bloat_report_staged_with_resolver(folder, 0, || None)
}

pub fn bloat_report_scoped(folder: &str, base_ref: &str, edits: &[(String, isize)], scoped: &[String]) -> Option<String> {
    let (nf, cf) = (hive_protocol::normalize_rel_path(folder), hive_protocol::normalize_rel_path(&hive_protocol::canonical_folder(folder)));
    let (mut growth, mut all_new_small) = (0isize, true);
    let (mut inc_prod, mut inc_new) = (Vec::<(String, isize)>::new(), Vec::<(String, usize)>::new());
    for (path, delta) in edits {
        if !is_source_file(path) || path.to_ascii_lowercase().contains("/.gemini/") { continue; }
        let p = Path::new(path);
        let full = if p.is_absolute() || folder.trim().is_empty() { p.to_path_buf() } else { Path::new(folder).join(p) };
        let existing_loc = read_text_file(&full).map(|t| t.lines().count());
        if *delta > 0 {
            if let Some(size) = existing_loc.map(|n| n + *delta as usize).filter(|&n| n > 1500) { return Some(format!("Anti-bloat guard: `{path}` would grow to {size} lines (limit 1,500). Split along a natural module seam or delete code first.")); }
            if existing_loc.is_none() && (*delta as usize) > 1500 { return Some(format!("Anti-bloat guard: new file `{path}` is {} lines (limit 1,500). Split along a natural module seam.", *delta)); }
        }
        if is_test_source_file(path) { continue; }
        growth += delta;
        let rel = if folder.trim().is_empty() { hive_protocol::normalize_rel_path(path) } else { norm_scope_rel(&nf, &cf, path) };
        if let Some(cur) = existing_loc {
            all_new_small = false;
            if cur > 1000 && *delta > 80 { return Some(format!("Anti-bloat guard: existing large file `{path}` ({cur} lines > 1,000) would grow by +{delta} net production lines (limit 80). Split along a natural module seam or delete dead code first.")); }
            if !rel.is_empty() { inc_prod.push((rel, *delta)); }
        } else if *delta > 0 {
            if (*delta as usize) >= 350 { all_new_small = false; }
            if !rel.is_empty() { inc_new.push((rel, *delta as usize)); }
        }
    }
    if !edits.is_empty() && growth <= 0 { return None; }
    if growth > 250 { return Some(format!("Blocked by Hive anti-bloat guard: adding {growth} net lines in one call (limit 250). Reuse existing code and remove replaced logic.")); }
    if folder.trim().is_empty() { return None; }
    let scope_set = if scoped.is_empty() { None } else {
        Some(scoped.iter().map(String::as_str).chain(edits.iter().map(|(p, _)| p.as_str())).map(|p| norm_scope_rel(&nf, &cf, p)).filter(|p| !p.is_empty()).collect::<HashSet<_>>())
    };
    let (sc, incoming_net) = (scope_set.as_ref(), growth.max(0) as usize);
    let head_rows = git_numstat_rows(folder, &["diff", "HEAD", "--numstat"], sc);
    let has_head = head_rows.is_some();
    let rows = head_rows.or_else(|| git_numstat_rows(folder, &["diff", "--cached", "--numstat"], sc)).unwrap_or_default();
    let (mut added, deleted) = prod_totals(&rows);
    let mut sup_hit = diff_suppression_file(folder, if has_head { &["HEAD"] } else { &["--cached"] }, sc);
    let UntrackedScan { prod_lines: u_lines, prod_files: u_prod, biggest_any, biggest_prod, sup: u_sup } = scan_untracked(folder, sc, sup_hit.is_none());
    sup_hit = sup_hit.or(u_sup);
    let br = base_ref.trim();
    if sup_hit.is_none() && !br.is_empty() && !br.starts_with('-') { sup_hit = diff_suppression_file(folder, &[br], sc); }
    added += u_lines + incoming_net;
    if let Some((file, kind)) = sup_hit { return Some(format!("Anti-bloat guard: `{file}` introduces a {kind}. Fix or delete unused items instead of suppressing warnings.")); }
    let diff_args: &[&str] = if has_head { &["diff", "HEAD", "--numstat"] } else { &["diff", "--cached", "--numstat"] };
    if let Some((file, loc)) = oversized_growing_file(folder, diff_args, sc) { return Some(format!("Anti-bloat guard: `{file}` grew to {loc} lines (limit 1,500). Split along a natural module seam or delete dead code first.")); }
    if let Some((ref f, n)) = biggest_any { if n > 1500 { return Some(format!("Anti-bloat guard: new file `{f}` is {n} lines (limit 1,500). Split along a natural module seam.")); } }
    if git_merge_in_progress(folder) { return None; }
    if let Some((file, prior, net)) = monolith_growth_file(folder, &rows, &inc_prod) { return Some(format!("Anti-bloat guard: existing large file `{file}` ({prior} lines > 1,000) grew by +{net} net production lines (limit 80). Split along a natural module seam or delete dead code first.")); }
    let established = is_established_repo(folder);
    let added_set = git_added_file_set(folder, if has_head { &["diff", "HEAD", "--diff-filter=A", "--name-only"] } else { &["diff", "--cached", "--diff-filter=A", "--name-only"] }, sc);
    if is_over_budget(added, deleted, established) && !(all_new_small && all_small_new_modules(folder, &rows, &added_set, &u_prod, &inc_new, added.saturating_sub(deleted), true)) {
        let extra = biggest_prod.filter(|(_, n)| *n > 200).map(|(f, n)| format!(" (largest new file `{f}`: {n} lines)")).unwrap_or_default();
        return Some(format!("Anti-bloat guard: +{added} / -{deleted} uncommitted source lines{extra}. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests."));
    }
    if incoming_net > 0 && !br.is_empty() && !br.starts_with('-') && br != "HEAD" {
        if let Some(br_rows) = git_numstat_rows(folder, &["diff", br, "--numstat"], sc) {
            let (b_add, b_del) = prod_totals(&br_rows);
            let tot_add = b_add + u_lines + incoming_net;
            let br_added = git_added_file_set(folder, &["diff", br, "--diff-filter=A", "--name-only"], sc);
            if is_over_budget(tot_add, b_del, established) && !(all_new_small && all_small_new_modules(folder, &br_rows, &br_added, &u_prod, &inc_new, tot_add.saturating_sub(b_del), true)) {
                return Some(format!("Anti-bloat guard: cumulative session delta since {br} is +{tot_add} / -{b_del} source lines (splitting commits does not reset the budget mid-turn). Delete/consolidate code before adding more."));
            }
        }
    }
    committed_slice_bloat(folder, br, sc, established)
}

pub fn bloat_report_from(folder: &str, base_ref: &str, edits: &[(String, isize)]) -> Option<String> {
    bloat_report_scoped(folder, base_ref, edits, &[])
}

pub fn bloat_report(folder: &str) -> Option<String> {
    bloat_report_from(folder, "", &[])
}
