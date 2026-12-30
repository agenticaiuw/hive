//! Pure structural verifiers for tangible, owner-viewable task outcomes.
//! Enforces non-empty visible content above `<details>` and rejects abstract filename/status-only
//! engineering meta-summaries on substantive tasks via syntax/structure (zero hardcoded English word lists).

use super::verifiers::{extract_url_hosts, strip_attachment_wrappers, strip_markdown_code, strip_quoted_examples};

#[derive(Debug, Clone, Default)]
pub struct OutcomeSurface {
    pub has_rich_attachment: bool,
    pub has_details: bool,
    pub visible_words: usize,
    pub has_media: bool,
    pub has_fenced_block: bool,
    pub has_table: bool,
    pub has_structured_list: bool,
    pub has_heading: bool,
    pub has_link: bool,
    pub has_delta_arrow: bool,
    pub labeled_sections: usize,
    pub backtick_file_tokens: usize,
    pub prose_file_tokens: usize,
}

impl OutcomeSurface {
    pub fn has_tangible_structure(&self) -> bool {
        self.has_rich_attachment
            || self.has_media
            || self.has_fenced_block
            || self.has_table
            || self.has_structured_list
            || self.has_heading
            || self.has_link
            || self.has_delta_arrow
    }
}

fn strip_html_comments(text: &str) -> String {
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

fn find_details_open_outside_code(text: &str) -> Option<usize> {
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

fn has_fenced_code_block(text: &str) -> bool {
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

fn has_markdown_table(text: &str) -> bool {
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

fn is_list_item_line(line: &str) -> bool {
    let t = line.trim_start();
    if ["- ", "* ", "• ", "– ", "— "].iter().any(|p| t.starts_with(p)) {
        return true;
    }
    let d = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    (1..=3).contains(&d) && (t[d..].starts_with(". ") || t[d..].starts_with(") "))
}

fn has_markdown_heading(text: &str) -> bool {
    text.lines().any(|raw| {
        let t = raw.trim_start();
        let n = t.bytes().take_while(|&b| b == b'#').count();
        (1..=4).contains(&n) && t[n..].starts_with(' ') && !t[n..].trim().is_empty()
    })
}

fn has_media_ref(text: &str) -> bool {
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

fn has_clickable_link(text: &str) -> bool {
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

fn has_delta_arrow(text: &str) -> bool {
    text.contains("->") || text.contains('→') || text.contains("=>") || text.contains('⇒')
}

fn count_visible_words(text: &str) -> usize {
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

fn count_file_tokens(visible: &str) -> (usize, usize) {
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

fn count_labeled_sections(visible: &str) -> usize {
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

/// Extracts purely structural properties of the owner-visible surface above `<details>`.
pub fn analyze_outcome_surface(
    outcome: &str,
    outcome_html: &str,
    outcome_diff: &str,
    controls_json: &str,
) -> OutcomeSurface {
    let uncommented = strip_html_comments(outcome);
    let (visible, has_details) = match find_details_open_outside_code(&uncommented) {
        Some(idx) => (&uncommented[..idx], true),
        None => (uncommented.as_str(), false),
    };
    let (bt_files, prose_files) = count_file_tokens(visible);
    let list_items = visible.lines().filter(|l| is_list_item_line(l)).count();
    OutcomeSurface {
        has_rich_attachment: !outcome_html.trim().is_empty()
            || !outcome_diff.trim().is_empty()
            || !controls_json.trim().is_empty(),
        has_details,
        visible_words: count_visible_words(visible),
        has_media: has_media_ref(visible),
        has_fenced_block: has_fenced_code_block(visible),
        has_table: has_markdown_table(visible),
        has_structured_list: list_items >= 2,
        has_heading: has_markdown_heading(visible),
        has_link: has_clickable_link(visible),
        has_delta_arrow: has_delta_arrow(visible),
        labeled_sections: count_labeled_sections(visible),
        backtick_file_tokens: bt_files,
        prose_file_tokens: prose_files,
    }
}

/// Hard structural gate: blocks `done=true` closures whose visible content above `<details>`
/// is completely empty and no `outcome_html`, `outcome_diff`, or `setting_controls` is attached.
pub fn check_visible_outcome_surface(
    outcome: &str,
    outcome_html: &str,
    outcome_diff: &str,
    controls_json: &str,
) -> Option<String> {
    let s = analyze_outcome_surface(outcome, outcome_html, outcome_diff, controls_json);
    if s.has_rich_attachment || s.has_media || s.has_fenced_block || s.visible_words > 0 {
        return None;
    }
    if s.has_details {
        return Some(
            "Outcome has no visible content above `<details>`: placing everything inside a collapsed `<details>` block leaves the owner nothing to view. Put concrete viewable results, examples, visuals, or diffs directly above `<details>`, and reserve `<details>` only for secondary logs."
                .into(),
        );
    }
    Some(
        "Outcome is empty: render concrete, owner-viewable results directly above `<details>` (such as before/after examples, a visual/screenshot, structured comparison, live output, or `outcome_html` / `outcome_diff`) before closing."
            .into(),
    )
}

/// Pure structural deliverable gate (zero hardcoded English word lists):
/// 1. Blocks empty or `<details>`-only outcomes.
/// 2. Blocks bare 1-3 word closures on structurally substantive tasks.
/// 3. Blocks flat-prose engineering meta-summaries dominated by file/script/ref tokens
///    that omit tangible viewable structure (before/after examples, tables, bulleted breakdowns,
///    code/output blocks, visuals, links, or `outcome_html`/`outcome_diff`).
pub fn check_tangible_outcome_structure(
    title: &str,
    quote: &str,
    outcome: &str,
    outcome_html: &str,
    outcome_diff: &str,
    controls_json: &str,
) -> Option<String> {
    if let Some(err) = check_visible_outcome_surface(outcome, outcome_html, outcome_diff, controls_json) {
        return Some(err);
    }
    let s = analyze_outcome_surface(outcome, outcome_html, outcome_diff, controls_json);
    if s.has_tangible_structure() {
        return None;
    }
    let substantive = is_structurally_substantive_task(title, quote);
    if substantive && s.visible_words <= 3 {
        return Some(
            "Substantive task closed with a bare status word and nothing concrete to view. Render tangible, inspectable deliverables visibly above `<details>` (e.g. concrete before/after examples, rendered visual/screenshot, structured table or bulleted breakdown, live output, or `outcome_html` / `outcome_diff`)."
                .into(),
        );
    }
    let total_file_refs = s.backtick_file_tokens + s.prose_file_tokens;
    let filename_meta_summary = s.labeled_sections < 2
        && (s.backtick_file_tokens >= 3
            || (s.backtick_file_tokens >= 2 && s.has_details)
            || (total_file_refs >= 3 && (s.has_details || substantive)));
    if filename_meta_summary {
        return Some(
            "Outcome reads as an abstract engineering meta-summary listing file/script names without concrete viewable deliverables above `<details>`. Render tangible inspectable substance directly at the top — e.g. concrete before/after examples (`before -> after`), a comparison table or bulleted breakdown, a live output/code snippet, a screenshot/visual, or an `outcome_html` / `outcome_diff` artifact."
                .into(),
        );
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImgRole { Before, After, Neutral }

fn has_ascii_word_ci(low: &str, word: &str) -> bool {
    let b = low.as_bytes();
    let mut from = 0usize;
    while let Some(rel) = low[from..].find(word) {
        let (s, e) = (from + rel, from + rel + word.len());
        if (s == 0 || !b[s - 1].is_ascii_alphanumeric()) && (e == b.len() || !b[e].is_ascii_alphanumeric()) { return true; }
        from = s + 1;
    }
    false
}

fn classify_img_label(text: &str) -> ImgRole {
    let low = text.to_ascii_lowercase();
    let has_before = ["before", "previous", "prev", "old"].iter().any(|w| has_ascii_word_ci(&low, w));
    let has_after = ["after", "updated", "new", "fixed"].iter().any(|w| has_ascii_word_ci(&low, w));
    match (has_before, has_after) {
        (true, false) => ImgRole::Before,
        (false, true) => ImgRole::After,
        _ => ImgRole::Neutral,
    }
}

fn html_attr_ci<'a>(tag: &'a str, tlow: &str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=");
    let mut pos = 0usize;
    while let Some(rel) = tlow[pos..].find(&needle) {
        let idx = pos + rel;
        let left_ok = idx == 0 || tlow.as_bytes()[idx - 1].is_ascii_whitespace();
        if left_ok {
            let after = tag[idx + needle.len()..].trim_start();
            if let Some(q) = after.chars().next().filter(|&c| c == '"' || c == '\'') {
                if let Some(end) = after[1..].find(q) { return Some(after[1..1 + end].trim()); }
            } else {
                let end = after.find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').unwrap_or(after.len());
                return Some(after[..end].trim());
            }
        }
        pos = idx + needle.len();
    }
    None
}

fn extract_visible_images(text: &str, strip_md_code: bool) -> Vec<(String, ImgRole)> {
    if text.trim().is_empty() { return vec![]; }
    let no_comments = strip_html_comments(text);
    let above = match find_details_open_outside_code(&no_comments) {
        Some(idx) => &no_comments[..idx],
        None => no_comments.as_str(),
    };
    let clean = if strip_md_code { strip_markdown_code(above) } else { above.to_string() };
    let low = clean.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut last_img_end = 0usize;
    fn slice_prev(s: &str, start: usize, floor: usize) -> &str {
        let lo = start.saturating_sub(64).max(floor);
        let mut bi = lo;
        while bi < start && !s.is_char_boundary(bi) { bi += 1; }
        &s[bi..start]
    }
    let norm_url = |raw: &str| -> String {
        raw.trim().trim_matches(['<', '>']).split_whitespace().next().unwrap_or("").trim().to_ascii_lowercase()
    };
    fn url_basename(u: &str) -> &str {
        u.split(['?', '#']).next().unwrap_or(u).rsplit('/').next().unwrap_or("")
    }
    let mut pos = 0usize;
    while pos < clean.len() {
        let next_md = clean[pos..].find("![").map(|r| pos + r);
        let next_html = low[pos..].find("<img").map(|r| pos + r);
        match (next_md, next_html) {
            (Some(m), h) if h.is_none_or(|hi| m < hi) => {
                if let Some(cb) = clean[m + 2..].find("](").filter(|&c| !clean[m + 2..m + 2 + c].contains('\n')) {
                    let alt = clean[m + 2..m + 2 + cb].trim();
                    let u_start = m + 2 + cb + 2;
                    if let Some(cp) = clean[u_start..].find(')') {
                        let raw_tgt = &clean[u_start..u_start + cp];
                        if !raw_tgt.trim().is_empty() && !raw_tgt.contains('\n') {
                            let u = norm_url(raw_tgt);
                            if !u.is_empty() {
                                let own = format!("{alt} {}", url_basename(&u));
                                let role = match classify_img_label(&own) {
                                    ImgRole::Neutral => classify_img_label(slice_prev(&clean, m, last_img_end)),
                                    r => r,
                                };
                                out.push((u, role));
                            }
                            last_img_end = u_start + cp + 1;
                            pos = last_img_end;
                            continue;
                        }
                    }
                }
                pos = m + 2;
            }
            (_, Some(h)) => {
                let after = h + 4;
                if low.as_bytes().get(after).is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>')) {
                    if let Some(end_rel) = clean[after..].find('>') {
                        let tag = &clean[h..after + end_rel + 1];
                        let tlow = tag.to_ascii_lowercase();
                        if let Some(src) = html_attr_ci(tag, &tlow, "src") {
                            let u = norm_url(src);
                            if !u.is_empty() {
                                let alt = html_attr_ci(tag, &tlow, "alt").unwrap_or("");
                                let title = html_attr_ci(tag, &tlow, "title").unwrap_or("");
                                let own = format!("{alt} {title} {}", url_basename(&u));
                                let role = match classify_img_label(&own) {
                                    ImgRole::Neutral => classify_img_label(slice_prev(&clean, h, last_img_end)),
                                    r => r,
                                };
                                out.push((u, role));
                            }
                        }
                        last_img_end = after + end_rel + 1;
                        pos = last_img_end;
                        continue;
                    }
                }
                pos = after;
            }
            _ => break,
        }
    }
    out
}

/// Requires at least 2 distinct embedded screenshot URLs visibly above `<details>` —
/// at least one labeled Before (`before`/`previous`/`old`) and a different URL labeled After (`after`/`updated`/`new`/`fixed`).
pub fn check_before_after_screenshots(outcome: &str, outcome_html: &str) -> Option<String> {
    let mut imgs = extract_visible_images(outcome, true);
    if !outcome_html.trim().is_empty() {
        imgs.extend(extract_visible_images(outcome_html, false));
    }
    let mut unique_urls: Vec<String> = Vec::new();
    for (u, _) in &imgs {
        if !unique_urls.contains(u) { unique_urls.push(u.clone()); }
    }
    if unique_urls.len() < 2 {
        return Some(format!(
            "Before & After visual proof required: found {} distinct visible image(s) above `<details>`, need at least 2 distinct screenshot URLs visibly above `<details>` (one labeled Before and a different one labeled After — text-only `Before -> After` prose, After-only shots, or reusing one image URL are not sufficient).",
            unique_urls.len()
        ));
    }
    let before_urls: Vec<&str> = imgs.iter().filter(|(_, r)| *r == ImgRole::Before).map(|(u, _)| u.as_str()).collect();
    let after_urls: Vec<&str> = imgs.iter().filter(|(_, r)| *r == ImgRole::After).map(|(u, _)| u.as_str()).collect();
    let has_distinct_pair = before_urls.iter().any(|b| after_urls.iter().any(|a| a != b));
    if !has_distinct_pair {
        let missing = match (before_urls.is_empty(), after_urls.is_empty()) {
            (true, false) => "missing a visible Before screenshot (only After screenshot(s) found)",
            (false, true) => "missing a visible After screenshot (only Before screenshot(s) found)",
            (true, true) => "visible screenshots are not labeled Before vs After",
            (false, false) => "Before and After labels point to the same image URL instead of two distinct screenshots",
        };
        return Some(format!(
            "Before & After visual proof required: {missing}. Attach at least 2 distinct screenshots visibly above `<details>` — one clearly labeled `Before` and a different screenshot clearly labeled `After` (never text-only `Before -> After` or After-only shots)."
        ));
    }
    None
}

fn clean_task_spec_parts(title: &str, quote: &str) -> (String, String, String) {
    let title_low = strip_markdown_code(&strip_attachment_wrappers(title)).to_ascii_lowercase();
    let raw_quote = strip_markdown_code(&strip_attachment_wrappers(quote));
    let quote_clean: String = strip_quoted_examples(&raw_quote).lines().filter(|line| {
        let l = line.trim().to_ascii_lowercase();
        !l.starts_with("rules (") && !l.starts_with("- r") && !l.starts_with("context:")
            && !l.starts_with("project summary:") && !l.starts_with("subagent tracking")
            && !l.contains("e.g.") && !l.contains("for example") && !l.contains("false positive")
            && !l.contains("never hide") && !l.contains("do not hide") && !l.contains("visual proof check")
            && !l.contains("requests_visual_deliverable")
    }).collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    (title_low, quote_clean, raw_quote.to_ascii_lowercase())
}

fn is_ui_surface_word(w: &str) -> bool {
    let b = if w.ends_with("ss") { w } else { w.strip_suffix('s').unwrap_or(w) };
    matches!(b, "layout" | "styling" | "stylesheet" | "css" | "sidebar" | "navbar" | "modal" | "dialog" | "card" | "dashboard" | "header" | "footer" | "button" | "spacing" | "alignment" | "responsive" | "theme" | "typography" | "component" | "frontend" | "webview" | "swiftui" | "mockup" | "wireframe")
        || w.starts_with("redesign") || w.starts_with("restyle")
}
fn is_backend_only_word(w: &str) -> bool {
    let b = if w.ends_with("ss") { w } else { w.strip_suffix('s').unwrap_or(w) };
    matches!(b, "rust" | "server" | "backend" | "verifier" | "scheduler" | "orchestrator" | "worker" | "harness" | "hook" | "planner" | "database" | "sqlite" | "sql" | "migration" | "schema" | "endpoint" | "graphql" | "cli" | "cargo" | "clippy" | "parser" | "detector" | "classifier" | "mcp" | "gate" | "deterministically")
}
fn is_backend_gate_meta_task(title_low: &str, raw_quote_low: &str) -> bool {
    let has_fe_path = [".html", ".css", ".svelte", ".tsx", ".jsx", ".swift", "product-design/"].iter().any(|p| raw_quote_low.contains(p));
    if has_fe_path { return false; }
    let has_meta_target = ["end_tasks", "end_turn", "gates.rs", "verifiers.rs", "outcome_verifiers", "rules.json", "completion gate", "verifier gate"].iter().any(|k| title_low.contains(k) || raw_quote_low.contains(k));
    let has_enforce_verb = ["enforce", "deterministically", "reject ", "block ", "gate ", "gates "].iter().any(|k| title_low.contains(k));
    has_meta_target && (has_enforce_verb || has_backend_only(title_low))
}
fn has_ui_surface(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_alphanumeric()).any(is_ui_surface_word) || s.contains("ui cleanup") || s.contains("visual cleanup") || s.contains("visual change") || s.contains("visual polish") || s.contains("web ui") || s.contains("mac ui") || s.contains("ios ui")
}
fn has_backend_only(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_alphanumeric()).any(is_backend_only_word) || s.contains(".rs") || s.contains("end_tasks") || s.contains("rules.json") || s.contains("habit miner") || s.contains("preference detection") || s.contains("model routing") || s.contains("model selection") || s.contains("rest api") || s.contains("unit test") || s.contains("rule engine")
}

fn is_non_visual_qa_or_rule_task(title_low: &str) -> bool {
    let t = title_low.trim();
    let is_meta = ["save rule", "add rule", "record rule", "update rule", "save preference", "record preference", "answer ", "explain ", "clarify ", "confirm whether", "check whether", "advise on "]
        .iter().any(|p| t.starts_with(p));
    let mutates_ui = ["implement ", "fix ", "redesign ", "build ", "polish ", "capture ", "mockup ", "render "].iter().any(|k| t.contains(k));
    is_meta && !mutates_ui
}

/// True when `title`/`quote` explicitly asks for Before & After visual/UI/screenshot proof.
pub fn requests_before_after_visual(title: &str, quote: &str) -> bool {
    let (title_low, quote_low, raw_quote_low) = clean_task_spec_parts(title, quote);
    if is_backend_gate_meta_task(&title_low, &raw_quote_low) || is_non_visual_qa_or_rule_task(&title_low) { return false; }
    let spec_low = format!("{title_low} {quote_low}");
    if !["before & after", "before and after", "before/after", "before-and-after", "before vs after", "before vs. after"].iter().any(|p| spec_low.contains(p)) { return false; }
    if !has_ui_surface(&spec_low) && !["screenshot", "screenshots", "visual", "preview", "rendered", "screen", "image", "images", "snapshot", "ui ", " ui", "desktop", "mobile"].iter().any(|k| spec_low.contains(k)) { return false; }
    let has_fe_path = [".html", ".css", ".svelte", ".tsx", ".jsx", ".swift", "product-design/"].iter().any(|p| raw_quote_low.contains(p));
    let title_has_ui = has_ui_surface(&title_low) || ["screenshot", "visual", "ui ", " ui"].iter().any(|k| title_low.contains(k));
    title_has_ui || has_fe_path || !has_backend_only(&title_low)
}

fn is_frontend_ui_diff_path(rel: &str) -> bool {
    let low = rel.trim().to_ascii_lowercase();
    if low.is_empty() || [".test.", ".spec.", "_test.", "/tests/"].iter().any(|t| low.contains(t)) { return false; }
    [".css", ".scss", ".less", ".html", ".htm", ".svelte", ".tsx", ".jsx", ".vue", ".swift"].iter().any(|e| low.ends_with(e))
        || (low.starts_with("product-design/web/") && low.ends_with(".js"))
}

/// True when the task changes a UI/layout/visual surface (via UI keywords in non-backend-only spec OR frontend UI files in `outcome_diff`).
pub fn is_ui_visual_task(title: &str, quote: &str, outcome_diff: &str) -> bool {
    let diff_files: Vec<&str> = outcome_diff.lines().filter_map(|l| l.strip_prefix("+++ b/").map(str::trim)).filter(|p| !p.is_empty()).collect();
    if diff_files.iter().any(|p| is_frontend_ui_diff_path(p)) { return true; }
    let (title_low, quote_low, raw_quote_low) = clean_task_spec_parts(title, quote);
    if diff_files.is_empty() && is_non_visual_qa_or_rule_task(&title_low) { return false; }
    let has_fe_path = [".html", ".css", ".svelte", ".tsx", ".jsx", ".swift", "product-design/web/"].iter().any(|p| raw_quote_low.contains(p));
    let title_backend = has_backend_only(&title_low);
    let title_has_ui = !title_backend && (has_ui_surface(&title_low) || ["ui ", " ui", "visual"].iter().any(|k| title_low.contains(k)));
    if !diff_files.is_empty() && !title_has_ui && !has_fe_path { return false; }
    let quote_backend = [".rs", "cloud/server/", "cloud/rules/", "cargo test", "cargo clippy"].iter().any(|k| raw_quote_low.contains(k));
    if !title_has_ui && !has_fe_path && (title_backend || quote_backend) { return false; }
    let has_ui = title_has_ui || has_fe_path || has_ui_surface(&format!("{title_low} {quote_low}"));
    has_ui && !["endpoint", "rest api", "graphql", "migration", "database", "sql", "schema", "verifier", "unit test", "cli flag"].iter().any(|k| title_low.contains(k))
}

/// True when an outcome passed deterministic structural checks but is still flat unformatted prose
/// on a substantive task — the exact narrow zone where Hive's lightweight semantic verifier checks
/// whether the owner has something tangible to inspect.
pub fn outcome_needs_semantic_deliverable_check(
    title: &str,
    quote: &str,
    outcome: &str,
    outcome_html: &str,
    outcome_diff: &str,
    controls_json: &str,
) -> bool {
    if !is_structurally_substantive_task(title, quote) {
        return false;
    }
    let s = analyze_outcome_surface(outcome, outcome_html, outcome_diff, controls_json);
    if s.has_tangible_structure() || s.labeled_sections >= 2 {
        return false;
    }
    if s.visible_words < 4 || s.visible_words > 75 {
        return false;
    }
    s.has_details || s.backtick_file_tokens >= 1 || s.prose_file_tokens >= 1 || s.visible_words <= 30
}

fn has_any(hay: &str, needles: &[&str]) -> bool { needles.iter().any(|n| hay.contains(n)) }

/// Deterministically rejects passive/parked `Waiting on you` placeholders (<= 1 option and no real
/// interactive multi-choice/input `fields`) that park work, wait on shared compute/another project/time window,
/// or tell the owner to "click when ready" instead of asking for an active owner decision right now.
pub fn check_passive_waiting_placeholder(why: &str, need: &str, options: &[serde_json::Value], fields: &[serde_json::Value]) -> Option<String> {
    if options.len() >= 2
        || fields.len() >= 2
        || fields.iter().any(|f| {
            let k = f["kind"].as_str().unwrap_or("");
            matches!(k, "text" | "toggle") || (k == "choice" && f["options"].as_array().is_some_and(|a| a.len() >= 2))
        })
    {
        return None;
    }
    let (why_l, need_l) = (why.trim().to_ascii_lowercase(), need.trim().to_ascii_lowercase());
    let opt_l = options.first().map(|o| format!("{} {}", o.as_str().unwrap_or_else(|| o["label"].as_str().unwrap_or("")).trim(), o["detail"].as_str().unwrap_or("").trim()).trim().to_ascii_lowercase()).unwrap_or_default();
    let (prompt_l, all_l) = (format!("{why_l} {need_l}"), format!("{why_l} {need_l} {opt_l}"));
    let human_blocker = ["2fa", "mfa", "otp", "passkey", "captcha", "secret", "password", "credential", "login", "oauth", "payment", "billing", "usb", "cable", "biometric", "rollback", "deploy", "publish"].iter().any(|w| has_ascii_word_ci(&prompt_l, w))
        || has_any(&prompt_l, &["touch id", "face id", "api key", "sign in", "sign-in", "log in"]);
    let explicit_park = ["parked", "unpark", "placeholder", "shelved"].iter().any(|w| has_ascii_word_ci(&all_l, w))
        || has_any(&all_l, &["parking lot", "park this", "park for later", "on hold", "hold until", "holding until", "holding this", "defer until", "deferred until", "deferred for later", "saved for later", "paused for later", "no action needed", "nothing needed right now", "no action required right now", "just a reminder", "reminder card"]);
    let passive_wait = has_any(&all_l, &["waiting for", "waiting on", "wait for", "wait until", "pending completion", "whenever "])
        || (has_any(&all_l, &["when ", "once ", "until ", "after "]) && has_any(&all_l, &["finish", "complete", "free", "ready", "availab", "clear", "reset", "replenish", "collected", "done"]));
    let compute_or_window = ["colab", "gpu", "h100", "a100", "l4", "t4", "g4", "epoch", "epochs", "checkpoint", "notebook", "cluster", "tomorrow", "tonight"].iter().any(|w| has_ascii_word_ci(&all_l, w))
        || has_any(&all_l, &["compute unit", "training", "fine-tun", "finetun", "another project", "other project", "other run", "upstream", "background job", "run finish", "job finish", "quota reset", "credits reset", "replenish", "days of", "hours of", "weeks of", "next week", "for later", "capacity"]);
    let passive_cta = has_any(&need_l, &["click below", "click when", "click whenever", "click once", "click to resume", "click to start", "click to unpark", "resume when", "resume whenever", "resume once", "resume later", "start when", "start whenever", "start once", "kick off when", "kick off once", "let me know when", "ping me when", "tell me when", "reply when", "reply once", "confirm once ", "when ready to", "whenever you're ready", "whenever you are ready", "whenever ready"])
        || has_any(&opt_l, &["when ready", "whenever ready", "is free", "is ready", "are ready", "ready to resume", "ready to run", "ready to start", "snapshots ready", "colab free", "gpu free", "resume later", "unpark", "start when", "resume once"])
        || (matches!(opt_l.trim(), "resume" | "resume now" | "ready") && passive_wait);
    if explicit_park || (!human_blocker && (passive_cta || (passive_wait && compute_or_window))) {
        return Some("Rejected passive Waiting-on-you placeholder: `Waiting on you` is strictly for active owner decisions or genuine human-only actions right now (never a parking lot or 'click when ready' reminder). Either park this task silently with `end_tasks(status=\"parked\", ...)` (sets `idle` with zero `Waiting on you` badge and zero owner notification), or declare a shared resource dependency (`writes: [\"gpu:colab\"]`) / `depends_on` so Hive defers it in `waiting_on` and auto-wakes silently when the upstream task finishes.".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_surface_rejects_empty_comment_only_and_details_only_outcomes() {
        for bad in [
            "",
            "   \n\t  ",
            "<!-- internal note only -->",
            "<details><summary>Details</summary>Shipped abc123.</details>",
            "  <DETAILS><summary>Log</summary>All 8 CI checks passed.</DETAILS>",
            "<!-- comment -->\n<details><summary>Details</summary>Hidden answer.</details>",
        ] {
            assert!(
                check_visible_outcome_surface(bad, "", "", "").is_some(),
                "expected rejection for {bad:?}"
            );
        }
        assert!(check_visible_outcome_surface("", "<div>Preview</div>", "", "").is_none());
        assert!(check_visible_outcome_surface("<details><summary>Log</summary>ok</details>", "", "--- a\n+++ b\n", "").is_none());
        assert!(check_visible_outcome_surface("![Shot](/api/files/1)", "", "", "").is_none());
        assert!(check_visible_outcome_surface("```sh\nPASS: 12/12\n```", "", "", "").is_none());
        assert!(check_visible_outcome_surface("Yes — 42ms p99 across 3 runs.", "", "", "").is_none());
        assert!(check_visible_outcome_surface("中文摘要 — 已完成。\n<details><summary>Log</summary>ok</details>", "", "", "").is_none());
    }

    #[test]
    fn tangible_structure_rejects_hollow_filename_ci_summaries_and_bare_done_on_substantive_tasks() {
        let hollow_meta = "Compiled active engineering and UI/design rules into executable DOM (`ui-verify.mjs`), pixel/layout (`mockup-verify.mjs`), AST/structural (`.hive/check-structure.mjs`), and schema/eval verifiers wired into `scripts/verify-ci.sh`, retired script-compiled rules from prose prompt budgets, and guarded against miscompiling non-command prohibitions.\n\nShipped to `origin/main` and live on `hive-server` with all 8 local CI checks passing.\n\n<details>\n<summary>Details</summary>\n- Commits: `731abb91`\n</details>";
        let err = check_tangible_outcome_structure(
            "Compile and enforce far more of Hive's active rules deterministically as executable verifiers/guards",
            "make more of them deterministic",
            hollow_meta,
            "",
            "",
            "",
        )
        .unwrap();
        assert!(err.contains("abstract engineering meta-summary"), "got: {err}");

        // Without <details> and without backticks, still caught deterministically.
        assert!(check_tangible_outcome_structure(
            "Compile and enforce active rules as deterministic verifiers",
            "make more of them deterministic",
            "Compiled rules into ui-verify.mjs, mockup-verify.mjs, and .hive/check-structure.mjs wired into scripts/verify-ci.sh with all 8 checks passing.",
            "",
            "",
            "",
        )
        .is_some());

        // Bare "Done" on a substantive multi-word task is rejected, while trivial 1-step task is allowed.
        assert!(check_tangible_outcome_structure(
            "Verify and finish Product Demo Video v2 S04-S06 deliverables",
            "Verify and finish Product Demo Video v2 S04-S06 deliverables",
            "Done",
            "",
            "",
            "",
        )
        .is_some());
        assert!(check_tangible_outcome_structure(
            "Rename sidebar label to Sessions",
            "rename sidebar label to Sessions",
            "Done",
            "",
            "",
            "",
        )
        .is_none());
    }

    #[test]
    fn tangible_structure_accepts_concrete_before_after_tables_lists_visuals_and_diffs() {
        let title = "Compile and enforce far more of Hive's active rules deterministically";
        let quote = "make more of them deterministic";
        let with_table = "Compiled 5 active rules into deterministic verifiers:\n\n| Rule | Before | After |\n|---|---|---|\n| No yellow accents | Prompt prose | `ui-verify.mjs` blocks `#eab308` |\n| No phrase lists | Prompt prose | `.hive/check-structure.mjs` fails CI |";
        assert!(check_tangible_outcome_structure(title, quote, with_table, "", "", "").is_none());
        assert!(!outcome_needs_semantic_deliverable_check(title, quote, with_table, "", "", ""));

        let with_arrow = "Before: rules lived only in prompt prose (`ui-verify.mjs` did not check them) -> After: every PR now blocks yellow hexes and hardcoded phrase arrays automatically.";
        assert!(check_tangible_outcome_structure(title, quote, with_arrow, "", "", "").is_none());
        assert!(!outcome_needs_semantic_deliverable_check(title, quote, with_arrow, "", "", ""));

        let with_bullets = "Converted rules into executable checks:\n- Dark mode luminance check now rejects `#ffffff` in `ui-verify.mjs`\n- AST check now blocks `const WORDS: &[&str]` arrays in `.hive/check-structure.mjs`";
        assert!(check_tangible_outcome_structure(title, quote, with_bullets, "", "", "").is_none());

        let with_visual = "Compiled verifiers and captured the live check report.\n\n![Verifier output](/api/files/42)";
        assert!(check_tangible_outcome_structure(title, quote, with_visual, "", "", "").is_none());

        let with_diff = "Compiled verifiers across `ui-verify.mjs`, `mockup-verify.mjs`, and `scripts/verify-ci.sh`.";
        assert!(check_tangible_outcome_structure(title, quote, with_diff, "", "--- a/x\n+++ b/x\n", "").is_none());

        // Ambiguous flat prose without filenames routes to the lightweight semantic check.
        let ambiguous = "Implemented the new deterministic verifier architecture and shipped everything to production with all checks passing.";
        assert!(check_tangible_outcome_structure(title, quote, ambiguous, "", "", "").is_none());
        assert!(outcome_needs_semantic_deliverable_check(title, quote, ambiguous, "", "", ""));
    }
}
