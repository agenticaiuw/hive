//! Single lead agent per named project & owner-vs-agent task isolation helpers.
//! Each named project (non-General) resolves to one canonical Lead Agent; any other
//! sessions or workers spawned in that project attach and surface as subagents under it.

mod batch_annotate;
mod dedupe;
mod resolve;
mod secondary;
mod secondary_logs;
mod task_annotate;
#[cfg(test)]
mod tests_core;
#[cfg(test)]
mod tests_isolation;

pub use batch_annotate::annotate_projects_with_leads;
pub use crate::domain::project::{canonical_project_slug_from_list, is_named_project};
pub use dedupe::{
    canonical_project_slug, dedupe_projects, is_external_session_name,
    is_healthy_external_project_task, merge_duplicate_session_agents,
};
pub(crate) use dedupe::project_aliases;
pub use resolve::{
    effective_parent_task_id, resolve_active_project_lead, resolve_project_lead,
    worker_role_for_task,
};
pub use secondary::project_secondary_subagents;
pub use secondary_logs::agent_subagent_logs;
pub use task_annotate::{annotate_tasks_with_project_leads, is_secondary_project_task};
