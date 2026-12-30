//! Outcome revision deduplication, live non-closing working outcome updates, and exact unified code diff synthesis.
use crate::{db::{now, Db}, hive::Hive, ops};
use hive_protocol::{diff_budget::{assemble_budgeted_diff, candidate_matches_hint, extract_file_hints, split_diff_sections, LOCKFILES, MAX_UNHINTED_COMMIT_FILES}, short, str_val as s};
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
        && Hive::parse_depends_on(&item["depends_on"]).is_empty()
}

/// Persist a live non-closing outcome on an active task while keeping `status='working'` (never flips to `done` or `needs`).
/// Append-only revision safe: SQLite `tasks_outcome_history` snapshots prior outcomes automatically before update.
pub(crate) fn apply_live_working_outcome(hive: &Hive, tid: i64, aid: i64, cur_st: &str, prev_started: i64, b: &Value, ts: i64) -> Result<bool, String> {
    if b["log_only"] == true || matches!(cur_st, "done" | "needs" | "dropped") { return Ok(false); }
    let Some(raw_out) = extract_live_outcome(b) else { return Ok(false); };
    let (out_html, out_diff) = (s(&b["outcome_html"]), s(&b["outcome_diff"]));
    if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
    let uploaded = hive.auto_upload_outcome_images(&raw_out, &hive.task_folder(tid));
    let exp_prog = short(ops::summary_text(&s(&b["progress"])), 240);
    let prog_hint = if !exp_prog.is_empty() { exp_prog } else if !s(&b["summary"]).trim().is_empty() { String::new() } else { short(ops::summary_text(&uploaded), 240) };
    let refresh_start = prev_started <= 0;
    hive.db.run(
        "update tasks set status=case when status in ('open','idle','queued','waiting_on') then 'working' else status end, outcome=?1, outcome_html=case when trim(?2)!='' then ?2 else outcome_html end, outcome_diff=case when trim(?3)!='' then ?3 else outcome_diff end, outcome_at=?4, progress=case when trim(?5)!='' then ?5 else progress end, started_at=case when ?6=1 then ?4 else started_at end, phase_changed_at=case when status!='working' then ?4 else phase_changed_at end, updated=?4 where id=?7 and status not in ('done','needs','dropped')",
        args!(uploaded.clone(), out_html, out_diff, ts, prog_hint, i64::from(refresh_start), tid),
    );
    prune_latest_redundant_revision(&hive.db, tid);
    if s(&b["text"]).trim() != raw_out { hive.log(aid, tid, 0, "agent", &uploaded); }
    Ok(true)
}

/// Publish a live non-closing outcome from a native Hive worker (`report_progress` or `end_tasks(status='working')`).
pub(crate) fn publish_worker_live_outcome(hive: &Hive, agent: i64, root_task: i64, target_tid: i64, a: &Value, ts: i64) -> Result<Value, String> {
    if target_tid <= 0 { return Err("Give `task` id to publish a live working outcome.".into()); }
    if extract_live_outcome(a).is_none() { return Err("Give non-empty `outcome` when publishing a live `working` task update.".into()); }
    let Some(row) = hive.db.get("select id, coalesce(agent_id,0) as agent_id, coalesce(project,'') as project, coalesce(mode,'worker') as mode, status, coalesce(started_at,0) as started_at from tasks where id=?", args!(target_tid)) else {
        return Err(format!("No such task #{target_tid}."));
    };
    let (row_aid, cur_st, prev_started) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["status"]), row["started_at"].as_i64().unwrap_or(0));
    if agent > 0 {
        let allow_root = target_tid == root_task && matches!(s(&row["mode"]).as_str(), "checklist" | "direct" | "worker");
        let is_assigned = matches!(s(&row["mode"]).as_str(), "checklist" | "direct" | "worker") && hive.is_assigned_target_task(root_task, target_tid);
        let same_proj = s(&row["mode"]) == "checklist" && hive.is_same_named_project_checklist_authorized(agent, root_task, &s(&row["project"]));
        if !is_assigned && !same_proj && (row_aid != agent || (s(&row["mode"]) != "checklist" && !allow_root)) {
            return Err(format!("Task #{target_tid} is not owned by this session."));
        }
    }
    if matches!(cur_st.as_str(), "done" | "needs" | "dropped") {
        return Err(format!("Task #{target_tid} is already `{cur_st}`; cannot publish a live working outcome."));
    }
    let owner_aid = if row_aid > 0 { row_aid } else { agent };
    apply_live_working_outcome(hive, target_tid, owner_aid, &cur_st, prev_started, a, ts)?;
    hive.bump();
    Ok(json!({"task": target_tid, "status": "working", "outcome_updated": true}))
}

