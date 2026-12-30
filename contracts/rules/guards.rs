//! Shell, path, deploy, and outbound action guards.
// @synthesis: split cloud/rules/guards.rs monolith into focused submodules under cloud/rules/guards/.

mod deploy;
mod outbound;
mod paths;
mod shell;
mod shell_parse;

pub use deploy::{is_production_deploy_shell, is_production_deploy_shell_in};
pub use outbound::{classify_browser_js_publish, classify_ui_publish_action, is_one_way_shell, is_one_way_shell_in};
pub use paths::{analyze_shell_paths, destructive_rm_targets, is_protected_path, ShellPathAnalysis};
pub use shell::{
    append_second_opinion, git_push_target, has_sql_drop, is_hive_restart_shell,
    is_verify_command, run_check_cmd, second_opinion_note, SECOND_OPINION_REMINDER,
};

pub(super) use deploy::{flag_value, has_flag, is_non_prod_name};

pub fn is_destructive_shell(cmd: &str) -> Option<&'static str> {
    if !destructive_rm_targets(cmd).is_empty() {
        return Some("destructive rm -rf");
    }
    if git_push_target(cmd).is_some_and(|(force, _)| force) { return Some("force git push"); }
    let (dt, dd) = has_sql_drop(cmd);
    if dt || dd { return Some("destructive SQL drop"); }
    None
}

#[cfg(test)]
mod tests;
