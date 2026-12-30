//! Live-catalog model resolution and runtime model/effort awareness for agents spawning subagents.
//! Follows the Bitter Lesson: driven entirely by each provider's live discovered model catalog,
//! with zero hardcoded stale model tables.

mod adaptive;
mod catalog_match;
mod guidance;
mod quota_buckets;
mod rollover;
mod tier_classify;
mod verifier_stepup;
#[cfg(test)]
mod tests_adaptive;
#[cfg(test)]
mod tests_catalog;

pub use adaptive::{is_fast_tier_model, pick_fast_catalog_model, select_adaptive_route};
pub(crate) use adaptive::resolve_direct_runtime;
pub use catalog_match::{extract_inline_effort, match_catalog_model};
pub(crate) use catalog_match::canonicalize_display_model;
pub use guidance::{build_quota_and_scorecard_summary, build_runtime_model_guidance};
pub(crate) use guidance::{apply_origin_runtime, validate_subagent_runtime};
pub(crate) use quota_buckets::{bucket_matches_antigravity_model, is_third_party_quota_bucket};
pub use rollover::{
    build_rollover_handoff_prompt, capture_rollover_handoff_state, default_context_window_tokens,
    evaluate_context_rollover, rollover_ratio_pct, rollover_token_threshold,
    should_rollover_context, RolloverDecision, RolloverHandoffState, DEFAULT_CONTEXT_WINDOW_TOKENS,
    EARLY_ROLLOVER_LONG_TURNS, EARLY_ROLLOVER_MID_TURNS, EARLY_ROLLOVER_RATIO_BASE_PCT,
    EARLY_ROLLOVER_RATIO_LONG_PCT, EARLY_ROLLOVER_RATIO_MID_PCT, EARLY_ROLLOVER_TOKEN_CEILING,
};
pub use tier_classify::{
    classify_routing_tier, is_bulk_scrape_intent, AdaptiveRoute, RoutingTier,
};
pub(crate) use verifier_stepup::{
    escalate_subagent_on_double_rejection, provider_has_available_verifier_model,
    reconfigure_subagent, select_fast_verifier_model,
};
