//! Per-session git HEAD baseline, touched/created file tracking, growth checks, and edit text extraction.
use super::store::{default_path, mutate, read_doc, sid_key, str_list, unique_sessions};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn record_touched(p: &Path, session: &str, files: &[(String, isize)]) {
    if session.trim().is_empty() { return; }
    let ps: Vec<String> = files.iter().map(|(f, _)| super::super::canonical_folder(f)).filter(|s| !s.is_empty()).collect();
    if !ps.is_empty() {
        mutate(p, session, |s, _| {
            let mut cur = str_list(s.get("touched").unwrap_or(&Value::Null));
            for f in ps { if !cur.contains(&f) { cur.push(f); } }
            if cur.len() > 128 { cur.drain(0..cur.len() - 128); }
            s.insert("touched".into(), json!(cur));
        });
    }
}

pub fn touched_files(p: &Path, session: &str) -> Vec<String> {
    if session.trim().is_empty() { vec![] } else { str_list(&read_doc(p)["sessions"][sid_key(session)]["touched"]) }
}

pub fn touched_files_for_task(p: &Path, session: &str, tid: i64) -> (Vec<String>, bool) {
    if session.trim().is_empty() && tid <= 0 { return (Vec::new(), false); }
    let doc = read_doc(p);
    let sessions = &doc["sessions"];
    if tid > 0 {
        let mut sub_touched = Vec::new();
        let collect = |o: &Value, dst: &mut Vec<String>| {
            for mk in ["subagent_tasks", "subagents"] {
                for (sub_sid, e) in o[mk].as_object().into_iter().flatten() {
                    if e["tid"].as_i64() == Some(tid) {
                        for f in str_list(&sessions[sid_key(sub_sid)]["touched"]) {
                            if !dst.contains(&f) { dst.push(f); }
                        }
                    }
                }
            }
        };
        if !session.trim().is_empty() { collect(&sessions[sid_key(session)], &mut sub_touched); }
        if sub_touched.is_empty() { for (_, o) in sessions.as_object().into_iter().flatten() { collect(o, &mut sub_touched); } }
        if !sub_touched.is_empty() { return (sub_touched, true); }
    }
    if session.trim().is_empty() { (Vec::new(), false) } else { (str_list(&sessions[sid_key(session)]["touched"]), false) }
}

pub(crate) fn normalize_path_prefix(raw: &str) -> String {
    let clean = super::super::canonical_folder(raw);
    if clean.is_empty() { return String::new(); }
    let mut cur = PathBuf::from(&clean);
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !cur.exists() && std::fs::symlink_metadata(&cur).is_err() {
        let Some(name) = cur.file_name() else { break };
        tail.push(name.to_os_string());
        if !cur.pop() { break; }
    }
    let mut base = std::fs::canonicalize(&cur).unwrap_or(cur);
    for part in tail.into_iter().rev() { base.push(part); }
    super::super::canonical_folder(&base.to_string_lossy())
}

pub fn record_created(p: &Path, sessions: &[&str], paths: &[String]) {
    let sids = unique_sessions(sessions);
    let ps: Vec<String> = paths.iter().map(|f| normalize_path_prefix(f)).filter(|s| !s.is_empty()).collect();
    if sids.is_empty() || ps.is_empty() { return; }
    for sid in sids {
        mutate(p, sid, |s, _| {
            let mut cur = str_list(s.get("created").unwrap_or(&Value::Null));
            for f in &ps { if !cur.contains(f) { cur.push(f.clone()); } }
            if cur.len() > 256 { cur.drain(0..cur.len() - 256); }
            s.insert("created".into(), json!(cur));
        });
    }
}

