//! Floating Agent Catch-Up view (since-last-checked progress review), cloud-synced UI input drafts,
//! normalized contrastive rule/memory influence capture, and task workspace decision/summary wrappers.
use crate::{args, db::{now, Db}, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

const MAX_OUTCOME_CACHE: usize = 256;
type OutcomeCacheKey = (usize, PathBuf, i64, String, i64, i64, i64, usize, i64, i64, usize, i64);
static OUTCOME_CACHE: OnceLock<Mutex<HashMap<i64, (OutcomeCacheKey, Value)>>> = OnceLock::new();

const MAX_DRAFTS: usize = 64;
const MAX_DRAFT_CHARS: usize = 12_000;
const MAX_INLINE_DIFF_BYTES: usize = 16 * 1024;
const MAX_LIVE_DIFF_BYTES: usize = 120 * 1024;
const IDLE_RESTART_GAP_MS: i64 = 15 * 60_000;

/// Refreshes `started_at` when activating an idle/backlog task (`open`/`queued`/`idle`/`waiting_on`) that has zero substantive logs (<60s active) or >=15m idle gap.
pub(crate) fn should_refresh_started_at(hive: &Hive, tid: i64, status: &str, prev_started: i64, prev_active_ms: i64, ts: i64) -> bool {
    if prev_started <= 0 { return true; }
    if !matches!(status, "open" | "queued" | "idle" | "waiting_on") { return false; }
    let last_work = hive.db.get("select max(at) as last_at from log where task_id=? and who in ('tool-item','tool','command','files','agent') and text not like '%\"tool\":\"start_tasks\"%' and text not like '%\"tool\":\"add_tasks\"%'", args!(tid)).and_then(|r| r["last_at"].as_i64()).unwrap_or(0);
    (last_work <= 0 && prev_active_ms < 60_000) || ts.saturating_sub(last_work.max(prev_started)) >= IDLE_RESTART_GAP_MS
}

fn cap_diff(mut diff: String, max_bytes: usize) -> String {
    if diff.len() <= max_bytes { return diff; }
    let mut end = max_bytes;
    while end > 0 && !diff.is_char_boundary(end) { end -= 1; }
    diff.truncate(end); diff.push_str("\n... (diff truncated)"); diff
}
pub(crate) fn count_unified_diff_lines(diff: &str) -> (usize, usize) {
    diff.lines().fold((0, 0), |(a, r), l| (a + usize::from(l.starts_with('+') && !l.starts_with("+++")), r + usize::from(l.starts_with('-') && !l.starts_with("---"))))
}
fn format_hunk(old_s: &str, new_s: &str, out: &mut String) -> (usize, usize) {
    if old_s.is_empty() && new_s.is_empty() { return (0, 0); }
    let (ol, nl): (Vec<&str>, Vec<&str>) = (old_s.lines().collect(), new_s.lines().collect());
    let mut pre = 0; while pre < ol.len() && pre < nl.len() && ol[pre] == nl[pre] { pre += 1; }
    let mut suf = 0; while pre + suf < ol.len() && pre + suf < nl.len() && ol[ol.len() - 1 - suf] == nl[nl.len() - 1 - suf] { suf += 1; }
    let (rem, add) = (ol.len().saturating_sub(pre + suf), nl.len().saturating_sub(pre + suf));
    if rem == 0 && add == 0 { return (0, 0); }
    let (cp, oe, ne, cs) = (pre.saturating_sub(3), ol.len() - suf, nl.len() - suf, suf.min(3));
    out.push_str(&format!("@@ -{},{} +{},{} @@\n", cp + 1, (oe - cp) + cs, cp + 1, (ne - cp) + cs));
    for l in &ol[cp..pre] { out.push(' '); out.push_str(l); out.push('\n'); }
    for l in &ol[pre..oe] { out.push('-'); out.push_str(l); out.push('\n'); }
    for l in &nl[pre..ne] { out.push('+'); out.push_str(l); out.push('\n'); }
    for l in &ol[oe..oe + cs] { out.push(' '); out.push_str(l); out.push('\n'); }
    (add, rem)
}
fn pick_str<'a>(v: &'a Value, ks: &[&str]) -> &'a str { ks.iter().filter_map(|k| v[*k].as_str()).find(|x| !x.is_empty()).unwrap_or("") }
pub(crate) fn compute_edit_diff_and_counts(path: &str, args: &Value, is_create: bool) -> (String, usize, usize) {
    let exp = pick_str(args, &["diff", "patch", "unified_diff"]);
    if !exp.trim().is_empty() {
        let (da, dr) = count_unified_diff_lines(exp);
        return (cap_diff(exp.into(), MAX_INLINE_DIFF_BYTES), args["added"].as_u64().map_or(da, |n| if n > 0 { n as usize } else { da }), args["removed"].as_u64().map_or(dr, |n| if n > 0 { n as usize } else { dr }));
    }
    let hp = { let p = path.trim().trim_start_matches("./"); if p.is_empty() { "file" } else { p } };
    let (mut hunks, mut ta, mut tr, old_ks, new_ks) = (String::new(), 0usize, 0usize, &["Target", "old_string", "TargetContent", "old_content"], &["Replacement", "new_string", "ReplacementContent", "Content", "content", "new_source"]);
    if let Some(arr) = args["Edits"].as_array().or_else(|| args["edits"].as_array()) {
        for e in arr { let (da, dr) = format_hunk(pick_str(e, old_ks), pick_str(e, new_ks), &mut hunks); ta += da; tr += dr; }
        return if hunks.is_empty() { (String::new(), 0, 0) } else { (cap_diff(format!("--- a/{hp}\n+++ b/{hp}\n{hunks}"), MAX_INLINE_DIFF_BYTES), ta, tr) };
    }
    let (old_s, new_s) = (pick_str(args, old_ks), pick_str(args, new_ks));
    let (da, dr) = format_hunk(old_s, new_s, &mut hunks);
    if hunks.is_empty() { return (String::new(), da, dr); }
    (cap_diff(format!("--- {}\n+++ b/{hp}\n{hunks}", if is_create && old_s.is_empty() { "/dev/null".into() } else { format!("a/{hp}") }), MAX_INLINE_DIFF_BYTES), da, dr)
}
fn run_git_text(dir: &Path, args: &[&str]) -> Option<String> {
    let mut c = Command::new("git"); c.args(args).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    hive_protocol::run_timed_cmd(c, 4).ok().filter(|(ok, _, _)| *ok).map(|(_, o, _)| o)
}
pub(crate) fn git_diff_for_file(base_dir: Option<&Path>, raw_path: &str, cache: Option<&mut HashMap<String, Option<(String, usize, usize)>>>) -> Option<(String, usize, usize)> {
    git_diff_for_file_at(base_dir, raw_path, None, cache)
}
pub(crate) fn git_diff_for_file_at(base_dir: Option<&Path>, raw_path: &str, commit: Option<&str>, cache: Option<&mut HashMap<String, Option<(String, usize, usize)>>>) -> Option<(String, usize, usize)> {
    let clean = raw_path.trim();
    if clean.is_empty() || clean.starts_with("/api/files/") || clean.contains('\0') { return None; }
    let sha_opt = commit.map(str::trim).filter(|c| (6..=40).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit()));
    let ckey = format!("{}::{}::{clean}", base_dir.map(|p| p.to_string_lossy()).unwrap_or_default(), sha_opt.unwrap_or(""));
    if let Some(hit) = cache.as_ref().and_then(|c| c.get(&ckey)) { return hit.clone(); }
    let res = (|| -> Option<(String, usize, usize)> {
        let p = Path::new(clean);
        let probe = if p.is_absolute() { let mut c = p; loop { if c.is_dir() { break Some(c.to_path_buf()); } c = c.parent()?; } } else { base_dir.filter(|d| d.is_dir()).map(Path::to_path_buf) }?;
        let root_raw = run_git_text(&probe, &["rev-parse", "--show-toplevel"])?;
        let root = std::fs::canonicalize(root_raw.trim()).unwrap_or_else(|_| PathBuf::from(root_raw.trim()));
        let rel = if p.is_absolute() {
            std::fs::canonicalize(p).unwrap_or_else(|_| p.parent().and_then(|d| std::fs::canonicalize(d).ok()).zip(p.file_name()).map_or_else(|| p.to_path_buf(), |(d, f)| d.join(f))).strip_prefix(&root).ok()?.to_string_lossy().replace('\\', "/")
        } else {
            let rc = clean.trim_start_matches("./").replace('\\', "/");
            if let Some(sub) = base_dir.and_then(|d| std::fs::canonicalize(d).ok()).and_then(|bd| (!root.join(&rc).exists() && bd.join(&rc).exists()).then(|| bd.strip_prefix(&root).ok().map(|s| s.to_string_lossy().replace('\\', "/"))).flatten()).filter(|s| !s.is_empty() && !rc.starts_with(&format!("{s}/"))) { format!("{sub}/{rc}") } else { rc }
        };
        if rel.is_empty() || rel.contains("..") { return None; }
        let mut diff = if let Some(sha) = sha_opt {
            run_git_text(&root, &["show", "--format=", "--unified=3", sha, "--", &rel]).unwrap_or_default()
        } else if run_git_text(&root, &["status", "--porcelain=v1", "--", &rel]).unwrap_or_default().lines().any(|l| l.starts_with("?? ")) {
            let bytes = std::fs::read(root.join(&rel)).ok()?;
            if bytes.contains(&0) { format!("Binary file {rel} (untracked)\n") } else {
                let text = String::from_utf8_lossy(&bytes); let ls: Vec<&str> = text.lines().collect();
                let mut o = format!("--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1,{} @@\n", ls.len());
                for l in ls { o.push('+'); o.push_str(l); o.push('\n'); } o
            }
        } else if let Some(d) = run_git_text(&root, &["diff", "HEAD", "--", &rel]).filter(|d| !d.trim().is_empty()) { d } else {
            let (mut c, u) = (run_git_text(&root, &["diff", "--cached", "--", &rel]).unwrap_or_default(), run_git_text(&root, &["diff", "--", &rel]).unwrap_or_default());
            if !u.trim().is_empty() { if !c.is_empty() && !c.ends_with('\n') { c.push('\n'); } c.push_str(&u); }
            if c.trim().is_empty() { if let Some(sha) = run_git_text(&root, &["log", "-n", "1", "--format=%H", "--", &rel]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) { c = run_git_text(&root, &["show", "--format=", &sha, "--", &rel]).unwrap_or_default(); } }
            c
        };
        if diff.trim().is_empty() { return None; }
        diff = cap_diff(diff, MAX_LIVE_DIFF_BYTES); let (a, r) = count_unified_diff_lines(&diff); Some((diff, a, r))
    })();
    if let Some(c) = cache { c.insert(ckey, res.clone()); } res
}
fn extract_edit_path(obj: &Value, raw_txt: &str) -> String {
    for c in [obj, &obj["arguments"], &obj["args"], &obj["parameters"]] { if let Some(p) = ["file_path", "path", "Path", "TargetFile", "notebook_path", "file"].iter().filter_map(|k| c[*k].as_str()).map(str::trim).find(|x| !x.is_empty()) { return p.into(); } }
    if let Some(p) = obj["changes"].as_array().and_then(|a| a.first()).and_then(|c| c["path"].as_str()).filter(|x| !x.trim().is_empty()) { return p.trim().into(); }
    let l0 = raw_txt.trim().lines().next().unwrap_or("").trim();
    if let Some(tok) = ["Edited ", "Updated ", "Created ", "Wrote ", "Modified ", "Deleted ", "Moved "].iter().find_map(|p| l0.strip_prefix(p)).and_then(|r| r.split(',').next().unwrap_or(r).trim().split_whitespace().next()).filter(|t| t.contains('/') || t.contains('.')) { return tok.into(); }
    if (l0.starts_with('/') || l0.starts_with("~/")) && !l0.contains(' ') { l0.into() } else { String::new() }
}
pub(crate) fn enrich_step_edit_fields(project_dir: Option<&Path>, step: &mut Value, git_cache: &mut HashMap<String, Option<(String, usize, usize)>>) {
    let (who, raw_txt) = (s(&step["who"]), s(&step["text"]));
    let pv: Option<Value> = raw_txt.trim_start().starts_with('{').then(|| serde_json::from_str(&raw_txt).ok()).flatten();
    let (tool, lbl) = ({ let t = s(&step["tool"]); if !t.is_empty() { t } else { pv.as_ref().map(|v| s(&v["tool"])).unwrap_or_default() } }, { let l = s(&step["label"]); if !l.is_empty() { l } else { pv.as_ref().map(|v| s(&v["label"])).unwrap_or_default() } });
    if !(matches!(who.as_str(), "files" | "edit") || matches!(tool.trim().to_ascii_lowercase().as_str(), "edit_file" | "write_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" | "edit" | "write" | "multiedit" | "notebookedit" | "apply_patch" | "file_change") || ["edited ", "wrote ", "created ", "updated ", "edit_file", "write_file", "replace_file_content", "multi_replace_file_content", "notebookedit"].iter().any(|p| lbl.trim().to_ascii_lowercase().starts_with(p))) { return; }
    let fp = { let p = extract_edit_path(step, &raw_txt); if !p.is_empty() { p } else { pv.as_ref().map(|v| extract_edit_path(v, &raw_txt)).unwrap_or_default() } };
    if !fp.is_empty() { step["file_path"] = json!(fp); }
    let (mut diff, mut added, mut removed, is_create) = (["diff", "patch", "unified_diff"].iter().map(|k| s(&step[*k])).find(|x| !x.trim().is_empty()).unwrap_or_default(), step["added"].as_u64().unwrap_or(0) as usize, step["removed"].as_u64().unwrap_or(0) as usize, tool.to_ascii_lowercase().starts_with("write") || s(&step["kind"]).eq_ignore_ascii_case("create"));
    for src in [Some(&*step), pv.as_ref(), step.get("arguments"), step.get("args"), step.get("parameters"), pv.as_ref().and_then(|v| v.get("arguments")), pv.as_ref().and_then(|v| v.get("args")), pv.as_ref().and_then(|v| v.get("parameters"))].into_iter().flatten() {
        let (d, a, r) = compute_edit_diff_and_counts(&fp, src, is_create);
        if !d.is_empty() { if diff.is_empty() { diff = d; } if added == 0 { added = a; } if removed == 0 { removed = r; } break; }
        if (a > 0 || r > 0) && added == 0 && removed == 0 { added = a; removed = r; }
    }
    if diff.trim().is_empty() { if let Some(arr) = step["changes"].as_array().or_else(|| pv.as_ref().and_then(|v| v["changes"].as_array())) {
        let (mut parts, mut ca, mut cr) = (Vec::new(), 0usize, 0usize);
        for ch in arr { let cp = s(&ch["path"]); let (d, a, r) = compute_edit_diff_and_counts(if cp.is_empty() { &fp } else { &cp }, ch, matches!(s(&ch["kind"]).as_str(), "add" | "create")); if !d.is_empty() { parts.push(d); } ca += ch["added"].as_u64().map_or(a, |n| n as usize); cr += ch["removed"].as_u64().map_or(r, |n| n as usize); }
        if !parts.is_empty() { diff = cap_diff(parts.join("\n"), MAX_INLINE_DIFF_BYTES); } if added == 0 { added = ca; } if removed == 0 { removed = cr; }
    } }
    if diff.trim().is_empty() && !fp.is_empty() { if let Some((gd, ga, gr)) = git_diff_for_file(project_dir, &fp, Some(git_cache)) { diff = cap_diff(gd, MAX_INLINE_DIFF_BYTES); if added == 0 && removed == 0 { added = ga; removed = gr; } } }
    if !diff.trim().is_empty() && added == 0 && removed == 0 { let (da, dr) = count_unified_diff_lines(&diff); added = da; removed = dr; }
    step["added"] = json!(added); step["removed"] = json!(removed); if !diff.trim().is_empty() { step["diff"] = json!(diff); }
}

