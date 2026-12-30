use super::parse::{file_name_of, is_windows_drive_path};
use super::security::{check_security, err_with_path, expand_local_path, is_blocked_fs_path, join_root_rel, normalize_safe_relative};
use crate::{args, hive::Hive, http::Res};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

pub(super) enum ResolvedFile {
    Local { disk_path: PathBuf, name: String, source: &'static str },
    Remote { bytes: Vec<u8>, name: String, source: String },
}

pub(super) fn s(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_default()
}

fn try_remote_file(hive: &Hive, clean_path: &str) -> Option<ResolvedFile> {
    let target_kind = if is_windows_drive_path(clean_path) { "windows" } else { "mac" };
    let nodes = hive.db.all(
        "select id, kind, coalesce(display_name, name) as name, seen, tools from nodes order by seen desc",
        &[],
    );
    let node = nodes
        .iter()
        .find(|n| crate::hive::node_online(n) && s(&n["kind"]).eq_ignore_ascii_case(target_kind))?;
    let kind = s(&node["kind"]).to_ascii_lowercase();
    let tool = format!("{kind}_get_file");
    let res = hive.call_node(node, &tool, &json!({ "path": clean_path }), 0, 8).ok()?;
    if !res["error"].is_null() {
        return None;
    }
    let bytes = res["data"].as_str().and_then(hive_protocol::b64::decode)?;
    let name = res["name"]
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .unwrap_or_else(|| file_name_of(clean_path));
    Some(ResolvedFile::Remote { bytes, name, source: kind })
}

fn try_local_under_root(root: &Path, norm_rel: &str) -> Result<Option<(ResolvedFile, String)>, Res> {
    if !root.is_dir() { return Ok(None); }
    let joined_str = join_root_rel(&root.to_string_lossy(), norm_rel);
    if let Err((st, msg)) = check_security(&joined_str) {
        return Err(err_with_path(st, msg, norm_rel));
    }
    let cand = root.join(norm_rel);
    if cand.exists() {
        let Ok(canon_root) = std::fs::canonicalize(root) else { return Ok(None); };
        let Ok(canon_cand) = std::fs::canonicalize(&cand) else { return Ok(None); };
        if !canon_cand.starts_with(&canon_root) || is_blocked_fs_path(&canon_cand.to_string_lossy()) {
            return Err(err_with_path(403, "Access to this sensitive or restricted path is blocked.", norm_rel));
        }
        if canon_cand.is_file() {
            let abs = canon_cand.to_string_lossy().into_owned();
            return Ok(Some((ResolvedFile::Local { disk_path: canon_cand, name: file_name_of(&abs), source: "server" }, abs)));
        }
    }
    Ok(None)
}

fn try_shallow_bare_lookup(root: &Path, filename: &str) -> Result<Option<(ResolvedFile, String)>, Res> {
    if filename.contains('/') || !root.is_dir() { return Ok(None); }
    let Ok(canon_root) = std::fs::canonicalize(root) else { return Ok(None); };
    let mut queue = VecDeque::from([(root.to_path_buf(), 0usize)]);
    let mut visited_dirs = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        if visited_dirs >= 400 { break; }
        visited_dirs += 1;
        let Ok(rd) = std::fs::read_dir(&dir) else { continue; };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let ename = entry.file_name();
            let ename_s = ename.to_string_lossy();
            let Ok(ft) = entry.file_type() else { continue; };
            let path = entry.path();
            if ft.is_dir() {
                if depth < 3 && !matches!(ename_s.as_ref(), ".git" | "target" | "node_modules" | ".build") {
                    queue.push_back((path, depth + 1));
                }
            } else if ename_s == filename {
                let Ok(canon_cand) = std::fs::canonicalize(&path) else { continue; };
                if !canon_cand.starts_with(&canon_root) || is_blocked_fs_path(&canon_cand.to_string_lossy()) {
                    return Err(err_with_path(403, "Access to this sensitive or restricted path is blocked.", filename));
                }
                if canon_cand.is_file() {
                    let abs = canon_cand.to_string_lossy().into_owned();
                    return Ok(Some((ResolvedFile::Local { disk_path: canon_cand, name: filename.to_string(), source: "server" }, abs)));
                }
            }
        }
    }
    Ok(None)
}

