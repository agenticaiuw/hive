//! Pure-Rust deterministic rule verifiers (zero external regex crates).
//! Enforces universal HTML safety hygiene, opt-in compiled visual/prose/command checks,
//! plain-English rule auto-compilation, and root `rules.json`.
// @synthesis: split cloud/rules/verifiers.rs monolith into focused submodules under cloud/rules/verifiers/.

pub use super::copy_verifiers::{
    check_buried_decision_prose, check_raw_utc_timestamps, check_unexplained_internal_ids,
    eval_schema_check,
};
pub use super::outcome_verifiers::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifierViolation {
    pub rule_id: String,
    pub file: String,
    pub line: usize,
    pub message: String,
}

mod browser_punt;
mod deferred_work;
mod html_surface;
mod intent_alignment;
mod outcome_hygiene;
mod preference_cues;
mod repo_rules;

pub use browser_punt::{
    check_manual_browser_punt, check_manual_browser_punt_with_sso,
    extract_sso_buttons_from_elements, extract_url_hosts,
};
pub use deferred_work::{
    check_dangling_review_pointer, extract_untracked_deferred_items, footprints_overlap,
};
pub use html_surface::{
    check_html_surface, check_html_surface_with_policy, hex_relative_luminance, HtmlSurfacePolicy,
};
pub use intent_alignment::{
    check_single_item_hardcode_diff, check_task_outcome_alignment,
    check_task_outcome_alignment_with_policy, check_task_outcome_alignment_with_policy_and_paths,
    detect_single_instance_defect,
};
// @synthesis: Re-export configurable OutcomeHygieneLimits and check_outcome_hygiene_with_limits.
pub use outcome_hygiene::{
    check_outcome_hygiene, check_outcome_hygiene_for_task, check_outcome_hygiene_for_task_db,
    check_outcome_hygiene_with_limits, check_research_outcome_actionability,
    check_unmet_owner_prereq, is_hollow_meta_stub, is_research_or_audit_task, strip_markdown_code,
    OutcomeHygieneLimits,
};
pub use preference_cues::{
    detect_durable_rule_cue, detect_implicit_workflow_preference, extract_workflow_directive_stem,
    ImplicitPreferenceCue,
};
pub use repo_rules::{
    check_repo_rules_json, check_repo_rules_json_scoped, compile_verifier_for_rule,
    format_commit_reminder, git_dirty_file_count, load_rules_json, run_cli_verify,
};

pub(super) use intent_alignment::{strip_attachment_wrappers, strip_quoted_examples};
pub(super) use repo_rules::git_added_lines;

#[cfg(test)]
mod tests;