/// Load all persisted unsent UI input drafts for the owner (`{ key: text }`).
pub fn get_drafts(db: &Db) -> Value {
    let Some(row) = db.get("select data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]) else { return json!({}); };
    let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    if data["drafts"].is_object() { data["drafts"].clone() } else if data.is_object() { data } else { json!({}) }
}

/// Load persisted unsent UI drafts together with per-key save and clear timestamps so clients never resurrect cleared drafts.
pub fn get_drafts_with_ts(db: &Db) -> Value {
    let Some(row) = db.get("select data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]) else {
        return json!({"drafts": {}, "ts": {}, "cleared": {}});
    };
    let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let drafts = if data["drafts"].is_object() { data["drafts"].clone() } else if data.is_object() { data.clone() } else { json!({}) };
    let ts = if data["ts"].is_object() { data["ts"].clone() } else { json!({}) };
    let cleared = if data["cleared"].is_object() { data["cleared"].clone() } else { json!({}) };
    json!({"drafts": drafts, "ts": ts, "cleared": cleared})
}

/// Upsert or clear a single unsent UI input draft silently in SQLite (no `hive.bump()` so typing never flickers clients).
pub fn set_draft(hive: &Hive, raw_key: &str, raw_text: &str) -> Result<Value, String> {
    set_draft_at(hive, raw_key, raw_text, None)
}

/// Timestamp-aware draft upsert/clear so stale debounced writes arriving after a send can never resurrect cleared text.
pub fn set_draft_at(hive: &Hive, raw_key: &str, raw_text: &str, client_ts: Option<i64>) -> Result<Value, String> {
    let key = raw_key.trim();
    if key.is_empty() || key.chars().count() > 96 || key.chars().any(char::is_control) { return Err("Invalid draft key.".into()); }
    let text: String = raw_text.chars().take(MAX_DRAFT_CHARS).collect();
    let existing = hive.db.get("select id, data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]);
    let mut data = existing.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).filter(|v| v.is_object()).unwrap_or_else(|| json!({"drafts": {}, "ts": {}, "cleared": {}}));
    if !data["drafts"].is_object() { data["drafts"] = json!({}); }
    if !data["ts"].is_object() { data["ts"] = json!({}); }
    if !data["cleared"].is_object() { data["cleared"] = json!({}); }
    let mut drafts = data["drafts"].as_object().cloned().unwrap_or_default();
    let mut ts = data["ts"].as_object().cloned().unwrap_or_default();
    let mut cleared = data["cleared"].as_object().cloned().unwrap_or_default();
    let ts_now = now();
    let eff_ts = client_ts.filter(|&v| v > 0).unwrap_or(ts_now);
    if text.trim().is_empty() {
        let prev_saved = ts.get(key).and_then(Value::as_i64).unwrap_or(0);
        if let Some(ct) = client_ts.filter(|&v| v > 0) {
            if prev_saved > ct {
                return Ok(json!({"ok": true, "key": key, "saved": drafts.contains_key(key), "ignored_stale": true}));
            }
        }
        let mark = ts_now.max(eff_ts);
        drafts.remove(key);
        ts.remove(key);
        cleared.insert(key.into(), json!(mark));
        while cleared.len() > MAX_DRAFTS * 2 {
            let Some(oldest) = cleared.keys().filter(|k| k.as_str() != key).min_by_key(|k| cleared.get(*k).and_then(Value::as_i64).unwrap_or(0)).cloned() else { break };
            cleared.remove(&oldest);
        }
    } else {
        let cleared_at = cleared.get(key).and_then(Value::as_i64).unwrap_or(0);
        let stale = if let Some(ct) = client_ts.filter(|&v| v > 0) {
            cleared_at > 0 && ct <= cleared_at
        } else {
            cleared_at > 0 && ts_now.saturating_sub(cleared_at) < 2_000
        };
        if stale {
            return Ok(json!({"ok": true, "key": key, "saved": false, "ignored_stale": true}));
        }
        drafts.insert(key.into(), json!(text));
        ts.insert(key.into(), json!(ts_now.max(eff_ts)));
        while drafts.len() > MAX_DRAFTS {
            let Some(oldest) = drafts.keys().filter(|k| k.as_str() != key).min_by_key(|k| ts.get(*k).and_then(Value::as_i64).unwrap_or(0)).cloned() else { break };
            drafts.remove(&oldest); ts.remove(&oldest);
        }
    }
    data["drafts"] = Value::Object(drafts);
    data["ts"] = Value::Object(ts);
    data["cleared"] = Value::Object(cleared);
    let json_s = data.to_string();
    if let Some(eid) = existing.and_then(|r| r["id"].as_i64()) {
        hive.db.run("update objects set data_json=?, updated=? where id=?", args!(json_s, ts_now, eid));
    } else {
        hive.db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values('ui_drafts','owner','open','Unsent Input Drafts',?,?,?)", args!(json_s, ts_now, ts_now));
    }
    Ok(json!({"ok": true, "key": key, "saved": !text.trim().is_empty()}))
}

/// Immediately clear a server draft (used when a message/session/request is accepted so sent text can never come back).
pub fn clear_draft(hive: &Hive, key: &str) {
    let _ = set_draft_at(hive, key, "", None);
}

/// Normalize and persist contrastive behavioral-delta influences (`Would have -> Changed to`)
/// under a unified schema (`items` + `influences`) readable by Chat, Rules Usage Inspector, KB, and Catch-Up.
pub fn record_influences(hive: &Hive, agent: i64, tid: i64, trigger: &str, raw_infs: &[Value]) -> Value {
    let (mut normalized, mut rule_ids, mut memory_ids) = (Vec::new(), Vec::new(), Vec::new());
    for item in raw_infs {
        let Some(id) = item["id"].as_i64().filter(|&n| n > 0) else { continue };
        let is_mem = item["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("memory"));
        let (def, chg) = (item["default_action"].as_str().unwrap_or("").trim(), item["changed_to"].as_str().unwrap_or("").trim());
        if def.is_empty() && chg.is_empty() { continue; }
        let mut title = item["title"].as_str().unwrap_or("").trim().to_string();
        if title.is_empty() {
            title = if is_mem {
                hive.db.get("select key, title from memory where id=?", args!(id)).map(|r| { let k = s(&r["key"]); if k.is_empty() { s(&r["title"]) } else { k } }).unwrap_or_default()
            } else {
                hive.db.get("select text from rules where id=?", args!(id)).map(|r| short(&s(&r["text"]), 96)).unwrap_or_default()
            };
        }
        if is_mem { if !memory_ids.contains(&id) { memory_ids.push(id); } } else if !rule_ids.contains(&id) { rule_ids.push(id); }
        normalized.push(json!({"kind": if is_mem { "memory" } else { "rule" }, "id": id, "title": title, "default_action": short(def, 240), "changed_to": short(chg, 240)}));
    }
    if normalized.is_empty() { return json!({"recorded": 0, "rule_ids": [], "memory_ids": []}); }
    if !rule_ids.is_empty() { ops::record_rule_acks(hive, &rule_ids, true); }
    if !memory_ids.is_empty() { crate::memory::record_acks(&hive.db, &memory_ids, true); }
    let payload = json!({"kind":"ack","trigger":if trigger.trim().is_empty() { "end_task" } else { trigger.trim() },"rule_ids":rule_ids,"memory_ids":memory_ids,"items":normalized,"influences":normalized});
    hive.log(agent, tid, 0, "influence", &payload.to_string());
    json!({"recorded": normalized.len(), "rule_ids": rule_ids, "memory_ids": memory_ids})
}

/// Recent saved contrastive acknowledgments keyed by memory ID (deduplicated) for Knowledge Base detail views.
pub fn memory_influences_map(hive: &Hive) -> HashMap<i64, Vec<Value>> {
    let mut out: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut seen: HashMap<(i64, String, String), usize> = HashMap::new();
    for r in hive.db.all("select l.at, l.task_id, l.text, coalesce(t.title,'') as title from log l left join tasks t on t.id=l.task_id where l.who='influence' order by l.id desc limit 240", &[]) {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let Some(items) = v["influences"].as_array().or_else(|| v["items"].as_array()) else { continue };
        let (at, tid, stitle) = (r["at"].as_i64().unwrap_or(0), r["task_id"].as_i64().unwrap_or(0), s(&r["title"]));
        for it in items {
            if !it["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("memory")) { continue; }
            let mid = it["id"].as_i64().unwrap_or(0);
            let (def, chg) = (s(&it["default_action"]), s(&it["changed_to"]));
            if mid <= 0 || (def.is_empty() && chg.is_empty()) { continue; }
            let k = (mid, def.to_ascii_lowercase(), chg.to_ascii_lowercase());
            let bucket = out.entry(mid).or_default();
            if let Some(&idx) = seen.get(&k) {
                let c = bucket[idx]["count"].as_i64().unwrap_or(1) + 1;
                bucket[idx]["count"] = json!(c);
            } else if bucket.len() < 5 {
                seen.insert(k, bucket.len());
                bucket.push(json!({"at": at, "task_id": tid, "session_title": stitle, "default_action": def, "changed_to": chg, "count": 1}));
            }
        }
    }
    out
}

pub fn render_decision_view(tid: i64, title: &str, why: &str, need: &str, clarify: &Value, has_custom: bool) -> String {
    let opts = clarify["options"].as_array().cloned().unwrap_or_default();
    let cq = s(&clarify["question"]);
    let prompt = if !cq.trim().is_empty() { cq.trim() } else if !need.trim().is_empty() { need.trim() } else { why.trim() };
    let has_opts = !opts.is_empty();
    let badge = if has_opts { "Choose an option" } else { "Needs your reply" };
    let ph = if has_opts { "Optional details or custom answer…" } else { "Type your reply…" };
    let init = serde_json::to_string(&json!({"tid":tid,"title":title,"prompt":prompt,"options":opts,"has_custom":has_custom})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<section id="hive-decision" style="margin:0 0 14px;padding:16px 18px;border-radius:14px;background:var(--surface,#191714);border:1px solid rgb(235 184 82 / .38)"><div style="display:flex;align-items:center;gap:8px;margin-bottom:8px"><span class="hive-tag" style="background:var(--honey-surface);color:var(--honey)">{badge}</span><strong style="font-size:14.5px;flex:1" id="hd-q"></strong>{toggle}</div><div id="hd-viz" style="margin:0 0 12px"></div><div id="hd-opts" style="display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:10px"></div><div style="display:flex;gap:8px;margin-top:12px;align-items:center;flex-wrap:wrap"><input id="hd-note" data-draft="decision:{tid}" type="text" placeholder="{ph}" style="flex:1;min-width:200px"><button type="button" class="primary" id="hd-go">Choose &amp; continue</button></div><div id="hd-msg" style="margin-top:8px;font-size:12.5px;color:var(--good);display:none"></div></section>
<script>(()=>{{const D={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),qEl=document.getElementById('hd-q'),vEl=document.getElementById('hd-viz'),oEl=document.getElementById('hd-opts'),nEl=document.getElementById('hd-note'),gEl=document.getElementById('hd-go'),mEl=document.getElementById('hd-msg');
let sel=Math.max(0,D.options.findIndex(o=>o.recommended));qEl.textContent=D.prompt||D.title||'Needs your reply';
if(nEl&&window.hive?.draft){{const sv=window.hive.draft('decision:'+D.tid);if(sv)nEl.value=sv;}}
if(!D.has_custom&&D.options.length>=2&&window.hive?.viz?.graph){{const nodes=[{{id:'ask',label:'Your decision',sub:`${{D.options.length}} paths`,status:'warn'}},...D.options.map((o,i)=>({{id:'o'+i,label:o.label,sub:o.recommended?'Recommended':(o.detail||'Option '+(i+1)),status:o.recommended?'ok':'open'}}))];window.hive.viz.graph(vEl,{{nodes,edges:D.options.map((_,i)=>['ask','o'+i,'']),selected:'o'+sel,onSelect:n=>{{const m=/^o(\d+)$/.exec(n.id);if(m){{sel=+m[1];paint();}}}}}});}}else{{vEl.style.display='none';}}
function paint(){{if(!D.options.length){{oEl.style.display='none';if(D.has_custom){{nEl.parentElement.style.display='none';}}else{{gEl.textContent='Send reply';}}return;}}oEl.innerHTML=D.options.map((o,i)=>`<button type="button" class="hive-cell" data-i="${{i}}" aria-selected="${{i===sel?'true':'false'}}" style="display:flex;flex-direction:column;gap:5px;padding:12px 13px;align-items:flex-start;white-space:normal;min-height:auto"><div style="display:flex;align-items:center;gap:6px;width:100%"><strong style="font-size:13.5px;color:var(--fg);text-align:left;flex:1">${{E(o.label)}}</strong>${{o.recommended?'<span class="hive-tag" style="background:var(--honey-surface);color:var(--honey)">Recommended</span>':''}}</div>${{o.detail?`<span style="font-size:12.5px;color:var(--muted);text-align:left;line-height:1.45">${{E(o.detail)}}</span>`:''}}</button>`).join('');}}
oEl.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;sel=+b.dataset.i;paint();}};
gEl.onclick=async()=>{{const o=D.options[sel],note=nEl.value.trim(),choice=o?o.label:note;if(!choice){{nEl.focus();return;}}const r=await window.hive?.action?.({{kind:'clarify',option_index:o?sel:null,choice,detail:o?.detail||'',note}});if(r?.cancelled)return;window.hive?.clearDraft?.('decision:'+D.tid);gEl.disabled=true;mEl.style.display='block';mEl.textContent='Reply sent — resuming agent…';}};
const tg=document.getElementById('hd-tg');if(tg)tg.onclick=()=>{{const body=[vEl,oEl,nEl.parentElement];const hide=tg.dataset.c!=='1';tg.dataset.c=hide?'1':'0';tg.textContent=hide?'Show':'Hide';body.forEach(x=>x&&(x.style.display=hide?'none':''));if(!hide&&(D.has_custom||D.options.length<2))vEl.style.display='none';}};paint();}})();</script>"#,
        toggle = if has_custom { r#"<button type="button" id="hd-tg" style="min-height:26px;padding:0 10px;font-size:12px">Hide</button>"# } else { "" }
    )
}

pub fn custom_task_view(hive: &Hive, r: &Value) -> String {
    let aid = r["agent_id"].as_i64().unwrap_or(0);
    let mut custom = s(&r["view_html"]);
    if aid > 0 {
        let cur_upd = r["updated"].as_i64().unwrap_or(0);
        if let Some(fresher) = hive.db.get("select id, view_html, updated from tasks where agent_id=? and length(trim(coalesce(view_html,'')))>0 and status!='dropped' order by updated desc, id desc limit 1", args!(aid)) {
            if custom.trim().is_empty() || fresher["updated"].as_i64().unwrap_or(0) > cur_upd { custom = s(&fresher["view_html"]); }
        }
    }
    custom
}

// Custom interactive pages may already handle the choice themselves.
pub fn needs_decision(custom: &str, view_state: &str, clarify: &Value) -> bool {
    let vst = serde_json::from_str::<Value>(view_state).unwrap_or(Value::Null);
    let handled = vst["has_clarify"] == true || custom.contains("\"clarify\"") || custom.contains("'clarify'");
    let has_controls = clarify["options"].as_array().is_some_and(|a| !a.is_empty()) || clarify["fields"].as_array().is_some_and(|a| !a.is_empty());
    !handled && (!custom.contains("hive.action(") || has_controls)
}

pub fn task_view_with_summary(hive: &Hive, r: &Value) -> String {
    let custom = custom_task_view(hive, r);
    if r["status"] == "needs" && !ops::is_needs_error_row(r) {
        let tid = r["id"].as_i64().unwrap_or(0);
        let aid = r["agent_id"].as_i64().unwrap_or(0);
        if ops::has_pending_approval(hive, aid, tid) || !custom.trim().is_empty() {
            return custom;
        }
        let clarify = ops::open_clarify_for(hive, tid);
        if !needs_decision(&custom, &s(&r["view_state"]), &clarify) { return custom; }
        return render_decision_view(tid, &s(&r["title"]), &s(&r["why"]), &s(&r["need"]), &clarify, false);
    }
    custom
}

pub(crate) fn backing_target_has_unmet_deps(hive: &Hive, sub_tid: i64) -> bool {
    hive.raw_assigned_target_tasks(sub_tid).into_iter().any(|ttid| {
        hive.db.get("select status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(ttid))
            .is_some_and(|tr| s(&tr["status"]) == "waiting_on" && !hive.unresolved_deps(&hive.task_deps(&tr).into_iter().filter(|&d| d != sub_tid).collect::<Vec<_>>()).is_empty())
    })
}

fn clean_self_target_deps(hive: &Hive, sub_tid: i64, row: &Value) -> Vec<i64> {
    let (deps, targets) = (hive.task_deps(row), hive.raw_assigned_target_tasks(sub_tid));
    if deps.is_empty() || (!deps.contains(&sub_tid) && !deps.iter().any(|d| targets.contains(d))) { return deps; }
    let kept: Vec<i64> = deps.into_iter().filter(|d| *d != sub_tid && !targets.contains(d)).collect();
    let (dep, dj) = (kept.first().copied().unwrap_or(0), if kept.is_empty() { String::new() } else { json!(kept).to_string() });
    hive.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(dep, dj, sub_tid));
    kept
}

fn resolve_sub_parent_tid(hive: &Hive, sub_tid: i64, sub_aid: i64, raw_pid: i64) -> i64 {
    if raw_pid > 0 && raw_pid != sub_tid { return raw_pid; }
    if let Some(pid) = hive.owning_lead_task_for(sub_tid, sub_aid).filter(|&p| p > 0 && p != sub_tid) { return pid; }
    hive.raw_assigned_target_tasks(sub_tid).into_iter().find_map(|ttid| {
        let taid = hive.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(ttid)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
        (taid > 0).then(|| hive.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(taid)).and_then(|a| a["tid"].as_i64()).filter(|&p| p > 0 && p != sub_tid)).flatten().or_else(|| (ttid != sub_tid).then_some(ttid))
    }).unwrap_or(0)
}

pub(crate) fn heal_demoted_waiting_subagents(hive: &Arc<Hive>, live: &HashSet<i64>, ts: i64, healed_ids: &mut Vec<i64>) {
    let mut drain_parents = Vec::new();
    for t in hive.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.outcome,'') as outcome, coalesce(t.depends_on,0) as depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_tid from tasks t left join requests r on r.id=t.request_id where t.status='waiting_on' and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and (lower(coalesce(t.progress,'')) like 'deliverable saved%' or (coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!=''))", &[]) {
        let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
        if tid <= 0 || live.contains(&aid) || !hive.is_subagent_task(aid, tid) { continue; }
        let done_deps: Vec<i64> = hive.task_deps(&t).into_iter().filter(|&d| hive.db.get("select status from tasks where id=?", args!(d)).is_some_and(|r| s(&r["status"]) == "done")).collect();
        let (dep, dj, out) = (done_deps.first().copied().unwrap_or(0), if done_deps.is_empty() { String::new() } else { json!(done_deps).to_string() }, s(&t["outcome"]));
        let prog = if !out.trim().is_empty() { format!("[done] {}", short(out.trim(), 240)) } else { "[done]".into() };
        hive.db.run("update tasks set status='done', depends_on=?, depends_on_json=?, needs_kind='', why=null, need=null, progress=?, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, updated=? where id=?", args!(dep, dj, prog, ts, ts, tid));
        hive.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{tid}")));
        if aid > 0 { hive.db.run("update agents set status='done', updated=? where id=? and status!='working'", args!(ts, aid)); }
        healed_ids.push(tid);
        let pid = resolve_sub_parent_tid(hive, tid, aid, t["parent_tid"].as_i64().unwrap_or(0));
        if pid > 0 && !drain_parents.contains(&pid) { drain_parents.push(pid); }
    }
    for pid in drain_parents { let _ = drain_ready_subagent_slots(hive, pid); }
}

