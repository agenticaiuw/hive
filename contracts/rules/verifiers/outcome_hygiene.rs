use super::deferred_work::cites_task_id;
use super::intent_alignment::strip_attachment_wrappers;

pub fn strip_markdown_code(text: &str) -> String {
    let (mut out, mut fence) = (String::with_capacity(text.len()), None::<char>);
    for raw in text.lines() {
        let t = raw.trim_start();
        if let Some(fc) = fence { if t.starts_with(fc) && t.chars().take_while(|&c| c == fc).count() >= 3 { fence = None; } out.push('\n'); continue; }
        if let Some((fc, rest)) = t.strip_prefix("```").map(|r| ('`', r)).or_else(|| t.strip_prefix("~~~").map(|r| ('~', r))) { if !rest.contains(if fc == '`' { "```" } else { "~~~" }) { fence = Some(fc); } out.push('\n'); continue; }
        let line = if let Some(p) = raw.find("```") { if raw.matches("```").count() % 2 == 1 { fence = Some('`'); } &raw[..p] } else { raw };
        let mut tick = false; for ch in line.chars() { if ch == '`' { tick = !tick; out.push(' '); } else if !tick { out.push(ch); } } out.push('\n');
    }
    out
}

pub(super) fn find_tag_ci(hay: &str, low: &str, mut pos: usize, tag: &str) -> Option<(usize, usize)> {
    while let Some(rel) = low[pos..].find(tag) {
        let (start, after) = (pos + rel, pos + rel + tag.len());
        if low.as_bytes().get(after).is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')) { return hay[after..].find('>').map(|e| (start, after + e + 1)); }
        pos = after;
    }
    None
}

fn md_image_end(s: &str, at: usize) -> Option<usize> {
    let cb = s[at + 2..].find("](").filter(|&c| !s[at + 2..at + 2 + c].contains('\n'))?;
    let u = at + 2 + cb + 2; let cp = s[u..].find(')')?;
    let tgt = &s[u..u + cp]; (!tgt.trim().is_empty() && !tgt.contains('\n')).then_some(u + cp + 1)
}

