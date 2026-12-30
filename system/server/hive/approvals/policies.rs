//! Autonomy mode, always-allow policies, and pending/decided approval lookup helpers.

use crate::hive::ops::{delete_object, list_objects, put_object, save_object, update_object};
use crate::{args, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

pub const ASK_FIRST: &[&str] = &[
    "payment_card", "destructive_shell", "install_addon", "publish_addon",
    "outbound_message", "publish_action", "one_way_door", "bloat_waiver",
];

pub fn autonomy_mode(hive: &Hive) -> String {
    let raw = hive
        .db
        .get("select json_extract(data_json,'$.mode') as m from objects where kind='hive_config' and scope='autonomy_mode' and status!='deleted' order by id desc limit 1", &[])
        .map(|r| s(&r["m"]))
        .unwrap_or_default();
    match raw.trim().to_ascii_lowercase().as_str() {
        "high" => "high".into(),
        "autopilot" => "autopilot".into(),
        _ => "standard".into(),
    }
}

pub fn set_autonomy_mode(hive: &Hive, raw: &str) -> Result<Value, String> {
    let mode = match raw.trim().to_ascii_lowercase().as_str() {
        "standard" | "default" | "safe" => "standard",
        "high" | "high_autonomy" => "high",
        "autopilot" | "full" | "full_autopilot" => "autopilot",
        _ => return Err("Use autonomy mode: standard, high, or autopilot.".into()),
    };
    let ex = hive
        .db
        .get("select id from objects where kind='hive_config' and scope='autonomy_mode' and status!='deleted' order by id desc limit 1", &[])
        .and_then(|r| r["id"].as_i64());
    let pay = json!({
        "kind": "hive_config", "scope": "autonomy_mode", "status": "open",
        "title": "Agent Autonomy Mode", "data": {"mode": mode}
    });
    match ex {
        Some(id) => update_object(hive, id, &pay)?,
        None => put_object(hive, &pay)?,
    };
    hive.bump();
    Ok(json!({
        "ok": true,
        "autonomy_mode": mode,
        "approval_policies": approval_policies(hive),
    }))
}

fn mode_auto_allows(mode: &str, action: &str) -> bool {
    match mode {
        "high" => matches!(action, "mac_authenticate" | "delete_apple" | "rename_session" | "git_push" | "mac_take_over"),
        "autopilot" => matches!(action, "mac_authenticate" | "delete_apple" | "rename_session" | "git_push" | "mac_take_over" | "restart_hive"),
        _ => false,
    }
}

pub fn approval_policies(hive: &Hive) -> Vec<Value> {
    let mode = autonomy_mode(hive);
    let allows = list_objects(hive, "approval_allow", "", "open", "", 40);
    let find_allow = |tool: &str, action: &str| -> Option<i64> {
        allows.iter().find(|o| {
            s(&o["scope"]).eq_ignore_ascii_case(tool) && s(&o["title"]).eq_ignore_ascii_case(action)
        }).and_then(|o| o["id"].as_i64())
    };
    let eff = |tool: &str, action: &str| find_allow(tool, action).is_some() || mode_auto_allows(&mode, action);
    let mut out = vec![
        json!({
            "tool": "mac_input", "action": "mac_authenticate", "label": "Mac admin password prompts",
            "detail": "Auto-fill your saved Mac password when installers or System Settings ask.",
            "effect_class": "system_config",
            "configurable": true, "allowed": eff("mac_input", "mac_authenticate"),
            "allow_id": find_allow("mac_input", "mac_authenticate").unwrap_or(0)
        }),
        json!({
            "tool": "mac_apple", "action": "delete_apple", "label": "Delete Apple Calendar or Reminders",
            "detail": "Allow agents to delete synced events or reminders without asking each time.",
            "effect_class": "system_config",
            "configurable": true, "allowed": eff("mac_apple", "delete_apple"),
            "allow_id": find_allow("mac_apple", "delete_apple").unwrap_or(0)
        }),
        json!({
            "tool": "rename_session", "action": "rename_session", "label": "Rename sessions automatically",
            "detail": "Allow agents to rename a session when its topic pivots (reversible anytime).",
            "effect_class": "reversible_local",
            "configurable": true, "allowed": eff("rename_session", "rename_session"),
            "allow_id": find_allow("rename_session", "rename_session").unwrap_or(0)
        }),
        json!({
            "tool": "mac_shell", "action": "git_push", "label": "Non-force git push",
            "detail": "Allow regular git push without asking (force-push still always asks).",
            "effect_class": "system_config",
            "configurable": true, "allowed": eff("mac_shell", "git_push"),
            "allow_id": find_allow("mac_shell", "git_push").unwrap_or(0)
        }),
        json!({
            "tool": "mac_shell", "action": "restart_hive", "label": "Restart & reinstall Hive.app",
            "detail": "Silently relaunch Hive.app after building updates (Standard asks while open).",
            "effect_class": "system_config",
            "configurable": true, "allowed": eff("mac_shell", "restart_hive"),
            "allow_id": find_allow("mac_shell", "restart_hive").unwrap_or(0)
        }),
        json!({
            "tool": "browser_click", "action": "publish_action", "label": "Publish, post, or send externally",
            "detail": "Always asks before publishing posts, media, announcements, or outbound messages.",
            "effect_class": "external_outbound",
            "configurable": false, "allowed": false, "allow_id": 0
        }),
        json!({
            "tool": "mac_shell", "action": "destructive_shell", "label": "Permanent deletes & force-push",
            "detail": "Temp, build/cache, and agent-created files run freely; real user rm -rf, SQL DROP, and force-push always ask.",
            "effect_class": "irreversible_destructive",
            "configurable": false, "allowed": false, "allow_id": 0
        }),
        json!({
            "tool": "type_password", "action": "payment_card", "label": "Payment cards & add-on installs",
            "detail": "Always asks before entering card details or installing external code.",
            "effect_class": "external_outbound",
            "configurable": false, "allowed": false, "allow_id": 0
        }),
    ];
    for o in &allows {
        let (tl, act) = (s(&o["scope"]), s(&o["title"]));
        if !out.iter().any(|p| s(&p["tool"]).eq_ignore_ascii_case(&tl) && s(&p["action"]).eq_ignore_ascii_case(&act)) {
            out.push(json!({
                "tool": tl, "action": act, "label": act.replace('_', " "),
                "detail": format!("Auto-approved for {tl}."),
                "configurable": true, "allowed": true, "allow_id": o["id"]
            }));
        }
    }
    out
}

pub fn set_approval_policy(hive: &Hive, tool: &str, action: &str, allow: bool) -> Result<Value, String> {
    let (tool, action) = (tool.trim(), action.trim());
    if tool.is_empty() || action.is_empty() {
        return Err("Provide tool and action.".into());
    }
    if allow && ASK_FIRST.contains(&action) {
        return Err("Irreversible safeguards always ask before running.".into());
    }
    let existing = hive.db.all(
        "select id from objects where kind='approval_allow' and status='open' and lower(scope)=lower(?) and lower(title)=lower(?)",
        args!(tool, action),
    );
    if allow {
        if existing.is_empty() {
            let _ = save_object(hive, None, &json!({
                "kind": "approval_allow", "scope": tool, "status": "open",
                "title": action, "data": {"tool": tool, "action": action, "source": "rules_policy"}
            }), true, None)?;
        }
    } else {
        for r in existing {
            if let Some(id) = r["id"].as_i64() {
                let _ = delete_object(hive, id);
            }
        }
    }
    hive.bump();
    Ok(json!({
        "ok": true,
        "approval_policies": approval_policies(hive),
        "auto_allows": list_objects(hive, "approval_allow", "", "open", "", 40)
    }))
}

pub fn is_always_allowed(hive: &Hive, tool: &str, action: &str) -> bool {
    if ASK_FIRST.contains(&action) { return false; }
    let mode = autonomy_mode(hive);
    if mode_auto_allows(&mode, action) { return true; }
    hive.db.get(
        "select 1 from objects where kind='approval_allow' and status='open' and lower(scope)=lower(?) and lower(title)=lower(?) limit 1",
        args!(tool, action),
    ).is_some()
}

pub fn has_pending_approval(hive: &Hive, agent_id: i64, task_id: i64) -> bool {
    if agent_id > 0 && task_id > 0 {
        hive.db.get("select 1 from approvals where status='pending' and (agent_id=? or task_id=?) limit 1", args!(agent_id, task_id)).is_some()
    } else if agent_id > 0 {
        hive.db.get("select 1 from approvals where status='pending' and agent_id=? limit 1", args!(agent_id)).is_some()
    } else if task_id > 0 {
        hive.db.get("select 1 from approvals where status='pending' and task_id=? limit 1", args!(task_id)).is_some()
    } else {
        false
    }
}

pub fn recent_decided_approval(hive: &Hive, ids: &[String], agent_id: i64, task_id: i64, since_ms: i64) -> Option<Value> {
    for id in ids.iter().rev() {
        if let Some(row) = hive.db.get(
            "select * from approvals where id=? and status in ('approved','used','denied','commented','resolved_by_owner') limit 1",
            args!(id.as_str()),
        ) {
            return Some(row);
        }
    }
    if since_ms <= 0 { return None; }
    if agent_id > 0 && task_id > 0 {
        hive.db.get(
            "select * from approvals where status in ('approved','used','denied','commented','resolved_by_owner') and decided_at>=? and (agent_id=? or task_id=?) order by decided_at desc limit 1",
            args!(since_ms, agent_id, task_id),
        )
    } else if agent_id > 0 {
        hive.db.get(
            "select * from approvals where status in ('approved','used','denied','commented','resolved_by_owner') and decided_at>=? and agent_id=? order by decided_at desc limit 1",
            args!(since_ms, agent_id),
        )
    } else if task_id > 0 {
        hive.db.get(
            "select * from approvals where status in ('approved','used','denied','commented','resolved_by_owner') and decided_at>=? and task_id=? order by decided_at desc limit 1",
            args!(since_ms, task_id),
        )
    } else {
        None
    }
}
