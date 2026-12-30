//! Mac background-window and browser localhost/file-picker execution guards.
use super::super::Hive;
use crate::args;
use hive_protocol::str_val as s;
use serde_json::Value;

impl Hive {
    pub(crate) fn holds_mac_takeover_lock(&self, agent: i64) -> bool {
        if agent <= 0 {
            return false;
        }
        let input_nodes: Vec<String> = self
            .locks
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(k, (holder, _))| {
                (*holder == agent)
                    .then(|| k.strip_suffix(" input").map(String::from))
                    .flatten()
            })
            .collect();
        input_nodes.into_iter().any(|nid| {
            self.db
                .get("select kind from nodes where id=?", args!(nid))
                .map_or(true, |r| s(&r["kind"]) == "mac")
        })
    }

    pub(in crate::hive) fn check_mac_background_window_guard(
        &self,
        name: &str,
        a: &Value,
        agent: i64,
    ) -> Option<String> {
        if !matches!(name, "mac_shell" | "mac_apple") || self.holds_mac_takeover_lock(agent) {
            return None;
        }
        if name == "mac_shell" {
            let cmd = ["command", "cmd"]
                .iter()
                .map(|k| s(&a[*k]))
                .find(|v| !v.is_empty())
                .unwrap_or_default();
            hive_protocol::rules::check_mac_background_window_cmd(&cmd)
        } else {
            hive_protocol::rules::check_mac_apple_foreground(a)
        }
    }

    pub(in crate::hive) fn check_browser_localhost_upload_guard(
        &self,
        name: &str,
        a: &Value,
    ) -> Option<String> {
        if !matches!(name, "browser_js" | "browser_click") {
            return None;
        }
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
        let url = cached
            .as_ref()
            .map(|(u, _, _)| u.as_str())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| a["target_url"].as_str().unwrap_or(""));
        if url.is_empty() || Self::is_localhost_url(url) {
            return None;
        }
        let low = s(&a["code"]).to_ascii_lowercase();
        let has_net = ["fetch(", "fetch (", "xmlhttprequest", ".open(", "axios", "sendbeacon("]
            .iter()
            .any(|k| low.contains(k));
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
        let hp = t
            .split_once("://")
            .map(|(_, r)| r)
            .unwrap_or(&t)
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .rsplit('@')
            .next()
            .unwrap_or("");
        if hp.starts_with('[') {
            return hp.starts_with("[::1]") || hp.starts_with("[0:0:0:0:0:0:0:1]");
        }
        let host = hp.split(':').next().unwrap_or("");
        matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0") || host.ends_with(".localhost")
    }

    fn mentions_localhost_url(low: &str) -> bool {
        [
            "http://localhost",
            "https://localhost",
            "//localhost",
            "http://127.0.0.1",
            "https://127.0.0.1",
            "//127.0.0.1",
            "http://[::1]",
            "https://[::1]",
            "//[::1]",
        ]
        .iter()
        .any(|pfx| {
            let mut s0 = 0;
            while let Some(pos) = low[s0..].find(pfx) {
                let end = s0 + pos + pfx.len();
                if low.as_bytes().get(end).copied().is_none_or(|b| {
                    matches!(b, b':' | b'/' | b'\'' | b'"' | b'`' | b'?' | b'#' | b' ' | b')')
                }) {
                    return true;
                }
                s0 = end;
            }
            false
        })
    }

    fn js_clicks_file_input(low: &str) -> bool {
        let has_ref = [
            "type=\"file\"",
            "type='file'",
            "type=file",
            ".type = 'file'",
            ".type = \"file\"",
            ".type='file'",
            ".type=\"file\"",
            "setattribute('type','file')",
            "setattribute('type', 'file')",
            "setattribute(\"type\",\"file\")",
            "setattribute(\"type\", \"file\")",
        ]
        .iter()
        .any(|p| low.contains(p));
        if !has_ref || !(low.contains(".click(") || low.contains(".showpicker(")) {
            return false;
        }
        let direct = [
            "file\"]).click(",
            "file']).click(",
            "file]).click(",
            "file\").click(",
            "file').click(",
            "file\"]).showpicker(",
            "file']).showpicker(",
            "file]).showpicker(",
        ]
        .iter()
        .any(|p| low.contains(p));
        direct || !(low.contains("datatransfer") && low.contains(".files"))
    }

    fn is_cached_file_input(role: &str, label: &str) -> bool {
        let (r, l) = (role.trim().to_ascii_lowercase(), label.trim().to_ascii_lowercase());
        matches!(r.as_str(), "input:file" | "file" | "input[type=file]" | "input (file)")
            || (r == "input" && (l == "(file)" || l == "file" || l.ends_with("(file)")))
    }
}