pub fn is_session_created(p: &Path, sessions: &[&str], target: &str) -> bool {
    let norm = normalize_path_prefix(target);
    if norm.is_empty() { return false; }
    let sids = unique_sessions(sessions);
    if sids.is_empty() { return false; }
    let doc = read_doc(p);
    sids.iter().any(|sid| {
        str_list(&doc["sessions"][sid_key(sid)]["created"]).iter().any(|c| {
            norm == *c || norm.strip_prefix(c.as_str()).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
        })
    })
}

pub fn session_base_head(p: &Path, folder: &str, session: &str) -> String {
    if folder.is_empty() || !Path::new(folder).is_dir() { return String::new(); }
    let (doc, key) = (read_doc(p), format!("bh:{}", super::super::canonical_folder(folder)));
    if let Some(h) = doc["sessions"][sid_key(session)][&key].as_str().map(str::trim).filter(|s| !s.is_empty()) { return h.into(); }
    if !Path::new(folder).ancestors().any(|a| a.join(".git").exists()) { return String::new(); }
    let head = std::process::Command::new("git").args(["-C", folder, "rev-parse", "HEAD"]).output().ok()
        .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if !head.is_empty() { let h = head.clone(); mutate(p, session, |s, _| { s.insert(key, json!(h)); }); }
    head
}

pub fn advance_base_head_if_clean(p: &Path, folder: &str, session: &str) {
    if folder.is_empty() || session.trim().is_empty() || !Path::new(folder).is_dir() || !Path::new(folder).ancestors().any(|a| a.join(".git").exists()) || hive_protocol::rules::git_merge_in_progress(folder) { return; }
    let clean = std::process::Command::new("git").args(["-C", folder, "status", "--porcelain"]).output().ok()
        .is_some_and(|st| st.status.success() && String::from_utf8_lossy(&st.stdout).trim().is_empty());
    let Some(head) = clean.then(|| std::process::Command::new("git").args(["-C", folder, "rev-parse", "HEAD"]).output().ok()
        .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())).flatten().filter(|h| !h.is_empty()) else { return };
    let key = format!("bh:{}", super::super::canonical_folder(folder));
    if read_doc(p)["sessions"][sid_key(session)][&key].as_str().map(str::trim) != Some(head.as_str()) {
        mutate(p, session, |s, _| { s.insert(key, json!(head)); s.remove("touched"); s.remove("created"); s.remove("edited"); });
    }
}

pub fn check_growth(folder: &str, session: &str) -> Result<(), String> {
    let path = default_path();
    let touched = touched_files(&path, session);
    if touched.is_empty() { return Ok(()); }
    if let Some(reason) = hive_protocol::rules::bloat_report_scoped(folder, &session_base_head(&path, folder, session), &[], &touched) { return Err(reason); }
    for (key, base) in read_doc(&path)["sessions"][sid_key(session)].as_object().into_iter().flatten() {
        if let (Some(dir), Some(head)) = (key.strip_prefix("bh:"), base.as_str()) {
            if dir != folder {
                if let Some(reason) = hive_protocol::rules::bloat_report_scoped(dir, head, &[], &touched) { return Err(reason); }
            }
        }
    }
    Ok(())
}

pub(crate) fn extract_added_edit_text(e: &Value, tname: &str) -> String {
    if tname == "apply_patch" {
        return e["tool_input"]["command"].as_str().unwrap_or("")
            .lines().filter_map(|l| l.strip_prefix('+').filter(|_| !l.starts_with("+++"))).collect::<Vec<_>>().join("\n");
    }
    let mut parts: Vec<String> = Vec::new();
    for root in [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e] {
        for ed in root["Edits"].as_array().or_else(|| root["edits"].as_array()).into_iter().flatten() {
            if let Some(r) = ed["Replacement"].as_str().or(ed["replacement"].as_str()) { parts.push(r.into()); }
        }
        for k in ["Content", "content", "Replacement", "ReplacementContent", "CodeContent", "new_string", "file_text"] {
            if let Some(s) = root[k].as_str() { parts.push(s.into()); }
        }
    }
    parts.join("\n")
}
