//! Structural + lightweight semantic tangible-deliverable gate for task completion.
//! Combines pure structural verification (`outcome_verifiers`) with a fast read-only
//! semantic verifier model for ambiguous flat-prose summaries (zero hardcoded English phrase lists).

use super::{runner, Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

const DELIVERABLE_SEMANTIC_PROMPT: &str = "Read-only task outcome quality verifier. NEVER call tools or modify files. Given a task title, owner request, and the agent's visible outcome above `<details>`, judge whether the outcome gives the human owner something concrete and inspectable to view (e.g. direct factual answer, concrete root cause and behavior change, measurable result, or specific before/after examples) rather than a hollow abstract engineering status line (e.g. claiming work was built/compiled/refactored/shipped or tests passed without showing concrete output or examples). Also reject diagnosis-only closures to slow/broken/misbehaving investigations unless a concrete fix was implemented/verified, a tracked `hive://task/` follow-up was registered, no bug was confirmed, or the owner explicitly requested diagnosis-only (risky/irreversible fixes should pause with `waiting_for_owner` options instead). Approve concise answers to simple questions or trivial 1-step actions. Return strict JSON {\"tangible\": boolean, \"reason\": string, \"suggestion\": string}.";

fn ascii_words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect()
}
fn is_report_only_request(low: &str, words: &[&str]) -> bool {
    low.contains("read-only") || low.contains("readonly")
        || words.windows(2).any(|w| w[1] == "only" && (w[0].starts_with("diagnos") || matches!(w[0], "report" | "explain")))
        || words.windows(3).any(|w| (matches!(w[0], "dont" | "without") || (w[0] == "do" && w[1] == "not") || (w[0] == "don" && w[1] == "t")) && matches!(w[w.len() - 1], "fix" | "fixing" | "edit" | "edits"))
        || words.windows(2).any(|w| matches!(w[0], "dont" | "without" | "before") && matches!(w[1], "fix" | "fixing" | "edit" | "edits"))
}
fn is_problem_investigation(low: &str, words: &[&str]) -> bool {
    let has_diag = low.contains("root cause")
        || words.iter().any(|w| w.starts_with("diagnos") || w.starts_with("investigat") || w.starts_with("troubleshoot"))
        || words.windows(2).any(|w| (w[0] == "why" && matches!(w[1], "is" | "are" | "does" | "did" | "was" | "isn" | "aren" | "won" | "can")) || (matches!(w[0], "check" | "debug" | "find") && w[1] == "why"));
    let has_symptom = low.contains("not working") || low.contains("doesn't work") || low.contains("didn't work")
        || words.iter().any(|w| {
            w.starts_with("slow") || w.starts_with("broke") || w.starts_with("misbehav") || w.starts_with("fail")
                || w.starts_with("crash") || w.starts_with("hang") || w.starts_with("stuck") || w.starts_with("freez")
                || w.starts_with("leak") || w.starts_with("error") || w.starts_with("timeout") || w.starts_with("regress")
                || matches!(*w, "bug" | "lag" | "latency" | "stall" | "deadlock" | "bloat")
        });
    has_diag && has_symptom
}
fn has_explicit_no_bug(words: &[&str]) -> bool {
    words.windows(2).any(|w| (matches!(w[0], "no" | "not") && matches!(w[1], "bug" | "defect" | "regression")) || (w[0] == "already" && matches!(w[1], "fixed" | "resolved")))
        || words.windows(3).any(|w| {
            (w[0] == "no" && matches!(w[1], "issue" | "problem" | "fix" | "changes" | "action") && matches!(w[2], "found" | "needed" | "required"))
                || (matches!(w[0], "working" | "works" | "behaving") && w[1] == "as" && matches!(w[2], "expected" | "intended"))
                || (matches!(w[0], "cannot" | "could") && w[2] == "reproduce")
        })
}
fn has_concrete_fix_evidence(out_low: &str, words: &[&str]) -> bool {
    if out_low.contains("```diff") || out_low.contains("\n@@ -") || out_low.contains("\n+++ b/") { return true; }
    let has_artifact = out_low.contains('`') || out_low.contains("->") || out_low.contains('→')
        || [".rs", ".ts", ".js", ".svelte", ".swift", ".py", ".sql", ".css", ".html"].iter().any(|ext| out_low.contains(ext))
        || words.iter().any(|w| matches!(*w, "verified" | "passed" | "tests" | "commit"));
    let is_blocker = |w: &str| matches!(w, "not" | "never" | "yet" | "be" | "been" | "should" | "could" | "would" | "will" | "to" | "recommended" | "suggested" | "proposed");
    for (idx, &w) in words.iter().enumerate() {
        let direct = matches!(w, "fixed" | "patched" | "implemented" | "resolved" | "remediated" | "reverted");
        let edit = has_artifact && matches!(w, "updated" | "edited" | "modified" | "added" | "removed" | "replaced" | "rebuilt" | "restarted");
        if !direct && !edit { continue; }
        let blocked = (idx > 0 && is_blocker(words[idx - 1])) || (idx > 1 && matches!(words[idx - 1], "be" | "been" | "the" | "a") && is_blocker(words[idx - 2]));
        if !blocked { return true; }
    }
    false
}
pub(crate) fn check_diagnosis_follow_through(title: &str, quote: &str, outcome: &str, outcome_diff: &str) -> Option<String> {
    let task_low = format!("{title} {quote}").to_ascii_lowercase();
    let task_words = ascii_words(&task_low);
    if is_report_only_request(&task_low, &task_words) || !is_problem_investigation(&task_low, &task_words) { return None; }
    if !outcome_diff.trim().is_empty() || outcome.contains("hive://task/") { return None; }
    let out_low = outcome.to_ascii_lowercase();
    let out_words = ascii_words(&out_low);
    if has_explicit_no_bug(&out_words) || has_concrete_fix_evidence(&out_low, &out_words) { return None; }
    Some("Diagnosis-only closure rejected: when investigating why something is slow, broken, or misbehaving, follow through and implement/verify the actual fix (with concrete changes or `outcome_diff`), link a tracked follow-up (`hive://task/<id>`), explicitly confirm no bug exists, or pause with `status=\"waiting_for_owner\"` and clickable `options[]` if the fix is risky or irreversible.".into())
}

