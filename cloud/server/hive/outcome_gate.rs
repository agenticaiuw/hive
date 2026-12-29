//! Structural + lightweight semantic tangible-deliverable gate for task completion.
//! Combines pure structural verification (`outcome_verifiers`) with a fast read-only
//! semantic verifier model for ambiguous flat-prose summaries (zero hardcoded English phrase lists).

use super::{runner, Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

const DELIVERABLE_SEMANTIC_PROMPT: &str = "Read-only task outcome quality verifier. NEVER call tools or modify files. Given a task title, owner request, and the agent's visible outcome above `<details>`, judge whether the outcome gives the human owner something concrete and inspectable to view (e.g. direct factual answer, concrete root cause and behavior change, measurable result, or specific before/after examples) rather than a hollow abstract engineering status line (e.g. claiming work was built/compiled/refactored/shipped or tests passed without showing concrete output or examples). Approve concise answers to simple questions or trivial 1-step actions. Return strict JSON {\"tangible\": boolean, \"reason\": string, \"suggestion\": string}.";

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
            let prefer_fast = eid == "antigravity"
                && self
                    .provider_models("antigravity")
                    .iter()
                    .any(|m| m.to_ascii_lowercase().contains("helium"));
            let selection = if prefer_fast {
                self.resolve_worker_selection(eng, "gemini-helium", "low")
                    .or_else(|_| self.catalog_default(eid))
            } else {
                self.catalog_default(eid)
            };
            let Ok(selection) = selection else { continue };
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
}
