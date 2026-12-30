//! Browser autonomy guard preventing premature owner punts when browser extensions are online.
use super::super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::str_val as s;
use serde_json::Value;

impl Hive {
    /// Block punting web-dashboard/browser/sign-in tasks to the owner when a Hive browser extension is online
    /// and this session has not yet performed genuine interactive browser effort (`browser_click`/`browser_type`/
    /// `browser_js`/`type_password`) on the target host — or saw a social SSO button and never clicked it.
    pub(crate) fn check_browser_autonomy_before_punt(&self, agent: i64, task: i64, text: &str) -> Result<(), String> {
        let browsers: Vec<String> = self.db
            .all("select id, kind, coalesce(display_name, name) as name, seen from nodes where kind='browser' order by seen desc", &[])
            .into_iter().filter(super::super::node_online)
            .map(|n| s(&n["name"])).filter(|n| !n.is_empty()).collect();
        if browsers.is_empty() { return Ok(()); }
        let target_hosts = hive_protocol::rules::verifiers::extract_url_hosts(text);
        let host_ok = |h: &str| target_hosts.is_empty() || (!h.is_empty() && target_hosts.iter().any(|th| h == th || h.ends_with(&format!(".{th}")) || th.ends_with(&format!(".{h}"))));
        let hosts_in = |raw: &str| hive_protocol::rules::verifiers::extract_url_hosts(raw);
        let cutoff = now() - 900_000;
        let (mut sso_labels, mut sso_host, mut last_sso_at, mut last_click_at, mut tried_target) = (Vec::<String>::new(), String::new(), 0i64, 0i64, false);
        let mut tab_hosts: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
        {
            let g = self.ui_elements.lock().unwrap();
            for (k, (url, excerpt, els)) in g.iter() {
                if !k.starts_with("browser:") { continue; }
                let hs = hosts_in(url);
                let uh = hs.first().cloned().unwrap_or_default();
                if let Some(tid) = k.rsplit(':').next().and_then(|n| n.parse::<i64>().ok()) { if !uh.is_empty() { tab_hosts.insert(tid, uh.clone()); } }
                if !host_ok(&uh) { continue; }
                let mut blob = format!("{excerpt}\n");
                for (idx, (role, lbl)) in els { blob.push_str(&format!("[{idx}] {role} \"{lbl}\"\n")); }
                for lbl in hive_protocol::rules::verifiers::extract_sso_buttons_from_elements(&blob) {
                    if !sso_labels.iter().any(|x| x.eq_ignore_ascii_case(&lbl)) { sso_labels.push(lbl); }
                    if sso_host.is_empty() { sso_host = uh.clone(); }
                }
            }
        }
        let mut active_host = String::new();
        let mut inspect_evt = |tool: &str, args_v: &Value, out_s: &str, at: i64| {
            let tab_h = args_v["tab"].as_i64().and_then(|t| tab_hosts.get(&t)).cloned().unwrap_or_default();
            let ev_host = hosts_in(&s(&args_v["url"])).into_iter().next()
                .or_else(|| hosts_in(out_s).into_iter().next())
                .filter(|h| !h.is_empty())
                .unwrap_or_else(|| if !tab_h.is_empty() { tab_h } else { active_host.clone() });
            if matches!(tool, "browser_open" | "browser_read") && !ev_host.is_empty() {
                active_host = ev_host.clone();
                if let Some(t) = args_v["tab"].as_i64().filter(|&n| n > 0) { tab_hosts.insert(t, ev_host.clone()); }
            }
            if tool == "browser_read" && host_ok(&ev_host) {
                let found = hive_protocol::rules::verifiers::extract_sso_buttons_from_elements(out_s);
                if !found.is_empty() {
                    last_sso_at = last_sso_at.max(at);
                    if sso_host.is_empty() && !ev_host.is_empty() { sso_host = ev_host.clone(); }
                    for lbl in found { if !sso_labels.iter().any(|x| x.eq_ignore_ascii_case(&lbl)) { sso_labels.push(lbl); } }
                }
            }
            let interactive = matches!(tool, "browser_click" | "browser_type" | "browser_js" | "browser_type_password")
                || (tool == "type_password" && s(&args_v["kind"]).trim() != "list");
            if interactive && (target_hosts.is_empty() || (!ev_host.is_empty() && host_ok(&ev_host)) || (ev_host.is_empty() && tab_hosts.values().any(|h| host_ok(h)))) {
                tried_target = true;
                if matches!(tool, "browser_click" | "browser_js") { last_click_at = last_click_at.max(at); }
            }
        };
        if agent > 0 {
            for r in self.db.all("select tool, coalesce(args,'{}') as args, coalesce(result,'') as result, at from calls where agent_id=? and (tool like 'browser_%' or tool='type_password') and at>? order by id asc", args!(agent, cutoff)) {
                let av: Value = serde_json::from_str(&s(&r["args"])).unwrap_or(Value::Null);
                let res_raw = s(&r["result"]);
                let out_s = serde_json::from_str::<Value>(&res_raw).ok().and_then(|v| v["text"].as_str().map(String::from)).unwrap_or(res_raw);
                inspect_evt(&s(&r["tool"]), &av, &out_s, r["at"].as_i64().unwrap_or(0));
            }
        }
        if agent > 0 || task > 0 {
            for r in self.db.all("select text, at from log where ((?>0 and agent_id=?) or (?>0 and task_id=?)) and who='tool-item' and (text like '%browser_%' or text like '%type_password%') and at>? order by id asc", args!(agent, agent, task, task, cutoff)) {
                if let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) {
                    inspect_evt(&s(&v["tool"]), &v["arguments"], &s(&v["output"]), r["at"].as_i64().unwrap_or(0));
                }
            }
        }
        let untried_sso = !sso_labels.is_empty() && (last_click_at == 0 || (last_sso_at > 0 && last_click_at < last_sso_at));
        if untried_sso && hive_protocol::rules::verifiers::check_manual_browser_punt_with_sso(text, true) {
            let host_lbl = if !sso_host.is_empty() { sso_host } else { target_hosts.first().cloned().unwrap_or_else(|| "the page".into()) };
            return Err(format!("Do not ask the owner to sign in manually yet — a social SSO button ({}) was visible on {host_lbl} and you have not clicked it yet. Try clicking the SSO button first via browser_click using Safari's live signed-in session (and pick up routine email OTP/verification links from signed-in Gmail in a background tab) before treating email/password CAPTCHA or missing vault credentials as a human-only blocker.", sso_labels.join(", ")));
        }
        if !hive_protocol::rules::verifiers::check_manual_browser_punt_with_sso(text, false) || tried_target { return Ok(()); }
        let auth_tail = if ops::is_always_allowed(self, "mac_input", "mac_authenticate") { "Signing into a platform is NOT a one-way door: complete Apple/platform sign-ins autonomously via `type_password`/`hive-cred`, Safari saved passwords/Passkey + `mac_input(action=\"authenticate\", enter=true)`, and Mac trusted-device 2FA popups (\"Allow\" + 6-digit code via `mac_screenshot` + `mac_input`). Only pause after genuinely trying and hitting a hard CAPTCHA, SMS/hardware-only gate, KYC/bank/SSN, or missing credentials." } else { "Only pause or assign to the owner after genuinely trying and hitting a hard human-only gate (CAPTCHA, 2FA/Passkey, KYC/bank/SSN, or missing vault login)." };
        Err(format!("Do not ask the owner to manually perform web dashboard/browser steps while Hive's browser extension is online ({}). Call `hive_hive:device(action=\"list\")` then `device(action=\"call\", tool=\"browser_open\", args={{\"url\":\"...\"}})` (plus `browser_read`/`browser_click`/`browser_type` and blind vault `type_password` if login is needed) to execute it directly yourself first. {auth_tail}", browsers.join(", ")))
    }
}