pub(crate) fn parse_semantic_deliverable_verdict(v: &Value) -> Result<(), String> {
    let tangible = v["tangible"]
        .as_bool()
        .ok_or_else(|| "semantic outcome verifier omitted boolean `tangible`".to_string())?;
    if tangible {
        return Ok(());
    }
    let reason = s(&v["reason"]).trim().to_string();
    let suggestion = s(&v["suggestion"]).trim().to_string();
    let why = if reason.is_empty() {
        "Outcome is an abstract status summary with nothing concrete for the owner to view.".to_string()
    } else {
        reason
    };
    let hint = if suggestion.is_empty() {
        "Render concrete viewable deliverables directly above `<details>` (e.g. before/after examples, a comparison table, live output/code snippet, screenshot/visual, or `outcome_html`/`outcome_diff`).".to_string()
    } else {
        suggestion
    };
    Err(format!("{why} {hint}"))
}

impl Hive {
    pub(crate) fn check_tangible_deliverable_gate(
        &self,
        agent: i64,
        task: i64,
        title: &str,
        quote: &str,
        outcome: &str,
        outcome_html: &str,
        outcome_diff: &str,
        controls_json: &str,
    ) -> Result<(), String> {
        if let Some(err) = hive_protocol::rules::verifiers::check_tangible_outcome_structure(
            title,
            quote,
            outcome,
            outcome_html,
            outcome_diff,
            controls_json,
        ) {
            return Err(err);
        }
        if let Some(err) = check_diagnosis_follow_through(title, quote, outcome, outcome_diff) { return Err(err); }
        if !hive_protocol::rules::verifiers::outcome_needs_semantic_deliverable_check(
            title,
            quote,
            outcome,
            outcome_html,
            outcome_diff,
            controls_json,
        ) {
            return Ok(());
        }
        self.verify_outcome_deliverable_semantically(agent, task, title, quote, outcome)
    }

