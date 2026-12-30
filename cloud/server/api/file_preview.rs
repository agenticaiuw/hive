//! Cross-device file preview API (`GET /api/file-preview`): safely resolves `/api/files/*`,
//! Hive Server files, and connected desktop device files for the in-app Web/Mac viewer.
use crate::{
    args,
    hive::Hive,
    http::{Req, Res},
};
use serde_json::{json, Value};

mod parse;
mod range;
mod resolve;
mod security;

pub(super) use parse::{is_media_name, location_without_key, should_trade_preview_key, url_encode};
pub(super) use range::{
    parse_byte_range, serve_local_range, ByteRange, MEDIA_RANGE_CHUNK_BYTES,
};
pub(super) use security::is_blocked_fs_path;

use parse::{classify_ext, ext_of, file_name_of, is_absolute_target, parse_target_with_opts, preview_mime};
use range::{read_prefix_and_size, sanitize_header_filename, serve_memory_range, truncate_utf8_prefix};
use resolve::{resolve_file, resolve_relative_file, s, ResolvedFile};
use security::{check_security, err_with_path, expand_local_path};

pub(super) const MAX_TEXT_PREVIEW_BYTES: usize = 1_500_000;
const MAX_RAW_BYTES: u64 = 50 * 1024 * 1024;
const MAX_MEDIA_RAW_BYTES: u64 = 250 * 1024 * 1024;

