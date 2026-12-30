//! Project workspace folder assignment, project file browser, project git/recent changes,
//! saved/discovered project links, and embedded HTML proxy with Cursor-style element picker.
use crate::{args, db::now, hive::Hive, http::{Req, Res}, ops::{self, Actor}};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

const MAX_PROJECT_FILES: usize = 250;
const MAX_RECENT_FILES: usize = 30;
const MAX_DIFF_BYTES: usize = 120 * 1024;
const MAX_PROXY_BYTES: u64 = 5 * 1024 * 1024;
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", ".build", "dist", "__pycache__", ".next"];

fn s(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_default() }

fn clean_slug_from(raw: &str, fallback: &str) -> String {
    let cleaned = raw.trim().to_ascii_lowercase().chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>().split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    hive_protocol::short(if cleaned.is_empty() { fallback } else { &cleaned }, 64)
}

fn folder_basename(folder: &str) -> String {
    folder.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()
        .map(str::trim).filter(|x| !x.is_empty()).unwrap_or("project").to_string()
}

/// `POST /api/tasks/:id/assign-folder`
pub(super) fn handle_assign_folder(hive: &Hive, tid: i64, b: &Value) -> Res {
    let raw_folder = s(&b["folder"]).trim().to_string();
    let folder = { let t = raw_folder.trim_end_matches(['/', '\\']); if t.is_empty() && raw_folder == "/" { "/".into() } else { t.to_string() } };
    if folder.is_empty() { return Res::err(400, "Folder path is required."); }
    let Some(task) = hive.db.get("select id, coalesce(agent_id,0) as agent_id from tasks where id=?", args!(tid)) else {
        return Res::err(404, "No such task.");
    };
    let aid = task["agent_id"].as_i64().unwrap_or(0);
    let base = folder_basename(&folder);
    let raw_slug = s(&b["slug"]);
    let slug = clean_slug_from(if raw_slug.trim().is_empty() { &base } else { raw_slug.trim() }, &format!("project-{tid}"));
    let title = base;

    if let Err(e) = ops::upsert_project_full(hive, Actor::owner(), &slug, &title, "", None, (Some(&folder), None)) {
        return Res::err(400, &e);
    }
    if aid > 0 {
        hive.db.run("update projects set lead_agent_id=? where lower(slug)=lower(?) and coalesce(lead_agent_id,0)=0", args!(aid, slug.clone()));
    }
    hive.db.run("update projects set lead_task_id=? where lower(slug)=lower(?) and coalesce(lead_task_id,0)=0", args!(tid, slug.clone()));
    if aid > 0 { hive.db.run("update tasks set project=? where id=? or agent_id=?", args!(slug.clone(), tid, aid)); }
    else { hive.db.run("update tasks set project=? where id=?", args!(slug.clone(), tid)); }
    hive.bump();
    Res::json(&json!({ "ok": true, "slug": slug, "title": title, "path": folder }))
}

