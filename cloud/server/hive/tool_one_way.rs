//! One-way-door classification, UI element cache and direct-exec approval helpers for tool calls.
use super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::Value;
use std::collections::{HashMap};
use std::sync::Arc;

type CachedTab = (String, String, HashMap<i64, (String, String)>);

impl Hive {
    pub(crate) fn holds_mac_takeover_lock(&self, agent: i64) -> bool {
        if agent <= 0 { return false; }
        let input_nodes: Vec<String> = self.locks.lock().unwrap().iter()
            .filter_map(|(k, (holder, _))| (*holder == agent).then(|| k.strip_suffix(" input").map(String::from)).flatten())
            .collect();
        input_nodes.into_iter().any(|nid| {
            self.db.get("select kind from nodes where id=?", args!(nid)).map_or(true, |r| s(&r["kind"]) == "mac")
        })
    }
    pub(super) fn check_mac_background_window_guard(&self, name: &str, a: &Value, agent: i64) -> Option<String> {
        if !matches!(name, "mac_shell" | "mac_apple") || self.holds_mac_takeover_lock(agent) {
            return None;
        }
        if name == "mac_shell" {
            let cmd = ["command", "cmd"].iter().map(|k| s(&a[*k])).find(|v| !v.is_empty()).unwrap_or_default();
            hive_protocol::rules::check_mac_background_window_cmd(&cmd)
        } else {
            hive_protocol::rules::check_mac_apple_foreground(a)
        }
    }
    fn cached_browser_tab(&self, br: &str, tab: i64) -> Option<CachedTab> {
        if tab <= 0 { return None; }
        let g = self.ui_elements.lock().unwrap();
        let key = format!("browser:{}:{tab}", br.trim());
        g.get(&key).or_else(|| g.iter().find(|(k, _)| k.starts_with("browser:") && k.ends_with(&format!(":{tab}"))).map(|(_, v)| v)).cloned()
    }
    pub(super) fn check_browser_localhost_upload_guard(&self, name: &str, a: &Value) -> Option<String> {
        if !matches!(name, "browser_js" | "browser_click") { return None; }
        let cached = self.cached_browser_tab(&s(&a["browser"]), a["tab"].as_i64().unwrap_or(0));
        if name == "browser_click" {
            let el_i = a["i"].as_i64().unwrap_or(0);
            if let Some((url, _, els)) = cached {
                if let Some((role, label)) = els.get(&el_i) {
                    if Self::is_cached_file_input(role, label) {
                        return Some(format!("Blocked `browser_click` on cached `<input type=\"file\">` element [{el_i}] on {} — clicking a file input opens a blocking native OS file picker. Use DataTransfer/File injection instead.", if url.is_empty() { "this tab" } else { url.as_str() }));
                    }
                }
            }
            return None;
        }
        let url = cached.as_ref().map(|(u, _, _)| u.as_str()).filter(|u| !u.is_empty()).unwrap_or_else(|| a["target_url"].as_str().unwrap_or(""));
        if url.is_empty() || Self::is_localhost_url(url) { return None; }
        let low = s(&a["code"]).to_ascii_lowercase();
        let has_net = ["fetch(", "fetch (", "xmlhttprequest", ".open(", "axios", "sendbeacon("].iter().any(|k| low.contains(k));
        if has_net && Self::mentions_localhost_url(&low) {
            return Some(format!("Blocked `browser_js` on non-localhost tab ({url}): cross-origin fetch/XHR to localhost/loopback is blocked by browser CORS/Private Network Access. Stage bytes locally and inject via DataTransfer/File instead."));
        }
        if has_net && low.contains("file://") {
            return Some(format!("Blocked `browser_js` on non-localhost tab ({url}): `file://` fetch/XHR is blocked by browser security policy. Read/encode locally and inject via DataTransfer/File instead."));
        }
        if low.contains("showopenfilepicker") || Self::js_clicks_file_input(&low) {
            return Some(format!("Blocked `browser_js` on non-localhost tab ({url}): `showOpenFilePicker()` / `<input type=\"file\">.click()` opens a blocking native OS file picker. Populate `input.files` via `new DataTransfer()` + `change` event instead."));
        }
        None
    }
    fn is_localhost_url(url: &str) -> bool {
        let t = url.trim().to_ascii_lowercase();
        let hp = t.split_once("://").map(|(_, r)| r).unwrap_or(&t).split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("");
        if hp.starts_with('[') { return hp.starts_with("[::1]") || hp.starts_with("[0:0:0:0:0:0:0:1]"); }
        let host = hp.split(':').next().unwrap_or("");
        matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0") || host.ends_with(".localhost")
    }
    fn mentions_localhost_url(low: &str) -> bool {
        ["http://localhost", "https://localhost", "//localhost", "http://127.0.0.1", "https://127.0.0.1", "//127.0.0.1", "http://[::1]", "https://[::1]", "//[::1]"].iter().any(|pfx| {
            let mut s0 = 0;
            while let Some(pos) = low[s0..].find(pfx) {
                let end = s0 + pos + pfx.len();
                if low.as_bytes().get(end).copied().is_none_or(|b| matches!(b, b':' | b'/' | b'\'' | b'"' | b'`' | b'?' | b'#' | b' ' | b')')) { return true; }
                s0 = end;
            }
            false
        })
    }
    fn js_clicks_file_input(low: &str) -> bool {
        let has_ref = ["type=\"file\"", "type='file'", "type=file", ".type = 'file'", ".type = \"file\"", ".type='file'", ".type=\"file\"", "setattribute('type','file')", "setattribute('type', 'file')", "setattribute(\"type\",\"file\")", "setattribute(\"type\", \"file\")"].iter().any(|p| low.contains(p));
        if !has_ref || !(low.contains(".click(") || low.contains(".showpicker(")) { return false; }
        let direct = ["file\"]).click(", "file']).click(", "file]).click(", "file\").click(", "file').click(", "file\"]).showpicker(", "file']).showpicker(", "file]).showpicker("].iter().any(|p| low.contains(p));
        direct || !(low.contains("datatransfer") && low.contains(".files"))
    }
    fn is_cached_file_input(role: &str, label: &str) -> bool {
        let (r, l) = (role.trim().to_ascii_lowercase(), label.trim().to_ascii_lowercase());
        matches!(r.as_str(), "input:file" | "file" | "input[type=file]" | "input (file)") || (r == "input" && (l == "(file)" || l == "file" || l.ends_with("(file)")))
    }
    pub(super) fn classify_one_way_door(name: &str, a: &Value) -> Option<(&'static str, String)> {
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
        if name == "mac_apple" && matches!(s(&a["action"]).trim(), "delete_reminder" | "delete_event") {
            let act = s(&a["action"]);
            let kind = act.trim().trim_start_matches("delete_");
            let what = { let t = s(&a["title"]); if !t.is_empty() { format!(" '{t}'") } else { String::new() } };
            return Some(("delete_apple", format!("Delete Apple {kind}{what} from your synced devices.")));
        }
        if matches!(name, "mac_shell" | "windows_shell" | "vm_shell") {
            let cmd = s(&a["command"]);
            let cwd = ["cwd", "folder", "workdir", "working_dir", "dir"].iter().find_map(|k| a[*k].as_str().map(str::trim).filter(|v| !v.is_empty()));
            let where_lbl = match name { "mac_shell" => "Run on Mac", "windows_shell" => "Run on Windows", _ => "Run on VM" };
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
        if matches!(name, "send_email" | "reply_or_forward_email" | "schedule_email" | "phone_send_sms") || name.ends_with("_send_message") {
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
    pub(super) fn cache_ui_elements(&self, name: &str, a: &Value, output: &str) {
        if name == "browser_read" {
            let tab = a["tab"].as_i64().unwrap_or(0);
            if tab <= 0 { return; }
            let url = output.lines().nth(1).map(str::trim).filter(|l| l.starts_with("http")).unwrap_or("").to_string();
            let mut map = HashMap::new();
            let mut body_lines: Vec<&str> = Vec::new();
            let mut in_els = false;
            for (idx, line) in output.lines().enumerate() {
                if line.trim() == "Elements:" { in_els = true; continue; }
                if !in_els {
                    if idx >= 2 {
                        let t = line.trim();
                        if !t.is_empty() && body_lines.len() < 40 { body_lines.push(t); }
                    }
                    continue;
                }
                if let Some((i, role, label)) = Self::parse_indexed_ui_line(line) {
                    map.insert(i, (role, label));
                }
            }
            let excerpt = short(&body_lines.join("\n"), 1200);
            let key = format!("browser:{}:{tab}", s(&a["browser"]).trim());
            let mut g = self.ui_elements.lock().unwrap();
            if g.len() > 64 { g.clear(); }
            g.insert(key, (url, excerpt, map));
        } else if name == "browser_type" {
            let (tab, el_i, text) = (a["tab"].as_i64().unwrap_or(0), a["i"].as_i64().unwrap_or(0), s(&a["text"]));
            if tab <= 0 || el_i <= 0 || text.trim().is_empty() { return; }
            let br = s(&a["browser"]).trim().to_string();
            let mut g = self.ui_elements.lock().unwrap();
            let bkey = format!("browser:{br}:{tab}");
            let lbl = g.get(&bkey).or_else(|| g.iter().find(|(k, _)| k.starts_with("browser:") && k.ends_with(&format!(":{tab}"))).map(|(_, v)| v))
                .and_then(|(_, _, els)| els.get(&el_i)).map(|(_, l)| l.clone()).unwrap_or_default();
            let low = lbl.to_ascii_lowercase();
            if ["password", "passcode", "secret", "cvv", "card number", "ssn"].iter().any(|k| low.contains(k)) { return; }
            let tkey = format!("typed:{br}:{tab}");
            g.entry(tkey).or_insert_with(|| (String::new(), String::new(), HashMap::new())).2.insert(el_i, (lbl, short(text.trim(), 4000)));
        } else if name == "mac_input" && s(&a["action"]).trim() == "read" {
            let app = s(&a["app"]).trim().to_string();
            if app.is_empty() { return; }
            let ctx = output.lines().next().map(str::trim).unwrap_or(&app).to_string();
            let mut map = HashMap::new();
            let mut text_lines: Vec<String> = Vec::new();
            for line in output.lines().skip(1) {
                if let Some((i, role, label)) = Self::parse_indexed_ui_line(line) {
                    if matches!(role.as_str(), "textArea" | "textField" | "staticText") && label.len() >= 12 && text_lines.len() < 12 {
                        text_lines.push(label.clone());
                    }
                    map.insert(i, (role, label));
                }
            }
            let excerpt = short(&text_lines.join("\n"), 1200);
            let key = format!("mac:{}", app.to_ascii_lowercase());
            let mut g = self.ui_elements.lock().unwrap();
            if g.len() > 64 { g.clear(); }
            g.insert(key, (ctx, excerpt, map));
        }
    }
    fn parse_indexed_ui_line(line: &str) -> Option<(i64, String, String)> {
        let rest = line.trim().strip_prefix('[')?;
        let close = rest.find(']')?;
        let idx: i64 = rest[..close].trim().parse().ok()?;
        let after = rest[close + 1..].trim();
        let sp = after.find(' ')?;
        let mut role = after[..sp].trim().to_string();
        let rem = after[sp + 1..].trim();
        let q_start = rem.find('"')?;
        let q_rest = &rem[q_start + 1..];
        let (mut label, mut esc, mut end_idx) = (String::new(), false, q_rest.len());
        for (byte_idx, ch) in q_rest.char_indices() {
            if esc { label.push(ch); esc = false; continue; }
            if ch == '\\' { esc = true; continue; }
            if ch == '"' { end_idx = byte_idx + 1; break; }
            label.push(ch);
        }
        if role.eq_ignore_ascii_case("input") && q_rest.get(end_idx..).unwrap_or("").trim().eq_ignore_ascii_case("(file)") {
            role = "input:file".into();
            if label.is_empty() { label = "(file)".into(); }
        }
        if label.is_empty() { return None; }
        Some((idx, role, label))
    }
    fn browser_target_app(&self, a: &Value) -> String {
        let bid = s(&a["browser"]).trim().to_string();
        let row = if !bid.is_empty() {
            self.db.get("select coalesce(nullif(display_name,''), name) as n from nodes where id=?", args!(bid))
        } else {
            self.db.get("select coalesce(nullif(display_name,''), name) as n from nodes where kind='browser' order by seen desc limit 1", &[])
        };
        let name = row.map(|r| s(&r["n"]).trim().to_string()).unwrap_or_default();
        if name.is_empty() { "Browser".into() } else { name }
    }
    fn typed_fields_for_tab(&self, browser: &str, tab: i64) -> Vec<(String, String)> {
        if tab <= 0 { return vec![]; }
        let g = self.ui_elements.lock().unwrap();
        let tkey = format!("typed:{}:{tab}", browser.trim());
        g.get(&tkey).or_else(|| g.iter().find(|(k, _)| k.starts_with("typed:") && k.ends_with(&format!(":{tab}"))).map(|(_, v)| v))
            .map(|(_, _, m)| { let mut kv: Vec<(i64, &(String, String))> = m.iter().map(|(&i, v)| (i, v)).collect(); kv.sort_by_key(|(i, _)| *i); kv.into_iter().map(|(_, v)| v.clone()).collect() })
            .unwrap_or_default()
    }
    pub(super) fn classify_one_way_door_with_ctx(&self, name: &str, a: &Value) -> Option<(&'static str, String, String, String, String, String)> {
        if name == "browser_js" {
            let (tab, br) = (a["tab"].as_i64().unwrap_or(0), s(&a["browser"]));
            let (url, excerpt) = self.cached_browser_tab(&br, tab).map(|(u, ex, _)| (u, ex)).unwrap_or_else(|| (s(&a["target_url"]), String::new()));
            let typed = self.typed_fields_for_tab(&br, tab);
            if let Some((summary, preview)) = hive_protocol::rules::format_browser_approval(Some(&s(&a["code"])), "", "", &url, &excerpt, &typed, &s(&a["preview"])) {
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
                } else { String::new() };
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
                    ("To", s(&a["to"])),
                    ("Cc", s(&a["cc"])),
                    ("Subject", s(&a["subject"])),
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
    pub(super) fn approval_purpose(&self, task: i64, name: &str, a: &Value) -> String {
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
    pub(crate) fn is_direct_exec_tool(tool: &str) -> bool {
        matches!(
            tool,
            "mac_shell"
                | "windows_shell"
                | "mac_apple"
                | "mac_input"
                | "browser_click"
                | "browser_js"
                | "ui"
                | "rename_session"
                | "send_email"
                | "reply_or_forward_email"
                | "schedule_email"
                | "phone_send_sms"
        ) || tool.ends_with("_send_message")
    }
    pub(crate) fn clean_one_way_args(a: &Value) -> Value {
        let mut clean = a.clone();
        if let Some(m) = clean.as_object_mut() {
            m.remove("approval_id");
            m.remove("confirmed");
        }
        clean
    }
    pub(crate) fn one_way_hash(name: &str, a: &Value) -> String {
        let clean = Self::clean_one_way_args(a);
        crate::util::hash(&format!("{name}:{clean}"))
    }
    pub(crate) fn exec_direct_approval(self: &Arc<Self>, id: &str, task: i64, agent: i64, tool: &str, args: &Value, summary: &str, silent: bool, comment: &str) {
        // The owner explicitly approved this exact tool call; bypass the prompt-recording `add_tasks`
        // pre-gate while keeping `agent`/`task` intact for locks, node attribution, and logging.
        struct RestoreNeedsAddTask<'a> {
            hive: &'a Hive,
            agent: i64,
            saved: Option<String>,
        }
        impl Drop for RestoreNeedsAddTask<'_> {
            fn drop(&mut self) {
                if let Some(prev) = self.saved.take() {
                    self.hive.with_evidence_mut(self.agent, |ev| {
                        if ev.needs_add_task.is_none() {
                            ev.needs_add_task = Some(prev);
                        }
                    });
                }
            }
        }
        let saved_needs_add_task = if agent > 0 {
            self.with_evidence_mut(agent, |ev| ev.needs_add_task.take())
        } else {
            None
        };
        let restore = RestoreNeedsAddTask { hive: self, agent, saved: saved_needs_add_task };
        let (ok, output) = match self.tool_dispatch(tool, args, agent, task, false) {
            Ok(v) if !v["error"].is_null() => (false, s(&v["error"])),
            Ok(v) => (true, if v.is_string() { s(&v) } else if !s(&v["text"]).is_empty() { s(&v["text"]) } else { v.to_string() }),
            Err(e) => (false, e),
        };
        drop(restore);
        let snippet = short(output.trim(), 1200);
        let line = if ok {
            if snippet.is_empty() { format!("Direct approval completed [{id}]: {summary}") } else { format!("Direct approval completed [{id}]: {summary}\n{snippet}") }
        } else { format!("Direct approval failed [{id}]: {summary}\n{snippet}") };
        self.log(agent, task, 0, "hive", &line);
        self.bump();
        if ok && silent && comment.is_empty() { return; }
        if task > 0 || agent > 0 {
            let extra = if comment.is_empty() { String::new() } else { format!(" Owner note: {comment}") };
            let note = if ok { format!("Owner APPROVED approval {id} ({tool}) and Hive already executed it directly: {}.{} Do not re-run this action; verify and continue.", short(&snippet, 600), extra) }
            else { format!("Owner APPROVED approval {id} ({tool}) and Hive ran it directly, but it failed: {}.{}", short(&snippet, 600), extra) };
            self.notify_agent_event(agent, task, "approval", &note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exec_direct_approval_bypasses_add_tasks_gate_and_restores_evidence() {
        let state = std::env::temp_dir().join(format!("hive-oneway-{}", std::process::id()));
        std::fs::create_dir_all(&state).unwrap();
        let hive = Hive::new(
            crate::db::Db::open(":memory:"),
            state.clone(),
            None,
            crate::hive::Engine::Codex { cmd: String::new(), env: vec![] },
            "test".into(),
            "http://127.0.0.1:8790".into(),
        );
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w1','working',1,1)", &[]);
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated) values(0,'','T1','q','working',?,1,1)", args!(aid));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        hive.with_evidence_mut(aid, |ev| ev.needs_add_task = Some("pending owner ask".into()));

        // Without the bypass, tool_dispatch rejects non-meta tools with `call add_tasks FIRST`.
        let blocked = hive.tool_dispatch("mac_shell", &json!({"command": "echo hi"}), aid, tid, false).unwrap_err();
        assert!(blocked.contains("add_tasks"), "expected add_tasks gate error, got: {blocked}");

        // Direct approval execution bypasses the pre-gate (fails only because no Mac node is registered)
        // and leaves the agent's pending `needs_add_task` intact for its next normal turn.
        hive.exec_direct_approval("apr-1", tid, aid, "mac_shell", &json!({"command": "echo hi"}), "Run echo", false, "");
        let logged = hive.db.get("select text from log where task_id=? and who='hive' order by id desc limit 1", args!(tid)).unwrap();
        let log_text = s(&logged["text"]);
        assert!(!log_text.contains("add_tasks"), "direct approval must not trip add_tasks gate: {log_text}");
        assert!(log_text.contains("Hive has no tool called mac_shell"), "expected dispatch past gate, got: {log_text}");
        assert_eq!(hive.current_evidence(aid).needs_add_task.as_deref(), Some("pending owner ask"));
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn browser_localhost_upload_guard_blocks_cross_origin_file_fetch_and_file_pickers() {
        let hive = Hive::new(crate::db::Db::open(":memory:"), std::env::temp_dir(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
        hive.cache_ui_elements("browser_read", &json!({"browser":"b1","tab":41}), "Portal\nhttps://portal.example.com/upload\n\nElements:\n[1] input \"Title\" (text)\n[2] input \"\" (file)\n[3] input \"Choose File\" (file)\n[4] button \"Continue\"\n");
        hive.cache_ui_elements("browser_read", &json!({"browser":"b1","tab":42}), "Local\nhttp://127.0.0.1:8790/app\n\nElements:\n[1] button \"Save\"\n");
        for bad_js in ["fetch('http://localhost:8790/api/files/1')", "fetch('http://127.0.0.1:8000/img.png')", "const x = new XMLHttpRequest(); x.open('GET', 'http://[::1]:8790/a.bin'); x.send();", "fetch('file:///Users/you/photo.png')", "await window.showOpenFilePicker()", "document.querySelector('input[type=\"file\"]').click()", "const i = document.createElement('input'); i.type = 'file'; i.click();"] {
            assert!(hive.check_browser_localhost_upload_guard("browser_js", &json!({"browser":"b1","tab":41,"code":bad_js})).is_some_and(|e| e.contains("Blocked `browser_js`")), "must block {bad_js}");
        }
        assert!(hive.check_browser_localhost_upload_guard("browser_js", &json!({"browser":"b1","tab":42,"code":"fetch('http://127.0.0.1:8790/api/state')"})).is_none());
        assert!(hive.check_browser_localhost_upload_guard("browser_js", &json!({"browser":"b1","tab":41,"code":"const f = document.querySelector('input[type=\"file\"]'); const dt = new DataTransfer(); dt.items.add(new File(['ok'], 'a.txt')); f.files = dt.files; f.dispatchEvent(new Event('change', {bubbles:true}));"})).is_none());
        assert!(hive.check_browser_localhost_upload_guard("browser_click", &json!({"browser":"b1","tab":41,"i":2})).is_some_and(|e| e.contains("input type=\"file\"")));
        assert!(hive.check_browser_localhost_upload_guard("browser_click", &json!({"browser":"b1","tab":41,"i":3})).is_some());
        assert!(hive.check_browser_localhost_upload_guard("browser_click", &json!({"browser":"b1","tab":41,"i":1})).is_none());
        assert!(hive.check_browser_localhost_upload_guard("browser_click", &json!({"browser":"b1","tab":41,"i":4})).is_none());
    }

    #[test]
    fn production_deploy_shell_classifies_as_mandatory_publish_action() {
        for (tool, pfx, cmd) in [
            ("mac_shell", "Run on Mac:", "npx wrangler deploy"), ("vm_shell", "Run on VM:", "HOME=/root npx wrangler deploy"),
            ("windows_shell", "Run on Windows:", "npm run deploy"), ("mac_shell", "Run on Mac:", "git push origin staging && npx wrangler deploy"),
            ("mac_shell", "Run on Mac:", "npx wrangler pages deploy dist --project-name app"), ("mac_shell", "Run on Mac:", "npx wrangler d1 migrations apply app --remote"),
            ("mac_shell", "Run on Mac:", "vercel --prod"), ("mac_shell", "Run on Mac:", "cargo publish"),
        ] {
            let (act, msg) = Hive::classify_one_way_door(tool, &json!({"command": cmd})).unwrap_or_else(|| panic!("must gate {tool}: {cmd}"));
            assert_eq!(act, "publish_action");
            assert!(msg.starts_with(pfx) && msg.contains("(requires explicit owner approval)."), "msg={msg}");
        }
        for safe in ["HOME=/root npx wrangler deploy --env staging", "npx wrangler deploy -e preview", "npx wrangler deploy --dry-run", "npm run deploy:staging", "npx wrangler pages deploy dist --branch preview", "npx wrangler deployments list", "npx wrangler d1 migrations apply app --local", "echo \"wrangler deploy\"", "vercel"] {
            assert_eq!(Hive::classify_one_way_door("mac_shell", &json!({"command": safe})), None, "unexpected gate: {safe}");
        }
        let hive = Hive::new(crate::db::Db::open(":memory:"), std::env::temp_dir(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
        assert!(ops::ASK_FIRST.contains(&"publish_action") && ops::set_autonomy_mode(&hive, "autopilot").is_ok());
        assert!(!ops::is_always_allowed(&hive, "mac_shell", "publish_action") && !ops::is_always_allowed(&hive, "vm_shell", "publish_action") && ops::set_approval_policy(&hive, "mac_shell", "publish_action", true).is_err());
    }
}
