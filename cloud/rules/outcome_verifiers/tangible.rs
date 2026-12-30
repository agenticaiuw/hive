//! `OutcomeSurface` analysis and structural tangible-deliverable gates.

use super::markdown::{
    find_details_open_outside_code, has_clickable_link, has_delta_arrow, has_fenced_code_block,
    has_markdown_heading, has_markdown_table, has_media_ref, is_list_item_line,
    strip_html_comments,
};
use super::tokens::{
    count_file_tokens, count_labeled_sections, count_visible_words,
    is_structurally_substantive_task,
};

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