fn is_non_repo_pyramid_path(rel: &str) -> bool { let low = rel.trim().replace('\\', "/").trim_start_matches('/').to_ascii_lowercase(); ["api/files/", "var/lib/hive/", "private/var/lib/hive/", "private/var/", "tmp/", "var/folders/"].iter().any(|p| low.starts_with(p)) }
fn file_ext(name: &str) -> String { match name.rsplit_once('.') { Some((st, e)) if !st.is_empty() && !e.is_empty() => e.to_ascii_lowercase(), _ => String::new() } }
fn fold_slug(raw: &str) -> String { raw.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect() }
fn artifact_kind(ext: &str) -> &'static str { match ext { "mp4" | "mov" | "webm" | "m4v" => "video", "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "heic" => "image", "mp3" | "wav" | "m4a" | "ogg" | "aac" => "audio", "md" | "markdown" | "mdx" | "pdf" | "html" | "htm" | "txt" | "csv" | "json" => "doc", _ => "file" } }
fn walk_project_files(canon_root: &Path, max_depth: usize, max_dirs: usize, max_entries: usize) -> Vec<(String, String, String, u64, i64)> {
    let (mut queue, mut out, mut visited) = (VecDeque::from([(canon_root.to_path_buf(), 0usize)]), Vec::new(), 0usize);
    while let Some((dir, depth)) = queue.pop_front() {
        if visited >= max_dirs || out.len() >= max_entries { break; }
        visited += 1;
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let (name, path) = (entry.file_name().to_string_lossy().into_owned(), entry.path());
            let Ok(ft) = entry.file_type() else { continue; };
            if ft.is_dir() { if depth < max_depth && !SKIP_DIRS.contains(&name.as_str()) { queue.push_back((path, depth + 1)); } continue; }
            if !ft.is_file() { continue; }
            let Ok(canon) = std::fs::canonicalize(&path) else { continue; };
            let Ok(rel_p) = canon.strip_prefix(canon_root) else { continue; };
            let (abs, rel) = (canon.to_string_lossy().into_owned(), rel_p.to_string_lossy().replace('\\', "/"));
            if rel.is_empty() || rel.starts_with('/') || is_non_repo_pyramid_path(&rel) || super::file_preview::is_blocked_fs_path(&abs) { continue; }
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
    let mut tids: HashSet<i64> = tasks.iter().filter_map(|t| { let p = s(&t["project"]).trim().to_ascii_lowercase(); let (pf, base) = (fold_slug(&p), p.trim_end_matches('/').rsplit('/').next().unwrap_or("")); (keys.contains(&p) || keys.contains(base) || (pf.len() >= 3 && folded.contains(&pf))).then(|| t["id"].as_i64().filter(|&n| n > 0)).flatten() }).collect();
    for _ in 0..2 { let snap = tids.clone(); for t in &tasks { let (id, pid, fid, trid) = (t["id"].as_i64().unwrap_or(0), t["parent_task_id"].as_i64().unwrap_or(0), t["follows_up_id"].as_i64().unwrap_or(0), t["thread_root_id"].as_i64().unwrap_or(0)); if id > 0 && ((pid > 0 && snap.contains(&pid)) || (fid > 0 && snap.contains(&fid)) || (trid > 0 && snap.contains(&trid))) { tids.insert(id); } } }
    let (state_pfx, mut refs, mut ref_meta) = (format!("{}/", hive.state.join("files").to_string_lossy().trim_end_matches('/')), HashSet::new(), HashMap::new());
    let mut scan = |txt: &str, tid: i64, ttl: &str| { let mut f = Vec::new(); extract_hive_file_refs(txt, &state_pfx, &mut f); for x in f { let lk = x.to_ascii_lowercase(); refs.insert(lk.clone()); ref_meta.entry(lk).or_insert_with(|| (tid, ttl.to_string())); } };
    for t in &tasks { let tid = t["id"].as_i64().unwrap_or(0); if tids.contains(&tid) { let ttl = s(&t["title"]); for k in ["outcome", "outcome_html", "progress", "title"] { scan(&s(&t[k]), tid, &ttl); } } }
    if !tids.is_empty() { let ids = tids.iter().map(i64::to_string).collect::<Vec<_>>().join(","); for l in hive.db.all(&format!("select task_id, text from log where task_id in ({ids}) and who in ('agent','done','progress','files','tool-item','command') order by id desc limit 600"), &[]) { scan(&s(&l["text"]), l["task_id"].as_i64().unwrap_or(0), ""); } }
    (refs, ref_meta)
}
pub(super) fn list_files_with_disk(hive: &Hive, project_filter: &str) -> Vec<Value> {
    let (fdir, proj) = (hive.state.join("files"), project_filter.trim());
    let (proj_refs, ref_meta) = if !proj.is_empty() { collect_project_artifact_refs(hive, proj) } else { (HashSet::new(), HashMap::new()) };
    let (canon, title, _) = if !proj.is_empty() { crate::hive::project_lead::project_aliases(hive, proj) } else { (String::new(), String::new(), String::new()) };
    let slug_stems: Vec<String> = [proj, canon.as_str(), title.as_str()].into_iter().map(fold_slug).filter(|k| k.len() >= 3).collect();
    let match_file = |id: i64, name: &str, disk: &str| -> Option<(i64, String)> {
        if proj.is_empty() { return Some((0, String::new())); }
        for cand in [id.to_string(), name.to_string(), disk.to_string()] { let lk = cand.to_ascii_lowercase(); if !lk.is_empty() && lk != "0" && proj_refs.contains(&lk) { return Some(ref_meta.get(&lk).cloned().unwrap_or((0, String::new()))); } }
        let nf = fold_slug(name); slug_stems.iter().any(|st| nf.starts_with(st) || nf.contains(st)).then(|| (0, String::new()))
    };
    let (mut tracked, mut rows) = (HashSet::new(), Vec::<(i64, i64, Value)>::new());
    for r in hive.db.all("select id, name, node, at from files order by id desc limit 500", &[]) {
        let (id, name, node, at) = (r["id"].as_i64().unwrap_or(0), s(&r["name"]), s(&r["node"]), r["at"].as_i64().unwrap_or(0));
        if id <= 0 || name.is_empty() { continue; }
        let disk = format!("{id}-{name}"); tracked.insert(disk.clone());
        let Some((tid, ttl)) = match_file(id, &name, &disk) else { continue; };
        let meta = std::fs::metadata(fdir.join(&disk)).ok();
        let (size, modified, ext, url) = (meta.as_ref().map(|m| m.len()).unwrap_or(0), meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).filter(|&m| m > 0).unwrap_or(at), file_ext(&name), format!("/api/files/{id}"));
        rows.push((modified, id, json!({ "id": id, "name": name, "node": node, "at": at, "path": url, "url": url, "ext": ext, "kind": artifact_kind(&ext), "size": size, "modified": modified, "task_id": tid, "task_title": ttl, "source": "db" })));
    }
    for ent in std::fs::read_dir(&fdir).into_iter().flatten().flatten() {
        if !ent.file_type().is_ok_and(|ft| ft.is_file()) { continue; }
        let name = ent.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name.starts_with('.') || tracked.contains(&name) || super::file_preview::is_blocked_fs_path(&name) { continue; }
        let Some((tid, ttl)) = match_file(0, &name, &name) else { continue; };
        let meta = ent.metadata().ok();
        let (size, modified, ext, url) = (meta.as_ref().map(|m| m.len()).unwrap_or(0), meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0), file_ext(&name), format!("/api/files/{name}"));
        rows.push((modified, 0, json!({ "id": 0, "name": name, "node": "vm", "at": modified, "path": url, "url": url, "ext": ext, "kind": artifact_kind(&ext), "size": size, "modified": modified, "task_id": tid, "task_title": ttl, "source": "disk" })));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1))); rows.truncate(500);
    rows.into_iter().map(|(_, _, v)| v).collect()
}
fn resolve_project_root(hive: &Hive, slug: &str) -> (Option<PathBuf>, String) {
    let (canon, title, stored) = crate::hive::project_lead::project_aliases(hive, slug);
    for cand in [canon.as_str(), slug] { if let Ok(d) = hive.project_dir(cand) { if d.is_dir() { return (Some(d.clone()), d.to_string_lossy().into_owned()); } } }
    if canon.eq_ignore_ascii_case("hive") || slug.eq_ignore_ascii_case("hive") { if let Some(r) = hive.repo.as_deref().filter(|r| r.is_dir()) { return (Some(r.to_path_buf()), r.to_string_lossy().into_owned()); } }
    if !stored.is_empty() && Path::new(&stored).is_dir() { return (Some(PathBuf::from(&stored)), stored); }
    for b in [canon.as_str(), title.as_str(), slug].into_iter().map(str::trim).filter(|b| !b.is_empty() && !b.contains('/')) { for d in [PathBuf::from(format!("/opt/{b}")), PathBuf::from(format!("/home/ubuntu/{b}"))] { if d.is_dir() { return (Some(d.clone()), d.to_string_lossy().into_owned()); } } }
    (None, stored)
}
pub(super) fn handle_project_files(hive: &Hive, slug: &str) -> Res {
    let artifacts = list_files_with_disk(hive, slug);
    let (root_opt, base_dir) = resolve_project_root(hive, slug);
    let Some(root) = root_opt else { return Res::json(&json!({ "ok": true, "slug": slug, "base_dir": base_dir, "is_git": false, "branch": "", "changed_count": 0, "files": [], "artifacts": artifacts })); };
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
    let mut newest_idx: Vec<usize> = (0..entries.len()).collect(); newest_idx.sort_by(|&a, &b| entries[b].2.cmp(&entries[a].2));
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

fn extract_urls(text: &str, out: &mut Vec<String>) {
    let mut i = 0;
    while i < text.len() {
        let rem = &text[i..];
        let Some(off) = rem.find("https://").into_iter().chain(rem.find("http://")).min() else { break; };
        let start = i + off;
        let mut end = start;
        for (idx, ch) in text[start..].char_indices() {
            if ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | '`' | '[' | ']' | '{' | '}') { break; }
            end = start + idx + ch.len_utf8();
        }
        let mut url = text[start..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')']).to_string();
        while url.ends_with(')') && url.matches('(').count() < url.matches(')').count() { url.pop(); }
        if url.len() > 10 && (url.starts_with("http://") || url.starts_with("https://")) { out.push(url); }
        i = end.max(start + 7);
    }
}

fn extract_hive_routes(text: &str, out: &mut Vec<String>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &text[i..];
        let matched = rest.find("/app/").map(|p| (p, true)).into_iter()
            .chain(rest.find("hive://app/").map(|p| (p, false)))
            .min_by_key(|(p, _)| *p);
        let Some((off, is_slash)) = matched else { break };
        let start = i + off;
        if is_slash && start > 0 && matches!(bytes[start - 1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-' | b'/' | b':') {
            i = start + 5;
            continue;
        }
        let slug_start = start + if is_slash { 5 } else { 11 };
        let mut end = slug_start;
        for (idx, ch) in text[slug_start..].char_indices() {
            if !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')) { break; }
            end = slug_start + idx + ch.len_utf8();
        }
        let slug = text[slug_start..end].trim_end_matches('.');
        if !slug.is_empty() && slug.len() <= 96 { out.push(format!("/app/{slug}")); }
        i = end.max(slug_start + 1);
    }
}

