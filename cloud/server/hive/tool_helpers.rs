//! Owner-prompt task quote grounding, server-side outcome image auto-upload, and checklist outcome preservation helpers.
use super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) struct ActiveFootprint { pub tid: i64, pub status: String, pub same_scope: bool, pub writes: Vec<String>, pub reads: Vec<String> }

#[derive(Default)]
pub(super) struct FootprintMatchPlan { pub auto_deps: Vec<i64>, pub overlap_paths: Vec<String>, pub defer_after_new: Vec<i64> }

impl Hive {
    pub(crate) fn resolve_end_status(v: &Value, allow_subagents_yield: bool, require_explicit: bool) -> Result<(bool, Option<&'static str>), String> {
        let raw_st = s(&v["status"]).trim().to_ascii_lowercase();
        let done_opt = v.get("done").and_then(Value::as_bool);
        if raw_st.is_empty() {
            return match done_opt {
                Some(b) => Ok((b, None)),
                None if !require_explicit => Ok((false, None)),
                None => Err(if allow_subagents_yield {
                    "Give `status` (\"done\"|\"waiting_for_owner\"|\"blocked\"|\"waiting_for_subagents\") or `done` (true/false).".into()
                } else {
                    "Give `status` (\"done\"|\"waiting_for_owner\"|\"blocked\") or `done` (true/false).".into()
                }),
            };
        }
        let (st, implied_done) = match raw_st.as_str() {
            "done" => ("done", true),
            "working" => ("working", false),
            "waiting_for_owner" => ("waiting_for_owner", false),
            "blocked" => ("blocked", false),
            "parked" => ("parked", false),
            "waiting_for_subagents" if allow_subagents_yield => ("waiting_for_subagents", false),
            other => return Err(if allow_subagents_yield {
                format!("Invalid `status` '{other}': expected \"done\", \"working\", \"waiting_for_owner\", \"blocked\", \"parked\", or \"waiting_for_subagents\".")
            } else {
                format!("Invalid `status` '{other}': expected \"done\", \"working\", \"waiting_for_owner\", \"blocked\", or \"parked\".")
            }),
        };
        if let Some(d) = done_opt {
            if d != implied_done {
                return Err(format!("Conflicting `status=\"{st}\"` and `done={d}`: omit `done` or pass matching values."));
            }
        }
        Ok((implied_done, Some(st)))
    }

    pub(crate) fn normalize_end_payload(v: &Value, allow_subagents_yield: bool) -> Result<Value, String> {
        Self::normalize_end_payload_opts(v, allow_subagents_yield, false)
    }

