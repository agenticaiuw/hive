//! Cross-device file preview API (`GET /api/file-preview`): safely resolves `/api/files/*`,
//! Hive Server files, and connected desktop device files for the in-app Web/Mac viewer.
use crate::{
    args,
    hive::Hive,
    http::{Req, Res},
};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const MAX_TEXT_PREVIEW_BYTES: usize = 1_500_000;
const MAX_RAW_BYTES: u64 = 50 * 1024 * 1024;
const MAX_MEDIA_RAW_BYTES: u64 = 250 * 1024 * 1024;
pub(super) const MEDIA_RANGE_CHUNK_BYTES: u64 = 4 * 1024 * 1024;
pub(super) fn is_media_name(name: &str) -> bool { matches!(classify_ext(&ext_of(name)), Some(("video" | "audio", _))) }
pub(super) fn should_trade_preview_key(req: &Req) -> bool {
    !matches!(req.q("raw"), "1" | "true") && !req.headers.contains_key("range") && !req.headers.contains_key("authorization")
}

pub(super) enum ByteRange {
    Full,
    Partial(u64, u64),
    Unsatisfiable,
}

/// Parses an HTTP `Range: bytes=...` header against `total` bytes.
/// Headers without a `bytes=` prefix are ignored (`ByteRange::Full`).
pub(super) fn parse_byte_range(req: &Req, total: u64, max_chunk: Option<u64>) -> ByteRange {
    let Some(raw) = req.headers.get("range").map(|v| v.trim()) else {
        return ByteRange::Full;
    };
    let rest = match raw.get(..6).map(|p| p.eq_ignore_ascii_case("bytes=")) {
        Some(true) => raw[6..].trim(),
        _ => return ByteRange::Full,
    };
    let first = rest.split(',').next().unwrap_or("").trim();
    let Some((a, b)) = first.split_once('-') else {
        return ByteRange::Unsatisfiable;
    };
    let (a, b) = (a.trim(), b.trim());
    let span = match (a.is_empty(), b.is_empty()) {
        (false, false) => match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(start), Ok(end_incl)) if start <= end_incl && start < total => {
                Some((start, end_incl.saturating_add(1).min(total)))
            }
            _ => None,
        },
        (false, true) => match a.parse::<u64>() {
            Ok(start) if start < total => Some((start, total)),
            _ => None,
        },
        (true, false) => match b.parse::<u64>() {
            Ok(suffix) if suffix > 0 && total > 0 => Some((total.saturating_sub(suffix), total)),
            _ => None,
        },
        (true, true) => None,
    };
    match span {
        Some((start, mut end)) if start < end => {
            if let Some(cap) = max_chunk {
                if end - start > cap {
                    end = start + cap;
                }
            }
            ByteRange::Partial(start, end)
        }
        _ => ByteRange::Unsatisfiable,
    }
}

pub(super) fn range_unsatisfiable(total: u64) -> Res {
    Res::new(416, "text/plain; charset=utf-8", "")
        .header("Content-Range", &format!("bytes */{total}"))
        .header("Accept-Ranges", "bytes")
}

/// Builds a `200`/`206`/`416` response for a local file, skipping body reads on `HEAD`
/// and reading only the requested byte slice on `Range` requests.
pub(super) fn serve_local_range(
    req: &Req,
    path: &Path,
    range: ByteRange,
    total: u64,
    ctype: impl FnOnce(&[u8]) -> &'static str,
    disp: &str,
) -> std::io::Result<Res> {
    let (status, start, end) = match range {
        ByteRange::Unsatisfiable => return Ok(range_unsatisfiable(total)),
        ByteRange::Partial(a, b) => (206u16, a, b),
        ByteRange::Full => (200u16, 0, total),
    };
    let slice_len = end - start;
    let is_head = req.method.eq_ignore_ascii_case("HEAD");
    let (resolved_ctype, body) = if is_head {
        (ctype(&[]), Vec::new())
    } else {
        let mut file = std::fs::File::open(path)?;
        let mut buf = vec![0u8; slice_len as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut buf)?;
        (ctype(&buf), buf)
    };
    let mut res = Res::new(status, resolved_ctype, body)
        .header("Accept-Ranges", "bytes")
        .header("Content-Disposition", disp);
    if is_head {
        res = res.header("Content-Length", &slice_len.to_string());
    }
    if status == 206 {
        res = res.header("Content-Range", &format!("bytes {start}-{}/{total}", end - 1));
    }
    Ok(res)
}