pub(crate) fn handle_worker_report_progress(hive: &Hive, actor: ops::Actor, a: &Value) -> Result<String, String> {
    let (phase, summary, blocker, has_live) = (s(&a["phase"]), s(&a["summary"]), s(&a["blocker"]), extract_live_outcome(a).is_some());
    let mut msg = if !summary.trim().is_empty() || !blocker.trim().is_empty() {
        ops::report_progress(hive, actor, &phase, &summary, &blocker)?
    } else if has_live {
        String::new()
    } else {
        return Err("Give a progress summary, blocker, or live `outcome`.".into());
    };
    if has_live {
        let target_tid = a["task"].as_i64().filter(|&n| n > 0).unwrap_or(actor.task_id);
        let pub_res = publish_worker_live_outcome(hive, actor.agent_id, actor.task_id, target_tid, a, now())?;
        let note = format!("Published live outcome on task #{} (status remains working).", pub_res["task"].as_i64().unwrap_or(target_tid));
        if msg.is_empty() { msg = note; } else { msg.push('\n'); msg.push_str(&note); }
    }
    Ok(msg)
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

    #[test]
    fn live_non_closing_outcome_updates_persist_on_working_tasks_and_surface_immediately() {
        use crate::{api, hive::Engine, http::Req};
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
        let (ts, tok) = (now(), "tok-5244-live");
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(api::hash(tok), "test", ts));
        let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','external','antigravity:ext-5244','working',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,updated) values('hive','Fix cache bug','Why is cache broken? Fix it.','working',?,'external',?,?,?)", args!(ext_aid, ts, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, ext_aid));

        let post = |path: String, body: Value| api::handle(&hive, Req {
            method: "POST".into(), path, query: Default::default(),
            headers: [("authorization".into(), format!("Bearer {tok}")), ("content-type".into(), "application/json".into())].into(),
            body: serde_json::to_vec(&body).unwrap(), peer: "127.0.0.1".into(),
        });
        let get = |path: String| api::handle(&hive, Req {
            method: "GET".into(), path, query: Default::default(),
            headers: [("authorization".into(), format!("Bearer {tok}"))].into(),
            body: vec![], peer: "127.0.0.1".into(),
        });

        // 1. log_only=true must NOT overwrite tasks.outcome.
        let r_lo = post(format!("/api/tasks/{tid}/progress"), json!({"who": "agent", "outcome": "Ignored log_only", "log_only": true}));
        assert_eq!(r_lo.status, 200);
        assert_eq!(s(&hive.db.get("select coalesce(outcome,'') as o from tasks where id=?", args!(tid)).unwrap()["o"]), "");

        // 2. POST /api/tasks/:id/progress with `outcome` persists immediately on `working` task without flipping to `done` or `needs`.
        let v_before = hive.state_ver();
        let diag1 = "Root cause: cache key omits tenant_id, causing cross-tenant misses. Implementing the keyed fix now.";
        let r1 = post(format!("/api/tasks/{tid}/progress"), json!({"who": "agent", "outcome": diag1}));
        assert_eq!(r1.status, 200);
        assert!(hive.state_ver() > v_before, "live outcome update must call hive.bump()");
        let row1 = hive.db.get("select status, outcome, outcome_at, completed_at, why, need from tasks where id=?", args!(tid)).unwrap();
        assert_eq!((s(&row1["status"]).as_str(), s(&row1["outcome"]).as_str(), row1["completed_at"].as_i64()), ("working", diag1, Some(0)));
        assert!(row1["outcome_at"].as_i64().unwrap_or(0) >= ts && row1["why"].is_null() && row1["need"].is_null());

        // Immediately visible in both GET /api/state AND GET /api/tasks/:id/outcome!
        let st_v: Value = serde_json::from_slice(&get("/api/state".into()).body).unwrap();
        let st_t = st_v["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(tid)).unwrap();
        assert_eq!((s(&st_t["status"]).as_str(), s(&st_t["outcome"]).as_str()), ("working", diag1));
        assert!(st_t["outcome_at"].as_i64().unwrap_or(0) >= ts);
        let out_v: Value = serde_json::from_slice(&get(format!("/api/tasks/{tid}/outcome")).body).unwrap();
        assert_eq!((s(&out_v["status"]).as_str(), s(&out_v["outcome"]).as_str()), ("working", diag1));

        // 3. Second distinct live update via `live_answer` preserves prior answer append-only in task_outcome_revisions while staying `working`.
        let diag2 = "Benchmarks confirm 42% lower latency after patching the tenant prefix; running full integration suite.";
        let r2 = post(format!("/api/tasks/{tid}/progress"), json!({"live_answer": diag2, "progress": "Running integration tests"}));
        assert_eq!(r2.status, 200);
        let row2 = hive.db.get("select status, outcome, progress from tasks where id=?", args!(tid)).unwrap();
        assert_eq!((s(&row2["status"]).as_str(), s(&row2["outcome"]).as_str(), s(&row2["progress"]).as_str()), ("working", diag2, "Running integration tests"));
        let revs = hive.db.all("select outcome, status from task_outcome_revisions where task_id=? order by id asc", args!(tid));
        assert_eq!(revs.len(), 1);
        assert_eq!((s(&revs[0]["outcome"]).as_str(), s(&revs[0]["status"]).as_str()), (diag1, "working"));

        // 4. Settled (`done`) task ignores `/progress` live outcome writes (cannot clobber closed deliverables).
        hive.db.run("update tasks set status='done', outcome='Shipped tenant-keyed cache fix.', completed_at=?, updated=? where id=?", args!(ts + 50, ts + 50, tid));
        assert_eq!(post(format!("/api/tasks/{tid}/progress"), json!({"outcome": "Late overwrite"})).status, 200);
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"]).as_str(), s(&hive.db.get("select outcome from tasks where id=?", args!(tid)).unwrap()["outcome"]).as_str()), ("done", "Shipped tenant-keyed cache fix."));

        // 5. Native worker `report_progress(task, outcome)` and `end_tasks(status="working", outcome)` both publish live outcomes while staying `working`.
        let w_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Lead','working',?,?)", args!(ts, ts));
        let root = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,updated) values('hive','Root','Diagnose and fix cache bug','working',?,'direct',?,?,?)", args!(w_aid, ts, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(root, w_aid));
        let w_tid = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,updated) values('hive','Verify staging','Verify staging migration','working',?,'checklist',?,?,?)", args!(w_aid, ts, ts, ts));
        let diag3 = "Migration script verified on staging snapshot with zero lock contention.";
        let rp = hive.tool_inner("report_progress", &json!({"phase": "verifying", "summary": "Staging verified", "task": w_tid, "outcome": diag3}), w_aid, root).unwrap();
        assert!(s(&rp).contains("Published live outcome") && s(&hive.db.get("select status from tasks where id=?", args!(w_tid)).unwrap()["status"]) == "working");
        assert_eq!(s(&hive.db.get("select outcome from tasks where id=?", args!(w_tid)).unwrap()["outcome"]), diag3);
        let diag4 = "All 18 regression tests green; waiting for final CI artifact checksum before closing.";
        let ew = hive.tool_inner("end_tasks", &json!({"task": w_tid, "status": "working", "outcome": diag4}), w_aid, root).unwrap();
        assert!(s(&ew).contains("\"status\":\"working\"") && s(&ew).contains("\"outcome_updated\":true"));
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(w_tid)).unwrap()["status"]).as_str(), s(&hive.db.get("select outcome from tasks where id=?", args!(w_tid)).unwrap()["outcome"]).as_str()), ("working", diag4));
        assert!(hive.tool_inner("end_tasks", &json!({"task": w_tid, "status": "working", "outcome": "  "}), w_aid, root).is_err());
    }
}
