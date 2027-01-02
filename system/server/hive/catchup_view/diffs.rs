//! Edit diff synthesis, live git diff extraction, and per-step diff enrichment.

use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_INLINE_DIFF_BYTES: usize = 16 * 1024;
const MAX_LIVE_DIFF_BYTES: usize = 120 * 1024;

fn cap_diff(mut diff: String, max_bytes: usize) -> String {
    if diff.len() <= max_bytes { return diff; }
    let mut end = max_bytes;
    while end > 0 && !diff.is_char_boundary(end) { end -= 1; }
    diff.truncate(end);
    diff.push_str("\n... (diff truncated)");
    diff
}

pub(crate) fn count_unified_diff_lines(diff: &str) -> (usize, usize) {
    diff.lines().fold((0, 0), |(a, r), l| {
        (a + usize::from(l.starts_with('+') && !l.starts_with("+++")), r + usize::from(l.starts_with('-') && !l.starts_with("---")))
    })
}

fn format_hunk(old_s: &str, new_s: &str, out: &mut String) -> (usize, usize) {
    if old_s.is_empty() && new_s.is_empty() { return (0, 0); }
    let (ol, nl): (Vec<&str>, Vec<&str>) = (old_s.lines().collect(), new_s.lines().collect());
    let mut pre = 0;
    while pre < ol.len() && pre < nl.len() && ol[pre] == nl[pre] { pre += 1; }
    let mut suf = 0;
    while pre + suf < ol.len() && pre + suf < nl.len() && ol[ol.len() - 1 - suf] == nl[nl.len() - 1 - suf] { suf += 1; }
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

fn pick_str<'a>(v: &'a Value, ks: &[&str]) -> &'a str {
    ks.iter().filter_map(|k| v[*k].as_str()).find(|x| !x.is_empty()).unwrap_or("")
}

fn compute_edit_diff_and_counts(path: &str, args: &Value, is_create: bool) -> (String, usize, usize) {
    let exp = pick_str(args, &["diff", "patch", "unified_diff"]);
    if !exp.trim().is_empty() {
        let (da, dr) = count_unified_diff_lines(exp);
        return (
            cap_diff(exp.into(), MAX_INLINE_DIFF_BYTES),
            args["added"].as_u64().map_or(da, |n| if n > 0 { n as usize } else { da }),
            args["removed"].as_u64().map_or(dr, |n| if n > 0 { n as usize } else { dr }),
        );
    }
    let hp = { let p = path.trim().trim_start_matches("./"); if p.is_empty() { "file" } else { p } };
    let (mut hunks, mut ta, mut tr, old_ks, new_ks) = (
        String::new(), 0usize, 0usize,
        &["Target", "old_string", "TargetContent", "old_content"],
        &["Replacement", "new_string", "ReplacementContent", "Content", "content", "new_source"],
    );
    if let Some(arr) = args["Edits"].as_array().or_else(|| args["edits"].as_array()) {
        for e in arr {
            let (da, dr) = format_hunk(pick_str(e, old_ks), pick_str(e, new_ks), &mut hunks);
            ta += da;
            tr += dr;
        }
        return if hunks.is_empty() { (String::new(), 0, 0) } else { (cap_diff(format!("--- a/{hp}\n+++ b/{hp}\n{hunks}"), MAX_INLINE_DIFF_BYTES), ta, tr) };
    }
    let (old_s, new_s) = (pick_str(args, old_ks), pick_str(args, new_ks));
    let (da, dr) = format_hunk(old_s, new_s, &mut hunks);
    if hunks.is_empty() { return (String::new(), da, dr); }
    (cap_diff(format!("--- {}\n+++ b/{hp}\n{hunks}", if is_create && old_s.is_empty() { "/dev/null".into() } else { format!("a/{hp}") }), MAX_INLINE_DIFF_BYTES), da, dr)
}

fn run_git_text(dir: &Path, args: &[&str]) -> Option<String> {
    let mut c = Command::new("git");
    c.args(args).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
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
                let text = String::from_utf8_lossy(&bytes);
                let ls: Vec<&str> = text.lines().collect();
                let mut o = format!("--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1,{} @@\n", ls.len());
                for l in ls { o.push('+'); o.push_str(l); o.push('\n'); }
                o
            }
        } else if let Some(d) = run_git_text(&root, &["diff", "HEAD", "--", &rel]).filter(|d| !d.trim().is_empty()) { d } else {
            let (mut c, u) = (run_git_text(&root, &["diff", "--cached", "--", &rel]).unwrap_or_default(), run_git_text(&root, &["diff", "--", &rel]).unwrap_or_default());
            if !u.trim().is_empty() { if !c.is_empty() && !c.ends_with('\n') { c.push('\n'); } c.push_str(&u); }
            if c.trim().is_empty() { if let Some(sha) = run_git_text(&root, &["log", "-n", "1", "--format=%H", "--", &rel]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) { c = run_git_text(&root, &["show", "--format=", &sha, "--", &rel]).unwrap_or_default(); } }
            c
        };
        if diff.trim().is_empty() { return None; }
        diff = cap_diff(diff, MAX_LIVE_DIFF_BYTES);
        let (a, r) = count_unified_diff_lines(&diff);
        Some((diff, a, r))
    })();
    if let Some(c) = cache { c.insert(ckey, res.clone()); }
    res
}