fn serve_memory_range(req: &Req, bytes: &[u8], ctype: &'static str, disp: &str, max_chunk: Option<u64>, cap_unranged: bool) -> Res {
    let total = bytes.len() as u64;
    let range = if cap_unranged { ByteRange::Partial(0, max_chunk.unwrap_or(total).min(total)) } else { parse_byte_range(req, total, max_chunk) };
    let (status, start, end) = match range {
        ByteRange::Unsatisfiable => return range_unsatisfiable(total),
        ByteRange::Partial(a, b) => (206u16, a, b),
        ByteRange::Full => (200u16, 0, total),
    };
    let slice_len = end - start;
    let is_head = req.method.eq_ignore_ascii_case("HEAD");
    let body = if is_head { Vec::new() } else { bytes[start as usize..end as usize].to_vec() };
    let mut res = Res::new(status, ctype, body)
        .header("Accept-Ranges", "bytes")
        .header("Content-Disposition", disp);
    if is_head {
        res = res.header("Content-Length", &slice_len.to_string());
    }
    if status == 206 {
        res = res.header("Content-Range", &format!("bytes {start}-{}/{total}", end - 1));
    }
    res
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedTarget {
    path: String,
    anchor: Option<String>,
}

enum ResolvedFile {
    Local { disk_path: PathBuf, name: String, source: &'static str },
    Remote { bytes: Vec<u8>, name: String, source: String },
}

fn s(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_default()
}

pub(super) fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Reconstructs a redirect `Location` URL preserving all query params except `key`.
pub(super) fn location_without_key(req: &Req) -> String {
    let mut pairs: Vec<(&String, &String)> = req.query.iter().filter(|(k, _)| k.as_str() != "key").collect();
    if pairs.is_empty() {
        return req.path.clone();
    }
    pairs.sort_by(|a, b| a.0.cmp(b.0));
    let qs = pairs
        .into_iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{qs}", req.path)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_windows_drive_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

fn split_anchor(input: &str, existing: &mut Option<String>) -> String {
    if let Some((before, frag)) = input.split_once('#') {
        let f = frag.trim();
        if !f.is_empty() && existing.is_none() {
            *existing = Some(f.to_string());
        }
        before.to_string()
    } else {
        input.to_string()
    }
}

fn is_absolute_target(clean: &str) -> bool {
    clean.starts_with("/api/files/") || clean.starts_with('/') || clean.starts_with("~/") || is_windows_drive_path(clean)
}

fn split_line_suffix(input: &str, existing: &mut Option<String>) -> String {
    let sep_idx = input.rfind(['/', '\\']).map(|i| i + 1).unwrap_or(0);
    let base = &input[sep_idx..];
    if sep_idx == 0 && base.len() == 2 && base.as_bytes()[0].is_ascii_alphabetic() && base.as_bytes()[1] == b':' {
        return input.to_string();
    }
    let is_num = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some((head, last)) = base.rsplit_once(':') {
        if is_num(last) && !head.is_empty() {
            if let Some((head2, line)) = head.rsplit_once(':') {
                if is_num(line) && !head2.is_empty() {
                    if existing.is_none() {
                        *existing = Some(format!("L{line}"));
                    }
                    return format!("{}{head2}", &input[..sep_idx]);
                }
            }
            if existing.is_none() {
                *existing = Some(format!("L{last}"));
            }
            return format!("{}{head}", &input[..sep_idx]);
        }
    }
    input.to_string()
}

#[cfg(test)]
fn parse_target(raw: &str) -> Result<ParsedTarget, String> {
    parse_target_with_opts(raw, false)
}

fn parse_target_with_opts(raw: &str, allow_relative: bool) -> Result<ParsedTarget, String> {
    if raw.contains('\0') {
        return Err("Invalid path.".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Missing path parameter.".into());
    }
    let mut anchor: Option<String> = None;
    let mut work = split_anchor(trimmed, &mut anchor);

    if work.len() >= 12 && work[..12].eq_ignore_ascii_case("hive://file?") {
        let qs = &work[12..];
        let val = qs
            .split('&')
            .find_map(|kv| kv.strip_prefix("path="))
            .unwrap_or("");
        if val.is_empty() {
            return Err("Missing path in hive://file URL.".into());
        }
        work = percent_decode(val);
        work = split_anchor(&work, &mut anchor);
    } else if work.len() >= 8 && work[..8].eq_ignore_ascii_case("hive:///") {
        work = percent_decode(&work[7..]);
        if let Some(rest) = work.strip_prefix("/~/") {
            work = format!("~/{rest}");
        }
        work = split_anchor(&work, &mut anchor);
    } else if work.len() >= 7 && work[..7].eq_ignore_ascii_case("file://") {
        let mut rest = &work[7..];
        if rest.len() >= 10 && rest[..9].eq_ignore_ascii_case("localhost") && rest.as_bytes()[9] == b'/' {
            rest = &rest[9..];
        }
        if let Some((before, _)) = rest.split_once('?') {
            rest = before;
        }
        work = percent_decode(rest);
        if work.starts_with('/') && is_windows_drive_path(&work[1..]) {
            work = work[1..].to_string();
        }
        work = split_anchor(&work, &mut anchor);
    } else {
        work = percent_decode(&work);
        work = split_anchor(&work, &mut anchor);
    }

    let mut clean = work.trim().to_string();
    if clean.starts_with("/api/files/") {
        if let Some((before, _)) = clean.split_once('?') {
            clean = before.to_string();
        }
    }
    clean = split_line_suffix(&clean, &mut anchor);
    clean = clean.trim().to_string();
    if clean.is_empty() || clean.contains('\0') || clean.contains('\r') || clean.contains('\n') {
        return Err("Invalid path.".into());
    }
    if !is_absolute_target(&clean) {
        if !allow_relative {
            return Err("Path must be absolute, ~/..., or /api/files/...".into());
        }
        while let Some(rest) = clean.strip_prefix("./").or_else(|| clean.strip_prefix(".\\")) {
            clean = rest.to_string();
        }
        if clean.is_empty() {
            return Err("Invalid path.".into());
        }
    }
    Ok(ParsedTarget { path: clean, anchor })
}

fn lexically_normalize(path: &str) -> String {
    let slash = path.replace('\\', "/");
    let leading_slash = slash.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in slash.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() && *parts.last().unwrap() != ".." {
                    parts.pop();
                } else if !leading_slash {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if leading_slash {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

fn matches_blocked_rules(normalized: &str) -> bool {
    let low = normalized.to_ascii_lowercase();
    if low == "/proc" || low.starts_with("/proc/") || low == "/sys" || low.starts_with("/sys/") || low == "/dev" || low.starts_with("/dev/") {
        return true;
    }
    if low.contains("/.ssh/id_")
        || low.starts_with("~/.ssh/id_")
        || low.contains("/.ssh/authorized_keys")
        || low.starts_with("~/.ssh/authorized_keys")
        || low.contains("hive-github")
    {
        return true;
    }
    if low == "/var/lib/hive/tokens" || low.starts_with("/var/lib/hive/tokens/") {
        return true;
    }
    let fname = low.rsplit('/').next().unwrap_or("");
    if matches!(
        fname,
        "hive.db" | "hive.db-wal" | "hive.db-shm" | "creds.json" | "phone-token" | "pair-code.json" | ".env" | ".env.local"
    ) {
        return true;
    }
    if fname.starts_with(".env.") && !matches!(fname, ".env.example" | ".env.sample" | ".env.template") {
        return true;
    }
    false
}

pub(super) fn is_blocked_fs_path(path: &str) -> bool {
    let raw_slash = path.replace('\\', "/");
    let norm = lexically_normalize(&raw_slash);
    matches_blocked_rules(&raw_slash) || matches_blocked_rules(&norm)
}

fn check_security(clean_path: &str) -> Result<(), (u16, &'static str)> {
    if clean_path.contains('\0') {
        return Err((400, "Invalid path."));
    }
    if let Some(rest) = clean_path.strip_prefix("/api/files/") {
        if rest.is_empty() || rest.contains('\\') {
            return Err((400, "Invalid /api/files path."));
        }
        let segs: Vec<&str> = rest.split('/').collect();
        if segs.len() > 2 || segs.iter().any(|seg| seg.is_empty() || *seg == "." || *seg == ".." || seg.starts_with('.')) {
            return Err((400, "Invalid /api/files path."));
        }
        return Ok(());
    }
    if is_blocked_fs_path(clean_path) {
        return Err((403, "Access to this sensitive or restricted path is blocked."));
    }
    Ok(())
}

fn file_name_of(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("file")
        .to_string()
}

fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn classify_ext(ext: &str) -> Option<(&'static str, &'static str)> {
    match ext {
        "md" | "markdown" | "mdx" => Some(("markdown", "markdown")),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "heic" => Some(("image", "")),
        "mp4" => Some(("video", "mp4")),
        "m4v" => Some(("video", "m4v")),
        "mov" => Some(("video", "mov")),
        "webm" => Some(("video", "webm")),
        "ogv" => Some(("video", "ogv")),
        "mp3" => Some(("audio", "mp3")),
        "m4a" => Some(("audio", "m4a")),
        "wav" => Some(("audio", "wav")),
        "ogg" => Some(("audio", "ogg")),
        "flac" => Some(("audio", "flac")),
        "aac" => Some(("audio", "aac")),
        "pdf" => Some(("pdf", "")),
        "html" | "htm" => Some(("html", "html")),
        "rs" => Some(("code", "rust")),
        "swift" => Some(("code", "swift")),
        "ts" => Some(("code", "typescript")),
        "tsx" => Some(("code", "tsx")),
        "js" | "mjs" | "cjs" => Some(("code", "javascript")),
        "jsx" => Some(("code", "jsx")),
        "svelte" => Some(("code", "svelte")),
        "py" => Some(("code", "python")),
        "sql" => Some(("code", "sql")),
        "json" => Some(("code", "json")),
        "toml" => Some(("code", "toml")),
        "yaml" | "yml" => Some(("code", "yaml")),
        "css" => Some(("code", "css")),
        "scss" => Some(("code", "scss")),
        "sh" | "zsh" | "bash" => Some(("code", "shell")),
        "go" => Some(("code", "go")),
        "java" => Some(("code", "java")),
        "kt" => Some(("code", "kotlin")),
        "c" | "h" => Some(("code", "c")),
        "cpp" => Some(("code", "cpp")),
        "lean" => Some(("code", "lean")),
        "rb" => Some(("code", "ruby")),
        "php" => Some(("code", "php")),
        "lua" => Some(("code", "lua")),
        "zig" => Some(("code", "zig")),
        "nix" => Some(("code", "nix")),
        "tex" => Some(("code", "latex")),
        "bib" => Some(("code", "bibtex")),
        "makefile" | "Makefile" => Some(("code", "makefile")),
        "dockerfile" | "Dockerfile" => Some(("code", "dockerfile")),
        "xml" => Some(("code", "xml")),
        "graphql" => Some(("code", "graphql")),
        "csv" => Some(("code", "csv")),
        "tsv" => Some(("code", "tsv")),
        "txt" | "log" | "ini" | "cfg" | "conf" => Some(("text", "text")),
        _ => None,
    }
}

fn preview_mime(name: &str, bytes: &[u8]) -> &'static str {
    match ext_of(name).as_str() {
        "md" | "markdown" | "mdx" => "text/markdown; charset=utf-8",
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html; charset=utf-8",
        "json" => "application/json",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" | "scss" => "text/css; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "xml" => "application/xml; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "tsv" => "text/tab-separated-values; charset=utf-8",
        ext if matches!(classify_ext(ext).or_else(|| classify_ext(name)), Some(("code" | "text", _))) => "text/plain; charset=utf-8",
        _ => {
            let probe = &bytes[..bytes.len().min(4096)];
            if !probe.contains(&0) && std::str::from_utf8(probe).is_ok() {
                "text/plain; charset=utf-8"
            } else {
                "application/octet-stream"
            }
        }
    }
}

fn sanitize_header_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|&c| !c.is_control() && !matches!(c, '"' | '\\' | '/'))
        .collect();
    if cleaned.trim().is_empty() {
        "file".into()
    } else {
        cleaned
    }
}

fn truncate_utf8_prefix(bytes: &[u8], cap: usize) -> (&[u8], bool) {
    if bytes.len() <= cap {
        return (bytes, false);
    }
    let mut end = cap;
    let floor = cap.saturating_sub(4);
    while end > floor && (bytes[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    (&bytes[..end], true)
}

fn read_prefix_and_size(path: &Path, max_bytes: usize) -> std::io::Result<(Vec<u8>, u64)> {
    let mut f = std::fs::File::open(path)?;
    let total = f.metadata()?.len();
    let to_read = (total as usize).min(max_bytes.saturating_add(4));
    let mut buf = vec![0u8; to_read];
    let mut filled = 0;
    while filled < to_read {
        let n = f.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    Ok((buf, total))
}

fn expand_local_path(clean_path: &str) -> PathBuf {
    if let Some(rest) = clean_path.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(rest);
            }
        }
    }
    PathBuf::from(clean_path)
}

fn err_with_path(status: u16, msg: &str, path: &str) -> Res {
    Res::new(status, "application/json", json!({ "error": msg, "path": path }).to_string())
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

fn normalize_safe_relative(rel: &str) -> Result<String, (u16, &'static str)> {
    let slash = rel.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in slash.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err((403, "Path traversal outside root is blocked."));
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err((400, "Invalid relative path."));
    }
    let norm = parts.join("/");
    if is_blocked_fs_path(&norm) {
        return Err((403, "Access to this sensitive or restricted path is blocked."));
    }
    Ok(norm)
}

fn join_root_rel(root: &str, norm_rel: &str) -> String {
    if is_windows_drive_path(root) && root.contains('\\') {
        format!("{}\\{}", root.trim_end_matches(['\\', '/']), norm_rel.replace('/', "\\"))
    } else {
        format!("{}/{}", root.trim_end_matches('/'), norm_rel)
    }
}

fn try_local_under_root(root: &Path, norm_rel: &str) -> Result<Option<(ResolvedFile, String)>, Res> {
    if !root.is_dir() {
        return Ok(None);
    }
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
            return Ok(Some((
                ResolvedFile::Local { disk_path: canon_cand, name: file_name_of(&abs), source: "server" },
                abs,
            )));
        }
    }
    Ok(None)
}

fn try_shallow_bare_lookup(root: &Path, filename: &str) -> Result<Option<(ResolvedFile, String)>, Res> {
    if filename.contains('/') || !root.is_dir() {
        return Ok(None);
    }
    let Ok(canon_root) = std::fs::canonicalize(root) else { return Ok(None); };
    let mut queue = VecDeque::from([(root.to_path_buf(), 0usize)]);
    let mut visited_dirs = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        if visited_dirs >= 400 {
            break;
        }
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
                    return Ok(Some((
                        ResolvedFile::Local { disk_path: canon_cand, name: filename.to_string(), source: "server" },
                        abs,
                    )));
                }
            }
        }
    }
    Ok(None)
}

