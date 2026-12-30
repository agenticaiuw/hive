//! Agent-discoverable live Settings Catalog and 1-click inline Setting Controls for Task Workspace.
//! Agents query `catalog(hive)` via `ui(action="settings_catalog")` so users never have to hunt through
//! Settings tabs, and attach `setting_controls` to `end_task` (or call `hive.applySetting(...)` in HTML)
//! so humans can enable or revert relevant capabilities in one click right inside the Task Workspace.
use crate::{db::now, hive::Hive, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

fn config_bool(hive: &Hive, scope: &str, default: bool) -> bool {
    hive.db.get("select json_extract(data_json,'$.enabled') as e from objects where kind='hive_config' and scope=? order by id desc limit 1", crate::args!(scope))
        .map_or(default, |r| if default { !(r["e"] == 0 || r["e"] == false) } else { r["e"] == 1 || r["e"] == true })
}
fn set_config_bool(hive: &Hive, scope: &str, title: &str, on: bool) -> Result<(), String> {
    let ex = hive.db.get("select id from objects where kind='hive_config' and scope=? order by id desc limit 1", crate::args!(scope)).and_then(|r| r["id"].as_i64());
    let pay = json!({"kind":"hive_config","scope":scope,"status":"open","title":title,"data":{"enabled":on}});
    if let Some(id) = ex { ops::update_object(hive, id, &pay)?; } else { ops::put_object(hive, &pay)?; }
    hive.bump();
    Ok(())
}
fn dev_mode_enabled(hive: &Hive) -> bool { config_bool(hive, "developer_mode", false) }
pub fn anti_slop_ui_verification_enabled(hive: &Hive) -> bool { config_bool(hive, "anti_slop_ui_verification", true) }
pub fn set_anti_slop_ui_verification(hive: &Hive, on: bool) -> Result<(), String> { set_config_bool(hive, "anti_slop_ui_verification", "Built-in UI design craft checks", on) }
pub fn local_timezone_timestamps_enabled(hive: &Hive) -> bool { config_bool(hive, "local_timezone_timestamps", true) }
pub fn set_local_timezone_timestamps(hive: &Hive, on: bool) -> Result<(), String> { set_config_bool(hive, "local_timezone_timestamps", "Local-timezone timestamps", on) }
fn set_dev_mode(hive: &Hive, on: bool) -> Result<(), String> { set_config_bool(hive, "developer_mode", "Developer / Full-Autonomy Mode", on) }

fn set_approval_policy(hive: &Hive, action: &str, allow: bool) -> Result<(), String> {
    if !matches!(action, "restart_hive" | "git_push" | "mac_authenticate" | "rename_session") {
        return Err(format!("Approval policy '{action}' cannot be toggled automatically."));
    }
    let existing = ops::list_objects(hive, "approval_allow", "", "open", "", 80);
    for o in existing.iter().filter(|o| s(&o["title"]).eq_ignore_ascii_case(action) || s(&o["data"]["action"]).eq_ignore_ascii_case(action)) {
        if let Some(id) = o["id"].as_i64() {
            let _ = ops::delete_object(hive, id);
        }
    }
    if allow {
        let tool = match action {
            "mac_authenticate" => "mac_input",
            "rename_session" => "rename_session",
            _ => "mac_shell",
        };
        let _ = ops::put_object(hive, &json!({
            "kind": "approval_allow",
            "scope": "",
            "status": "open",
            "title": action,
            "data": {"tool": tool, "action": action, "saved_at": now()}
        }));
    }
    hive.bump();
    Ok(())
}

/// Returns the live catalog of user-facing Hive settings, their current values, and plain-English descriptions.
pub fn catalog(hive: &Hive) -> Value {
    let autonomy = ops::autonomy_mode(hive);
    let mdm = crate::mdm::load_config(&hive.db);
    let edge = crate::edge::load_config(&hive.db);
    let iml = crate::hive::manager::index_life_config(hive);
    let dev = dev_mode_enabled(hive);
    let anti_slop = anti_slop_ui_verification_enabled(hive);
    let local_tz = local_timezone_timestamps_enabled(hive);
    let pol = |a: &str, tool: &str| ops::is_always_allowed(hive, tool, a);
    json!({
        "settings": [
            {
                "key": "autonomy_mode",
                "title": "Autonomy Level",
                "summary": "Controls how often Hive pauses to confirm dev actions like Hive.app restarts, non-force git pushes, and Mac admin prompts. Outbound emails, force-pushes, and payments always stay guarded.",
                "section": "general",
                "kind": "select",
                "current": autonomy,
                "options": [
                    {"value": "standard", "label": "Standard", "detail": "Ask before restarts, git pushes, and Mac admin prompts"},
                    {"value": "high", "label": "High", "detail": "Auto-run restarts, non-force git pushes, and renames; guard outbound & destructive ops"},
                    {"value": "autopilot", "label": "Autopilot", "detail": "Maximum autonomy including password prompts & rootd; guard outbound & destructive ops"}
                ],
                "consequence": "Updates Hive's default approval policy across all sessions immediately."
            },
            {
                "key": "approval_policy:restart_hive",
                "title": "Auto-Approve Hive.app Restart & Reinstall",
                "summary": "Lets Hive install freshly built Mac updates without waiting for a floating approval click.",
                "section": "general",
                "kind": "toggle",
                "current": pol("restart_hive", "mac_shell"),
                "consequence": "Hive can restart and update Hive.app automatically when a build finishes."
            },
            {
                "key": "approval_policy:git_push",
                "title": "Auto-Approve Non-Force Git Push",
                "summary": "Allows normal git push without prompting while keeping git push --force strictly blocked.",
                "section": "general",
                "kind": "toggle",
                "current": pol("git_push", "mac_shell"),
                "consequence": "Normal git push runs without a popup; force-push remains guarded."
            },
            {
                "key": "approval_policy:mac_authenticate",
                "title": "Auto-Enter Mac Admin Password",
                "summary": "Allows Hive to click 'Use Password…' and enter your saved Mac password on system prompts without waiting.",
                "section": "general",
                "kind": "toggle",
                "current": pol("mac_authenticate", "mac_input"),
                "consequence": "Hive authenticates macOS password sheets automatically."
            },
            {
                "key": "autopilot_enabled",
                "title": "Hive Autopilot & Device Management",
                "summary": "Enables self-hosted macOS PPPC profiles (no update permission resets or monthly Screen Recording nags), forced CRX3 Chrome/Brave/Edge extensions, and optional Santa guardrails.",
                "section": "advanced",
                "kind": "toggle",
                "current": mdm.enabled,
                "meta": {"server_host": mdm.server_host, "team_id": mdm.team_id},
                "consequence": "Turns on Hive's Autopilot profile, CRX3 extension server, and MDM endpoints."
            },
            {
                "key": "autopilot_browser_forcelist",
                "title": "Auto-Install Chrome / Brave / Edge Extension (CRX3)",
                "summary": "Includes signed CRX3 force-install policies in the Mac Autopilot profile and Windows policy script so browser extensions install with zero Developer Mode.",
                "section": "advanced",
                "kind": "toggle",
                "current": mdm.browser_forcelist,
                "consequence": "Adds Hive's CRX3 extension update URL to generated browser policies."
            },
            {
                "key": "autopilot_santa_enabled",
                "title": "North Pole Santa Kernel Guardrails",
                "summary": "Enforces kernel-level protection on ~/.ssh, Keychains, .env, and SPECS.md with time-boxed CEL approvals.",
                "section": "advanced",
                "kind": "toggle",
                "current": mdm.santa_enabled,
                "consequence": "Enables Hive's Santa sync endpoints and WatchItems policy."
            },
            {
                "key": "autopilot_ios_supervision",
                "title": "Supervised iPhone / iPad MDM Payloads",
                "summary": "Enables Managed App Config auto-pairing, pre-approved loopback VPN, DDM Safari AlwaysOn, and remote AppLock wake for Supervised iOS devices.",
                "section": "advanced",
                "kind": "toggle",
                "current": mdm.ios_supervision_enabled,
                "consequence": "Activates Supervised iOS profile and DDM endpoints on Hive server."
            },
            {
                "key": "cloudflare_edge_enabled",
                "title": "Cloudflare Edge Remote & App Publishing",
                "summary": "Routes cross-device tunnels and 1-click published Hive apps through your own free Cloudflare Worker, with 1-click portable open-source export.",
                "section": "general",
                "kind": "toggle",
                "current": edge.enabled,
                "meta": {
                    "worker_url": edge.worker_url,
                    "configured": !edge.worker_url.is_empty(),
                    "has_edge_token": !edge.edge_token.is_empty(),
                    "has_cf_api_token": !edge.cf_api_token.is_empty()
                },
                "consequence": "Enables single-path Cloudflare Edge connectivity and 1-click app publishing."
            },
            {
                "key": "index_my_life_enabled",
                "title": "Index My Life Background Sync",
                "summary": "Periodically indexes your explicit notes and calendars into Knowledge Base (default 12h cooldown, medium effort).",
                "section": "general",
                "kind": "toggle",
                "current": iml["enabled"].as_bool().unwrap_or(true),
                "consequence": "Turns periodic background knowledge indexing on or off."
            },
            {
                "key": "anti_slop_ui_verification",
                "title": "Built-in UI design craft checks",
                "label": "Built-in UI design craft checks",
                "summary": "Catch layout clutter, overflow, nested borders, and clipped text automatically (opt out anytime)",
                "hint": "Catch layout clutter, overflow, nested borders, and clipped text automatically (opt out anytime)",
                "section": "general",
                "kind": "toggle",
                "default": true,
                "current": anti_slop,
                "consequence": "Runs built-in UI design craft verification checks on generated web and app interfaces; turn off to opt out."
            },
            {"key": "local_timezone_timestamps", "title": "Local-timezone timestamps", "label": "Local-timezone timestamps", "summary": "Display timestamps, schedules, and ETAs in your device's local timezone instead of raw UTC (opt out anytime)", "hint": "Display timestamps, schedules, and ETAs in your device's local timezone instead of raw UTC (opt out anytime)", "section": "general", "kind": "toggle", "default": true, "current": local_tz, "consequence": "Enforces local-timezone timestamp formatting whenever your synced device timezone is non-UTC; turn off to opt out."},
            {
                "key": "developer_mode",
                "title": "Developer Mode",
                "summary": "Shows technical diagnostics, raw Logs inspectors, and Site Playbooks in Hive.",
                "section": "advanced",
                "kind": "toggle",
                "current": dev,
                "consequence": "Toggles developer diagnostics and advanced controls across Hive."
            }
        ]
    })
}

fn as_bool(v: &Value) -> Option<bool> {
    v.as_bool().or_else(|| match s(v).trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" | "allow" | "enabled" => Some(true),
        "false" | "0" | "off" | "no" | "ask" | "disabled" => Some(false),
        _ => None,
    })
}