fn url_title_hint(url: &str) -> String {
    if let Some(slug) = url.strip_prefix("/app/") { return format!("App: {}", hive_protocol::short(slug, 64)); }
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    hive_protocol::short(rest.trim_end_matches('/'), 72)
}

fn is_internal_hive_route(url: &str) -> bool {
    let u = url.trim();
    if u.chars().any(|c| c.is_whitespace() || c.is_control()) { return false; }
    if let Some(slug) = u.strip_prefix("/app/") {
        return !slug.is_empty() && !slug.contains("..") && slug.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'));
    }
    if let Some(rest) = u.strip_prefix("/api/tasks/") {
        if let Some(id_s) = rest.strip_suffix("/view") { return id_s.parse::<i64>().is_ok_and(|n| n > 0); }
    }
    false
}

/// `GET /api/projects/:slug/links`
pub(super) fn handle_get_project_links(hive: &Hive, slug: &str) -> Res {
    let saved_rows = hive.db.all("select id, url, title, pinned, created_at, updated_at from project_links where lower(project_slug)=lower(?) order by pinned desc, updated_at desc, id desc", args!(slug));
    let mut saved_urls = HashSet::new();
    let mut saved = Vec::with_capacity(saved_rows.len());
    for r in saved_rows {
        let u = s(&r["url"]);
        saved_urls.insert(u.trim_end_matches('/').to_ascii_lowercase());
        saved.push(json!({ "id": r["id"], "url": u, "title": s(&r["title"]), "pinned": r["pinned"].as_i64().unwrap_or(1) != 0, "created_at": r["created_at"], "updated": r["updated_at"] }));
    }
    let (mut seen_disc, mut discovered) = (HashSet::new(), Vec::new());
    let mut push_disc = |u: String, title: String| {
        if discovered.len() >= 40 { return; }
        let norm = u.trim_end_matches('/').to_ascii_lowercase();
        if saved_urls.contains(&norm) || !seen_disc.insert(norm) { return; }
        discovered.push(json!({ "url": u, "title": if title.is_empty() { url_title_hint(&u) } else { hive_protocol::short(&title, 72) } }));
    };
    let mut raw_urls = Vec::new();
    let mut hive_routes = Vec::new();
    let mut task_views: Vec<(String, String)> = Vec::new();
    for t in hive.db.all("select id, title, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress, length(trim(coalesce(view_html,''))) as vlen from tasks where lower(project)=lower(?) and status!='dropped' order by updated desc, id desc limit 80", args!(slug)) {
        let (title, out, prog) = (s(&t["title"]), s(&t["outcome"]), s(&t["progress"]));
        extract_hive_routes(&out, &mut hive_routes);
        extract_hive_routes(&prog, &mut hive_routes);
        if t["vlen"].as_i64().unwrap_or(0) > 0 {
            let tid = t["id"].as_i64().unwrap_or(0);
            if tid > 0 { task_views.push((format!("/api/tasks/{tid}/view"), title.clone())); }
        }
        extract_urls(&title, &mut raw_urls);
        extract_urls(&out, &mut raw_urls);
        extract_urls(&prog, &mut raw_urls);
    }
    for l in hive.db.all("select text from log where task_id in (select id from tasks where lower(project)=lower(?) order by updated desc limit 40) and who in ('agent','done','progress','owner','needs you','hive') order by id desc limit 200", args!(slug)) {
        let txt = s(&l["text"]);
        extract_hive_routes(&txt, &mut hive_routes);
        extract_urls(&txt, &mut raw_urls);
    }
    for u in raw_urls { push_disc(u, String::new()); }
    for r in hive_routes {
        let slug_part = r.strip_prefix("/app/").unwrap_or("");
        let app_title = hive.db.get("select title from apps where slug=?", args!(slug_part)).map(|row| s(&row["title"])).unwrap_or_default();
        push_disc(r, app_title);
    }
    for (u, title) in task_views { push_disc(u, title); }
    Res::json(&json!({ "ok": true, "slug": slug, "saved": saved, "discovered": discovered }))
}

/// `POST /api/projects/:slug/links`
pub(super) fn handle_post_project_link(hive: &Hive, slug: &str, b: &Value) -> Res {
    let url = s(&b["url"]).trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://") || is_internal_hive_route(&url)) || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Res::err(400, "Link URL must start with http://, https://, /app/, or /api/tasks/:id/view.");
    }
    let slug_clean = slug.trim().to_ascii_lowercase();
    if slug_clean.is_empty() { return Res::err(400, "Missing project slug."); }
    let title = { let t = s(&b["title"]).trim().to_string(); if t.is_empty() { url_title_hint(&url) } else { hive_protocol::short(&t, 160) } };
    let pinned = if b["pinned"].as_bool().unwrap_or(true) { 1i64 } else { 0i64 };
    let ts = now();
    hive.db.run(
        "insert into project_links(project_slug, url, title, pinned, created_at, updated_at) values(?,?,?,?,?,?) on conflict(project_slug, url) do update set title=excluded.title, pinned=excluded.pinned, updated_at=excluded.updated_at",
        args!(slug_clean.clone(), url.clone(), title, pinned, ts, ts),
    );
    let row = hive.db.get("select id, url, title, pinned, updated_at from project_links where project_slug=? and url=?", args!(slug_clean, url)).unwrap_or(json!({}));
    hive.bump();
    Res::json(&json!({ "ok": true, "link": { "id": row["id"], "url": row["url"], "title": row["title"], "pinned": row["pinned"].as_i64().unwrap_or(1) != 0, "updated": row["updated_at"] } }))
}

/// `DELETE /api/projects/:slug/links/:id`
pub(super) fn handle_delete_project_link(hive: &Hive, slug: &str, link_id: i64) -> Res {
    hive.db.run("delete from project_links where id=? and lower(project_slug)=lower(?)", args!(link_id, slug));
    hive.bump();
    Res::json(&json!({ "ok": true }))
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local() || v4.is_unspecified(),
        IpAddr::V6(v6) => {
            let s0 = v6.segments()[0];
            v6.is_unspecified() || (s0 & 0xffc0) == 0xfe80 || (s0 & 0xfe00) == 0xfc00
                || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_link_local() || v4.is_unspecified())
        }
    }
}

fn validate_browser_url(raw: &str) -> Result<String, (u16, &'static str)> {
    let url = raw.trim();
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) { return Err((400, "Invalid URL.")); }
    let (rest, def_port) = if let Some(r) = url.strip_prefix("https://") { (r, 443u16) }
        else if let Some(r) = url.strip_prefix("http://") { (r, 80u16) }
        else { return Err((400, "URL must start with http:// or https://.")); };
    let hostport = rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("");
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let Some((h, tail)) = v6.split_once(']') else { return Err((400, "Malformed IPv6 host.")); };
        (h, tail.strip_prefix(':').and_then(|s| s.parse::<u16>().ok()).unwrap_or(def_port))
    } else if let Some((h, ps)) = hostport.rsplit_once(':') {
        (h, ps.parse::<u16>().unwrap_or(def_port))
    } else { (hostport, def_port) };
    let low = host.trim().to_ascii_lowercase();
    if low.is_empty() { return Err((400, "Missing host in URL.")); }
    if matches!(low.as_str(), "metadata.google.internal" | "metadata.goog" | "instance-data") { return Err((403, "Blocked cloud metadata address.")); }
    if let Ok(ip) = low.parse::<IpAddr>() {
        if is_blocked_ip(ip) { return Err((403, "Blocked cloud metadata or link-local IP.")); }
    } else if let Ok(addrs) = (low.as_str(), port).to_socket_addrs() {
        for addr in addrs { if is_blocked_ip(addr.ip()) { return Err((403, "Blocked cloud metadata or link-local IP.")); } }
    }
    Ok(url.to_string())
}

