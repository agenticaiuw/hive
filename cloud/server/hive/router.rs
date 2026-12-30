//! Deterministic provider health, model-bucket quota cooldown, expired-subscription detection,
//! 14-day empirical scorecard, and healthy failover routing.
mod error_classify;
mod failover;
mod health;
mod quota_scorecard;
mod retry_parse;
#[cfg(test)]
mod tests;

pub use error_classify::{
    classify_provider_error, is_antigravity_third_party_model, is_third_party_quota_error,
    ModelQuotaState, ModelScorecard, ProviderErrorKind,
};
pub use failover::{
    pick_best_failover_target, pick_best_failover_target_for_task, pick_healthy_failover,
};
pub use health::{
    health_map, is_provider_available, provider_health, recent_db_quota_drops,
    record_model_failure, record_provider_failure, record_provider_healthy,
};
pub use quota_scorecard::{
    empirical_model_scorecard_14d, is_model_available, model_quota_status, quarantined_models_7d,
};
pub use retry_parse::{
    format_reset_duration, parse_retry_after_ms_at, parse_retry_after_until_ms,
};
