use serde_json::{json, Value};
use std::process::Command;

const ACTIONS: &[&str] = &[
    "list_reminders",
    "create_reminder",
    "complete_reminder",
    "delete_reminder",
    "list_events",
    "create_event",
    "delete_event",
];

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("").trim()
}

fn validate(a: &Value) -> Result<String, String> {
    let act = s(&a["action"]).to_ascii_lowercase();
    if !ACTIONS.contains(&act.as_str()) {
        return Err(format!("Unknown mac_apple action '{act}'."));
    }
    match act.as_str() {
        "create_reminder" if s(&a["title"]).is_empty() => Err("create_reminder requires title.".into()),
        "complete_reminder" if s(&a["external_id"]).is_empty() && s(&a["title"]).is_empty() => {
            Err("complete_reminder requires external_id or title.".into())
        }
        "delete_reminder" | "delete_event" if s(&a["external_id"]).is_empty() => {
            Err(format!("{act} requires external_id."))
        }
        "create_event" if s(&a["title"]).is_empty() || s(&a["start"]).is_empty() || s(&a["end"]).is_empty() => {
            Err("create_event requires title and ISO-8601 start/end.".into())
        }
        _ => Ok(act),
    }
}

pub fn run(a: &Value) -> Result<Value, String> {
    let action = validate(a)?;
    let helper = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("HiveIDE")))
        .filter(|p| p.is_file())
        .ok_or("HiveIDE helper binary not found next to hive.")?;
    let out = Command::new(helper)
        .args(["apple", &a.to_string()])
        .output()
        .map_err(|e| format!("Failed to invoke EventKit: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { "EventKit call failed.".into() } else { err });
    }
    let parsed: Value =
        serde_json::from_str(&stdout).map_err(|e| format!("EventKit parse error ({e}): {stdout}"))?;
    if let Some(err) = parsed["error"].as_str().filter(|e| !e.is_empty()) {
        return Err(err.into());
    }
    let mut res = json!({ "text": serde_json::to_string(&parsed).unwrap_or(stdout) });
    if let Some(ext) = parsed["external_id"].as_str().filter(|s| !s.is_empty()) {
        res["external_id"] = json!(ext);
        res["apple_kind"] = json!(if action.contains("event") { "event" } else { "reminder" });
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_apple_actions() {
        assert!(validate(&json!({"action":"bogus"})).is_err());
        assert!(validate(&json!({"action":"create_reminder"})).is_err());
        assert!(validate(&json!({"action":"create_reminder","title":"Buy milk"})).is_ok());
        assert!(validate(&json!({"action":"complete_reminder","external_id":"abc"})).is_ok());
        assert!(validate(&json!({"action":"create_event","title":"Sync","start":"2026-11-27T10:00:00Z","end":"2026-11-27T11:00:00Z"})).is_ok());
    }
}
