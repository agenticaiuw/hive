use crate::http::Req;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ParsedTarget {
    pub(super) path: String,
    pub(super) anchor: Option<String>,
}

pub(in crate::api) fn is_media_name(name: &str) -> bool {
    matches!(classify_ext(&ext_of(name)), Some(("video" | "audio", _)))
}

pub(in crate::api) fn should_trade_preview_key(req: &Req) -> bool {
    !matches!(req.q("raw"), "1" | "true")
        && !req.headers.contains_key("range")
        && !req.headers.contains_key("authorization")
}

pub(in crate::api) fn url_encode(input: &str) -> String {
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
pub(in crate::api) fn location_without_key(req: &Req) -> String {
    let mut pairs: Vec<(&String, &String)> = req.query.iter().filter(|(k, _)| k.as_str() != "key").collect();
    if pairs.is_empty() { return req.path.clone(); }
    pairs.sort_by(|a, b| a.0.cmp(b.0));
    let qs = pairs.into_iter().map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v))).collect::<Vec<_>>().join("&");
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

pub(super) fn is_windows_drive_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

fn split_anchor(input: &str, existing: &mut Option<String>) -> String {
    if let Some((before, frag)) = input.split_once('#') {
        let f = frag.trim();
        if !f.is_empty() && existing.is_none() { *existing = Some(f.to_string()); }
        before.to_string()
    } else {
        input.to_string()
    }
}

pub(super) fn is_absolute_target(clean: &str) -> bool {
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
                    if existing.is_none() { *existing = Some(format!("L{line}")); }
                    return format!("{}{head2}", &input[..sep_idx]);
                }
            }
            if existing.is_none() { *existing = Some(format!("L{last}")); }
            return format!("{}{head}", &input[..sep_idx]);
        }
    }
    input.to_string()
}

#[cfg(test)]
pub(super) fn parse_target(raw: &str) -> Result<ParsedTarget, String> {
    parse_target_with_opts(raw, false)
}

pub(super) fn parse_target_with_opts(raw: &str, allow_relative: bool) -> Result<ParsedTarget, String> {
    if raw.contains('\0') { return Err("Invalid path.".into()); }
    let trimmed = raw.trim();
    if trimmed.is_empty() { return Err("Missing path parameter.".into()); }
    let mut anchor: Option<String> = None;
    let mut work = split_anchor(trimmed, &mut anchor);

    if work.len() >= 12 && work[..12].eq_ignore_ascii_case("hive://file?") {
        let qs = &work[12..];
        let val = qs.split('&').find_map(|kv| kv.strip_prefix("path=")).unwrap_or("");
        if val.is_empty() { return Err("Missing path in hive://file URL.".into()); }
        work = percent_decode(val);
        work = split_anchor(&work, &mut anchor);
    } else if work.len() >= 8 && work[..8].eq_ignore_ascii_case("hive:///") {
        work = percent_decode(&work[7..]);
        if let Some(rest) = work.strip_prefix("/~/") { work = format!("~/{rest}"); }
        work = split_anchor(&work, &mut anchor);
    } else if work.len() >= 7 && work[..7].eq_ignore_ascii_case("file://") {
        let mut rest = &work[7..];
        if rest.len() >= 10 && rest[..9].eq_ignore_ascii_case("localhost") && rest.as_bytes()[9] == b'/' { rest = &rest[9..]; }
        if let Some((before, _)) = rest.split_once('?') { rest = before; }
        work = percent_decode(rest);
        if work.starts_with('/') && is_windows_drive_path(&work[1..]) { work = work[1..].to_string(); }
        work = split_anchor(&work, &mut anchor);
    } else {
        work = percent_decode(&work);
        work = split_anchor(&work, &mut anchor);
    }

    let mut clean = work.trim().to_string();
    if clean.starts_with("/api/files/") {
        if let Some((before, _)) = clean.split_once('?') { clean = before.to_string(); }
    }
    clean = split_line_suffix(&clean, &mut anchor);
    clean = clean.trim().to_string();
    if clean.is_empty() || clean.contains('\0') || clean.contains('\r') || clean.contains('\n') {
        return Err("Invalid path.".into());
    }
    if !is_absolute_target(&clean) {
        if !allow_relative { return Err("Path must be absolute, ~/..., or /api/files/...".into()); }
        while let Some(rest) = clean.strip_prefix("./").or_else(|| clean.strip_prefix(".\\")) { clean = rest.to_string(); }
        if clean.is_empty() { return Err("Invalid path.".into()); }
    }
    Ok(ParsedTarget { path: clean, anchor })
}