pub(super) fn contains_embedded_image(s: &str) -> bool {
    let (low, mut p, mut m) = (s.to_ascii_lowercase(), 0usize, 0usize);
    while let Some(rel) = low[p..].find("<img") { let a = p + rel + 4; if low.as_bytes().get(a).is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>')) { return true; } p = a; }
    while let Some(rel) = s[m..].find("![") { if md_image_end(s, m + rel).is_some() { return true; } m += rel + 2; }
    false
}

fn prose_word_count(s: &str) -> usize {
    let (mut out, mut i, b) = (String::with_capacity(s.len()), 0usize, s.as_bytes());
    while i < b.len() {
        if b[i] == b'!' && b.get(i + 1) == Some(&b'[') { if let Some(e) = md_image_end(s, i) { out.push(' '); i = e; continue; } }
        if b[i] == b'<' { if let Some(end) = s[i + 1..].find('>') { out.push(' '); i += end + 2; continue; } }
        let ch = s[i..].chars().next().unwrap(); out.push(ch); i += ch.len_utf8();
    }
    out.split_whitespace().filter(|t| !t.trim_matches(|c: char| !c.is_alphanumeric()).is_empty() && !t.starts_with("http://") && !t.starts_with("https://") && !t.starts_with("/api/files/")).count()
}

pub(super) fn contains_word_phrase(hay: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(rel) = hay[from..].find(phrase) {
        let (start, end) = (from + rel, from + rel + phrase.len());
        let left_ok = start == 0 || !hay.as_bytes()[start - 1].is_ascii_alphanumeric();
        let right_ok = end == hay.len() || !hay.as_bytes()[end].is_ascii_alphanumeric();
        if left_ok && right_ok { return true; }
        from = start + 1;
    }
    false
}

fn has_causal_explanation(visible_low: &str) -> bool {
    const CAUSAL: &[&str] = &[
        "because", "due to", "caused by", "root cause:", "root cause is", "root cause was",
        "reason:", "happened because", "occurred because", "triggered by", "stems from",
        "stemmed from", "resulted from", "since ", "as a result of", "lack of", "lacked ",
        "had no ", "was missing", "were missing", "never checked", "never validated",
        "did not check", "didn't check", "failed to", "wasn't ", "weren't ", "skipped ",
        "ignored ", "matched ", "falsely ", "overwrote", "double-counted", "instead of",
        "only checked", "without checking", "without stripping", "grace period", "lag",
        "race condition", "deadlock", "timeout", "mismatch", "truncated", "overflow",
        "stale ", "leak", "unbounded", "missing ", "never stripped", "was counting",
        "counted ", "blocked ", "rejected ", "instructed ", "told agents", "prompted ",
    ];
    CAUSAL.iter().any(|c| visible_low.contains(c))
}

fn is_vague_details_stub(above_low: &str, above_words: usize) -> bool {
    if above_words == 0 { return true; }
    const POINTERS: &[&str] = &[
        "see details", "details below", "see below", "expand details", "in the details",
        "in details below", "full answer below", "full explanation below", "summary below",
        "expanded below", "root cause below",
    ];
    if above_words < 25 && POINTERS.iter().any(|p| above_low.contains(p)) { return true; }
    if above_words >= 12 { return false; }
    const STUB: &[&str] = &[
        "all", "applied", "audited", "checked", "clean", "cleanly", "complete", "completed",
        "details", "diagnosed", "done", "enforced", "explained", "finished", "fixed", "found",
        "guarded", "handled", "implemented", "investigated", "issue", "issues", "it", "resolved",
        "reviewed", "root", "cause", "see", "summary", "task", "the", "this", "updated", "verified",
        "and", "for", "of", "in", "below", "above", "now", "are", "is", "was", "been",
    ];
    let toks: Vec<&str> = above_low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    !toks.is_empty() && toks.iter().all(|w| STUB.contains(w))
}

/// Rejects hollow pointer/stub outcomes like `"submitted via end_turn"` or `"recorded in end_turn"`.
pub fn is_hollow_meta_stub(outcome: &str) -> bool {
    let clean = strip_markdown_code(outcome); let low = clean.to_ascii_lowercase();
    let trimmed = low.trim().trim_end_matches(['.', '!', ' ', '\t']); let words = prose_word_count(&clean);
    if words <= 14 && (contains_word_phrase(&low, "end_turn") || contains_word_phrase(&low, "end_tasks"))
        && ["submitted", "recorded", "saved", "logged", "posted", "sent", "delivered", "passed", "completed", "via", "in", "above", "below", "see", "done"].iter().any(|k| contains_word_phrase(&low, k)) { return true; }
    words <= 8 && !clean.contains("```") && !low.contains("/api/files/") && !low.contains("http")
        && matches!(trimmed, "see above" | "see below" | "see outcome" | "see details" | "details below" | "delivered above" | "submitted above" | "recorded above" | "done above" | "completed above")
}

/// True when `title`/`quote` asks for a research, audit, analysis, investigation, report, or recommendation.
pub fn is_research_or_audit_task(title: &str, quote: &str) -> bool {
    let raw_q = strip_markdown_code(&strip_attachment_wrappers(quote));
    let qlines: String = raw_q.lines().filter(|l| !["rules (", "- r", "context:", "project summary:", "subagent tracking"].iter().any(|p| l.trim().to_ascii_lowercase().starts_with(p))).collect::<Vec<_>>().join(" ");
    let check = |s: &str| {
        let low = s.to_ascii_lowercase();
        let ws: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        ws.iter().enumerate().any(|(i, &w)| {
            let (next, prev) = (ws.get(i + 1).copied().unwrap_or(""), i.checked_sub(1).and_then(|k| ws.get(k)).copied().unwrap_or(""));
            match w {
                "research" | "audit" | "analyze" | "analyse" | "investigate" | "recommend" | "recommendation" | "recommendations" | "propose" | "proposal" | "proposals" | "evaluate" | "assess" | "survey" => !matches!(next, "log" | "logs" | "table" | "schema" | "endpoint" | "tab" | "view") && !matches!(prev, "fix" | "fixing"),
                "report" => matches!(next, "on" | "about" | "findings" | "results") || matches!(prev, "audit" | "research" | "findings" | "status" | "write" | "generate"),
                _ => false,
            }
        })
    };
    let focused_quote = !qlines.contains(',') && qlines.split_whitespace().count() <= 14;
    check(title) || (focused_quote && check(&qlines))
}

/// Rejects research/audit/report outcomes that bury findings in `<details>` or omit linked follow-ups / fix confirmation.
pub fn check_research_outcome_actionability(title: &str, quote: &str, outcome: &str, has_db_followup: bool) -> Option<String> {
    if !is_research_or_audit_task(title, quote) { return None; }
    let clean = strip_markdown_code(outcome); let low = clean.to_ascii_lowercase();
    let vis = match find_tag_ci(&clean, &low, 0, "<details") { Some((i, _)) => &clean[..i], None => clean.as_str() };
    let (vis_low, vis_words) = (vis.to_ascii_lowercase(), prose_word_count(vis));
    if vis_words < 12 || is_vague_details_stub(&vis_low, vis_words) { return Some("Research/audit/report outcome must state substantive findings visibly outside `<details>` (>= 12 words) before closing Done.".into()); }
    const CONFIRM: &[&str] = &["no action required", "no action needed", "no follow-up", "no followup", "no further action", "no changes needed", "no changes required", "no fix needed", "nothing to change", "nothing to clean", "nothing to prune", "already fixed", "already resolved", "already implemented", "fixed in", "fixed by", "patched in", "resolved in", "implemented in", "removed in", "deleted in", "pruned in", "cleaned up in", "verified working", "works as intended", "no defect found", "no issues found"];
    if has_db_followup || cites_task_id(&clean) || CONFIRM.iter().any(|c| vis_low.contains(c)) { return None; }
    Some("Research/audit/recommendation outcome cannot end in an unlinked prose dead-end: when cleanup or implementation choices exist, ask the owner via `end_tasks(..., status=\"waiting_for_owner\", why=..., need=..., options=[...])` (`done=false, options=[...]`) or attach a non-blocking `follow_up={question, options}` decision card on `end_tasks(done=true)`; otherwise register follow-up task(s) via `add_tasks` and link `[Task title](hive://task/<id>)`, or explicitly confirm `fixed in ...` / `removed in ...` / `no action required` / `no follow-up needed`.".into())
}

/// Configurable word-cap thresholds for `<details>` outcome hygiene checks (`0` disables a cap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutcomeHygieneLimits {
    pub inverted_min_words: usize,
    pub max_above_details_words: usize,
}