    pub(crate) fn normalize_end_payload_opts(v: &Value, allow_subagents_yield: bool, require_explicit: bool) -> Result<Value, String> {
        let (done, st) = Self::resolve_end_status(v, allow_subagents_yield, require_explicit)?;
        let mut out = if v.is_object() { v.clone() } else { json!({}) };
        if let Some(m) = out.as_object_mut() {
            m.insert("done".into(), json!(done));
            if let Some(st) = st {
                m.insert("status".into(), json!(st));
                if st == "waiting_for_owner" {
                    m.insert("human_required".into(), json!(true));
                    if s(m.get("needs_kind").unwrap_or(&Value::Null)).trim().is_empty() {
                        m.insert("needs_kind".into(), json!("owner"));
                    }
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn validate_field_option_details(fields: &[Value]) -> Result<(), String> {
        for f in fields {
            for o in f["options"].as_array().into_iter().flatten() {
                if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(&s(&o["label"]), &s(&o["detail"])) {
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn normalize_quote_key(raw: &str) -> String {
        raw.to_ascii_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn quote_content_words(raw: &str) -> Vec<String> {
        const STOP: &[&str] = &[
            "the", "a", "an", "and", "or", "but", "in", "on", "at", "to", "for", "of", "with", "by", "from", "as",
            "is", "are", "was", "were", "be", "been", "being", "it", "its", "this", "that", "these", "those", "i",
            "me", "my", "we", "our", "you", "your", "can", "could", "would", "should", "will", "do", "does", "did",
            "have", "has", "had", "just", "also", "so", "if", "then", "than", "into", "onto", "about", "up", "out",
            "please", "pls", "now", "all",
        ];
        let mut out = Vec::new();
        for tok in raw.to_ascii_lowercase().split(|c: char| !c.is_alphanumeric()) {
            if tok.chars().count() < 2 || STOP.contains(&tok) { continue; }
            let stem = if tok.len() >= 4 && tok.ends_with('s') && !tok.ends_with("ss") && !tok.ends_with("us") && !tok.ends_with("is") {
                &tok[..tok.len() - 1]
            } else {
                tok
            };
            if stem.chars().count() >= 2 && !STOP.contains(&stem) && !out.iter().any(|w| w == stem) {
                out.push(stem.to_string());
            }
        }
        out
    }

    pub(crate) fn collect_session_owner_prompts(&self, agent: i64, task: i64, req_id: i64) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |raw: String| {
            let t = raw.trim();
            if !t.is_empty() && t != "Imported session" && !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        };
        if req_id > 0 {
            if let Some(r) = self.db.get("select text from requests where id=?", args!(req_id)) {
                push(s(&r["text"]));
            }
        }
        if task > 0 {
            if let Some(r) = self.db.get("select quote from tasks where id=?", args!(task)) {
                push(s(&r["quote"]));
            }
        }
        if agent > 0 {
            for r in self.db.all(
                "select distinct r.text from tasks t join requests r on r.id=t.request_id where t.agent_id=? and t.request_id>0 order by r.id desc limit 16",
                args!(agent),
            ) {
                push(s(&r["text"]));
            }
            for r in self.db.all(
                "select quote from tasks where agent_id=? and coalesce(mode,'worker')!='checklist' and status!='dropped' order by id desc limit 12",
                args!(agent),
            ) {
                push(s(&r["quote"]));
            }
            for r in self.db.all(
                "select text from log where (agent_id=?1 or (?2>0 and task_id=?2)) and who='owner' order by id desc limit 40",
                args!(agent, task),
            ) {
                push(s(&r["text"]));
            }
            if let Some(preview) = self.current_evidence(agent).needs_add_task {
                push(preview);
            }
        }
        out
    }

    pub(crate) fn is_quote_grounded_in_prompts(quote: &str, owner_prompts: &[String]) -> bool {
        if owner_prompts.is_empty() { return true; }
        let q_norm = Self::normalize_quote_key(quote);
        if q_norm.is_empty() { return false; }
        let q_all: Vec<&str> = q_norm.split_whitespace().collect();
        let mut union_words: HashSet<String> = HashSet::new();
        let mut union_all: HashSet<String> = HashSet::new();
        for p in owner_prompts {
            let p_norm = Self::normalize_quote_key(p);
            if p_norm.is_empty() { continue; }
            if (q_all.len() >= 2 || q_norm.chars().count() >= 4) && p_norm.contains(&q_norm) {
                return true;
            }
            let p_all_cnt = p_norm.split_whitespace().count();
            if p_all_cnt >= 2 && q_norm.contains(&p_norm) {
                return true;
            }
            for w in Self::quote_content_words(p) { union_words.insert(w); }
            for w in p_norm.split_whitespace() { union_all.insert(w.to_string()); }
        }
        let q_content = Self::quote_content_words(quote);
        if !q_content.is_empty() {
            let matched = q_content.iter().filter(|w| union_words.contains(w.as_str())).count();
            if q_content.len() == 1 {
                return matched == 1;
            }
            return matched > 0 && matched * 100 >= q_content.len() * 45;
        }
        let matched_all = q_all.iter().filter(|&&w| union_all.contains(w)).count();
        matched_all > 0 && matched_all * 100 >= q_all.len() * 45
    }

    fn percent_decode_path(raw: &str) -> String {
        let (b, mut out, mut i) = (raw.as_bytes(), Vec::with_capacity(raw.len()), 0);
        let hex = |c: u8| match c { b'0'..=b'9' => Some(c - b'0'), b'a'..=b'f' => Some(c - b'a' + 10), b'A'..=b'F' => Some(c - b'A' + 10), _ => None };
        while i < b.len() {
            if b[i] == b'%' && i + 2 < b.len() {
                if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                    continue;
                }
            }
            out.push(b[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn is_sensitive_image_path(path: &std::path::Path) -> bool {
        let low = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        if low.starts_with("/proc/") || low.starts_with("/sys/") || low.starts_with("/dev/")
            || low.contains("/.ssh/") || low.contains("hive-github")
            || low.starts_with("/var/lib/hive/tokens/")
        {
            return true;
        }
        let fname = low.rsplit('/').next().unwrap_or("");
        matches!(fname, "hive.db" | "hive.db-wal" | "hive.db-shm" | "creds.json" | "phone-token" | "pair-code.json" | ".env" | ".env.local")
            || (fname.starts_with(".env.") && !matches!(fname, ".env.example" | ".env.sample" | ".env.template"))
    }

    fn resolve_server_outcome_image(&self, raw_url: &str, folder: &str) -> Option<std::path::PathBuf> {
        let raw = raw_url.trim().strip_prefix('<').and_then(|s| s.strip_suffix('>')).unwrap_or(raw_url.trim()).trim();
        let low = raw.to_ascii_lowercase();
        if raw.is_empty()
            || low.starts_with("http://")
            || low.starts_with("https://")
            || low.starts_with("data:")
            || low.starts_with("/api/files/")
            || low.starts_with("api/files/")
            || low.starts_with("/app/")
            || low.starts_with("/api/file-preview")
        {
            return None;
        }
        fn strip_q_frag(s: &str) -> &str { s.split(['?', '#']).next().unwrap_or(s) }
        let expand_tilde = |s: &str| -> String {
            if let Some(rest) = s.strip_prefix("~/") {
                if let Ok(home) = std::env::var("HOME") {
                    if !home.is_empty() { return format!("{}/{rest}", home.trim_end_matches('/')); }
                }
            }
            s.to_string()
        };
        let path_str = if let Some(q) = raw.strip_prefix("hive://file?") {
            let val = q.split('#').next().unwrap_or(q).split('&').find_map(|kv| kv.strip_prefix("path="))?;
            expand_tilde(strip_q_frag(&Self::percent_decode_path(val)))
        } else if let Some(rest) = raw.strip_prefix("hive:///") {
            expand_tilde(&format!("/{}", strip_q_frag(&Self::percent_decode_path(rest))))
        } else if let Some(rest) = raw.strip_prefix("file://").or_else(|| raw.strip_prefix("FILE://")) {
            let r = rest.strip_prefix("localhost").filter(|x| x.starts_with('/')).unwrap_or(rest);
            expand_tilde(strip_q_frag(&Self::percent_decode_path(r)))
        } else if raw.starts_with('/') || raw.starts_with("~/") {
            expand_tilde(strip_q_frag(&Self::percent_decode_path(raw)))
        } else if !raw.contains("://") && !folder.trim().is_empty() {
            let rel = strip_q_frag(&Self::percent_decode_path(raw)).trim_start_matches("./").to_string();
            if rel.is_empty() || rel.contains("..") || rel.starts_with('/') { return None; }
            std::path::PathBuf::from(folder.trim()).join(rel).to_string_lossy().into_owned()
        } else {
            return None;
        };
        let pb = std::path::PathBuf::from(&path_str);
        let is_img_ext = pb.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "heic" | "bmp")
        });
        if !is_img_ext || !pb.is_file() || Self::is_sensitive_image_path(&pb) {
            return None;
        }
        if let Ok(canon) = std::fs::canonicalize(&pb) {
            if Self::is_sensitive_image_path(&canon) { return None; }
        }
        Some(pb)
    }

    /// Auto-uploads Markdown image references (`![...](/abs/path.png)`, `![...](file:///abs/path.png)`)
    /// that exist locally on this Hive server into `/api/files/<id>`, preserving any non-local paths
    /// untouched so Mac/Web can resolve them via `/api/file-preview?path=...&raw=1`.
    pub(crate) fn auto_upload_outcome_images(&self, outcome: &str, folder: &str) -> String {
        if !outcome.contains("![") { return outcome.to_string(); }
        let b = outcome.as_bytes();
        let mut out = String::with_capacity(outcome.len());
        let mut uploaded: HashMap<std::path::PathBuf, Option<String>> = HashMap::new();
        let mut pos = 0usize;
        let mut in_fence = false;
        let mut in_inline = false;
        while pos < b.len() {
            if !in_inline && outcome[pos..].starts_with("```") {
                in_fence = !in_fence;
                out.push_str("```");
                pos += 3;
                continue;
            }
            if !in_fence && b[pos] == b'`' {
                in_inline = !in_inline;
                out.push('`');
                pos += 1;
                continue;
            }
            if !in_fence && !in_inline && b[pos] == b'!' && pos + 1 < b.len() && b[pos + 1] == b'[' {
                let open_br = pos + 1;
                let mut cb = None;
                let mut i = open_br + 1;
                while i < b.len() {
                    match b[i] {
                        b'\n' | b'[' => break,
                        b']' => { cb = Some(i); break; }
                        _ => i += 1,
                    }
                }
                if let Some(cb) = cb {
                    if cb + 1 < b.len() && b[cb + 1] == b'(' {
                        let url_start = cb + 2;
                        let (mut j, mut depth, mut cp) = (url_start, 0usize, None);
                        while j < b.len() {
                            match b[j] {
                                b'\n' => break,
                                b'(' => depth += 1,
                                b')' if depth == 0 => { cp = Some(j); break; }
                                b')' => depth -= 1,
                                _ => {}
                            }
                            j += 1;
                        }
                        if let Some(cp) = cp {
                            let rewritten = self.resolve_server_outcome_image(&outcome[url_start..cp], folder).and_then(|lp| {
                                let key = std::fs::canonicalize(&lp).unwrap_or_else(|_| lp.clone());
                                uploaded.entry(key).or_insert_with(|| {
                                    let data = std::fs::read(&lp).ok().filter(|d| !d.is_empty() && d.len() <= 15 * 1024 * 1024)?;
                                    let fname = lp.file_name().and_then(|n| n.to_str()).unwrap_or("image.png");
                                    let saved = self.save_file(fname, &data, "outcome");
                                    saved.file_name()
                                        .and_then(|n| n.to_str())
                                        .and_then(|n| n.split_once('-'))
                                        .and_then(|(id, _)| id.parse::<i64>().ok())
                                        .filter(|&id| id > 0)
                                        .map(|id| format!("/api/files/{id}"))
                                }).clone()
                            });
                            if let Some(api_url) = rewritten {
                                out.push_str(&outcome[pos..url_start]);
                                out.push_str(&api_url);
                                out.push(')');
                            } else {
                                out.push_str(&outcome[pos..=cp]);
                            }
                            pos = cp + 1;
                            continue;
                        }
                    }
                }
            }
            let ch = outcome[pos..].chars().next().unwrap();
            out.push(ch);
            pos += ch.len_utf8();
        }
        out
    }

    pub(crate) fn close_checklist_task_done(self: &Arc<Self>, agent: i64, tid: i64, row: &Value, item: &Value, ts: i64, caller_task_id: i64) -> Result<Value, String> {
        let (old_out, old_html, old_diff, old_ctrl) = (s(&row["outcome"]), s(&row["outcome_html"]), s(&row["outcome_diff"]), s(&row["controls_json"]));
        let (existing_updated, existing_reviewed) = (row["updated"].as_i64().unwrap_or(0), row["reviewed_at"].as_i64().unwrap_or(0));
        let has_existing = !old_out.trim().is_empty() || !old_html.trim().is_empty() || !old_diff.trim().is_empty() || !old_ctrl.trim().is_empty();
        let (keep_req, raw_out, out_html, out_diff) = (item["keep_outcome"] == true, s(&item["outcome"]), s(&item["outcome_html"]), s(&item["outcome_diff"]));
        let controls_json = item.get("setting_controls").and_then(Value::as_array).filter(|a| !a.is_empty()).and_then(|a| serde_json::to_string(a).ok()).unwrap_or_default();
        let caller_empty = raw_out.trim().is_empty() && out_html.trim().is_empty() && out_diff.trim().is_empty() && controls_json.is_empty();
        if caller_empty && !has_existing {
            return Err(format!("Give a concrete verified `outcome`, `outcome_html`, `outcome_diff`, or `setting_controls` when closing task #{tid}."));
        }
        let out = if keep_req || raw_out.trim().is_empty() { String::new() } else { self.auto_upload_outcome_images(&raw_out, &self.task_folder(tid)) };
        if item["manual"] != true {
            let unresolved: Vec<i64> = self.unresolved_deps(&self.task_deps(row)).into_iter().filter(|&d| d != caller_task_id).collect();
            if !unresolved.is_empty() {
                if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
                let wait_lbl = unresolved.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                self.db.run("update tasks set status='waiting_on', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, controls_json=case when ?!='' then ? else controls_json end, progress='Deliverable saved — waiting on prerequisites', completed_at=0, updated=? where id=?", args!(out.trim(), out.trim(), out_html.trim(), out_html.trim(), out_diff.trim(), out_diff.trim(), controls_json.as_str(), controls_json.as_str(), ts, tid));
                ops::resolve_open_clarifications(self, tid, agent, "waiting_on");
                self.close_agent_tabs(tid, "end_tasks_waiting_on");
                return Ok(json!({"id": tid, "status": "waiting_on", "waiting_on": unresolved, "note": format!("Deliverable saved on task #{tid}, but prerequisite(s) {wait_lbl} are not done yet — kept in `waiting_on` instead of marking done prematurely.")}));
            }
        }
        let caller_aid = if caller_task_id > 0 {
            self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(caller_task_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0)
        } else { 0 };
        let parsed_follow_up: Option<(String, String, Value, Value)> = if item["follow_up"].is_object() {
            let fu = &item["follow_up"];
            let fq = s(&fu["question"]).trim().to_string();
            if fq.is_empty() { return Err("`follow_up.question` must be non-empty.".into()); }
            if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(&fq) {
                return Err(format!("Task #{tid} follow_up.question rejected: {err}"));
            }
            let fwhy = s(&fu["why"]).trim().to_string();
            let ffields = ops::normalize_clarify_fields(&fu["fields"])?;
            Self::validate_field_option_details(&ffields)?;
            let fopts = if !ffields.is_empty() && fu["options"].as_array().is_none_or(Vec::is_empty) {
                vec![json!({"label":"Approve & continue","detail":"","recommended":true,"preference_key":"","preference_value":""})]
            } else {
                Self::normalize_ask_options(&fu["options"])?
            };
            for o in &fopts {
                if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(&s(&o["label"])) {
                    return Err(format!("Task #{tid} follow_up option rejected: {err}"));
                }
            }
            Some((fq, fwhy, json!(fopts), json!(ffields)))
        } else { None };
        let (preserve_existing, engaged_or_followup) = self.should_preserve_existing_outcome(agent, tid, row, item, &out, &out_html, &out_diff, &controls_json);
        if preserve_existing {
            if let Some(err) = hive_protocol::rules::verifiers::check_visible_outcome_surface(&old_out, &old_html, &old_diff, &old_ctrl) {
                return Err(format!("Task #{tid} existing outcome cannot be preserved: {err}"));
            }
        } else {
            if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
            if let Some(err) = hive_protocol::rules::verifiers::check_visible_outcome_surface(&out, &out_html, &out_diff, &controls_json) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if parsed_follow_up.is_none() {
                if let Some(err) = hive_protocol::rules::verifiers::check_buried_decision_prose(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            }
            if let Some(err) = hive_protocol::rules::verifiers::check_outcome_hygiene_for_task_db(&s(&row["title"]), &s(&row["quote"]), &out, parsed_follow_up.is_some() || self.has_registered_followup(agent, tid, &out)) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Some(err) = hive_protocol::rules::verifiers::check_unmet_owner_prereq(&out) {
                if self.db.get("select 1 from tasks where agent_id=? and id!=? and ((coalesce(assignee,'agent')='owner' and status in ('open','working','needs')) or status='needs') limit 1", args!(agent, tid)).is_none() {
                    return Err(format!("Task #{tid} outcome rejected: {err}"));
                }
            }
            if let Err(err) = self.check_outcome_file_refs(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Err(err) = self.check_deferred_work_tracked(agent, tid, &out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Some(err) = hive_protocol::rules::verifiers::check_task_outcome_alignment_with_policy(&s(&row["title"]), &s(&row["quote"]), &out, &out_html, if !out_diff.trim().is_empty() { &out_diff } else { &controls_json }, self.has_before_after_screenshot_rule(row)) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Err(err) = self.check_tangible_deliverable_gate(agent, tid, &s(&row["title"]), &s(&row["quote"]), &out, &out_html, &out_diff, &controls_json) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Err(err) = Self::check_population_coverage_gate(&s(&row["title"]), &s(&row["quote"]), &out, &out_html, &out_diff) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Err(err) = Self::check_audit_recommendation_waiting_gate(&s(&row["title"]), &s(&row["quote"]), &out, parsed_follow_up.is_some()) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
        }
        self.precheck_bug_class_for_task_done(agent, caller_aid, tid, row, item, &out, preserve_existing)?;
        if !preserve_existing {
            let mut img_urls = Vec::new();
            let mut scan = out.as_str();
            while let Some(i) = scan.find("](/api/files/") {
                let after = &scan[i + 2..];
                let Some(end) = after.find(')') else { break; };
                let url = &after[..end];
                if [".png", ".jpg", ".jpeg", ".webp"].iter().any(|ext| url.to_ascii_lowercase().ends_with(ext)) { img_urls.push(url.to_string()); }
                scan = &after[end + 1..];
            }
            if !img_urls.is_empty() {
                let siblings = self.db.all("select id, title, outcome from tasks where agent_id=? and id!=? and mode='checklist' and status='done' and outcome like '%/api/files/%'", args!(agent, tid));
                for url in &img_urls {
                    if let Some(dup) = siblings.iter().find(|r| s(&r["outcome"]).contains(url.as_str())) {
                        return Err(format!("Duplicate visual proof `{url}` is already attached to task `{}`. Render and attach a dedicated screenshot focused specifically on task #{tid}'s own change.", s(&dup["title"])));
                    }
                }
            }
            let out_norm: String = out.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
            if out_norm.chars().count() >= 100 {
                let out_toks = Self::outcome_content_tokens(&out);
                let out_len = out_norm.chars().count();
                for sib in self.db.all("select id, title, outcome from tasks where agent_id=? and id!=? and mode='checklist' and status='done' and length(trim(coalesce(outcome,'')))>=100", args!(agent, tid)) {
                    let sib_out = s(&sib["outcome"]);
                    let sib_norm: String = sib_out.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
                    let sib_len = sib_norm.chars().count();
                    let near_same_len = out_len.min(sib_len) * 100 >= out_len.max(sib_len) * 80;
                    let dup_text = sib_norm == out_norm || (near_same_len && !out_toks.is_empty() && {
                        let sib_toks = Self::outcome_content_tokens(&sib_out);
                        let denom = out_toks.len().max(sib_toks.len());
                        denom > 0 && out_toks.intersection(&sib_toks).count() * 100 >= denom * 85
                    });
                    if dup_text {
                        return Err(format!("Duplicate outcome rejected: task `{}` already holds this same answer. Put each verified answer in ONE task only — never repeat the same answer in two different places.", s(&sib["title"])));
                    }
                }
            }
        }
        if item["manual"] != true {
            let eff_aid = if caller_aid > 0 { caller_aid } else { agent };
            let eff_tid = if caller_task_id > 0 { caller_task_id } else { tid };
            let (v_out, v_html, v_diff) = if preserve_existing { (old_out.as_str(), old_html.as_str(), old_diff.as_str()) } else { (out.as_str(), out_html.as_str(), out_diff.as_str()) };
            self.verify_subagent_acceptance_on_end_tasks((eff_aid, eff_tid, tid), row, (v_out, v_html, v_diff))?;
        }
        if preserve_existing {
            let summary_src = if !old_out.trim().is_empty() { old_out.trim() } else if !old_diff.trim().is_empty() { "Diff attached" } else { "Interactive outcome attached" };
            let prog = format!("[done] {}", short(summary_src, 240));
            let new_updated = if existing_updated > 0 { existing_updated } else { ts };
            let new_reviewed = if engaged_or_followup {
                if s(&row["status"]) == "done" && existing_reviewed > 0 && existing_reviewed >= new_updated { existing_reviewed } else { existing_reviewed.max(new_updated).max(ts) }
            } else { existing_reviewed };
            self.db.run("update tasks set status='done', needs_kind='', progress=?, why='', need='', started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=?, updated=? where id=?", args!(prog, ts, new_reviewed, new_updated, tid));
        } else {
            let summary_src = if !out.trim().is_empty() { out.trim() } else if !out_diff.trim().is_empty() { "Diff attached" } else { "Interactive outcome attached" };
            let prog = format!("[done] {}", short(summary_src, 240));
            let changed = i64::from(s(&row["status"]) != "done" || old_out.trim() != out.trim() || old_html.trim() != out_html.trim() || old_diff.trim() != out_diff.trim());
            self.db.run("update tasks set status='done', needs_kind='', outcome=?, outcome_html=?, outcome_diff=?, controls_json=?, progress=?, why='', need='', started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(out.trim(), out_html.trim(), out_diff.trim(), controls_json, prog, ts, changed, changed, ts, tid));
        }
        ops::resolve_open_clarifications(self, tid, agent, "task_done");
        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{tid}")));
        self.close_agent_tabs(tid, "end_tasks");
        if let Some(infs) = item["influences"].as_array().filter(|x| !x.is_empty()) { crate::hive::catchup_view::record_influences(self, agent, tid, "end_tasks", infs); }
        let unblocked = self.unblock_dependents(tid);
        let mut entry = json!({"id": tid, "status": "done"});
        if preserve_existing { entry["kept_outcome"] = json!(true); }
        if !unblocked.is_empty() { entry["unblocked"] = json!(unblocked); }
        if let Some((fq, fwhy, fopts, ffields)) = parsed_follow_up {
            ops::save_followup_clarification(self, tid, &fwhy, &fq, &fopts, &ffields);
            let mut fu_out = json!({"question": fq, "options": fopts, "non_blocking": true});
            if ffields.as_array().is_some_and(|a| !a.is_empty()) { fu_out["fields"] = ffields; }
            entry["follow_up"] = fu_out;
        }
        self.apply_bug_class_on_task_done(agent, caller_aid, tid, row, item, &out, &mut entry)?;
        self.attach_commit_reminder(agent, tid, &mut entry);
        Ok(entry)
    }

    fn task_owner_engaged(&self, agent: i64, tid: i64, row: &Value) -> bool {
        if row["reviewed_at"].as_i64().unwrap_or(0) > 0 { return true; }
        let scope = format!("task:{tid}");
        if self.db.get("select 1 from objects where kind='clarification_trajectory' and scope=?1 and status='resolved' and (coalesce(json_extract(data_json,'$.answered_at'),0)>0 or coalesce(json_extract(data_json,'$.resolved_reason'),'') in ('owner_reply','answered','owner_progress','owner_complete')) limit 1", args!(scope)).is_some()
            || self.db.get("select 1 from log where task_id=?1 and (who='owner' or who like 'owner %') limit 1", args!(tid)).is_some()
            || self.db.get("select 1 from tasks where agent_id=?1 and id>?2 and status!='dropped' and coalesce(follows_up_id,0)=?2 limit 1", args!(agent, tid)).is_some()
        { return true; }
        let (tid_at, tid_upd) = (row["at"].as_i64().unwrap_or(0), row["updated"].as_i64().unwrap_or(0));
        let (root_tid, root_quote) = self.db.get("select coalesce(t.id,0) as id, coalesce(t.quote,'') as q from agents a left join tasks t on t.id=a.task_id where a.id=?1", args!(agent)).map(|r| (r["id"].as_i64().unwrap_or(0), s(&r["q"]))).unwrap_or((0, String::new()));
        let owner_logs = self.db.all("select trim(coalesce(text,'')) as txt, at from log where agent_id=?1 and (coalesce(task_id,0)=0 or task_id=?2) and (who='owner' or who like 'owner %') order by id asc", args!(agent, root_tid));
        owner_logs.iter().any(|r| {
            let lat = r["at"].as_i64().unwrap_or(0);
            lat > tid_at || (tid_upd > 0 && lat >= tid_upd && (owner_logs.len() >= 2 || (!root_quote.trim().is_empty() && s(&r["txt"]) != root_quote.trim())))
        })
    }

    fn outcome_introduces_new_refs(old_out: &str, new_out: &str) -> bool {
        let extract = |txt: &str| -> HashSet<String> {
            txt.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | '`'))
                .filter_map(|tok| {
                    let t = tok.trim_end_matches(['.', ',', ';', ':', '!', '?']);
                    if t.starts_with("http://") || t.starts_with("https://") || t.starts_with("/api/files/") { Some(t.to_string()) }
                    else { t.find("/api/files/").map(|i| t[i..].to_string()) }
                }).collect()
        };
        let new_refs = extract(new_out);
        if new_refs.is_empty() { return false; }
        let old_refs = extract(old_out);
        new_refs.iter().any(|r| !old_refs.contains(r))
    }

    pub(super) fn outcome_content_tokens(text: &str) -> HashSet<String> {
        const STOP: &[&str] = &["the", "and", "for", "with", "this", "that", "from", "into", "have", "has", "been", "was", "were", "are", "not", "but", "all", "can", "now", "our", "you", "your", "one", "out", "its", "per", "via", "also", "just", "only", "more", "than", "then", "when"];
        let (mut toks, mut cur) = (HashSet::new(), String::new());
        let flush = |cur: &mut String, toks: &mut HashSet<String>| {
            let w = std::mem::take(cur).to_lowercase();
            if w.chars().count() >= 2 && !STOP.contains(&w.as_str()) { toks.insert(w); }
        };
        for c in text.chars() {
            if c.is_alphanumeric() && !c.is_ascii() && (c as u32) >= 0x2E80 { flush(&mut cur, &mut toks); toks.insert(c.to_string()); }
            else if c.is_alphanumeric() { cur.push(c); }
            else { flush(&mut cur, &mut toks); }
        }
        flush(&mut cur, &mut toks);
        toks
    }

    fn has_new_execution_evidence(old_out: &str, new_out: &str) -> bool {
        const EXTS: &[&str] = &["rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "swift", "kt", "java", "sql", "css", "html", "json", "toml", "yaml", "yml", "sh", "csv", "pdf", "svg", "png", "jpg", "jpeg", "webp"];
        const SIGS: &[&str] = &["implemented", "deployed", "shipped", "merged", "patched", "migrated", "rebuilt", "refactored", "installed", "published", "benchmarked", "tests pass", "test pass", "tests passed", "test passed", "0 failed", "exit 0", "cargo test", "cargo clippy", "npm test", "pytest"];
        let (old_low, new_low) = (old_out.to_ascii_lowercase(), new_out.to_ascii_lowercase());
        if SIGS.iter().any(|sig| new_low.contains(sig) && !old_low.contains(sig)) { return true; }
        new_out.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | '`' | ',' | ';')).any(|raw| {
            let tok = raw.trim_matches(['.', ':', '!', '?']);
            tok.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && stem.chars().last().is_some_and(char::is_alphanumeric) && EXTS.contains(&ext.to_ascii_lowercase().as_str()) && !old_low.contains(&tok.to_ascii_lowercase()))
        })
    }

    fn is_housekeeping_recap_closure(old_out: &str, new_out: &str, has_followup: bool) -> bool {
        const META: &[&str] = &["owner chose", "owner selected", "owner picked", "owner confirmed", "owner approved", "owner answered", "owner replied", "owner opted", "owner decided", "user chose", "user selected", "user picked", "user confirmed", "chosen by owner", "selected by owner", "confirmed by owner", "confirmed with owner", "saved as a", "standing rule", "standing project", "naming rule", "project rule", "cleared the", "decision view", "one-off decision", "one-off view", "tracked in #", "tracked in task", "moved to #", "moved to task", "handed off to", "follow-up", "follow up", "followup", "superseded by", "hive://task/", "already delivered", "already saved", "closing this task", "closing task", "no further action"];
        let (old_t, new_t) = (old_out.trim(), new_out.trim());
        if new_t.is_empty() || (new_t.contains("```") && !old_t.contains("```")) { return false; }
        if !old_t.is_empty() && old_t == new_t { return true; }
        let (old_len, new_len) = (old_t.chars().count(), new_t.chars().count());
        if new_len > old_len.max(260) + 180 || Self::has_new_execution_evidence(old_t, new_t) { return false; }
        let low = new_t.to_ascii_lowercase();
        let new_toks = Self::outcome_content_tokens(new_t);
        let mut meta_hits = META.iter().filter(|m| low.contains(**m)).count();
        if has_followup && meta_hits == 0 && new_toks.contains("confirmed") { meta_hits = 1; }
        let overlap = if old_t.is_empty() { 0.0 } else if new_toks.is_empty() { 1.0 } else {
            let old_toks = Self::outcome_content_tokens(old_t);
            new_toks.iter().filter(|t| old_toks.contains(*t)).count() as f64 / new_toks.len() as f64
        };
        (!old_t.is_empty() && overlap >= 0.65 && new_len <= old_len + 60)
            || (has_followup && (meta_hits >= 1 || (!old_t.is_empty() && overlap >= 0.40 && new_len <= old_len + 80)))
            || (new_len <= old_len.max(240) + 120 && (meta_hits >= 2 || (!old_t.is_empty() && meta_hits >= 1 && overlap >= 0.35)))
    }

    /// Shared boilerplate/recap outcome-preservation check for both `end_tasks` (`close_checklist_task_done`)
    /// and `scheduler_lifecycle::finish()` (`checklist` / `external` closures).
    /// Returns `(preserve_existing, owner_engaged_or_has_followup)`.
    pub(crate) fn should_preserve_existing_outcome(
        &self,
        agent: i64,
        tid: i64,
        row: &Value,
        item: &Value,
        out: &str,
        out_html: &str,
        out_diff: &str,
        controls_json: &str,
    ) -> (bool, bool) {
        let (old_out, old_html, old_diff, old_ctrl) = (
            s(&row["outcome"]),
            s(&row["outcome_html"]),
            s(&row["outcome_diff"]),
            s(&row["controls_json"]),
        );
        let existing_at = row["at"].as_i64().unwrap_or(0);
        let has_existing = !old_out.trim().is_empty()
            || !old_html.trim().is_empty()
            || !old_diff.trim().is_empty()
            || !old_ctrl.trim().is_empty();
        if !has_existing {
            return (false, false);
        }
        let keep_req = item["keep_outcome"] == true;
        let caller_empty = out.trim().is_empty()
            && out_html.trim().is_empty()
            && out_diff.trim().is_empty()
            && controls_json.is_empty();
        let explicit_keep = keep_req || caller_empty;
        let identical = out.trim() == old_out.trim()
            && out_html.trim() == old_html.trim()
            && out_diff.trim() == old_diff.trim()
            && (controls_json.is_empty() || controls_json == old_ctrl);
        let owner_engaged = self.task_owner_engaged(agent, tid, row);
        let has_followup = self
            .db
            .get(
                "select 1 from tasks where agent_id=?1 and id>?2 and mode in ('checklist','external') and status!='dropped' and (coalesce(follows_up_id,0)=?2 or at>?3) limit 1",
                args!(agent, tid, existing_at),
            )
            .is_some();
        let no_new_rich = (out_html.trim().is_empty() || out_html.trim() == old_html.trim())
            && (out_diff.trim().is_empty() || out_diff.trim() == old_diff.trim())
            && (controls_json.is_empty() || controls_json == old_ctrl)
            && !Self::outcome_introduces_new_refs(&old_out, out);
        let preserve = explicit_keep
            || identical
            || (no_new_rich
                && (owner_engaged || has_followup)
                && Self::is_housekeeping_recap_closure(&old_out, out, has_followup));
        (preserve, owner_engaged || has_followup)
    }

    /// True when re-pausing an already-paused (`needs`) or already-read (`reviewed_at > 0`) task with semantically equivalent blocker/outcome (>=60% overlap, same options/fields, no new rich refs).
    pub(crate) fn is_semantic_repause(&self, tid: i64, row: &Value, why: &str, need: &str, out: &str, out_html: &str, out_diff: &str, opts: &[Value], fields: &[Value]) -> bool {
        let already_paused = s(&row["status"]) == "needs";
        if !already_paused && row["reviewed_at"].as_i64().unwrap_or(0) <= 0 { return false; }
        let (ow, on, oo, oh, od) = (s(&row["why"]), s(&row["need"]), s(&row["outcome"]), s(&row["outcome_html"]), s(&row["outcome_diff"]));
        if (!out_html.trim().is_empty() && out_html.trim() != oh.trim()) || (!out_diff.trim().is_empty() && out_diff.trim() != od.trim()) || (!out.trim().is_empty() && Self::outcome_introduces_new_refs(&oo, out)) || Self::outcome_introduces_new_refs(&format!("{ow} {on}"), &format!("{why} {need}")) { return false; }
        if !opts.is_empty() || !fields.is_empty() {
            let cl = ops::open_clarify_for(self, tid);
            let lbls = |v: &[Value], k: &str| v.iter().map(|o| s(&o[k]).trim().to_ascii_lowercase()).collect::<Vec<_>>();
            let old_o = cl["options"].as_array().map(|a| lbls(a, "label")).unwrap_or_default();
            let new_o = lbls(opts, "label");
            if (!old_o.is_empty() && !new_o.is_empty() && old_o != new_o) || cl["fields"].as_array().map(|a| lbls(a, "id")).unwrap_or_default() != lbls(fields, "id") { return false; }
        }
        let toks = |t: &str| -> HashSet<String> { const ST: &[&str] = &["the", "and", "for", "with", "this", "that", "from", "into", "have", "has", "been", "was", "were", "are", "not", "but", "all", "can", "now", "our", "you", "your", "one", "out", "its", "per", "via", "also", "just", "only", "more", "than", "then", "when", "or", "to", "of", "in", "on", "at", "by", "as", "is", "be", "it", "we", "do", "so", "if", "please"]; t.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 2 && !ST.contains(w)).map(String::from).collect() };
        let eq60 = |a: &str, b: &str| { let (at, bt) = (a.trim(), b.trim()); if bt.is_empty() || at == bt { return true; } if at.is_empty() { return false; } let (ta, tb) = (toks(at), toks(bt)); let d = ta.len().max(tb.len()); tb.is_empty() || (d > 0 && ta.intersection(&tb).count() * 100 >= d * 60) };
        let (ob, nb) = (format!("{} {}", ow.trim(), on.trim()), format!("{} {}", why.trim(), need.trim()));
        (if ob.trim().is_empty() && nb.trim().is_empty() { already_paused } else { eq60(&ob, &nb) }) && (out.trim().is_empty() || eq60(&oo, out))
    }

    /// Guard for parent subagent recovery (`handoff(action='resume'|'drop')`):
    /// control plane can manage any task; a worker can only manage its own child subagents
    /// or same-project secondary subagents (never itself or unrelated projects).
    pub(crate) fn can_manage_subagent(&self, actor: ops::Actor, to_tid: i64) -> Result<(), String> {
        if to_tid <= 0 { return Err("Give a valid target subagent task id.".into()); }
        let target = self.db.get(
            "select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as agent_role, coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) as parent_task_id, trim(coalesce(json_extract(r.context,'$.handoff_from'),'')) as handoff_from from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?",
            args!(to_tid),
        ).ok_or_else(|| format!("No such task #{to_tid}."))?;
        if actor.is_control_plane() { return Ok(()); }
        if to_tid == actor.task_id { return Err("Cannot resume or drop your own task via handoff.".into()); }
        let t_aid = target["agent_id"].as_i64().unwrap_or(0);
        if actor.agent_id > 0 && t_aid == actor.agent_id {
            return Err("Target belongs to the same session agent, not a child subagent.".into());
        }
        let parent_id = target["parent_task_id"].as_i64().unwrap_or(0);
        if parent_id > 0 {
            if parent_id == actor.task_id { return Ok(()); }
            if actor.agent_id > 0 && self.db.get("select 1 from tasks where id=? and agent_id=? limit 1", args!(parent_id, actor.agent_id)).is_some() {
                return Ok(());
            }
        }
        let hf = s(&target["handoff_from"]);
        if !hf.is_empty() && actor.agent_id > 0 && self.db.get("select name from agents where id=?", args!(actor.agent_id)).is_some_and(|r| s(&r["name"]) == hf) {
            return Ok(());
        }
        let caller_proj = self.db.get("select coalesce(project,'') as p from tasks where id=?", args!(actor.task_id))
            .map(|r| super::project_lead::canonical_project_slug(self, &s(&r["p"])))
            .unwrap_or_default();
        let target_proj = super::project_lead::canonical_project_slug(self, &s(&target["project"]));
        if super::project_lead::is_named_project(&caller_proj) && caller_proj.eq_ignore_ascii_case(&target_proj) {
            let is_sub_target = parent_id > 0 || s(&target["agent_role"]) == "subagent" || s(&target["mode"]) == "subagent";
            let is_secondary = super::project_lead::resolve_project_lead(self, &caller_proj)
                .is_some_and(|(lead_aid, lead_tid)| to_tid != lead_tid && (t_aid <= 0 || t_aid != lead_aid));
            if is_sub_target || is_secondary { return Ok(()); }
        }
        Err(format!("Permission denied: task #{to_tid} is not a child or same-project subagent of this session."))
    }

    pub(crate) fn handoff_resume_subagent(self: &Arc<Self>, actor: ops::Actor, to_tid: i64, a: &Value) -> Result<Value, String> {
        self.can_manage_subagent(actor, to_tid)?;
        let row = self.db.get("select status, coalesce(agent_id,0) as agent_id, coalesce(mode,'worker') as mode from tasks where id=?", args!(to_tid)).ok_or_else(|| format!("No such task #{to_tid}."))?;
        if s(&row["status"]) == "dropped" { return Err(format!("Task #{to_tid} was dropped and cannot be resumed.")); }
        let t_aid = row["agent_id"].as_i64().unwrap_or(0);
        let agent_exists = t_aid > 0 && self.db.get("select 1 from agents where id=?", args!(t_aid)).is_some();
        let has_cfg = ["provider", "model", "effort"].iter().any(|k| !s(&a[*k]).trim().is_empty());
        let text = s(&a["text"]).trim().to_string();
        if has_cfg {
            let mut cfg_a = a.clone();
            if !text.is_empty() || !agent_exists {
                // Apply config without double-spawning a turn; launch/message path below starts or wakes it.
                let cur = self.db.get("select provider, model, effort from tasks where id=?", args!(to_tid));
                let (prov, mdl, eff) = super::model_routing::resolve_direct_runtime(self, a, cur.as_ref());
                let mut cfg = json!({"resume": false});
                if !s(&a["provider"]).trim().is_empty() && !prov.is_empty() { cfg["provider"] = json!(prov); }
                if !s(&a["model"]).trim().is_empty() && !mdl.is_empty() { cfg["model"] = json!(mdl); }
                if (!s(&a["effort"]).trim().is_empty() || super::model_routing::extract_inline_effort(&s(&a["model"])).is_some()) && !eff.is_empty() { cfg["effort"] = json!(eff); }
                let _ = self.update_task_config(to_tid, &cfg)?;
            } else {
                let _ = super::model_routing::reconfigure_subagent(self, to_tid, &cfg_a)?;
            }
            if cfg_a.is_object() { cfg_a["reconfigured"] = json!(true); }
        }
        if !agent_exists && s(&row["mode"]) != "checklist" {
            if !text.is_empty() {
                let from_lbl = if actor.is_control_plane() { "orchestrator".into() } else { format!("worker #{}", actor.task_id) };
                self.log(0, to_tid, 0, &from_lbl, &text);
            }
            self.resume_task(to_tid)?;
        } else if !text.is_empty() {
            let from_lbl = if actor.is_control_plane() { "orchestrator".into() } else { format!("worker #{}", actor.task_id) };
            self.message_task(to_tid, 0, &text, &from_lbl)?;
        } else if !has_cfg {
            self.resume_task(to_tid)?;
        }
        if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) {
            self.db.run("update tasks set estimated_mins=? where id=?", args!(em.clamp(1, 10_080), to_tid));
        }
        let st = self.db.get("select status from tasks where id=?", args!(to_tid)).map(|r| s(&r["status"])).unwrap_or_default();
        Ok(json!({"ok": true, "resumed": to_tid, "status": st, "reconfigured": has_cfg}))
    }

    pub(crate) fn handoff_drop_subagent(self: &Arc<Self>, actor: ops::Actor, to_tid: i64) -> Result<Value, String> {
        self.can_manage_subagent(actor, to_tid)?;
        self.drop_task(to_tid);
        Ok(json!({"ok": true, "dropped": to_tid}))
    }

    /// Enriches `handoff(action="list")` session rows with each session's active tasks and active global
    /// compute/quota resource footprints (`gpu:*`, `quota:*`, etc.), and appends any active cross-project
    /// global resource holders not already present so agents can discover cross-project `depends_on` targets.
    pub(crate) fn enrich_handoff_list(&self, rows: &mut Vec<Value>) {
        let mut res_by_task: HashMap<i64, Vec<String>> = HashMap::new();
        for o in self.db.all(
            "select t.id, o.data_json from objects o join tasks t on t.id=cast(json_extract(o.data_json,'$.task_id') as integer) where o.kind='hive_config' and o.scope like 'task_footprint:%' and t.status in ('open','working','waiting_on','queued','needs')",
            &[],
        ) {
            let tid = o["id"].as_i64().unwrap_or(0);
            if tid <= 0 { continue; }
            let data: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or(Value::Null);
            let mut tags: Vec<String> = Vec::new();
            for k in ["writes", "reads"] {
                for tok in data[k].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if Self::is_global_resource_footprint(tok) && !tags.iter().any(|x| x == tok) {
                        tags.push(tok.to_string());
                    }
                }
            }
            if !tags.is_empty() { res_by_task.insert(tid, tags); }
        }
        let mut tasks_by_agent: HashMap<i64, Vec<Value>> = HashMap::new();
        for t in self.db.all(
            "select id, coalesce(agent_id,0) as agent_id, title, project, status from tasks where status in ('working','open','queued','waiting_on','needs') and coalesce(quote,'')!='Imported session' and coalesce(assignee,'agent')!='owner' order by case status when 'working' then 0 when 'open' then 1 when 'waiting_on' then 2 when 'queued' then 3 else 4 end, id desc limit 200",
            &[],
        ) {
            let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 || aid <= 0 { continue; }
            let bucket = tasks_by_agent.entry(aid).or_default();
            if bucket.len() >= 8 { continue; }
            let mut item = json!({"id": tid, "title": short(&s(&t["title"]), 90), "status": s(&t["status"]), "project": s(&t["project"])});
            if let Some(rs) = res_by_task.get(&tid) { item["resources"] = json!(rs); }
            bucket.push(item);
        }
        let mut seen_tids: HashSet<i64> = HashSet::new();
        for r in rows.iter_mut() {
            let (tid, aid) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0));
            if tid > 0 { seen_tids.insert(tid); }
            let mut row_res: Vec<String> = res_by_task.get(&tid).cloned().unwrap_or_default();
            if let Some(at) = tasks_by_agent.get(&aid) {
                for it in at {
                    for rs in it["resources"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        if !row_res.iter().any(|x| x == rs) { row_res.push(rs.to_string()); }
                    }
                }
                r["active_tasks"] = json!(at);
            }
            if !row_res.is_empty() { r["resources"] = json!(row_res); }
        }
        // Surface any active global-resource holder outside the top-50 session window so agents never miss a shared GPU/quota lock.
        for (tid, tags) in res_by_task {
            if seen_tids.contains(&tid) { continue; }
            if let Some(t) = self.db.get("select id, coalesce(agent_id,0) as agent_id, title, project, coalesce(mode,'worker') as mode, status, substr(coalesce(progress,''),1,140) as progress, provider, updated from tasks where id=?", args!(tid)) {
                let mut entry = t;
                entry["resources"] = json!(tags);
                rows.push(entry);
            }
        }
    }

    pub(super) fn unfinished_session_checklist_tasks(&self, agent: i64, exclude_task: i64, order_working_first: bool) -> Vec<Value> {
        let ord = if order_working_first { "case status when 'working' then 0 when 'open' then 1 when 'idle' then 2 else 3 end, id asc" } else { "id" };
        let sql = format!("select id, title, status from tasks where agent_id=? and id!=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued','idle') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by {ord}");
        self.db.all(&sql, args!(agent, exclude_task)).into_iter().filter(|r| {
            let tid = r["id"].as_i64().unwrap_or(0);
            !(tid > 0 && self.has_active_or_pending_subagent_for_target(tid))
        }).collect()
    }
    pub(super) fn collect_cited_ids_with_influences(outcome_txt: &str, end: &Value) -> (Vec<i64>, Vec<i64>) {
        let (mut rules, mut mems) = (hive_protocol::rules::extract_rule_citations(outcome_txt), hive_protocol::rules::extract_memory_citations(outcome_txt));
        for inf in end["influences"].as_array().into_iter().flatten() {
            let id = inf["id"].as_i64().unwrap_or(0);
            if id <= 0 { continue; }
            if s(&inf["kind"]).trim().eq_ignore_ascii_case("memory") { if !mems.contains(&id) { mems.push(id); } } else if !rules.contains(&id) { rules.push(id); }
        }
        (rules, mems)
    }
    pub(super) fn check_end_turn_copy_gates(&self, task: i64, outcome_txt: &str, reply_txt: &str) -> Result<(), (&'static str, String)> {
        if let Err(err) = self.check_raw_utc_rule(outcome_txt) { return Err(("raw utc timestamp", err)); }
        if let Err(err) = self.check_raw_utc_rule(reply_txt) { return Err(("raw utc timestamp", err)); }
        if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(outcome_txt) { return Err(("raw internal id", err)); }
        if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(reply_txt) { return Err(("raw internal id", err)); }
        if ops::open_clarify_for(self, task).is_null() {
            if let Some(err) = hive_protocol::rules::verifiers::check_buried_decision_prose(outcome_txt) { return Err(("buried decision prose", err)); }
        }
        Ok(())
    }

    pub(crate) fn save_add_tasks_rules(&self, a: &Value, folder: &str, fallback_quote: &str, origin_task_id: i64) -> (Vec<String>, Vec<String>) {
        let (mut saved, mut errs) = (Vec::new(), Vec::new());
        if let Some(rules) = a["rules"].as_array() {
            for r in rules {
                let txt = { let v = s(&r["rule"]); if v.trim().is_empty() { s(&r["text"]) } else { v } };
                let sc = s(&r["scope"]);
                let qt = { let v = s(&r["quote"]); if v.trim().is_empty() { fallback_quote.to_string() } else { v } };
                if txt.trim().is_empty() || qt.trim().is_empty() { continue; }
                let ns = { let v = s(&r["namespace"]); if !v.trim().is_empty() { v } else { s(&r["when"]["namespace"]) } };
                let sk = { let v = s(&r["source_kind"]); if !v.trim().is_empty() { v } else { s(&r["when"]["source_kind"]) } };
                let su = { let v = s(&r["source_url"]); if !v.trim().is_empty() { v } else { s(&r["when"]["source_url"]) } };
                let meta = crate::db::rules_ops::RuleRationale {
                    rationale: &s(&r["rationale"]),
                    failure_mode: &s(&r["failure_mode"]),
                    tradeoff: &s(&r["tradeoff"]),
                    synthesis_note: &s(&r["synthesis_note"]),
                    origin_task_id,
                    namespace: &ns,
                    source_kind: &sk,
                    source_url: &su,
                    source_quote: &s(&r["source_quote"]),
                    enforce_provenance: true,
                    allow_downgrade: r["allow_downgrade"] == true,
                };
                match ops::add_rule_in_folder_with_rationale(self, &txt, &qt, &sc, folder, r["owner_confirmed_global"] == true, r["replaces"].as_i64().unwrap_or(0), meta) {
                    Ok((rid, _, note)) => {
                        ops::set_rule_meta(self, rid, &s(&r["check_cmd"]), &r["when"]);
                        saved.push(match note { Some(n) => format!("R{rid} ({n})"), None => format!("R{rid}") });
                    }
                    Err(e) => errs.push(e),
                }
            }
        }
        (saved, errs)
    }

    pub(crate) fn attach_commit_reminder(&self, agent: i64, tid: i64, entry: &mut Value) {
        if self.is_subagent_task(agent, tid) { return; }
        let f = self.task_folder(tid);
        let ws = if !f.trim().is_empty() && std::path::Path::new(f.trim()).is_dir() {
            Some(std::path::PathBuf::from(f.trim()))
        } else {
            self.db.get("select id, project, nodes from tasks where id=?", args!(tid)).map(|r| self.cwd(&r)).filter(|d| d.is_dir())
        };
        if let Some(dir) = ws {
            let dirty = hive_protocol::rules::verifiers::git_dirty_file_count(&dir);
            if let Some(rem) = hive_protocol::rules::verifiers::format_commit_reminder(dirty, 6) {
                entry["commit_reminder"] = json!(rem);
            }
        }
    }

    pub(crate) fn check_dirty_commit_guard(&self, agent: i64, task: i64, cwd: &std::path::Path, edited_in_turn: bool, is_subagent: bool, is_external: bool) -> Option<(&'static str, String)> {
        if is_subagent || is_external { return None; }
        let dirty = hive_protocol::rules::verifiers::git_dirty_file_count(cwd);
        let thresh = if edited_in_turn { 6 } else { 15 };
        let msg = hive_protocol::rules::verifiers::format_commit_reminder(dirty, thresh)?;
        let since = crate::db::now().saturating_sub(600_000);
        if self.db.get("select 1 from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='hint' and text='dirty workspace commit' and at>=?3 limit 1", args!(agent, task, since)).is_some() {
            return None;
        }
        self.log(agent, task, 0, "hint", "dirty workspace commit");
        Some(("dirty workspace commit", msg))
    }

    pub(crate) fn pause_checklist_task(self: &Arc<Self>, agent: i64, tid: i64, row: &Value, item: &Value, ts: i64) -> Result<Value, String> {
        let mut deps = Self::parse_depends_on(&item["depends_on"]);
        for d in Self::parse_depends_on(&item["depends_on_json"]) { if d > 0 && !deps.contains(&d) { deps.push(d); } }
        let explicit_clear_deps = item.get("depends_on").is_some_and(|v| {
            v.as_array().is_some_and(Vec::is_empty) || v == &json!(0) || v.as_str().is_some_and(|x| matches!(x.trim(), "" | "[]"))
        });
        let asks_owner_input = !s(&item["need"]).trim().is_empty()
            || item["options"].as_array().is_some_and(|a| !a.is_empty())
            || item["fields"].as_array().is_some_and(|a| !a.is_empty());
        let eff_deps = if !deps.is_empty() {
            self.update_task_depends_on(tid, &json!(deps))?
        } else if explicit_clear_deps || asks_owner_input {
            self.update_task_depends_on(tid, &json!([]))?
        } else {
            self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)).map(|r| self.task_deps(&r)).unwrap_or_default()
        };
        let out_folder = self.task_folder(tid);
        let unresolved = self.unresolved_deps(&eff_deps);
        if !unresolved.is_empty() {
            let wait_human = self.dep_wait_label(&unresolved, &s(&row["project"])).unwrap_or_else(|| "Waiting on prerequisite task".into());
            let w = s(&item["why"]);
            let prog = if !w.trim().is_empty() && !w.trim().to_ascii_lowercase().starts_with("[blocked]") { format!("{wait_human} — {}", short(w.trim(), 180)) } else { wait_human };
            let (raw_out, out_html, out_diff) = (self.auto_upload_outcome_images(&s(&item["outcome"]), &out_folder), s(&item["outcome_html"]), s(&item["outcome_diff"]));
            if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
            let was_done = s(&row["status"]) == "done"
                || row["completed_at"].as_i64().unwrap_or(0) > 0
                || self.db.get("select coalesce(completed_at,0) as ca from tasks where id=?", args!(tid)).is_some_and(|r| r["ca"].as_i64().unwrap_or(0) > 0);
            let (next_out, clear_stale_rich, reset_rev) = if !raw_out.trim().is_empty() {
                (raw_out.trim().to_string(), 0i64, i64::from(was_done || s(&row["outcome"]).trim() != raw_out.trim()))
            } else if was_done {
                (String::new(), 1i64, 1i64)
            } else {
                (s(&row["outcome"]), 0i64, 0i64)
            };
            self.db.run(
                "update tasks set status='waiting_on', completed_at=0, needs_is_error=0, needs_kind='', why=null, need=null, outcome=?, outcome_html=case when ?!='' then ? when ?=1 then '' else outcome_html end, outcome_diff=case when ?!='' then ? when ?=1 then '' else outcome_diff end, reviewed_at=case when ?=1 then 0 else reviewed_at end, progress=?, updated=? where id=?",
                args!(next_out, out_html.trim(), out_html.trim(), clear_stale_rich, out_diff.trim(), out_diff.trim(), clear_stale_rich, reset_rev, prog, ts, tid),
            );
            ops::resolve_open_clarifications(self, tid, agent, "waiting_on");
            return Ok(json!({"id": tid, "status": "waiting_on"}));
        }
        if let Some(apr) = self.turn_decided_approval(agent, tid) { return Err(Self::approval_decision_directive(&apr)); }
        if ops::has_pending_approval(self, agent, tid) {
            let (out, out_html, out_diff) = (self.auto_upload_outcome_images(&s(&item["outcome"]), &out_folder), s(&item["outcome_html"]), s(&item["outcome_diff"]));
            if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
            let out = self.prepare_pause_outcome(tid, &out, "", "", !out_html.trim().is_empty() || !out_diff.trim().is_empty())?;
            let repause = s(&row["status"]) == "needs" && self.is_semantic_repause(tid, row, "", "", &out, &out_html, &out_diff, &[], &[]);
            let changed = i64::from(!repause && (s(&row["status"]) != "needs" || (!out.is_empty() && s(&row["outcome"]).trim() != out.as_str()) || (!out_html.trim().is_empty() && s(&row["outcome_html"]).trim() != out_html.trim()) || (!out_diff.trim().is_empty() && s(&row["outcome_diff"]).trim() != out_diff.trim())));
            self.db.run("update tasks set status='needs', completed_at=0, needs_kind='owner', why='', need='', outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress='Waiting for approval in floating window', reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(out.as_str(), out.as_str(), out_html.trim(), out_html.trim(), out_diff.trim(), out_diff.trim(), changed, changed, ts, tid));
            ops::resolve_open_clarifications(self, tid, agent, "pending_approval");
            return Ok(json!({"id": tid, "status": "needs", "waiting_on_approval": true}));
        }
        let (why, need) = (s(&item["why"]), s(&item["need"]));
        if why.trim().is_empty() || need.trim().is_empty() { return Err(format!("Give both `why` and `need` when pausing task #{tid}.")); }
        self.check_browser_autonomy_before_punt(agent, tid, &format!("{why} {need}"))?;
        let fields = ops::normalize_clarify_fields(&item["fields"])?;
        Self::validate_field_option_details(&fields)?;
        let st_enum = s(&item["status"]);
        let opts = if !fields.is_empty() && item["options"].as_array().is_none_or(Vec::is_empty) {
            vec![json!({"label":"Approve & continue","detail":"","recommended":true,"preference_key":"","preference_value":""})]
        } else if st_enum == "blocked" && item["options"].as_array().is_none_or(Vec::is_empty) {
            Vec::new()
        } else { Self::normalize_pause_options(&item["options"])? };
        let (out, out_html, out_diff) = (self.auto_upload_outcome_images(&s(&item["outcome"]), &out_folder), s(&item["outcome_html"]), s(&item["outcome_diff"]));
        if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
        let out = self.prepare_pause_outcome(tid, &out, &why, &need, !out_html.trim().is_empty() || !out_diff.trim().is_empty())?;
        let is_sub = self.is_subagent_task(agent, tid);
        let pause_kind = if is_sub { "parent" } else if st_enum == "waiting_for_owner" { "owner" } else if st_enum == "blocked" && opts.is_empty() && fields.is_empty() { ops::infer_needs_kind("blocked", false, &why, &need, false) } else { "owner" };
        if !is_sub && pause_kind == "owner" { Self::validate_waiting_for_owner_not_parked(&why, &need, &opts, &fields)?; }
        let prog = format!("[blocked] {}", short(need.trim(), 240));
        let repause = self.is_semantic_repause(tid, row, why.trim(), need.trim(), &out, &out_html, &out_diff, &opts, &fields);
        let changed = i64::from(!repause && (s(&row["status"]) != "needs" || s(&row["why"]).trim() != why.trim() || s(&row["need"]).trim() != need.trim() || (!out.is_empty() && s(&row["outcome"]).trim() != out.as_str()) || (!out_html.trim().is_empty() && s(&row["outcome_html"]).trim() != out_html.trim()) || (!out_diff.trim().is_empty() && s(&row["outcome_diff"]).trim() != out_diff.trim())));
        self.db.run("update tasks set status='needs', completed_at=0, needs_kind=?, why=?, need=?, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress=?, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(pause_kind, why.trim(), need.trim(), out.as_str(), out.as_str(), out_html.trim(), out_html.trim(), out_diff.trim(), out_diff.trim(), prog, changed, changed, ts, tid));
        if is_sub {
            ops::resolve_open_clarifications(self, tid, agent, "routed_to_parent");
            self.notify_parent_subagent_paused(tid, "parent", why.trim(), need.trim());
        } else if pause_kind == "owner" {
            ops::save_clarification_with_fields(self, tid, why.trim(), need.trim(), &json!(opts), &json!(fields));
        } else {
            ops::resolve_open_clarifications(self, tid, agent, "non_owner_pause");
        }
        Ok(json!({"id": tid, "status": "needs", "needs_kind": pause_kind}))
    }

    pub(super) fn active_footprints_detailed(&self, agent: i64, project: &str, folder_norm: &str) -> Vec<ActiveFootprint> {
        let stale_cutoff = crate::db::now().saturating_sub(2 * 3_600_000);
        let own_root = if agent > 0 {
            self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(agent)).and_then(|r| r["tid"].as_i64()).unwrap_or(0)
        } else { 0 };
        let rows = self.db.all(
            "select t.id, coalesce(t.agent_id,0) as agent_id, t.project, t.status, coalesce(t.updated, t.at, 0) as updated, coalesce(a.status,'') as agent_status, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id, o.data_json from objects o join tasks t on t.id=cast(json_extract(o.data_json,'$.task_id') as integer) left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where o.kind='hive_config' and o.scope like 'task_footprint:%' and t.status in ('open','working','waiting_on','queued','needs') order by t.id asc",
            &[],
        );
        let mut out = Vec::new();
        for r in rows {
            let (tid, row_aid, row_proj, st, upd, ag_st, parent_tid) = (
                r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), s(&r["project"]), s(&r["status"]),
                r["updated"].as_i64().unwrap_or(0), s(&r["agent_status"]), r["parent_task_id"].as_i64().unwrap_or(0),
            );
            if tid <= 0 || (agent > 0 && row_aid == agent) || (own_root > 0 && tid == own_root) { continue; }
            let data: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(Value::Null);
            let list_of = |k: &str| data[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).filter(|x| !x.is_empty()).collect::<Vec<_>>();
            let (writes, reads) = (list_of("writes"), list_of("reads"));
            let has_global = writes.iter().chain(reads.iter()).any(|tok| Self::is_global_resource_footprint(tok));
            if matches!(st.as_str(), "waiting_on" | "needs") && upd < stale_cutoff { continue; }
            if st == "needs" && ag_st != "working" { continue; }
            if st == "waiting_on" && !has_global && parent_tid <= 0 && ag_st != "working" { continue; }
            let row_folder = s(&data["folder"]);
            let eff_row_proj = if !row_proj.trim().is_empty() { row_proj } else { s(&data["project"]) };
            let same_scope = self.footprints_same_scope(project, folder_norm, &eff_row_proj, &row_folder);
            let (eff_writes, eff_reads) = if same_scope {
                (writes, reads)
            } else if has_global {
                (writes.into_iter().filter(|tok| Self::is_global_resource_footprint(tok)).collect(), reads.into_iter().filter(|tok| Self::is_global_resource_footprint(tok)).collect())
            } else { continue };
            if !eff_writes.is_empty() || !eff_reads.is_empty() { out.push(ActiveFootprint { tid, status: st, same_scope, writes: eff_writes, reads: eff_reads }); }
        }
        out
    }

    fn footprints_conflict_token(writes: &[String], reads: &[String], other_writes: &[String], other_reads: &[String], global_only: bool) -> Option<String> {
        let ok = |tok: &str| !global_only || Self::is_global_resource_footprint(tok);
        writes.iter().filter(|w| ok(w)).find(|w| other_writes.iter().chain(other_reads.iter()).filter(|o| ok(o)).any(|o| Self::footprints_overlap(w, o)))
            .or_else(|| reads.iter().filter(|r| ok(r)).find(|r| other_writes.iter().filter(|ow| ok(ow)).any(|ow| Self::footprints_overlap(r, ow)))).cloned()
    }

    fn is_same_footprint_fifo_waiter(&self, tid: i64, writes: &[String], reads: &[String], active_fps: &[ActiveFootprint], global_only: bool) -> bool {
        let Some(row) = self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)) else { return false };
        let initial = self.unresolved_deps(&self.task_deps(&row));
        if initial.is_empty() { return false; }
        let (mut seen, mut stack, mut found_active_root) = (HashSet::from([tid]), initial, false);
        while let Some(cur) = stack.pop() {
            if !seen.insert(cur) { continue; }
            if seen.len() > 16 { return false; }
            let Some(r) = self.db.get("select status, coalesce(assignee,'agent') as assignee, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(cur)) else { return false };
            let st = s(&r["status"]);
            if st == "done" { continue; }
            if s(&r["assignee"]) == "owner" || !matches!(st.as_str(), "open" | "working" | "queued" | "waiting_on") { return false; }
            let overlaps = if let Some(fp) = active_fps.iter().find(|f| f.tid == cur) {
                Self::footprints_conflict_token(writes, reads, &fp.writes, &fp.reads, global_only || !fp.same_scope).is_some()
            } else {
                self.task_footprint_for(cur).is_some_and(|(w, rd)| Self::footprints_conflict_token(writes, reads, &w, &rd, global_only).is_some())
            };
            if !overlaps { return false; }
            if matches!(st.as_str(), "open" | "working" | "queued") { found_active_root = true; }
            else {
                let sub = self.unresolved_deps(&self.task_deps(&r));
                if sub.is_empty() { return false; }
                stack.extend(sub);
            }
        }
        found_active_root
    }

