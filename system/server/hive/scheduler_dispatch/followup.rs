use crate::{args, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::Value;

pub(super) fn uniform_followup_id(fus: &[i64]) -> i64 {
    let Some(&first) = fus.first() else { return 0; };
    if first > 0 && fus.iter().all(|&f| f == first) { first } else { 0 }
}

impl Hive {
    pub(crate) fn resolve_thread_root_id(&self, follows_up_id: i64) -> i64 {
        // Direct 1-hop parent grouping only — never walk transitive multi-hop ancestors into a mega-thread.
        follows_up_id.max(0)
    }

    pub(crate) fn resolve_followup_task_id(&self, request_id: i64, agent_id: i64, text: &str) -> i64 {
        // Match ONLY explicit quoted `> Follow up on “<Title>”` / `> Follow up on "<Title>"` lines;
        // never fuzzily match prose mentions, generic blockquotes, or version tags.
        let quoted_titles: Vec<String> = text.lines().filter_map(|line| {
            let inner = line.trim().strip_prefix('>')?.trim();
            let rest = inner.get(.."follow up on ".len()).filter(|p| p.eq_ignore_ascii_case("follow up on ")).map(|_| inner["follow up on ".len()..].trim())?;
            rest.strip_prefix('“').and_then(|r| r.strip_suffix('”')).or_else(|| rest.strip_prefix('"').and_then(|r| r.strip_suffix('"'))).map(|r| r.trim().to_ascii_lowercase()).filter(|t| !t.is_empty())
        }).collect();
        if quoted_titles.is_empty() { return 0; }
        let rows = if agent_id > 0 { self.db.all("select id, title from tasks where (agent_id=? or (request_id=? and request_id>0)) and mode in ('checklist','external') and status!='dropped' order by id desc limit 60", args!(agent_id, request_id)) }
        else if request_id > 0 { self.db.all("select id, title from tasks where request_id=? and mode in ('checklist','external') and status!='dropped' order by id desc limit 60", args!(request_id)) }
        else { return 0; };
        if rows.is_empty() { return 0; }
        for raw_t in &quoted_titles {
            if let Some(hit) = rows.iter().find(|r| s(&r["title"]).trim().to_ascii_lowercase() == *raw_t) { return hit["id"].as_i64().unwrap_or(0); }
            if let Some(pfx) = raw_t.strip_suffix('…').or_else(|| raw_t.strip_suffix("...")).map(str::trim).filter(|p| p.chars().count() >= 12) {
                if let Some(hit) = rows.iter().find(|r| s(&r["title"]).trim().to_ascii_lowercase().starts_with(pfx)) { return hit["id"].as_i64().unwrap_or(0); }
            }
        }
        0
    }

    pub(crate) fn should_inherit_pending_followup(&self, pending_fu: i64, multi_ask_batch: bool, title: &str, quote: &str) -> bool {
        if pending_fu <= 0 { return false; }
        if !multi_ask_batch { return true; }
        const STOP: &[&str] = &["about", "after", "also", "audit", "before", "been", "change", "check", "could", "explain", "follow", "from", "have", "here", "hive", "instead", "into", "just", "like", "look", "make", "more", "need", "only", "other", "page", "plan", "please", "project", "prompt", "prompts", "report", "same", "should", "show", "some", "still", "task", "tasks", "that", "their", "them", "then", "there", "these", "they", "this", "update", "want", "were", "what", "when", "where", "which", "will", "with", "work", "working", "would", "your"];
        let toks = |t: &str| t.split(|c: char| !c.is_ascii_alphanumeric()).map(str::to_ascii_lowercase).filter(|w| w.len() >= 4 && !STOP.contains(&w.as_str())).collect::<std::collections::HashSet<_>>();
        let Some(r) = self.db.get("select coalesce(title,'') as title, coalesce(quote,'') as quote from tasks where id=?", args!(pending_fu)) else { return false; };
        let parent_toks = toks(&format!("{} {}", s(&r["title"]), s(&r["quote"])));
        !parent_toks.is_empty() && toks(&format!("{title} {quote}")).iter().any(|tok| parent_toks.contains(tok))
    }

    pub(crate) fn is_agent_running(&self, agent: i64) -> bool {
        agent > 0 && self.running.lock().unwrap().contains_key(&agent)
    }

    pub fn list_queued_messages(&self, task_id: i64) -> Vec<Value> {
        let aid = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        if aid > 0 { self.db.all("select id, at, from_task as follows_up_task_id, text from messages where kind='queued_owner' and seen=0 and (to_task=? or to_agent=?) order by id asc", args!(task_id, aid)) }
        else { self.db.all("select id, at, from_task as follows_up_task_id, text from messages where kind='queued_owner' and seen=0 and to_task=? order by id asc", args!(task_id)) }
    }

    pub(crate) fn validate_follows_up_task_id(&self, agent: i64, req_id: i64, proj: &str, cand: i64) -> i64 {
        if cand <= 0 { return 0; }
        let Some(r) = self.db.get("select coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid, coalesce(project,'') as proj, status from tasks where id=?", args!(cand)) else { return 0; };
        if s(&r["status"]) == "dropped" { return 0; }
        let (raid, rrid, rproj) = (r["aid"].as_i64().unwrap_or(0), r["rid"].as_i64().unwrap_or(0), s(&r["proj"]));
        let ok = (agent > 0 && raid == agent) || (req_id > 0 && rrid == req_id) || (!proj.trim().is_empty() && !rproj.trim().is_empty() && crate::hive::project_lead::canonical_project_slug(self, proj).eq_ignore_ascii_case(&crate::hive::project_lead::canonical_project_slug(self, &rproj)) && (agent == 0 || raid == 0 || raid == agent));
        if ok { cand } else { 0 }
    }

    pub(super) fn validate_fu_for_task(&self, agent: i64, task_id: i64, cand: i64) -> i64 {
        if cand <= 0 { return 0; }
        let eff = if task_id > 0 { task_id } else { self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(agent)).and_then(|r| r["tid"].as_i64()).unwrap_or(0) };
        let (rid, proj) = if eff > 0 { self.db.get("select coalesce(request_id,0) as rid, coalesce(project,'') as proj from tasks where id=?", args!(eff)).map(|r| (r["rid"].as_i64().unwrap_or(0), s(&r["proj"]))).unwrap_or((0, String::new())) } else { (0, String::new()) };
        self.validate_follows_up_task_id(agent, rid, &proj, cand)
    }
}