fn inject_proxy_html(html: &str, final_url: &str) -> String {
    let base_href = final_url.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let url_js = serde_json::to_string(final_url).unwrap_or_else(|_| "\"\"".into()).replace('<', "\\u003c");
    let err_hook = format!(
        r#"<script data-hive-console="1">(()=>{{const U={url_js};const send=m=>{{try{{const s=String(m||'').trim().slice(0,240);if(s)window.parent.postMessage({{type:'hive-console-error',url:U,message:s}},'*');}}catch{{}}}};const oe=console.error;console.error=function(...a){{send(a.map(x=>x&&x.message?x.message:typeof x==='object'?(()=>{{try{{return JSON.stringify(x);}}catch{{return String(x);}}}})():String(x)).join(' '));return oe&&oe.apply(console,a);}};window.addEventListener('error',e=>send(e&&(e.message||(e.error&&e.error.message))||'Script error'));window.addEventListener('unhandledrejection',e=>send(e&&e.reason&&(e.reason.message||String(e.reason))||'Unhandled rejection'));}})();</script>"#
    );
    let picker = format!(
        r#"<script data-hive-picker="1">(()=>{{const PAGE_URL={url_js};let on=false,ov=null,lbl=null,cur=null;const css=el=>{{if(!el||el.nodeType!==1)return'';if(el.id)return'#'+CSS.escape(el.id);const p=[];let c=el;while(c&&c.nodeType===1&&p.length<5){{let s=c.tagName.toLowerCase();const cls=[...c.classList].filter(Boolean).slice(0,2);if(cls.length)s+='.'+cls.map(x=>CSS.escape(x)).join('.');const sib=c.parentElement?[...c.parentElement.children].filter(x=>x.tagName===c.tagName):[];if(sib.length>1)s+=':nth-of-type('+(sib.indexOf(c)+1)+')';p.unshift(s);c=c.parentElement;}}return p.join(' > ');}};const ensure=()=>{{if(ov)return;ov=document.createElement('div');ov.style.cssText='position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #2563eb;background:rgba(37,99,235,0.14);border-radius:3px;display:none;box-sizing:border-box';lbl=document.createElement('div');lbl.style.cssText='position:fixed;pointer-events:none;z-index:2147483647;background:#2563eb;color:#fff;font:600 11px/1.2 ui-monospace,SFMono-Regular,Menlo,monospace;padding:2px 6px;border-radius:3px;display:none;max-width:360px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap';document.documentElement.append(ov,lbl);}};const hide=()=>{{if(ov)ov.style.display='none';if(lbl)lbl.style.display='none';cur=null;}};const show=el=>{{if(!on||!el||el===ov||el===lbl||el===document.documentElement)return;ensure();cur=el;const r=el.getBoundingClientRect();ov.style.cssText+=';display:block;left:'+r.left+'px;top:'+r.top+'px;width:'+r.width+'px;height:'+r.height+'px';const tag=el.tagName.toLowerCase(),id=el.id?'#'+el.id:'',cls=[...el.classList].slice(0,2).map(c=>'.'+c).join('');lbl.textContent='<'+tag+id+cls+'>';lbl.style.display='block';lbl.style.left=Math.max(4,r.left)+'px';lbl.style.top=Math.max(4,r.top-22)+'px';}};window.addEventListener('message',e=>{{if(e.data&&e.data.type==='hive-browser-pick'){{on=!!e.data.enabled;if(!on)hide();}}}},false);document.addEventListener('mousemove',e=>{{if(on)show(e.target);}},true);document.addEventListener('keydown',e=>{{if(on&&e.key==='Escape'){{on=false;hide();}}}},true);document.addEventListener('click',e=>{{if(!on)return;e.preventDefault();e.stopPropagation();e.stopImmediatePropagation();const el=cur||e.target;if(!el||el.nodeType!==1)return;const r=el.getBoundingClientRect();window.parent.postMessage({{type:'hive-element-picked',url:PAGE_URL,tag:el.tagName.toLowerCase(),id:el.id||'',classes:[...el.classList],selector:css(el),text:(el.innerText||el.textContent||'').trim().slice(0,400),html:(el.outerHTML||'').slice(0,1200),rect:{{x:Math.round(r.x),y:Math.round(r.y),w:Math.round(r.width),h:Math.round(r.height)}}}},'*');}},true);}})();</script>"#
    );
    let low = html.to_ascii_lowercase();
    let head_prefix = if low.contains("<base ") || low.contains("<base>") { err_hook } else { format!("<base href=\"{base_href}\">{err_hook}") };
    let mut out = if let Some(hpos) = low.find("<head") {
        if let Some(gt) = html[hpos..].find('>') { let ins = hpos + gt + 1; format!("{}{head_prefix}{}", &html[..ins], &html[ins..]) }
        else { format!("{head_prefix}{html}") }
    } else { format!("{head_prefix}{html}") };
    if let Some(bpos) = out.to_ascii_lowercase().rfind("</body>") { out.insert_str(bpos, &picker); } else { out.push_str(&picker); }
    out
}

/// `GET /api/browser/proxy?url=<encoded>`
pub(super) fn handle_browser_proxy(hive: &Hive, req: &Req) -> Res {
    let raw_url = req.q("url").trim();
    if let Some(slug_raw) = raw_url.strip_prefix("/app/") {
        let slug = slug_raw.split(['?', '#', '/']).next().unwrap_or("").trim();
        let Some(row) = hive.db.get("select html from apps where slug=?", args!(slug)) else { return Res::err(404, "App not found."); };
        return Res::new(200, "text/html; charset=utf-8", inject_proxy_html(&s(&row["html"]), raw_url)).header("Cache-Control", "no-store");
    }
    if let Some(id_s) = raw_url.strip_prefix("/api/tasks/").and_then(|r| r.split('?').next()).and_then(|r| r.strip_suffix("/view")) {
        if let Ok(tid) = id_s.parse::<i64>() {
            let Some(row) = hive.db.get("select agent_id,updated,view_html,view_state from tasks where id=?", args!(tid)) else { return Res::err(404, "Task view not found."); };
            let html = crate::hive::catchup_view::custom_task_view(hive, &row);
            if html.trim().is_empty() { return Res::err(404, "Task has no interactive view."); }
            return Res::new(200, "text/html; charset=utf-8", inject_proxy_html(&html, raw_url)).header("Cache-Control", "no-store");
        }
    }
    let url = match validate_browser_url(raw_url) { Ok(u) => u, Err((code, msg)) => return Res::err(code, msg) };
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
    let resp = match agent.get(&url).set("User-Agent", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) HiveBrowser/1.0").call() {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Res::err(502, &format!("Proxy fetch failed: {e}")),
    };
    let (status, final_url, ctype) = (resp.status(), resp.get_url().to_string(), resp.header("content-type").unwrap_or("text/html; charset=utf-8").to_string());
    let mut body = Vec::new();
    let _ = resp.into_reader().take(MAX_PROXY_BYTES).read_to_end(&mut body);
    if ctype.to_ascii_lowercase().contains("text/html") || ctype.to_ascii_lowercase().contains("application/xhtml") {
        return Res::new(status, "text/html; charset=utf-8", inject_proxy_html(&String::from_utf8_lossy(&body), &final_url)).header("Cache-Control", "no-store");
    }
    Res::new(status, &ctype, body).header("Cache-Control", "no-store")
}