    pub(super) fn resolve_footprint_auto_deps(&self, new_tid_hint: i64, exclude_ids: &[i64], existing_deps: &[i64], writes: &[String], reads: &[String], active_fps: &[ActiveFootprint]) -> FootprintMatchPlan {
        let mut plan = FootprintMatchPlan::default();
        if writes.is_empty() && reads.is_empty() { return plan; }
        for fp in active_fps {
            if fp.tid <= 0 || exclude_ids.contains(&fp.tid) || existing_deps.contains(&fp.tid) || (new_tid_hint > 0 && fp.tid == new_tid_hint) { continue; }
            let global_only = !fp.same_scope;
            let Some(hit) = Self::footprints_conflict_token(writes, reads, &fp.writes, &fp.reads, global_only) else { continue };
            let global_overlap = global_only || Self::is_global_resource_footprint(&hit)
                || writes.iter().any(|w| Self::is_global_resource_footprint(w) && fp.writes.iter().chain(fp.reads.iter()).any(|o| Self::footprints_overlap(w, o)))
                || reads.iter().any(|r| Self::is_global_resource_footprint(r) && fp.writes.iter().any(|ow| Self::footprints_overlap(r, ow)));
            let should_wait_on = global_overlap || matches!(fp.status.as_str(), "working" | "open" | "queued")
                || (fp.status == "waiting_on" && self.is_same_footprint_fifo_waiter(fp.tid, writes, reads, active_fps, global_only));
            if should_wait_on {
                if new_tid_hint > 0 && self.has_dep_cycle(new_tid_hint, &[fp.tid]) { continue; }
                if !plan.auto_deps.contains(&fp.tid) { plan.auto_deps.push(fp.tid); }
                if !plan.overlap_paths.contains(&hit) { plan.overlap_paths.push(hit); }
            } else if fp.status == "waiting_on" && !plan.defer_after_new.contains(&fp.tid) {
                plan.defer_after_new.push(fp.tid);
            }
        }
        plan
    }

