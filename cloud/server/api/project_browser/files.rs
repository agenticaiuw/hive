//! Project directory walker, artifact reconciliation, and `/api/projects/:slug/files`.

use super::git_changes::{collect_git_file_changes, GitChangedFile};
use super::s;
use crate::{hive::Hive, http::Res};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_PROJECT_FILES: usize = 250;
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", ".build", "dist", "__pycache__", ".next"];

fn is_non_repo_pyramid_path(rel: &str) -> bool {
    let low = rel.trim().replace('\\', "/").trim_start_matches('/').to_ascii_lowercase();
    ["api/files/", "var/lib/hive/", "private/var/lib/hive/", "private/var/", "tmp/", "var/folders/"]
        .iter()
        .any(|p| low.starts_with(p))
}

fn file_ext(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((st, e)) if !st.is_empty() && !e.is_empty() => e.to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn fold_slug(raw: &str) -> String {
    raw.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

fn artifact_kind(ext: &str) -> &'static str {
    match ext {
        "mp4" | "mov" | "webm" | "m4v" => "video",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "heic" => "image",
        "mp3" | "wav" | "m4a" | "ogg" | "aac" => "audio",
        "md" | "markdown" | "mdx" | "pdf" | "html" | "htm" | "txt" | "csv" | "json" => "doc",
        _ => "file",
    }
}

pub(super) fn walk_project_files(canon_root: &Path, max_depth: usize, max_dirs: usize, max_entries: usize) -> Vec<(String, String, String, u64, i64)> {
    let (mut queue, mut out, mut visited) = (VecDeque::from([(canon_root.to_path_buf(), 0usize)]), Vec::new(), 0usize);
    while let Some((dir, depth)) = queue.pop_front() {
        if visited >= max_dirs || out.len() >= max_entries { break; }
        visited += 1;
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let (name, path) = (entry.file_name().to_string_lossy().into_owned(), entry.path());
            let Ok(ft) = entry.file_type() else { continue; };
            if ft.is_dir() {
                if depth < max_depth && !SKIP_DIRS.contains(&name.as_str()) { queue.push_back((path, depth + 1)); }
                continue;
            }
            if !ft.is_file() { continue; }
            let Ok(canon) = std::fs::canonicalize(&path) else { continue; };
            let Ok(rel_p) = canon.strip_prefix(canon_root) else { continue; };
            let (abs, rel) = (canon.to_string_lossy().into_owned(), rel_p.to_string_lossy().replace('\\', "/"));
            if rel.is_empty() || rel.starts_with('/') || is_non_repo_pyramid_path(&rel) || crate::api::file_preview::is_blocked_fs_path(&abs) {
                continue;
            }
            let meta = std::fs::metadata(&canon).ok();
            let modified = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            out.push((rel, abs, name, meta.map(|m| m.len()).unwrap_or(0), modified));
        }
    }
    out
}

fn extract_hive_file_refs(text: &str, state_pfx: &str, out: &mut Vec<String>) {
    for pfx in ["/api/files/", "/var/lib/hive/files/", state_pfx].into_iter().filter(|p| !p.is_empty()) {
        let mut rest = text;
        while let Some(pos) = rest.find(pfx) {
            let after = &rest[pos + pfx.len()..];
            let seg: String = after.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
            let clean = seg.trim_end_matches('.');
            if !clean.is_empty() && !clean.starts_with('.') { out.push(clean.into()); }
            rest = &after[seg.len().max(1).min(after.len())..];
        }
    }
}

