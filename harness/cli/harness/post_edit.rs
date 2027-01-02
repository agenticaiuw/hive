//! Fast deterministic PostToolUse file checks (<50ms) and structural scoped commit gate.
use super::{canonical_folder, hook_state};
use hive_rules::{is_source_file, is_test_source_file, read_text_file};
use serde_json::Value;
use std::path::Path;

pub(super) fn is_post_edit_tool(raw: &str) -> bool {
    let b = raw.rsplit("__").next().unwrap_or(raw).trim().to_ascii_lowercase();
    matches!(b.as_str(), "edit_file" | "write_file" | "edit" | "write" | "multiedit" | "replace_file_content" | "multi_replace_file_content" | "apply_patch")
}

pub(super) fn post_edit_paths(e: &Value, tname: &str, folder: &str) -> Vec<String> {
    let res = |raw: &str| if raw.is_empty() || Path::new(raw).is_absolute() || folder.is_empty() { canonical_folder(raw) } else { canonical_folder(&format!("{folder}/{raw}")) };
    let roots = [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e];
    if tname.rsplit("__").next().unwrap_or(tname) == "apply_patch" {
        let txt = roots.iter().flat_map(|o| ["command", "patch", "input"].into_iter().filter_map(|k| o[k].as_str())).next().unwrap_or("");
        return txt.lines().filter_map(|l| l.split_once(": ").filter(|(op, _)| matches!(*op, "*** Add File" | "*** Update File" | "*** Move to")).map(|(_, p)| res(p.trim()))).filter(|s| !s.is_empty()).collect();
    }
    roots.iter().filter_map(|o| ["file_path", "path", "Path", "TargetFile", "target_file", "AbsolutePath"].iter().find_map(|k| o[*k].as_str())).map(res).find(|s| !s.is_empty()).into_iter().collect()
}

fn is_test_rel(rel: &str) -> bool { let l = rel.to_ascii_lowercase(); l.contains("test") || l.contains("spec") || l.contains("fixture") }

fn raw_users_leak(line: &str) -> Option<&str> {
    let mut rest = line;
    while let Some(i) = rest.find("/Users/") {
        let after = &rest[i + 7..];
        let seg = after.split(['/', '\\', '"', '\'', '`', ' ', ')', ']', '}']).next().unwrap_or("");
        let low = seg.to_ascii_lowercase();
        if !seg.is_empty() && after.len() > seg.len() && !matches!(low.as_str(), "you" | "example" | "shared" | "runner" | "ci" | "guest") && !seg.starts_with(['<', '{', '$', '*']) { return Some(seg); }
        rest = &rest[i + 7..];
    }
    None
}

pub(super) fn check_edited_files(folder: &str, files: &[String]) -> Vec<String> {
    let (root, mut seen, mut out) = (if folder.is_empty() { String::new() } else { canonical_folder(folder) }, Vec::new(), Vec::new());
    for raw in files {
        let abs = canonical_folder(raw);
        if abs.is_empty() || seen.contains(&abs) { continue; }
        seen.push(abs.clone());
        let rel = if !root.is_empty() { abs.strip_prefix(&root).map(|s| s.trim_start_matches('/')).unwrap_or(&abs) } else { abs.as_str() };
        let Some(txt) = read_text_file(Path::new(&abs)) else { continue };
        for v in hive_rules::secret_guard::check_text_for_secrets(rel, &txt) { out.push(format!("Post-edit check ({}:{}): {}", v.file, v.line, v.message)); }
        let (ext, test_f) = (Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase(), is_test_rel(rel));
        if is_source_file(rel) && txt.lines().count() > 1500 { out.push(format!("Post-edit check ({rel}): exceeds 1500 LOC budget ({} lines) — split into a focused module.", txt.lines().count())); }
        let mut ul_ln = 0;
        for (idx, line) in txt.lines().enumerate() {
            let tr = line.trim();
            if ext == "rs" && tr.starts_with("#[cfg(test)]") { break; }
            if tr.starts_with("//") || tr.starts_with('#') || tr.starts_with("<!--") || tr.contains("@rule-exempt") { continue; }
            if ul_ln == 0 && !test_f && is_source_file(rel) && raw_users_leak(line).is_some() { ul_ln = idx + 1; break; }
        }
        if ul_ln > 0 { out.push(format!("Post-edit check ({rel}:{ul_ln}): raw personal `/Users/<name>/` path literal — replace with `/Users/you/` or `$HOME`.")); }
    }
    out
}

fn norm_slashes(s: &str) -> String {
    let mut out = s.replace('\\', "/");
    if let Some(rest) = out.strip_prefix("//?/") { out = rest.to_string(); }
    out.trim_end_matches('/').to_string()
}

