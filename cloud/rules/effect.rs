//! Tool side-effect classification for approval and dry-run gating.

use super::guards::{
    git_push_target, is_destructive_shell, is_one_way_shell_in, is_production_deploy_shell_in,
};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectClass {
    ReadOnly,
    ReversibleLocal,
    WorkspaceWrite,
    SystemConfig,
    ExternalOutbound,
    IrreversibleDestructive,
}

impl EffectClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::ReversibleLocal => "reversible_local",
            Self::WorkspaceWrite => "workspace_write",
            Self::SystemConfig => "system_config",
            Self::ExternalOutbound => "external_outbound",
            Self::IrreversibleDestructive => "irreversible_destructive",
        }
    }
    pub fn requires_gate_always(self) -> bool {
        matches!(self, Self::ExternalOutbound | Self::IrreversibleDestructive)
    }
}

pub fn is_reversible_trash_cmd(cmd: &str) -> bool {
    let low = cmd.trim().to_ascii_lowercase();
    low.starts_with("trash ")
        || low.contains(" gio trash ")
        || low.starts_with("gio trash ")
        || low.contains("mv ") && low.contains("/.trash")
        || low.contains("trashitem(at:")
        || low.contains("hive-trash ")
}

pub fn classify_tool_effect(tool: &str, args: &Value) -> EffectClass {
    match tool.trim().to_ascii_lowercase().as_str() {
        "read_file" | "list_dir" | "grep_search" | "find_by_name" | "search_web" | "get_rules" | "history" | "browser_read" | "browser_screenshot" | "browser_tabs" | "browser_devices" | "browser_verify" | "mac_screenshot" | "phone_screenshot" | "mac_get_file" | "page_code" => EffectClass::ReadOnly,
        "add_tasks" | "end_tasks" | "report_progress" | "memory" | "objects" | "add_rule" | "rule" | "ui" | "lock" | "handoff" | "rename_session" | "schedule_task" => EffectClass::ReversibleLocal,
        "edit_file" | "write_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" | "mac_put_file" => EffectClass::WorkspaceWrite,
        "type_password" => if args.get("card").is_some() || args.get("payment").is_some() { EffectClass::ExternalOutbound } else { EffectClass::SystemConfig },
        "mac_apple" => {
            let a = args["action"].as_str().unwrap_or("").to_ascii_lowercase();
            if a.contains("delete") || a.contains("remove") {
                EffectClass::SystemConfig
            } else {
                EffectClass::ReversibleLocal
            }
        }
        "mac_shell" | "run_command" | "windows_shell" | "vm_shell" => {
            let cmd = args["command"].as_str().or_else(|| args["CommandLine"].as_str()).unwrap_or("");
            // @synthesis: preserve mandatory production-deploy gating while forwarding cwd for unspoofable staging-only wrangler --config inspection.
            let cwd = ["cwd", "folder", "workdir", "working_dir", "Cwd"].iter().find_map(|k| args[*k].as_str().map(str::trim).filter(|v| !v.is_empty()));
            if is_destructive_shell(cmd).is_some() || git_push_target(cmd).is_some_and(|(f, _)| f) {
                EffectClass::IrreversibleDestructive
            } else if is_production_deploy_shell_in(cmd, cwd).is_some() {
                EffectClass::ExternalOutbound
            } else if is_reversible_trash_cmd(cmd) {
                EffectClass::ReversibleLocal
            } else if git_push_target(cmd).is_some() || is_one_way_shell_in(cmd, cwd).is_some() {
                EffectClass::SystemConfig
            } else {
                EffectClass::WorkspaceWrite
            }
        }
        "browser_click" | "browser_js" => if ["publish", "send", "post", "submit payment", "place order", "purchase"].iter().any(|k| format!("{} {} {}", args["selector"].as_str().unwrap_or(""), args["text"].as_str().unwrap_or(""), args["code"].as_str().unwrap_or("")).to_ascii_lowercase().contains(k)) { EffectClass::ExternalOutbound } else { EffectClass::ReversibleLocal },
        _ => EffectClass::ReversibleLocal,
    }
}
