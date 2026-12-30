//! Persistent per-session hook state, prompt/rule tracking, subagent ownership, stop gates, and remote attachments.
mod attachments;
mod git_state;
mod prompts;
mod readonly_shell;
mod stop_gate;
mod store;
mod subagent_match;
mod subagents;
#[cfg(test)]
mod tests;
mod transcript;

pub use attachments::{
    browser_autonomy_hint, inbox_poll_ack, inbox_poll_check_ttl, inbox_poll_defer,
    inbox_poll_due_ttl, intercept_remote_file_read, materialize_remote_attachments,
    sync_prompt_attachments,
};
#[cfg(test)]
pub use attachments::cache_antigravity_desktop_title;
pub use git_state::{
    advance_base_head_if_clean, check_growth, is_session_created, record_created, record_touched,
    session_base_head, touched_files, touched_files_for_task,
};
pub(super) use git_state::{extract_added_edit_text, normalize_path_prefix};
pub use prompts::{
    atomic_commit_reminder, clear_pending_rule_cue, conflict_notice, inbox_must_stand_down,
    inbox_ownership_transferred, is_repeated_owner_prompt, is_system_only_prompt,
    live_inbox_steer_header, mark_ownership_transferred, mark_prompt_cleared, mark_task_recorded,
    mark_task_recorded_with, observe_prompt_rule_cue, pending_prompt_full, prompt_tracked_in_tasks,
    prune_prompts, record_last_owner_prompt, record_prompt, set_pending_prompt,
    stop_rule_cue_nudge, sync_transfer_flag, tool_saves_rule, track_inbox_owner_prompts,
    HIVE_APP_CHANNEL_TAG,
};
#[cfg(test)]
pub use prompts::{
    clear_ownership_transferred, detect_durable_rule_cue, extract_substantive_inbox_prompt,
    is_ownership_transferred, pending_prompt,
};
pub use readonly_shell::is_read_only_shell_cmd;
pub use stop_gate::{
    actionable_open_tasks, desktop_wait_inbox_stop_nudge_for, detect_continuation_alias,
    detect_runtime_kind, evaluate_stop_gate_for, independent_workstream_count,
    is_hive_wait_inbox_cmd, open_task_lines, parallel_subagent_gate, session_alias,
    set_session_alias, strip_session_id, tasks_list_sig, StopDecision,
};
#[cfg(test)]
pub use stop_gate::{
    evaluate_stop_gate, extract_continuation_session, format_wait_inbox_cmd,
    independent_open_tasks, resolved_hive_bin, session_runtime_aliases, wait_inbox_watcher_alive,
};
pub use store::{
    cached_get, clear_parallel_nudge, clear_pending_approval, clear_stop_blocks, default_path,
    has_flag, invalidate_cache, is_approval_consumed, mark_approval_consumed, offline_open,
    pending_approval, record_offline, session_folder, session_state, set_flag, set_flag_val,
    set_pending_approval, set_session_folder,
};
pub(super) use store::{fnv1a, mutate, read_doc};
pub use subagent_match::{
    best_matching_task_id, select_reply_sync_target, uncovered_working_warning,
};
pub use subagents::{
    active_pinned_task_ids, active_subagent_count, active_subagent_ids, clear_active_subagents,
    mark_waiting_bg, owned_subagent_task, remember_subagent_task, remember_subagent_task_mode,
    resolve_subagent_owner_task, resolve_subagent_task, subagent_heartbeat_payload, subagent_task,
    sync_subagents_list, touch_subagent_active, track_subagent_end, track_subagent_rekey,
    track_subagent_start,
};
pub(super) use transcript::{
    agy_home, detect_agy_latest_reply, detect_agy_model_effort, detect_agy_subagent_origin,
    extract_subagent_cid, extract_subagent_summary,
};
#[cfg(test)]
pub(super) use transcript::{
    detect_agy_model_effort_in, parse_agy_transcript_model, parse_latest_agy_reply,
};
