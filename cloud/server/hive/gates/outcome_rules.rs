//! Outcome prose rules, deferred-work tracking, pause outcome checks, and browser SSO hints.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};

impl Hive {
    pub(crate) fn check_compiled_prose_rules(&self, _task: i64, text: &str) -> Result<(), (&'static str, String)> {
        if text.trim().is_empty() { return Ok(()); }
        self.check_raw_utc_rule(text).map_err(|e| ("raw utc timestamp", e))?;
        Ok(())
    }

    /// Reject `done=true` outcomes that dump deferred / "noted for later" / future-roadmap prose
    /// without registering matching tracked Hive tasks (typically via `add_tasks(..., depends_on=[...])`).
    pub(crate) fn check_deferred_work_tracked(&self, agent: i64, tid: i64, outcome: &str) -> Result<(), String> {
        let title = if tid > 0 { self.db.get("select title from tasks where id=?", args!(tid)).map(|r| s(&r["title"])).unwrap_or_default() } else { String::new() };
        self.check_recycled_outcome_images(tid, &title, outcome)?;
        self.check_compiled_prose_rules(tid, outcome).map_err(|(_, e)| e)?;
        let items = hive_protocol::rules::verifiers::extract_untracked_deferred_items(outcome);
        if items.is_empty() { return Ok(()); }
        let sig_tokens = |text: &str| -> std::collections::HashSet<String> {
            const STOP: &[&str] = &[
                "about", "after", "again", "also", "been", "before", "could", "deferred", "each", "follow", "from",
                "future", "have", "into", "item", "items", "just", "later", "left", "more", "most", "need", "needs",
                "next", "noted", "once", "only", "other", "over", "parked", "pass", "phase", "roadmap", "saved",
                "should", "some", "still", "task", "tasks", "that", "their", "them", "then", "there", "these", "they",
                "this", "todo", "under", "until", "using", "very", "when", "will", "with", "work", "would", "your",
            ];
            let low = text.to_ascii_lowercase();
            let mut toks: std::collections::HashSet<String> = low.split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| w.len() >= 4 && !STOP.contains(w))
                .map(|w| if w.len() >= 5 && w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("us") && !w.ends_with("is") { w[..w.len() - 1].to_string() } else { w.to_string() })
                .collect();
            if toks.is_empty() {
                const SSTOP: &[&str] = &["to", "of", "in", "on", "at", "by", "as", "or", "an", "is", "be", "it", "we", "do", "so", "if", "no", "for", "and", "the"];
                toks = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 2 && !SSTOP.contains(w)).map(String::from).collect();
            }
            toks
        };
        let mut tracked = if agent > 0 {
            self.db.all("select id, title, quote, status, mode, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and id!=? and status in ('waiting_on','open','working','queued','needs','idle')", args!(agent, tid))
        } else { vec![] };
        tracked.sort_by_key(|r| match s(&r["status"]).as_str() { "waiting_on" => 0, "open" | "queued" => 1, _ => 2 });
        let cands: Vec<std::collections::HashSet<String>> = tracked.into_iter()
            .filter(|r| !(s(&r["mode"]) == "direct" && s(&r["status"]) == "working"))
            .map(|r| sig_tokens(&if matches!(s(&r["status"]).as_str(), "waiting_on" | "open" | "queued") { format!("{} {}", s(&r["title"]), s(&r["quote"])) } else { s(&r["title"]) }))
            .collect();
        let missing: Vec<&str> = items.iter().filter(|it| {
            let itoks = sig_tokens(it);
            let req = if itoks.len() <= 1 { 1 } else { 2 };
            itoks.is_empty() || !cands.iter().any(|ct| itoks.intersection(ct).count() >= req)
        }).map(String::as_str).collect();
        if missing.is_empty() { return Ok(()); }
        let preview = missing.iter().take(3).map(|x| format!("\"{}\"", short(x, 80))).collect::<Vec<_>>().join("; ");
        let more = if missing.len() > 3 { format!(" (+{} more)", missing.len() - 3) } else { String::new() };
        Err(format!("Outcome lists deferred/future work not tracked as Hive tasks ({preview}{more}). Register each deferred item via add_tasks(..., depends_on=[<prereq_task_id>]) so it stays tracked in waiting_on until prerequisites finish (creating an open prerequisite/milestone task if needed), then cite the new #<id> task IDs in your outcome before closing Done."))
    }

    /// Validates a `done=false` pause/clarification outcome against dangling prior-turn pointers.
    /// Prior non-empty outcomes are archived atomically in `task_outcome_revisions` before update (append-only).
    pub(crate) fn prepare_pause_outcome(&self, tid: i64, new_out: &str, why: &str, need: &str, has_rich_attachment: bool) -> Result<String, String> {
        let (existing, ex_rich) = self.db
            .get("select coalesce(outcome,'') as o, (length(trim(coalesce(outcome_html,'')))>0 or length(trim(coalesce(outcome_diff,'')))>0) as r from tasks where id=?", args!(tid))
            .map(|r| (s(&r["o"]), r["r"].as_i64().unwrap_or(0) > 0))
            .unwrap_or_default();
        let archived_rich = self.db
            .get("select 1 from task_outcome_revisions where task_id=? and (length(trim(coalesce(outcome,'')))>=400 or length(trim(coalesce(outcome_html,'')))>0 or length(trim(coalesce(outcome_diff,'')))>0) limit 1", args!(tid))
            .is_some();
        let (new_trim, ex_trim, prompt_txt) = (new_out.trim(), existing.trim(), format!("{why}\n{need}"));
        if !new_trim.is_empty() {
            if let Some(err) = hive_protocol::rules::verifiers::check_dangling_review_pointer(new_trim, "", false) { return Err(err); }
        }
        let eff = if new_trim.is_empty() { ex_trim } else { new_trim };
        let has_saved_rich = has_rich_attachment || ex_rich || archived_rich || ex_trim.len() >= 400;
        if let Some(err) = hive_protocol::rules::verifiers::check_dangling_review_pointer(eff, &prompt_txt, has_saved_rich) { return Err(err); }
        self.check_compiled_prose_rules(tid, &format!("{new_trim}\n{prompt_txt}")).map_err(|(_, e)| e)?;
        Ok(new_trim.to_string())
    }

    /// Appends a concise SSO-first hint when `browser_read` sees sign-in inputs + social SSO buttons,
    /// or when `browser_open` navigates to an auth URL with no matching vault login.
    pub(crate) fn auth_sso_browser_hint(&self, tool: &str, url: &str, raw_out: &str) -> Option<String> {
        if tool == "browser_read" {
            let labels = hive_protocol::rules::verifiers::extract_sso_buttons_from_elements(raw_out);
            let low = raw_out.to_ascii_lowercase();
            let auth_surface = ["password", "email", "sign in", "signin", "log in", "login", "register", "sign up", "signup", "account", "oauth"].iter().any(|k| low.contains(k));
            if !labels.is_empty() && auth_surface {
                let tail = if ops::is_always_allowed(self, "mac_input", "mac_authenticate") { "Signing into a platform is NOT a one-way door: use Safari saved passwords/Passkey + mac_input(action=\"authenticate\", enter=true) and Mac trusted-device 2FA popups (\"Allow\" + 6-digit code via mac_screenshot + mac_input) autonomously; pause only for hard CAPTCHA or hardware-only gates, and leave the tab open (keep_open: true)." } else { "only pause for the owner if SSO itself hits a genuine CAPTCHA/2FA/Passkey gate, and leave the tab open (keep_open: true)." };
                return Some(format!("[Hive auth hint: Social SSO button(s) detected ({}). If no direct vault login exists in type_password(kind='list') or the email/password form has a CAPTCHA, click the Google/GitHub/Apple SSO button FIRST via browser_click using Safari's signed-in session; {tail}]", labels.join(", ")));
            }
        } else if tool == "browser_open" && crate::cred::matching_logins(url).is_empty() {
            let low = url.to_ascii_lowercase();
            if ["/login", "/signin", "/sign-in", "/acc/l", "/acc/r", "/auth", "/register", "/signup", "/sign-up", "/oauth", "accounts."].iter().any(|k| low.contains(k)) {
                return Some("[Hive auth hint: No direct vault login found for this auth URL. Run browser_read to check for a Google/GitHub/Apple SSO button and click it first via browser_click using Safari's signed-in session before pausing for the owner.]".into());
            }
        }
        None
    }
}
