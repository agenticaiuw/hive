//! Outcome revision deduplication, live non-closing working outcome updates, and exact unified code diff synthesis.
use crate::db::Db;
use hive_protocol::{diff_budget::{assemble_budgeted_diff, candidate_matches_hint, extract_file_hints, split_diff_sections, LOCKFILES, MAX_UNHINTED_COMMIT_FILES}, str_val as s};
#[cfg(test)]
use hive_protocol::diff_budget::MAX_DIFF_BYTES;
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path, process::{Command, Stdio}};

fn alnum_spans(text: &str, ascii: bool) -> Vec<(usize, usize)> {
    let (mut spans, mut start) = (Vec::new(), None::<usize>);
    for (idx, ch) in text.char_indices() {
        if if ascii { ch.is_ascii_alphanumeric() } else { ch.is_alphanumeric() } { if start.is_none() { start = Some(idx); } }
        else if let Some(si) = start.take() { spans.push((si, idx)); }
    }
    if let Some(si) = start { spans.push((si, text.len())); }
    spans
}

fn normalize_outcome_text(raw: &str) -> String {
    let low = raw.to_lowercase();
    let (b, mut cleaned, mut i) = (low.as_bytes(), String::with_capacity(low.len()), 0usize);
    while i < b.len() {
        if low[i..].starts_with("/api/files/") && b.get(i + 11).is_some_and(u8::is_ascii_digit) {
            i += 11;
            while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b')' | b']' | b'"' | b'\'' | b'*') { i += 1; }
            cleaned.push_str("/api/files/file");
        } else if b[i] == b'[' && b.get(i + 1).is_some_and(|c| matches!(c, b'r' | b'm')) && b.get(i + 2).is_some_and(u8::is_ascii_digit) {
            let mut j = i + 2;
            while j < b.len() && b[j].is_ascii_digit() { j += 1; }
            if b.get(j) == Some(&b']') { i = j + 1; } else { cleaned.push('['); i += 1; }
        } else {
            let ch = low[i..].chars().next().unwrap();
            cleaned.push(ch); i += ch.len_utf8();
        }
    }
    let (cb, mut out) = (cleaned.as_bytes(), String::with_capacity(cleaned.len()));
    for (si, ei) in alnum_spans(&cleaned, false) {
        let tok = &cleaned[si..ei];
        let is_sha = !(si > 0 && cb[si - 1] == b'#') && (7..=40).contains(&tok.len()) && tok.bytes().all(|x| x.is_ascii_hexdigit()) && tok.bytes().any(|x| matches!(x, b'a'..=b'f'));
        if !out.is_empty() { out.push(' '); }
        out.push_str(if is_sha { "sha" } else { tok });
    }
    out
}

pub(crate) fn is_redundant_outcome_revision(older: &Value, newer: &Value) -> bool {
    let (oh, nh, od, nd) = (s(&older["outcome_html"]), s(&newer["outcome_html"]), s(&older["outcome_diff"]), s(&newer["outcome_diff"]));
    if (!oh.trim().is_empty() && oh.trim() != nh.trim()) || (!od.trim().is_empty() && od.trim() != nd.trim()) { return false; }
    let (on, nn) = (s(&older["need"]), s(&newer["need"]));
    if s(&older["status"]) == "needs" && !on.trim().is_empty() {
        let (on_n, nn_n) = (normalize_outcome_text(&on), normalize_outcome_text(&nn));
        let same_need = !nn_n.is_empty() && (on_n == nn_n || nn_n.contains(&on_n) || on_n.contains(&nn_n));
        if !same_need && !normalize_outcome_text(&s(&newer["outcome"])).contains(&on_n) { return false; }
    }
    let (oa, ob) = (normalize_outcome_text(&s(&older["outcome"])), normalize_outcome_text(&s(&newer["outcome"])));
    if oa == ob { return true; }
    let set_a: HashSet<&str> = oa.split_whitespace().filter(|w| w.len() >= 3).collect();
    if set_a.is_empty() { return true; }
    let set_b: HashSet<&str> = ob.split_whitespace().filter(|w| w.len() >= 3).collect();
    let (inter, union) = (set_a.intersection(&set_b).count() as f64, set_a.union(&set_b).count() as f64);
    let (jacc, ov) = (if union > 0.0 { inter / union } else { 1.0 }, inter / set_a.len() as f64);
    (jacc >= 0.48 && ov >= 0.60) || ov >= 0.85
}