pub(crate) fn drain_ready_subagent_slots(hive: &Arc<Hive>, parent_task_id: i64) -> usize {
    let (ts, paid) = (now(), if parent_task_id > 0 { hive.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(parent_task_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0) } else { 0 });
    let rows = hive.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, t.status, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(t.resume_at,0) as resume_at, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_tid, cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer) as backing_tid from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.status in ('waiting_on','queued') and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later') and ((?1>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1 or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1 or (?2>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where agent_id=?2) or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer) in (select id from tasks where agent_id=?2))))) or (?1<=0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)>0 or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)>0 or coalesce(a.role,'')='subagent' or coalesce(t.mode,'')='subagent'))) order by t.id asc", args!(parent_task_id, paid));
    let mut parents: Vec<i64> = if parent_task_id > 0 { vec![parent_task_id] } else { Vec::new() };
    let mut orphans = Vec::new();
    for r in rows {
        let (cid, aid, st) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), s(&r["status"]));
        if cid <= 0 || r["run_at"].as_i64().unwrap_or(0) > ts || r["resume_at"].as_i64().unwrap_or(0) > ts { continue; }
        let deps = clean_self_target_deps(hive, cid, &r);
        if !hive.unresolved_deps(&deps).is_empty() || backing_target_has_unmet_deps(hive, cid) { continue; }
        let pid = resolve_sub_parent_tid(hive, cid, aid, r["parent_tid"].as_i64().unwrap_or(0));
        if pid > 0 && hive.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(pid)).and_then(|p| p["aid"].as_i64()).is_some_and(|pa| pa > 0 && hive.is_retired_project_agent(pa, &s(&r["project"]), false)) { continue; }
        if st == "waiting_on" || aid == 0 {
            hive.db.run("update tasks set status='queued', agent_id=case when coalesce(agent_id,0)<=0 then null else agent_id end, progress=case when lower(coalesce(progress,'')) like 'waiting%' or lower(coalesce(progress,'')) like 'queued%' then '' else progress end, updated=? where id=? and status in ('waiting_on','queued')", args!(ts, cid));
        }
        if pid > 0 { if !parents.contains(&pid) { parents.push(pid); } } else { orphans.push((cid, aid, s(&r["project"]))); }
    }
    let mut promoted: usize = parents.into_iter().map(|pid| hive.promote_queued_subagents(pid)).sum();
    for (cid, aid, proj) in orphans {
        if hive.backpressure_deferred_for_project(&proj) { continue; }
        if aid > 0 { if hive.resume_task(cid).is_ok() { promoted += 1; } }
        else {
            hive.db.run("update tasks set status='open', agent_id=null, progress='', updated=? where id=? and status='queued'", args!(ts, cid));
            if hive.is_stub() { hive.start_agent(cid); } else { let me = hive.clone(); std::thread::spawn(move || me.start_agent(cid)); }
            promoted += 1;
        }
    }
    promoted
}

pub fn unblock_dependents(hive: &Arc<Hive>, completed_tid: i64) -> Vec<i64> {
    unblock_dependents_released(hive, completed_tid, None)
}

