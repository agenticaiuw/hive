//! Systemic bug-class enforcement gate, deduplicated persistence, cross-project sweep,
//! file-path/scope surfacing for `start_tasks`/`spawn_subagent`, and pre-edit file rationale.

mod gate;
mod lineage;
mod patterns;
mod sweep;

#[cfg(test)]
mod tests;
