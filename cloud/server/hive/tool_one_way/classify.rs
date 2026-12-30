//! One-way-door tool call classification and owner-approval summary enrichment.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::Value;

impl Hive {
    pub(in crate::hive) fn classify_one_way_door(
        name: &str,
        a: &Value,
    ) -> Option<(&'static str, String)> {
        if name == "type_password" && s(&a["kind"]).trim().eq_ignore_ascii_case("card") {
            let site = s(&a["site"]);
            return Some(("payment_card", format!("Enter saved payment card for {}. This shares payment information.", if site.is_empty() { "the current site" } else { &site })));
        }
        if name == "mac_input" && s(&a["action"]).trim() == "authenticate" {
            let app = s(&a["app"]);
            let dest = if app.is_empty() { "this macOS auth prompt".into() } else { app };
            return Some((
                "mac_authenticate",
                format!("Enter your saved Mac admin password into {dest} (clicks 'Use Password...' if Touch ID is shown)."),
            ));
        }
        if name == "mac_apple"
            && matches!(s(&a["action"]).trim(), "delete_reminder" | "delete_event")
        {
            let act = s(&a["action"]);
            let kind = act.trim().trim_start_matches("delete_");
            let what = {
                let t = s(&a["title"]);
                if !t.is_empty() {
                    format!(" '{t}'")
                } else {
                    String::new()
                }
            };
            return Some(("delete_apple", format!("Delete Apple {kind}{what} from your synced devices.")));
        }
        if matches!(name, "mac_shell" | "windows_shell" | "vm_shell") {
            let cmd = s(&a["command"]);
            let cwd = ["cwd", "folder", "workdir", "working_dir", "dir"]
                .iter()
                .find_map(|k| a[*k].as_str().map(str::trim).filter(|v| !v.is_empty()));
            let where_lbl = match name {
                "mac_shell" => "Run on Mac",
                "windows_shell" => "Run on Windows",
                _ => "Run on VM",
            };
            let rm_targets = hive_protocol::rules::destructive_rm_targets(&cmd);
            let push = hive_protocol::rules::git_push_target(&cmd);
            let (drop_table, drop_db) = hive_protocol::rules::has_sql_drop(&cmd);
            let mut effects = Vec::new();
            if !rm_targets.is_empty() {
                effects.push(format!("Delete {} permanently (bypasses Trash).", short(&rm_targets.join(", "), 90)));
            }
            if push.as_ref().is_some_and(|(force, _)| *force) {
                effects.push("Force-push Git changes. This can overwrite remote history.".into());
            }
            if drop_table {
                effects.push("Drop a database table. This deletes its records.".into());
            }
            if drop_db {
                effects.push("Drop a database. This deletes all its tables and records.".into());
            }
            if let Some(why) = hive_protocol::rules::is_production_deploy_shell_in(&cmd, cwd) {
                if effects.is_empty() {
                    return Some(("publish_action", format!("{where_lbl}: {why} (requires explicit owner approval).")));
                }
                effects.push(format!("{why} (requires explicit owner approval)."));
            } else if let Some(why) = hive_protocol::rules::is_hive_restart_shell(&cmd) {
                if effects.is_empty() {
                    return Some(("restart_hive", format!("{where_lbl}: {why}.")));
                }
                effects.push(format!("{why}."));
            } else if let Some(why) = hive_protocol::rules::is_one_way_shell_in(&cmd, cwd) {
                if why.starts_with("outbound email/message") && effects.is_empty() {
                    return Some(("outbound_message", format!("{where_lbl}: {why}.")));
                }
                effects.push(format!("{why}."));
            }
            if !effects.is_empty() {
                return Some(("destructive_shell", format!("{where_lbl}: {}", effects.join(" "))));
            }
            if let Some((false, target)) = push {
                let dest = if target.is_empty() { String::new() } else { format!(" ({target})") };
                return Some(("git_push", format!("{where_lbl}: Push Git commits to remote{dest}. Remote branches, CI, and collaborators will see them.")));
            }
        }
        if name == "browser_js" {
            if let Some(summary) = hive_protocol::rules::classify_browser_js_publish(&s(&a["code"]), &s(&a["target_url"])) {
                return Some(("publish_action", summary));
            }
        }
        if matches!(name, "send_email" | "reply_or_forward_email" | "schedule_email" | "phone_send_sms")
            || name.ends_with("_send_message")
        {
            return Some(("outbound_message", hive_protocol::rules::format_outbound_tool_summary(name, a)));
        }
        if name == "ui" && s(&a["action"]).trim() == "install_addon" {
            return Some(("install_addon", format!("Install the Hive add-on '{}'. This adds external code to Hive.", s(&a["slug"]))));
        }
        if name == "ui" && s(&a["action"]).trim() == "publish_addon" {
            return Some(("publish_addon", format!("Publish Hive add-on '{}' to Marketplace (PII-scrubbed bundle).", s(&a["slug"]))));
        }
        if name == "rename_session" {
            let next = hive_protocol::short(s(&a["title"]).trim(), 90);
            if !next.is_empty() {
                return Some(("rename_session", format!("Rename session to \"{next}\"")));
            }
        }
        if a["one_way_door"] == true {
            let note = s(&a["approval_summary"]).trim().to_string();
            return Some(("one_way_door", if note.is_empty() { format!("Run {name}. The agent flagged this action as irreversible.") } else { note }));
        }
        None
    }