pub(super) fn resolve_relative_file(hive: &Hive, rel: &str, base_dir: &str, project: &str) -> Result<(ResolvedFile, String), Res> {
    let norm_rel = match normalize_safe_relative(rel) {
        Ok(r) => r,
        Err((st, msg)) => return Err(err_with_path(st, msg, rel)),
    };
    if !base_dir.is_empty() && (base_dir.starts_with('/') || base_dir.starts_with("~/") || is_windows_drive_path(base_dir)) {
        if let Err((st, msg)) = check_security(base_dir) {
            return Err(err_with_path(st, msg, base_dir));
        }
        let local_base = expand_local_path(base_dir);
        if let Some(found) = try_local_under_root(&local_base, &norm_rel)? { return Ok(found); }
        let remote_joined = join_root_rel(base_dir, &norm_rel);
        if let Err((st, msg)) = check_security(&remote_joined) {
            return Err(err_with_path(st, msg, rel));
        }
        if let Some(rf) = try_remote_file(hive, &remote_joined) { return Ok((rf, remote_joined)); }
    }
    if !project.is_empty() {
        let mut local_roots: Vec<PathBuf> = Vec::new();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut push_local = |p: PathBuf| { if p.is_dir() && seen.insert(p.clone()) { local_roots.push(p); } };
        if let Ok(d) = hive.project_dir(project) { push_local(d); }
        if project.eq_ignore_ascii_case("hive") {
            if let Some(repo) = hive.repo.clone() { push_local(repo); }
        }
        let db_path = hive.db.get("select path from projects where lower(slug)=lower(?)", args!(project)).map(|r| s(&r["path"]).trim().to_string()).unwrap_or_default();
        if !db_path.is_empty() { push_local(expand_local_path(&db_path)); }

        let is_bare = !norm_rel.contains('/');
        for root in &local_roots {
            if let Some(found) = try_local_under_root(root, &norm_rel)? { return Ok(found); }
            if is_bare {
                if let Some(found) = try_shallow_bare_lookup(root, &norm_rel)? { return Ok(found); }
            }
        }
        if !db_path.is_empty() {
            let remote_joined = join_root_rel(&db_path, &norm_rel);
            if let Err((st, msg)) = check_security(&remote_joined) {
                return Err(err_with_path(st, msg, rel));
            }
            if let Some(rf) = try_remote_file(hive, &remote_joined) { return Ok((rf, remote_joined)); }
        }
    }
    Err(err_with_path(404, "File not found on Hive server or connected devices.", rel))
}

pub(super) fn resolve_file(hive: &Hive, clean_path: &str) -> Result<ResolvedFile, Res> {
    if let Some(rest) = clean_path.strip_prefix("/api/files/") {
        let fid = rest.rsplit('/').next().unwrap_or("");
        let files_dir = hive.state.join("files");
        let resolved = if let Some(id) = fid.parse::<i64>().ok().filter(|&n| n > 0) {
            hive.db.get("select name from files where id=?", args!(id)).and_then(|row| {
                let fname = s(&row["name"]);
                if fname.is_empty() || fname.contains(['/', '\\']) || fname.contains("..") { return None; }
                let disk_path = files_dir.join(format!("{id}-{fname}"));
                disk_path.is_file().then_some((disk_path, fname))
            })
        } else { None }.or_else(|| {
            let direct = files_dir.join(fid);
            direct.is_file().then(|| (direct, fid.to_string()))
        });
        let Some((disk_path, name)) = resolved else {
            return Err(err_with_path(404, "File not found on Hive server or connected devices.", clean_path));
        };
        if let (Ok(canon_dir), Ok(canon_file)) = (std::fs::canonicalize(&files_dir), std::fs::canonicalize(&disk_path)) {
            if !canon_file.starts_with(&canon_dir) || is_blocked_fs_path(&canon_file.to_string_lossy()) {
                return Err(err_with_path(403, "Access to this sensitive or restricted path is blocked.", clean_path));
            }
        }
        return Ok(ResolvedFile::Local { disk_path, name, source: "files" });
    }
    let local_path = expand_local_path(clean_path);
    if local_path.exists() {
        if let Ok(canon) = std::fs::canonicalize(&local_path) {
            if is_blocked_fs_path(&canon.to_string_lossy()) {
                return Err(err_with_path(403, "Access to this sensitive or restricted path is blocked.", clean_path));
            }
        }
        if local_path.is_file() {
            return Ok(ResolvedFile::Local { disk_path: local_path, name: file_name_of(clean_path), source: "server" });
        }
    }
    if let Some(rf) = try_remote_file(hive, clean_path) { return Ok(rf); }
    Err(err_with_path(404, "File not found on Hive server or connected devices.", clean_path))
}