pub fn handle(hive: &Hive, req: &Req) -> Res {
    let task_id = req.q("task_id").trim().parse::<i64>().unwrap_or(0);
    let commit = req.q("commit").trim();
    let task_folder = (task_id > 0).then(|| hive.task_folder(task_id)).unwrap_or_default();
    let task_proj = (task_id > 0 && req.q("project").trim().is_empty())
        .then(|| hive.db.get("select coalesce(project,'') as p from tasks where id=?", args!(task_id)).map(|r| s(&r["p"])))
        .flatten()
        .unwrap_or_default();
    let project = if !req.q("project").trim().is_empty() { req.q("project").trim() } else { task_proj.trim() };
    let base_dir = if !req.q("base_dir").trim().is_empty() { req.q("base_dir").trim() } else { task_folder.trim() };
    let allow_relative = !project.is_empty() || !base_dir.is_empty();
    let parsed = match parse_target_with_opts(req.q("path"), allow_relative) {
        Ok(p) => p,
        Err(e) => return Res::err(400, &e),
    };
    let want_raw = matches!(req.q("raw"), "1" | "true");
    let want_download = matches!(req.q("download"), "1" | "true");
    let want_diff = matches!(req.q("diff"), "1" | "true");
    let (resolved, resolved_path) = if is_absolute_target(&parsed.path) {
        if let Err((status, msg)) = check_security(&parsed.path) {
            return err_with_path(status, msg, &parsed.path);
        }
        match resolve_file(hive, &parsed.path) {
            Ok(r) => (r, parsed.path.clone()),
            Err(res) => {
                if want_diff && !parsed.path.starts_with("/api/files/") {
                    if let Some((diff, added, removed)) = super::inspector::resolve_historical_diff(hive, None, &parsed.path, commit, task_id) {
                        let name = file_name_of(&parsed.path);
                        let ext = ext_of(&name);
                        let (_, lang) = classify_ext(&ext).or_else(|| classify_ext(&name)).unwrap_or(("text", "text"));
                        return Res::json(&json!({"ok":true,"path":parsed.path,"name":name,"ext":ext,"size":0,"source":"git","kind":"text","language":lang,"anchor":parsed.anchor,"content":null,"file_content":null,"truncated":false,"deleted":true,"diff":diff,"added":added,"removed":removed,"raw_url":format!("/api/file-preview?path={}&raw=1",url_encode(&parsed.path))}));
                    }
                }
                return res;
            }
        }
    } else {
        match resolve_relative_file(hive, &parsed.path, base_dir, project) {
            Ok(pair) => pair,
            Err(res) => {
                if want_diff {
                    let bd = (!base_dir.is_empty()).then(|| expand_local_path(base_dir)).filter(|d| d.is_dir())
                        .or_else(|| (!project.is_empty()).then(|| hive.project_dir(project).ok()).flatten().filter(|d| d.is_dir()))
                        .or_else(|| project.eq_ignore_ascii_case("hive").then(|| hive.repo.clone()).flatten());
                    if let Some((diff, added, removed)) = super::inspector::resolve_historical_diff(hive, bd.as_deref(), &parsed.path, commit, task_id) {
                        let name = file_name_of(&parsed.path);
                        let ext = ext_of(&name);
                        let (_, lang) = classify_ext(&ext).or_else(|| classify_ext(&name)).unwrap_or(("text", "text"));
                        return Res::json(&json!({"ok":true,"path":parsed.path,"name":name,"ext":ext,"size":0,"source":"git","kind":"text","language":lang,"anchor":parsed.anchor,"content":null,"file_content":null,"truncated":false,"deleted":true,"diff":diff,"added":added,"removed":removed,"raw_url":format!("/api/file-preview?path={}&raw=1",url_encode(&parsed.path))}));
                    }
                }
                return res;
            }
        }
    };

    if want_raw {
        let (disp_kind, is_head) = (if want_download { "attachment" } else { "inline" }, req.method.eq_ignore_ascii_case("HEAD"));
        let res = match resolved {
            ResolvedFile::Local { disk_path, name, .. } => {
                let Ok(total) = std::fs::metadata(&disk_path).map(|m| m.len()) else {
                    return err_with_path(404, "File not found on Hive server or connected devices.", &resolved_path);
                };
                let is_media = is_media_name(&name);
                let limit = if is_media { MAX_MEDIA_RAW_BYTES } else { MAX_RAW_BYTES };
                if total > limit {
                    let msg = if is_media { "Media file exceeds 250 MB raw preview limit." } else { "File exceeds 50 MB raw preview limit." };
                    return err_with_path(413, msg, &resolved_path);
                }
                let cap_unranged = is_media && !is_head && !req.headers.contains_key("range") && ((!want_download && total > MEDIA_RANGE_CHUNK_BYTES) || total > MAX_RAW_BYTES);
                let range = if cap_unranged { ByteRange::Partial(0, MEDIA_RANGE_CHUNK_BYTES.min(total)) } else { parse_byte_range(req, total, is_media.then_some(MEDIA_RANGE_CHUNK_BYTES)) };
                let disp = format!("{disp_kind}; filename=\"{}\"", sanitize_header_filename(&name));
                match serve_local_range(req, &disk_path, range, total, |probe| preview_mime(&name, probe), &disp) {
                    Ok(r) => r,
                    Err(_) => return err_with_path(404, "File not found on Hive server or connected devices.", &resolved_path),
                }
            }
            ResolvedFile::Remote { bytes, name, .. } => {
                let total = bytes.len() as u64;
                if total > MAX_RAW_BYTES { return err_with_path(413, "File exceeds 50 MB raw preview limit.", &resolved_path); }
                let is_media = is_media_name(&name);
                let cap_unranged = is_media && !is_head && !req.headers.contains_key("range") && !want_download && total > MEDIA_RANGE_CHUNK_BYTES;
                let disp = format!("{disp_kind}; filename=\"{}\"", sanitize_header_filename(&name));
                serve_memory_range(req, &bytes, preview_mime(&name, &bytes), &disp, is_media.then_some(MEDIA_RANGE_CHUNK_BYTES), cap_unranged)
            }
        };
        if res.status == 416 { return res; }
        let res = res.header("X-Content-Type-Options", "nosniff");
        return if !req.q("key").is_empty() && !should_trade_preview_key(req) { res.header("Cache-Control", "private, no-store") } else { res };
    }

    let disk_for_diff = match &resolved { ResolvedFile::Local { disk_path, .. } => Some(disk_path.clone()), ResolvedFile::Remote { .. } => None };
    let (name, source) = match &resolved {
        ResolvedFile::Local { name, source, .. } => (name.clone(), (*source).to_string()),
        ResolvedFile::Remote { name, source, .. } => (name.clone(), source.clone()),
    };
    let ext = ext_of(&name);
    let known = classify_ext(&ext).or_else(|| classify_ext(&name));

    let (byte_len, kind, language, content, truncated) = match known {
        Some((k @ ("image" | "pdf" | "video" | "audio"), lang)) => {
            let len = match resolved {
                ResolvedFile::Local { disk_path, .. } => match std::fs::metadata(&disk_path) {
                    Ok(m) => m.len(),
                    Err(_) => return err_with_path(404, "File not found on Hive server or connected devices.", &resolved_path),
                },
                ResolvedFile::Remote { bytes, .. } => bytes.len() as u64,
            };
            (len, k, lang, None, false)
        }
        Some((k, lang)) => {
            let (prefix_buf, total_len) = match resolved {
                ResolvedFile::Local { disk_path, .. } => match read_prefix_and_size(&disk_path, MAX_TEXT_PREVIEW_BYTES) {
                    Ok(v) => v,
                    Err(_) => return err_with_path(404, "File not found on Hive server or connected devices.", &resolved_path),
                },
                ResolvedFile::Remote { bytes, .. } => { let len = bytes.len() as u64; (bytes, len) }
            };
            let (slice, sliced) = truncate_utf8_prefix(&prefix_buf, MAX_TEXT_PREVIEW_BYTES);
            let text = String::from_utf8_lossy(slice).into_owned();
            let trunc = sliced || total_len > slice.len() as u64;
            (total_len, k, lang, Some(text), trunc)
        }
        None => {
            let (prefix_buf, total_len) = match resolved {
                ResolvedFile::Local { disk_path, .. } => match read_prefix_and_size(&disk_path, MAX_TEXT_PREVIEW_BYTES) {
                    Ok(v) => v,
                    Err(_) => return err_with_path(404, "File not found on Hive server or connected devices.", &resolved_path),
                },
                ResolvedFile::Remote { bytes, .. } => { let len = bytes.len() as u64; (bytes, len) }
            };
            let (slice, sliced) = truncate_utf8_prefix(&prefix_buf, MAX_TEXT_PREVIEW_BYTES);
            if !slice.contains(&0) {
                if let Ok(s_utf8) = std::str::from_utf8(slice) {
                    let trunc = sliced || total_len > slice.len() as u64;
                    (total_len, "text", "text", Some(s_utf8.to_string()), trunc)
                } else { (total_len, "binary", "", None, false) }
            } else { (total_len, "binary", "", None, false) }
        }
    };

    let raw_url = if resolved_path.starts_with("/api/files/") {
        resolved_path.clone()
    } else if matches!(kind, "video" | "audio" | "image" | "pdf") {
        format!("/api/file-preview/{}?path={}&raw=1", url_encode(&name), url_encode(&resolved_path))
    } else {
        format!("/api/file-preview?path={}&raw=1", url_encode(&resolved_path))
    };
    let mut payload = json!({
        "ok": true, "path": resolved_path, "name": name, "ext": ext, "size": byte_len,
        "source": source, "kind": kind, "language": language, "anchor": parsed.anchor,
        "content": content, "truncated": truncated, "raw_url": raw_url,
    });
    if want_diff {
        let working_tree_only = matches!(req.q("working_tree"), "1" | "true");
        let dp_str = disk_for_diff.as_ref().map(|dp| dp.to_string_lossy().into_owned());
        let diff_target = dp_str.as_deref().unwrap_or(&parsed.path);
        let diff_base = disk_for_diff.as_deref().and_then(|dp| dp.parent());
        let (diff, added, removed) = if working_tree_only && commit.is_empty() && task_id <= 0 {
            super::project_browser::working_tree_diff_for_file(diff_base, diff_target).unwrap_or_default()
        } else {
            super::inspector::resolve_historical_diff(hive, diff_base, diff_target, commit, task_id).unwrap_or_default()
        };
        payload["diff"] = json!(diff);
        payload["added"] = json!(added);
        payload["removed"] = json!(removed);
        payload["file_content"] = content.as_ref().map_or(Value::Null, |c| json!(c));
    }
    Res::json(&payload)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_media;