fn run_git_with_timeout(root: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = Command::new("git").current_dir(root).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("git spawn failed: {e}"))?;
    let (so, se, dl) = (child.stdout.take(), child.stderr.take(), Instant::now() + timeout);
    let out_t = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(mut p) = so { let _ = p.read_to_end(&mut v); } v });
    let err_t = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(mut p) = se { let _ = p.read_to_end(&mut v); } v });
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let (stdout, stderr) = (out_t.join().unwrap_or_default(), err_t.join().unwrap_or_default());
                return if st.success() { Ok(String::from_utf8_lossy(&stdout).into_owned()) } else { Err(String::from_utf8_lossy(&stderr).trim().to_string()) };
            }
            Ok(None) if Instant::now() >= dl => { let _ = child.kill(); let _ = child.wait(); return Err("git command timed out.".into()); }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(format!("git wait failed: {e}")),
        }
    }
}

fn validate_safe_rel_path(raw: &str) -> Result<String, (u16, &'static str)> {
    let rel = raw.trim().replace('\\', "/");
    let b = rel.as_bytes();
    if rel.is_empty() || rel.contains('\0') || rel.starts_with('/') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
        return Err((400, "Invalid relative file path."));
    }
    let mut parts = Vec::new();
    for seg in rel.split('/') {
        match seg { "" | "." => {} ".." => return Err((403, "Path traversal outside project root is blocked.")), other => parts.push(other) }
    }
    if parts.is_empty() { return Err((400, "Invalid relative file path.")); }
    let norm = parts.join("/");
    if super::file_preview::is_blocked_fs_path(&norm) { return Err((403, "Access to this sensitive or restricted path is blocked.")); }
    Ok(norm)
}

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return trimmed.to_string(); };
    let (bytes, mut out, mut i) = (inner.as_bytes(), Vec::with_capacity(inner.len()), 0usize);
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'n' => out.push(b'\n'), b'r' => out.push(b'\r'), b't' => out.push(b'\t'), b'\\' => out.push(b'\\'), b'"' => out.push(b'"'),
                b'0'..=b'7' if i + 2 < bytes.len() => if let Some(val) = std::str::from_utf8(&bytes[i..i + 3]).ok().and_then(|o| u8::from_str_radix(o, 8).ok()) { out.push(val); i += 2; } else { out.push(bytes[i]); },
                other => out.push(other),
            }
        } else { out.push(bytes[i]); }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_numstat(output: &str, out: &mut HashMap<String, (u64, u64)>) {
    for line in output.lines() {
        let mut cols = line.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (cols.next(), cols.next(), cols.next()) else { continue };
        let e = out.entry(unquote_git_path(path)).or_insert((0, 0));
        e.0 = e.0.saturating_add(a.parse().unwrap_or(0)); e.1 = e.1.saturating_add(r.parse().unwrap_or(0));
    }
}
fn truncate_diff_utf8(mut diff: String) -> String {
    if diff.len() <= MAX_DIFF_BYTES { return diff; }
    let mut end = MAX_DIFF_BYTES; while end > 0 && !diff.is_char_boundary(end) { end -= 1; }
    diff.truncate(end); diff.push_str("\n... (diff truncated at 120 KB)"); diff
}
fn synthesize_untracked_diff(root: &Path, canon_root: &Path, rel: &str) -> Result<String, (u16, &'static str)> {
    let canon = std::fs::canonicalize(root.join(rel)).map_err(|_| (404, "File not found."))?;
    if !canon.starts_with(canon_root) || super::file_preview::is_blocked_fs_path(&canon.to_string_lossy()) { return Err((403, "Access to this sensitive or restricted path is blocked.")); }
    let mut f = std::fs::File::open(&canon).map_err(|_| (404, "File not found."))?;
    let mut buf = vec![0u8; MAX_DIFF_BYTES.min(64 * 1024)];
    let n = f.read(&mut buf).map_err(|_| (404, "Could not read file."))?; buf.truncate(n);
    if buf.contains(&0) { return Ok(format!("Binary file {rel} (new untracked file)\n")); }
    let text = String::from_utf8_lossy(&buf); let lines: Vec<&str> = text.lines().collect();
    let mut out = format!("--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1,{} @@\n", lines.len());
    for line in lines { out.push('+'); out.push_str(line); out.push('\n'); }
    Ok(truncate_diff_utf8(out))
}

struct GitChangedFile {
    path: String,
    status: &'static str,
    added: u64,
    removed: u64,
    untracked: bool,
}

struct GitChangesSnapshot {
    is_git: bool,
    branch: String,
    has_head: bool,
    files: Vec<GitChangedFile>,
    untracked_set: HashSet<String>,
}

fn count_untracked_text_lines(root: &Path, canon_root: &Path, rel: &str) -> u64 {
    let Ok(canon) = std::fs::canonicalize(root.join(rel)) else { return 0 };
    if !canon.starts_with(canon_root) || super::file_preview::is_blocked_fs_path(&canon.to_string_lossy()) { return 0; }
    let Ok(mut f) = std::fs::File::open(&canon) else { return 0 };
    let mut buf = vec![0u8; 64 * 1024];
    let Ok(n) = f.read(&mut buf) else { return 0 };
    buf.truncate(n);
    if buf.is_empty() || buf.contains(&0) { return 0; }
    String::from_utf8_lossy(&buf).lines().count() as u64
}