pub(super) fn file_name_of(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().filter(|s| !s.is_empty()).unwrap_or("file").to_string()
}

pub(super) fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub(super) fn classify_ext(ext: &str) -> Option<(&'static str, &'static str)> {
    match ext {
        "md" | "markdown" | "mdx" => Some(("markdown", "markdown")),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "heic" => Some(("image", "")),
        "mp4" => Some(("video", "mp4")), "m4v" => Some(("video", "m4v")), "mov" => Some(("video", "mov")),
        "webm" => Some(("video", "webm")), "ogv" => Some(("video", "ogv")),
        "mp3" => Some(("audio", "mp3")), "m4a" => Some(("audio", "m4a")), "wav" => Some(("audio", "wav")),
        "ogg" => Some(("audio", "ogg")), "flac" => Some(("audio", "flac")), "aac" => Some(("audio", "aac")),
        "pdf" => Some(("pdf", "")), "html" | "htm" => Some(("html", "html")),
        "rs" => Some(("code", "rust")), "swift" => Some(("code", "swift")), "ts" => Some(("code", "typescript")),
        "tsx" => Some(("code", "tsx")), "js" | "mjs" | "cjs" => Some(("code", "javascript")), "jsx" => Some(("code", "jsx")),
        "svelte" => Some(("code", "svelte")), "py" => Some(("code", "python")), "sql" => Some(("code", "sql")),
        "json" => Some(("code", "json")), "toml" => Some(("code", "toml")), "yaml" | "yml" => Some(("code", "yaml")),
        "css" => Some(("code", "css")), "scss" => Some(("code", "scss")), "sh" | "zsh" | "bash" => Some(("code", "shell")),
        "go" => Some(("code", "go")), "java" => Some(("code", "java")), "kt" => Some(("code", "kotlin")),
        "c" | "h" => Some(("code", "c")), "cpp" => Some(("code", "cpp")), "lean" => Some(("code", "lean")),
        "rb" => Some(("code", "ruby")), "php" => Some(("code", "php")), "lua" => Some(("code", "lua")),
        "zig" => Some(("code", "zig")), "nix" => Some(("code", "nix")), "tex" => Some(("code", "latex")),
        "bib" => Some(("code", "bibtex")), "makefile" | "Makefile" => Some(("code", "makefile")),
        "dockerfile" | "Dockerfile" => Some(("code", "dockerfile")), "xml" => Some(("code", "xml")),
        "graphql" => Some(("code", "graphql")), "csv" => Some(("code", "csv")), "tsv" => Some(("code", "tsv")),
        "txt" | "log" | "ini" | "cfg" | "conf" => Some(("text", "text")),
        _ => None,
    }
}

pub(super) fn preview_mime(name: &str, bytes: &[u8]) -> &'static str {
    match ext_of(name).as_str() {
        "md" | "markdown" | "mdx" => "text/markdown; charset=utf-8",
        "pdf" => "application/pdf", "html" | "htm" => "text/html; charset=utf-8",
        "json" => "application/json", "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" | "scss" => "text/css; charset=utf-8", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp", "gif" => "image/gif", "svg" => "image/svg+xml", "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4", "mov" => "video/quicktime", "webm" => "video/webm", "ogv" => "video/ogg",
        "mp3" => "audio/mpeg", "m4a" => "audio/mp4", "wav" => "audio/wav", "ogg" => "audio/ogg",
        "flac" => "audio/flac", "aac" => "audio/aac", "xml" => "application/xml; charset=utf-8",
        "csv" => "text/csv; charset=utf-8", "tsv" => "text/tab-separated-values; charset=utf-8",
        ext if matches!(classify_ext(ext).or_else(|| classify_ext(name)), Some(("code" | "text", _))) => "text/plain; charset=utf-8",
        _ => {
            let probe = &bytes[..bytes.len().min(4096)];
            if !probe.contains(&0) && std::str::from_utf8(probe).is_ok() { "text/plain; charset=utf-8" } else { "application/octet-stream" }
        }
    }
}