    pub(super) fn serialize_deferred_waiting_after(&self, new_tid: i64, deferred_tids: &[i64]) {
        if new_tid <= 0 || deferred_tids.is_empty() { return; }
        for &dtid in deferred_tids {
            if dtid <= 0 || dtid == new_tid { continue; }
            let Some(row) = self.db.get("select status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(dtid)) else { continue };
            if s(&row["status"]) != "waiting_on" { continue; }
            let mut cur_deps = self.task_deps(&row);
            if cur_deps.contains(&new_tid) || self.has_dep_cycle(dtid, &[new_tid]) { continue; }
            cur_deps.push(new_tid);
            let _ = self.update_task_depends_on(dtid, &json!(cur_deps));
        }
    }

    pub(crate) fn task_footprint_for(&self, tid: i64) -> Option<(Vec<String>, Vec<String>)> {
        let data: Value = serde_json::from_str(&s(&self.db.get("select data_json from objects where kind='hive_config' and scope=? limit 1", args!(format!("task_footprint:{tid}")))?["data_json"])).ok()?;
        let list_of = |k: &str| data[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).filter(|x| !x.is_empty()).collect::<Vec<_>>();
        let (w, r) = (list_of("writes"), list_of("reads"));
        (!w.is_empty() || !r.is_empty()).then_some((w, r))
    }
    pub(crate) fn collect_disjoint_dep_warnings(&self, title: &str, explicit_deps: &[i64], (writes, reads): (&[String], &[String]), batch_fps: &HashMap<i64, (Vec<String>, Vec<String>)>, active_fps: &[(i64, Vec<String>, Vec<String>)], warnings: &mut Vec<String>) {
        if explicit_deps.is_empty() || (writes.is_empty() && reads.is_empty()) { return; }
        for &dep_id in explicit_deps {
            let Some((tw, tr)) = batch_fps.get(&dep_id).cloned().or_else(|| active_fps.iter().find(|(id, _, _)| *id == dep_id).map(|(_, w, r)| (w.clone(), r.clone()))).or_else(|| self.task_footprint_for(dep_id)) else { continue };
            if !(writes.iter().any(|w| tw.iter().chain(tr.iter()).any(|o| Self::footprints_overlap(w, o))) || reads.iter().any(|r| tw.iter().any(|ow| Self::footprints_overlap(r, ow)))) {
                warnings.push(format!("Task “{}” has explicit dependency on #{dep_id}, but their declared footprints (`writes`/`reads`) do not overlap — consider running disjoint work in parallel instead of serializing.", short(title, 64)));
            }
        }
    }
    pub(crate) fn backlog_warning_for_session(&self, agent: i64, parent_proj: &str) -> Option<String> {
        let (canon, title, path) = super::project_lead::project_aliases(self, parent_proj);
        let cnt = if super::project_lead::is_named_project(&canon) {
            self.db.get("select count(*) as n from tasks where status in ('waiting_on','queued') and coalesce(assignee,'agent')!='owner' and (agent_id=?1 or lower(trim(coalesce(project,'')))=lower(?2) or (?3!='' and lower(trim(coalesce(project,'')))=lower(?3)) or (?4!='' and lower(rtrim(trim(coalesce(project,'')),'/'))=lower(?4)))", args!(agent, canon.as_str(), title.as_str(), path.as_str()))
        } else {
            self.db.get("select count(*) as n from tasks where agent_id=? and status in ('waiting_on','queued') and coalesce(assignee,'agent')!='owner'", args!(agent))
        }.and_then(|r| r["n"].as_i64()).unwrap_or(0);
        (cnt >= 6).then(|| format!("Backlog alert: {cnt} non-owner tasks are currently `waiting_on`/`queued` in this project/session. Parallelize disjoint tasks instead of chaining unnecessary `depends_on`, and close or supersede already-shipped items via `end_tasks` or `add_tasks(replaces=...)`."))
    }
    pub(crate) fn is_same_named_project_checklist_authorized(&self, caller_agent: i64, caller_task: i64, target_project: &str) -> bool {
        let target_canon = super::project_lead::canonical_project_slug(self, target_project);
        if caller_agent <= 0 || !super::project_lead::is_named_project(&target_canon) { return false; }
        let caller_row = (caller_task > 0).then(|| self.db.get("select coalesce(project,'') as project, coalesce(mode,'worker') as mode, coalesce(needs_is_error,0) as needs_is_error from tasks where id=?", args!(caller_task))).flatten();
        let caller_proj = caller_row.as_ref().map(|r| s(&r["project"])).filter(|p| !p.trim().is_empty()).or_else(|| self.db.get("select coalesce(project,'') as project from tasks where agent_id=? and status!='dropped' and trim(coalesce(project,''))!='' order by id desc limit 1", args!(caller_agent)).map(|r| s(&r["project"]))).unwrap_or_default();
        let caller_canon = super::project_lead::canonical_project_slug(self, &caller_proj);
        if !super::project_lead::is_named_project(&caller_canon) || !caller_canon.eq_ignore_ascii_case(&target_canon) { return false; }
        let Some(ag) = self.db.get("select coalesce(kind,'') as kind, coalesce(role,'') as role from agents where id=?", args!(caller_agent)) else { return false };
        if (s(&ag["role"]) == "external" || s(&ag["kind"]) == "claude") && (caller_row.as_ref().is_some_and(|r| super::project_lead::is_healthy_external_project_task(r) || (s(&r["mode"]) == "checklist" && r["needs_is_error"].as_i64().unwrap_or(0) == 0)) || self.db.get("select 1 from tasks where agent_id=? and mode='external' and status!='dropped' and coalesce(needs_is_error,0)=0 limit 1", args!(caller_agent)).is_some()) { return true; }
        s(&ag["role"]) != "subagent" && !self.is_subagent_task(caller_agent, caller_task) && super::project_lead::resolve_project_lead(self, &caller_canon).is_some_and(|(lead_aid, _)| lead_aid == caller_agent)
    }
    pub(crate) fn replace_authorized_checklist_quote(&self, agent: i64, task: i64, replaces_id: i64) -> Option<String> {
        let row = self.db.get("select quote, coalesce(agent_id,0) as aid, coalesce(project,'') as project, coalesce(mode,'worker') as mode from tasks where id=?", args!(replaces_id))?;
        (row["aid"].as_i64().unwrap_or(0) == agent || (s(&row["mode"]) == "checklist" && self.is_same_named_project_checklist_authorized(agent, task, &s(&row["project"])))).then(|| s(&row["quote"])).filter(|q| !q.trim().is_empty())
    }
    pub(crate) fn supersede_replaced_checklist(&self, (agent, task, old_id, new_tid, ts): (i64, i64, i64, i64, i64), title: &str, active_fps: &mut Vec<(i64, Vec<String>, Vec<String>)>) {
        let Some(r) = self.db.get("select coalesce(agent_id,0) as aid, coalesce(project,'') as project, coalesce(mode,'worker') as mode, status from tasks where id=?", args!(old_id)) else { return };
        if s(&r["mode"]) != "checklist" || s(&r["status"]) == "done" || (r["aid"].as_i64().unwrap_or(0) != agent && !self.is_same_named_project_checklist_authorized(agent, task, &s(&r["project"]))) { return; }
        let note = format!("Superseded by [{title}](hive://task/{new_tid})");
        self.db.run("update tasks set status='dropped', outcome=?, progress=?, updated=? where id=? and mode='checklist' and status!='done'", args!(note.clone(), note, ts, old_id));
        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{old_id}")));
        active_fps.retain(|(id, _, _)| *id != old_id);
        self.rewire_replaced_dependents(old_id, new_tid, ts);
    }

    pub(crate) fn run_subagent_verify_cmd(&self, agent: i64, task: i64, ctx: &Value, cwd: &std::path::Path, remote_external_folder: bool, ctx_folder: &str) -> Result<(), (&'static str, String)> {
        let verify_cmd = {
            let v = s(&ctx["verify_cmd"]).trim().to_string();
            if !v.is_empty() { v } else {
                self.db.get("select data_json from objects where kind='hive_config' and scope=? limit 1", args!(format!("task_footprint:{task}")))
                    .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).map(|d| s(&d["verify_cmd"]).trim().to_string()).unwrap_or_default()
            }
        };
        let remote_dev_missing_dir = !s(&ctx["edit_on_device"]).trim().is_empty() && !ctx_folder.trim().is_empty() && !std::path::Path::new(ctx_folder.trim()).is_dir() && self.repo.is_none();
        if verify_cmd.is_empty() || remote_external_folder || remote_dev_missing_dir { return Ok(()); }
        match hive_protocol::rules::run_check_cmd(&verify_cmd, cwd, 60) {
            Ok(()) => { self.log(agent, task, 0, "check", &format!("pass: verify_cmd `{}`", short(&verify_cmd, 80))); Ok(()) }
            Err(err) => {
                self.log(agent, task, 0, "check", &format!("fail: verify_cmd `{}`: {}", short(&verify_cmd, 80), short(&err, 240)));
                Err(("verify_cmd failed", format!("Subagent `verify_cmd` (`{}`) failed:\n{err}\nFix the failure, verify, and end again.", short(&verify_cmd, 80))))
            }
        }
    }