pub(crate) fn unblock_dependents_released(hive: &Arc<Hive>, completed_tid: i64, released_reason: Option<&str>) -> Vec<i64> {
    let done = hive.db.get("select t.title, coalesce(t.project,'') as project, coalesce(t.outcome,'') as outcome, coalesce(t.agent_id,0) as agent_id, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_tid from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(completed_tid));
    let (done_title, done_proj, outcome, done_aid, done_pid) = done.map(|r| (s(&r["title"]), s(&r["project"]), s(&r["outcome"]), r["agent_id"].as_i64().unwrap_or(0), r["parent_tid"].as_i64().unwrap_or(0))).unwrap_or_default();
    let (ts, mut unblocked, mut drain_parents) = (now(), Vec::new(), Vec::new());
    let mut push_parent = |pid: i64| { if pid > 0 && !drain_parents.contains(&pid) { drain_parents.push(pid); } };
    if done_pid > 0 && done_pid != completed_tid { push_parent(done_pid); }
    let auto_waiters: Option<HashSet<i64>> = released_reason.map(|_| {
        hive.db.all("select data_json from objects where kind='hive_config' and scope like 'task_footprint:%' and instr(coalesce(data_json,''), '\"auto_deps\"')>0", &[])
            .into_iter().filter_map(|o| serde_json::from_str::<Value>(&s(&o["data_json"])).ok())
            .filter(|d| d["auto_deps"].as_array().is_some_and(|a| a.iter().any(|x| x.as_i64() == Some(completed_tid))))
            .filter_map(|d| d["task_id"].as_i64().filter(|&id| id > 0 && id != completed_tid)).collect()
    });
    let drop_set = HashSet::from([completed_tid]);
    for row in hive.db.all("select t.id, t.agent_id, t.title, coalesce(t.project,'') as project, t.status, coalesce(t.mode,'worker') as mode, coalesce(t.assignee,'agent') as assignee, coalesce(t.progress,'') as progress, coalesce(t.resume_at,0) as resume_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id from tasks t left join requests r on r.id=t.request_id where t.status in ('waiting_on','open','queued','idle','working') and (coalesce(t.depends_on,0)>0 or coalesce(t.depends_on_json,'')!='')", &[]) {
        let (dep_tid, mode) = (row["id"].as_i64().unwrap_or(0), s(&row["mode"]));
        if let Some(ref allow) = auto_waiters { if !allow.contains(&dep_tid) || !matches!(s(&row["status"]).as_str(), "waiting_on" | "open" | "queued") { continue; } }
        let deps = if mode == "checklist" { hive.task_deps(&row) } else { clean_self_target_deps(hive, dep_tid, &row) };
        if dep_tid <= 0 || dep_tid == completed_tid || !deps.contains(&completed_tid) { continue; }
        let (st, aid, dep_proj) = (s(&row["status"]), row["agent_id"].as_i64().unwrap_or(0), s(&row["project"]));
        if released_reason.is_some() {
            let next_deps: Vec<i64> = deps.into_iter().filter(|&d| d != completed_tid).collect();
            let (dp, dj, rem) = (next_deps.first().copied().unwrap_or(0), if next_deps.is_empty() { String::new() } else { json!(next_deps).to_string() }, hive.unresolved_deps(&next_deps));
            hive.update_footprint_auto_deps(dep_tid, &Default::default(), &drop_set, ts);
            if !rem.is_empty() {
                let lbl = hive.dep_wait_label(&rem, &dep_proj).unwrap_or_else(|| "Waiting on prerequisite task(s)".into());
                hive.db.run("update tasks set depends_on=?, depends_on_json=?, progress=case when status='waiting_on' then ? else progress end, updated=? where id=?", args!(dp, dj, lbl, ts, dep_tid));
                continue;
            }
            hive.db.run("update tasks set depends_on=?, depends_on_json=?, updated=? where id=?", args!(dp, dj, ts, dep_tid));
        } else if !hive.unresolved_deps(&deps).is_empty() { continue; }
        let done_lbl = if !done_proj.trim().is_empty() && !done_proj.trim().eq_ignore_ascii_case(dep_proj.trim()) {
            format!("[{}] {}", short(done_proj.trim(), 24), short(&done_title, 90))
        } else {
            short(&done_title, 90)
        };
        if s(&row["assignee"]) == "owner" {
            if matches!(st.as_str(), "waiting_on" | "queued") {
                hive.db.run("update tasks set status='open', progress=?, updated=? where id=?", args!(format!("[ready] #{completed_tid} done"), ts, dep_tid));
                hive.log(0, dep_tid, 0, "hive", &format!("Prerequisite #{completed_tid} ({done_lbl}) completed — ready for owner."));
                unblocked.push(dep_tid);
                hive.bump();
            }
            continue;
        }
        let note = if let Some(rsn) = released_reason {
            format!("Shared resource released because #{completed_tid} ({done_lbl}) was {rsn}. Dependent task #{dep_tid} ({}) is now UNBLOCKED — start or delegate it now.", short(&s(&row["title"]), 90))
        } else {
            format!("Dependency #{completed_tid} ({done_lbl}) completed! Outcome: {}. Dependent task #{dep_tid} ({}) is now UNBLOCKED — start or delegate it now.", short(&outcome, 300), short(&s(&row["title"]), 90))
        };
        let is_external = aid > 0 && hive.db.get("select role, kind from agents where id=?", args!(aid)).is_some_and(|a| s(&a["role"]) == "external" || s(&a["kind"]) == "claude");
        if mode == "checklist" && matches!(st.as_str(), "open" | "waiting_on" | "queued") {
            let dep_has_sub = hive.has_active_or_pending_subagent_for_target(dep_tid);
            let done_is_child_with_siblings = aid > 0 && hive.is_child_subagent_of_agent_with_active_siblings(completed_tid, aid);
            let wake_other = aid > 0 && (aid != done_aid || released_reason.is_some()) && !dep_has_sub && !done_is_child_with_siblings;
            let working_now = if aid > 0 { hive.db.get("select count(*) as n from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='working'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0) } else { 0 };
            let cap = if aid > 0 { hive.checklist_working_cap(aid) as i64 } else { 0 };
            let next_st = if wake_other && working_now < cap { "working" } else { "open" };
            hive.db.run(
                "update tasks set status=?, progress=case when ?='open' then ? else '' end, started_at=case when ?='working' and coalesce(started_at,0)=0 then ? else started_at end, phase_changed_at=case when ?='working' and status!='working' then ? else phase_changed_at end, updated=? where id=?",
                args!(next_st, next_st, format!("[ready] #{completed_tid} {}", released_reason.unwrap_or("done")), next_st, ts, next_st, ts, ts, dep_tid),
            );
            if wake_other { let _ = hive.message_task(dep_tid, 0, &note, "hive-dependency"); }
            if dep_has_sub {
                let ck_root = if aid > 0 { hive.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(aid)).and_then(|a| a["tid"].as_i64()).filter(|&p| p > 0).unwrap_or(dep_tid) } else { dep_tid };
                push_parent(ck_root);
            }
            unblocked.push(dep_tid);
            hive.bump();
        } else if is_external {
            hive.db.run("update tasks set status='working', progress=?, started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=?", args!(format!("[unblocked] #{completed_tid} {}", released_reason.unwrap_or("done")), ts, ts, dep_tid));
            let _ = hive.message_task(dep_tid, 0, &note, "hive-dependency");
            unblocked.push(dep_tid);
        } else {
            let (run_at, resume_at, parent_tid) = (row["run_at"].as_i64().unwrap_or(0), row["resume_at"].as_i64().unwrap_or(0), row["parent_task_id"].as_i64().unwrap_or(0));
            let eff_pid = if parent_tid > 0 || hive.is_subagent_task(aid, dep_tid) { resolve_sub_parent_tid(hive, dep_tid, aid, parent_tid) } else { 0 };
            let due_now = (run_at <= 0 || run_at <= ts) && resume_at <= ts;
            if eff_pid > 0 && due_now && matches!(st.as_str(), "waiting_on" | "open" | "queued") && !matches!(s(&row["progress"]).trim(), "Paused by owner." | "Parked for later") && !backing_target_has_unmet_deps(hive, dep_tid) {
                hive.db.run("update tasks set status='queued', agent_id=case when coalesce(agent_id,0)<=0 then null else agent_id end, progress='', updated=? where id=? and status in ('waiting_on','open','queued')", args!(ts, dep_tid));
                hive.log(aid, dep_tid, 0, "hive", &note);
                unblocked.push(dep_tid);
                push_parent(eff_pid);
                hive.bump();
                continue;
            }
            let wake_native = aid > 0 && run_at <= ts && st == "waiting_on"
                && (aid != done_aid || hive.db.get("select task_id from agents where id=?", args!(aid)).is_some_and(|a| a["task_id"].as_i64() == Some(dep_tid)));
            if wake_native { let _ = hive.message_task(dep_tid, 0, &note, "hive-dependency"); unblocked.push(dep_tid); continue; }
            if !matches!(st.as_str(), "waiting_on" | "open" | "queued") { continue; }
            if aid == 0 && matches!(mode.as_str(), "direct" | "subagent") && due_now {
                hive.db.run("update tasks set status='queued', agent_id=null, progress='', updated=? where id=? and status in ('waiting_on','open','queued')", args!(ts, dep_tid));
                hive.log(0, dep_tid, 0, "hive", &note);
                unblocked.push(dep_tid);
                hive.bump();
                if mode == "direct" { if hive.is_stub() { hive.start_agent(dep_tid); } else { let me = hive.clone(); std::thread::spawn(move || me.start_agent(dep_tid)); } }
                continue;
            }
            let next_st = if aid > 0 || run_at > ts { "queued" } else { "open" };
            hive.db.run("update tasks set status=?, progress=?, updated=? where id=? and status in ('waiting_on','open','queued')", args!(next_st, format!("[unblocked] #{completed_tid} done"), ts, dep_tid));
            hive.log(aid, dep_tid, 0, "hive", &note);
            unblocked.push(dep_tid);
            hive.bump();
        }
    }
    if done_aid > 0 {
        if let Some(rt) = hive.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(done_aid)).and_then(|a| a["tid"].as_i64()).filter(|&p| p > 0) { push_parent(rt); }
    }
    for pid in drain_parents { let _ = drain_ready_subagent_slots(hive, pid); }
    unblocked
}

pub fn start_tasks_batch(hive: &Hive, a: &Value) -> Result<Value, String> {
    let top_est = a["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080);
    let mut targets: Vec<(i64, i64)> = Vec::new();
    if let Some(arr) = a["tasks"].as_array() {
        for item in arr {
            let (tid, est) = if let Some(n) = item.as_i64() { (n, top_est) } else { (item["task"].as_i64().or_else(|| item["id"].as_i64()).unwrap_or(0), item["estimated_mins"].as_i64().unwrap_or(top_est).clamp(0, 10_080)) };
            if tid > 0 { targets.push((tid, est)); }
        }
    } else if let Some(tid) = a["task"].as_i64().filter(|&n| n > 0) {
        targets.push((tid, top_est));
    }
    if targets.is_empty() { return Err("Give `task` id or non-empty `tasks` array for start_tasks.".into()); }
    let (ts, mut started, mut blocked_by_deps, mut deferred_to_open) = (now(), Vec::with_capacity(targets.len()), Vec::new(), Vec::new());
    let mut kept_ids: HashSet<i64> = HashSet::new();
    let mut started_per_agent: HashMap<i64, usize> = HashMap::new();
    let mut touched_checklist_agents: Vec<i64> = Vec::new();
    let mut max_cap_hint: Option<(usize, i64, bool)> = None;
    for (tid, est) in targets {
        let Some(row) = hive.db.get("select id, title, status, coalesce(mode,'worker') as mode, coalesce(assignee,'agent') as assignee, coalesce(agent_id,0) as agent_id, coalesce(started_at,0) as started_at, coalesce(active_ms,0) as active_ms, coalesce(estimated_mins,0) as estimated_mins, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)) else {
            return Err(format!("No such task #{tid}."));
        };
        let (aid, title, cur_st, mode, assignee) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["title"]), s(&row["status"]), s(&row["mode"]), s(&row["assignee"]));
        let (prev_started, prev_active_ms) = (row["started_at"].as_i64().unwrap_or(0), row["active_ms"].as_i64().unwrap_or(0));
        if assignee != "owner" {
            let unmet = hive.unresolved_deps(&hive.task_deps(&row));
            if !unmet.is_empty() {
                hive.db.run("update tasks set status=case when status in ('open','idle','working') then 'waiting_on' else status end, updated=? where id=? and status not in ('done','dropped')", args!(ts, tid));
                blocked_by_deps.push(json!({"id": tid, "title": title, "status": "waiting_on", "waiting_on": unmet}));
                continue;
            }
        }
        if mode == "checklist" && aid > 0 && assignee != "owner" {
            let active_subs = hive.active_subagents_for_agent(aid);
            let cap = hive.checklist_working_cap(aid);
            let used = started_per_agent.get(&aid).copied().unwrap_or(0);
            let tid_has_sub = hive.has_active_checklist_subagent(tid, ts);
            let backed_other = if active_subs > 0 && !tid_has_sub {
                hive.agent_checklist_rows(aid, tid, false).into_iter().filter(|r| {
                    let oid = r["id"].as_i64().unwrap_or(0);
                    oid > 0 && !kept_ids.contains(&oid) && hive.has_active_checklist_subagent(oid, ts)
                }).count()
            } else { 0 };
            let occupied_by_subs = active_subs > 0 && !tid_has_sub && (backed_other + used >= cap || hive.is_pure_lead_agent(aid));
            if used >= cap || occupied_by_subs {
                hive.db.run("update tasks set status='open', updated=? where id=? and status='working'", args!(ts, tid));
                deferred_to_open.push(json!({"id": tid, "title": title, "status": "open"}));
                max_cap_hint = Some((cap, active_subs, occupied_by_subs));
                continue;
            }
            *started_per_agent.entry(aid).or_insert(0) += 1;
            kept_ids.insert(tid);
            if !touched_checklist_agents.contains(&aid) { touched_checklist_agents.push(aid); }
        } else {
            kept_ids.insert(tid);
        }
        let is_owner_or_bound = assignee == "owner" || aid > 0;
        let refresh_start = !matches!(cur_st.as_str(), "done" | "dropped") && (is_owner_or_bound || cur_st != "queued") && should_refresh_started_at(hive, tid, &cur_st, prev_started, prev_active_ms, ts);
        let ref_i = i64::from(refresh_start);
        let sql = if is_owner_or_bound {
            "update tasks set status=case when status in ('open','idle','waiting_on','needs','queued') then 'working' else status end, started_at=case when ?1=1 then ?2 else started_at end, active_ms=case when ?1=1 then 0 else active_ms end, human_wait_ms=case when ?1=1 then 0 else human_wait_ms end, phase_changed_at=case when status in ('open','idle','waiting_on','needs','queued') then ?2 else phase_changed_at end, estimated_mins=case when ?3>0 then ?3 else estimated_mins end, updated=case when status in ('done','dropped') then updated else ?2 end where id=?4"
        } else {
            "update tasks set status=case when status in ('open','idle','waiting_on','needs') then 'working' else status end, started_at=case when ?1=1 then ?2 else started_at end, active_ms=case when ?1=1 then 0 else active_ms end, human_wait_ms=case when ?1=1 then 0 else human_wait_ms end, phase_changed_at=case when status in ('open','idle','waiting_on','needs') then ?2 else phase_changed_at end, estimated_mins=case when ?3>0 then ?3 else estimated_mins end, updated=case when status in ('done','dropped') then updated else ?2 end where id=?4"
        };
        hive.db.run(sql, args!(ref_i, ts, est, tid));
        if mode == "checklist" && aid > 0 && !title.trim().is_empty() {
            hive.db.run("update tasks set progress=?, updated=? where agent_id=? and coalesce(mode,'worker')!='checklist' and status='working'", args!(format!("Working on {}", short(title.trim(), 180)), ts, aid));
            hive.db.run("update agents set task_id=?1, updated=?2 where id=?3 and exists (select 1 from tasks t where t.id=agents.task_id and coalesce(t.mode,'worker')='checklist' and t.status='done')", args!(tid, ts, aid));
        }
        if !is_owner_or_bound { let _ = hive.start_now(tid); }
        let eff_started = if refresh_start { ts } else { prev_started.max(0) };
        let eff_est = if est > 0 { est } else { row["estimated_mins"].as_i64().unwrap_or(0) };
        let elapsed_mins = (ts - eff_started).max(0) / 60_000;
        let eff_st = if matches!(cur_st.as_str(), "done" | "dropped") { cur_st } else { "working".into() };
        started.push(json!({"id": tid, "title": title, "status": eff_st, "started_at": eff_started, "estimated_mins": eff_est, "elapsed_mins": elapsed_mins}));
    }
    let mut demoted_to_open: Vec<i64> = touched_checklist_agents.into_iter().flat_map(|aid| hive.demote_excess_working_checklists(aid, &kept_ids, ts)).collect();
    if !demoted_to_open.is_empty() && !started.is_empty() {
        let demoted_set: HashSet<i64> = demoted_to_open.iter().copied().collect();
        let mut kept_started = Vec::with_capacity(started.len());
        let mut moved_ids: HashSet<i64> = HashSet::new();
        for item in started {
            let sid = item["id"].as_i64().unwrap_or(0);
            if sid > 0 && demoted_set.contains(&sid) {
                moved_ids.insert(sid);
                deferred_to_open.push(json!({"id": sid, "title": s(&item["title"]), "status": "open"}));
                if max_cap_hint.is_none() {
                    if let Some(aid) = hive.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(sid)).and_then(|r| r["aid"].as_i64()).filter(|&a| a > 0) {
                        let subs = hive.active_subagents_for_agent(aid);
                        max_cap_hint = Some((hive.checklist_working_cap(aid), subs, subs > 0));
                    }
                }
            } else {
                kept_started.push(item);
            }
        }
        started = kept_started;
        if !moved_ids.is_empty() { demoted_to_open.retain(|id| !moved_ids.contains(id)); }
    }
    hive.bump();
    if started.is_empty() && !deferred_to_open.is_empty() {
        let first_id = deferred_to_open.first().and_then(|x| x["id"].as_i64()).unwrap_or(0);
        let ids = deferred_to_open.iter().filter_map(|x| x["id"].as_i64()).map(|id| format!("#{id}")).collect::<Vec<_>>().join(", ");
        let err = match max_cap_hint {
            Some((0, _, _)) => format!("Cannot start {ids}: active concurrency cap is 0 (0 running subagents on this lead). Delegate via `spawn_subagent(..., target_tasks=[{first_id}])` so the task moves atomically to `working`, or chain prerequisites via `depends_on=[<task_id>]`."),
            Some((cap, subs, true)) if subs > 0 => format!("Cannot start {ids} directly on the Lead thread while active subagent(s) occupy all {cap} working slot(s) (strict 1:1 parity). Immediately call spawn_subagent(..., target_tasks=[{first_id}]) to run {ids} in parallel so it moves atomically to In progress."),
            Some((cap, subs, _)) if subs > 0 => format!("Cannot start {ids}: active concurrency cap reached ({cap} active slot(s) for {subs} running subagent(s) — strict 1:1 parity). Spawn another subagent with `target_tasks=[{first_id}]` or chain sequential follow-ups via `depends_on=[<current_task_id>]`."),
            _ => format!("Cannot start {ids}: active concurrency cap reached (1 solo worker slot, 0 running subagents). Finish or pause the current task first, delegate via `spawn_subagent(..., target_tasks=[{first_id}])`, or chain via `depends_on=[<current_task_id>]`."),
        };
        return Err(err);
    }
    let mut out = json!({"ok": true, "started": started, "demoted_to_open": demoted_to_open});
    if !blocked_by_deps.is_empty() { out["skipped_blocked"] = json!(blocked_by_deps); }
    if !deferred_to_open.is_empty() {
        out["deferred_to_open"] = json!(deferred_to_open);
        out["queued_overflow"] = json!(deferred_to_open);
        if let Some((cap, subs, occupied)) = max_cap_hint {
            out["warning"] = json!(if cap == 0 { "Active concurrency cap is 0 (0 running subagents on this lead). Delegate via spawn_subagent(..., target_tasks=[task_id]), or link prerequisites via depends_on=[<task_id>] so follow-ups stay in waiting_on.".to_string() } else if subs > 0 && occupied { format!("Active subagent(s) occupy all {cap} working slot(s) (strict 1:1 parity). Call spawn_subagent(..., target_tasks=[<id>]) to run additional tasks in parallel.") } else if subs > 0 { format!("Active concurrency cap reached ({cap} active slot(s) for {subs} running subagent(s) — strict 1:1 parity). Spawn another subagent or link sequential follow-ups via depends_on=[<current_task_id>] so they stay in waiting_on.") } else { "Active concurrency cap reached (1 solo worker slot, 0 running subagents). Only mark tasks In progress when actively worked on right now; link sequential follow-up tasks via depends_on=[<current_task_id>] so they stay in waiting_on.".to_string() });
        }
    }
    Ok(out)
}