pub(crate) fn deduplicate_outcome_history(raw: Vec<Value>) -> Vec<Value> {
    let mut kept = Vec::with_capacity(raw.len());
    for rev in raw.into_iter().rev() {
        if rev["is_current"] == true || kept.is_empty() || !kept.iter().any(|n| is_redundant_outcome_revision(&rev, n)) { kept.push(rev); }
    }
    kept.reverse();
    for (i, r) in kept.iter_mut().enumerate() { r["rev"] = json!((i + 1) as i64); }
    kept
}

pub(crate) fn prune_latest_redundant_revision(db: &Db, task_id: i64) {
    let Some(rev) = db.get("select id, status, need, outcome, outcome_html, outcome_diff from task_outcome_revisions where task_id=? order by id desc limit 1", args!(task_id)) else { return; };
    let Some(cur) = db.get("select status, coalesce(need,'') as need, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff from tasks where id=?", args!(task_id)) else { return; };
    if is_redundant_outcome_revision(&rev, &cur) { db.run("delete from task_outcome_revisions where id=?", args!(rev["id"].as_i64().unwrap_or(0))); }
}

fn run_git(dir: &Path, args: &[&str]) -> Option<String> {
    let run = |pre: &[String]| { let mut c = Command::new("git"); c.args(pre).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()); hive_protocol::run_timed_cmd(c, 4).ok().filter(|(ok, _, _)| *ok).map(|(_, o, _)| o) };
    run(&["-C".into(), dir.to_string_lossy().into_owned()]).or_else(|| run(&[format!("--git-dir={}", dir.join(".git").display()), format!("--work-tree={}", dir.display())]))
}

fn step_diff_dedup(repo_dir: Option<&Path>, step: &Value, raw: &str, seen: &mut HashSet<String>) -> Option<String> {
    let mut p = ["file_path", "path", "file"].iter().filter_map(|k| step[*k].as_str()).map(str::trim).find(|x| !x.is_empty()).unwrap_or("").to_string();
    if p.is_empty() { p = raw.lines().find_map(|l| l.strip_prefix("+++ b/").or_else(|| l.strip_prefix("--- a/"))).unwrap_or("").trim().to_string(); }
    if let Some(rel) = repo_dir.and_then(|d| p.strip_prefix(d.to_string_lossy().as_ref())) { p = rel.to_string(); }
    let p = { let t = p.trim_start_matches("./").trim_start_matches('/'); if t.is_empty() { "file" } else { t } };
    let block = if raw.starts_with("diff --git ") { raw.to_string() } else { format!("diff --git a/{p} b/{p}\n{raw}") };
    let (mut hdr, mut hunks, mut cur) = (Vec::new(), Vec::new(), Vec::new());
    for line in block.lines() {
        if line.starts_with("@@ ") { if !cur.is_empty() { hunks.push(std::mem::take(&mut cur)); } cur.push(line); } else if !cur.is_empty() { cur.push(line); } else { hdr.push(line); }
    }
    if !cur.is_empty() { hunks.push(cur); }
    if hunks.is_empty() { return seen.insert(block.clone()).then_some(block); }
    let kept: Vec<String> = hunks.into_iter().map(|h| h.join("\n")).filter(|h| seen.insert(format!("{p}\0{h}"))).collect();
    (!kept.is_empty()).then(|| format!("{}\n{}", hdr.join("\n"), kept.join("\n")))
}

