//! Pure leaf domain models and helpers (zero internal server dependencies).
pub mod devices;
pub mod project;
pub mod session;

pub use devices::{server_host_label, task_device_label};
pub use project::{canonical_project_slug_from_list, folder_basename, is_named_project, sanitize_project_slug};
pub use session::{
    action_text, clean_ident, ended, is_external_session_row, list, list_values, parse_depends_on,
    sanitize_quoted_numeric_keys, session_args, split_trailing_end_turn, summary_text, Actor, Role,
    MAX_HANDOFF_HOPS, MAX_HELP_PER_TASK, SESSION_NAME_SQL,
};
