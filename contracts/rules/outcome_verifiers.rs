//! Pure structural verifiers for tangible, owner-viewable task outcomes.
//! Enforces non-empty visible content above `<details>` and rejects abstract filename/status-only
//! engineering meta-summaries on substantive tasks via syntax/structure (zero hardcoded English word lists).

mod markdown;
mod spec_clauses;
mod tangible;
mod task_kind;
mod tokens;
mod visual;

pub use tangible::{
    analyze_outcome_surface, check_tangible_outcome_structure, check_visible_outcome_surface,
    outcome_needs_semantic_deliverable_check, OutcomeSurface,
};
pub use task_kind::{
    check_passive_waiting_placeholder, is_ui_visual_task, is_ui_visual_task_with_touched,
    requests_before_after_visual, requests_visual_deliverable,
};
pub use tokens::is_structurally_substantive_task;
pub use visual::check_before_after_screenshots;

#[cfg(test)]
mod tests;