fn collect_git_file_changes(root: &Path, canon_root: &Path) -> GitChangesSnapshot {
    if !root.join(".git").exists() {
        return GitChangesSnapshot { is_git: false, branch: String::new(), has_head: false, files: Vec::new(), untracked_set: HashSet::new() };
    }
    let timeout = Duration::from_secs(5);
    let branch = run_git_with_timeout(root, &["rev-parse", "--abbrev-ref", "HEAD"], timeout).map(|s| s.trim().to_string()).unwrap_or_default();
    let status_out = run_git_with_timeout(root, &["status", "--porcelain=v1", "-uall"], timeout).unwrap_or_default();
    let mut numstat: HashMap<String, (u64, u64)> = HashMap::new();
    let has_head = match run_git_with_timeout(root, &["diff", "--numstat", "HEAD"], timeout) {
        Ok(out) => { parse_numstat(&out, &mut numstat); true }
        Err(_) => { for a in [&["diff", "--cached", "--numstat"][..], &["diff", "--numstat"][..]] { if let Ok(o) = run_git_with_timeout(root, a, timeout) { parse_numstat(&o, &mut numstat); } } false }
    };
    let (mut files, mut untracked_set) = (Vec::new(), HashSet::new());
    for line in status_out.lines().filter(|l| l.len() >= 4) {
        let (xy, raw_path) = (&line[..2], &line[3..]);
        let rel = unquote_git_path(raw_path.split_once(" -> ").map_or(raw_path, |(_, n)| n));
        if super::file_preview::is_blocked_fs_path(&rel) { continue; }
        let untracked = xy == "??";
        if untracked { untracked_set.insert(rel.clone()); }
        let status = match xy { "??" => "untracked", s if s.contains('U') || s == "AA" || s == "DD" => "conflicted", s if s.contains('D') => "deleted", s if s.contains('R') => "renamed", s if s.contains('A') => "added", _ => "modified" };
        let (mut added, removed) = numstat.get(&rel).copied().unwrap_or((0, 0));
        if untracked && added == 0 && removed == 0 {
            added = count_untracked_text_lines(root, canon_root, &rel);
        }
        files.push(GitChangedFile { path: rel, status, added, removed, untracked });
    }
    GitChangesSnapshot { is_git: true, branch, has_head, files, untracked_set }
}

pub(super) fn working_tree_diff_for_file(base_dir: Option<&Path>, raw_path: &str) -> Option<(String, usize, usize)> {
    let clean = raw_path.trim();
    if clean.is_empty() || clean.starts_with("/api/files/") || clean.contains('\0') { return None; }
    let p = Path::new(clean);
    let probe = if p.is_absolute() {
        let mut cur = p;
        loop { if cur.is_dir() { break Some(cur.to_path_buf()); } cur = cur.parent()?; }
    } else {
        base_dir.filter(|d| d.is_dir()).map(Path::to_path_buf)
    }?;
    let timeout = Duration::from_secs(5);
    let root_raw = run_git_with_timeout(&probe, &["rev-parse", "--show-toplevel"], timeout).ok()?;
    let root = std::fs::canonicalize(root_raw.trim()).unwrap_or_else(|_| PathBuf::from(root_raw.trim()));
    let rel = if p.is_absolute() {
        std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).strip_prefix(&root).ok()?.to_string_lossy().replace('\\', "/")
    } else {
        clean.trim_start_matches("./").replace('\\', "/")
    };
    if rel.is_empty() || rel.contains("..") || super::file_preview::is_blocked_fs_path(&rel) { return None; }
    let status = run_git_with_timeout(&root, &["status", "--porcelain=v1", "--", &rel], timeout).unwrap_or_default();
    let diff = if status.lines().any(|l| l.starts_with("?? ")) {
        synthesize_untracked_diff(&root, &root, &rel).ok()?
    } else if let Ok(d) = run_git_with_timeout(&root, &["diff", "HEAD", "--", &rel], timeout) {
        truncate_diff_utf8(d)
    } else {
        let mut combined = run_git_with_timeout(&root, &["diff", "--cached", "--", &rel], timeout).unwrap_or_default();
        let unstaged = run_git_with_timeout(&root, &["diff", "--", &rel], timeout).unwrap_or_default();
        if !unstaged.trim().is_empty() { if !combined.is_empty() && !combined.ends_with('\n') { combined.push('\n'); } combined.push_str(&unstaged); }
        truncate_diff_utf8(combined)
    };
    if diff.trim().is_empty() { return None; }
    let (added, removed) = crate::hive::catchup_view::count_unified_diff_lines(&diff);
    Some((diff, added, removed))
}