fn collect_project_artifact_refs(hive: &Hive, slug: &str) -> (HashSet<String>, HashMap<String, (i64, String)>) {
    let (canon, title, path) = crate::hive::project_lead::project_aliases(hive, slug);
    let mut keys: HashSet<String> = [slug, canon.as_str(), title.as_str()].into_iter().filter(|x| !x.trim().is_empty()).map(|x| x.trim().to_ascii_lowercase()).collect();
    if let Some(b) = path.trim_end_matches('/').rsplit('/').next().filter(|x| !x.is_empty()) { keys.insert(b.to_ascii_lowercase()); }
    let folded: HashSet<String> = keys.iter().map(|k| fold_slug(k)).filter(|k| k.len() >= 3).collect();
    let tasks = hive.db.all("select id, coalesce(project,'') as project, coalesce(title,'') as title, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(progress,'') as progress, coalesce(follows_up_id,0) as follows_up_id, coalesce(thread_root_id,0) as thread_root_id, coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=tasks.request_id),0) as parent_task_id from tasks where status!='dropped' order by updated desc, id desc limit 1500", &[]);
    let mut tids: HashSet<i64> = tasks.iter().filter_map(|t| {
        let p = s(&t["project"]).trim().to_ascii_lowercase();
        let (pf, base) = (fold_slug(&p), p.trim_end_matches('/').rsplit('/').next().unwrap_or(""));
        (keys.contains(&p) || keys.contains(base) || (pf.len() >= 3 && folded.contains(&pf))).then(|| t["id"].as_i64().filter(|&n| n > 0)).flatten()
    }).collect();
    for _ in 0..2 {
        let snap = tids.clone();
        for t in &tasks {
            let (id, pid, fid, trid) = (t["id"].as_i64().unwrap_or(0), t["parent_task_id"].as_i64().unwrap_or(0), t["follows_up_id"].as_i64().unwrap_or(0), t["thread_root_id"].as_i64().unwrap_or(0));
            if id > 0 && ((pid > 0 && snap.contains(&pid)) || (fid > 0 && snap.contains(&fid)) || (trid > 0 && snap.contains(&trid))) { tids.insert(id); }
        }
    }
    let (state_pfx, mut refs, mut ref_meta) = (format!("{}/", hive.state.join("files").to_string_lossy().trim_end_matches('/')), HashSet::new(), HashMap::new());
    let mut scan = |txt: &str, tid: i64, ttl: &str| {
        let mut f = Vec::new();
        extract_hive_file_refs(txt, &state_pfx, &mut f);
        for x in f {
            let lk = x.to_ascii_lowercase();
            refs.insert(lk.clone());
            ref_meta.entry(lk).or_insert_with(|| (tid, ttl.to_string()));
        }
    };
    for t in &tasks {
        let tid = t["id"].as_i64().unwrap_or(0);
        if tids.contains(&tid) {
            let ttl = s(&t["title"]);
            for k in ["outcome", "outcome_html", "progress", "title"] { scan(&s(&t[k]), tid, &ttl); }
        }
    }
    if !tids.is_empty() {
        let ids = tids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        for l in hive.db.all(&format!("select task_id, text from log where task_id in ({ids}) and who in ('agent','done','progress','files','tool-item','command') order by id desc limit 600"), &[]) {
            scan(&s(&l["text"]), l["task_id"].as_i64().unwrap_or(0), "");
        }
    }
    (refs, ref_meta)
}

pub(crate) fn list_files_with_disk(hive: &Hive, project_filter: &str) -> Vec<Value> {
    let (fdir, proj) = (hive.state.join("files"), project_filter.trim());
    let (proj_refs, ref_meta) = if !proj.is_empty() { collect_project_artifact_refs(hive, proj) } else { (HashSet::new(), HashMap::new()) };
    let (canon, title, _) = if !proj.is_empty() { crate::hive::project_lead::project_aliases(hive, proj) } else { (String::new(), String::new(), String::new()) };
    let slug_stems: Vec<String> = [proj, canon.as_str(), title.as_str()].into_iter().map(fold_slug).filter(|k| k.len() >= 3).collect();
    let match_file = |id: i64, name: &str, disk: &str| -> Option<(i64, String)> {
        if proj.is_empty() { return Some((0, String::new())); }
        for cand in [id.to_string(), name.to_string(), disk.to_string()] {
            let lk = cand.to_ascii_lowercase();
            if !lk.is_empty() && lk != "0" && proj_refs.contains(&lk) {
                return Some(ref_meta.get(&lk).cloned().unwrap_or((0, String::new())));
            }
        }
        let nf = fold_slug(name);
        slug_stems.iter().any(|st| nf.starts_with(st) || nf.contains(st)).then(|| (0, String::new()))
    };
    let (mut tracked, mut rows) = (HashSet::new(), Vec::<(i64, i64, Value)>::new());
    for r in hive.db.all("select id, name, node, at from files order by id desc limit 500", &[]) {
        let (id, name, node, at) = (r["id"].as_i64().unwrap_or(0), s(&r["name"]), s(&r["node"]), r["at"].as_i64().unwrap_or(0));
        if id <= 0 || name.is_empty() { continue; }
        let disk = format!("{id}-{name}");
        tracked.insert(disk.clone());
        let Some((tid, ttl)) = match_file(id, &name, &disk) else { continue; };
        let meta = std::fs::metadata(fdir.join(&disk)).ok();
        let (size, modified, ext, url) = (meta.as_ref().map(|m| m.len()).unwrap_or(0), meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).filter(|&m| m > 0).unwrap_or(at), file_ext(&name), format!("/api/files/{id}"));
        rows.push((modified, id, json!({ "id": id, "name": name, "node": node, "at": at, "path": url, "url": url, "ext": ext, "kind": artifact_kind(&ext), "size": size, "modified": modified, "task_id": tid, "task_title": ttl, "source": "db" })));
    }
    for ent in std::fs::read_dir(&fdir).into_iter().flatten().flatten() {
        if !ent.file_type().is_ok_and(|ft| ft.is_file()) { continue; }
        let name = ent.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name.starts_with('.') || tracked.contains(&name) || crate::api::file_preview::is_blocked_fs_path(&name) { continue; }
        let Some((tid, ttl)) = match_file(0, &name, &name) else { continue; };
        let meta = ent.metadata().ok();
        let (size, modified, ext, url) = (meta.as_ref().map(|m| m.len()).unwrap_or(0), meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0), file_ext(&name), format!("/api/files/{name}"));
        rows.push((modified, 0, json!({ "id": 0, "name": name, "node": "vm", "at": modified, "path": url, "url": url, "ext": ext, "kind": artifact_kind(&ext), "size": size, "modified": modified, "task_id": tid, "task_title": ttl, "source": "disk" })));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    rows.truncate(500);
    rows.into_iter().map(|(_, _, v)| v).collect()
}

