use crate::{args, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::collections::HashSet;

const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "your", "you", "are", "was", "were",
    "has", "have", "had", "not", "but", "can", "will", "still", "please", "need", "needs",
    "before", "after", "about", "into", "then", "than", "when", "what", "which", "where", "who",
    "how", "all", "any", "our", "now", "just", "only", "also", "more", "some", "task", "tasks",
];

pub(super) fn has_new_refs(old: &str, new: &str) -> bool {
    let refs = |text: &str| -> HashSet<String> {
        text.split_whitespace().flat_map(|t| {
            let c = t.trim_matches(|ch: char| "()[]<>\"'`,;:.!?".contains(ch));
            ["https://", "http://", "hive://", "/api/files/"].into_iter().filter_map(move |p| {
                let s = c[c.find(p)?..].trim_end_matches(|ch: char| ")]>\"'`,;:.!?".contains(ch));
                (s.len() > p.len()).then(|| s.to_ascii_lowercase())
            })
        }).collect()
    };
    let nr = refs(new);
    !nr.is_empty() && { let or = refs(old); nr.iter().any(|r| !or.contains(r)) }
}

fn token_overlap_pct(a: &str, b: &str) -> usize {
    let norm = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    let (na, nb) = (norm(a), norm(b));
    if na.is_empty() || nb.is_empty() { return 0; }
    if na == nb { return 100; }
    let toks = |t: &str| -> HashSet<String> { t.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3 && !STOP_WORDS.contains(w)).map(String::from).collect() };
    let (ta, tb) = (toks(&na), toks(&nb));
    let u = ta.union(&tb).count();
    if u == 0 { 0 } else { ta.intersection(&tb).count() * 100 / u }
}

pub(super) fn is_same_substantive_needs(old: &Value, nw: &str, nn: &str, no: &str, nh: &str, nd: &str) -> bool {
    let (ost, ow, on, oo, oh, od) = (s(&old["status"]), s(&old["why"]), s(&old["need"]), s(&old["outcome"]), s(&old["outcome_html"]), s(&old["outcome_diff"]));
    if (!matches!(ost.as_str(), "needs" | "waiting_on") && old["reviewed_at"].as_i64().unwrap_or(0) <= 0) || (ow.trim().is_empty() && on.trim().is_empty() && oo.trim().is_empty()) { return false; }
    if (!nh.trim().is_empty() && nh.trim() != oh.trim()) || (!nd.trim().is_empty() && nd.trim() != od.trim()) { return false; }
    let (old_all, new_all, old_wn, new_wn) = (format!("{} {} {}", ow.trim(), on.trim(), oo.trim()), format!("{} {} {}", nw.trim(), nn.trim(), no.trim()), format!("{} {}", ow.trim(), on.trim()), format!("{} {}", nw.trim(), nn.trim()));
    if has_new_refs(&old_all, &new_all) || token_overlap_pct(if !old_wn.trim().is_empty() && !new_wn.trim().is_empty() { &old_wn } else { &old_all }, if !old_wn.trim().is_empty() && !new_wn.trim().is_empty() { &new_wn } else { &new_all }) < 60 { return false; }
    no.trim().is_empty() || if oo.trim().is_empty() { token_overlap_pct(&old_wn, no) >= 60 && no.trim().len() <= old_wn.trim().len() + 60 } else { token_overlap_pct(&oo, no) >= 60 && no.trim().len() <= oo.trim().len().saturating_mul(2) + 80 }
}

pub(super) fn is_same_substantive_done(old: &Value, no: &str, nh: &str, nd: &str) -> bool {
    let (upd, rev, oo) = (old["updated"].as_i64().unwrap_or(0), old["reviewed_at"].as_i64().unwrap_or(0), s(&old["outcome"]));
    s(&old["status"]) == "done" && upd > 0 && rev >= upd && !oo.trim().is_empty() && (nh.trim().is_empty() || nh.trim() == s(&old["outcome_html"]).trim()) && (nd.trim().is_empty() || nd.trim() == s(&old["outcome_diff"]).trim()) && !has_new_refs(&oo, no) && token_overlap_pct(&oo, no) >= 65
}

fn norm_title_tokens(raw: &str) -> HashSet<String> {
    raw.to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOP_WORDS.contains(w))
        .map(String::from)
        .collect()
}

pub(crate) fn titles_near_duplicate(a: &str, b: &str) -> bool {
    let (ta, tb) = (norm_title_tokens(a), norm_title_tokens(b));
    if ta.len() < 3 || tb.len() < 3 { return false; }
    let inter = ta.intersection(&tb).count();
    let union = ta.len() + tb.len() - inter;
    let min_len = ta.len().min(tb.len());
    if union == 0 || min_len == 0 { return false; }
    let jaccard = inter as f64 / union as f64;
    let overlap = inter as f64 / min_len as f64;
    (jaccard >= 0.62 && overlap >= 0.72) || overlap >= 0.88
}

impl Hive {
    /// Coalesces an incoming task into an existing active near-duplicate task in the same project
    /// (and same session/agent when set) instead of creating duplicate overlapping rows.
    pub(crate) fn coalesce_near_duplicate_active_task(&self, project: &str, agent_id: i64, assignee: &str, title: &str, quote: &str) -> Option<i64> {
        let canon_proj = crate::hive::project_lead::canonical_project_slug(self, project);
        if canon_proj.is_empty() && agent_id <= 0 { return None; }
        let rows = if agent_id > 0 {
            self.db.all(
                "select id, title, quote, coalesce(project,'') as project from tasks where status in ('open','working','needs','waiting_on') and agent_id=?1 and coalesce(assignee,'agent')=?2 and coalesce(quote,'')!='Imported session' order by id desc limit 40",
                args!(agent_id, assignee),
            )
        } else {
            self.db.all(
                "select id, title, quote, coalesce(project,'') as project from tasks where status in ('open','working','needs','waiting_on') and coalesce(assignee,'agent')=?1 and coalesce(quote,'')!='Imported session' and trim(coalesce(project,''))!='' order by id desc limit 80",
                args!(assignee),
            )
        };
        let matched = rows.into_iter().find(|r| {
            let r_proj = crate::hive::project_lead::canonical_project_slug(self, &s(&r["project"]));
            let same_proj = if canon_proj.is_empty() { r_proj.is_empty() } else { r_proj.eq_ignore_ascii_case(&canon_proj) };
            same_proj && super::titles_near_duplicate(&s(&r["title"]), title)
        })?;
        let existing_id = matched["id"].as_i64().filter(|&id| id > 0)?;
        let qt = quote.trim();
        if !qt.is_empty() && qt != "Imported session" {
            let dup_in_quote = s(&matched["quote"]).trim().eq_ignore_ascii_case(qt);
            let dup_in_log = self.db.get("select 1 from log where task_id=? and who='owner' and (trim(text)=? or instr(text,?)>0) limit 1", args!(existing_id, qt, qt)).is_some();
            if !dup_in_quote && !dup_in_log {
                self.log(agent_id, existing_id, 0, "owner", qt);
                self.bump();
            }
        }
        Some(existing_id)
    }
}