/// `GET /api/projects/:slug/changes`
pub(super) fn handle_project_changes(hive: &Hive, slug: &str, req: &Req) -> Res {
    let (root_opt, _) = resolve_project_root(hive, slug);
    let Some(root) = root_opt else {
        return Res::json(&json!({ "ok": true, "slug": slug, "is_git": false, "branch": "", "files": [] }));
    };
    let canon_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    if !root.join(".git").exists() {
        let mut recent: Vec<(i64, String, u64)> = walk_project_files(&canon_root, 3, 600, 1000).into_iter().map(|(rel, _, _, size, modified)| (modified, rel, size)).collect();
        recent.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        recent.truncate(MAX_RECENT_FILES);
        let files: Vec<Value> = recent.into_iter().map(|(modified_ms, path, size)| json!({ "path": path, "modified_ms": modified_ms, "size": size })).collect();
        return Res::json(&json!({ "ok": true, "slug": slug, "is_git": false, "branch": "", "files": files }));
    }

    let timeout = Duration::from_secs(5);
    let snap = collect_git_file_changes(&root, &canon_root);
    let files: Vec<Value> = snap.files.iter().map(|f| json!({ "path": f.path, "status": f.status, "added": f.added, "removed": f.removed, "untracked": f.untracked })).collect();
    let req_file = req.q("file").trim();
    if req_file.is_empty() { return Res::json(&json!({ "ok": true, "slug": slug, "is_git": true, "branch": snap.branch, "files": files })); }
    let rel = match validate_safe_rel_path(req_file) { Ok(r) => r, Err((code, msg)) => return Res::err(code, msg) };
    if let Ok(canon) = std::fs::canonicalize(root.join(&rel)) { if !canon.starts_with(&canon_root) || super::file_preview::is_blocked_fs_path(&canon.to_string_lossy()) { return Res::err(403, "Access to this sensitive or restricted path is blocked."); } }
    let diff = if snap.untracked_set.contains(&rel) {
        match synthesize_untracked_diff(&root, &canon_root, &rel) { Ok(d) => d, Err((code, msg)) => return Res::err(code, msg) }
    } else if snap.has_head {
        truncate_diff_utf8(run_git_with_timeout(&root, &["diff", "HEAD", "--", &rel], timeout).unwrap_or_default())
    } else {
        let mut combined = run_git_with_timeout(&root, &["diff", "--cached", "--", &rel], timeout).unwrap_or_default();
        let unstaged = run_git_with_timeout(&root, &["diff", "--", &rel], timeout).unwrap_or_default();
        if !unstaged.is_empty() { if !combined.is_empty() && !combined.ends_with('\n') { combined.push('\n'); } combined.push_str(&unstaged); }
        truncate_diff_utf8(combined)
    };
    Res::json(&json!({ "ok": true, "slug": slug, "is_git": true, "branch": snap.branch, "files": files, "diff": diff }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{handle as api_handle, new_token};
    use std::sync::Arc;

    fn mk_hive(tag: &str) -> (Arc<Hive>, PathBuf) {
        let state = std::env::temp_dir().join(format!("hive-pb-{tag}-{}-{}", std::process::id(), crate::api::random(4)));
        std::fs::create_dir_all(&state).unwrap();
        (Hive::new(crate::db::Db::open(":memory:"), state.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), "http://127.0.0.1:8790".into()), state)
    }

    fn req(method: &str, path: &str, query: &[(&str, &str)], auth: &str, body: Value) -> Req {
        Req {
            method: method.into(), path: path.into(),
            query: query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            headers: vec![("authorization".into(), auth.into()), ("content-type".into(), "application/json".into())].into_iter().collect(),
            body: if body.is_null() { vec![] } else { body.to_string().into_bytes() },
            peer: "127.0.0.1".into(),
        }
    }

    #[test]
    fn assign_folder_enriches_projects_and_rebinds_agent_tasks() {
        let (hive, state) = mk_hive("assign");
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w1','idle',1,1)", &[]);
        let t1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated) values(0,'','T1','q','open',?,1,1)", args!(aid));
        let t2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated) values(0,'','T2','q','open',?,1,1)", args!(aid));
        let res = api_handle(&hive, req("POST", &format!("/api/tasks/{t1}/assign-folder"), &[], &auth, json!({"folder": "/Users/you/My Research"})));
        assert_eq!(res.status, 200);
        let j: Value = serde_json::from_slice(&res.body).unwrap();
        assert_eq!((j["ok"].as_bool(), j["slug"].as_str(), j["title"].as_str(), j["path"].as_str()), (Some(true), Some("my-research"), Some("My Research"), Some("/Users/you/My Research")));
        assert_eq!(s(&hive.db.get("select project from tasks where id=?", args!(t2)).unwrap()["project"]), "my-research");
        let projs = ops::list_projects(&hive);
        let p = projs.iter().find(|p| s(&p["slug"]) == "my-research").unwrap();
        assert_eq!((p["has_folder"].as_bool(), p["lead_agent_id"].as_i64(), p["lead_task_id"].as_i64()), (Some(true), Some(aid), Some(t1)));
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn project_files_and_links_endpoints_sort_filter_and_discover() {
        let (hive, state) = mk_hive("files-links");
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let pdir = state.join("work").join("demo");
        std::fs::create_dir_all(pdir.join("sub")).unwrap();
        std::fs::create_dir_all(pdir.join(".git")).unwrap();
        std::fs::write(pdir.join("README.md"), "# Hi").unwrap();
        std::fs::write(pdir.join("main.rs"), "fn main() {}").unwrap();
        std::fs::write(pdir.join(".env"), "SECRET=1").unwrap();
        std::fs::write(pdir.join(".git").join("HEAD"), "ref: refs/heads/main").unwrap();
        std::fs::write(pdir.join("sub").join("notes.md"), "notes").unwrap();

        let rf = api_handle(&hive, req("GET", "/api/projects/demo/files", &[], &auth, Value::Null));
        assert_eq!(rf.status, 200);
        let paths: Vec<String> = serde_json::from_slice::<Value>(&rf.body).unwrap()["files"].as_array().unwrap().iter().map(|f| s(&f["path"])).collect();
        assert_eq!(paths.first().map(String::as_str), Some("README.md"));
        assert!(!paths.iter().any(|p| p.contains(".env") || p.contains(".git")));

        hive.db.run("insert into tasks(request_id,project,title,quote,status,outcome,view_html,at,updated) values(0,'demo','Check https://example.com/docs','q','done','See https://rust-lang.org and /app/demo-app.','<div>dashboard</div>',1,1)", &[]);
        let post = api_handle(&hive, req("POST", "/api/projects/demo/links", &[], &auth, json!({"url":"https://example.com/docs","title":"Docs"})));
        assert_eq!(post.status, 200);
        let lid = serde_json::from_slice::<Value>(&post.body).unwrap()["link"]["id"].as_i64().unwrap();
        let jl: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/demo/links", &[], &auth, Value::Null)).body).unwrap();
        assert_eq!(jl["saved"].as_array().unwrap().len(), 1);
        let disc_urls: Vec<String> = jl["discovered"].as_array().unwrap().iter().map(|d| s(&d["url"])).collect();
        let ext_pos = disc_urls.iter().position(|u| u == "https://rust-lang.org").unwrap();
        let app_pos = disc_urls.iter().position(|u| u == "/app/demo-app").unwrap();
        let view_pos = disc_urls.iter().position(|u| u.starts_with("/api/tasks/") && u.ends_with("/view")).unwrap();
        assert!(ext_pos < view_pos && app_pos < view_pos, "real URLs and /app/ routes must precede /api/tasks/:id/view: {disc_urls:?}");
        assert!(!disc_urls.iter().any(|u| u.contains("example.com/docs")));
        assert_eq!(api_handle(&hive, req("DELETE", &format!("/api/projects/demo/links/{lid}"), &[], &auth, Value::Null)).status, 200);
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn browser_proxy_blocks_metadata_and_injects_picker() {
        assert_eq!(validate_browser_url("http://169.254.169.254/latest/meta-data").unwrap_err().0, 403);
        assert_eq!(validate_browser_url("http://[fd00:ec2::254]/").unwrap_err().0, 403);
        assert_eq!(validate_browser_url("http://[fe80::1]/").unwrap_err().0, 403);
        assert_eq!(validate_browser_url("ftp://example.com").unwrap_err().0, 400);
        assert!(validate_browser_url("http://127.0.0.1:8790/").is_ok());

        let out = inject_proxy_html("<html><head><title>X</title></head><body><h1>Hi</h1></body></html>", "https://example.com/a");
        assert!(out.contains("<base href=\"https://example.com/a\">") && out.contains("hive-browser-pick") && out.contains("hive-element-picked"));
        assert!(out.contains("data-hive-console=\"1\"") && out.contains("hive-console-error") && out.contains("unhandledrejection"));
        let out_with_base = inject_proxy_html("<html><head><base href=\"https://other.test/\"></head><body></body></html>", "https://example.com/a");
        assert!(out_with_base.contains("hive-console-error") && out_with_base.matches("<base ").count() == 1);
    }

    #[test]
    fn project_changes_handles_non_git_and_git_repos_with_diff_and_traversal_block() {
        let (hive, state) = mk_hive("changes");
        let auth = format!("Bearer {}", new_token(&hive, "test"));

        // Non-git directory returns recently changed safe files
        let ng_dir = state.join("work").join("notes");
        std::fs::create_dir_all(&ng_dir).unwrap();
        std::fs::write(ng_dir.join("doc.md"), "# Notes").unwrap();
        std::fs::write(ng_dir.join(".env"), "SECRET=1").unwrap();
        let ng_res = api_handle(&hive, req("GET", "/api/projects/notes/changes", &[], &auth, Value::Null));
        assert_eq!(ng_res.status, 200);
        let ng_j: Value = serde_json::from_slice(&ng_res.body).unwrap();
        assert_eq!((ng_j["ok"].as_bool(), ng_j["is_git"].as_bool()), (Some(true), Some(false)));
        let ng_files = ng_j["files"].as_array().unwrap();
        assert_eq!(ng_files.len(), 1);
        assert_eq!(s(&ng_files[0]["path"]), "doc.md");
        assert!(ng_files[0]["modified_ms"].as_i64().unwrap_or(0) > 0);

        // Git repo returns branch, tracked numstat, untracked synthesized diff, and blocks traversal
        let git_dir = state.join("work").join("repo");
        std::fs::create_dir_all(&git_dir).unwrap();
        assert!(Command::new("git").current_dir(&git_dir).args(["init", "-b", "main"]).status().unwrap().success());
        let _ = Command::new("git").current_dir(&git_dir).args(["config", "user.email", "test@example.com"]).status();
        let _ = Command::new("git").current_dir(&git_dir).args(["config", "user.name", "Test"]).status();
        std::fs::write(git_dir.join("app.rs"), "fn main() {\n}\n").unwrap();
        assert!(Command::new("git").current_dir(&git_dir).args(["add", "app.rs"]).status().unwrap().success());
        assert!(Command::new("git").current_dir(&git_dir).args(["commit", "-m", "init"]).status().unwrap().success());
        std::fs::write(git_dir.join("app.rs"), "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
        std::fs::write(git_dir.join("new.txt"), "hello\nworld\n").unwrap();

        let gr = api_handle(&hive, req("GET", "/api/projects/repo/changes", &[], &auth, Value::Null));
        assert_eq!(gr.status, 200);
        let gj: Value = serde_json::from_slice(&gr.body).unwrap();
        assert_eq!((gj["ok"].as_bool(), gj["is_git"].as_bool(), gj["branch"].as_str()), (Some(true), Some(true), Some("main")));
        let gfiles = gj["files"].as_array().unwrap();
        let app_row = gfiles.iter().find(|f| s(&f["path"]) == "app.rs").unwrap();
        assert_eq!((s(&app_row["status"]).as_str(), app_row["added"].as_u64(), app_row["untracked"].as_bool()), ("modified", Some(1), Some(false)));
        let new_row = gfiles.iter().find(|f| s(&f["path"]) == "new.txt").unwrap();
        assert_eq!((s(&new_row["status"]).as_str(), new_row["untracked"].as_bool()), ("untracked", Some(true)));

        let diff_mod: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/repo/changes", &[("file", "app.rs")], &auth, Value::Null)).body).unwrap();
        assert!(s(&diff_mod["diff"]).contains("+    println!(\"hi\");"));

        let diff_new: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/repo/changes", &[("file", "new.txt")], &auth, Value::Null)).body).unwrap();
        assert!(s(&diff_new["diff"]).contains("+hello\n+world\n"));

        // GET /api/projects/:slug/files annotates uncommitted git changes directly on project files
        let pf_res = api_handle(&hive, req("GET", "/api/projects/repo/files", &[], &auth, Value::Null));
        assert_eq!(pf_res.status, 200);
        let pf_j: Value = serde_json::from_slice(&pf_res.body).unwrap();
        assert_eq!((pf_j["is_git"].as_bool(), pf_j["branch"].as_str(), pf_j["changed_count"].as_u64()), (Some(true), Some("main"), Some(2)));
        let pf_files = pf_j["files"].as_array().unwrap();
        let pf_app = pf_files.iter().find(|f| s(&f["path"]) == "app.rs").unwrap();
        assert_eq!((s(&pf_app["git_status"]).as_str(), pf_app["added"].as_u64()), ("modified", Some(1)));
        let pf_new = pf_files.iter().find(|f| s(&f["path"]) == "new.txt").unwrap();
        assert_eq!((s(&pf_new["git_status"]).as_str(), pf_new["added"].as_u64(), pf_new["untracked"].as_bool()), ("untracked", Some(2), Some(true)));

        let trav = api_handle(&hive, req("GET", "/api/projects/repo/changes", &[("file", "../notes/doc.md")], &auth, Value::Null));
        assert_eq!(trav.status, 403);

        // `machine_browser_available` is removed from project links JSON
        let links: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/repo/links", &[], &auth, Value::Null)).body).unwrap();
        assert!(links.get("machine_browser_available").is_none());

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn project_files_and_api_files_reconcile_direct_disk_artifacts_and_block_pyramid_paths() {
        let (hive, state) = mk_hive("disk-artifacts");
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let pdir = state.join("work").join("sample-proj");
        std::fs::create_dir_all(pdir.join("var/lib/hive/files")).unwrap();
        std::fs::create_dir_all(pdir.join("src/nested/deep")).unwrap();
        std::fs::write(pdir.join("README.md"), "# SampleProj").unwrap();
        std::fs::write(pdir.join("src/nested/deep/app.ts"), "export const x = 1;").unwrap();
        std::fs::write(pdir.join("var/lib/hive/files/fake-pyramid.mp4"), "nope").unwrap();

        let fdir = state.join("files");
        std::fs::create_dir_all(&fdir).unwrap();
        let old_fid = hive.db.run("insert into files(at,name,node) values(1000,'sample-proj-demo.mp4','vm')", &[]);
        std::fs::write(fdir.join(format!("{old_fid}-sample-proj-demo.mp4")), b"old").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(fdir.join("sample-proj-demo-v3.7.mp4"), b"new-direct-video").unwrap();
        std::fs::write(fdir.join("sub-render.png"), b"png-data").unwrap();
        std::fs::write(fdir.join("other-project.mp4"), b"other").unwrap();

        let root_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,outcome,at,updated) values(0,'sample-proj','Demo video','q','done','Old /api/files/1',1000,1000)", &[]);
        let _fu_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,follows_up_id,outcome,at,updated) values(0,'','Subagent render','q','done',?,'Saved /var/lib/hive/files/sub-render.png',2000,2000)", args!(root_t));

        let pf: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/sample-proj/files", &[], &auth, Value::Null)).body).unwrap();
        let repo_paths: Vec<String> = pf["files"].as_array().unwrap().iter().map(|f| s(&f["path"])).collect();
        assert!(repo_paths.contains(&"README.md".to_string()) && repo_paths.contains(&"src/nested/deep/app.ts".to_string()));
        assert!(!repo_paths.iter().any(|p| p.contains("var/lib/hive") || p.starts_with('/')), "pyramid leaked: {repo_paths:?}");

        let arts = pf["artifacts"].as_array().unwrap();
        assert!(arts.iter().any(|a| s(&a["name"]) == "sample-proj-demo-v3.7.mp4" && s(&a["url"]) == "/api/files/sample-proj-demo-v3.7.mp4" && s(&a["source"]) == "disk"));
        assert!(arts.iter().any(|a| s(&a["name"]) == "sub-render.png" && s(&a["url"]) == "/api/files/sub-render.png"));
        assert!(!arts.iter().any(|a| s(&a["name"]) == "other-project.mp4"));
        assert!(arts.iter().all(|a| !s(&a["path"]).contains("/var/lib/hive/")));
        let v37_pos = arts.iter().position(|a| s(&a["name"]) == "sample-proj-demo-v3.7.mp4").unwrap();
        let old_pos = arts.iter().position(|a| s(&a["name"]) == "sample-proj-demo.mp4").unwrap();
        assert!(v37_pos < old_pos, "newest direct disk video must sort ahead of older DB video: {arts:?}");

        let all_files: Vec<Value> = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/files", &[], &auth, Value::Null)).body).unwrap();
        assert!(all_files.iter().any(|f| s(&f["name"]) == "sample-proj-demo-v3.7.mp4" && s(&f["url"]) == "/api/files/sample-proj-demo-v3.7.mp4"));
        let proj_files: Vec<Value> = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/files", &[("project", "sample-proj")], &auth, Value::Null)).body).unwrap();
        assert!(!proj_files.iter().any(|f| s(&f["name"]) == "other-project.mp4"));

        std::fs::remove_dir_all(state).ok();
    }
}
