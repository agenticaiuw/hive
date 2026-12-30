//! Provider error classification, quota-state enums, and 14-day model scorecard struct.
use super::retry_parse::parse_retry_after_ms_at;
use crate::db::now;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderErrorKind {
    Cooldown(i64),
    Expired,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelQuotaState {
    Healthy { remaining_pct: Option<i64> },
    LowQuota { remaining_pct: i64, reset_hint: String },
    Exhausted { reason: String, reset_hint: String },
}

#[derive(Debug, Clone, Default)]
pub struct ModelScorecard {
    pub done_n: i64,
    pub fail_n: i64,
    pub quota_err_n: i64,
    pub median_mins: Option<i64>,
}

impl ModelScorecard {
    pub fn total(&self) -> i64 { self.done_n + self.fail_n }
    pub fn done_pct(&self) -> i64 {
        let t = self.total();
        if t <= 0 { 100 } else { (self.done_n * 100 + t / 2) / t }
    }
}

pub fn is_third_party_quota_error(err: &str) -> bool {
    let low = err.to_ascii_lowercase();
    low.contains("third-party quota")
        || low.contains("third party quota")
        || low.contains("switch to gemini")
}

pub fn is_antigravity_third_party_model(model: &str) -> bool {
    let low = model.trim().to_ascii_lowercase();
    if low.is_empty() || low.contains("gemini") {
        return false;
    }
    ["claude", "opus", "sonnet", "haiku", "gpt", "o1-", "o3-", "o4-"]
        .iter()
        .any(|k| low.contains(k))
        || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| matches!(t, "o1" | "o3" | "o4"))
}

pub(super) const MAX_COOLDOWN_MS: i64 = 30 * 86_400_000;

pub(super) fn default_cooldown_ms(low: &str) -> i64 {
    if ["upgrade to plus", "upgrade to pro", "upgrade your subscription", "usage limit", "weekly limit", "monthly limit", "quota reached", "quota exceeded"].iter().any(|k| low.contains(k)) { 6 * 3_600_000 } else { 15 * 60_000 }
}

pub fn classify_provider_error(err: &str) -> ProviderErrorKind { classify_provider_error_at(err, now()) }

pub(crate) fn classify_provider_error_at(err: &str, now_ms: i64) -> ProviderErrorKind {
    let low = err.to_ascii_lowercase();
    if ["subscription expired", "subscription inactive", "plan inactive", "payment required", "402 ", "http 402", "billing", "invalid_grant", "token expired", "refresh token", "re-authenticate", "reauthenticate", "not logged in", "not authenticated", "unauthorized", "401 ", "http 401", "sign in again", "account expired"].iter().any(|k| low.contains(k)) {
        return ProviderErrorKind::Expired;
    }
    if ["429", "rate limit", "rate_limit", "quota", "usage limit", "too many requests", "resource_exhausted", "capacity", "overloaded", "try again in", "try again at"].iter().any(|k| low.contains(k)) {
        return ProviderErrorKind::Cooldown(parse_retry_after_ms_at(&low, now_ms).unwrap_or_else(|| default_cooldown_ms(&low)));
    }
    ProviderErrorKind::Other
}
