//! Fast deterministic PostToolUse file checks (<50ms) and structural scoped commit gate (#4720-#4722).
use super::{canonical_folder, hook_state};
use hive_protocol::rules::{is_source_file, read_text_file};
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

fn middle_dot_in_literal(line: &str) -> bool {
    if !line.contains('·') || line.contains("contains(") || line.contains("includes(") || line.contains("replace") || line.contains("/·/") || line.contains("[·]") { return false; }
    let (mut q, mut esc, mut tag) = (None::<char>, false, false);
    for c in line.chars() {
        if esc { esc = false; continue; }
        if q.is_some() { if c == '\\' { esc = true; } else if c == '·' { return true; } else if Some(c) == q { q = None; } continue; }
        match c { '"' | '\'' | '`' => q = Some(c), '<' => tag = true, '>' => tag = false, '·' if !tag => return true, _ => {} }
    }
    false
}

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
        let (ext, test_f) = (Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase(), is_test_rel(rel));
        if is_source_file(rel) && txt.lines().count() > 1500 { out.push(format!("Post-edit check ({rel}): exceeds 1500 LOC budget ({} lines) — split into a focused module.", txt.lines().count())); }
        let (mut y_ln, mut js_ln, mut md_ln, mut ul_ln) = (0, 0, 0, 0);
        for (idx, line) in txt.lines().enumerate() {
            let tr = line.trim();
            if ext == "rs" && tr.starts_with("#[cfg(test)]") { break; }
            if tr.starts_with("//") || tr.starts_with('#') || tr.starts_with("<!--") || tr.contains("@rule-exempt") { continue; }
            let low = line.to_ascii_lowercase();
            if y_ln == 0 && !test_f && matches!(ext.as_str(), "swift" | "css" | "js" | "ts" | "svelte" | "html") && (low.contains("#eab354") || low.contains("#facc15")) { y_ln = idx + 1; }
            if js_ln == 0 && !test_f && ext == "swift" && line.contains("JSONSerialization.data(withJSONObject:") && !line.contains("safeJSONData") { js_ln = idx + 1; }
            if md_ln == 0 && !test_f && matches!(ext.as_str(), "swift" | "js" | "svelte" | "html") && !rel.ends_with("chat_static.test.sh") && middle_dot_in_literal(line) { md_ln = idx + 1; }
            if ul_ln == 0 && !test_f && is_source_file(rel) && raw_users_leak(line).is_some() { ul_ln = idx + 1; }
        }
        if y_ln > 0 { out.push(format!("Post-edit check ({rel}:{y_ln}): banned yellow hex (#eab354/#facc15) — use design-token colors.")); }
        if js_ln > 0 { out.push(format!("Post-edit check ({rel}:{js_ln}): avoid raw `JSONSerialization.data(withJSONObject:` — use `JSONEncoder`/`Codable`.")); }
        if md_ln > 0 { out.push(format!("Post-edit check ({rel}:{md_ln}): avoid middle-dot (`·`) UI separator inside UI strings.")); }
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
    let (mut dirty, mut net, mut tracked) = (0usize, 0usize, Vec::new());
    for line in String::from_utf8_lossy(&st_o.stdout).lines() {
        if line.len() < 4 { continue; }
        let (st, mut rp) = (&line[..2], line[3..].trim());
        if let Some((_, rhs)) = rp.split_once(" -> ") { rp = rhs.trim(); }
        let rp = rp.trim_matches('"').replace('\\', "/");
        if !rels.iter().any(|r| r == &rp || r.eq_ignore_ascii_case(&rp)) { continue; }
        dirty += 1;
        if st == "??" { net += read_text_file(&Path::new(&top).join(&rp)).map_or(0, |t| t.lines().count()); } else { tracked.push(rp); }
    }
    if dirty == 0 { return Some((0, 0)); }
    for cmd in [&["diff", "--numstat", "HEAD", "--"][..], &["diff", "--cached", "--numstat", "--"][..]] {
        if tracked.is_empty() { break; }
        if let Ok(o) = std::process::Command::new("git").args(["-C", &top]).args(cmd).args(&tracked).output() {
            if o.status.success() {
                for l in String::from_utf8_lossy(&o.stdout).lines() { let c: Vec<&str> = l.split('\t').collect(); if c.len() >= 3 { net += c[0].parse::<usize>().unwrap_or(0) + c[1].parse::<usize>().unwrap_or(0); } }
                if cmd[1] == "--numstat" { break; }
            }
        }
    }
    Some((dirty, net))
}