impl Default for OutcomeHygieneLimits {
    fn default() -> Self { Self { inverted_min_words: 75, max_above_details_words: 120 } }
}

/// Rejects outcomes that hide screenshots/images/videos or primary answers/root causes inside `<details>`,
/// or invert `<details>` by putting a wall of prose above a shorter collapsed block.
pub fn check_outcome_hygiene(text: &str) -> Option<String> {
    check_outcome_hygiene_with_limits(text, OutcomeHygieneLimits::default())
}

/// Same as `check_outcome_hygiene` with configurable/opt-out word-cap thresholds (`0` disables a cap).
pub fn check_outcome_hygiene_with_limits(text: &str, limits: OutcomeHygieneLimits) -> Option<String> {
    if is_hollow_meta_stub(text) { return Some("Hollow meta-stub outcome rejected: write the verified findings, root cause, or concrete changes directly instead of a pointer like 'submitted via end_turn'.".into()); }
    let clean = strip_markdown_code(text); let low = clean.to_ascii_lowercase();
    let (first_open, _) = find_tag_ci(&clean, &low, 0, "<details")?;
    let (above, mut bodies, mut pos) = (&clean[..first_open], Vec::new(), first_open);
    while let Some((_, oe)) = find_tag_ci(&clean, &low, pos, "<details") {
        let (mut d, mut cur) = (1usize, oe);
        let be = loop { match (find_tag_ci(&clean, &low, cur, "<details"), find_tag_ci(&clean, &low, cur, "</details")) {
            (Some((os, o2)), Some((cs, _))) if os < cs => { d += 1; cur = o2; }
            (_, Some((cs, ce))) => { d -= 1; if d == 0 { pos = ce; break cs; } cur = ce; }
            _ => { pos = clean.len(); break clean.len(); }
        }};
        bodies.push(&clean[oe..be]);
    }
    if bodies.iter().any(|b| contains_embedded_image(b) || b.to_ascii_lowercase().contains("<video")) { return Some("Do not hide screenshots or images inside `<details>`: place screenshots (`![caption](/api/files/...)`), videos, and primary visuals directly visible above `<details>`.".into()); }
    let above_words = prose_word_count(above);
    let details_words: usize = bodies.iter().map(|b| {
        let (bl, mut s, mut p) = (b.to_ascii_lowercase(), String::with_capacity(b.len()), 0usize);
        while let Some((ss, se)) = find_tag_ci(b, &bl, p, "<summary") { s.push_str(&b[p..ss]); p = find_tag_ci(b, &bl, se, "</summary").map_or(se, |(_, ce)| ce); }
        s.push_str(&b[p..]); prose_word_count(&s)
    }).sum();
    let above_low = above.to_ascii_lowercase();
    let above_has_visual = contains_embedded_image(above) || above_low.contains("<video");
    if details_words >= 12 && !above_has_visual && is_vague_details_stub(&above_low, above_words) {
        return Some("Do not hide primary answers, root causes, or key takeaways inside `<details>`: state the direct answer, root cause, and key findings visibly at the top, and reserve `<details>` strictly for long secondary logs or reference dumps.".into());
    }
    const HIDDEN_PRIMARY: &[&str] = &[
        "root cause", "why it happened", "why this happened", "key findings", "key takeaways",
        "main answer", "primary answer", "answer:", "tl;dr", "tldr", "diagnosis:",
        "recommendation:", "verdict:", "conclusion:",
    ];
    let details_has_primary = bodies.iter().any(|b| {
        let bl = b.to_ascii_lowercase();
        HIDDEN_PRIMARY.iter().any(|k| bl.contains(k))
    });
    if details_has_primary && !above_has_visual && (above_words < 20 || !has_causal_explanation(&above_low)) {
        return Some("Do not hide primary answers, root causes, or key takeaways inside `<details>`: put the direct answer, root cause, and fix visibly at the top, and reserve `<details>` strictly for secondary logs or raw reference dumps.".into());
    }
    let too_inverted = limits.inverted_min_words > 0 && above_words >= limits.inverted_min_words && above_words > details_words;
    let too_long = limits.max_above_details_words > 0 && above_words > limits.max_above_details_words;
    (too_inverted || too_long).then(|| "Outcome is inverted: keep the top visible takeaway to 1-3 short scannable lines (no wall of prose above `<details>`), keep screenshots/visuals visible above `<details>`, and only use `<details>` for genuinely longer secondary technical reference (omit `<details>` when already brief).".into())
}