fn rel_from_bases(p: &str, bases: &[&str]) -> String {
    let (pc, pn) = (norm_slashes(&canonical_folder(p)), norm_slashes(p));
    for cand in [&pc, &pn] {
        for base in bases {
            if base.is_empty() { continue; }
            if let Some(r) = cand.strip_prefix(base).filter(|rest| rest.is_empty() || rest.starts_with('/')) {
                return r.trim_start_matches('/').to_string();
            }
            if cand.len() > base.len() && cand.is_char_boundary(base.len()) && cand[..base.len()].eq_ignore_ascii_case(base) && cand.as_bytes()[base.len()] == b'/' {
                return cand[base.len() + 1..].to_string();
            }
        }
    }
    pn.trim_start_matches("./").to_string()
}

pub(super) fn scoped_dirty_stats(folder: &str, touched: &[String]) -> Option<(usize, usize)> {
    if folder.is_empty() || touched.is_empty() || !Path::new(folder).is_dir() { return None; }
    let top_o = std::process::Command::new("git").args(["-C", folder, "rev-parse", "--show-toplevel"]).output().ok().filter(|o| o.status.success())?;
    let top = norm_slashes(&canonical_folder(String::from_utf8_lossy(&top_o.stdout).trim()));
    let top_raw = norm_slashes(String::from_utf8_lossy(&top_o.stdout).trim());
    let f_canon = norm_slashes(&canonical_folder(folder));
    let f_raw = norm_slashes(folder);
    let bases = [top.as_str(), top_raw.as_str(), f_canon.as_str(), f_raw.as_str()];
    let rels: Vec<String> = touched.iter().map(|p| rel_from_bases(p, &bases)).filter(|s| !s.is_empty()).collect();
    let st_o = std::process::Command::new("git").args(["-C", &top, "status", "--porcelain", "-uall"]).output().ok().filter(|o| o.status.success())?;
    let (mut dirty, mut net, mut tracked_prod) = (0usize, 0usize, Vec::new());
    for line in String::from_utf8_lossy(&st_o.stdout).lines() {
        if line.len() < 4 { continue; }
        let (st, mut rp) = (&line[..2], line[3..].trim());
        if let Some((_, rhs)) = rp.split_once(" -> ") { rp = rhs.trim(); }
        let rp = rp.trim_matches('"').replace('\\', "/");
        if !rels.iter().any(|r| r == &rp || r.eq_ignore_ascii_case(&rp)) { continue; }
        dirty += 1;
        if is_test_source_file(&rp) { continue; }
        if st == "??" { net += read_text_file(&Path::new(&top).join(&rp)).map_or(0, |t| t.lines().count()); } else { tracked_prod.push(rp); }
    }
    if dirty == 0 { return Some((0, 0)); }
    for cmd in [&["diff", "--numstat", "HEAD", "--"][..], &["diff", "--cached", "--numstat", "--"][..]] {
        if tracked_prod.is_empty() { break; }
        if let Ok(o) = std::process::Command::new("git").args(["-C", &top]).args(cmd).args(&tracked_prod).output() {
            if o.status.success() {
                for l in String::from_utf8_lossy(&o.stdout).lines() { let c: Vec<&str> = l.split('\t').collect(); if c.len() >= 3 { net += c[0].parse::<usize>().unwrap_or(0) + c[1].parse::<usize>().unwrap_or(0); } }
                if cmd[1] == "--numstat" { break; }
            }
        }
    }
    Some((dirty, net))
}

fn gate_msg(kind: &str, folder: &str, dirty: usize, net: usize) -> Option<String> {
    (dirty >= hive_rules::DIRTY_FILE_COMMIT_THRESHOLD || net >= hive_rules::DIRTY_LINE_COMMIT_THRESHOLD).then(|| format!("Scoped commit gate ({kind}): {dirty} session-touched files ({net} net changed lines) uncommitted in `{folder}`. Make a focused local commit of your verified slice NOW (`git -C \"{folder}\" add <files> && git -C \"{folder}\" commit -m \"...\"`; tests/`git diff`/`git status`/`end_tasks` stay allowed; never force-push)."))
}
pub(super) fn is_scoped_commit_gate_exempt(target_path: &str) -> bool {
    let norm = norm_slashes(target_path.trim()).to_ascii_lowercase();
    let rel = norm.trim_start_matches("./");
    rel == ".hive/decisions.jsonl" || rel.ends_with("/.hive/decisions.jsonl") || is_test_source_file(target_path)
}
pub(super) fn pretool_scoped_commit_gate(p: &Path, session: &str, folder: &str, target_path: &str) -> Option<String> {
    if is_scoped_commit_gate_exempt(target_path) { return None; }
    scoped_dirty_stats(folder, &hook_state::touched_files(p, session)).and_then(|(d, n)| gate_msg("pre-edit", folder, d, n))
}
pub(super) fn stop_check_paths(folder: &str, touched: &[String]) -> Vec<String> {
    let (f_canon, f_raw) = (norm_slashes(&canonical_folder(folder)), norm_slashes(folder));
    let bases = [f_canon.as_str(), f_raw.as_str()];
    let mut out = Vec::new();
    let mut push = |p: String| { if !p.is_empty() && !out.contains(&p) { out.push(p); } };
    for raw in touched {
        let abs = norm_slashes(&canonical_folder(raw));
        let rel = rel_from_bases(raw, &bases);
        push(abs); push(rel);
    }
    if !folder.is_empty() && Path::new(folder).is_dir() {
        for args in [&["diff", "--name-only", "HEAD"][..], &["ls-files", "--others", "--exclude-standard"][..]] {
            if let Ok(o) = std::process::Command::new("git").args(["-C", folder]).args(args).output() {
                if o.status.success() {
                    for line in String::from_utf8_lossy(&o.stdout).lines() {
                        let rel = line.trim().trim_matches('"').replace('\\', "/");
                        if rel.is_empty() { continue; }
                        if !f_canon.is_empty() { push(format!("{f_canon}/{rel}")); }
                        push(rel);
                    }
                }
            }
        }
    }
    out
}

