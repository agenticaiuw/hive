//! Owner-prompt task quote grounding, server-side outcome image auto-upload, and checklist outcome preservation helpers.
use super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

impl Hive {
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

    pub(crate) fn close_checklist_task_done(self: &Arc<Self>, agent: i64, tid: i64, row: &Value, item: &Value, ts: i64) -> Result<Value, String> {
        let (old_out, old_html, old_diff, old_ctrl) = (s(&row["outcome"]), s(&row["outcome_html"]), s(&row["outcome_diff"]), s(&row["controls_json"]));
        let (existing_at, existing_updated, existing_reviewed) = (row["at"].as_i64().unwrap_or(0), row["updated"].as_i64().unwrap_or(0), row["reviewed_at"].as_i64().unwrap_or(0));
        let has_existing = !old_out.trim().is_empty() || !old_html.trim().is_empty() || !old_diff.trim().is_empty() || !old_ctrl.trim().is_empty();
        let (keep_req, raw_out, out_html, out_diff) = (item["keep_outcome"] == true, s(&item["outcome"]), s(&item["outcome_html"]), s(&item["outcome_diff"]));
        let controls_json = item.get("setting_controls").and_then(Value::as_array).filter(|a| !a.is_empty()).and_then(|a| serde_json::to_string(a).ok()).unwrap_or_default();
        let caller_empty = raw_out.trim().is_empty() && out_html.trim().is_empty() && out_diff.trim().is_empty() && controls_json.is_empty();
        if caller_empty && !has_existing {
            return Err(format!("Give a concrete verified `outcome`, `outcome_html`, `outcome_diff`, or `setting_controls` when closing task #{tid}."));
        }
        let out = if keep_req || raw_out.trim().is_empty() { String::new() } else { self.auto_upload_outcome_images(&raw_out, &self.task_folder(tid)) };
        let explicit_keep = has_existing && (keep_req || caller_empty);
        let identical = has_existing && out.trim() == old_out.trim() && out_html.trim() == old_html.trim() && out_diff.trim() == old_diff.trim() && controls_json == old_ctrl;
        let owner_engaged = self.task_owner_engaged(agent, tid, row);
        let has_followup = self.db.get("select 1 from tasks where agent_id=?1 and id>?2 and mode='checklist' and status!='dropped' and (coalesce(follows_up_id,0)=?2 or at>?3) limit 1", args!(agent, tid, existing_at)).is_some();
        let no_new_rich = (out_html.trim().is_empty() || out_html.trim() == old_html.trim()) && (out_diff.trim().is_empty() || out_diff.trim() == old_diff.trim()) && (controls_json.is_empty() || controls_json == old_ctrl) && !Self::outcome_introduces_new_refs(&old_out, &out);
        let preserve_existing = explicit_keep || identical || (has_existing && no_new_rich && (owner_engaged || has_followup) && Self::is_housekeeping_recap_closure(&old_out, &out, has_followup));
        if preserve_existing {
            let summary_src = if !old_out.trim().is_empty() { old_out.trim() } else if !old_diff.trim().is_empty() { "Diff attached" } else { "Interactive outcome attached" };
            let prog = format!("[done] {}", short(summary_src, 240));
            let new_updated = if existing_updated > 0 { existing_updated } else { ts };
            let new_reviewed = if owner_engaged || has_followup {
                if s(&row["status"]) == "done" && existing_reviewed > 0 && existing_reviewed >= new_updated { existing_reviewed } else { existing_reviewed.max(new_updated).max(ts) }
            } else { existing_reviewed };
            self.db.run("update tasks set status='done', needs_kind='', progress=?, why='', need='', started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=?, updated=? where id=?", args!(prog, ts, new_reviewed, new_updated, tid));
        } else {
            if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
            if let Some(err) = hive_protocol::rules::verifiers::check_n_layer_framing(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Some(err) = hive_protocol::rules::verifiers::check_outcome_hygiene(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Some(err) = hive_protocol::rules::verifiers::check_unmet_owner_prereq(&out) {
                if self.db.get("select 1 from tasks where agent_id=? and id!=? and ((coalesce(assignee,'agent')='owner' and status in ('open','working','needs')) or status='needs') limit 1", args!(agent, tid)).is_none() {
                    return Err(format!("Task #{tid} outcome rejected: {err}"));
                }
            }
            if let Err(err) = self.check_outcome_file_refs(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Err(err) = self.check_deferred_work_tracked(agent, tid, &out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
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
            let summary_src = if !out.trim().is_empty() { out.trim() } else if !out_diff.trim().is_empty() { "Diff attached" } else { "Interactive outcome attached" };
            let prog = format!("[done] {}", short(summary_src, 240));
            let changed = i64::from(s(&row["status"]) != "done" || old_out.trim() != out.trim() || old_html.trim() != out_html.trim() || old_diff.trim() != out_diff.trim());
            self.db.run("update tasks set status='done', needs_kind='', outcome=?, outcome_html=?, outcome_diff=?, controls_json=?, progress=?, why='', need='', started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(out.trim(), out_html.trim(), out_diff.trim(), controls_json, prog, ts, changed, changed, ts, tid));
        }
        ops::resolve_open_clarifications(self, tid, agent, "task_done");
        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{tid}")));
        if self.db.get("select 1 from tasks where agent_id=? and id!=? and status in ('working','open','needs') limit 1", args!(agent, tid)).is_none() { self.close_agent_tabs(tid); }
        if let Some(infs) = item["influences"].as_array().filter(|x| !x.is_empty()) { crate::db::catchup_view::record_influences(self, agent, tid, "end_tasks", infs); }
        let unblocked = self.unblock_dependents(tid);
        let mut entry = json!({"id": tid, "status": "done"});
        if preserve_existing { entry["kept_outcome"] = json!(true); }
        if !unblocked.is_empty() { entry["unblocked"] = json!(unblocked); }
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

    fn outcome_content_tokens(text: &str) -> HashSet<String> {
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
}