fn gate_msg(kind: &str, folder: &str, dirty: usize, net: usize) -> Option<String> {
    (dirty >= 8 || net >= 250).then(|| format!("Scoped commit gate ({kind}): {dirty} session-touched files ({net} net changed lines) uncommitted in `{folder}`. Make a focused local `git commit` of your verified slice NOW (`git add`/`git commit`/`git diff`/`git status`/tests/`end_tasks` stay allowed; do NOT `git push`)."))
}
pub(super) fn pretool_scoped_commit_gate(p: &Path, session: &str, folder: &str) -> Option<String> {
    scoped_dirty_stats(folder, &hook_state::touched_files(p, session)).and_then(|(d, n)| gate_msg("pre-edit", folder, d, n))
}
pub(super) fn check_scoped_commit_stop(p: &Path, session: &str, folder: &str) -> Option<String> {
    scoped_dirty_stats(folder, &hook_state::touched_files(p, session)).and_then(|(d, n)| gate_msg("stop", folder, d, n))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn post_edit_checks_catch_all_five_violations_under_50ms_and_stay_silent_when_clean() {
        let dir = std::env::temp_dir().join(format!("hive-pe-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        let (clean, bad_swift, bad_rs) = (dir.join("src/clean.rs"), dir.join("src/View.swift"), dir.join("src/big.rs"));
        std::fs::write(&clean, "pub fn ok() -> &'static str { \"/Users/you/app\" }\n").unwrap();
        assert!(check_edited_files(&dir.to_string_lossy(), &[clean.to_string_lossy().into()]).is_empty());
        let leak_home = format!("/{}/alice/dev", "Users");
        std::fs::write(&bad_swift, format!("let c = \"#eab354\"\nlet j = try JSONSerialization.data(withJSONObject: d)\nlet t = \"A · B\"\nlet p = \"{leak_home}\"\n")).unwrap();
        std::fs::write(&bad_rs, "pub fn x() {}\n".repeat(1505)).unwrap();
        let t0 = std::time::Instant::now();
        let v1 = check_edited_files(&dir.to_string_lossy(), &[bad_swift.to_string_lossy().into(), bad_rs.to_string_lossy().into()]);
        assert!(t0.elapsed().as_millis() < 50 && v1.len() == 5, "v1={v1:?}");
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
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s).is_none());
        let f7 = dir.join("src/f7.rs"); std::fs::write(&f7, "pub fn f7() {}\n").unwrap(); hook_state::record_touched(&st, "s1", &[(f7.to_string_lossy().into(), 1)]);
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s).unwrap().contains("8 session-touched") && check_scoped_commit_stop(&st, "s1", &dir_s).unwrap().contains("8 session-touched"));
        git(&["add", "src/f0.rs", "src/f1.rs", "src/f2.rs", "src/f3.rs", "src/f4.rs", "src/f5.rs", "src/f6.rs", "src/f7.rs"]); git(&["commit", "-qm", "slice"]);
        assert!(pretool_scoped_commit_gate(&st, "s1", &dir_s).is_none());
        let big = dir.join("src/big.rs"); std::fs::write(&big, "pub fn b() {}\n".repeat(255)).unwrap(); hook_state::record_touched(&st, "s1", &[(big.to_string_lossy().into(), 255)]);
        assert!(check_scoped_commit_stop(&st, "s1", &dir_s).unwrap().contains("255 net"));
        // Windows backslash / \\?\ verbatim prefix normalization matches git porcelain forward slashes.
        assert_eq!(rel_from_bases(r"\\?\C:\Temp\repo\src\f0.rs", &["c:/temp/repo"]), "src/f0.rs");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