/// Checks outcome hygiene plus task-specific substance & research actionability guards.
pub fn check_outcome_hygiene_for_task_db(title: &str, quote: &str, outcome: &str, has_db_followup: bool) -> Option<String> {
    if let Some(err) = check_outcome_hygiene(outcome) { return Some(err); }
    let clean = strip_markdown_code(outcome); let low = clean.to_ascii_lowercase();
    let visible = match find_tag_ci(&clean, &low, 0, "<details") { Some((i, _)) => &clean[..i], None => clean.as_str() };
    let (vis_low, vis_words) = (visible.to_ascii_lowercase(), prose_word_count(visible));
    let spec_low = format!(" {} {} ", title.to_ascii_lowercase(), quote.to_ascii_lowercase());
    let is_why_or_diag = [" why ", "diagnose", "diagnosis", "root cause", "explain why", "explain how", "what caused", "investigate why", "figure out why", "trace why", "explain "].iter().any(|k| spec_low.contains(k));
    let is_fix_task = spec_low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "fix" | "fixed" | "fixing" | "bug" | "defect" | "debug" | "crash" | "broken"));
    let hollow_diag_claim = ["diagnosed ", "investigated ", "found the root cause", "identified the root cause", "traced the root cause", "explained "].iter().any(|p| vis_low.contains(p))
        && [" and enforced", " and fixed", " and added", " and updated", " and guarded", " and patched", " and resolved", " and implemented", " and cleaned", " cleanly", " successfully", " the issue", " the bug"].iter().any(|s| vis_low.contains(s));
    if hollow_diag_claim && vis_words < 28 && !has_causal_explanation(&vis_low) {
        return Some("Outcome states a hollow diagnosis/fix summary without the concrete root cause. State the specific cause/mechanism (e.g. `because ...` / `caused by ...` / `Root cause: ...`) and concrete fix visibly at the top.".into());
    }
    if is_why_or_diag && !has_causal_explanation(&vis_low) && !(vis_words >= 18 && (outcome.contains('`') || outcome.contains("->") || outcome.contains('→') || vis_low.contains("fix:") || vis_low.contains("cause:"))) {
        return Some("Diagnosis/explanation outcome is missing a concrete root cause or reason. Explain why it happened (e.g. `because ...` / `due to ...` / `Root cause: ...`) and what concrete fix or behavior applies visibly at the top.".into());
    }
    if is_fix_task && hollow_diag_claim && !has_causal_explanation(&vis_low) {
        return Some("Fix outcome claims a diagnosis without explaining the root cause. State what caused the defect (`because ...` / `Root cause: ...`) and the concrete fix visibly at the top.".into());
    }
    check_research_outcome_actionability(title, quote, outcome, has_db_followup)
}