    fn verify_outcome_deliverable_semantically(
        &self,
        agent: i64,
        task: i64,
        title: &str,
        quote: &str,
        outcome: &str,
    ) -> Result<(), String> {
        if self.is_stub() {
            return Ok(());
        }
        let cur = self.engine_name();
        let engines: Vec<super::Engine> = self
            .verifier_candidate_providers(cur)
            .into_iter()
            .filter_map(|p| self.resolve_engine(p).ok())
            .collect();
        if engines.is_empty() {
            return Ok(());
        }
        let schema = json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["tangible", "reason", "suggestion"],
            "properties": {
                "tangible": { "type": "boolean" },
                "reason": { "type": "string" },
                "suggestion": { "type": "string" }
            }
        });
        let input = format!(
            "Task title: {}\nOwner request: {}\nVisible outcome:\n{}",
            short(title.trim(), 240),
            short(quote.trim(), 500),
            short(outcome.trim(), 1200)
        );
        let cwd = self.state.as_path();
        let mut last_err = String::new();
        for eng in &engines {
            let eid = Self::engine_id(eng);
            let Ok(selection) = super::model_routing::select_fast_verifier_model(self, eng, "low") else { continue };
            let sel = (selection.0.as_str(), selection.1.as_str());
            match runner::plan(
                eng,
                cwd,
                &self.state,
                runner::PlanOpts {
                    prompt: DELIVERABLE_SEMANTIC_PROMPT,
                    schema: &schema,
                    input: &input,
                    mcp_url: None,
                    selection: sel,
                    timeout_secs: 20,
                    read_only: true,
                },
            ) {
                Ok((v, _)) => {
                    super::router::record_provider_healthy(self, eid);
                    match parse_semantic_deliverable_verdict(&v) {
                        Ok(()) => {
                            self.log(agent, task, 0, "check", "pass: outcome-deliverable");
                            return Ok(());
                        }
                        Err(msg) => {
                            self.log(agent, task, 0, "check", &format!("fail: outcome-deliverable: {}", short(&msg, 220)));
                            return Err(msg);
                        }
                    }
                }
                Err(err) => {
                    super::router::record_provider_failure(self, eid, &err);
                    last_err = format!("{eid}: {err}");
                }
            }
        }
        // Fail open when semantic providers are unavailable/rate-limited so structural gates remain deterministic without deadlocking closures.
        if !last_err.is_empty() {
            self.log(agent, task, 0, "check", &format!("warn: outcome-deliverable skipped ({})", short(&last_err, 160)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_verdict_parser_enforces_actionable_rejection_and_accepts_tangible() {
        assert!(parse_semantic_deliverable_verdict(&json!({
            "tangible": true,
            "reason": "Shows concrete before/after examples.",
            "suggestion": ""
        }))
        .is_ok());
        let err = parse_semantic_deliverable_verdict(&json!({
            "tangible": false,
            "reason": "Only states that rules were compiled and CI passed without showing any rule example.",
            "suggestion": "Add a before/after table showing 2-3 compiled rules and what they now block."
        }))
        .unwrap_err();
        assert!(err.contains("without showing any rule example") && err.contains("before/after table"), "got: {err}");
        let fallback = parse_semantic_deliverable_verdict(&json!({
            "tangible": false,
            "reason": "",
            "suggestion": ""
        }))
        .unwrap_err();
        assert!(fallback.contains("above `<details>`"), "got: {fallback}");
    }

    #[test]
    fn diagnosis_follow_through_rejects_diagnosis_only_and_accepts_fixes_or_tracking() {
        for (t, q, out) in [("Diagnose slow checkout", "Why is checkout so slow?", "- Root cause: `load_cart()` runs 40 SQL queries.\n- Recommended fix: batch via `IN (...)`."), ("Investigate broken sidebar", "Check why the sidebar is broken", "Found cause: missing null guard in `sidebar.svelte`. Options: (A) fallback array, (B) skip empty."), ("Why is sync misbehaving?", "Investigate why sync keeps failing", "Root cause: stale cursor token causes 409. Not fixed yet; could be fixed by resetting cursor.")] {
            let err = check_diagnosis_follow_through(t, q, out, "").expect("must reject diagnosis-only");
            assert!(err.contains("Diagnosis-only closure rejected") && err.contains("waiting_for_owner"));
        }
        for (t, q, out, diff) in [
            ("Diagnose slow checkout", "Why is checkout slow?", "Fixed in `cart.rs` by batching SQL — dropped from 3.2s -> 45ms; `cargo test` passed.", ""),
            ("Investigate broken sidebar", "Why is sidebar broken?", "Root cause: missing null guard.", "--- a/s.svelte\n+++ b/s.svelte\n@@ -1 +1 @@\n-a\n+b"),
            ("Diagnose memory leak", "Why is memory leaking?", "Unbounded cache in `cache.rs`. Tracked in [Bound cache](hive://task/512).", ""),
            ("Investigate slow sync", "Check why sync is slow", "Measured 20 runs: median 72ms, 0 errors. No bug found — working as expected.", ""),
            ("Diagnose slow checkout", "Why is checkout slow? Diagnosis only, do not edit files.", "Root cause: N+1 query in `load_cart()`.", ""),
            ("Investigate OAuth providers", "Why did we choose PKCE?", "PKCE avoids embedding static client secrets.", ""),
        ] { assert!(check_diagnosis_follow_through(t, q, out, diff).is_none(), "false positive on {t}"); }
        let hive = Hive::new(crate::db::Db::open(":memory:"), std::env::temp_dir(), None, super::super::Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let err = hive.check_tangible_deliverable_gate(1, 10, "Diagnose slow boot", "Why is startup slow?", "- Root cause: full table scan in `init()`.\n- Suggested fix: add index.", "", "", "").unwrap_err();
        assert!(err.contains("Diagnosis-only closure rejected"), "got: {err}");
    }
}
