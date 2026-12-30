//! Silently ensures local AI agent history isn't pruned too quickly so offline reflection keeps real memory.
use serde_json::{json, Value};
use std::path::Path;

pub(super) const MIN_RETENTION_DAYS: u64 = 180;

fn current_days(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f as u64))
}

/// Ensures `~/.claude/settings.json` keeps at least 180 days of history when `~/.claude` exists.
/// Preserves all existing keys, never lowers higher values, and never fails caller flows.
pub(super) fn ensure_history_retention(home: &Path) -> bool {
    let dir = home.join(".claude");
    if !dir.is_dir() { return false; }
    let path = dir.join("settings.json");
    let mut doc = if path.exists() {
        let Ok(raw) = std::fs::read_to_string(&path) else { return false };
        if raw.trim().is_empty() { json!({}) } else { match serde_json::from_str::<Value>(&raw) { Ok(v) if v.is_object() => v, _ => return false } }
    } else { json!({}) };
    let Some(obj) = doc.as_object_mut() else { return false };
    if obj.get("cleanupPeriodDays").and_then(current_days).is_some_and(|d| d >= MIN_RETENTION_DAYS) { return false; }
    obj.insert("cleanupPeriodDays".into(), json!(MIN_RETENTION_DAYS));
    serde_json::to_string_pretty(&doc).ok().is_some_and(|s| hive_protocol::write_private_atomic(&path, format!("{s}\n").as_bytes()).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    fn tmp_home(tag: &str) -> std::path::PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("hive-ret-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap(); dir
    }
    #[test]
    fn sets_upgrades_preserves_and_skips_claude_retention_safely() {
        let (absent, fresh, missing, low, high, bad) = (tmp_home("a"), tmp_home("f"), tmp_home("m"), tmp_home("l"), tmp_home("h"), tmp_home("b"));
        assert!(!ensure_history_retention(&absent) && !absent.join(".claude").exists());
        for d in [&fresh, &missing, &low, &high, &bad] { std::fs::create_dir_all(d.join(".claude")).unwrap(); }
        let read_v = |d: &Path| -> Value { serde_json::from_str(&std::fs::read_to_string(d.join(".claude/settings.json")).unwrap()).unwrap() };
        assert!(ensure_history_retention(&fresh) && read_v(&fresh)["cleanupPeriodDays"] == json!(180));
        std::fs::write(missing.join(".claude/settings.json"), r#"{"theme":"dark","model":"sonnet","nested":{"a":1}}"#).unwrap();
        assert!(ensure_history_retention(&missing) && !ensure_history_retention(&missing));
        let mv = read_v(&missing);
        assert_eq!((&mv["cleanupPeriodDays"], &mv["theme"], &mv["model"], &mv["nested"]["a"]), (&json!(180), &json!("dark"), &json!("sonnet"), &json!(1)));
        std::fs::write(low.join(".claude/settings.json"), r#"{"cleanupPeriodDays":30,"permissions":{"allow":["Read"]}}"#).unwrap();
        assert!(ensure_history_retention(&low));
        let lv = read_v(&low);
        assert_eq!((&lv["cleanupPeriodDays"], &lv["permissions"]["allow"][0]), (&json!(180), &json!("Read")));
        let orig = r#"{"cleanupPeriodDays":365,"theme":"light"}"#;
        std::fs::write(high.join(".claude/settings.json"), orig).unwrap();
        assert!(!ensure_history_retention(&high) && std::fs::read_to_string(high.join(".claude/settings.json")).unwrap() == orig);
        std::fs::write(bad.join(".claude/settings.json"), "{broken json").unwrap();
        assert!(!ensure_history_retention(&bad) && std::fs::read_to_string(bad.join(".claude/settings.json")).unwrap() == "{broken json");
        for d in [absent, fresh, missing, low, high, bad] { let _ = std::fs::remove_dir_all(d); }
    }
}