    pub(in crate::hive) fn classify_one_way_door_with_ctx(
        &self,
        name: &str,
        a: &Value,
    ) -> Option<(&'static str, String, String, String, String, String)> {
        if name == "browser_js" {
            let (tab, br) = (a["tab"].as_i64().unwrap_or(0), s(&a["browser"]));
            let (url, excerpt) = self
                .cached_browser_tab(&br, tab)
                .map(|(u, ex, _)| (u, ex))
                .unwrap_or_else(|| (s(&a["target_url"]), String::new()));
            let typed = self.typed_fields_for_tab(&br, tab);
            if let Some((summary, preview)) = hive_protocol::rules::format_browser_approval(
                Some(&s(&a["code"])), "", "", &url, &excerpt, &typed, &s(&a["preview"]),
            ) {
                return Some(("publish_action", summary, self.browser_target_app(a), url, preview, s(&a["preview_html"])));
            }
        }
        if let Some((act, summary)) = Self::classify_one_way_door(name, a) {
            let mut summary = summary;
            let mut preview = s(&a["preview"]).trim().to_string();
            let preview_html = s(&a["preview_html"]);
            let mut target_app = s(&a["target_app"]);
            let mut target_url = s(&a["target_url"]);
            if name == "rename_session" {
                let target_tid = a["task"].as_i64().unwrap_or(0);
                let old = if target_tid > 0 {
                    self.db.get("select title from tasks where id=?", args!(target_tid)).map(|r| s(&r["title"])).unwrap_or_default()
                } else {
                    String::new()
                };
                let next = hive_protocol::short(s(&a["title"]).trim(), 90);
                let reason = s(&a["reason"]).trim().to_string();
                if !old.is_empty() {
                    summary = format!("Rename session: \"{old}\" → \"{next}\"");
                }
                if preview.is_empty() {
                    let mut lines = Vec::new();
                    if !old.is_empty() { lines.push(format!("Previous name: {old}")); }
                    lines.push(format!("New name: {next}"));
                    if !reason.is_empty() { lines.push(format!("Reason: {reason}")); }
                    preview = lines.join("\n");
                }
            }
            if preview.is_empty() && act == "install_addon" {
                preview = format!("Install Marketplace add-on: {} (SHA-256 verified).", s(&a["slug"]));
            }
            if act == "publish_addon" {
                match ops::publish_addon_preview(self, &s(&a["slug"])) {
                    Ok((p, app, url)) => {
                        if preview.is_empty() { preview = p; }
                        if target_app.trim().is_empty() { target_app = app; }
                        if target_url.trim().is_empty() { target_url = url; }
                    }
                    Err(e) => {
                        if preview.is_empty() { preview = format!("Publish Marketplace add-on '{}': {e}", s(&a["slug"])); }
                    }
                }
            }
            if preview.is_empty() && matches!(act, "outbound_message" | "publish_action") {
                let parts: Vec<String> = [
                    ("To", s(&a["to"])), ("Cc", s(&a["cc"])), ("Subject", s(&a["subject"])),
                    ("Body", { let b = s(&a["body"]); if b.is_empty() { s(&a["text"]) } else { b } }),
                ].into_iter().filter(|(_, v)| !v.trim().is_empty()).map(|(k, v)| format!("{k}: {}", v.trim())).collect();
                if !parts.is_empty() { preview = short(&parts.join("\n"), 6000); }
            }
            return Some((act, summary, target_app, target_url, preview, preview_html));
        }
        if name == "browser_click" {
            let (tab, el_i, br) = (a["tab"].as_i64().unwrap_or(0), a["i"].as_i64().unwrap_or(0), s(&a["browser"]));
            if let Some((url, excerpt, els)) = self.cached_browser_tab(&br, tab) {
                if let Some((role, label)) = els.get(&el_i) {
                    let typed = self.typed_fields_for_tab(&br, tab);
                    if let Some((summary, detail)) = hive_protocol::rules::format_browser_approval(None, label, role, &url, &excerpt, &typed, &s(&a["preview"])) {
                        return Some(("publish_action", summary, self.browser_target_app(a), url, detail, s(&a["preview_html"])));
                    }
                }
            }
        }
        if name == "mac_input" && s(&a["action"]).trim() == "press" {
            let (app, el_i) = (s(&a["app"]).trim().to_string(), a["index"].as_i64().or_else(|| a["i"].as_i64()).unwrap_or(-1));
            if !app.is_empty() && el_i >= 0 {
                let g = self.ui_elements.lock().unwrap();
                if let Some((ctx, excerpt, els)) = g.get(&format!("mac:{}", app.to_ascii_lowercase())) {
                    if let Some((role, label)) = els.get(&el_i) {
                        if let Some((summary, detail)) = hive_protocol::rules::format_browser_approval(None, label, role, ctx, excerpt, &[], &s(&a["preview"])) {
                            return Some(("publish_action", summary, app, String::new(), detail, s(&a["preview_html"])));
                        }
                    }
                }
            }
        }
        None
    }

    pub(in crate::hive) fn approval_purpose(&self, task: i64, name: &str, a: &Value) -> String {
        for k in ["purpose", "reason", "why"] {
            let v = s(&a[k]);
            if !v.trim().is_empty() { return short(v.trim(), 200); }
        }
        if task > 0 {
            if let Some(row) = self.db.get("select coalesce(title,'') as title from tasks where id=?", args!(task)) {
                let ttl = s(&row["title"]);
                if !ttl.trim().is_empty() { return short(ttl.trim(), 200); }
            }
        }
        let act = s(&a["action"]);
        if !act.trim().is_empty() { format!("{name} ({})", act.trim()) } else { name.to_string() }
    }
}