/// Applies an allowlisted setting change immediately and returns `{ ok, key, value, previous, summary }`.
pub fn apply_setting(hive: &Hive, body: &Value) -> Result<Value, String> {
    let key = s(&body["key"]).trim().to_string();
    let val = &body["value"];
    let extra = &body["extra"];
    let cat_before = catalog(hive);
    let prev = cat_before["settings"].as_array().and_then(|a| a.iter().find(|x| s(&x["key"]) == key)).map(|x| x["current"].clone()).unwrap_or(Value::Null);
    let summary = match key.as_str() {
        "autonomy_mode" => {
            let mode = s(val);
            let res = ops::set_autonomy_mode(hive, &mode)?;
            format!("Autonomy level set to {}", s(&res["autonomy_mode"]))
        }
        k if k.starts_with("approval_policy:") => {
            let action = &k["approval_policy:".len()..];
            let allow = as_bool(val).ok_or("Provide boolean true/false or allow/ask for approval policy.")?;
            set_approval_policy(hive, action, allow)?;
            format!("{} {}", action.replace('_', " "), if allow { "auto-approved" } else { "set to ask first" })
        }
        "autopilot_enabled" | "autopilot_browser_forcelist" | "autopilot_santa_enabled" | "autopilot_ios_supervision" => {
            let on = as_bool(val).ok_or("Provide boolean value.")?;
            let mut patch = json!({});
            match key.as_str() {
                "autopilot_enabled" => patch["enabled"] = json!(on),
                "autopilot_browser_forcelist" => patch["browser_forcelist"] = json!(on),
                "autopilot_santa_enabled" => patch["santa_enabled"] = json!(on),
                "autopilot_ios_supervision" => patch["ios_supervision_enabled"] = json!(on),
                _ => {}
            }
            if let Some(obj) = extra.as_object() {
                for fk in ["server_host", "team_id"] {
                    if let Some(v) = obj.get(fk).and_then(Value::as_str).filter(|x| !x.trim().is_empty()) {
                        patch[fk] = json!(v.trim());
                    }
                }
            }
            let _ = crate::mdm::save_config(&hive.db, &patch);
            hive.bump();
            format!("Updated {} to {}", key.replace('_', " "), if on { "Enabled" } else { "Disabled" })
        }
        "cloudflare_edge_enabled" => {
            let on = as_bool(val).ok_or("Provide boolean value.")?;
            let mut patch = json!({"enabled": on});
            if let Some(obj) = extra.as_object() {
                for fk in ["worker_url", "edge_token", "cf_account_id", "cf_api_token", "tunnel_id"] {
                    if let Some(v) = obj.get(fk).and_then(Value::as_str).filter(|x| !x.trim().is_empty()) {
                        patch[fk] = json!(v.trim());
                    }
                }
            }
            crate::edge::save_config(&hive.db, &patch)?;
            hive.bump();
            format!("Cloudflare Edge {}", if on { "enabled" } else { "disabled" })
        }
        "index_my_life_enabled" => {
            let on = as_bool(val).ok_or("Provide boolean value.")?;
            crate::hive::manager::save_index_life_config(hive, &json!({"enabled": on}))?;
            format!("Index My Life sync {}", if on { "enabled" } else { "paused" })
        }
        "anti_slop_ui_verification" => {
            let on = as_bool(val).ok_or("Provide boolean value.")?;
            set_anti_slop_ui_verification(hive, on)?;
            format!("Built-in UI design craft checks {}", if on { "enabled" } else { "disabled" })
        }
        "local_timezone_timestamps" => {
            let on = as_bool(val).ok_or("Provide boolean value.")?;
            set_local_timezone_timestamps(hive, on)?;
            format!("Local-timezone timestamps {}", if on { "enabled" } else { "disabled" })
        }
        "developer_mode" => {
            let on = as_bool(val).ok_or("Provide boolean value.")?;
            set_dev_mode(hive, on)?;
            format!("Developer Mode {}", if on { "enabled" } else { "disabled" })
        }
        other => return Err(format!("Unknown setting key '{other}'. Call ui(action='settings_catalog') for valid keys.")),
    };
    let cat_after = catalog(hive);
    let setting = cat_after["settings"].as_array().and_then(|a| a.iter().find(|x| s(&x["key"]) == key)).cloned().unwrap_or(Value::Null);
    Ok(json!({
        "ok": true,
        "key": key,
        "value": setting["current"],
        "previous": prev,
        "summary": summary,
        "setting": setting,
    }))
}