fn resolve_relative_file(hive: &Hive, rel: &str, base_dir: &str, project: &str) -> Result<(ResolvedFile, String), Res> {
    let norm_rel = match normalize_safe_relative(rel) {
        Ok(r) => r,
        Err((st, msg)) => return Err(err_with_path(st, msg, rel)),
    };

    if !base_dir.is_empty() && (base_dir.starts_with('/') || base_dir.starts_with("~/") || is_windows_drive_path(base_dir)) {
        if let Err((st, msg)) = check_security(base_dir) {
            return Err(err_with_path(st, msg, base_dir));
        }
        let local_base = expand_local_path(base_dir);
        if let Some(found) = try_local_under_root(&local_base, &norm_rel)? {
            return Ok(found);
        }
        let remote_joined = join_root_rel(base_dir, &norm_rel);
        if let Err((st, msg)) = check_security(&remote_joined) {
            return Err(err_with_path(st, msg, rel));
        }
        if let Some(rf) = try_remote_file(hive, &remote_joined) {
            return Ok((rf, remote_joined));
        }
    }

    if !project.is_empty() {
        let mut local_roots: Vec<PathBuf> = Vec::new();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut push_local = |p: PathBuf| {
            if p.is_dir() && seen.insert(p.clone()) {
                local_roots.push(p);
            }
        };
        if let Ok(d) = hive.project_dir(project) {
            push_local(d);
        }
        if project.eq_ignore_ascii_case("hive") {
            if let Some(repo) = hive.repo.clone() {
                push_local(repo);
            }
        }
        let db_path = hive
            .db
            .get("select path from projects where lower(slug)=lower(?)", args!(project))
            .map(|r| s(&r["path"]).trim().to_string())
            .unwrap_or_default();
        if !db_path.is_empty() {
            push_local(expand_local_path(&db_path));
        }

        let is_bare = !norm_rel.contains('/');
        for root in &local_roots {
            if let Some(found) = try_local_under_root(root, &norm_rel)? {
                return Ok(found);
            }
            if is_bare {
                if let Some(found) = try_shallow_bare_lookup(root, &norm_rel)? {
                    return Ok(found);
                }
            }
        }
        if !db_path.is_empty() {
            let remote_joined = join_root_rel(&db_path, &norm_rel);
            if let Err((st, msg)) = check_security(&remote_joined) {
                return Err(err_with_path(st, msg, rel));
            }
            if let Some(rf) = try_remote_file(hive, &remote_joined) {
                return Ok((rf, remote_joined));
            }
        }
    }

    Err(err_with_path(404, "File not found on Hive server or connected devices.", rel))
}

