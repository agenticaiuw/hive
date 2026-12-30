//! Shared Hive operational helpers: rules, memory, projects, coordination, sessions, apps, marketplace, and sync.

#[cfg(test)]
use crate::{args, db::now, hive::Hive};
#[cfg(test)]
use hive_protocol::str_val as s;
#[cfg(test)]
use serde_json::{json, Value};
#[cfg(test)]
use std::sync::Arc;

mod apps;
mod coordination;
mod marketplace;
mod objects_sync;
mod projects;
mod rules_memory;
mod sessions;

pub use super::approvals::*;
pub use super::voice_tts::*;
pub use crate::db::ops::{
    action_text, clean_ident, folder_basename, is_named_project, sanitize_demo_value,
    sanitize_quoted_numeric_keys, scrub_pii_counted, scrub_privacy, session_args, summary_text,
    validate_task_view, Actor, Role, MAX_HANDOFF_HOPS, MAX_HELP_PER_TASK, SESSION_NAME_SQL,
};
#[cfg(test)]
pub(crate) use crate::db::ops::upstream_feedback_repo;
pub use crate::db::rules_ops::{
    hydrate_rule, is_duplicate_rule, resolve_rule_scope, rule_is_noisy, RuleRationale,
};
pub use hive_protocol::rules::format_rules_organized;

pub use apps::{
    export_addon, import_addon, list_apps, publish_sanitized_workspace, save_app, update_app_meta,
    update_app_state,
};
pub use coordination::{
    grant_nodes, handoff, inspect, reinstall, report_progress, request_help,
    request_help_with_preview,
};
pub use marketplace::{
    install_addon, marketplace_urls, publish_addon, publish_addon_preview, rank_addons,
    search_addons, suggest_matching_addons,
};
pub use objects_sync::{
    delete_object, list_objects, object_kinds_summary, put_object, report_feedback,
    sync_peer_export, sync_peer_import, update_object, upsert_connector_gap_notice,
};
pub(super) use objects_sync::save_object;
pub use projects::{
    archive_project, archived_project_keys, list_projects, mark_all_done_read,
    record_project_outcome, resolve_project, task_receipt, touch_project, upsert_project_full,
};
pub use rules_memory::{
    add_rule, add_rule_in_folder, add_rule_in_folder_with_rationale, add_rule_replacing,
    add_rule_replacing_with_rationale, delete_rule, memory, override_rule, record_context_inject,
    record_rule_acks, record_rule_exposures, record_rule_telemetry, record_telemetry_event,
    rules_for, set_page_code, set_rule_meta, telemetry_usage, update_rule,
};
pub(crate) use rules_memory::validate_scope;
pub use sessions::{
    active_children_resume_note, attach_task_workspace, enrich_task_deps, list_sessions,
    list_sessions_for, refine_initial_session_title, rename_task_session,
    resolve_active_session_task, resolve_session_agent, session_tasks, set_task_view,
    set_task_view_checked, sync_external_folder, task_state, KIT_GUIDE,
};

#[cfg(test)]
#[path = "ops_tests.rs"]
mod tests;
