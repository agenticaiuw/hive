//! Anti-bloat diff budgets, suppression guards, waiver verification, and git checkpoint health.

mod budget;
mod checkpoint;
mod files;
mod remote;
mod report;
mod waiver;

pub use budget::{git_commit_target, git_merge_in_progress};
pub use checkpoint::{
    filter_checkpoint_health_for_agent, format_dirty_file_list, format_remote_checkpoint_fallback,
    format_repo_checkpoint_notice, inspect_repo_checkpoint_health, parse_git_status_porcelain,
    repo_relative_path, DirtyStatusEntry, RepoCheckpointHealth, DIRTY_FILE_COMMIT_THRESHOLD,
    DIRTY_FILE_PASSIVE_THRESHOLD, DIRTY_LINE_COMMIT_THRESHOLD,
};
pub use files::{
    is_schema_or_migration_file, is_source_file, is_test_source_file, read_text_file,
};
pub use remote::{
    extract_remote_repo_folder, extract_remote_shell_touched_paths, is_remote_shell_mutating,
    parse_remote_repo_probe, remote_repo_probe_command,
};
pub use report::{
    bloat_report, bloat_report_from, bloat_report_scoped, bloat_report_staged,
    bloat_report_staged_with_resolver, bloat_report_staged_with_waiver,
};
pub use waiver::{
    is_valid_approval_id, sha256_hex, staged_diff_fingerprint, verify_bloat_waiver_approval,
    BLOAT_WAIVER_MAX_AGE_MS,
};

pub(super) use files::{is_skipped_rel, norm_scope_rel, tracked_text_files, RULE_TAG};
#[cfg(test)]
pub(super) use files::is_over_budget;

#[cfg(test)]
mod tests;