fn resolve_file(hive: &Hive, clean_path: &str) -> Result<ResolvedFile, Res> {
    if let Some(rest) = clean_path.strip_prefix("/api/files/") {
        let fid = rest.rsplit('/').next().unwrap_or("");
        let files_dir = hive.state.join("files");
        let resolved = if let Some(id) = fid.parse::<i64>().ok().filter(|&n| n > 0) {
            hive.db
                .get("select name from files where id=?", args!(id))
                .and_then(|row| {
                    let fname = s(&row["name"]);
                    if fname.is_empty() || fname.contains(['/', '\\']) || fname.contains("..") {
                        return None;
                    }
                    let disk_path = files_dir.join(format!("{id}-{fname}"));
                    disk_path.is_file().then_some((disk_path, fname))
                })
        } else {
            None
        }
        .or_else(|| {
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
            return Ok(ResolvedFile::Local {
                disk_path: local_path,
                name: file_name_of(clean_path),
                source: "server",
            });
        }
    }

    if let Some(rf) = try_remote_file(hive, clean_path) {
        return Ok(rf);
    }

    Err(err_with_path(404, "File not found on Hive server or connected devices.", clean_path))
}

pub fn handle(hive: &Hive, req: &Req) -> Res {
    let task_id = req.q("task_id").trim().parse::<i64>().unwrap_or(0);
    let commit = req.q("commit").trim();
    let task_folder = (task_id > 0).then(|| hive.task_folder(task_id)).unwrap_or_default();
    let task_proj = (task_id > 0 && req.q("project").trim().is_empty()).then(|| hive.db.get("select coalesce(project,'') as p from tasks where id=?", args!(task_id)).map(|r| s(&r["p"]))).flatten().unwrap_or_default();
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
                ResolvedFile::Remote { bytes, .. } => {
                    let len = bytes.len() as u64;
                    (bytes, len)
                }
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
                ResolvedFile::Remote { bytes, .. } => {
                    let len = bytes.len() as u64;
                    (bytes, len)
                }
            };
            let (slice, sliced) = truncate_utf8_prefix(&prefix_buf, MAX_TEXT_PREVIEW_BYTES);
            if !slice.contains(&0) {
                if let Ok(s_utf8) = std::str::from_utf8(slice) {
                    let trunc = sliced || total_len > slice.len() as u64;
                    (total_len, "text", "text", Some(s_utf8.to_string()), trunc)
                } else {
                    (total_len, "binary", "", None, false)
                }
            } else {
                (total_len, "binary", "", None, false)
            }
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
        "ok": true,
        "path": resolved_path,
        "name": name,
        "ext": ext,
        "size": byte_len,
        "source": source,
        "kind": kind,
        "language": language,
        "anchor": parsed.anchor,
        "content": content,
        "truncated": truncated,
        "raw_url": raw_url,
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
mod tests {
    use super::*;
    use crate::api::{handle as api_handle, new_token};
    use std::sync::Arc;

    fn test_hive(tag: &str) -> (Arc<Hive>, PathBuf) {
        let state = std::env::temp_dir().join(format!("hive-fp-{tag}-{}-{}", std::process::id(), crate::api::random(4)));
        std::fs::create_dir_all(&state).unwrap();
        let db = crate::db::Db::open(":memory:");
        let hive = Hive::new(
            db,
            state.clone(),
            None,
            crate::hive::Engine::Codex { cmd: String::new(), env: vec![] },
            "test".into(),
            "http://127.0.0.1:8790".into(),
        );
        (hive, state)
    }

    fn make_req(path: &str, query: &[(&str, &str)], headers: &[(&str, &str)]) -> Req {
        Req {
            method: "GET".into(),
            path: path.into(),
            query: query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: vec![],
            peer: "127.0.0.1".into(),
        }
    }

    #[test]
    fn parse_target_strips_schemes_decodes_and_extracts_anchor() {
        assert_eq!(
            parse_target("file:///var/lib/hive/work/1891/design/GUIDE.md#L10-L20").unwrap(),
            ParsedTarget { path: "/var/lib/hive/work/1891/design/GUIDE.md".into(), anchor: Some("L10-L20".into()) }
        );
        assert_eq!(
            parse_target("file://localhost/Users/you/my%20doc.md#overview").unwrap(),
            ParsedTarget { path: "/Users/you/my doc.md".into(), anchor: Some("overview".into()) }
        );
        assert_eq!(
            parse_target("hive:///Users/you/my%20shot%20(1).png").unwrap(),
            ParsedTarget { path: "/Users/you/my shot (1).png".into(), anchor: None }
        );
        assert_eq!(
            parse_target("hive://file?path=%2FUsers%2Fyou%2Fnotes%20c%2B%2B.md%23L42&open=1").unwrap(),
            ParsedTarget { path: "/Users/you/notes c++.md".into(), anchor: Some("L42".into()) }
        );
        assert_eq!(
            parse_target("/api/files/9003#page=2").unwrap(),
            ParsedTarget { path: "/api/files/9003".into(), anchor: Some("page=2".into()) }
        );
        assert!(parse_target("").is_err());
        assert!(parse_target("relative/path.md").is_err());
        assert!(parse_target("/tmp/bad\0file.txt").is_err());
        assert!(parse_target("/tmp/bad%00file.txt").is_err());
    }

    #[test]
    fn security_blocks_sensitive_and_traversal_paths() {
        for blocked in [
            "/var/lib/hive/hive.db",
            "/var/lib/hive/hive.db-wal",
            "/var/lib/hive/hive.db-shm",
            "/var/lib/hive/work/../hive.db",
            "/Users/you/.ssh/id_ed25519",
            "/Users/you/.ssh/id_rsa",
            "/Users/you/.ssh/authorized_keys",
            "/root/.ssh/hive-github",
            "/var/lib/hive/creds.json",
            "/var/lib/hive/tokens/session.json",
            "/opt/project/.env",
            "/opt/project/.env.local",
            "/proc/self/environ",
            "/sys/kernel/notes",
            "/dev/null",
        ] {
            assert!(matches!(check_security(blocked), Err((403, _))), "expected 403 for {blocked}");
        }
        assert!(matches!(check_security("/api/files/../hive.db"), Err((400, _))));
        assert!(matches!(check_security("/api/files/.hidden"), Err((400, _))));
        assert!(check_security("/var/lib/hive/work/1891/GUIDE.md").is_ok());
        assert!(check_security("/opt/project/.env.example").is_ok());
        assert!(check_security("/api/files/42").is_ok());
    }

    #[test]
    fn preview_local_markdown_code_binary_raw_and_key_auth() {
        let (hive, state) = test_hive("local");
        let tok = new_token(&hive, "test");
        let auth = format!("Bearer {tok}");

        let md_path = state.join("GUIDE.md");
        std::fs::write(&md_path, "# Hello\n\nSee [schema](schema.sql).\n").unwrap();
        let sql_path = state.join("schema.sql");
        std::fs::write(&sql_path, "SELECT 1;\n").unwrap();
        let bin_path = state.join("blob.dat");
        std::fs::write(&bin_path, [0x00u8, 0xFF, 0x80, 0xFE, 0x00]).unwrap();
        let utf8_no_ext = state.join("README");
        std::fs::write(&utf8_no_ext, "Plain text without extension.\n").unwrap();

        // Markdown via file:// with anchor
        let md_arg = format!("file://{}#L1-L3", md_path.to_string_lossy());
        let res = api_handle(&hive, make_req("/api/file-preview", &[("path", &md_arg)], &[("authorization", &auth)]));
        assert_eq!(res.status, 200);
        let j: Value = serde_json::from_slice(&res.body).unwrap();
        assert_eq!(j["ok"], true);
        assert_eq!(j["kind"], "markdown");
        assert_eq!(j["language"], "markdown");
        assert_eq!(j["source"], "server");
        assert_eq!(j["name"], "GUIDE.md");
        assert_eq!(j["ext"], "md");
        assert_eq!(j["anchor"], "L1-L3");
        assert_eq!(j["truncated"], false);
        assert!(j["content"].as_str().unwrap().contains("# Hello"));
        assert!(j["raw_url"].as_str().unwrap().starts_with("/api/file-preview?path="));

        // Raw streaming + Content-Type + inline/download disposition
        let md_s = md_path.to_string_lossy().to_string();
        let raw_res = api_handle(&hive, make_req("/api/file-preview", &[("path", &md_s), ("raw", "1")], &[("authorization", &auth)]));
        assert_eq!(raw_res.status, 200);
        assert_eq!(raw_res.ctype, "text/markdown; charset=utf-8");
        assert!(raw_res.headers.iter().any(|(k, v)| k == "Content-Disposition" && v == "inline; filename=\"GUIDE.md\""));
        assert_eq!(String::from_utf8_lossy(&raw_res.body), "# Hello\n\nSee [schema](schema.sql).\n");

        let dl_res = api_handle(&hive, make_req("/api/file-preview", &[("path", &md_s), ("raw", "1"), ("download", "1")], &[("authorization", &auth)]));
        assert_eq!(dl_res.status, 200);
        assert!(dl_res.headers.iter().any(|(k, v)| k == "Content-Disposition" && v == "attachment; filename=\"GUIDE.md\""));

        // ?key= auth trades for HttpOnly cookie and preserves path + extra query params (never raw/Range/Bearer)
        let key_res = api_handle(&hive, make_req("/api/file-preview", &[("path", &md_s), ("project", "demo"), ("key", &tok)], &[]));
        assert_eq!(key_res.status, 302);
        let loc = key_res.headers.iter().find(|(k, _)| k == "Location").map(|(_, v)| v.as_str()).unwrap_or("");
        assert!(loc.starts_with("/api/file-preview?") && loc.contains("project=demo") && loc.contains("path=") && !loc.contains("key="));
        assert!(key_res.headers.iter().any(|(k, v)| k == "Set-Cookie" && v.contains("HttpOnly")));
        assert!(should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s), ("key", &tok)], &[])));
        assert!(!should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s), ("raw", "1"), ("key", &tok)], &[]))
            && !should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s), ("raw", "true")], &[]))
            && !should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s)], &[("range", "bytes=0-1")]))
            && !should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s)], &[("authorization", &auth)])));

        // Code classification
        let sql_s = sql_path.to_string_lossy().to_string();
        let sql_j: Value = serde_json::from_slice(&api_handle(&hive, make_req("/api/file-preview", &[("path", &sql_s)], &[("authorization", &auth)])).body).unwrap();
        assert_eq!((sql_j["kind"].as_str(), sql_j["language"].as_str()), (Some("code"), Some("sql")));

        // Binary vs extensionless UTF-8 text classification
        let bin_s = bin_path.to_string_lossy().to_string();
        let bin_j: Value = serde_json::from_slice(&api_handle(&hive, make_req("/api/file-preview", &[("path", &bin_s)], &[("authorization", &auth)])).body).unwrap();
        assert_eq!(bin_j["kind"], "binary");
        assert!(bin_j["content"].is_null());

        let txt_s = utf8_no_ext.to_string_lossy().to_string();
        let txt_j: Value = serde_json::from_slice(&api_handle(&hive, make_req("/api/file-preview", &[("path", &txt_s)], &[("authorization", &auth)])).body).unwrap();
        assert_eq!(txt_j["kind"], "text");
        assert_eq!(txt_j["content"], "Plain text without extension.\n");

        // 404 for missing file
        let miss = api_handle(&hive, make_req("/api/file-preview", &[("path", "/tmp/definitely-does-not-exist-hive-fp.md")], &[("authorization", &auth)]));
        assert_eq!(miss.status, 404);
        let miss_j: Value = serde_json::from_slice(&miss.body).unwrap();
        assert_eq!(miss_j["path"], "/tmp/definitely-does-not-exist-hive-fp.md");
        assert!(miss_j["error"].as_str().unwrap().contains("File not found"));

        // 403 for blocked sensitive paths via HTTP handler
        for secret in ["/var/lib/hive/hive.db", "/Users/you/.ssh/id_ed25519", "/opt/app/.env"] {
            let blocked = api_handle(&hive, make_req("/api/file-preview", &[("path", secret)], &[("authorization", &auth)]));
            assert_eq!(blocked.status, 403, "expected 403 for {secret}");
        }

        // Unauthenticated rejected
        assert_eq!(api_handle(&hive, make_req("/api/file-preview", &[("path", &md_s)], &[])).status, 401);

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn preview_resolves_api_files_by_id_and_direct_filename() {
        let (hive, state) = test_hive("api-files");
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let saved = hive.save_file("report.md", b"# Saved Report\n", "dashboard");
        assert!(saved.is_file());
        let fid = hive.db.get("select id from files order by id desc limit 1", &[]).unwrap()["id"].as_i64().unwrap();

        let api_path = format!("/api/files/{fid}");
        let res = api_handle(&hive, make_req("/api/file-preview", &[("path", &api_path)], &[("authorization", &auth)]));
        assert_eq!(res.status, 200);
        let j: Value = serde_json::from_slice(&res.body).unwrap();
        assert_eq!(j["source"], "files");
        assert_eq!(j["name"], "report.md");
        assert_eq!((j["kind"].as_str(), j["content"].as_str(), j["raw_url"].as_str()), (Some("markdown"), Some("# Saved Report\n"), Some(api_path.as_str())));

        // Direct filename in files dir
        let direct_name = "direct-note.txt";
        std::fs::write(state.join("files").join(direct_name), b"Direct note body").unwrap();
        let direct_res = api_handle(&hive, make_req("/api/file-preview", &[("path", &format!("/api/files/{direct_name}"))], &[("authorization", &auth)]));
        assert_eq!(direct_res.status, 200);
        let dj: Value = serde_json::from_slice(&direct_res.body).unwrap();
        assert_eq!((dj["source"].as_str(), dj["kind"].as_str(), dj["content"].as_str(), dj["raw_url"].as_str()), (Some("files"), Some("text"), Some("Direct note body"), Some("/api/files/direct-note.txt")));

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn preview_truncates_large_utf8_files_cleanly_at_char_boundary() {
        let (hive, state) = test_hive("trunc");
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let big_path = state.join("big.txt");
        let unit = "é"; // 2-byte UTF-8 char
        let content = unit.repeat((MAX_TEXT_PREVIEW_BYTES / 2) + 50);
        std::fs::write(&big_path, content.as_bytes()).unwrap();
        let big_s = big_path.to_string_lossy().to_string();

        let res = api_handle(&hive, make_req("/api/file-preview", &[("path", &big_s)], &[("authorization", &auth)]));
        assert_eq!(res.status, 200);
        let j: Value = serde_json::from_slice(&res.body).unwrap();
        assert_eq!(j["kind"], "text");
        assert_eq!(j["truncated"], true);
        assert!(j["size"].as_u64().unwrap() > MAX_TEXT_PREVIEW_BYTES as u64);
        let got = j["content"].as_str().unwrap();
        assert!(got.len() <= MAX_TEXT_PREVIEW_BYTES);
        assert!(!got.contains('\u{FFFD}'));

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn preview_falls_back_to_online_mac_node_when_missing_on_server() {
        let (hive, state) = test_hive("remote-mac");
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        hive.db.run(
            "insert into nodes(id,kind,name,notes,tools,seen,version,meta) values('mac-1','mac','Test Mac','','[]',?,'1','{}')",
            args!(crate::db::now()),
        );
        let h_bg = hive.clone();
        let responder = std::thread::spawn(move || {
            for _ in 0..100 {
                if let Some(c) = h_bg.db.get("select id, tool, args from calls where node='mac-1' and status='queued' order by id limit 1", &[]) {
                    assert_eq!(s(&c["tool"]), "mac_get_file");
                    let payload = json!({ "data": hive_protocol::b64::encode(b"# From Mac\n"), "name": "notes.md" });
                    h_bg.db.run("update calls set status='done', result=? where id=?", args!(payload.to_string(), c["id"].clone()));
                    h_bg.bump();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });

        let res = api_handle(
            &hive,
            make_req("/api/file-preview", &[("path", "/Users/you/Desktop/notes.md")], &[("authorization", &auth)]),
        );
        responder.join().unwrap();
        assert_eq!(res.status, 200);
        let j: Value = serde_json::from_slice(&res.body).unwrap();
        assert_eq!(j["source"], "mac");
        assert_eq!(j["kind"], "markdown");
        assert_eq!(j["name"], "notes.md");
        assert_eq!(j["content"], "# From Mac\n");

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn preview_raw_serves_file_uri_work_png_cleanly() {
        let (hive, state) = test_hive("work-png");
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let work_dir = state.join("work").join("3446-session");
        std::fs::create_dir_all(&work_dir).unwrap();
        let png_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01";
        let png_path = work_dir.join("render preview.png");
        std::fs::write(&png_path, png_bytes).unwrap();
        let file_uri = format!("file://{}?v=1", png_path.to_string_lossy().replace(' ', "%20"));

        let res = api_handle(
            &hive,
            make_req("/api/file-preview", &[("path", &file_uri), ("raw", "1")], &[("authorization", &auth)]),
        );
        assert_eq!(res.status, 200);
        assert_eq!(res.ctype, "image/png");
        assert!(res.headers.iter().any(|(k, v)| k == "Content-Disposition" && v == "inline; filename=\"render preview.png\""));
        assert_eq!(res.body, png_bytes);

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn parse_target_strips_line_col_suffixes_and_classifies_new_extensions() {
        assert_eq!(
            parse_target_with_opts("gates.rs:440", true).unwrap(),
            ParsedTarget { path: "gates.rs".into(), anchor: Some("L440".into()) }
        );
        assert_eq!(
            parse_target_with_opts("Exp 20/AUDIT.md:12:4", true).unwrap(),
            ParsedTarget { path: "Exp 20/AUDIT.md".into(), anchor: Some("L12".into()) }
        );
        assert_eq!(
            parse_target_with_opts("./verify_all.sh:9", true).unwrap(),
            ParsedTarget { path: "verify_all.sh".into(), anchor: Some("L9".into()) }
        );
        assert_eq!(
            parse_target_with_opts("C:\\repo\\main.rs:88:2", false).unwrap(),
            ParsedTarget { path: "C:\\repo\\main.rs".into(), anchor: Some("L88".into()) }
        );
        for ext in ["lean", "rb", "php", "lua", "zig", "nix", "tex", "bib", "Makefile", "Dockerfile"] {
            assert_eq!(classify_ext(ext).map(|(k, _)| k), Some("code"), "expected code for {ext}");
        }
    }

    #[test]
    fn preview_relative_project_base_dir_shallow_lookup_and_traversal_block() {
        let (hive, state) = test_hive("rel-proj");
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let proj_dir = state.join("work").join("physics");
        let nested = proj_dir.join("Exp 20").join("AUDIT");
        let ignored = proj_dir.join("target").join("debug");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&ignored).unwrap();
        std::fs::write(proj_dir.join("ARCHITECTURE_OVERVIEW.md"), "# Architecture\n").unwrap();
        std::fs::write(proj_dir.join("Makefile"), "all:\n\techo hi\n").unwrap();
        std::fs::write(nested.join("Proof.lean"), "theorem t : True := trivial\n").unwrap();
        std::fs::write(ignored.join("hidden_build.rs"), "// skip target\n").unwrap();
        std::fs::write(state.join("hive.db"), "secret-db").unwrap();

        // Direct relative file via project + :line anchor
        let r1 = api_handle(&hive, make_req("/api/file-preview", &[("path", "./ARCHITECTURE_OVERVIEW.md:1"), ("project", "physics")], &[("authorization", &auth)]));
        assert_eq!(r1.status, 200);
        let j1: Value = serde_json::from_slice(&r1.body).unwrap();
        assert_eq!(j1["kind"], "markdown");
        assert_eq!(j1["anchor"], "L1");
        assert_eq!(j1["content"], "# Architecture\n");

        // Extensionless Makefile classified as code
        let r_mk = api_handle(&hive, make_req("/api/file-preview", &[("path", "Makefile"), ("project", "physics")], &[("authorization", &auth)]));
        assert_eq!(r_mk.status, 200);
        let j_mk: Value = serde_json::from_slice(&r_mk.body).unwrap();
        assert_eq!((j_mk["kind"].as_str(), j_mk["language"].as_str()), (Some("code"), Some("makefile")));

        // Bare filename shallow lookup finds nested Proof.lean:1:3
        let r2 = api_handle(&hive, make_req("/api/file-preview", &[("path", "Proof.lean:1:3"), ("project", "physics")], &[("authorization", &auth)]));
        assert_eq!(r2.status, 200);
        let j2: Value = serde_json::from_slice(&r2.body).unwrap();
        assert_eq!((j2["kind"].as_str(), j2["language"].as_str(), j2["anchor"].as_str()), (Some("code"), Some("lean"), Some("L1")));

        // Skips target/ during shallow walk
        let r_skip = api_handle(&hive, make_req("/api/file-preview", &[("path", "hidden_build.rs"), ("project", "physics")], &[("authorization", &auth)]));
        assert_eq!(r_skip.status, 404);

        // Relative resolution via base_dir
        let base_s = nested.to_string_lossy().to_string();
        let r3 = api_handle(&hive, make_req("/api/file-preview", &[("path", "Proof.lean"), ("base_dir", &base_s)], &[("authorization", &auth)]));
        assert_eq!(r3.status, 200);

        // Path traversal escaping root is rejected with 403
        let r_trav = api_handle(&hive, make_req("/api/file-preview", &[("path", "../hive.db"), ("project", "physics")], &[("authorization", &auth)]));
        assert!(matches!(r_trav.status, 400 | 403), "expected 400/403, got {}", r_trav.status);
        let r_trav2 = api_handle(&hive, make_req("/api/file-preview", &[("path", "Exp 20/../../../hive.db"), ("project", "physics")], &[("authorization", &auth)]));
        assert!(matches!(r_trav2.status, 400 | 403), "expected 400/403, got {}", r_trav2.status);

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn preview_classifies_media_and_supports_head_and_range_streaming() {
        let (hive, state) = test_hive("media-range");
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        for (ext, kind, mime) in [
            ("mp4", "video", "video/mp4"),
            ("m4v", "video", "video/mp4"),
            ("mov", "video", "video/quicktime"),
            ("webm", "video", "video/webm"),
            ("ogv", "video", "video/ogg"),
            ("mp3", "audio", "audio/mpeg"),
            ("m4a", "audio", "audio/mp4"),
            ("wav", "audio", "audio/wav"),
            ("ogg", "audio", "audio/ogg"),
            ("flac", "audio", "audio/flac"),
            ("aac", "audio", "audio/aac"),
        ] {
            assert_eq!(classify_ext(ext).map(|(k, _)| k), Some(kind), "classify_ext({ext})");
            assert_eq!(preview_mime(&format!("sample.{ext}"), &[]), mime, "preview_mime({ext})");
        }

        let mp4 = state.join("demo.mp4");
        std::fs::write(&mp4, b"0123456789ABCDEF").unwrap();
        let mp4_s = mp4.to_string_lossy().to_string();

        // Metadata call reports video kind, preserves extension in raw_url, and keeps /api/files/* direct
        let meta = api_handle(&hive, make_req("/api/file-preview", &[("path", &mp4_s)], &[("authorization", &auth)]));
        assert_eq!(meta.status, 200);
        let mj: Value = serde_json::from_slice(&meta.body).unwrap();
        assert_eq!((mj["kind"].as_str(), mj["size"].as_u64(), mj["content"].is_null()), (Some("video"), Some(16), true));
        assert_eq!(mj["raw_url"], format!("/api/file-preview/demo.mp4?path={}&raw=1", url_encode(&mp4_s)));
        assert_eq!(MEDIA_RANGE_CHUNK_BYTES, 4 * 1024 * 1024);
        assert!(is_media_name("clip.mp4") && is_media_name("voice.m4a") && !is_media_name("notes.md"));
        let named_raw = handle(&hive, &make_req("/api/file-preview/demo.mp4", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth)]));
        assert_eq!((named_raw.status, named_raw.ctype.as_str(), named_raw.body.as_slice()), (200, "video/mp4", &b"0123456789ABCDEF"[..]));
        std::fs::create_dir_all(state.join("files")).unwrap();
        std::fs::write(state.join("files").join("launch-demo.mp4"), b"0123456789ABCDEF").unwrap();
        let api_vid_j: Value = serde_json::from_slice(&api_handle(&hive, make_req("/api/file-preview", &[("path", "/api/files/launch-demo.mp4")], &[("authorization", &auth)])).body).unwrap();
        assert_eq!((api_vid_j["kind"].as_str(), api_vid_j["raw_url"].as_str()), (Some("video"), Some("/api/files/launch-demo.mp4")));

        // Media > 4 MB returns 206 capped to 4 MB on unranged GET & open-ended Range, full 200 on HEAD & download=1
        let (big_mp4, big_len) = (state.join("big-demo.mp4"), MEDIA_RANGE_CHUNK_BYTES + 4096);
        std::fs::write(&big_mp4, vec![0x42u8; big_len as usize]).unwrap();
        let big_s = big_mp4.to_string_lossy().to_string();
        let unranged = api_handle(&hive, make_req("/api/file-preview", &[("path", &big_s), ("raw", "1")], &[("authorization", &auth)]));
        assert_eq!((unranged.status, unranged.body.len() as u64), (206, MEDIA_RANGE_CHUNK_BYTES));
        assert!(unranged.headers.contains(&("Content-Range".into(), format!("bytes 0-{}/{big_len}", MEDIA_RANGE_CHUNK_BYTES - 1))));
        let open_rng = api_handle(&hive, make_req("/api/file-preview", &[("path", &big_s), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=1024-")]));
        assert_eq!((open_rng.status, open_rng.body.len() as u64), (206, MEDIA_RANGE_CHUNK_BYTES));
        assert!(open_rng.headers.contains(&("Content-Range".into(), format!("bytes 1024-{}/{big_len}", 1024 + MEDIA_RANGE_CHUNK_BYTES - 1))));
        let mut h_big = make_req("/api/file-preview", &[("path", &big_s), ("raw", "1")], &[("authorization", &auth)]);
        h_big.method = "HEAD".into();
        let hbr = api_handle(&hive, h_big);
        assert_eq!((hbr.status, hbr.body.len()), (200, 0));
        assert!(hbr.headers.contains(&("Content-Length".into(), big_len.to_string())));
        let dl_big = api_handle(&hive, make_req("/api/file-preview", &[("path", &big_s), ("raw", "1"), ("download", "1")], &[("authorization", &auth)]));
        assert_eq!((dl_big.status, dl_big.body.len() as u64), (200, big_len));

        // Range 206 GET
        let r206 = api_handle(&hive, make_req("/api/file-preview", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=4-9")]));
        assert_eq!((r206.status, r206.ctype.as_str(), r206.body.as_slice()), (206, "video/mp4", &b"456789"[..]));
        assert!(r206.headers.contains(&("Content-Range".into(), "bytes 4-9/16".into())));
        assert!(r206.headers.contains(&("Accept-Ranges".into(), "bytes".into())));

        // Out-of-range 416 GET
        let r416 = api_handle(&hive, make_req("/api/file-preview", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=20-25")]));
        assert_eq!(r416.status, 416);
        assert!(r416.headers.contains(&("Content-Range".into(), "bytes */16".into())));

        // HEAD without Range returns exact Content-Length and empty body
        let mut h_full = make_req("/api/file-preview", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth)]);
        h_full.method = "HEAD".into();
        let hr = api_handle(&hive, h_full);
        assert_eq!((hr.status, hr.ctype.as_str(), hr.body.len()), (200, "video/mp4", 0));
        assert!(hr.headers.contains(&("Content-Length".into(), "16".into())));
        assert!(hr.headers.contains(&("Accept-Ranges".into(), "bytes".into())));

        // HEAD with Range returns 206, slice Content-Length, Content-Range, empty body
        let mut h_part = make_req("/api/file-preview", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=2-5")]);
        h_part.method = "HEAD".into();
        let hpr = api_handle(&hive, h_part);
        assert_eq!((hpr.status, hpr.body.len()), (206, 0));
        assert!(hpr.headers.contains(&("Content-Length".into(), "4".into())));
        assert!(hpr.headers.contains(&("Content-Range".into(), "bytes 2-5/16".into())));

        // Remote fallback supports Range slicing
        hive.db.run(
            "insert into nodes(id,kind,name,notes,tools,seen,version,meta) values('mac-r','mac','Test Mac','','[]',?,'1','{}')",
            args!(crate::db::now()),
        );
        let h_bg = hive.clone();
        let responder = std::thread::spawn(move || {
            for _ in 0..100 {
                if let Some(c) = h_bg.db.get("select id from calls where node='mac-r' and status='queued' order by id limit 1", &[]) {
                    let payload = json!({ "data": hive_protocol::b64::encode(b"abcdefghij"), "name": "clip.mp4" });
                    h_bg.db.run("update calls set status='done', result=? where id=?", args!(payload.to_string(), c["id"].clone()));
                    h_bg.bump();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });
        let rem = api_handle(&hive, make_req("/api/file-preview", &[("path", "/Users/you/Movies/clip.mp4"), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=3-6")]));
        responder.join().unwrap();
        assert_eq!((rem.status, rem.ctype.as_str(), rem.body.as_slice()), (206, "video/mp4", &b"defg"[..]));
        assert!(rem.headers.contains(&("Content-Range".into(), "bytes 3-6/10".into())));

        std::fs::remove_dir_all(state).ok();
    }
}
