//! Visible word counting, file/ref syntax detection, labeled section counting, and task-spec complexity.

use super::super::verifiers::{extract_url_hosts, strip_markdown_code};

pub(super) fn count_visible_words(text: &str) -> usize {
    let mut out = String::with_capacity(text.len());
    let (mut i, b) = (0usize, text.as_bytes());
    while i < b.len() {
        if b[i] == b'<' {
            if let Some(end) = text[i + 1..].find('>') {
                out.push(' ');
                i += end + 2;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out.split_whitespace()
        .filter(|t| {
            let trimmed = t.trim_matches(|c: char| !c.is_alphanumeric());
            !trimmed.is_empty()
        })
        .count()
}

fn is_file_or_ref_syntax(raw: &str, in_backticks: bool) -> bool {
    let tok = raw.trim().trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';' | ':' | '"' | '\'' | '!' | '?'));
    if tok.len() < 3 || tok.contains(' ') {
        return false;
    }
    let low = tok.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") || low.starts_with("hive://") || low.starts_with("/api/files/") {
        return false;
    }
    if tok.contains('/') {
        let segs: Vec<&str> = tok.split('/').filter(|s| !s.is_empty()).collect();
        let alpha_segs = segs.iter().filter(|s| s.bytes().any(|b| b.is_ascii_alphabetic())).count();
        return alpha_segs >= 2 || (segs.len() >= 2 && segs.last().is_some_and(|s| s.contains('.')));
    }
    if let Some((stem, ext)) = tok.rsplit_once('.') {
        let ext_ok = (2..=5).contains(&ext.len())
            && ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && ext.bytes().any(|b| b.is_ascii_lowercase());
        let stem_clean = stem.trim_start_matches('.');
        let stem_ok = stem_clean.len() >= 2
            && stem_clean.bytes().any(|b| b.is_ascii_alphabetic())
            && stem_clean.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
        if ext_ok && stem_ok {
            if !in_backticks && !extract_url_hosts(tok).is_empty() {
                return false;
            }
            return true;
        }
    }
    if in_backticks && tok.len() >= 5 && tok.contains('-') && tok.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')) {
        let parts: Vec<&str> = tok.split('-').filter(|p| !p.is_empty()).collect();
        return parts.len() >= 2 && parts.iter().all(|p| p.bytes().any(|b| b.is_ascii_alphabetic()));
    }
    false
}

pub(super) fn count_file_tokens(visible: &str) -> (usize, usize) {
    let (mut bt_count, mut prose_count) = (0usize, 0usize);
    let mut in_tick = false;
    let mut buf = String::new();
    let mut prose = String::with_capacity(visible.len());
    for ch in visible.chars() {
        if ch == '`' {
            if in_tick {
                if is_file_or_ref_syntax(&buf, true) {
                    bt_count += 1;
                }
                buf.clear();
            }
            in_tick = !in_tick;
            prose.push(' ');
        } else if in_tick {
            buf.push(ch);
        } else {
            prose.push(ch);
        }
    }
    for raw in prose.split_whitespace() {
        if is_file_or_ref_syntax(raw, false) {
            prose_count += 1;
        }
    }
    (bt_count, prose_count)
}

pub(super) fn count_labeled_sections(visible: &str) -> usize {
    let clean = strip_markdown_code(visible);
    let mut count = 0usize;
    for raw in clean.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        // Check sentence/segment starts within the line (`Label: ...` or `**Label:** ...`).
        for seg in line.split(". ") {
            let s = seg.trim().trim_start_matches(['*', '_', '-', '•', ' ']);
            if let Some((lhs, rhs)) = s.split_once(':') {
                let label = lhs.trim().trim_end_matches(['*', '_']).trim();
                let words: Vec<&str> = label.split_whitespace().collect();
                let label_ok = (1..=3).contains(&words.len())
                    && label.len() <= 28
                    && label.bytes().all(|b| b.is_ascii_alphabetic() || matches!(b, b' ' | b'-' | b'/'))
                    && label.bytes().any(|b| b.is_ascii_alphabetic());
                let rhs_words = rhs.split_whitespace().count();
                if label_ok && rhs_words >= 3 {
                    count += 1;
                }
            }
        }
    }
    count
}

fn clean_task_spec(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        let t = line.trim();
        let tl = t.to_ascii_lowercase();
        if t.is_empty()
            || t.starts_with('>')
            || tl.starts_with("attachment:")
            || tl.starts_with("rules (")
            || tl.starts_with("- r")
            || tl.starts_with("context:")
            || tl.starts_with("project summary:")
        {
            continue;
        }
        let mut rest = t;
        while let Some(pos) = rest.find('[') {
            out.push_str(&rest[..pos]);
            let after = &rest[pos + 1..];
            let alow = after.to_ascii_lowercase();
            if (alow.starts_with("image ") || alow.starts_with("attachment:") || alow.starts_with("file:"))
                && after.contains(']')
            {
                let close = after.find(']').unwrap();
                out.push(' ');
                rest = &after[close + 1..];
                continue;
            }
            out.push('[');
            rest = after;
        }
        out.push_str(rest);
        out.push('\n');
    }
    out
}

/// Pure structural complexity detector for substantive tasks (zero hardcoded English word lists).
pub fn is_structurally_substantive_task(title: &str, quote: &str) -> bool {
    let ct = clean_task_spec(title);
    let cq = clean_task_spec(quote);
    let tw = ct.split_whitespace().count();
    let qw = cq.split_whitespace().count();
    if ct.contains('?') || cq.contains('?') || tw >= 7 || qw >= 12 {
        return true;
    }
    let combined = format!("{ct} {cq}");
    let has_clause_delim = combined.contains(',') || combined.contains(';') || combined.contains(':') || combined.contains('(') || combined.contains('—');
    tw + qw >= 10 && has_clause_delim
}