fn extract_edit_path(obj: &Value, raw_txt: &str) -> String {
    for c in [obj, &obj["arguments"], &obj["args"], &obj["parameters"]] {
        if let Some(p) = ["file_path", "path", "Path", "TargetFile", "notebook_path", "file"].iter().filter_map(|k| c[*k].as_str()).map(str::trim).find(|x| !x.is_empty()) {
            return p.into();
        }
    }
    if let Some(p) = obj["changes"].as_array().and_then(|a| a.first()).and_then(|c| c["path"].as_str()).filter(|x| !x.trim().is_empty()) {
        return p.trim().into();
    }
    let l0 = raw_txt.trim().lines().next().unwrap_or("").trim();
    if let Some(tok) = ["Edited ", "Updated ", "Created ", "Wrote ", "Modified ", "Deleted ", "Moved "].iter().find_map(|p| l0.strip_prefix(p)).and_then(|r| r.split(',').next().unwrap_or(r).trim().split_whitespace().next()).filter(|t| t.contains('/') || t.contains('.')) {
        return tok.into();
    }
    if (l0.starts_with('/') || l0.starts_with("~/")) && !l0.contains(' ') { l0.into() } else { String::new() }
}

pub(crate) fn enrich_step_edit_fields(project_dir: Option<&Path>, step: &mut Value, git_cache: &mut HashMap<String, Option<(String, usize, usize)>>) {
    enrich_step_edit_fields_opt(project_dir, step, git_cache, true);
}

pub(crate) fn enrich_step_edit_fields_opt(project_dir: Option<&Path>, step: &mut Value, git_cache: &mut HashMap<String, Option<(String, usize, usize)>>, allow_git: bool) {
    let (who, raw_txt) = (s(&step["who"]), s(&step["text"]));
    let pv: Option<Value> = raw_txt.trim_start().starts_with('{').then(|| serde_json::from_str(&raw_txt).ok()).flatten();
    let (tool, lbl) = ({ let t = s(&step["tool"]); if !t.is_empty() { t } else { pv.as_ref().map(|v| s(&v["tool"])).unwrap_or_default() } }, { let l = s(&step["label"]); if !l.is_empty() { l } else { pv.as_ref().map(|v| s(&v["label"])).unwrap_or_default() } });
    if !(matches!(who.as_str(), "files" | "edit") || matches!(tool.trim().to_ascii_lowercase().as_str(), "edit_file" | "write_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" | "edit" | "write" | "multiedit" | "notebookedit" | "apply_patch" | "file_change") || ["edited ", "wrote ", "created ", "updated ", "edit_file", "write_file", "replace_file_content", "multi_replace_file_content", "notebookedit"].iter().any(|p| lbl.trim().to_ascii_lowercase().starts_with(p))) {
        return;
    }
    let fp = { let p = extract_edit_path(step, &raw_txt); if !p.is_empty() { p } else { pv.as_ref().map(|v| extract_edit_path(v, &raw_txt)).unwrap_or_default() } };
    if !fp.is_empty() { step["file_path"] = json!(fp); }
    let (mut diff, mut added, mut removed, is_create) = (
        ["diff", "patch", "unified_diff"].iter().map(|k| s(&step[*k])).find(|x| !x.trim().is_empty()).unwrap_or_default(),
        step["added"].as_u64().unwrap_or(0) as usize,
        step["removed"].as_u64().unwrap_or(0) as usize,
        tool.to_ascii_lowercase().starts_with("write") || s(&step["kind"]).eq_ignore_ascii_case("create"),
    );
    for src in [Some(&*step), pv.as_ref(), step.get("arguments"), step.get("args"), step.get("parameters"), pv.as_ref().and_then(|v| v.get("arguments")), pv.as_ref().and_then(|v| v.get("args")), pv.as_ref().and_then(|v| v.get("parameters"))].into_iter().flatten() {
        let (d, a, r) = compute_edit_diff_and_counts(&fp, src, is_create);
        if !d.is_empty() {
            if diff.is_empty() { diff = d; }
            if added == 0 { added = a; }
            if removed == 0 { removed = r; }
            break;
        }
        if (a > 0 || r > 0) && added == 0 && removed == 0 { added = a; removed = r; }
    }
    if diff.trim().is_empty() {
        if let Some(arr) = step["changes"].as_array().or_else(|| pv.as_ref().and_then(|v| v["changes"].as_array())) {
            let (mut parts, mut ca, mut cr) = (Vec::new(), 0usize, 0usize);
            for ch in arr {
                let cp = s(&ch["path"]);
                let (d, a, r) = compute_edit_diff_and_counts(if cp.is_empty() { &fp } else { &cp }, ch, matches!(s(&ch["kind"]).as_str(), "add" | "create"));
                if !d.is_empty() { parts.push(d); }
                ca += ch["added"].as_u64().map_or(a, |n| n as usize);
                cr += ch["removed"].as_u64().map_or(r, |n| n as usize);
            }
            if !parts.is_empty() { diff = cap_diff(parts.join("\n"), MAX_INLINE_DIFF_BYTES); }
            if added == 0 { added = ca; }
            if removed == 0 { removed = cr; }
        }
    }
    if allow_git && diff.trim().is_empty() && !fp.is_empty() {
        if let Some((gd, ga, gr)) = git_diff_for_file(project_dir, &fp, Some(git_cache)) {
            diff = cap_diff(gd, MAX_INLINE_DIFF_BYTES);
            if added == 0 && removed == 0 { added = ga; removed = gr; }
        }
    }
    if !diff.trim().is_empty() && added == 0 && removed == 0 { let (da, dr) = count_unified_diff_lines(&diff); added = da; removed = dr; }
    step["added"] = json!(added);
    step["removed"] = json!(removed);
    if !diff.trim().is_empty() { step["diff"] = json!(diff); }
}
