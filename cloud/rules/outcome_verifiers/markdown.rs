//! Markdown and HTML structure scanners for visible outcome analysis.

use super::super::verifiers::strip_markdown_code;

pub(super) fn strip_html_comments(text: &str) -> String {
    if !text.contains("<!--") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut fence = None::<char>;
    let mut in_comment = false;
    for raw in text.lines() {
        let t = raw.trim_start();
        if let Some(fc) = fence {
            if t.starts_with(fc) && t.chars().take_while(|&c| c == fc).count() >= 3 {
                fence = None;
            }
            out.push_str(raw);
            out.push('\n');
            continue;
        }
        if !in_comment {
            if let Some((fc, rest)) = t
                .strip_prefix("```")
                .map(|r| ('`', r))
                .or_else(|| t.strip_prefix("~~~").map(|r| ('~', r)))
            {
                if !rest.contains(if fc == '`' { "```" } else { "~~~" }) {
                    fence = Some(fc);
                }
                out.push_str(raw);
                out.push('\n');
                continue;
            }
        }
        let mut s = raw;
        while !s.is_empty() {
            if in_comment {
                if let Some(end) = s.find("-->") {
                    in_comment = false;
                    s = &s[end + 3..];
                } else {
                    s = "";
                }
            } else if let Some(start) = s.find("<!--") {
                out.push_str(&s[..start]);
                in_comment = true;
                s = &s[start + 4..];
            } else {
                out.push_str(s);
                s = "";
            }
        }
        out.push('\n');
    }
    out
}

pub(super) fn find_details_open_outside_code(text: &str) -> Option<usize> {
    let mut offset = 0usize;
    let mut fence = None::<char>;
    for raw in text.split_inclusive('\n') {
        let t = raw.trim_start();
        if let Some(fc) = fence {
            if t.starts_with(fc) && t.chars().take_while(|&c| c == fc).count() >= 3 {
                fence = None;
            }
            offset += raw.len();
            continue;
        }
        if let Some((fc, rest)) = t
            .strip_prefix("```")
            .map(|r| ('`', r))
            .or_else(|| t.strip_prefix("~~~").map(|r| ('~', r)))
        {
            if !rest.contains(if fc == '`' { "```" } else { "~~~" }) {
                fence = Some(fc);
            }
            offset += raw.len();
            continue;
        }
        let low = raw.to_ascii_lowercase();
        let bytes = low.as_bytes();
        let mut in_tick = false;
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                in_tick = !in_tick;
                i += 1;
                continue;
            }
            if !in_tick && bytes[i..].starts_with(b"<details") {
                let after = i + "<details".len();
                if bytes
                    .get(after)
                    .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/'))
                {
                    return Some(offset + i);
                }
            }
            i += 1;
        }
        offset += raw.len();
    }
    None
}

pub(super) fn has_fenced_code_block(text: &str) -> bool {
    let mut open = None::<char>;
    for raw in text.lines() {
        let t = raw.trim_start();
        if let Some(fc) = open {
            if t.starts_with(fc) && t.chars().take_while(|&c| c == fc).count() >= 3 {
                return true;
            }
        } else if let Some((fc, rest)) = t
            .strip_prefix("```")
            .map(|r| ('`', r))
            .or_else(|| t.strip_prefix("~~~").map(|r| ('~', r)))
        {
            if rest.contains(if fc == '`' { "```" } else { "~~~" }) {
                return true;
            }
            open = Some(fc);
        }
    }
    false
}

pub(super) fn has_markdown_table(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    for pair in lines.windows(2) {
        let (hdr, sep) = (pair[0], pair[1]);
        if hdr.contains('|') && sep.contains('|') {
            let dashes = sep.bytes().filter(|&b| b == b'-').count();
            let valid_sep = dashes >= 3
                && sep
                    .bytes()
                    .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'));
            if valid_sep {
                return true;
            }
        }
    }
    false
}

pub(super) fn is_list_item_line(line: &str) -> bool {
    let t = line.trim_start();
    if ["- ", "* ", "• ", "– ", "— "].iter().any(|p| t.starts_with(p)) {
        return true;
    }
    let d = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    (1..=3).contains(&d) && (t[d..].starts_with(". ") || t[d..].starts_with(") "))
}

pub(super) fn has_markdown_heading(text: &str) -> bool {
    text.lines().any(|raw| {
        let t = raw.trim_start();
        let n = t.bytes().take_while(|&b| b == b'#').count();
        (1..=4).contains(&n) && t[n..].starts_with(' ') && !t[n..].trim().is_empty()
    })
}

pub(super) fn has_media_ref(text: &str) -> bool {
    let clean = strip_markdown_code(text);
    let low = clean.to_ascii_lowercase();
    if low.contains("/api/files/") || low.contains("<video") {
        return true;
    }
    let mut p = 0usize;
    while let Some(rel) = low[p..].find("<img") {
        let a = p + rel + 4;
        if low
            .as_bytes()
            .get(a)
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>'))
        {
            return true;
        }
        p = a;
    }
    let mut m = 0usize;
    while let Some(rel) = clean[m..].find("![") {
        let at = m + rel;
        if let Some(cb) = clean[at + 2..].find("](").filter(|&c| !clean[at + 2..at + 2 + c].contains('\n')) {
            let u = at + 2 + cb + 2;
            if let Some(cp) = clean[u..].find(')') {
                let tgt = &clean[u..u + cp];
                if !tgt.trim().is_empty() && !tgt.contains('\n') {
                    return true;
                }
            }
        }
        m = at + 2;
    }
    false
}

pub(super) fn has_clickable_link(text: &str) -> bool {
    let clean = strip_markdown_code(text);
    if clean.contains("http://") || clean.contains("https://") || clean.contains("hive://") {
        return true;
    }
    let mut pos = 0usize;
    while let Some(rel) = clean[pos..].find("](") {
        let cb = pos + rel;
        let has_open = clean[..cb].rfind('[').is_some_and(|ob| !clean[ob + 1..cb].contains('\n'));
        let u_start = cb + 2;
        if has_open {
            if let Some(cp) = clean[u_start..].find(')') {
                let tgt = clean[u_start..u_start + cp].trim();
                if !tgt.is_empty() && !tgt.contains('\n') {
                    return true;
                }
            }
        }
        pos = u_start;
    }
    false
}

pub(super) fn has_delta_arrow(text: &str) -> bool {
    text.contains("->") || text.contains('→') || text.contains("=>") || text.contains('⇒')
}
