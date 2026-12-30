//! Turn end status normalization, field option validation, and owner-prompt quote grounding.
use super::super::Hive;
use crate::args;
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::HashSet;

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
        raw.to_ascii_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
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
            } else { tok };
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
            if let Some(r) = self.db.get("select text from requests where id=?", args!(req_id)) { push(s(&r["text"])); }
        }
        if task > 0 {
            if let Some(r) = self.db.get("select quote from tasks where id=?", args!(task)) { push(s(&r["quote"])); }
        }
        if agent > 0 {
            for r in self.db.all("select distinct r.text from tasks t join requests r on r.id=t.request_id where t.agent_id=? and t.request_id>0 order by r.id desc limit 16", args!(agent)) {
                push(s(&r["text"]));
            }
            for r in self.db.all("select quote from tasks where agent_id=? and coalesce(mode,'worker')!='checklist' and status!='dropped' order by id desc limit 12", args!(agent)) {
                push(s(&r["quote"]));
            }
            for r in self.db.all("select text from log where (agent_id=?1 or (?2>0 and task_id=?2)) and who='owner' order by id desc limit 40", args!(agent, task)) {
                push(s(&r["text"]));
            }
            if let Some(preview) = self.current_evidence(agent).needs_add_task { push(preview); }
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
            if (q_all.len() >= 2 || q_norm.chars().count() >= 4) && p_norm.contains(&q_norm) { return true; }
            if p_norm.split_whitespace().count() >= 2 && q_norm.contains(&p_norm) { return true; }
            for w in Self::quote_content_words(p) { union_words.insert(w); }
            for w in p_norm.split_whitespace() { union_all.insert(w.to_string()); }
        }
        let q_content = Self::quote_content_words(quote);
        if !q_content.is_empty() {
            let matched = q_content.iter().filter(|w| union_words.contains(w.as_str())).count();
            if q_content.len() == 1 { return matched == 1; }
            return matched > 0 && matched * 100 >= q_content.len() * 45;
        }
        let matched_all = q_all.iter().filter(|&&w| union_all.contains(w)).count();
        matched_all > 0 && matched_all * 100 >= q_all.len() * 45
    }
}