pub(crate) fn synthesize_task_outcome_diff(repo_dir: Option<&Path>, outcome: &str, steps: &[Value], edited_files: &[String], base_head: Option<&str>) -> String {
    let (mut sections, mut seen) = (Vec::new(), HashSet::new());
    for st in steps {
        let raw = ["diff", "patch", "unified_diff"].iter().filter_map(|k| st[*k].as_str()).find(|x| !x.trim().is_empty()).unwrap_or("").trim();
        if let Some(chunk) = (!raw.is_empty()).then(|| step_diff_dedup(repo_dir, st, raw, &mut seen)).flatten() {
            sections.extend(split_diff_sections(&chunk));
        }
    }
    let Some(dir) = repo_dir.filter(|d| d.join(".git").exists()) else { return assemble_budgeted_diff(sections); };
    let (mut commits, mut checked, ob) = (Vec::new(), 0usize, outcome.as_bytes());
    for (si, ei) in alnum_spans(outcome, true) {
        let tok = &outcome[si..ei];
        if commits.len() >= 3 || checked >= 20 { break; }
        if (si > 0 && matches!(ob[si - 1], b'#' | b'_')) || ob.get(ei) == Some(&b'_') || !(7..=40).contains(&tok.len())
            || !tok.bytes().all(|x| x.is_ascii_hexdigit()) || (tok.bytes().all(|x| x.is_ascii_digit()) && tok.len() < 12) { continue; }
        checked += 1;
        if let Some(full) = run_git(dir, &["rev-parse", "--verify", &format!("{tok}^{{commit}}")]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && !commits.contains(s)) { commits.push(full); }
    }
    let hints = extract_file_hints(outcome);
    let matches_hint = |f: &str| hints.iter().any(|h| candidate_matches_hint(f, h));
    for sha in &commits {
        let Some(names) = run_git(dir, &["-c", "core.quotepath=false", "diff-tree", "--root", "--no-commit-id", "--name-only", "-r", sha]) else { continue };
        let non_lock: Vec<String> = names.lines().map(str::trim).filter(|f| !f.is_empty() && (!Path::new(f).file_name().and_then(|n| n.to_str()).is_some_and(|n| LOCKFILES.iter().any(|l| n.eq_ignore_ascii_case(l))) || matches_hint(f))).map(|f| f.replace('\\', "/")).collect();
        let matched: Vec<String> = non_lock.iter().filter(|f| matches_hint(f)).cloned().collect();
        let scoped: &[String] = if matched.len() >= 2 { &non_lock } else if !matched.is_empty() { &matched } else if hints.is_empty() && non_lock.len() <= MAX_UNHINTED_COMMIT_FILES { &non_lock } else { &[] };
        if scoped.is_empty() { continue; }
        let mut gargs = vec!["-c", "core.quotepath=false", "show", "--format=", "--unified=3", sha.as_str(), "--"]; gargs.extend(scoped.iter().map(String::as_str));
        if let Some(d) = run_git(dir, &gargs).filter(|d| !d.trim().is_empty()) {
            sections.extend(split_diff_sections(&d));
        }
    }
    if sections.is_empty() && !edited_files.is_empty() {
        let mut gargs = vec!["-c", "core.quotepath=false", "diff", "--unified=3", base_head.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("HEAD"), "--"];
        gargs.extend(edited_files.iter().map(|s| s.trim()).filter(|f| !f.is_empty()));
        if gargs.len() > 6 { if let Some(d) = run_git(dir, &gargs).filter(|d| !d.trim().is_empty()) { sections.extend(split_diff_sections(&d)); } }
    }
    assemble_budgeted_diff(sections)
}