/// Hydrates agent-attached `setting_controls` JSON against live Hive settings so Task Workspace cards never go stale.
pub fn hydrate_controls(hive: &Hive, raw_controls_json: &str) -> Vec<Value> {
    let trimmed = raw_controls_json.trim();
    if trimmed.is_empty() || trimmed == "[]" {
        return Vec::new();
    }
    let Ok(items) = serde_json::from_str::<Vec<Value>>(trimmed) else { return Vec::new() };
    let cat = catalog(hive);
    let settings = cat["settings"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for item in items.into_iter().take(8) {
        let key = s(&item["key"]).trim().to_string();
        let Some(def) = settings.iter().find(|x| s(&x["key"]) == key) else { continue };
        let target = item.get("value").cloned().unwrap_or_else(|| json!(true));
        let cur = &def["current"];
        let active = match (as_bool(cur), as_bool(&target)) {
            (Some(a), Some(b)) => a == b,
            _ => s(cur).eq_ignore_ascii_case(&s(&target)),
        };
        let undo_value = if def["kind"] == "toggle" {
            json!(!as_bool(&target).unwrap_or(true))
        } else if s(&target).eq_ignore_ascii_case("standard") {
            json!("high")
        } else {
            json!("standard")
        };
        let title = { let t = s(&item["title"]); if t.is_empty() { s(&def["title"]) } else { t } };
        let detail = { let d = s(&item["detail"]); if d.is_empty() { s(&def["summary"]) } else { d } };
        let btn_lbl = {
            let l = s(&item["label"]);
            if !l.is_empty() { l } else if def["kind"] == "toggle" {
                if as_bool(&target).unwrap_or(true) { format!("Enable {title}") } else { format!("Disable {title}") }
            } else {
                format!("Set {title} to {}", s(&target))
            }
        };
        out.push(json!({
            "key": key,
            "title": title,
            "detail": detail,
            "consequence": s(&def["consequence"]),
            "section": s(&def["section"]),
            "kind": s(&def["kind"]),
            "current": cur,
            "target_value": target,
            "undo_value": undo_value,
            "active": active,
            "button_label": btn_lbl,
            "extra": item.get("extra").cloned().unwrap_or(Value::Null),
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};

    #[test]
    fn settings_catalog_apply_and_task_control_hydration_roundtrip() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let cat = catalog(&hive);
        assert!(cat["settings"].as_array().unwrap().len() >= 10);
        let before = hydrate_controls(&hive, r#"[{"key":"autonomy_mode","value":"high","label":"Switch to High Autonomy"}]"#);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0]["active"], json!(false));
        let res = apply_setting(&hive, &json!({"key":"autonomy_mode","value":"high"})).unwrap();
        assert_eq!(res["ok"], json!(true));
        assert_eq!(res["value"], json!("high"));
        let after = hydrate_controls(&hive, r#"[{"key":"autonomy_mode","value":"high","label":"Switch to High Autonomy"}]"#);
        assert_eq!(after[0]["active"], json!(true));
        let ap = apply_setting(&hive, &json!({"key":"autopilot_enabled","value":true,"extra":{"team_id":"TEAM123456"}})).unwrap();
        assert_eq!(ap["value"], json!(true));
        assert_eq!(crate::mdm::load_config(&hive.db).team_id, "TEAM123456");
        let ui_craft = cat["settings"].as_array().unwrap().iter().find(|x| x["key"] == "anti_slop_ui_verification").expect("anti_slop_ui_verification setting");
        assert_eq!((&ui_craft["current"], &ui_craft["default"]), (&json!(true), &json!(true)));
        assert!(anti_slop_ui_verification_enabled(&hive));
        assert_eq!(apply_setting(&hive, &json!({"key":"anti_slop_ui_verification","value":false})).unwrap()["value"], json!(false));
        assert!(!anti_slop_ui_verification_enabled(&hive));
        assert_eq!(apply_setting(&hive, &json!({"key":"anti_slop_ui_verification","value":true})).unwrap()["value"], json!(true));
        assert!(anti_slop_ui_verification_enabled(&hive));
        let local_tz = cat["settings"].as_array().unwrap().iter().find(|x| x["key"] == "local_timezone_timestamps").expect("local_timezone_timestamps setting");
        assert_eq!((&local_tz["current"], &local_tz["default"], local_timezone_timestamps_enabled(&hive)), (&json!(true), &json!(true), true));
        assert_eq!((apply_setting(&hive, &json!({"key":"local_timezone_timestamps","value":false})).unwrap()["value"].clone(), local_timezone_timestamps_enabled(&hive)), (json!(false), false));
        assert_eq!((apply_setting(&hive, &json!({"key":"local_timezone_timestamps","value":true})).unwrap()["value"].clone(), local_timezone_timestamps_enabled(&hive)), (json!(true), true));
    }
}
