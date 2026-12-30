use crate::http::{Req, Res};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub(in crate::api) const MEDIA_RANGE_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

pub(in crate::api) enum ByteRange {
    Full,
    Partial(u64, u64),
    Unsatisfiable,
}

/// Parses an HTTP `Range: bytes=...` header against `total` bytes.
/// Headers without a `bytes=` prefix are ignored (`ByteRange::Full`).
pub(in crate::api) fn parse_byte_range(req: &Req, total: u64, max_chunk: Option<u64>) -> ByteRange {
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

pub(in crate::api) fn range_unsatisfiable(total: u64) -> Res {
    Res::new(416, "text/plain; charset=utf-8", "")
        .header("Content-Range", &format!("bytes */{total}"))
        .header("Accept-Ranges", "bytes")
}

/// Builds a `200`/`206`/`416` response for a local file, skipping body reads on `HEAD`
/// and reading only the requested byte slice on `Range` requests.
pub(in crate::api) fn serve_local_range(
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

pub(super) fn serve_memory_range(req: &Req, bytes: &[u8], ctype: &'static str, disp: &str, max_chunk: Option<u64>, cap_unranged: bool) -> Res {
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

pub(super) fn sanitize_header_filename(name: &str) -> String {
    let cleaned: String = name.chars().filter(|&c| !c.is_control() && !matches!(c, '"' | '\\' | '/')).collect();
    if cleaned.trim().is_empty() { "file".into() } else { cleaned }
}

pub(super) fn truncate_utf8_prefix(bytes: &[u8], cap: usize) -> (&[u8], bool) {
    if bytes.len() <= cap { return (bytes, false); }
    let mut end = cap;
    let floor = cap.saturating_sub(4);
    while end > floor && (bytes[end] & 0b1100_0000) == 0b1000_0000 { end -= 1; }
    (&bytes[..end], true)
}

pub(super) fn read_prefix_and_size(path: &Path, max_bytes: usize) -> std::io::Result<(Vec<u8>, u64)> {
    let mut f = std::fs::File::open(path)?;
    let total = f.metadata()?.len();
    let to_read = (total as usize).min(max_bytes.saturating_add(4));
    let mut buf = vec![0u8; to_read];
    let mut filled = 0;
    while filled < to_read {
        let n = f.read(&mut buf[filled..])?;
        if n == 0 { break; }
        filled += n;
    }
    buf.truncate(filled);
    Ok((buf, total))
}
