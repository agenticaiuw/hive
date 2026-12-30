//! Before & After visible screenshot extraction and verification above `<details>`.

use super::super::verifiers::strip_markdown_code;
use super::markdown::{find_details_open_outside_code, strip_html_comments};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImgRole { Before, After, Neutral }

pub(super) fn has_ascii_word_ci(low: &str, word: &str) -> bool {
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