pub fn task_outcome_view_row(hive: &Hive, tid: i64, rev: i64) -> Option<Value> {
    if rev > 0 {
        hive.db.get(
            "select t.id, t.title, coalesce(r.outcome_html,'') as outcome_html, coalesce(t.view_state,'{}') as view_state from task_outcome_revisions r join tasks t on t.id=r.task_id where r.id=? and r.task_id=?",
            args!(rev, tid),
        )
    } else {
        hive.db.get(
            "select id, agent_id, request_id, coalesce(mode,'worker') as mode, title, coalesce(outcome_html,'') as outcome_html, coalesce(view_state,'{}') as view_state from tasks where id=?",
            args!(tid),
        )
    }
}

fn active_backing_subagent(hive: &Hive, tid: i64, deps: &[i64]) -> Option<Value> {
    let pick_live = |sub_tid: i64| -> Option<Value> {
        let r = hive.db.get("select t.id, coalesce(t.agent_id,0) as agent_id, t.title, t.status, coalesce(t.progress,'') as progress, coalesce(t.at,0) as at, coalesce(t.started_at,0) as started_at, coalesce(t.completed_at,0) as completed_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.human_wait_ms,0) as human_wait_ms, coalesce(t.phase_changed_at,0) as phase_changed_at, coalesce(t.updated,t.at,0) as updated, coalesce(a.status,'') as agent_status, coalesce(a.model,'') as model, coalesce(a.effort,'') as effort from tasks t left join agents a on a.id=t.agent_id where t.id=? and coalesce(t.mode,'worker')!='checklist'", args!(sub_tid))?;
        let said = r["agent_id"].as_i64().unwrap_or(0);
        (matches!(s(&r["status"]).as_str(), "working" | "open") && (said <= 0 || s(&r["agent_status"]) == "working")).then_some(r)
    };
    if let Some(b) = hive.live_subagent_for_target_task(tid, 0, true).and_then(|b| pick_live(b["id"].as_i64().unwrap_or(0))) { return Some(b); }
    deps.iter().copied().filter(|&d| d > 0 && d != tid).find_map(|d| pick_live(d).filter(|r| hive.is_subagent_task(r["agent_id"].as_i64().unwrap_or(0), d)))
}

fn completed_delegated_subagents(hive: &Hive, tid: i64, deps: &[i64], exclude_tid: i64) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    if exclude_tid > 0 { seen.insert(exclude_tid); }
    for &d in deps {
        if d <= 0 || d == tid || !seen.insert(d) { continue; }
        if let Some(r) = hive.db.get("select t.id, coalesce(t.agent_id,0) as agent_id, t.title, t.status from tasks t where t.id=? and coalesce(t.mode,'worker')!='checklist' and t.status='done'", args!(d)) {
            if hive.is_subagent_task(r["agent_id"].as_i64().unwrap_or(0), d) { out.push(r); }
        }
    }
    out
}

