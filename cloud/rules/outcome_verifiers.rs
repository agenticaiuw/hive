//! Pure structural verifiers for tangible, owner-viewable task outcomes.
//! Enforces non-empty visible content above `<details>` and rejects abstract filename/status-only
//! engineering meta-summaries on substantive tasks via syntax/structure (zero hardcoded English word lists).

use super::verifiers::{extract_url_hosts, strip_markdown_code};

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
        let hollow_4227 = "Compiled active engineering and UI/design rules into executable DOM (`ui-verify.mjs`), pixel/layout (`mockup-verify.mjs`), AST/structural (`.hive/check-structure.mjs`), and schema/eval verifiers wired into `scripts/verify-ci.sh`, retired script-compiled rules from prose prompt budgets, and guarded against miscompiling non-command prohibitions.\n\nShipped to `origin/main` and live on `hive-server` with all 8 local CI checks passing.\n\n<details>\n<summary>Details</summary>\n- Commits: `731abb91`\n</details>";
        let err = check_tangible_outcome_structure(
            "Compile and enforce far more of Hive's active rules deterministically as executable verifiers/guards",
            "make more of them deterministic",
            hollow_4227,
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
            "Verify and finish Bopomo Demo Video V3.7 S04-S06 deliverables",
            "Verify and finish Bopomo Demo Video V3.7 S04-S06 deliverables",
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
