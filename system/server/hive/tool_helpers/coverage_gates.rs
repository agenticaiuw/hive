//! Population-coverage and audit/cleanup recommendation waiting gates.
use super::super::Hive;

impl Hive {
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
        Self::check_audit_recommendation_waiting_gate_with_policy(title, quote, outcome, has_follow_up_options, Self::personal_gates_enabled())
    }

    pub(crate) fn check_audit_recommendation_waiting_gate_with_policy(title: &str, quote: &str, outcome: &str, has_follow_up_options: bool, personal: bool) -> Result<(), String> {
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
        let has_unactioned = personal && ["remaining follow-up", "remaining follow up", "remaining gap", "remaining item", "unactioned", "not yet implemented", "does not exist yet", "not yet tracked", "still missing", "still unfixed", "left open"].iter().any(|p| vis_low.contains(p)); if !is_read_only && !has_unactioned && EXECUTED_IN.iter().any(|p| vis_low.contains(p)) { return Ok(()); }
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
        if !personal || outcome.contains("hive://task/") { return Ok(()); } if has_unactioned { return Err("Diagnose/fix follow-up gate: outcome mentions remaining unactioned items or gaps without asking the owner what to do next or linking tracked follow-up tasks. Pause with `end_tasks(..., status=\"waiting_for_owner\", why=..., need=..., options=[...])` (including a \"Not now\" option), attach `follow_up={question, options}`, or register explicit tasks via `add_tasks` and link `hive://task/<id>`.".into()); }
        const SEC_HDRS: &[&str] = &["recommendations", "recommendation", "recommended fixes", "recommended changes", "recommended actions", "recommended next steps", "proposed fixes", "proposed changes", "proposed plan", "proposed next steps", "proposals", "next steps", "suggested fixes", "suggested changes", "suggested next steps", "action items", "follow-up actions", "followup actions", "follow up actions", "concrete gaps", "actionable gaps", "gaps found", "known gaps", "remaining gaps", "concrete options", "simplification options", "concrete simplification options"];
        let (mut in_fence, mut in_rec) = (false, false);
        for line in outcome.lines() {
            let t = line.trim();
            if t.starts_with("```") { in_fence = !in_fence; continue; }
            if in_fence { continue; }
            let h = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("• ")).unwrap_or(t).trim_start();
            let clean = h.trim_start_matches(|c: char| matches!(c, '#' | '*' | '_' | '>' | ' ' | '\t')).trim_end_matches(|c: char| matches!(c, '*' | '_' | ':' | ' ' | '\t')).to_ascii_lowercase();
            let hdr_like = h.starts_with('#') || h.starts_with("**") || h.ends_with(':') || h.ends_with(":**") || h.ends_with(":__") || (h.starts_with("__") && h.ends_with("__"));
            if hdr_like && SEC_HDRS.iter().any(|h| clean == *h || clean.starts_with(&format!("{h} ")) || clean.contains(&format!(" {h}"))) { in_rec = true; continue; }
            if in_rec {
                if t.starts_with('#') { in_rec = false; continue; }
                let low_l = t.trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | ' ' | '\t' | '0'..='9' | '.' | ')')).to_ascii_lowercase();
                if !low_l.is_empty() && !matches!(low_l.as_str(), "none" | "none." | "n/a" | "n/a." | "nothing" | "nothing.") {
                    return Err("Audit/recommendation gate: outcome identifies actionable gaps, options, or unimplemented next steps without asking the owner whether to act. Pause in Waiting on you (`end_tasks(..., status=\"waiting_for_owner\", why=..., need=..., options=[...])` or `ask_owner`, including a low-pressure \"Not now — keep report\" option) or attach `follow_up={question, options}` on `end_tasks(done=true)`, link tracked execution tasks (`hive://task/<id>`) created via `add_tasks`, or explicitly state `fixed in ...` / `no action required` if no work remains.".into());
                }
            }
        }
        Ok(())
    }
}