    pub(super) fn spawn_subagent_exec(self: &Arc<Self>, agent: i64, task: i64, a: &Value, target_tasks: &[i64]) -> Result<Value, String> {
        let (title, prompt) = (s(&a["title"]), s(&a["prompt"]));
        if title.trim().is_empty() || prompt.trim().is_empty() { return Err("Give both title and prompt for spawn_subagent.".into()); }
        let acceptance = Self::parse_acceptance_criteria(&a["acceptance"])?;
        super::model_routing::validate_subagent_runtime(self, task, a)?;
        let grand_parent = self.db.get("select cast(coalesce(json_extract(pr.context,'$.parent_task_id'),0) as integer) as gp from tasks t join requests r on r.id=t.request_id left join tasks pt on pt.id=cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) left join requests pr on pr.id=pt.request_id where t.id=?", args!(task)).and_then(|r| r["gp"].as_i64()).unwrap_or(0);
        if grand_parent > 0 { return Err("Subagent nesting limit reached (max depth 2).".into()); }
        let (active_kids, queued_kids) = self.session_subagent_counts(task);
        if active_kids + queued_kids >= super::scheduler::MAX_SESSION_SUBAGENTS {
            return Err(format!("Subagent queue limit reached ({active_kids} active, {queued_kids} queued; max {} total per session). Group related work into existing subagents or wait for one to finish.", super::scheduler::MAX_SESSION_SUBAGENTS));
        }
        let (eff_targets, allow_shared_target) = self.resolve_spawn_subagent_targets(agent, task, target_tasks, &Self::parse_depends_on(&a["depends_on"]))?;
        let target_tasks = eff_targets.as_slice();
        if let Some(&ttid) = target_tasks.first() {
            let caller_req = self.db.get("select coalesce(request_id,0) as rid from tasks where id=?", args!(task)).and_then(|r| r["rid"].as_i64()).unwrap_or(0);
            let Some(tr) = self.db.get("select id, coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid, coalesce(mode,'worker') as mode, status from tasks where id=?", args!(ttid)) else { return Err(format!("target_tasks contains unknown task #{ttid}.")); };
            let same_session = (agent > 0 && tr["aid"].as_i64().unwrap_or(0) == agent) || (caller_req > 0 && tr["rid"].as_i64().unwrap_or(0) == caller_req);
            if !same_session || !matches!(s(&tr["mode"]).as_str(), "checklist" | "direct" | "worker") || s(&tr["status"]) == "dropped" { return Err(format!("target_tasks #{ttid} must be an active checklist task belonging to this session.")); }
        }
        let folder_norm = crate::db::canonical_folder(&self.task_folder(task));
        let parent_proj = self.db.get("select coalesce(project,'') as p from tasks where id=?", args!(task)).map(|r| s(&r["p"])).unwrap_or_default();
        let (mut writes, reads) = (Self::parse_footprints(&a["writes"], &folder_norm), Self::parse_footprints(&a["reads"], &folder_norm));
        let raw_mode = s(&a["mode"]).trim().to_ascii_lowercase();
        let sub_mode = match raw_mode.as_str() {
            "" => if writes.is_empty() && (a["readonly"] == true || a["read_only"] == true || super::model_routing::classify_routing_tier(a, true) == super::model_routing::RoutingTier::FastReadOnlyScan) { "readonly" } else { "write" },
            "write" => "write",
            "readonly" | "read_only" | "read-only" => {
                if !writes.is_empty() { return Err("spawn_subagent with mode='readonly' cannot declare non-empty `writes[]`. Use mode='write' or clear `writes[]`.".into()); }
                "readonly"
            }
            other => return Err(format!("Invalid spawn_subagent `mode` ({other}): expected 'write' or 'readonly'.")),
        };
        Self::merge_inferred_shared_compute_writes(&mut writes, &reads, &title, &prompt, sub_mode == "readonly");
        let mut dep_ids = Self::parse_depends_on(&a["depends_on"]);
        let mut exclude_fp = vec![task];
        exclude_fp.extend_from_slice(target_tasks);
        let active_fps = self.active_footprints_detailed(agent, &parent_proj, &folder_norm);
        let fp_plan = self.resolve_footprint_auto_deps(0, &exclude_fp, &dep_ids, &writes, &reads, &active_fps);
        let (auto_deps, overlap_paths, defer_after_new) = (fp_plan.auto_deps, fp_plan.overlap_paths, fp_plan.defer_after_new);
        for &ad in &auto_deps { if !dep_ids.contains(&ad) { dep_ids.push(ad); } }
        let bp_decision = self.backpressure_decision_for_project(false, &parent_proj);
        let (pools, is_ro) = (self.session_subagent_pool_counts(task), sub_mode == "readonly");
        let pool_cap = super::scheduler_lifecycle::SubagentPoolCounts::cap_for(is_ro);
        let slot_full = pools.running_for(is_ro) >= pool_cap;
        let queue_for_balance = slot_full && dep_ids.is_empty();
        let bp_defer = match &bp_decision { crate::vitals::BackpressureDecision::Defer { reason, retry_ms } if !slot_full && dep_ids.is_empty() => Some((reason.as_str(), *retry_ms)), _ => None };
        let dep_warning = (!Self::parse_depends_on(&a["depends_on"]).is_empty() && writes.is_empty() && reads.is_empty()).then_some("Warning: `depends_on` was passed without `writes` — only serialize subagents that modify overlapping files/resources; launch disjoint subagents in parallel.");
        let sub_rats = self.spawn_subagent_rationale(agent, task, target_tasks, prompt.trim());
        let mut sub_paths: Vec<String> = writes.iter().chain(reads.iter()).cloned().collect();
        if let Some(dir) = (!folder_norm.is_empty() && std::path::Path::new(&folder_norm).is_dir()).then(|| std::path::PathBuf::from(&folder_norm))
            .or_else(|| self.db.get("select id, project, nodes from tasks where id=?", args!(task)).map(|r| self.cwd(&r)))
        {
            for p in hive_protocol::rules::rationale::extract_repo_paths_from_text(&dir, prompt.trim()) {
                if !sub_paths.iter().any(|x| x == &p) { sub_paths.push(p); }
            }
        }
        let sub_bcs = self.strict_domain_bug_classes(&parent_proj, &folder_norm, &sub_paths, &[title.trim().to_string(), prompt.trim().to_string()], 2, 1200);
        let mut eff_prompt = prompt.trim().to_string();
        if !sub_bcs.is_empty() {
            let lines: Vec<String> = sub_bcs.iter().map(|b| {
                let g = s(&b["prevention_guard"]);
                let gs = if g.trim().is_empty() { String::new() } else { format!(" (guard: {})", short(g.trim(), 100)) };
                format!("- {}: {}{gs}", short(&s(&b["title"]), 72), short(&s(&b["invariant"]), 160))
            }).collect();
            eff_prompt.push_str(&format!("\n\n[Inherited bug-class invariants for these files/scope:\n{}\n]", lines.join("\n")));
        }
        if sub_mode == "write" && Self::is_bug_fix_task_text(title.trim(), prompt.trim(), "") && !prompt.to_ascii_lowercase().contains("bug_class") {
            eff_prompt.push_str("\n\n[Bug-class gate: closing bug-fix target tasks with code edits requires `bug_class` (`title`, `invariant`, `category`, `detection_pattern` or `population_audit_cmd`, `prevention_guard`) or concrete `not_a_bug_class_reason` on `end_tasks(done=true)`.]");
        }
        if !sub_rats.is_empty() {
            eff_prompt.push_str(&format!("\n\n[Pre-edit file rationale:\n{}\n]", sub_rats.join("\n")));
        }
        let verify_cmd = s(&a["verify_cmd"]).trim().to_string();
        let mut req = json!({"title": hive_protocol::short(title.trim(), 72), "prompt": eff_prompt, "parent_task": task, "estimated_mins": a["estimated_mins"], "concurrency_queued": queue_for_balance, "subagent_mode": sub_mode});
        if let Some((reason, retry_ms)) = bp_defer { req["backpressure_reason"] = json!(reason); req["backpressure_retry_ms"] = json!(retry_ms); }
        for k in ["provider", "model", "effort"] { req[k] = json!(s(&a[k]).trim()); }
        for k in ["execution_target", "verify_cmd"] { if !s(&a[k]).trim().is_empty() { req[k] = json!(s(&a[k]).trim()); } }
        if !writes.is_empty() { req["writes"] = json!(writes); }
        if !reads.is_empty() { req["reads"] = json!(reads); }
        if !acceptance.is_empty() { req["acceptance"] = json!(acceptance); }
        if a["auto_failover"].is_boolean() { req["auto_failover"] = a["auto_failover"].clone(); }
        if !a["edit_on_device"].is_null() { req["edit_on_device"] = a["edit_on_device"].clone(); }
        if !dep_ids.is_empty() { req["depends_on"] = json!(dep_ids); }
        if let Some(&ttid) = target_tasks.first() { req["target_tasks"] = json!(target_tasks); req["backing_task_id"] = json!(ttid); if allow_shared_target { req["allow_shared_backing_task"] = json!(true); } }
        let mut started = self.start_direct_session(&req)?;
        let sub_id = started["id"].as_i64().unwrap_or(0);
        if sub_id > 0 {
            if (queue_for_balance || bp_defer.is_some()) && dep_ids.is_empty() {
                let db_st = self.db.get("select status from tasks where id=?", args!(sub_id)).map(|r| s(&r["status"])).unwrap_or_default();
                if db_st == "waiting_on" || s(&started["status"]) == "waiting_on" {
                    self.db.run(
                        "update tasks set status='queued', agent_id=null, depends_on=null, depends_on_json='', updated=? where id=? and status='waiting_on'",
                        args!(crate::db::now(), sub_id),
                    );
                    started["status"] = json!("queued");
                }
            }
            let sub_aid = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(sub_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
            self.save_task_footprint_with_meta((sub_id, sub_aid, crate::db::now()), (&parent_proj, &folder_norm), (&writes, &reads), &auto_deps, sub_mode, &verify_cmd, true);
            self.serialize_deferred_waiting_after(sub_id, &defer_after_new);
        }
        let st_str = s(&started["status"]);
        if !target_tasks.is_empty() && !matches!(st_str.as_str(), "queued" | "waiting_on")
            && self.db.get("select status from tasks where id=?", args!(sub_id)).is_some_and(|r| matches!(s(&r["status"]).as_str(), "open" | "working"))
        {
            self.activate_assigned_target_tasks(sub_id, crate::db::now());
            self.bump();
        }
        let pools_after = self.session_subagent_pool_counts(task);
        let (new_active, new_queued) = (pools_after.total_running(), pools_after.total_queued());
        let (lane_lbl, lane_active) = (if is_ro { "reader" } else { "writer" }, pools_after.running_for(is_ro));
        let note = if !auto_deps.is_empty() && st_str == "waiting_on" {
            format!("Subagent auto-chained into waiting_on after {} due to overlapping footprint ({}).", auto_deps.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", "), short(&overlap_paths.join(", "), 120))
        } else if let Some((reason, retry_ms)) = bp_defer.filter(|_| st_str == "queued") {
            format!("Subagent deferred by system backpressure ({}; auto-retrying in {}s) — {lane_active}/{pool_cap} active {lane_lbl} slots in use, {new_queued} queued.", short(reason, 120), (retry_ms / 1000).max(1))
        } else if queue_for_balance && st_str == "queued" {
            format!("Subagent queued in {lane_lbl} swimlane ({lane_active}/{pool_cap} active {lane_lbl} slots in use, {new_queued} queued) — starts automatically when a {lane_lbl} slot opens.")
        } else {
            format!("Subagent launched in {lane_lbl} swimlane ({lane_active}/{pool_cap} active {lane_lbl}s; total {new_active} active) and visible live in the Subagents rail.")
        };
        let mut resp = json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "mode": sub_mode, "writes": writes, "reads": reads, "provider": started["provider"], "model": started["model"], "effort": started["effort"], "target_tasks": target_tasks, "backing_task_id": target_tasks.first().copied().unwrap_or(0), "active_subagents": new_active, "queued_subagents": new_queued, "active_writers": pools_after.running_writers, "active_readers": pools_after.running_readers, "max_writers": super::scheduler::MAX_CONCURRENT_WRITERS, "max_readers": super::scheduler::MAX_CONCURRENT_READERS, "max_concurrent": pool_cap, "file_rationale": sub_rats, "note": note});
        if !sub_bcs.is_empty() { resp["bug_classes"] = json!(sub_bcs); }
        if !verify_cmd.is_empty() { resp["verify_cmd"] = json!(verify_cmd); }
        if !acceptance.is_empty() { resp["acceptance"] = json!(acceptance); }
        if !auto_deps.is_empty() { resp["auto_depends_on"] = json!(auto_deps); resp["auto_wired_reason"] = json!(format!("Overlapping footprint with {}", auto_deps.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", "))); }
        if !s(&started["execution_target"]).is_empty() { resp["execution_target"] = started["execution_target"].clone(); }
        if started["auto_failover"].is_boolean() { resp["auto_failover"] = started["auto_failover"].clone(); }
        if let Some(w) = dep_warning { resp["warning"] = json!(w); }
        Ok(json!(resp.to_string()))
    }

    pub(super) fn protected_file_hash(cwd: &std::path::Path, rel: &str) -> Option<String> {
        std::fs::read(cwd.join(rel)).ok().map(|b| crate::util::hash(&String::from_utf8_lossy(&b)))
    }

    pub(super) fn snapshot_protected_files(cwd: &std::path::Path, base_ref: &str) -> std::collections::HashMap<String, Option<String>> {
        let mut snap = std::collections::HashMap::new();
        for f in hive_protocol::rules::diff_files_from(&cwd.to_string_lossy(), base_ref) {
            if hive_protocol::rules::is_protected_path(&f) {
                snap.insert(f.clone(), Self::protected_file_hash(cwd, &f));
            }
        }
        snap
    }

    pub(crate) fn promote_waiting_target_on_caller(&self, ttid: i64, caller_task: i64, r: &Value) -> bool {
        if self.has_sibling_pipeline_subagent(ttid, caller_task) { return true; }
        if s(&r["status"]) != "waiting_on" || caller_task <= 0 || !["outcome", "outcome_html", "outcome_diff", "controls_json"].iter().any(|k| !s(&r[*k]).trim().is_empty()) { return false; }
        let unresolved = self.unresolved_deps(&self.task_deps(r));
        if unresolved.is_empty() || unresolved.iter().any(|&d| d != caller_task) { return false; }
        let ts = crate::db::now();
        self.db.run("update tasks set status='done', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress=case when lower(coalesce(progress,'')) like 'deliverable saved%' or lower(coalesce(progress,'')) like 'waiting%' then '[done]' else progress end, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, updated=? where id=?", args!(ts, ts, ttid));
        true
    }

    pub(crate) fn has_before_after_screenshot_rule(&self, row: &Value) -> bool {
        let ctx: Value = self.db.get("select context from requests where id=?", args!(row["request_id"].clone())).and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(json!({}));
        ops::rules_for(self, &self.task_kinds(row), &s(&ctx["site"]), &s(&ctx["app"]), &s(&ctx["folder"]), &s(&row["project"])).iter().any(|r| {
            let (vk, low) = (s(&r["verifier_kind"]).to_ascii_lowercase(), s(&r["text"]).to_ascii_lowercase());
            vk == "require_before_after_screenshots" || (low.contains("before") && low.contains("after") && (low.contains("screenshot") || low.contains("visual")))
        })
    }

    pub(crate) fn check_population_coverage_gate(title: &str, quote: &str, outcome: &str, outcome_html: &str, outcome_diff: &str) -> Result<(), String> {
        let task_low = format!("{title} {quote}").split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
        const POP_CUES: &[&str] = &["convert all", "backfill", "migrate all", "make rules deterministic", "make all rules", "across all pages", "across all projects", "across all files", "across all rules", "across all tasks", "across all sessions", "across all views", "across all repos", "sweep all", "purge all", "scrub all", "fix all ", "replace all ", "rename all ", "update all ", "audit all ", "every page", "every project", "every rule", "class-wide"];
        if !POP_CUES.iter().any(|cue| task_low.contains(cue)) { return Ok(()); }
        let low = format!("{outcome}\n{outcome_html}\n{outcome_diff}").to_ascii_lowercase();
        let (bytes, mut ratios) = (low.as_bytes(), Vec::<(u64, u64)>::new());
        for (i, &b) in bytes.iter().enumerate() {
            if b != b'/' || i == 0 || i + 1 >= bytes.len() || !bytes[i - 1].is_ascii_digit() || !bytes[i + 1].is_ascii_digit() { continue; }
            let (mut s0, mut e1) = (i, i + 1);
            while s0 > 0 && bytes[s0 - 1].is_ascii_digit() { s0 -= 1; }
            while e1 < bytes.len() && bytes[e1].is_ascii_digit() { e1 += 1; }
            let ok = (s0 == 0 || matches!(bytes[s0 - 1], b' ' | b'\n' | b'\t' | b'(' | b'[' | b'*' | b'`' | b':' | b'=' | b'~')) && (e1 == bytes.len() || matches!(bytes[e1], b' ' | b'\n' | b'\t' | b')' | b']' | b',' | b'.' | b';' | b'%' | b'*' | b'`' | b'-' | b':'));
            if ok { if let (Ok(n), Ok(m)) = (low[s0..i].parse::<u64>(), low[i + 1..e1].parse::<u64>()) { if m >= 1 && n <= m && m < 1900 { ratios.push((n, m)); } } }
        }
        let words: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        for w in words.windows(3) { if w[1] == "of" { if let (Ok(n), Ok(m)) = (w[0].parse::<u64>(), w[2].parse::<u64>()) { if m >= 1 && n <= m && m < 1_000_000 { ratios.push((n, m)); } } } }
        for w in words.windows(4) { if w[1] == "out" && w[2] == "of" { if let (Ok(n), Ok(m)) = (w[0].parse::<u64>(), w[3].parse::<u64>()) { if m >= 1 && n <= m && m < 1_000_000 { ratios.push((n, m)); } } } }
        let accounted = ["0 remaining", "zero remaining", "none remaining", "no remaining", "remaining: 0", "remaining 0", "hive://task/", "exempt", "not applicable", "already deterministic", "already covered", "already migrated", "already clean", "100%"].iter().any(|p| low.contains(p));
        let large: Vec<(u64, u64)> = ratios.iter().copied().filter(|&(_, m)| m >= 5).collect();
        if !large.is_empty() && !accounted && large.iter().all(|&(n, m)| n < m && n.saturating_mul(100) < m.saturating_mul(50)) {
            let (n, m) = large[0];
            return Err(format!("Population-coverage gate blocked sample closure ({n}/{m}): this task targets an entire class/population, so closing after {n} of {m} items is insufficient. Complete the full sweep or account for remaining items with concrete counts and tracked `hive://task/<id>` follow-ups before closing Done."));
        }
        let has_metric = !ratios.is_empty() || ["0 remaining", "zero remaining", "none remaining", "no remaining", "remaining: 0", "remaining = 0", "100%", "fixed in ", "fixed across ", "0 leaks", "0 violations", "0 failures", "0 untouched"].iter().any(|p| low.contains(p)) || words.windows(4).any(|win| !win[0].is_empty() && win[0].chars().all(|c| c.is_ascii_digit()) && win[1..].iter().any(|u| matches!(*u, "covered" | "converted" | "migrated" | "backfilled" | "fixed" | "updated" | "audited" | "checked" | "verified" | "scrubbed" | "purged" | "processed" | "remediated" | "total" | "rules" | "pages" | "projects" | "files" | "tasks" | "records" | "rows" | "entries" | "endpoints")));
        if !has_metric { return Err("Population-coverage gate: this task targets a class/population, but the outcome lacks concrete quantitative coverage (e.g. `N/M` covered, `covered / total` numbers, `fixed in <commit/file>`, or `0 remaining`). Report exact population counts before closing Done.".into()); }
        Ok(())
    }

    fn has_positive_cleanup_count(low: &str) -> bool {
        const UNITS: &[&str] = &["loc", "line", "lines", "file", "files", "route", "routes", "handler", "handlers", "endpoint", "endpoints", "component", "components", "module", "modules", "function", "functions", "symbol", "symbols", "alias", "aliases", "stylesheet", "stylesheets", "script", "scripts", "test", "tests", "dead", "unreachable", "unused", "uncalled", "unmounted", "orphan", "orphaned", "legacy", "duplicate", "redundant", "obsolete", "stale", "candidate", "candidates", "item", "items"];
        let ws: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric() && c != ',').filter(|w| !w.is_empty()).collect();
        ws.iter().enumerate().any(|(i, &w)| {
            let digits: String = w.chars().filter(|c| *c != ',').collect();
            let Ok(n) = digits.parse::<u64>() else { return false; };
            if n == 0 || (1900..=2100).contains(&n) { return false; }
            let prev = i.checked_sub(1).and_then(|k| ws.get(k)).copied().unwrap_or("");
            !matches!(prev, "tier" | "phase" | "step" | "v" | "r" | "m" | "task" | "pr" | "issue") && ws[i + 1..(i + 4).min(ws.len())].iter().any(|u| UNITS.contains(u))
        })
    }

    fn has_executed_cleanup_verb(low: &str) -> bool {
        const VERBS: &[&str] = &["deleted", "removed", "pruned", "purged", "cleaned", "deduplicated", "consolidated", "remediated", "fixed", "patched", "resolved", "implemented", "shipped"];
        const NEG: &[&str] = &["not", "nothing", "zero", "never", "none", "no", "without", "before", "be", "to", "can", "could", "would", "should", "may", "might", "if", "whether", "yet", "safe", "ready", "worth", "for"];
        let ws: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        ws.iter().enumerate().any(|(i, &w)| {
            if !VERBS.contains(&w) { return false; }
            if w == "fixed" && ws.get(i + 1).is_some_and(|n| matches!(*n, "size" | "width" | "height" | "length" | "rate" | "cost" | "header" | "bar" | "column")) { return false; }
            let p1 = i.checked_sub(1).and_then(|k| ws.get(k)).copied().unwrap_or("");
            let p2 = i.checked_sub(2).and_then(|k| ws.get(k)).copied().unwrap_or("");
            !NEG.contains(&p1) && !NEG.contains(&p2)
        })
    }

    pub(crate) fn check_audit_recommendation_waiting_gate(title: &str, quote: &str, outcome: &str, has_follow_up_options: bool) -> Result<(), String> {
        if has_follow_up_options { return Ok(()); }
        let (task_low, out_low) = (format!("{title} {quote}").to_ascii_lowercase(), outcome.to_ascii_lowercase());
        let vis_low = out_low.split("<details").next().unwrap_or(&out_low);
        const ZERO_ACTION: &[&str] = &["no action required", "no follow-up needed", "no followup needed", "no follow up needed", "no further action", "no changes needed", "no action needed", "no fix needed", "nothing to clean", "nothing to prune", "nothing to remove", "nothing to delete", "no issues found", "no defect found", "no defects found", "all clean", "already clean"];
        if ZERO_ACTION.iter().any(|p| vis_low.contains(p)) { return Ok(()); }
        const EXECUTED_IN: &[&str] = &["fixed in", "implemented in", "shipped in", "patched in", "resolved in", "deleted in", "removed in", "pruned in", "cleaned up in", "cleaned in", "purged in", "remediated in", "already fixed", "all fixed"];
        let has_opt_pair = (vis_low.contains("option a") && vis_low.contains("option b")) || (vis_low.contains("proposal a") && vis_low.contains("proposal b")) || (vis_low.contains("option 1") && vis_low.contains("option 2"));
        if has_opt_pair && !EXECUTED_IN.iter().any(|p| vis_low.contains(p)) && !outcome.contains("hive://task/") {
            return Err("Owner-decision UI gate: outcome presents multiple options (Option A/B/C or Proposal A/B) without surfacing a structured Waiting on you decision card. Pause with `end_tasks(..., status=\"waiting_for_owner\", why=..., need=..., options=[...])` (or `ask_owner`) so the owner gets interactive HCI choices and a live notification instead of a silent Done closure.".into());
        }
        const AUDIT_CUES: &[&str] = &["audit", "research", "investigat", "review", "evaluat", "diagnos", "analyz", "analys", "assess", "recommend", "propos", "mockup", "survey", "inspect", "discover", "report", "check why", "find why", "root cause", "triage", "compare", "benchmark", "prune", "dead", "legacy", "unused", "cleanup", "clean up", "orphan", "inventory", "duplicate", "bloat"];
        if !AUDIT_CUES.iter().any(|cue| task_low.contains(cue)) { return Ok(()); }
        const READ_ONLY: &[&str] = &["read-only", "read only", "zero edits", "no edits", "no files modified", "no changes made", "audit only", "discovery only", "nothing deleted", "nothing removed", "not yet deleted", "not yet removed", "not yet pruned", "none touched"];
        let is_read_only = READ_ONLY.iter().any(|p| out_low.contains(p));
        if !is_read_only && EXECUTED_IN.iter().any(|p| vis_low.contains(p)) { return Ok(()); }
        const TIERED: &[&str] = &["risk tier", "tier 1 (", "tier 1:", "tier 2 (", "tier 2:", "tier 3", "verify clients first", "verify callers first", "verify before deleting", "verify before removing", "safe to delete", "safe to remove", "safe to prune", "zero-risk dead"];
        const CANDIDATES: &[&str] = &["candidates to", "candidates for", "cleanup candidate", "deletion candidate", "pruning candidate", "to prune", "to remove", "to delete", "to clean up", "can be removed", "can be deleted", "can be pruned", "ready to remove", "ready to delete", "ready to prune", "recommended for removal", "recommended for deletion", "should be removed", "should be deleted", "should be pruned"];
        const NOUNS: &[&str] = &["dead code", "dead-only", "dead handler", "dead route", "dead file", "dead endpoint", "unreachable", "unused", "uncalled", "unmounted", "orphan", "legacy", "duplicate", "redundant", "obsolete", "stale ", "bloat"];
        let has_tiers = (out_low.contains("tier 1") && out_low.contains("tier 2")) || TIERED.iter().any(|p| out_low.contains(p));
        let has_cands = CANDIDATES.iter().any(|p| out_low.contains(p));
        let has_noun = NOUNS.iter().any(|p| out_low.contains(p));
        let has_pos = Self::has_positive_cleanup_count(&out_low);
        let has_found = ["found ", "identified ", "discovered ", "detected ", "flagged ", "inventory", "audit complete", "audit results", "audit summary"].iter().any(|p| out_low.contains(p));
        let has_exec = !is_read_only && Self::has_executed_cleanup_verb(vis_low);
        if (has_tiers && (is_read_only || !has_exec) && (has_noun || has_pos || is_read_only)) || (is_read_only && has_pos && has_noun) || (has_cands && !has_exec && (has_noun || has_pos)) || (has_found && has_pos && has_noun && !has_exec) {
            return Err("Audit/cleanup discovery gate: outcome reports unexecuted cleanup/deletion findings or tiered candidates without asking the owner what to execute. Either pause in Waiting on you (`end_tasks(..., status=\"waiting_for_owner\", why=..., need=..., options=[...])` or `ask_owner`), attach a non-blocking `follow_up={question, options}` decision card on `end_tasks(done=true)` so the owner gets 1-click choices, or execute the cleanup (`removed in ...` / `deleted in ...`) / confirm `no action required`.".into());
        }
        if outcome.contains("hive://task/") { return Ok(()); }
        const SEC_HDRS: &[&str] = &["recommendations", "recommendation", "recommended fixes", "recommended changes", "recommended actions", "recommended next steps", "proposed fixes", "proposed changes", "proposed plan", "proposed next steps", "proposals", "next steps", "suggested fixes", "suggested changes", "suggested next steps", "action items", "follow-up actions", "followup actions", "follow up actions"];
        let (mut in_fence, mut in_rec) = (false, false);
        for line in outcome.lines() {
            let t = line.trim();
            if t.starts_with("```") { in_fence = !in_fence; continue; }
            if in_fence { continue; }
            let clean = t.trim_start_matches(|c: char| matches!(c, '#' | '*' | '_' | '>' | ' ' | '\t')).trim_end_matches(|c: char| matches!(c, '*' | '_' | ':' | ' ' | '\t')).to_ascii_lowercase();
            let hdr_like = t.starts_with('#') || t.starts_with("**") || t.ends_with(':') || (t.starts_with("__") && t.ends_with("__"));
            if hdr_like && SEC_HDRS.iter().any(|h| clean == *h || clean.starts_with(&format!("{h} "))) { in_rec = true; continue; }
            if in_rec {
                if t.starts_with('#') { in_rec = false; continue; }
                let low_l = t.trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | ' ' | '\t' | '0'..='9' | '.' | ')')).to_ascii_lowercase();
                if !low_l.is_empty() && !matches!(low_l.as_str(), "none" | "none." | "n/a" | "n/a." | "nothing" | "nothing.") {
                    return Err("Audit/recommendation gate: outcome contains a Recommendations / Proposed fixes / Next steps section proposing unimplemented work without owner choices or tracked execution tasks. Either pause in Waiting on you (`end_tasks(..., status=\"waiting_for_owner\", why=..., need=..., options=[...])` or `ask_owner`), attach `follow_up={question, options}` on `end_tasks(done=true)`, link tracked execution tasks (`hive://task/<id>`) created via `add_tasks`, or explicitly state `fixed in ...` / `no action required` if no work remains.".into());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod completion_gate_tests {
    use super::*;
    #[test]
    fn population_audit_and_before_after_gates_enforce_policy() {
        assert!(Hive::check_population_coverage_gate("Convert all prose rules to deterministic verifiers", "make rules deterministic", "Converted 3/259 rules as a sample.", "", "").unwrap_err().contains("sample closure (3/259)"));
        assert!(Hive::check_population_coverage_gate("Backfill metadata across all projects", "backfill all projects", "Updated the migration helper.", "", "").unwrap_err().contains("concrete quantitative coverage"));
        assert!(Hive::check_population_coverage_gate("Convert all prose rules to deterministic verifiers", "make rules deterministic", "Converted 259/259 rules (0 remaining).", "", "").is_ok());
        assert!(Hive::check_population_coverage_gate("Backfill slugs across all projects", "backfill", "Fixed in commit abc1234 — 42 projects migrated, 0 remaining.", "", "").is_ok());
        assert!(Hive::check_population_coverage_gate("Fix button alignment", "align login button", "Adjusted padding.", "", "").is_ok());
        assert!(Hive::check_audit_recommendation_waiting_gate("Audit timeline latency", "investigate slow timeline", "Found scan.\n\n## Recommendations\n- Add index cap", false).unwrap_err().contains("Waiting on you"));
        assert!(Hive::check_audit_recommendation_waiting_gate("Audit timeline latency", "investigate slow timeline", "Found scan.\n\n## Proposed fixes\n- Tracked in [Cap scan](hive://task/1234)", false).is_ok());
        assert!(Hive::check_audit_recommendation_waiting_gate("Audit timeline latency", "investigate slow timeline", "Fixed in `timeline.rs`.\n\n## Next steps\n- Watch p95", false).is_ok());
        assert!(Hive::check_audit_recommendation_waiting_gate("Audit timeline latency", "investigate slow timeline", "All indexed; no action required.\n\n## Recommendations\n- Keep current indexes.", false).is_ok());
        let tiered_audit = "Audit complete (read-only, zero edits): Found ~4,056 LOC of zero-risk dead code (Tier 1) — 20 unreachable frontend files (2,423 LOC) and 12 dead backend handlers (~1,134 LOC).\n• Tier 2 (verify clients first): 57 uncalled legacy backend route aliases, 13 unmounted endpoints (~357 LOC).";
        assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", tiered_audit, false).unwrap_err().contains("Waiting on you"));
        assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", &format!("{tiered_audit}\nTracked in [Consolidate](hive://task/99)."), false).is_err());
        assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", tiered_audit, true).is_ok());
        assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", "Pruned 20 unreachable frontend files and 12 dead backend handlers removed in commit abc1234; build passes.", false).is_ok());
        assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", "Audited frontend and backend: 0 dead files and 0 orphaned handlers found; no action required.", false).is_ok());

        // Active Before & After screenshot rule rejects text-only or After-only UI task closures and accepts 2 distinct Before + After images.
        let dir = std::env::temp_dir().join(format!("hive-ba-gate-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(dir.join("files")).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let ts = crate::db::now();
        let f1 = hive.save_file("before.png", b"\x89PNG\r\n\x1a\n1", "outcome");
        let f2 = hive.save_file("after.png", b"\x89PNG\r\n\x1a\n2", "outcome");
        let id_of = |p: &std::path::Path| p.file_name().unwrap().to_str().unwrap().split_once('-').unwrap().0.to_string();
        let (u_before, u_after) = (format!("/api/files/{}", id_of(&f1)), format!("/api/files/{}", id_of(&f2)));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w','working',?,?)", args!(ts, ts));
        let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Root','q','[]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
        let ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Adjust button padding in modal','adjust button padding','[]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
        ops::add_rule(&hive, "Always show Before and After screenshots for UI changes", "always show before and after screenshots", "project:demo").unwrap();
        let ui_diff = "--- a/web/modal.css\n+++ b/web/modal.css\n@@ -1 +1 @@\n-.btn{padding:2px}\n+.btn{padding:8px}\n";
        assert!(hive.tool_inner("end_tasks", &json!({"task": ck, "done": true, "outcome": "Before -> After: increased modal button padding from 2px to 8px.", "outcome_diff": ui_diff}), aid, root).unwrap_err().contains("Before & After"));
        assert!(hive.tool_inner("end_tasks", &json!({"task": ck, "done": true, "outcome": format!("Updated modal padding.\n\n![After]({u_after})"), "outcome_diff": ui_diff}), aid, root).unwrap_err().contains("Before"));
        assert!(hive.tool_inner("end_tasks", &json!({"task": ck, "done": true, "outcome": format!("Updated modal padding.\n\n![Before]({u_before})\n![After]({u_after})"), "outcome_diff": ui_diff}), aid, root).is_ok());

        // External sessions enforce repo rules.json identically to native sessions (1:1 parity).
        let repo = dir.join("ext-repo"); std::fs::create_dir_all(&repo).unwrap();
        let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
        git(&["init", "-q"]); git(&["config", "user.email", "t@e.com"]); git(&["config", "user.name", "t"]);
        std::fs::write(repo.join("rules.json"), r#"{"version":1,"rules":[{"id":"no-ban","severity":"block","summary":"Ban FORBIDDEN_TOK","when":{"events":["stop"],"diff_glob":"*.rs"},"check":{"kind":"diff_ban","added_literals":["FORBIDDEN_TOK"]}}]}"#).unwrap();
        std::fs::write(repo.join("a.rs"), "fn ok() {}\n").unwrap();
        git(&["add", "."]); git(&["commit", "-q", "-m", "init"]);
        std::fs::write(repo.join("a.rs"), "fn ok() { let _ = \"FORBIDDEN_TOK\"; }\n").unwrap();
        let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:ext-parity','working',?,?)", args!(ts, ts));
        let ext_req = hive.db.run("insert into requests(text,node,context,status,at) values('Edit a.rs','vm',?,'direct',?)", args!(json!({"folder": repo.to_string_lossy()}).to_string(), ts));
        let ext_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'ext-repo','Edit a.rs','edit a.rs','[]','normal','working',?,'external',?,?)", args!(ext_req, ext_aid, ts, ts));
        let ext_err = hive.check_completion_gates(ext_aid, ext_tid, &json!({"done": true, "outcome": "Updated a.rs cleanly."})).unwrap_err();
        assert_eq!(ext_err.0, "rules.json verifier failed", "external agent must run rules.json parity check: {ext_err:?}");

        // Tiered dead-code audit via end_tasks: blocked even with unrelated waiting_on dependent, accepted with follow_up or waiting_for_owner pause.
        let aud = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Deep audit of legacy backend and dead frontend files to prune','audit legacy code to prune','[]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
        let _dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on_json,at,updated) values(0,'demo','Consolidate cleanup','consolidate','[]','normal','waiting_on',?,'checklist',?,?,?)", args!(aid, json!([aud]).to_string(), ts + 1, ts + 1));
        assert!(hive.tool_inner("end_tasks", &json!({"task": aud, "done": true, "outcome": tiered_audit}), aid, root).unwrap_err().contains("Audit/cleanup discovery gate"));
        assert!(hive.tool_inner("end_tasks", &json!({"task": aud, "done": false, "why": "Audit complete; pick cleanup scope", "need": "Which dead-code tiers should I prune?", "outcome": tiered_audit, "options": [{"label": "Prune Tier 1 (Recommended)", "recommended": true}, {"label": "Prune Tier 1 + verify Tier 2"}]}), aid, root).is_ok());
        let aud2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Deep audit of unused modules to prune','audit unused modules','[]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
        assert!(hive.tool_inner("end_tasks", &json!({"task": aud2, "done": true, "outcome": tiered_audit, "follow_up": {"question": "Which cleanup tiers should I run?", "options": [{"label": "Prune Tier 1 (Recommended)", "recommended": true}, {"label": "Keep read-only report"}]}}), aid, root).is_ok());
        std::fs::remove_dir_all(&dir).ok();
    }
}
