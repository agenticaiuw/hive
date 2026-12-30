//! Floating Agent Catch-Up view (since-last-checked progress review), cloud-synced UI input drafts,
//! normalized contrastive rule/memory influence capture, and task workspace decision/summary wrappers.

mod decision_view;
mod dependencies;
mod diffs;
mod drafts_influences;
mod outcome;
mod start_tasks;

#[cfg(test)]
mod tests_core;
#[cfg(test)]
mod tests_outcome;

pub use decision_view::{
    custom_task_view, needs_decision, render_decision_view, task_view_with_summary,
};
pub use dependencies::unblock_dependents;
pub(crate) use dependencies::{
    backing_target_has_unmet_deps, drain_ready_subagent_slots, heal_demoted_waiting_subagents,
    unblock_dependents_released,
};
pub(crate) use diffs::{
    count_unified_diff_lines, enrich_step_edit_fields, git_diff_for_file, git_diff_for_file_at,
};
pub use drafts_influences::{
    clear_draft, get_drafts, get_drafts_with_ts, memory_influences_map, record_influences,
    set_draft, set_draft_at,
};
pub use outcome::{task_outcome_payload, task_outcome_view_row};
pub(crate) use start_tasks::should_refresh_started_at;
pub use start_tasks::start_tasks_batch;
