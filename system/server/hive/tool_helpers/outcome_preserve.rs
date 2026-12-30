//! Outcome preservation and semantic re-pause detection for checklist tasks.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::collections::HashSet;

impl Hive {
    pub(in crate::hive) fn has_answered_clarify(&self, tid: i64) -> bool {
        let scope = format!("task:{tid}");
        self.db.get("select 1 from objects where kind='clarification_trajectory' and scope=?1 and status='resolved' and (coalesce(json_extract(data_json,'$.answered_at'),0)>0 or coalesce(json_extract(data_json,'$.resolved_reason'),'') in ('owner_reply','answered','owner_progress','owner_complete')) limit 1", args!(scope.clone())).is_some()
            || (self.db.get("select 1 from objects where kind='clarification_trajectory' and scope=?1 limit 1", args!(scope)).is_some()
                && self.db.get("select 1 from log where task_id=?1 and (who='owner' or who like 'owner %') limit 1", args!(tid)).is_some())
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

    pub(in crate::hive) fn outcome_content_tokens(text: &str) -> HashSet<String> {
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
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn should_preserve_existing_outcome(&self, agent: i64, tid: i64, row: &Value, item: &Value, out: &str, out_html: &str, out_diff: &str, controls_json: &str) -> (bool, bool) {
        let (old_out, old_html, old_diff, old_ctrl) = (s(&row["outcome"]), s(&row["outcome_html"]), s(&row["outcome_diff"]), s(&row["controls_json"]));
        let existing_at = row["at"].as_i64().unwrap_or(0);
        let has_existing = !old_out.trim().is_empty() || !old_html.trim().is_empty() || !old_diff.trim().is_empty() || !old_ctrl.trim().is_empty();
        if !has_existing { return (false, false); }
        let keep_req = item["keep_outcome"] == true;
        let caller_empty = out.trim().is_empty() && out_html.trim().is_empty() && out_diff.trim().is_empty() && controls_json.is_empty();
        let explicit_keep = keep_req || caller_empty;
        let identical = out.trim() == old_out.trim() && out_html.trim() == old_html.trim() && out_diff.trim() == old_diff.trim() && (controls_json.is_empty() || controls_json == old_ctrl);
        let owner_engaged = self.task_owner_engaged(agent, tid, row);
        let has_followup = self.db.get("select 1 from tasks where agent_id=?1 and id>?2 and mode in ('checklist','external') and status!='dropped' and (coalesce(follows_up_id,0)=?2 or at>?3) limit 1", args!(agent, tid, existing_at)).is_some();
        let no_new_rich = (out_html.trim().is_empty() || out_html.trim() == old_html.trim()) && (out_diff.trim().is_empty() || out_diff.trim() == old_diff.trim()) && (controls_json.is_empty() || controls_json == old_ctrl) && !Self::outcome_introduces_new_refs(&old_out, out);
        let preserve = explicit_keep || identical || (no_new_rich && (owner_engaged || has_followup) && Self::is_housekeeping_recap_closure(&old_out, out, has_followup));
        (preserve, owner_engaged || has_followup)
    }

    /// True when re-pausing an already-paused (`needs`) or already-read (`reviewed_at > 0`) task with semantically equivalent blocker/outcome (>=60% overlap, same options/fields, no new rich refs).
    #[allow(clippy::too_many_arguments)]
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
        let eq60 = |a: &str, b: &str| {
            let (at, bt) = (a.trim(), b.trim());
            if bt.is_empty() || at == bt { return true; }
            if at.is_empty() { return false; }
            let (ta, tb) = (toks(at), toks(bt));
            let d = ta.len().max(tb.len());
            tb.is_empty() || (d > 0 && ta.intersection(&tb).count() * 100 >= d * 60)
        };
        let (ob, nb) = (format!("{} {}", ow.trim(), on.trim()), format!("{} {}", why.trim(), need.trim()));
        (if ob.trim().is_empty() && nb.trim().is_empty() { already_paused } else { eq60(&ob, &nb) }) && (out.trim().is_empty() || eq60(&oo, out))
    }
}