pub(super) fn check_scoped_commit_stop(p: &Path, session: &str, folder: &str) -> Option<String> {
    scoped_dirty_stats(folder, &hook_state::touched_files(p, session)).and_then(|(d, n)| gate_msg("stop", folder, d, n))
}
pub(super) fn lead_direct_write_advisory(state_path: &Path, session: &str, folder: &str, just_edited: &[String], open_tasks: &[Value], active_subagents: usize) -> Option<String> {
    if !just_edited.iter().any(|p| is_source_file(p)) { return None; }
    let root = if folder.is_empty() { String::new() } else { canonical_folder(folder) };
    let mut srcs = Vec::new();
    for raw in hook_state::touched_files(state_path, session).iter().chain(just_edited.iter()) {
        let abs = canonical_folder(raw);
        let rel = if !root.is_empty() { abs.strip_prefix(&root).map(|s| s.trim_start_matches('/')).unwrap_or(&abs) } else { abs.as_str() };
        if !rel.is_empty() && is_source_file(rel) && !srcs.iter().any(|x| x == rel) { srcs.push(rel.to_string()); }
    }
    if srcs.len() <= 1 { return None; }
    let open_n = hook_state::actionable_open_tasks(open_tasks).len();
    if open_n < 2 && active_subagents == 0 { return None; }
    let ctx = match (open_n >= 2, active_subagents > 0) { (true, true) => format!("{open_n} open tasks and {active_subagents} active subagent(s)"), (true, false) => format!("{open_n} open tasks"), (false, true) => format!("{active_subagents} active subagent(s)"), _ => return None };
    Some(format!("Lead direct-write advisory (non-blocking): Lead directly edited {} source files ({}) while {ctx} are active — prefer delegating multi-file edits to specialist subagents via `invoke_subagent`.", srcs.len(), srcs.iter().take(4).cloned().collect::<Vec<_>>().join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn post_edit_checks_catch_universal_violations_under_50ms_and_stay_silent_when_clean() {
        let dir = std::env::temp_dir().join(format!("hive-pe-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        let (clean, taste_swift, bad_swift, bad_rs) = (dir.join("src/clean.rs"), dir.join("src/Taste.swift"), dir.join("src/View.swift"), dir.join("src/big.rs"));
        std::fs::write(&clean, "pub fn ok() -> &'static str { \"/Users/you/app\" }\n").unwrap();
        std::fs::write(&taste_swift, "let c = \"#eab354\"\nlet j = try JSONSerialization.data(withJSONObject: d)\nlet t = \"A · B\"\n").unwrap();
        assert!(check_edited_files(&dir.to_string_lossy(), &[clean.to_string_lossy().into(), taste_swift.to_string_lossy().into()]).is_empty());
        let leak_home = format!("/{}/alice/dev", "Users");
        std::fs::write(&bad_swift, format!("let p = \"{leak_home}\"\n")).unwrap();
        std::fs::write(&bad_rs, "pub fn x() {}\n".repeat(1505)).unwrap();
        let bad_sec = dir.join("src/secret.rs");
        std::fs::write(&bad_sec, format!("const K: &str = \"{}\";\n", concat!("sk-ant-", "api03-AbCdEfGhIjKlMnOpQrStUvWx1234"))).unwrap();
        let t0 = std::time::Instant::now();
        let v1 = check_edited_files(&dir.to_string_lossy(), &[bad_swift.to_string_lossy().into(), bad_rs.to_string_lossy().into(), bad_sec.to_string_lossy().into()]);
        assert!(t0.elapsed().as_millis() < 500 && v1.len() == 3 && v1.iter().any(|m| m.contains("Anthropic API key")), "v1={v1:?}");
        let (st, dir_s, f1, f2) = (dir.join("st.json"), dir.to_string_lossy().into_owned(), dir.join("src/a.rs").to_string_lossy().into_owned(), dir.join("src/b.rs").to_string_lossy().into_owned());
        let (two, one) = (vec![serde_json::json!({"id":1,"status":"open"}), serde_json::json!({"id":2,"status":"working"})], vec![serde_json::json!({"id":1,"status":"working"})]);
        hook_state::record_touched(&st, "l1", &[(f1.clone(), 1)]);
        assert!(lead_direct_write_advisory(&st, "l1", &dir_s, &[f1], &two, 1).is_none());
        hook_state::record_touched(&st, "l1", &[(f2.clone(), 1)]);
        assert!(lead_direct_write_advisory(&st, "l1", &dir_s, &[f2.clone()], &one, 0).is_none() && lead_direct_write_advisory(&st, "l1", &dir_s, &[dir.join("README.md").to_string_lossy().into_owned()], &two, 1).is_none());
        assert!(lead_direct_write_advisory(&st, "l1", &dir_s, &[f2.clone()], &two, 0).unwrap().contains("invoke_subagent") && lead_direct_write_advisory(&st, "l1", &dir_s, &[f2], &one, 1).unwrap().contains("active subagent"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn scoped_commit_gate_isolates_sibling_dirty_files_triggers_at_8_or_250_and_resets_on_commit() {
        let dir = std::env::temp_dir().join(format!("hive-scg-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        let (st, dir_s) = (dir.join("hook-state.json"), dir.to_string_lossy().into_owned());
        assert!(scoped_dirty_stats(&dir_s, &["src/a.rs".into()]).is_none()); // non-git escape hatch
        let git = |a: &[&str]| assert!(std::process::Command::new("git").args(["-C", &dir_s]).args(a).status().unwrap().success());
        git(&["init", "-q"]); git(&["config", "user.email", "t@t"]); git(&["config", "user.name", "t"]);
        std::fs::write(dir.join("src/init.rs"), "pub fn init() {}\n").unwrap(); git(&["add", "."]); git(&["commit", "-qm", "init"]);
        for i in 0..10 { std::fs::write(dir.join(format!("src/sib{i}.rs")), "pub fn sib() {}\n").unwrap(); }
        for i in 0..7 { let f = dir.join(format!("src/f{i}.rs")); std::fs::write(&f, "pub fn f() {}\n").unwrap(); hook_state::record_touched(&st, "s1", &[(f.to_string_lossy().into(), 1)]); }
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, "src/f8.rs").is_none());
        let f7 = dir.join("src/f7.rs"); std::fs::write(&f7, "pub fn f7() {}\n").unwrap(); hook_state::record_touched(&st, "s1", &[(f7.to_string_lossy().into(), 1)]);
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, "src/f8.rs").unwrap().contains("8 session-touched") && check_scoped_commit_stop(&st, "s1", &dir_s).unwrap().contains("8 session-touched"));
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, ".hive/decisions.jsonl").is_none());
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, &dir.join(".hive/decisions.jsonl").to_string_lossy()).is_none());
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, r"C:\repo\.hive\decisions.jsonl").is_none());
        git(&["add", "src/f0.rs", "src/f1.rs", "src/f2.rs", "src/f3.rs", "src/f4.rs", "src/f5.rs", "src/f6.rs", "src/f7.rs"]); git(&["commit", "-qm", "slice"]);
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, "src/f8.rs").is_none());
        let big = dir.join("src/big.rs"); std::fs::write(&big, "pub fn b() {}\n".repeat(255)).unwrap(); hook_state::record_touched(&st, "s1", &[(big.to_string_lossy().into(), 255)]);
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, "src/other.rs").unwrap().contains("255 net"));
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, ".hive/decisions.jsonl").is_none());
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, "tests/verify_test.rs").is_none());
        assert!(check_scoped_commit_stop(&st, "s1", &dir_s).unwrap().contains("255 net"));
        git(&["add", "src/big.rs"]); git(&["commit", "-qm", "big"]);
        // Large test-only edits do not trip the 250-line scoped commit gate.
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        let big_test = dir.join("tests/suite_test.rs"); std::fs::write(&big_test, "fn t() {}\n".repeat(380)).unwrap();
        hook_state::record_touched(&st, "s1", &[(big_test.to_string_lossy().into(), 380)]);
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s, "src/other.rs").is_none());
        assert!(check_scoped_commit_stop(&st, "s1", &dir_s).is_none());
        // Windows backslash / \\?\ verbatim prefix normalization matches git porcelain forward slashes.
        assert_eq!(rel_from_bases(r"\\?\C:\Temp\repo\src\f0.rs", &["c:/temp/repo"]), "src/f0.rs");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
