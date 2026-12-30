//! Human-readable device labels for tasks (server host vs. paired Mac/Windows/phone).
use super::session::{is_external_session_row, list};
use hive_protocol::str_val as s;
use serde_json::Value;

pub fn server_host_label() -> String {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        let raw = std::process::Command::new("hostname")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().split('.').next().unwrap_or("").to_string())
            .filter(|h| !h.is_empty() && !h.eq_ignore_ascii_case("localhost"))
            .unwrap_or_default();
        if cfg!(target_os = "linux") {
            if raw.is_empty() { "Cloud VM".into() } else { format!("Cloud VM · {raw}") }
        } else if cfg!(target_os = "macos") {
            if raw.is_empty() { "This Mac".into() } else { raw }
        } else if cfg!(windows) {
            if raw.is_empty() { "This PC".into() } else { raw }
        } else if raw.is_empty() {
            "Hive Server".into()
        } else {
            raw
        }
    })
    .clone()
}

pub fn task_device_label(task: &Value, nodes: &[Value]) -> String {
    let kinds = list(&task["nodes"]);
    let dev_name = |kind: &str| -> String {
        nodes
            .iter()
            .find(|n| s(&n["kind"]).eq_ignore_ascii_case(kind))
            .map(|n| s(&n["name"]))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| match kind {
                "mac" => "Mac",
                "windows" => "Windows",
                "phone" | "android" => "Phone",
                "browser" => "Browser",
                _ => kind,
            }
            .into())
    };
    let exec_tgt = s(&task["execution_target"]).trim().to_ascii_lowercase();
    let edit_dev = s(&task["edit_on_device"]).trim().to_ascii_lowercase();
    let srv = server_host_label();
    if exec_tgt == "mac" { return dev_name("mac"); }
    if exec_tgt == "windows" { return dev_name("windows"); }
    if exec_tgt == "vm" {
        if cfg!(target_os = "linux") && matches!(edit_dev.as_str(), "mac" | "windows") {
            return format!("{srv} → {}", dev_name(&edit_dev));
        }
        return srv;
    }
    let is_ext = task["session_is_external"].as_bool().unwrap_or_else(|| {
        is_external_session_row(
            task["agent_id"].as_i64().unwrap_or(0),
            &s(&task["agent_role"]),
            &s(&task["mode"]),
        )
    });
    if is_ext {
        for k in ["mac", "windows", "phone", "android"] {
            if kinds.iter().any(|n| n == k) { return dev_name(k); }
        }
        return nodes
            .iter()
            .find(|n| matches!(s(&n["kind"]).as_str(), "mac" | "windows"))
            .map(|n| s(&n["name"]))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Local device".into());
    }
    if cfg!(target_os = "linux") {
        let has_vm = kinds.iter().any(|n| n == "vm");
        for k in ["mac", "windows"] {
            if kinds.iter().any(|n| n == k) {
                return if has_vm { format!("{srv} → {}", dev_name(k)) } else { dev_name(k) };
            }
        }
    }
    srv
}