pub fn task_outcome_payload(hive: &Hive, tid: i64) -> Option<Value> {
    let ts_now = now();
    let meta = hive.db.get(
        "select t.status, t.updated, coalesce(t.reviewed_at,0) as reviewed_at, coalesce(t.depends_on,0) as depends_on, coalesce(t.depends_on_json,'') as depends_on_json, length(cast(coalesce(t.outcome,'') as blob)) as out_len, length(cast(coalesce(t.outcome_diff,'') as blob)) as diff_len, coalesce((select count(*) from task_outcome_revisions orv where orv.task_id=t.id), 0) as rev_count, coalesce((select max(id) from log where task_id=t.id), 0) as max_log_id, coalesce((select max(id) from objects where kind='clarification_trajectory' and scope=?2 and status='open'), 0) as clarify_id from tasks t where t.id=?1",
        args!(tid, format!("task:{tid}")),
    )?;
    let st_meta = s(&meta["status"]);
    let (active_sub_tid, active_sub_updated) = if matches!(st_meta.as_str(), "waiting_on" | "working") {
        let deps_meta = hive.task_deps(&meta);
        if let Some(sub) = active_backing_subagent(hive, tid, &deps_meta) {
            let stid = sub["id"].as_i64().unwrap_or(0);
            let sub_log_max = hive.db.get("select coalesce(max(id),0) as ml from log where task_id=?", args!(stid)).and_then(|r| r["ml"].as_i64()).unwrap_or(0);
            (stid, sub["updated"].as_i64().unwrap_or(0).saturating_add(sub_log_max))
        } else { (0, 0) }
    } else { (0, 0) };
    let live_bucket = if st_meta == "working" || active_sub_tid > 0 { ts_now / 1_000 } else { 0 };
    let mut cache_key: OutcomeCacheKey = (
        hive as *const Hive as usize,
        hive.state.clone(),
        tid,
        st_meta,
        meta["updated"].as_i64().unwrap_or(0),
        meta["rev_count"].as_i64().unwrap_or(0),
        active_sub_updated,
        meta["diff_len"].as_i64().unwrap_or(0).max(0) as usize,
        meta["max_log_id"].as_i64().unwrap_or(0),
        meta["clarify_id"].as_i64().unwrap_or(0),
        meta["out_len"].as_i64().unwrap_or(0).max(0) as usize,
        live_bucket,
    );
    if let Ok(g) = OUTCOME_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if let Some((k, cached)) = g.get(&tid) {
            if *k == cache_key {
                return Some(cached.clone());
            }
        }
    }
    let mut row = hive.db.get("select id, request_id, agent_id, at, title, status, mode, quote, outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(controls_json,'') as controls_json, why, need, progress, updated, coalesce(reviewed_at,0) as reviewed_at, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json, coalesce(follows_up_id,0) as follows_up_id, coalesce(thread_root_id,0) as thread_root_id, coalesce(estimated_mins,0) as estimated_mins, coalesce(started_at,0) as started_at, coalesce(completed_at,0) as completed_at, coalesce(active_ms,0) as active_ms, coalesce(human_wait_ms,0) as human_wait_ms, coalesce(phase_changed_at,0) as phase_changed_at, coalesce(assignee,'agent') as assignee, coalesce(due_at,0) as due_at from tasks where id=?", args!(tid))?;
    let aid = row["agent_id"].as_i64().unwrap_or(0);
    let (created_at, updated_at, mode) = (row["at"].as_i64().unwrap_or(0), row["updated"].as_i64().unwrap_or(0), s(&row["mode"]));
    let mut recalled: Vec<Value> = Vec::new();
    let mut seen_rec: HashSet<(String, i64)> = Default::default();
    // Scope behavioral disclosures strictly to this exact task (never bleed 24 passive session-wide context rules into every task).
    let inf_rows = hive.db.all("select text from log where who='influence' and task_id=? order by id desc limit 20", args!(tid));
    for r in inf_rows {
        if let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) {
            for it in v["items"].as_array().or_else(|| v["influences"].as_array()).into_iter().flatten() {
                let kind = if s(&it["kind"]).eq_ignore_ascii_case("memory") { "memory" } else { "rule" };
                let rid = it["id"].as_i64().unwrap_or(0);
                if rid > 0 && seen_rec.insert((kind.into(), rid)) {
                    let (full_title, quote, created, scope, namespace, active, tier) = if kind == "rule" {
                        hive.db.get("select text, quote, coalesce(scope,'') as scope, coalesce(active,1) as active, coalesce(namespace,'') as namespace, coalesce(when_json,'') as when_json, at from rules where id=?", args!(rid))
                            .map(|rr| {
                                let ns = { let c = s(&rr["namespace"]); if !c.is_empty() { c } else { serde_json::from_str::<Value>(&s(&rr["when_json"])).ok().and_then(|w| w["namespace"].as_str().map(String::from)).unwrap_or_default() } };
                                (s(&rr["text"]), s(&rr["quote"]), rr["at"].as_i64().unwrap_or(0), s(&rr["scope"]), ns, rr["active"].as_i64().unwrap_or(1) != 0, String::new())
                            }).unwrap_or_else(|| (String::new(), String::new(), 0, String::new(), String::new(), false, String::new()))
                    } else {
                        hive.db.get("select key, title, value, coalesce(tier,'') as tier, coalesce(meta,'{}') as meta, coalesce(archived_at,0) as archived_at, updated from memory where id=?", args!(rid))
                            .map(|mr| {
                                let t = if !s(&mr["title"]).is_empty() { s(&mr["title"]) } else { s(&mr["key"]) };
                                let m: Value = serde_json::from_str(&s(&mr["meta"])).unwrap_or(Value::Null);
                                let (tier, msc) = (s(&mr["tier"]), s(&m["scope"]));
                                (t, s(&mr["value"]), mr["updated"].as_i64().unwrap_or(0), if !msc.is_empty() { msc } else { tier.clone() }, s(&m["category"]), mr["archived_at"].as_i64().unwrap_or(0) == 0, tier)
                            }).unwrap_or_else(|| (String::new(), String::new(), 0, String::new(), String::new(), false, String::new()))
                    };
                    let title_out = if !s(&it["title"]).trim().is_empty() { s(&it["title"]) } else { full_title };
                    let mut entry = json!({"kind":kind,"id":rid,"title":title_out,"scope":scope,"namespace":namespace,"active":active,"default_action":s(&it["default_action"]),"changed_to":s(&it["changed_to"]),"quote":quote,"created_at":created,"source":"influence"});
                    if !tier.is_empty() { entry["tier"] = json!(tier); }
                    recalled.push(entry);
                }
            }
        }
    }
    recalled.truncate(12);
    let (st, deps) = (s(&row["status"]), hive.task_deps(&row));
    let backing_sub = matches!(st.as_str(), "waiting_on" | "working").then(|| active_backing_subagent(hive, tid, &deps)).flatten();
    let mut steps = hive.db.all("select id, at, who, text from log where task_id=? and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','context','influence') order by id desc limit 120", args!(tid));
    steps.reverse();
    for st_row in &mut steps { hive_protocol::compact_log_row(st_row); }
    let mut backing_sub_act_ms: i64 = 0;
    let active_sub_tid = backing_sub.as_ref().and_then(|sub| sub["id"].as_i64()).unwrap_or(0);
    let done_subs = completed_delegated_subagents(hive, tid, &deps, active_sub_tid);
    let mut seen_step_ids: HashSet<i64> = steps.iter().filter_map(|r| r["id"].as_i64()).collect();
    let mut merged_sub_steps = false;
    for dsub in &done_subs {
        let (d_tid, d_aid, d_name) = (dsub["id"].as_i64().unwrap_or(0), dsub["agent_id"].as_i64().unwrap_or(0), s(&dsub["title"]));
        let mut d_steps = if d_aid > 0 && d_aid != aid { hive.db.all("select id, at, who, text from log where (task_id=?1 or agent_id=?2) and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','agent') and who!='orchestrator' order by id desc limit 40", args!(d_tid, d_aid)) } else { hive.db.all("select id, at, who, text from log where task_id=?1 and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','agent') and who!='orchestrator' order by id desc limit 40", args!(d_tid)) };
        d_steps.reverse();
        for mut sr in d_steps {
            hive_protocol::compact_log_row(&mut sr);
            sr["subagent_task_id"] = json!(d_tid); sr["subagent_name"] = json!(d_name.clone()); sr["source"] = json!("subagent");
            if sr["id"].as_i64().is_none_or(|id| id == 0 || seen_step_ids.insert(id)) { steps.push(sr); merged_sub_steps = true; }
        }
    }
    if let Some(ref sub) = backing_sub {
        let (sub_tid, sub_aid, sub_name) = (sub["id"].as_i64().unwrap_or(0), sub["agent_id"].as_i64().unwrap_or(0), s(&sub["title"]));
        let (s_act, _, _) = crate::hive::manager_autopsy::resolve_timing(sub, crate::hive::timing_analytics::task_duration(hive, sub, ts_now), ts_now);
        backing_sub_act_ms = s_act.max(0);
        let mut sub_steps = if sub_aid > 0 && sub_aid != aid { hive.db.all("select id, at, who, text from log where (task_id=?1 or agent_id=?2) and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','agent') and who!='orchestrator' order by id desc limit 120", args!(sub_tid, sub_aid)) } else { hive.db.all("select id, at, who, text from log where task_id=?1 and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','agent') and who!='orchestrator' order by id desc limit 120", args!(sub_tid)) };
        sub_steps.reverse();
        let (mut sub_upd, mut sub_prog) = (sub["updated"].as_i64().unwrap_or(0), s(&sub["progress"]).trim().to_string());
        for mut sr in sub_steps {
            hive_protocol::compact_log_row(&mut sr);
            sub_upd = sub_upd.max(sr["at"].as_i64().unwrap_or(0));
            if sub_prog.is_empty() && matches!(s(&sr["who"]).as_str(), "progress" | "agent") { let t = ops::summary_text(&s(&sr["text"])).trim().to_string(); if !t.is_empty() { sub_prog = short(&t, 240); } }
            sr["subagent_task_id"] = json!(sub_tid); sr["subagent_name"] = json!(sub_name.clone()); sr["source"] = json!("subagent");
            if sr["id"].as_i64().is_none_or(|id| id == 0 || seen_step_ids.insert(id)) { steps.push(sr); merged_sub_steps = true; }
        }
        row["active_subagent"] = json!({"id": format!("task-{sub_tid}"), "task_id": sub_tid, "name": sub_name, "status": s(&sub["status"]), "progress": sub_prog, "model": s(&sub["model"]), "effort": s(&sub["effort"]), "started_at": sub["started_at"].as_i64().unwrap_or(0), "at": sub["at"].as_i64().unwrap_or(0), "active_ms": backing_sub_act_ms, "updated": sub_upd});
    } else if steps.is_empty() && mode == "checklist" && aid > 0 && created_at > 0 {
        let end_ts = if updated_at > created_at { updated_at + 15_000 } else { ts_now };
        steps = hive.db.all("select id, at, who, text from log where agent_id=? and at>=? and at<=? and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite') order by id desc limit 120", args!(aid, created_at.saturating_sub(10_000), end_ts));
        steps.reverse();
        for st_row in &mut steps { hive_protocol::compact_log_row(st_row); }
    }
    if merged_sub_steps {
        steps.sort_by_key(|r| (r["at"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0)));
        if steps.len() > 120 { steps.drain(0..steps.len() - 120); }
    }
    // Tasks stay flat on the first layer (no nested cross-task dropdown chains inside a Task detail view).
    let follows_up_id = row["follows_up_id"].as_i64().unwrap_or(0);
    let thread_chain: Vec<Value> = Vec::new();
    let follow_ups: Vec<Value> = Vec::new();
    let follows_up = if follows_up_id > 0 {
        hive.db.get("select id, title, status, updated, coalesce(outcome,'') as outcome from tasks where id=?", args!(follows_up_id))
    } else { None };
    if s(&row["outcome"]).trim().is_empty() && matches!(st.as_str(), "needs" | "done") {
        for lr in hive.db.all("select text from log where task_id=? and who in ('agent','done') order by id desc limit 10", args!(tid)) {
            let raw = s(&lr["text"]);
            let (clean, _) = crate::hive::split_trailing_end_turn(&raw);
            if !clean.trim().is_empty() { row["outcome"] = json!(clean.trim()); break; }
        }
    }
    if st == "needs" { row["clarify"] = ops::open_clarify_for(hive, tid); }
    else if st == "done" {
        let fu = ops::open_clarify_for(hive, tid);
        if fu["non_blocking"] == true { row["follow_up"] = fu; }
    }
    ops::enrich_task_deps(hive, &mut row);
    crate::hive::manager_autopsy::enrich_task_timing(hive, &mut row, ts_now);
    if let Some(ref sub) = backing_sub {
        row["timing_paused"] = json!(false);
        let sub_start = sub["started_at"].as_i64().filter(|&v| v > 0).or_else(|| sub["at"].as_i64().filter(|&v| v > 0)).unwrap_or(0);
        let row_start = row["started_at"].as_i64().unwrap_or(0);
        if sub_start > 0 && (row_start <= 0 || sub_start < row_start) { row["started_at"] = json!(sub_start); }
        if st == "waiting_on" && backing_sub_act_ms > 0 {
            let total_act = row["active_ms"].as_i64().unwrap_or(0).max(0) + backing_sub_act_ms;
            row["active_ms"] = json!(total_act);
            row["active_mins"] = json!(((total_act as f64 / 60_000.0) * 100.0).round() / 100.0);
        }
    }
    let controls = crate::hive::settings_catalog::hydrate_controls(hive, &s(&row["controls_json"]));
    row["controls"] = json!(controls);
    let folder_pb = { let f = hive.task_folder(tid); (!f.trim().is_empty()).then(|| std::path::PathBuf::from(f)) };
    let mut git_cache: HashMap<String, Option<(String, usize, usize)>> = HashMap::new();
    for st_row in &mut steps { enrich_step_edit_fields(folder_pb.as_deref(), st_row, &mut git_cache); }
    let mut cur_diff = s(&row["outcome_diff"]);
    if cur_diff.trim().is_empty() {
        let repo_dir = folder_pb.as_deref().filter(|p| p.join(".git").exists()).or_else(|| hive.repo.as_deref().filter(|p| p.join(".git").exists()));
        let synth = crate::db::outcome_diff::synthesize_task_outcome_diff(repo_dir, &s(&row["outcome"]), &steps, &[], None);
        if !synth.is_empty() {
            hive.db.run("update tasks set outcome_diff=?1 where id=?2 and coalesce(outcome_diff,'')=''", args!(synth.clone(), tid));
            row["outcome_diff"] = json!(synth.clone());
            cur_diff = synth;
            cache_key.7 = cur_diff.len();
        }
    }
    let mut outcome_history: Vec<Value> = hive.db
        .all("select id, at, status, why, need, outcome, outcome_html, outcome_diff from task_outcome_revisions where task_id=? order by id asc", args!(tid))
        .into_iter()
        .enumerate()
        .map(|(i, r)| json!({"id": r["id"], "rev": (i + 1) as i64, "at": r["at"], "status": s(&r["status"]), "why": s(&r["why"]), "need": s(&r["need"]), "outcome": s(&r["outcome"]), "outcome_html": s(&r["outcome_html"]), "outcome_diff": s(&r["outcome_diff"]), "is_current": false}))
        .collect();
    let (cur_out, cur_html) = (s(&row["outcome"]), s(&row["outcome_html"]));
    if !cur_out.trim().is_empty() || !cur_html.trim().is_empty() || !cur_diff.trim().is_empty() {
        let rev = (outcome_history.len() + 1) as i64;
        outcome_history.push(json!({"id": 0, "rev": rev, "at": if updated_at > 0 { updated_at } else { created_at }, "status": st, "why": s(&row["why"]), "need": s(&row["need"]), "outcome": cur_out, "outcome_html": cur_html, "outcome_diff": cur_diff, "is_current": true}));
    }
    let outcome_history = crate::db::outcome_diff::deduplicate_outcome_history(outcome_history);
    row["recalled"] = json!(recalled);
    row["influences"] = json!(recalled);
    row["steps"] = json!(steps);
    row["outcome_rev_count"] = json!(outcome_history.len() as i64);
    row["outcome_history"] = json!(outcome_history);
    row["thread_chain"] = json!(if thread_chain.len() > 1 { thread_chain } else { Vec::new() });
    row["follow_ups"] = json!(follow_ups);
    if let Some(fu) = follows_up { row["follows_up"] = fu; }
    if let Ok(mut g) = OUTCOME_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if g.len() >= MAX_OUTCOME_CACHE && !g.contains_key(&tid) {
            if let Some(&evict_id) = g.keys().next() { g.remove(&evict_id); }
        }
        g.insert(tid, (cache_key, row.clone()));
    }
    Some(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hive::Engine;

    #[test]
    fn drafts_influences_and_decision_banner_reload_work_end_to_end() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        // 1. Drafts save, retrieve, clear
        assert_eq!(get_drafts(&hive.db), json!({}));
        set_draft(&hive, "planner:steer", "Move workout to 6pm").unwrap();
        assert_eq!(s(&get_drafts(&hive.db)["planner:steer"]), "Move workout to 6pm");
        set_draft(&hive, "planner:steer", "").unwrap();
        assert!(get_drafts(&hive.db).get("planner:steer").is_none());

        // 2. Contrastive influences unify rules, memories, Chat (`items`), Usage Inspector (`influences`), and KB cards
        let rid = ops::add_rule(&hive, "Use dark mode only", "dark mode only", "").unwrap();
        let _ = crate::memory::save_profile(&hive.db, "food.dinner", "Prefers local noodle bar").unwrap();
        let mid = hive.db.get("select id from memory where key='food.dinner'", &[]).unwrap()["id"].as_i64().unwrap();
        let aid = hive.db.run("insert into agents(name,role,kind,status,updated) values('antigravity:s1','external','antigravity','working',?)", args!(now()));
        let tid = hive.db.run("insert into tasks(title,quote,status,agent_id,view_html,view_rev,why,need,at,updated) values('Podcast','Podcast','needs',?,?,1,'Need email','Pick email',?,?)", args!(aid, "<canvas></canvas><button onclick=\"hive.action({kind:'clarify',choice:'team'})\">Team</button>", now(), now()));
        let rec = record_influences(&hive, aid, tid, "end_task", &[
            json!({"kind":"rule","id":rid,"default_action":"Used light card","changed_to":"Kept pure dark #14110F"}),
            json!({"kind":"memory","id":mid,"default_action":"Random dinner","changed_to":"Noodle Bar Takeout"}),
        ]);
        assert_eq!(rec["recorded"].as_i64(), Some(2));
        let row = hive.db.get("select text from log where task_id=? and who='influence' order by id desc limit 1", args!(tid)).unwrap();
        let parsed: Value = serde_json::from_str(&s(&row["text"])).unwrap();
        assert_eq!((parsed["items"].as_array().unwrap().len(), parsed["influences"].as_array().unwrap().len()), (2, 2));
        assert_eq!(s(&ops::telemetry_usage(&hive, "rule", rid)["events"][0]["changed_to"]), "Kept pure dark #14110F");
        assert_eq!(s(&ops::telemetry_usage(&hive, "memory", mid)["events"][0]["changed_to"]), "Noodle Bar Takeout");
        assert_eq!(s(&memory_influences_map(&hive)[&mid][0]["changed_to"]), "Noodle Bar Takeout");

        // 3. Per-task clarification isolation (never leak or unlock sibling needs tasks) + custom clarify skip + no duplicate owner note
        let sib = hive.db.run("insert into tasks(title,quote,status,agent_id,why,need,at,updated) values('Sibling','Sibling','needs',?,'Need choice','Pick option',?,?)", args!(aid, now(), now()));
        ops::save_clarification(&hive, tid, "Need email", "Pick account", &json!([{"label":"Club","recommended":true},{"label":"Personal"}]));
        assert!(ops::open_clarify_for(&hive, sib).is_null(), "open_clarify_for must never leak sibling clarify options onto another task");
        assert_eq!(ops::open_clarify_for(&hive, tid)["options"].as_array().map(Vec::len), Some(2));
        let trow = hive.db.get("select * from tasks where id=?", args!(tid)).unwrap();
        assert!(!task_view_with_summary(&hive, &trow).contains("id=\"hive-decision\""));
        ops::save_clarification(&hive, sib, "Need choice", "Pick option", &json!([{"label":"Alpha","recommended":true},{"label":"Beta"}]));
        let _ = ops::answer_clarification(&hive, sib, &json!({"choice":"Alpha","note":"Alpha"})).unwrap();
        let owner_msg = hive.db.get("select text from log where task_id=? and who='owner' order by id desc limit 1", args!(sib)).map(|r| s(&r["text"])).unwrap_or_default();
        assert!(owner_msg.contains("Alpha") && !owner_msg.contains("Additional owner note:"));
        let sib_after = hive.db.get("select status, why, need from tasks where id=?", args!(sib)).unwrap();
        assert_eq!((s(&sib_after["status"]).as_str(), sib_after["why"].is_null(), sib_after["need"].is_null(), ops::open_clarify_for(&hive, sib).is_null()), ("working", true, true, true));
        // Sibling `tid` MUST remain untouched (`needs`, original why/need, open clarify options intact).
        let tid_still = hive.db.get("select status, why, need from tasks where id=?", args!(tid)).unwrap();
        assert_eq!((s(&tid_still["status"]).as_str(), s(&tid_still["why"]).as_str(), s(&tid_still["need"]).as_str(), ops::open_clarify_for(&hive, tid)["options"].as_array().map(Vec::len)), ("needs", "Need email", "Pick email", Some(2)));
        let _ = ops::answer_clarification(&hive, tid, &json!({"choice":"Club","note":"Club"})).unwrap();
        let trow2 = hive.db.get("select status, view_rev from tasks where id=?", args!(tid)).unwrap();
        assert_eq!(s(&trow2["status"]), "working");
        assert!(trow2["view_rev"].as_i64().unwrap_or(0) >= 2);
        let _ = ops::report_progress(&hive, ops::Actor { agent_id: aid, task_id: tid, role: ops::Role::Worker }, "blocked", "Need iPad", "Find My ON").unwrap();
        assert_eq!(hive.db.get("select count(*) as n from log where task_id=? and who='worker' and text like '%blocker:%'", args!(tid)).and_then(|r| r["n"].as_i64()), Some(0));
    }

    #[test]
    fn end_tasks_pause_requires_options_persists_outcome_and_legacy_fallback_returns_full_proposal() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let rid = hive.db.run("insert into requests(text, node, context, status, at) values('Review redesign plan, build API, deploy UI, and follow-up polish','mac','{}','done',?)", args!(now()));
        let root_tid = hive.add_task(rid, &json!({"title":"Session root","quote":"Review redesign plan, build API, deploy UI, and follow-up polish","nodes":["vm"],"mode":"direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Session root','working',?,?)", args!(root_tid, now(), now()));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));
        let add_t = |title: &str| serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title":title,"quote":title}), aid, root_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
        let (t_pause, t_prereq, t_dep) = (add_t("Review redesign plan"), add_t("Build API"), add_t("Deploy UI"));

        // 1. Missing or empty options on done=false without depends_on is deterministically rejected.
        for bad_opts in [Value::Null, json!([]), json!([{"label": "   "}])] {
            let err = hive.tool_inner("end_tasks", &json!({"task":t_pause,"done":false,"why":"Need approval","need":"Approve redesign?","options":bad_opts}), aid, root_tid).unwrap_err();
            assert!(err.contains("done=false without depends_on") && err.contains("clickable options") && err.contains("outcome"), "got: {err}");
        }

        // 2. Providing outcome + options succeeds, auto-marks first recommended, and /outcome returns full proposal + clarify.options.
        let proposal = "## Full Redesign Proposal\n\n- Replace upload widget\n- Add keyboard navigation\n- Keep zero breaking changes";
        hive.tool_inner("end_tasks", &json!({"task":t_pause,"done":false,"why":"Ready for owner sign-off","need":"Approve this plan?","outcome":proposal,"outcome_diff":"--- a/app.js\n+++ b/app.js\n@@ -1 +1 @@\n-a()\n+b()\n","options":[{"label":"Approve & build","detail":"Start implementation"},{"label":"Request edits"}]}), aid, root_tid).unwrap();
        let out = task_outcome_payload(&hive, t_pause).unwrap();
        assert_eq!((s(&out["status"]), s(&out["outcome"]), out["clarify"]["options"].as_array().map(Vec::len), out["clarify"]["options"][0]["recommended"].as_bool()), ("needs".into(), proposal.into(), Some(2), Some(true)));
        assert!(s(&out["outcome_diff"]).contains("+b()"));

        // 3. done=false with depends_on enters waiting_on WITHOUT requiring options and unblocks to `open` (never auto-working) when prereq finishes in the same session.
        hive.tool_inner("end_tasks", &json!({"task":t_dep,"done":false,"depends_on":[t_prereq],"why":"Waiting on API"}), aid, root_tid).unwrap();
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]), "waiting_on");
        let blk = start_tasks_batch(&hive, &json!({"task": t_dep})).unwrap();
        assert_eq!(blk["skipped_blocked"].as_array().map(Vec::len), Some(1));
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]), "waiting_on");
        hive.tool_inner("end_tasks", &json!({"task":t_prereq,"done":true,"outcome":"API ready"}), aid, root_tid).unwrap();
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]), "open");
        // Batch-starting multiple checklist tasks with 0 active subagents caps working count at 1 and defers excess to open with a dependency warning.
        let t_extra = add_t("Follow-up polish");
        let capped = start_tasks_batch(&hive, &json!({"tasks": [t_dep, t_extra]})).unwrap();
        assert_eq!((capped["started"].as_array().map(Vec::len), capped["deferred_to_open"].as_array().map(Vec::len)), (Some(1), Some(1)));
        assert!(s(&capped["warning"]).contains("depends_on"));
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]).as_str(), s(&hive.db.get("select status from tasks where id=?", args!(t_extra)).unwrap()["status"]).as_str()), ("working", "open"));

        // 4. Legacy needs task with empty tasks.outcome + 3,000-char log(who='agent') returns the FULL 3,000-char proposal.
        let legacy_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,outcome,why,need,progress,at,updated) values(?,'Legacy Proposal','Plan','needs',?,'','Need sign-off','Approve?','<input type=\"fil',?,?)", args!(rid, aid, now(), now()));
        let long_prop = format!("## Detailed Architecture\n\n{}", "Section details for proposal review. ".repeat(85).trim());
        assert!(long_prop.len() > 3000);
        hive.log(aid, legacy_tid, 0, "agent", &format!("{long_prop}\n{{\"done\":false,\"why\":\"Need sign-off\",\"need\":\"Approve?\"}}"));
        let legacy_out = task_outcome_payload(&hive, legacy_tid).unwrap();
        assert_eq!(s(&legacy_out["outcome"]), long_prop);

        // 5. Bug 1 + Bug 3 regression: start_tasks refreshes root progress; checklist clarification mid-turn clears stale progress and wakes worker without swallowing or hijacking agents.task_id; resume_working preserves unanswered owner replies.
        hive.db.run("update tasks set status='working', progress='[working] 30m stale progress' where id=?", args!(root_tid));
        start_tasks_batch(&hive, &json!({"task": t_prereq})).unwrap();
        assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(root_tid)).unwrap()["progress"]), "Working on Build API");
        ops::answer_clarification(&hive, t_pause, &json!({"option_index": 0, "choice": "Approve & build"})).unwrap();
        assert_eq!((s(&hive.db.get("select progress from tasks where id=?", args!(root_tid)).unwrap()["progress"]), s(&hive.db.get("select status from tasks where id=?", args!(t_pause)).unwrap()["status"]), hive.db.get("select task_id from agents where id=?", args!(aid)).unwrap()["task_id"].as_i64()), (String::new(), "working".into(), Some(root_tid)));
        assert!(hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(aid)).is_some_and(|r| s(&r["text"]).contains("Clarification selected: Approve & build")));
        hive.resume_working();
        assert!(hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(aid)).is_some_and(|r| s(&r["text"]).contains("Clarification selected: Approve & build")));
    }

    #[test]
    fn answering_one_clarification_or_followup_or_approval_never_unlocks_sibling_waiting_tasks() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        // 1. External session: answering T1 leaves sibling T2 (with options) and T3 (no options) 100% intact, and open_clarify_for never leaks T2's options onto T3.
        let ext_aid = hive.db.run("insert into agents(name,role,kind,status,updated) values('antigravity:iso-1','external','antigravity','idle',?)", args!(now()));
        let t1 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Task One','Q1','external','needs',?,'Need path 1','Pick route 1?','[blocked] Pick route 1?',?,?)", args!(ext_aid, now(), now()));
        let t2 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Task Two','Q2','external','needs',?,'Need path 2','Pick route 2?','[blocked] Pick route 2?',?,?)", args!(ext_aid, now(), now()));
        let t3 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Task Three','Q3','external','needs',?,'Need free reply','Paste token?','[blocked] Paste token?',?,?)", args!(ext_aid, now(), now()));
        ops::save_clarification(&hive, t1, "Need path 1", "Pick route 1?", &json!([{"label":"Route 1A","recommended":true},{"label":"Route 1B"}]));
        ops::save_clarification(&hive, t2, "Need path 2", "Pick route 2?", &json!([{"label":"Route 2A","recommended":true},{"label":"Route 2B"}]));
        assert!(ops::open_clarify_for(&hive, t3).is_null(), "open_clarify_for must never leak sibling clarify options onto another task");
        ops::answer_clarification(&hive, t1, &json!({"option_index": 0})).unwrap();
        let r1 = hive.db.get("select status, why, need, progress from tasks where id=?", args!(t1)).unwrap();
        let r2 = hive.db.get("select status, why, need, progress from tasks where id=?", args!(t2)).unwrap();
        let r3 = hive.db.get("select status, why, need from tasks where id=?", args!(t3)).unwrap();
        assert_eq!((s(&r1["status"]).as_str(), r1["why"].is_null(), r1["need"].is_null(), s(&r1["progress"]).as_str(), ops::open_clarify_for(&hive, t1).is_null()), ("working", true, true, "", true));
        assert_eq!((s(&r2["status"]).as_str(), s(&r2["why"]).as_str(), s(&r2["need"]).as_str(), ops::open_clarify_for(&hive, t2)["options"].as_array().map(Vec::len)), ("needs", "Need path 2", "Pick route 2?", Some(2)));
        assert_eq!((s(&r3["status"]).as_str(), s(&r3["why"]).as_str(), s(&r3["need"]).as_str()), ("needs", "Need free reply", "Paste token?"));

        // 2. Follow-up redirect on external tasks: messaging selectedChat (T2) with follow-up targeting T4 (mode='external') redirects cleanly to T4 and leaves T2 untouched in needs.
        let t4 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Deploy Staging Build','Q4','external','needs',?,'Need region','Pick region?','[blocked] Pick region?',?,?)", args!(ext_aid, now(), now()));
        ops::save_clarification(&hive, t4, "Need region", "Pick region?", &json!([{"label":"US-West","recommended":true},{"label":"EU-Central"}]));
        hive.message_task_with_followup(t2, 0, "> Follow up on \"Deploy Staging Build\"\n\nUse US-West", "owner", 0).unwrap();
        let r2_after_fu = hive.db.get("select status, why, need from tasks where id=?", args!(t2)).unwrap();
        let r4_after_fu = hive.db.get("select status, why, need from tasks where id=?", args!(t4)).unwrap();
        assert_eq!((s(&r2_after_fu["status"]).as_str(), s(&r2_after_fu["why"]).as_str(), s(&r2_after_fu["need"]).as_str(), ops::open_clarify_for(&hive, t2)["options"].as_array().map(Vec::len)), ("needs", "Need path 2", "Pick route 2?", Some(2)));
        assert_eq!((s(&r4_after_fu["status"]).as_str(), r4_after_fu["why"].is_null(), r4_after_fu["need"].is_null(), ops::open_clarify_for(&hive, t4).is_null()), ("working", true, true, false));
        assert!(hive.db.get("select to_task, text from messages where to_agent=? and kind='inbox' order by id desc limit 1", args!(ext_aid)).is_some_and(|m| m["to_task"].as_i64() == Some(t4) && s(&m["text"]).contains(&format!("task #{t4}"))));

        // 3. Internal worker: answering checklist C1 leaves BOTH sibling checklist C2 AND waiting root_tid intact in needs.
        let rid = hive.db.run("insert into requests(text, node, context, status, at) values('Multi','mac','{}','done',?)", args!(now()));
        let root = hive.add_task(rid, &json!({"title":"Root task","quote":"Multi","nodes":["vm"],"mode":"direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Root','idle',?,?)", args!(root, now(), now()));
        hive.db.run("update tasks set agent_id=?, status='needs', why='Root wait', need='Confirm root?' where id=?", args!(aid, root));
        ops::save_clarification(&hive, root, "Root wait", "Confirm root?", &json!([{"label":"Yes root","recommended":true}]));
        let c1 = hive.db.run("insert into tasks(request_id,title,quote,mode,status,agent_id,why,need,at,updated) values(?,'Check 1','C1','checklist','needs',?,'Need C1','Approve C1?',?,?)", args!(rid, aid, now(), now()));
        let c2 = hive.db.run("insert into tasks(request_id,title,quote,mode,status,agent_id,why,need,at,updated) values(?,'Check 2','C2','checklist','needs',?,'Need C2','Approve C2?',?,?)", args!(rid, aid, now(), now()));
        ops::save_clarification(&hive, c1, "Need C1", "Approve C1?", &json!([{"label":"Approve C1","recommended":true}]));
        ops::save_clarification(&hive, c2, "Need C2", "Approve C2?", &json!([{"label":"Approve C2","recommended":true}]));
        ops::answer_clarification(&hive, c1, &json!({"option_index": 0})).unwrap();
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(c1)).unwrap()["status"]), "working");
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(c2)).unwrap()["status"]).as_str(), ops::open_clarify_for(&hive, c2)["options"].as_array().map(Vec::len)), ("needs", Some(1)));
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(root)).unwrap()["status"]).as_str(), ops::open_clarify_for(&hive, root)["options"].as_array().map(Vec::len)), ("needs", Some(1)));

        // 4. Resolving a floating approval clears the approval-waiting task without unlocking unrelated sibling clarification C2.
        let apr_t = hive.db.run("insert into tasks(request_id,title,quote,mode,status,agent_id,why,need,progress,at,updated) values(?,'Approval Step','Apr','checklist','needs',?,'','','Waiting for approval in floating window',?,?)", args!(rid, aid, now(), now()));
        ops::clear_session_waiting_on_approval(&hive, aid, apr_t, true, "approval_approved");
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(apr_t)).unwrap()["status"]), "working");
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(c2)).unwrap()["status"]).as_str(), ops::open_clarify_for(&hive, c2)["options"].as_array().map(Vec::len)), ("needs", Some(1)));
    }

    #[test]
    fn direct_root_task_never_duplicates_or_concatenates_sibling_checklist_deliverables() {
        let hive = crate::hive::Hive::new(crate::db::Db::open(":memory:"), std::env::temp_dir(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
        let ts = now();
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Hub','done',?,?)", args!(ts, ts));
        let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated,reviewed_at) values(4300,'hub','Add newsletter subscribe form','q','[]','normal','done',?,'direct','Newsletter subscribe form is live.',?,?,?)", args!(aid, ts, ts, ts));
        let ck1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,outcome_html,at,updated) values(4300,'hub','Check email reach','q','[]','normal','done',?,'checklist','303 of 403 recipients were reached.','<div>Chart</div>',?,?)", args!(aid, ts + 10, ts + 10));
        let ck2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(4300,'hub','Diagnose meeting join','q','[]','normal','done',?,'checklist','Camera+mic check blocked camera-off joins.',?,?)", args!(aid, ts + 20, ts + 20));
        let root_p = task_outcome_payload(&hive, root).unwrap();
        assert_eq!(s(&root_p["outcome"]), "Newsletter subscribe form is live.");
        assert!(!s(&root_p["outcome"]).contains("303 of 403") && !s(&root_p["outcome"]).contains("Camera+mic"));
        assert_eq!(s(&task_outcome_view_row(&hive, root, 0).unwrap()["outcome_html"]), "");
        assert_eq!(s(&task_outcome_payload(&hive, ck1).unwrap()["outcome"]), "303 of 403 recipients were reached.");
        assert_eq!(s(&task_outcome_payload(&hive, ck2).unwrap()["outcome"]), "Camera+mic check blocked camera-off joins.");
    }

    #[test]
    fn outcome_inline_4096_cache_hit_etag_and_write_through_diff_work() {
        use crate::{api, http::Req};
        let dir = std::env::temp_dir().join(format!("hive-4744-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::process::Command::new("git").args(["init"]).current_dir(&dir).output().ok();
        std::process::Command::new("git").args(["config", "user.email", "t@t.dev"]).current_dir(&dir).output().ok();
        std::process::Command::new("git").args(["config", "user.name", "T"]).current_dir(&dir).output().ok();
        std::fs::write(dir.join("hello.rs"), "fn main() {}\n").unwrap();
        std::process::Command::new("git").args(["add", "hello.rs"]).current_dir(&dir).output().ok();
        std::process::Command::new("git").args(["commit", "-m", "init"]).current_dir(&dir).output().ok();
        std::fs::write(dir.join("hello.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();
        std::process::Command::new("git").args(["add", "hello.rs"]).current_dir(&dir).output().ok();
        std::process::Command::new("git").args(["commit", "-m", "feat"]).current_dir(&dir).output().ok();
        let sha_out = std::process::Command::new("git").args(["rev-parse", "--short=12", "HEAD"]).current_dir(&dir).output().unwrap();
        let sha = String::from_utf8_lossy(&sha_out.stdout).trim().to_string();

        let hive = Hive::new(Db::open(":memory:"), dir.clone(), Some(dir.clone()), Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
        let tok = "tok-4744";
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(api::hash(tok), "test", now()));
        let ts = now();
        let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Fix','{}','direct','')", args!(ts));
        let md_1200 = format!("## Summary\n\n- Fixed hello.rs in {sha}\n\n{}", "Detailed verification bullet line. ".repeat(32));
        assert!(md_1200.len() > 1000 && md_1200.len() < 4096);
        let tid = hive.db.run(
            "insert into tasks(request_id,project,title,quote,status,mode,outcome,at,updated) values(?,'demo','Markdown task','q','done','direct',?,?,?)",
            args!(rid, md_1200.clone(), ts, ts),
        );
        // 1. /api/state preserves full 1200-char markdown inline with outcome_complete=true.
        let st_res = api::handle(&hive, Req { method: "GET".into(), path: "/api/state".into(), query: [("view".into(), "dashboard".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(st_res.status, 200);
        let st_json: Value = serde_json::from_slice(&st_res.body).unwrap();
        let t_row = st_json["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(tid)).unwrap();
        assert_eq!(t_row["outcome_complete"].as_bool(), Some(true));
        assert_eq!(s(&t_row["outcome"]), md_1200);

        // 2. task_outcome_payload synthesizes & writes through outcome_diff to SQLite, then serves cache hit + ETag 304.
        let p1 = task_outcome_payload(&hive, tid).unwrap();
        assert!(s(&p1["outcome_diff"]).contains("hello.rs"));
        let persisted = s(&hive.db.get("select outcome_diff from tasks where id=?", args!(tid)).unwrap()["outcome_diff"]);
        assert_eq!(persisted, s(&p1["outcome_diff"]));

        // Remove uncommitted file change so git wouldn't reproduce it, proving cache hit returns identical payload.
        let p2 = task_outcome_payload(&hive, tid).unwrap();
        assert_eq!(p1, p2);

        let r1 = api::handle(&hive, Req { method: "GET".into(), path: format!("/api/tasks/{tid}/outcome"), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(r1.status, 200);
        let etag = r1.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("etag")).map(|(_, v)| v.clone()).unwrap();
        let cc = r1.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("cache-control")).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(cc, "private, no-cache");
        let r304 = api::handle(&hive, Req { method: "GET".into(), path: format!("/api/tasks/{tid}/outcome"), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}")), ("if-none-match".into(), etag)].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!((r304.status, r304.body.len()), (304, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_tasks_and_subagent_claim_refresh_stale_open_started_at_without_resetting_working_or_needs() {
        use crate::{api, http::Req};
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
        let ts = now();
        let stale_ts = ts - 224 * 60_000; // 3h 44m earlier
        let tok = "tok-5241-start";
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(api::hash(tok), "test", ts));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','external','antigravity:s-5241','working',?,?)", args!(ts, ts));
        let head = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,updated) values('hive','Lead','q','working',?,'external',?,?)", args!(aid, stale_ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(head, aid));

        // 1. Open task stamped 3h 44m ago with zero substantive logs -> start_tasks refreshes started_at to ~ts (elapsed=0m, active_ms=0).
        let t_open_clean = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,active_ms,phase_changed_at,updated) values('hive','Backlog UI','q','open',?,'checklist',?,?,990,?,?)", args!(aid, stale_ts, stale_ts, stale_ts + 990, stale_ts + 990));
        hive.log(aid, t_open_clean, 0, "tool-item", &json!({"tool":"start_tasks","status":"completed"}).to_string());
        let r1 = start_tasks_batch(&hive, &json!({"task": t_open_clean})).unwrap();
        let s1 = r1["started"][0]["started_at"].as_i64().unwrap();
        assert!(s1 >= ts && r1["started"][0]["elapsed_mins"].as_i64() == Some(0), "stale open task must refresh started_at: {r1}");
        assert_eq!(hive.db.get("select active_ms from tasks where id=?", args!(t_open_clean)).unwrap()["active_ms"].as_i64(), Some(0));

        // 2. Open task with a 2h-old stray log (>15m idle gap) -> start_tasks refreshes started_at to ~ts.
        let t_open_gap = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,active_ms,phase_changed_at,updated) values('hive','Idle gap','q','open',?,'checklist',?,?,120000,?,?)", args!(aid, stale_ts, stale_ts, stale_ts + 120_000, stale_ts + 120_000));
        hive.log(aid, t_open_gap, 0, "agent", "Initial brief glance 3h ago");
        hive.db.run("update log set at=? where task_id=?", args!(ts - 120 * 60_000, t_open_gap));
        let r2 = start_tasks_batch(&hive, &json!({"task": t_open_gap})).unwrap();
        assert!(r2["started"][0]["started_at"].as_i64().unwrap() >= ts, "open task with >15m idle gap must refresh started_at: {r2}");

        // 3. Needs task paused for owner clarification AND already-working task MUST preserve original started_at.
        let t_needs = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,phase_changed_at,updated) values('hive','Needs wait','q','needs',?,'checklist',?,?,?,?)", args!(aid, stale_ts, stale_ts, ts - 60_000, ts - 60_000));
        let r3 = start_tasks_batch(&hive, &json!({"task": t_needs})).unwrap();
        assert_eq!(r3["started"][0]["started_at"].as_i64(), Some(stale_ts), "needs task must preserve started_at");
        let r3b = start_tasks_batch(&hive, &json!({"task": t_needs})).unwrap();
        assert_eq!(r3b["started"][0]["started_at"].as_i64(), Some(stale_ts), "working task must preserve started_at");

        // 4. Delegated external subagent claiming an open task via POST /api/tasks/{tid}/progress refreshes stale started_at!
        let t_sub = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,active_ms,phase_changed_at,updated) values('hive','Subagent task','q','open',?,'checklist',?,?,500,?,?)", args!(aid, stale_ts, stale_ts, stale_ts + 500, stale_ts + 500));
        let sub_req = Req { method: "POST".into(), path: format!("/api/tasks/{t_sub}/progress"), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}")), ("content-type".into(), "application/json".into())].into(), body: serde_json::to_vec(&json!({"who":"subagent","text":json!({"id":"sub-4824","name":"Svelte Builder","status":"working","summary":"Starting build"}).to_string()})).unwrap(), peer: "127.0.0.1".into() };
        assert_eq!(api::handle(&hive, sub_req).status, 200);
        let sub_row = hive.db.get("select status, started_at, active_ms from tasks where id=?", args!(t_sub)).unwrap();
        assert!(s(&sub_row["status"]) == "working" && sub_row["started_at"].as_i64().unwrap() >= ts && sub_row["active_ms"].as_i64() == Some(0), "subagent claim must refresh stale open started_at: {sub_row}");
    }

    #[test]
    fn start_tasks_batch_rejects_unbound_task_when_subagent_occupies_slot_and_never_lies() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
        let ts = now();
        let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Parallel work','{}','direct','')", args!(ts));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
        let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-lead','Lead','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(rid, aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
        hive.db.run("insert into projects(slug,title,lead_agent_id,lead_task_id,updated) values('demo-lead','Demo Lead',?,?,?)", args!(aid, root, ts));
        let ck1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-lead','Active track','q1','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(rid, aid, ts, ts));
        let ck2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-lead','Independent track','q2','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(rid, aid, ts, ts));
        // Spawn a live working subagent backing ck1 (occupying the 1/1 active slot).
        let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Sub 1',?,'direct','')", args!(ts, json!({"parent_task_id": root, "backing_task_id": ck1, "target_tasks": [ck1]}).to_string()));
        let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub 1','working',?,?)", args!(ts, ts));
        let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-lead','Sub 1','q1','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sub_req, sub_aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));

        // 1. Single unbound start_tasks(ck2) MUST error (NEVER return ok:true / status:"working") and instruct spawn_subagent(..., target_tasks=[ck2]).
        let err = start_tasks_batch(&hive, &json!({"task": ck2})).unwrap_err();
        assert!(err.contains(&format!("#{ck2}")) && err.contains(&format!("spawn_subagent(..., target_tasks=[{ck2}])")) && err.contains("strict 1:1 parity"), "got: {err}");
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(ck1)).unwrap()["status"]).as_str(), s(&hive.db.get("select status from tasks where id=?", args!(ck2)).unwrap()["status"]).as_str()), ("working", "open"));

        // 2. Batch starting [ck2, ck1] starts only subagent-backed ck1 and defers unbound ck2 (never claims ck2 is working).
        let mixed = start_tasks_batch(&hive, &json!({"tasks": [ck2, ck1]})).unwrap();
        let started_ids: Vec<i64> = mixed["started"].as_array().unwrap().iter().filter_map(|x| x["id"].as_i64()).collect();
        let deferred_ids: Vec<i64> = mixed["deferred_to_open"].as_array().unwrap().iter().filter_map(|x| x["id"].as_i64()).collect();
        assert_eq!((started_ids, deferred_ids), (vec![ck1], vec![ck2]));
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(ck1)).unwrap()["status"]).as_str(), s(&hive.db.get("select status from tasks where id=?", args!(ck2)).unwrap()["status"]).as_str()), ("working", "open"));

        // 3. Even on a non-lead worker with 1 live subagent backing w1, starting unbound w2 is rejected instead of falsely returning working.
        let waid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Worker','working',?,?)", args!(ts, ts));
        let wroot = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'other','WRoot','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(waid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(wroot, waid));
        let w1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'other','W1','q1','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(waid, ts, ts));
        let w2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'other','W2','q2','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(waid, ts, ts));
        let wsub_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','WSub',?,'direct','')", args!(ts, json!({"parent_task_id": wroot, "backing_task_id": w1, "target_tasks": [w1]}).to_string()));
        let wsub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','WSub','working',?,?)", args!(ts, ts));
        let wsub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'other','WSub','q1','[\"vm\"]','normal','working',?,'direct',?,?)", args!(wsub_req, wsub_aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(wsub_tid, wsub_aid));
        let werr = start_tasks_batch(&hive, &json!({"task": w2})).unwrap_err();
        assert!(werr.contains(&format!("spawn_subagent(..., target_tasks=[{w2}])")), "got: {werr}");
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(w2)).unwrap()["status"]), "open");
    }
}