pub(super) fn resolve_project_root(hive: &Hive, slug: &str) -> (Option<PathBuf>, String) {
    let (canon, title, stored) = crate::hive::project_lead::project_aliases(hive, slug);
    for cand in [canon.as_str(), slug] { if let Ok(d) = hive.project_dir(cand) { if d.is_dir() { return (Some(d.clone()), d.to_string_lossy().into_owned()); } } }
    if canon.eq_ignore_ascii_case("hive") || slug.eq_ignore_ascii_case("hive") {
        if let Some(r) = hive.repo.as_deref().filter(|r| r.is_dir()) { return (Some(r.to_path_buf()), r.to_string_lossy().into_owned()); }
    }
    if !stored.is_empty() && Path::new(&stored).is_dir() { return (Some(PathBuf::from(&stored)), stored); }
    for b in [canon.as_str(), title.as_str(), slug].into_iter().map(str::trim).filter(|b| !b.is_empty() && !b.contains('/')) {
        for d in [PathBuf::from(format!("/opt/{b}")), PathBuf::from(format!("/home/ubuntu/{b}"))] {
            if d.is_dir() { return (Some(d.clone()), d.to_string_lossy().into_owned()); }
        }
    }
    (None, stored)
}

pub(crate) fn handle_project_files(hive: &Hive, slug: &str) -> Res {
    let artifacts = list_files_with_disk(hive, slug);
    let (root_opt, base_dir) = resolve_project_root(hive, slug);
    let Some(root) = root_opt else {
        return Res::json(&json!({ "ok": true, "slug": slug, "base_dir": base_dir, "is_git": false, "branch": "", "changed_count": 0, "files": [], "artifacts": artifacts }));
    };
    let canon_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let git_snap = collect_git_file_changes(&root, &canon_root);
    let git_by_path: HashMap<&str, &GitChangedFile> = git_snap.files.iter().map(|c| (c.path.as_str(), c)).collect();
    let changed_count = git_snap.files.len();
    let make_entry = |rel: String, abs: String, name: String, size: u64, modified: i64| -> (u8, usize, i64, String, Value) {
        let ext = file_ext(&name);
        let mut obj = json!({ "path": rel, "abs_path": abs, "name": name, "ext": ext, "size": size, "modified": modified });
        if let Some(gc) = git_by_path.get(rel.as_str()) {
            obj["git_status"] = json!(gc.status);
            obj["added"] = json!(gc.added);
            obj["removed"] = json!(gc.removed);
            if gc.untracked { obj["untracked"] = json!(true); }
        }
        (u8::from(!matches!(ext.as_str(), "md" | "markdown" | "mdx")), rel.matches('/').count(), modified, rel, obj)
    };
    let mut entries: Vec<(u8, usize, i64, String, Value)> = walk_project_files(&canon_root, 5, 900, 1500)
        .into_iter()
        .map(|(rel, abs, name, size, modified)| make_entry(rel, abs, name, size, modified))
        .collect();
    let walked_paths: HashSet<String> = entries.iter().map(|e| e.3.clone()).collect();
    for gc in &git_snap.files {
        if walked_paths.contains(&gc.path) { continue; }
        let full = canon_root.join(&gc.path);
        let abs = std::fs::canonicalize(&full).unwrap_or(full.clone()).to_string_lossy().into_owned();
        let name = Path::new(&gc.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| gc.path.clone());
        let meta = std::fs::metadata(&full).ok();
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
        entries.push(make_entry(gc.path.clone(), abs, name, size, modified));
    }
    let mut newest_idx: Vec<usize> = (0..entries.len()).collect();
    newest_idx.sort_by(|&a, &b| entries[b].2.cmp(&entries[a].2));
    let newest_keep: HashSet<String> = newest_idx.into_iter().take(60).map(|i| entries[i].3.clone()).collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(b.2.cmp(&a.2)).then(a.3.cmp(&b.3)));
    let (mut files, mut seen) = (Vec::with_capacity(MAX_PROJECT_FILES), HashSet::new());
    for e in entries.iter().filter(|e| git_by_path.contains_key(e.3.as_str()))
        .chain(entries.iter().take(MAX_PROJECT_FILES.saturating_sub(60)))
        .chain(entries.iter().filter(|e| newest_keep.contains(&e.3)))
        .chain(entries.iter())
    {
        if files.len() >= MAX_PROJECT_FILES { break; }
        if seen.insert(e.3.clone()) { files.push(e.4.clone()); }
    }
    Res::json(&json!({ "ok": true, "slug": slug, "base_dir": base_dir, "is_git": git_snap.is_git, "branch": git_snap.branch, "changed_count": changed_count, "files": files, "artifacts": artifacts }))
}
