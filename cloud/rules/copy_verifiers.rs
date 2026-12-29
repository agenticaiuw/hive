//! Deterministic owner-facing copy & decision verifiers:
//! - Rejects unexplained raw internal task (`#1234`), rule (`R123`, `[R4]`), and memory (`M35`, `[M5]`) IDs.
//! - Rejects buried plain-prose decision forks instead of structured `ask_owner` / `end_tasks.follow_up` choices.
//! - Rejects raw UTC/GMT/Zulu timestamps in visible prose when compiled from an active owner local-timezone rule.

use super::verifiers::strip_markdown_code;

/// Strips markdown link destinations `[label](url)` -> `label` and bare URLs so visible-text verifiers
/// inspect only human-visible prose (allowing `[Release checklist](hive://task/1234)` while still catching `[#1234](hive://task/1234)`).
pub fn strip_markdown_link_urls(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'[' {
            if let Some(rel_cb) = text[i + 1..].find("](") {
                let cb = i + 1 + rel_cb;
                if !text[i + 1..cb].contains('\n') {
                    let u_start = cb + 2;
                    let (mut j, mut depth, mut cp) = (u_start, 0usize, None);
                    while j < b.len() {
                        match b[j] {
                            b'\n' => break,
                            b'(' => depth += 1,
                            b')' if depth == 0 => { cp = Some(j); break; }
                            b')' => depth -= 1,
                            _ => {}
                        }
                        j += 1;
                    }
                    if let Some(end) = cp {
                        out.push(' ');
                        out.push_str(&text[i + 1..cb]);
                        out.push(' ');
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        if text[i..].starts_with("http://") || text[i..].starts_with("https://") || text[i..].starts_with("hive://") {
            let mut j = i;
            while j < b.len() && !b[j].is_ascii_whitespace() && !matches!(b[j], b')' | b']' | b'>' | b'"' | b'\'') { j += 1; }
            out.push(' ');
            i = j;
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Deterministic verifier for owner-facing copy: rejects unexplained raw internal task (`#1234`),
/// rule (`R123`, `[R4]`), and memory (`M35`, `[M5]`) identifiers outside code blocks and markdown link URLs.
/// Allows human-readable markdown links `[Label](hive://task/1234)`, CSS hex colors, and explained domain numbers (`PR #12`, `entry #42`).
pub fn check_unexplained_internal_ids(text: &str) -> Option<String> {
    if text.trim().is_empty() { return None; }
    let vis = strip_markdown_link_urls(&strip_markdown_code(text));
    let b = vis.as_bytes();
    let prev_word = |pos: usize| -> String {
        let mut e = pos;
        while e > 0 && matches!(b[e - 1], b' ' | b'\t' | b'-' | b'(' | b'[' | b'"' | b'\'' | b':') { e -= 1; }
        let mut s = e;
        while s > 0 && (b[s - 1].is_ascii_alphanumeric() || b[s - 1] == b'_') { s -= 1; }
        vis[s..e].to_ascii_lowercase()
    };
    let mut hits: Vec<String> = Vec::new();
    let mut push_hit = |tok: &str| {
        if !hits.iter().any(|h| h == tok) && hits.len() < 4 { hits.push(tok.to_string()); }
    };
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'#' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
            let left_ok = i == 0 || (!b[i - 1].is_ascii_alphanumeric() && !matches!(b[i - 1], b'_' | b'&' | b'$' | b'/'));
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() { j += 1; }
            let right_ok = j == b.len() || (!b[j].is_ascii_alphanumeric() && b[j] != b'_');
            if left_ok && right_ok {
                let dlen = j - (i + 1);
                let pw = prev_word(i);
                let explicit_internal = matches!(pw.as_str(), "task" | "tasks" | "subagent" | "subagents" | "session" | "sessions" | "objective" | "worker" | "checklist");
                let explained_domain = matches!(pw.as_str(), "entry" | "record" | "item" | "step" | "pr" | "pull" | "issue" | "issues" | "slide" | "beat" | "row" | "col" | "column" | "option" | "draft" | "sample" | "run" | "attempt" | "line" | "case" | "test" | "part" | "track" | "phase" | "order" | "ticket" | "invoice" | "rank" | "priority" | "no" | "num" | "number" | "channel" | "port" | "slot" | "shard" | "gpu" | "cpu" | "core" | "node" | "v");
                let bracketed = (i > 0 && matches!(b[i - 1], b'[' | b'(')) && (j < b.len() && matches!(b[j], b']' | b')'));
                let css_hex = matches!(dlen, 3 | 6 | 8) && (i > 0 && matches!(b[i - 1], b':' | b' ') && matches!(pw.as_str(), "color" | "background" | "fill" | "stroke" | "hex" | "border"));
                if !css_hex && (explicit_internal || (!explained_domain && (dlen >= 3 || (dlen >= 2 && (bracketed || matches!(pw.as_str(), "on" | "from" | "for" | "closed" | "reopened" | "see" | "per" | "in")))))) {
                    push_hit(&vis[i..j]);
                }
                i = j;
                continue;
            }
        }
        if matches!(b[i], b'R' | b'M') && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
            let left_ok = i == 0 || (!b[i - 1].is_ascii_alphanumeric() && !matches!(b[i - 1], b'_' | b'/' | b'-'));
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() { j += 1; }
            let right_ok = j == b.len() || (!b[j].is_ascii_alphanumeric() && b[j] != b'_');
            if left_ok && right_ok {
                let dlen = j - (i + 1);
                let pw = prev_word(i);
                let bracketed = (i > 0 && matches!(b[i - 1], b'[' | b'(')) && (j < b.len() && matches!(b[j], b']' | b')'));
                let explicit = (b[i] == b'R' && matches!(pw.as_str(), "rule" | "rules")) || (b[i] == b'M' && matches!(pw.as_str(), "memory" | "memories" | "mem"));
                if dlen >= 2 || bracketed || explicit {
                    push_hit(&vis[i..j]);
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
    (!hits.is_empty()).then(|| {
        format!(
            "Unexplained raw internal ID(s) ({}) found in owner-facing text: replace raw task numbers with human-readable titles or `[Label](hive://task/<id>)` links, and report rule/memory attribution via the structured `influences` array instead of raw `R<id>`/`M<id>` tokens.",
            hits.join(", ")
        )
    })
}

/// Catches plain-prose decision forks (a question followed by >= 2 option bullets/numbered items)
/// buried inside an outcome instead of structured `ask_owner` or `end_tasks.follow_up` choices.
pub fn check_buried_decision_prose(text: &str) -> Option<String> {
    let clean = strip_markdown_code(text);
    let lines: Vec<&str> = clean.lines().map(str::trim).collect();
    for (i, line) in lines.iter().enumerate() {
        if !line.ends_with('?') { continue; }
        let opts = lines[i + 1..].iter().take_while(|l| !l.is_empty()).filter(|l| {
            let t = l.trim_start();
            t.starts_with("- ") || t.starts_with("* ") || t.starts_with("1.") || t.starts_with("2.") || t.starts_with("Option ") || t.starts_with("**Option ")
        }).count();
        if opts >= 2 {
            return Some(format!("Buried prose decision fork detected (`{}`) with {opts} inline options; surface choices via `ask_owner` or `end_tasks(..., follow_up={{question, options}})` instead.", crate::short(line, 80)));
        }
    }
    None
}

fn skip_hws(b: &[u8], mut i: usize) -> usize { while i < b.len() && matches!(b[i], b' ' | b'\t') { i += 1; } i }
fn parse_2d(b: &[u8], i: usize) -> Option<u32> { (i + 2 <= b.len() && b[i].is_ascii_digit() && b[i + 1].is_ascii_digit()).then(|| u32::from(b[i] - b'0') * 10 + u32::from(b[i + 1] - b'0')) }
fn match_utc_gmt(vis: &str, mut pos: usize) -> Option<usize> {
    let (b, wrapped) = (vis.as_bytes(), vis.as_bytes().get(pos) == Some(&b'('));
    if wrapped { pos = skip_hws(b, pos + 1); }
    let tag = b.get(pos..pos + 3)?;
    if !(tag.eq_ignore_ascii_case(b"utc") || tag.eq_ignore_ascii_case(b"gmt")) { return None; }
    let mut end = pos + 3;
    if b.get(end).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') || (b.get(end).is_some_and(|c| matches!(c, b'+' | b'-')) && b.get(end + 1).is_some_and(u8::is_ascii_digit)) || (vis[end..].starts_with('−') && b.get(end + 3).is_some_and(u8::is_ascii_digit)) { return None; }
    if wrapped { end = skip_hws(b, end); if b.get(end) != Some(&b')') { return None; } end += 1; }
    Some(end)
}
fn match_iso_or_clock_utc(vis: &str, i: usize) -> Option<usize> {
    let b = vis.as_bytes();
    if i + 17 <= b.len() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) && b[i..i + 4].iter().all(u8::is_ascii_digit) && b[i + 4] == b'-' && b[i + 7] == b'-' && matches!(b[i + 10], b'T' | b't' | b' ') && b[i + 13] == b':' && parse_2d(b, i + 5).is_some_and(|m| (1..=12).contains(&m)) && parse_2d(b, i + 8).is_some_and(|d| (1..=31).contains(&d)) && parse_2d(b, i + 11).is_some_and(|h| h <= 23) && parse_2d(b, i + 14).is_some_and(|m| m <= 59) {
        let mut j = i + 16;
        if b.get(j) == Some(&b':') && parse_2d(b, j + 1).is_some_and(|ss| ss <= 59) && !b.get(j + 3).is_some_and(u8::is_ascii_digit) { j += 3; }
        if b.get(j) == Some(&b'.') && b.get(j + 1).is_some_and(u8::is_ascii_digit) { j += 1; while j < b.len() && b[j].is_ascii_digit() { j += 1; } }
        let k = skip_hws(b, j);
        if b.get(k).is_some_and(|c| matches!(c, b'Z' | b'z')) && b.get(k + 1).is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'_') { return Some(k + 1); }
        if let Some(end) = match_utc_gmt(vis, k) { return Some(end); }
    }
    if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b':') { return None; }
    let mut j = i; while j < b.len() && j - i < 2 && b[j].is_ascii_digit() { j += 1; }
    let hh = (j > i && !b.get(j).is_some_and(u8::is_ascii_digit)).then(|| vis[i..j].parse::<u32>().ok()).flatten()?;
    let is_clock = b.get(j) == Some(&b':');
    if is_clock {
        if hh > 23 || parse_2d(b, j + 1)? > 59 || b.get(j + 3).is_some_and(u8::is_ascii_digit) { return None; }
        j += 3; if b.get(j) == Some(&b':') { if parse_2d(b, j + 1)? > 59 || b.get(j + 3).is_some_and(u8::is_ascii_digit) { return None; } j += 3; }
    } else if !(1..=12).contains(&hh) { return None; }
    let mut k = skip_hws(b, j);
    if b.get(k..k + 2).is_some_and(|ap| (ap.eq_ignore_ascii_case(b"am") || ap.eq_ignore_ascii_case(b"pm")) && b.get(k + 2).is_none_or(|c| !c.is_ascii_alphanumeric())) { k = skip_hws(b, k + 2); } else if !is_clock { return None; }
    match_utc_gmt(vis, k)
}
pub fn check_raw_utc_timestamps(text: &str, owner_tz_label: Option<&str>, owner_offset_mins: Option<i32>) -> Option<String> {
    if text.trim().is_empty() || owner_offset_mins == Some(0) { return None; }
    let (vis, mut hits, mut i) = (strip_markdown_link_urls(&strip_markdown_code(text)), Vec::<String>::new(), 0usize);
    let b = vis.as_bytes();
    while i < b.len() { if b[i].is_ascii_digit() { if let Some(end) = match_iso_or_clock_utc(&vis, i) { let tok = vis[i..end].trim(); if !tok.is_empty() && !hits.iter().any(|h| h == tok) && hits.len() < 4 { hits.push(tok.to_string()); } i = end; continue; } } i += 1; }
    let tz = owner_tz_label.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("the owner's active device timezone");
    (!hits.is_empty()).then(|| format!("Raw UTC/GMT timestamp(s) ({}) found in owner-facing text: convert all timestamps, timelines, and ETAs into {tz} before replying or completing.", hits.join(", ")))
}
pub fn check_no_n_layer_prose(text: &str) -> Option<String> {
    if text.trim().is_empty() { return None; }
    let (vis, mut numbered): (String, [Vec<u32>; 3]) = (strip_markdown_link_urls(&strip_markdown_code(text)), Default::default());
    for line in vis.lines() {
        let low = line.to_ascii_lowercase(); let b = low.as_bytes();
        for (ni, noun) in ["layer", "tier", "pillar"].iter().enumerate() {
            let mut pos = 0;
            while let Some(idx) = low[pos..].find(noun) {
                let (abs, mut end) = (pos + idx, pos + idx + noun.len()); if b.get(end) == Some(&b's') { end += 1; }
                if (abs == 0 || !b[abs - 1].is_ascii_alphanumeric()) && b.get(end).is_none_or(|c| !c.is_ascii_alphanumeric()) {
                    let (prev, ptrim) = (&low[..abs], low[..abs].trim_end_matches([' ', '\t', '-', '–', '—']));
                    if ptrim.len() < prev.len() { if let Some(ps) = ["two", "three", "four", "five", "six", "seven", "multi", "n"].iter().find_map(|w| ptrim.ends_with(w).then(|| ptrim.len() - w.len()).filter(|&s| s == 0 || !ptrim.as_bytes()[s - 1].is_ascii_alphanumeric())).or_else(|| (ptrim.as_bytes().last().is_some_and(|c| (b'2'..=b'9').contains(c)) && ptrim[..ptrim.len() - 1].as_bytes().last().is_none_or(|c| !c.is_ascii_alphanumeric())).then(|| ptrim.len() - 1)) { return Some(format!("Avoid framing designs as arbitrary N-layer / N-tier / N-pillar taxonomies (matched `{}`); describe concrete mechanisms and data flows directly.", &low[ps..end])); } }
                    if end == abs + noun.len() { let mut k = skip_hws(b, end); if b.get(k).is_some_and(|c| matches!(c, b'#' | b'-')) { k = skip_hws(b, k + 1); } let ds = k; while k < b.len() && k - ds < 2 && b[k].is_ascii_digit() { k += 1; } if k > ds && b.get(k).is_none_or(|c| !c.is_ascii_alphanumeric()) { if let Ok(n) = low[ds..k].parse::<u32>() { if n <= 19 && !numbered[ni].contains(&n) { numbered[ni].push(n); } } } }
                }
                pos = abs + noun.len();
            }
        }
    }
    numbered.iter().enumerate().find(|(_, nums)| nums.len() >= 2).map(|(ni, nums)| format!("Avoid framing designs as arbitrary N-layer / N-tier / N-pillar taxonomies (numbered labels: {}); describe concrete mechanisms and data flows directly.", nums.iter().take(4).map(|n| format!("{} {n}", ["Layer", "Tier", "Pillar"][ni])).collect::<Vec<_>>().join(", ")))
}
pub const MAX_OPTION_DETAIL_CHARS: usize = 180;

/// Enforces crisp scannable `options[].detail` lengths on decision cards (<= 180 chars and <= 2 lines)
/// so agents keep full rationale in `outcome` instead of stuffing essay walls inside option buttons.
pub fn check_option_detail_concise(label: &str, detail: &str) -> Option<String> {
    let trimmed = detail.trim();
    if trimmed.is_empty() { return None; }
    let chars = trimmed.chars().count();
    let lines = trimmed.lines().filter(|l| !l.trim().is_empty()).count();
    if chars > MAX_OPTION_DETAIL_CHARS || lines > 2 {
        return Some(format!(
            "Option \"{}\" `detail` is too long ({chars} chars, {lines} line(s); max {MAX_OPTION_DETAIL_CHARS} chars and <= 2 lines). Keep option card details to 1 crisp line and put full rationale in `outcome`.",
            crate::short(label.trim(), 48)
        ));
    }
    None
}

pub fn eval_schema_check(fn_name: &str, text: &str, owner_tz_label: Option<&str>, owner_offset_mins: Option<i32>) -> Option<String> {
    match fn_name.trim() { "check_raw_utc_timestamps" => check_raw_utc_timestamps(text, owner_tz_label, owner_offset_mins), "check_unexplained_internal_ids" => check_unexplained_internal_ids(text), "check_buried_decision_prose" => check_buried_decision_prose(text), _ => None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unexplained_internal_ids_catches_raw_ids_and_allows_human_links_and_domain_numbers() {
        for bad in [
            "Shipped fix for #1234 cleanly.",
            "Enforced R123 across all workers.",
            "Updated based on M35 context.",
            "Applied [R4] and [M2] safely.",
            "Waiting on task #42 to complete.",
            "See [#1234](hive://task/1234) for details.",
            "Closed (#88) after verifying tests.",
            "Follow rule R42 when replying.",
        ] {
            assert!(check_unexplained_internal_ids(bad).is_some(), "expected rejection for {bad:?}");
        }
        for ok in [
            "Shipped [Verifier upgrades](hive://task/1234) cleanly.",
            "Patched pronunciation audio synthesis for entry #42 and PR #19.",
            "Fixed issue #128 in the parser and verified on Apple M3 Pro.",
            "Stored artifacts in Cloudflare R2 bucket and tested DeepSeek R1.",
            "Verified accent color: #3b82f6 and background: #111827.",
            "Example code: `#1234` and `R123` and ```\nM35 #567\n```.",
            "Links: https://github.com/org/repo/issues/1234 and hive://task/1234.",
        ] {
            assert!(check_unexplained_internal_ids(ok).is_none(), "false positive on {ok:?}: {:?}", check_unexplained_internal_ids(ok));
        }
    }

    #[test]
    fn buried_decision_prose_catches_inline_forks_and_passes_answers() {
        assert!(check_buried_decision_prose("Root cause fixed. Which layout would you prefer?\n- Option A: Compact\n- Option B: Detailed").is_some());
        assert!(check_buried_decision_prose("How should we scope this rule?\n1. Project-only\n2. Global").is_some());
        assert!(check_buried_decision_prose("Root cause: stale cache key.\n\nFix:\n- Updated key\n- Added test").is_none());
        assert!(check_buried_decision_prose("```md\nWhich option?\n- A\n- B\n```").is_none());
    }

    #[test]
    fn raw_utc_timestamps_catches_prose_utc_and_respects_offsets_code_urls_and_utc_device() {
        for bad in ["No change since 10:09 UTC.", "Pinned from 13:30-14:40 UTC.", "Pinned from 13:30–14:40 UTC.", "Snapshot at 2026-12-29T10:09:00Z.", "Snapshot at 2026-12-29T10:09:00.451Z.", "Finished 2026-12-29 10:09 UTC.", "Starts at 4 PM GMT.", "Done at 08:40:12 GMT.", "At 10:09 AM UTC.", "At 10:09 (UTC)."] { assert!(check_raw_utc_timestamps(bad, Some("America/Chicago (UTC-6)"), Some(-360)).is_some_and(|e| e.contains("America/Chicago (UTC-6)")), "expected rejection for {bad:?}"); }
        assert!(check_raw_utc_timestamps("No change since 10:09 UTC", None, None).is_some_and(|e| e.contains("10:09 UTC") && e.contains("owner's active device timezone")));
        for ok in ["No change since 4:09 AM CST.", "Owner device time: 2026-12-29 06:30 UTC-6 (America/Chicago).", "America/Chicago (UTC-6) vs UTC+8.", "Converted from UTC, not in UTC.", "Code `10:09 UTC` and `2026-12-29T10:09:00Z`.", "```json\n{\"at\":\"2026-12-29T10:09:00Z\"}\n```", "See [log](https://example.com/run?ts=2026-12-29T10:09:00Z) or https://example.com/2026-12-29T10:09:00Z."] { assert!(check_raw_utc_timestamps(ok, Some("America/Chicago (UTC-6)"), Some(-360)).is_none(), "false positive on {ok:?}"); }
        assert!(check_raw_utc_timestamps("No change since 10:09 UTC.", Some("Europe/London (UTC)"), Some(0)).is_none() && eval_schema_check("check_raw_utc_timestamps", "No change since 10:09 UTC", Some("America/Chicago (UTC-6)"), Some(-360)).is_some() && eval_schema_check("unknown_fn", "10:09 UTC", None, None).is_none());
    }

    #[test]
    fn option_detail_concise_rejects_essay_walls_and_multiline_blocks() {
        assert!(check_option_detail_concise("Compact", "Tighter spacing — less scrolling").is_none());
        assert!(check_option_detail_concise("Compact", "Line one summary\nLine two tradeoff").is_none());
        let wall = "This option rewrites the entire pipeline, migrates every historical table, rebuilds three caches, and introduces a second worker pool with custom retry schedules and fallback metrics for every tenant across all regions.";
        assert!(check_option_detail_concise("Full rewrite", wall).unwrap().contains("too long"));
        let three_lines = "First point\nSecond point\nThird point";
        assert!(check_option_detail_concise("Multi", three_lines).unwrap().contains("3 line(s)"));
    }
}