/// Extract optional live non-closing outcome text from `outcome`, `live_answer`, or `working_outcome`.
pub(crate) fn extract_live_outcome(b: &Value) -> Option<String> {
    ["outcome", "live_answer", "working_outcome"]
        .into_iter()
        .find_map(|k| b[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
}

/// Returns true when an `end_tasks` item requests a live non-closing outcome update (keeps `status='working'`).
pub(crate) fn is_live_working_end_item(item: &Value) -> bool {
    let st = s(&item["status"]).trim().to_ascii_lowercase();
    if st == "working" { return true; }
    st.is_empty()
        && item["done"] != true
        && extract_live_outcome(item).is_some()
        && s(&item["why"]).trim().is_empty()
        && s(&item["need"]).trim().is_empty()
        && item["options"].as_array().is_none_or(Vec::is_empty)
        && item["fields"].as_array().is_none_or(Vec::is_empty)
        && crate::domain::parse_depends_on(&item["depends_on"]).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dedups_file_id_churn_and_near_duplicates_while_keeping_distinct_revisions() {
        let r = |id, st, need, out, cur| json!({"id":id,"status":st,"need":need,"outcome":out,"outcome_html":"","outcome_diff":"","is_current":cur});
        let (r1, r2, r3) = (r(1, "done", "", "Fixed layout and attached ![shot](/api/files/18874-ui.png) in a1b2c3d [R12].", false), r(2, "done", "", "Fixed layout and attached ![shot](/api/files/18877-ui.png) in 9f8e7d6.", false), r(3, "done", "", "Rebuilt sidebar layout, verified dark-mode spacing, and shipped release commit c8180231.", true));
        let d_file = deduplicate_outcome_history(vec![r1, r2]);
        assert_eq!((d_file.len(), d_file[0]["id"].as_i64(), d_file[0]["rev"].as_i64()), (1, Some(2), Some(1)));
        let (sim_a, sim_b) = (r(10, "done", "", "Updated catchup deduplication scoring and added unit tests for outcome history.", false), r(11, "done", "", "Updated catchup deduplication scoring, added unit tests for outcome history, and tagged sha deadbeef.", true));
        assert!(is_redundant_outcome_revision(&sim_a, &sim_b));
        let kept = deduplicate_outcome_history(vec![r(9, "needs", "Approve Stripe webhook rotation", "Draft v1: prepared deployment checklist.", false), sim_a, sim_b, r3]);
        assert_eq!((kept.len(), kept[0]["id"].as_i64(), kept[0]["rev"].as_i64(), kept[1]["rev"].as_i64()), (3, Some(9), Some(1), Some(2)));
        let db = Db::open(":memory:");
        let tid = db.run("insert into tasks(title,quote,status,outcome,at,updated) values('T','Q','done','Fixed ![x](/api/files/10)',1,1)", &[]);
        db.run("update tasks set outcome='Fixed ![x](/api/files/11)', updated=2 where id=?", args!(tid));
        prune_latest_redundant_revision(&db, tid);
        assert_eq!(db.get("select count(*) as n from task_outcome_revisions where task_id=?", args!(tid)).unwrap()["n"].as_i64(), Some(0));
    }
    #[test]
    fn synthesizes_scoped_commit_diff_ignoring_hex_colors_and_caps_40kb() {
        let dir = std::env::temp_dir().join(format!("hive-outcome-diff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let git = |a: &[&str]| { let o = Command::new("git").args(["-C", &dir.to_string_lossy()]).args(a).output().unwrap(); assert!(o.status.success()); String::from_utf8_lossy(&o.stdout).trim().to_string() };
        git(&["init"]); git(&["config", "user.email", "t@example.com"]); git(&["config", "user.name", "T"]);
        for (f, c) in [("RuntimeSync.swift", "let x = 1\n"), ("Other.swift", "let y = 1\n"), ("Cargo.lock", "v1\n")] { std::fs::write(dir.join(f), c).unwrap(); }
        git(&["add", "."]); git(&["commit", "-m", "init"]);
        for (f, c) in [("RuntimeSync.swift", "let x = 2\n"), ("Other.swift", "let y = 2\n"), ("Cargo.lock", "v2\n")] { std::fs::write(dir.join(f), c).unwrap(); }
        git(&["add", "."]); git(&["commit", "-m", "update"]);
        let diff = synthesize_task_outcome_diff(Some(&dir), &format!("Styled #0b0d12 and fixed RuntimeSync.swift in {}.", git(&["rev-parse", "--short=12", "HEAD"])), &[], &[], None);
        assert!(diff.contains("RuntimeSync.swift") && diff.contains("+let x = 2") && !diff.contains("Other.swift") && !diff.contains("Cargo.lock"));
        std::fs::write(dir.join("RuntimeSync.swift"), format!("{}\n", "let big_line_payload = 1234567890;\n".repeat(4500))).unwrap();
        let fb = synthesize_task_outcome_diff(Some(&dir), "Edited", &[], &["RuntimeSync.swift".into()], None);
        assert!(fb.len() <= MAX_DIFF_BYTES && fb.contains("... (file diff truncated: +4501/-1 lines total)"));
        let step_d = synthesize_task_outcome_diff(None, "", &[json!({"file_path":"a.rs","diff":"--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new"}), json!({"file_path":"a.rs","diff":"diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new"})], &[], None);
        assert!((step_d.matches("@@ -1 +1 @@").count() == 1) && step_d.starts_with("diff --git a/a.rs b/a.rs\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn synthesizes_all_55_files_with_budgeted_exact_totals_and_wildcard_expansion() {
        let dir = std::env::temp_dir().join(format!("hive-odiff-55-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("mac")).unwrap(); std::fs::create_dir_all(dir.join("web")).unwrap();
        let git = |a: &[&str]| { let o = Command::new("git").args(["-C", &dir.to_string_lossy()]).args(a).output().unwrap(); assert!(o.status.success()); String::from_utf8_lossy(&o.stdout).trim().to_string() };
        git(&["init"]); git(&["config", "user.email", "t@example.com"]); git(&["config", "user.name", "T"]);
        let init_big: String = (0..1226).map(|i| format!("echo old_script_line_{i:04}_padding_payload_content\n")).collect();
        let big_del: String = (0..1500).map(|i| format!("let retired_{i:04} = \"payload_{i:04}\"\n")).collect();
        std::fs::write(dir.join("00_first_huge.sh"), &init_big).unwrap();
        std::fs::write(dir.join("mac/ComposerOne.swift"), &big_del).unwrap();
        std::fs::write(dir.join("mac/ComposerTwo.swift"), &big_del).unwrap();
        for i in 0..52 { std::fs::write(dir.join(format!("web/mod_{i:02}.ts")), format!("export const m{i:02} = 1;\n")).unwrap(); }
        git(&["add", "."]); git(&["commit", "-m", "base"]);
        let next_big: String = (0..449).map(|i| format!("echo new_script_line_{i:04}_padding_payload_content\n")).collect();
        std::fs::write(dir.join("00_first_huge.sh"), &next_big).unwrap();
        std::fs::remove_file(dir.join("mac/ComposerOne.swift")).unwrap();
        std::fs::remove_file(dir.join("mac/ComposerTwo.swift")).unwrap();
        for i in 0..52 { std::fs::write(dir.join(format!("web/mod_{i:02}.ts")), format!("export const m{i:02} = 2;\n")).unwrap(); }
        git(&["add", "-A"]); git(&["commit", "-m", "multi55"]);
        let sha = git(&["rev-parse", "--short=12", "HEAD"]);

        let d_wild = synthesize_task_outcome_diff(Some(&dir), &format!("Migrated in {sha}: removed `Composer*.swift` and updated `web/*`."), &[], &[], None);
        assert!(d_wild.len() <= MAX_DIFF_BYTES && d_wild.matches("diff --git ").count() == 55);
        assert!(d_wild.contains("+449/-1226 lines total") && d_wild.contains("+0/-1500 lines total") && d_wild.contains("web/mod_51.ts"));

        let d_unhint = synthesize_task_outcome_diff(Some(&dir), &format!("Landed {sha}."), &[], &[], None);
        assert!(d_unhint.len() <= MAX_DIFF_BYTES && d_unhint.matches("diff --git ").count() == 55);

        let d_one = synthesize_task_outcome_diff(Some(&dir), &format!("Touched `web/mod_00.ts` in {sha}."), &[], &[], None);
        assert!(d_one.matches("diff --git ").count() == 1 && d_one.contains("web/mod_00.ts"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