pub fn check_outcome_hygiene_for_task(title: &str, quote: &str, outcome: &str) -> Option<String> { check_outcome_hygiene_for_task_db(title, quote, outcome, false) }

/// Rejects `done=true` outcomes that admit an unresolved secret, API key, env var, or manual dashboard setup step still required from the owner.
pub fn check_unmet_owner_prereq(text: &str) -> Option<String> {
    const CLI_CMDS: &[&str] = &["wrangler secret put", "fly secrets set", "flyctl secrets set", "vercel env add", "gh secret set", "heroku config:set", "railway variables set"];
    const NOUNS: &[&str] = &["secret", "api key", "api_key", "secret_key", "access_token", "client_secret", "signing key", "private key", "env var", "environment variable", "credential", "webhook secret", "dns record", "cname"];
    const UNMET: &[&str] = &[
        "not yet set", "not set yet", "not yet configured", "not configured yet", "not yet added", "not added yet",
        "still missing", "is missing", "are missing", "missing from", "until the secret", "until the key", "until secret",
        "until you add", "until you set", "until you configure", "until configured", "until added", "until set",
        "falling back to", "falls back to", "fallback until", "you need to add", "you must add", "you'll need to add",
        "you will need to add", "must be added", "must be set", "needs to be added", "needs to be set", "needs to be configured",
    ];
    const RESOLVED: &[&str] = &[
        "already set", "already added", "already configured", "now set", "now configured", "verified live",
        "after owner added", "after you added", "added by owner", "blocks done", "rejects done", "prevents agents",
        "verifier", "regression test", "unit test", "completion gate",
    ];
    let raw_low = text.to_ascii_lowercase();
    for seg in raw_low.split(['\n', ';']).flat_map(|l| l.split(". ")) {
        let s = seg.trim();
        if s.is_empty() || RESOLVED.iter().any(|r| s.contains(r)) { continue; }
        if let Some(cmd) = CLI_CMDS.iter().find(|c| s.contains(**c)) {
            if !["ran ", "executed ", "completed ", "tested "].iter().any(|p| s.contains(p)) {
                return Some(format!("Unresolved owner setup prerequisite (`{cmd}`) detected in a `done=true` outcome: never silently ship behind a fallback or bury a required key/secret inside a Done card — either pause with `done=false` (`why`, `need`, exact dashboard/CLI steps) or create an explicit `assignee=\"owner\"` task via `add_tasks` first and state the exact required action at the top of your reply."));
            }
        }
        if let (Some(noun), Some(cue)) = (NOUNS.iter().find(|n| s.contains(**n)), UNMET.iter().find(|u| s.contains(**u))) {
            return Some(format!("Unresolved owner prerequisite (`{noun}` / `{cue}`) detected in a `done=true` outcome: never close as `done=true` while a required key, secret, or env setup is still missing — either pause with `done=false` (`why`, `need`, exact dashboard/CLI steps) or create an explicit `assignee=\"owner\"` task via `add_tasks` first and state the exact required action at the top of your reply."));
        }
    }
    None
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn outcome_hygiene_limits_support_custom_and_opt_out_thresholds() {
        let inverted = format!("{}<details><summary>Log</summary>ok</details>", "word ".repeat(85));
        assert!(check_outcome_hygiene(&inverted).is_some());
        assert!(check_outcome_hygiene_with_limits(&inverted, OutcomeHygieneLimits { inverted_min_words: 0, max_above_details_words: 0 }).is_none());
        assert!(check_outcome_hygiene_with_limits(&inverted, OutcomeHygieneLimits { inverted_min_words: 100, max_above_details_words: 120 }).is_none());
    }
}
